//! A command shown on the action ring for a mod (`longshot/ui`'s `showActionPrompt`): what the ring's screen reads
//! while a mod holds one, in place of the game's own.
//!
//! The ring (`UIDoCommandScreen`) shows what the game's behaviour nodes put in a game data struct, rewritten by the
//! player's own logic every frame, so a flag written from outside lasts until the game's next write. Two sites in the
//! screen's update ([`crate::layout::action_prompt`]) are where a held prompt goes instead: `ring.button`, right
//! after the update read the button, puts the held one in the screen; `ring.command`, right after it read the
//! command's name, points the read at the held name (a String64-sized buffer of guest memory, from the system region)
//! and says the member was found. The rest of the update is the game's: the button's place on the ring (the controls'),
//! its icon, its label's text from `LayoutMsg/DoCommand_00.msbt` and its animation.
//!
//! One prompt shows at a time, the last one asked for; [`clear`] gives the ring back to the game. The screen's update
//! runs on a job thread, the API on the main one, so what crosses is made to be read whole:
//! - each name has its own buffer, written once before it is ever shown and never again (nor freed): a pointer the
//!   ring took reads that name for as long as the game keeps it;
//! - the held prompt is one word (its name's buffer and its button), stored and loaded at once;
//! - an update takes that word once, at `ring.button`, and `ring.command` uses the same one, so the button and the
//!   name it shows are always one prompt's.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use game_sites::{SiteCx, SiteFn};
use guest::GuestCtx;

use crate::layout::action_prompt as layout;
use crate::lock;
use crate::mem;

/// The held prompt, one word: its name's buffer (16-aligned) with its button's place in [`layout::BUTTONS`], plus 1,
/// in the low bits; 0 none.
static PROMPT: AtomicU64 = AtomicU64::new(0);
/// The low bits of [`PROMPT`] that hold the button.
const BUTTON_BITS: u64 = 0x7;
/// The ring is to read its flags again at its next update: a prompt shown or given back (the game's own flags have
/// not changed, so the ring would keep what it drew).
static REAPPLY: AtomicBool = AtomicBool::new(false);
/// A change to the buttons can also move the ring's panes. Only the screen's update may move them.
static PLACES_CHANGED: AtomicBool = AtomicBool::new(false);
/// The ring's screen at its last update: a new one (a map's) reads a held prompt again.
static SCREEN: AtomicU64 = AtomicU64::new(0);
/// The button's hash at the ring's last read: another one has a label of its own, not written yet.
static BUTTON: AtomicU32 = AtomicU32::new(0);
/// The names shown so far and their buffers (guest memory, each written once and never freed).
static NAMES: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
/// The most names a run keeps (64 bytes each): mods name a few each.
const NAMES_MAX: usize = 256;
/// The sites a prompt needs, every one: without one of them the ring never shows it.
pub const SITES: [&str; 4] = ["ring.close", "ring.update", "ring.button", "ring.command"];
/// A fake game's build without the ring's sites (`allowActionPrompt(false)`).
#[cfg(any(test, feature = "fake"))]
static LACKING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The prompt this thread's ring update took at `ring.button`, with the update's frame, for its `ring.command`.
    static TAKEN: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

/// Why a prompt was not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PromptError {
    /// This game build has not every one of the ring's [`SITES`].
    #[error("this game build's action ring cannot show a mod's prompt")]
    NotAvailable,
    /// Not one of the ring's buttons ([`layout::BUTTONS`]).
    #[error("not one of the action ring's buttons (A, B, X, Y)")]
    Button,
    /// A name of no bytes, longer than the game keeps, or with a NUL in it.
    #[error("a command's name is 1 to 63 bytes, with no NUL")]
    Command,
    /// As many different names as a run keeps have been shown.
    #[error("the action ring has shown 256 different commands this run: no more")]
    TooManyNames,
    /// No guest memory for the name.
    #[error("no guest memory for the command's name")]
    NoMemory,
}

/// Whether this game build's ring can show a prompt: every one of its [`SITES`] placed.
#[must_use]
pub fn available() -> bool {
    #[cfg(any(test, feature = "fake"))]
    if LACKING.load(Ordering::Acquire) {
        return false;
    }
    SITES.iter().all(|s| game_sites::placed(s))
}

/// A fake game's build without the ring's sites (`lacking`), or with them again.
#[cfg(any(test, feature = "fake"))]
pub fn lack_for_tests(lacking: bool) {
    LACKING.store(lacking, Ordering::Release);
}

/// The hash of a Switch button's value in the ring's button enum, `None` for one the ring has no place for.
#[must_use]
pub fn button_hash(button: &str) -> Option<u32> {
    layout::BUTTONS.iter().find(|(name, _)| *name == button).map(|&(_, h)| h)
}

/// The ring shows `command` (a label of `LayoutMsg/DoCommand_00.msbt`: the caller checks it is one) on the Switch
/// button `button`, in place of what the game asks, until [`clear`] or the next `show`.
pub fn show(button: &str, command: &str) -> Result<(), PromptError> {
    if !available() {
        return Err(PromptError::NotAvailable);
    }
    let place = layout::BUTTONS.iter().position(|(name, _)| *name == button).ok_or(PromptError::Button)?;
    if command.is_empty() || command.len() > layout::COMMAND_MAX || command.contains('\0') {
        return Err(PromptError::Command);
    }
    let name = name_buffer(command)?;
    PROMPT.store(name | (place as u64 + 1), Ordering::Release);
    REAPPLY.store(true, Ordering::Release);
    Ok(())
}

/// The ring is the game's again.
pub fn clear() {
    if PROMPT.swap(0, Ordering::AcqRel) != 0 {
        REAPPLY.store(true, Ordering::Release);
    }
}

/// The prompt the ring shows for a mod now: (its Switch button, its command), `None` when none is held (the fake
/// game's `actionPrompt`, for a mod's tests).
#[must_use]
pub fn shown() -> Option<(String, String)> {
    let (button, command) = held(PROMPT.load(Ordering::Acquire))?;
    let name = layout::BUTTONS.iter().find(|&&(_, h)| h == button)?.0;
    let text = name_at(command)?;
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    Some((name.to_owned(), String::from_utf8_lossy(&text[..end]).into_owned()))
}

/// The buffer that holds `command`: the one it was written in before, else a new one written now. A buffer is never
/// written twice: one whose memory no longer holds its name (a fake game's memory begun anew) is let go, not reused.
fn name_buffer(command: &str) -> Result<u64, PromptError> {
    let mut text = [0u8; layout::COMMAND_MAX + 1];
    text[..command.len()].copy_from_slice(command.as_bytes());
    let mut names = lock(&NAMES);
    if let Some(at) = names.iter().position(|(n, _)| n == command) {
        let buffer = names[at].1;
        if name_at(buffer) == Some(text) {
            return Ok(buffer);
        }
        names.remove(at);
    }
    if names.len() >= NAMES_MAX {
        return Err(PromptError::TooManyNames);
    }
    let buffer = host_sys::mem::sys_alloc(text.len() as u64, 16).ok_or(PromptError::NoMemory)?;
    if buffer & BUTTON_BITS != 0 || !mem::write_bytes(buffer, 0, &text) {
        return Err(PromptError::NoMemory);
    }
    names.push((command.to_owned(), buffer));
    Ok(buffer)
}

/// A name's buffer, read.
fn name_at(buffer: u64) -> Option<[u8; layout::COMMAND_MAX + 1]> {
    let mut text = [0u8; layout::COMMAND_MAX + 1];
    mem::read_bytes(buffer, 0, &mut text).then_some(text)
}

/// A prompt word: (its button's hash, its name's guest address), `None` for none.
fn held(word: u64) -> Option<(u32, u64)> {
    let place = usize::try_from(word & BUTTON_BITS).ok()?.checked_sub(1)?;
    let (_, button) = layout::BUTTONS.get(place)?;
    Some((*button, word & !BUTTON_BITS))
}

/// `ring.update` (the ring's per-frame update's entry): the screen asked to read its flags (and so the prompt, or the
/// game's own again) at this update, once a prompt is shown or given back, the prompts change between a gamepad's and the
/// keyboard's, or a new screen comes with one held. Not every frame: between those the game's own changes make it read,
/// and the prompt goes in at each read.
fn action_update(g: &mut GuestCtx<'_>) {
    let screen = g.x(layout::UPDATE_SCREEN_REG);
    let new_screen = SCREEN.swap(screen, Ordering::AcqRel) != screen;
    let device = crate::in_play::device_changed(host_sys::bindings::keyboard_prompts());
    let again = REAPPLY.swap(false, Ordering::AcqRel) || device;
    if again && PLACES_CHANGED.swap(false, Ordering::AcqRel) {
        let _ = crate::layouts::place_ring(screen);
    }
    if again || (new_screen && PROMPT.load(Ordering::Acquire) != 0) {
        let _ = layout::SCREEN_REAPPLY.write(screen, 1);
    }
}

/// `ring.button` (before the test of the button read's answer): the prompt held now taken for this whole update, and
/// its button put in the screen, read.
fn action_button(g: &mut GuestCtx<'_>) {
    let word = PROMPT.load(Ordering::Acquire);
    TAKEN.set(Some((g.x(layout::FRAME_REG), word)));
    let screen = g.x(layout::SCREEN_REG);
    if let Some((button, _)) = held(word) {
        crate::in_play::no_prompt_input();
        if layout::SCREEN_BUTTON.write(screen, button) {
            g.set_w(layout::FOUND_REG, 1);
        }
    } else {
        own_button(g);
    }
    label_again(screen);
    crate::prompts::ring_icons_again();
}

/// The command's text written again once its button is another: each button has a label of its own, and the update
/// leaves out a text it wrote last, so the same command on a new button would show what that label had ("Talk").
fn label_again(screen: u64) {
    let Some(button) = layout::SCREEN_BUTTON.read(screen) else { return };
    if BUTTON.swap(button, Ordering::AcqRel) != button {
        let _ = layout::SCREEN_TEXT.write(screen, layout::NO_TEXT);
    }
}

/// The ring reads its prompt again at its next update: the buttons the prompts go on have changed.
pub fn read_again() {
    PLACES_CHANGED.store(true, Ordering::Release);
    REAPPLY.store(true, Ordering::Release);
}

/// The ring's button at `place`: a face button's, or the L it shows alone.
fn place_button(place: usize) -> Option<u32> {
    if place == crate::in_play::ALONE {
        return Some(layout::L);
    }
    layout::BUTTONS.get(place).map(|&(_, button)| button)
}

/// The game's own prompt put on the button whose input does it in play ([`crate::in_play`]), read by the ring in
/// its place: its label and its animation are then that button's from the start.
fn own_button(g: &mut GuestCtx<'_>) {
    let screen = g.x(layout::SCREEN_REG);
    let shown = layout::SCREEN_BUTTON.read(screen);
    let Some(on) = layout::BUTTONS.iter().position(|&(_, h)| Some(h) == shown) else { return };
    if g.w(layout::FOUND_REG) & 1 == 0 {
        return;
    }
    let keyboard = host_sys::bindings::keyboard_prompts();
    let face =
        if on == 0 { crate::in_play::prompt_face(keyboard) } else { crate::in_play::other_prompt_face(on, keyboard) };
    if let Some(face) = face
        && let Some(button) = place_button(face)
    {
        let _ = layout::SCREEN_BUTTON.write(screen, button);
    }
}

/// `ring.command` (before the test of the command read's answer): the read pointed at the name of the prompt this
/// update took at `ring.button` (none taken, or another update's: the game's own), found.
fn action_command(g: &mut GuestCtx<'_>) {
    let Some((frame, word)) = TAKEN.take() else { return };
    if frame != g.x(layout::FRAME_REG) {
        return;
    }
    let Some((_, command)) = held(word) else { return };
    if layout::COMMAND_SLOT.write(frame, command) {
        g.set_w(layout::FOUND_REG, 1);
    }
}

/// What the game's close node does with a prompt held: (the ring opened first, the close skipped). With none held,
/// the game's own close; with one, never closed, and opened when the game has it shut (its mode 0).
fn close_step(held: bool, mode_now: Option<u32>) -> (bool, bool) {
    if !held {
        return (false, false);
    }
    (mode_now == Some(0), true)
}

/// `ring.close` (in the game's close node, the ring's screen found): while a prompt is held the ring stays open, and a
/// shut ring is opened as the game's open node opens it (its In; its mode the close's, so the game's next close after
/// the prompt is given back shuts it again), and asked to read the prompt at its next update. Non-zero skips the close.
fn ring_close(g: &mut GuestCtx<'_>) -> i32 {
    let screen = g.x(layout::CLOSE_SCREEN_REG);
    let mode = g.w(layout::CLOSE_MODE_REG);
    let (open, skip) = close_step(PROMPT.load(Ordering::Acquire) != 0, layout::SCREEN_MODE.read(screen));
    if open && crate::call::ring::open(g, screen).is_ok() {
        let _ = layout::SCREEN_MODE.write(screen, mode);
        let _ = layout::SCREEN_REAPPLY.write(screen, 1);
    }
    i32::from(skip)
}

fn on_ring_close(cx: &mut SiteCx<'_, '_>) -> i32 {
    ring_close(cx.guest())
}

fn on_action_update(cx: &mut SiteCx<'_, '_>) -> i32 {
    action_update(cx.guest());
    0
}

fn on_action_button(cx: &mut SiteCx<'_, '_>) -> i32 {
    action_button(cx.guest());
    0
}

fn on_action_command(cx: &mut SiteCx<'_, '_>) -> i32 {
    action_command(cx.guest());
    0
}

/// This module's engine callbacks, by site (for `engine::install`): [`SITES`]'s.
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[
    (SITES[0], on_ring_close),
    (SITES[1], on_action_update),
    (SITES[2], on_action_button),
    (SITES[3], on_action_command),
];

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    /// The tests share the held prompt.
    static ONE: Mutex<()> = Mutex::new(());

    const SCREEN_AT: u64 = 0x8000_0000;
    const FRAME: u64 = 0x8001_0000;

    /// A site's callback with x19 the screen, x29 the update's frame (`frame`), w0 the read's answer (`found`).
    fn at_frame(f: fn(&mut GuestCtx<'_>), frame: u64, found: u32) -> u32 {
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        g.set_x(layout::SCREEN_REG, SCREEN_AT);
        g.set_x(layout::FRAME_REG, frame);
        g.set_w(layout::FOUND_REG, found);
        f(&mut g);
        g.w(layout::FOUND_REG)
    }

    fn at_site(f: fn(&mut GuestCtx<'_>), found: u32) -> u32 {
        at_frame(f, FRAME, found)
    }

    /// One ring update's two reads: what the screen's button and command read answered.
    fn update() -> (u32, u32) {
        (at_site(action_button, 0), at_site(action_command, 0))
    }

    fn fresh() -> std::sync::MutexGuard<'static, ()> {
        let one = lock(&ONE);
        fake::reset();
        fake::set_build("fake", crate::layout::queries::BUILD);
        fake::map(SCREEN_AT, 0x1000);
        fake::map(FRAME, 0x1000);
        lack_for_tests(false);
        clear();
        TAKEN.set(None);
        lock(&NAMES).clear();
        game_s_own();
        one
    }

    /// What the game read: the A button, and its own name's pointer.
    fn game_s_own() {
        assert!(layout::SCREEN_BUTTON.write(SCREEN_AT, button_hash("A").unwrap()));
        assert!(layout::COMMAND_SLOT.write(FRAME, 0x1234));
    }

    fn name_of(addr: u64) -> String {
        let b = fake::read(addr, layout::COMMAND_MAX + 1);
        String::from_utf8(b.split(|&c| c == 0).next().unwrap().to_vec()).unwrap()
    }

    fn read_name() -> String {
        name_of(layout::COMMAND_SLOT.read(FRAME).unwrap())
    }

    #[test]
    fn with_none_held_the_ring_reads_what_the_game_asked() {
        let _one = fresh();
        assert_eq!(update(), (0, 0));
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), button_hash("A"));
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(0x1234));
    }

    #[test]
    fn a_held_prompt_is_what_the_ring_reads_until_it_is_cleared() {
        let _one = fresh();
        show("Y", "FatalBlow").unwrap();
        assert_eq!(update(), (1, 1), "the button and the command found");
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), Some(0xdd29_f651), "Y's value");
        let first = layout::COMMAND_SLOT.read(FRAME).unwrap();
        assert_eq!(name_of(first), "FatalBlow");

        show("X", "Talk").unwrap();
        assert_eq!(update(), (1, 1));
        assert_eq!(read_name(), "Talk");
        assert_eq!(name_of(first), "FatalBlow", "the first name's buffer untouched");

        clear();
        game_s_own();
        assert!(layout::SCREEN_BUTTON.write(SCREEN_AT, button_hash("B").unwrap()));
        assert_eq!(at_site(action_button, 1), 1, "the game's own answer");
        assert_eq!(at_site(action_command, 0), 0);
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), button_hash("B"), "the game's again");
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(0x1234));
    }

    #[test]
    fn a_shown_name_s_buffer_is_never_written_again() {
        let _one = fresh();
        show("Y", "Read").unwrap();
        update();
        let read = layout::COMMAND_SLOT.read(FRAME).unwrap();
        // (a worker still reading `read` while the main thread shows prompt after prompt)
        let mut others = Vec::new();
        for (i, (b, c)) in
            [("A", "Talk"), ("B", "Check"), ("X", "Open"), ("A", "Talk"), ("Y", "Grab")].iter().enumerate()
        {
            show(b, c).unwrap();
            update();
            let at = layout::COMMAND_SLOT.read(FRAME).unwrap();
            assert_ne!(at, read, "{i}: another name, another buffer");
            assert_eq!(name_of(read), "Read", "{i}: the buffer the ring took still holds its name");
            others.push(at);
        }
        assert_eq!(others[0], others[3], "a name shown again: its own buffer, as it was written");
        show("B", "Read").unwrap();
        update();
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(read));
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), button_hash("B"));
    }

    #[test]
    fn a_ring_update_shows_one_prompt_whatever_is_shown_during_it() {
        let _one = fresh();
        show("Y", "Read").unwrap();
        assert_eq!(at_site(action_button, 0), 1);
        show("A", "Talk").unwrap();
        assert_eq!(at_site(action_command, 0), 1);
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), button_hash("Y"));
        assert_eq!(read_name(), "Read", "the name of the prompt the update took with its button");
        assert_eq!(update(), (1, 1), "the next update: the new prompt, whole");
        assert_eq!(layout::SCREEN_BUTTON.read(SCREEN_AT), button_hash("A"));
        assert_eq!(read_name(), "Talk");

        // (none held at the button's read, one shown before the command's: the game's own, whole)
        clear();
        game_s_own();
        assert_eq!(at_site(action_button, 0), 0);
        show("X", "Open").unwrap();
        assert_eq!(at_site(action_command, 0), 0);
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(0x1234));
        // (and cleared during an update: that update's prompt, whole)
        assert_eq!(at_site(action_button, 0), 1);
        clear();
        assert_eq!(at_site(action_command, 0), 1);
        assert_eq!(read_name(), "Open");
    }

    #[test]
    fn a_command_read_with_no_button_read_before_it_in_its_update_is_the_game_s() {
        let _one = fresh();
        show("Y", "Read").unwrap();
        assert_eq!(at_site(action_command, 0), 0, "no button read on this thread");
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(0x1234));
        // (another update's frame)
        fake::map(FRAME + 0x1000, 0x1000);
        assert_eq!(at_site(action_button, 0), 1);
        assert_eq!(at_frame(action_command, FRAME + 0x1000, 0), 0);
        assert_eq!(at_site(action_command, 0), 0, "taken once");
        assert_eq!(layout::COMMAND_SLOT.read(FRAME), Some(0x1234));
    }

    #[test]
    fn the_same_command_on_another_button_has_its_text_written_again() {
        let _one = fresh();
        let text_after = |button: &str| {
            assert!(layout::SCREEN_BUTTON.write(SCREEN_AT, button_hash(button).unwrap()));
            assert!(layout::SCREEN_TEXT.write(SCREEN_AT, 7));
            at_site(action_button, 1);
            layout::SCREEN_TEXT.read(SCREEN_AT)
        };
        text_after("A");
        assert_eq!(text_after("A"), Some(7), "the same button: the text it has is kept");
        assert_eq!(text_after("B"), Some(layout::NO_TEXT), "another button's label: written again");
        assert_eq!(text_after("B"), Some(7));
        assert_eq!(text_after("A"), Some(layout::NO_TEXT), "and back");
    }

    #[test]
    fn a_late_controller_moves_the_ring_that_is_already_on_screen() {
        use crate::layout::menus;

        let _one = fresh();
        let (table, res, objects, records, panes) =
            (FRAME, FRAME + 0x200, FRAME + 0x400, FRAME + 0x1000, FRAME + 0x2000);
        fake::map(records, 0x4000);
        assert!(menus::SCREEN_LAYOUT.write(SCREEN_AT, SCREEN_AT + 0x400));
        assert!(menus::OVERLAY_TABLE.write(SCREEN_AT + 0x400, table));
        assert!(menus::LAYOUT_RES.write(table, res) && menus::LAYOUT_PANES.write(table, panes));
        assert!(menus::LAYOUT_COUNT.write(table, 48));
        assert!(menus::RES_NAME.write(res, res + 0x100));
        fake::write(res + 0x100, b"DoCommand_00\0");
        assert!(menus::RES_PANE_NAMES.write(res, objects));
        fake::write_u64(res + 0x28, objects);
        fake::write_u64(res + 0x38, 48);
        let pane = |i: u64| panes + i * menus::PANE_SIZE;
        let rec = |i: u64| records + i * 0x44;
        let mut buttons = Vec::new();
        // Each group has three small icons and the active button. The game built all four groups on keyboard.
        let places = [(80f32, 0f32), (0., -80.), (0., 80.), (-80., 0.)];
        for (base, order) in [(5, [1, 2, 3, 0]), (16, [0, 2, 3, 1]), (27, [0, 1, 3, 2]), (38, [0, 1, 2, 3])] {
            for i in base..base + 10 {
                fake::write_u64(objects + 8 * i, rec(i));
                for offset in [0x10, 0x14] {
                    fake::write_u32(rec(i) + offset, 1f32.to_bits());
                }
            }
            for offset in [0x2c, 0x30] {
                fake::write_u32(rec(base) + offset, 320f32.to_bits());
            }
            for (i, b) in (base + 1..=base + 4).zip(order) {
                let (x, y) = places[b];
                assert!(menus::OVERLAY_LOCAL_X.write(pane(i), x) && menus::OVERLAY_LOCAL_Y.write(pane(i), y));
                buttons.push((i, places[b ^ 1]));
            }
        }
        update_asks();
        // Each background has a cutout for its active button. The game built these pictures on keyboard.
        let materials = FRAME + 0x6000;
        fake::map(materials, 0x2000);
        fake::write_u64(table + 0xf0, materials);
        let picture = |i: u64| FRAME + 0x900 + i * 0x80;
        let material = |i: u64| materials + i * 8 * 0xb0;
        let bases = [5, 16, 27, 38];
        for ((i, base), index) in (0u64..).zip(bases).zip([8, 0, 24, 16]) {
            fake::write_u64(pane(base) + 8, picture(i));
            fake::write_u64(picture(i) + 0x30, material(i));
            fake::write_u32(rec(base) + 0x3c, 0xffff_0000 | index);
        }
        let backgrounds = || [0, 1, 2, 3].map(|i| mem::read_ptr(picture(i), 0x30).unwrap());
        // The label moves from the left to the top. Its text must start beside the icon now.
        let (label, link, text) = (pane(46), FRAME + 0x600, FRAME + 0x700);
        fake::write_u64(label + 8, link);
        fake::write_u64(link + 8, text);
        fake::write_u64(text + 8, label);
        fake::write_u32(text + 0x17c, (2 << 23) | (1 << 25) | (2 << 27) | 7);
        fake::write(label + 0xa9, &[0x48]);
        fake::write(rec(46) + 0x39, &[0x49]);
        // A pad connects. The prompts mod updates the resource and asks the screen to read its buttons again.
        for &(i, (x, y)) in &buttons {
            fake::write_u32(rec(i) + 0x1c, x.to_bits());
            fake::write_u32(rec(i) + 0x20, y.to_bits());
        }
        read_again();
        assert_eq!(update_asks(), 1);
        for (i, (x, y)) in buttons {
            assert_eq!(menus::OVERLAY_LOCAL_X.read(pane(i)), Some(x), "pane {i} across");
            assert_eq!(menus::OVERLAY_LOCAL_Y.read(pane(i)), Some(y), "pane {i} up");
            assert_ne!(menus::OVERLAY_DIRTY.read(pane(i)).unwrap() & menus::OVERLAY_DIRTY_TRANSFORM, 0);
            assert!(menus::OVERLAY_DIRTY.write(pane(i), 0));
        }
        assert_eq!(update_asks(), 0);
        assert_eq!(menus::OVERLAY_DIRTY.read(pane(9)), Some(0));
        assert_eq!(backgrounds(), [1, 0, 3, 2].map(material), "the cutouts follow the active buttons");
        assert_eq!(fake::read(label + 0xa9, 1), [0x38]);
        assert_eq!(mem::read::<u32>(text, 0x17c), Some((1 << 25) | 7), "keep vertical alignment and other flags");
        assert_ne!(menus::OVERLAY_DIRTY.read(label).unwrap() & 0x20000, 0);
        fake::write(rec(46) + 0x39, &[0x59]);
        for (base, index) in bases.into_iter().zip([0, 8, 16, 24]) {
            fake::write_u32(rec(base) + 0x3c, 0xffff_0000 | index);
        }
        read_again();
        assert_eq!(update_asks(), 1);
        assert_eq!(backgrounds(), [0, 1, 2, 3].map(material), "back to keyboard");
        fake::write_u32(rec(5) + 0x3c, 8);
        fake::write_u32(rec(16) + 0x3c, 99);
        read_again();
        assert_eq!(update_asks(), 1);
        assert_eq!(backgrounds(), [0, 1, 2, 3].map(material), "unknown materials leave all four alone");
        assert_eq!(fake::read(label + 0xa9, 1), [0x48]);
        assert_eq!(mem::read::<u32>(text, 0x17c), Some((2 << 23) | (1 << 25) | (2 << 27) | 7));
    }

    #[test]
    fn the_ring_reads_again_when_the_prompts_buttons_change() {
        let _one = fresh();
        crate::in_play::set_faces([[None; 6]; 2]);
        update_asks();
        crate::in_play::set_faces([[Some(1); 6], [None; 6]]);
        assert_eq!(update_asks(), 1, "other buttons: read once");
        crate::in_play::set_faces([[Some(1); 6], [None; 6]]);
        assert_eq!(update_asks(), 0, "the same ones: not again");
        crate::in_play::set_faces([[None; 6]; 2]);
    }

    #[test]
    fn a_prompt_alone_is_on_the_rings_l() {
        let hash = |name: &str| crate::flags::hash(name.as_bytes());
        assert_eq!(place_button(crate::in_play::ALONE), Some(hash("L")));
        assert_eq!([0, 1, 2, 3].map(place_button), ["A", "B", "X", "Y"].map(|b| Some(hash(b))));
        assert_eq!(place_button(4), None);
    }

    /// The per-frame update's entry on the screen `screen`: the screen's re-read byte after it.
    fn update_asks_on(screen: u64) -> u8 {
        assert!(layout::SCREEN_REAPPLY.write(screen, 0));
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        g.set_x(layout::UPDATE_SCREEN_REG, screen);
        action_update(&mut g);
        layout::SCREEN_REAPPLY.read(screen).unwrap()
    }

    fn update_asks() -> u8 {
        update_asks_on(SCREEN_AT)
    }

    #[test]
    fn the_ring_reads_again_once_a_prompt_changes_not_every_frame() {
        let _one = fresh();
        update_asks();
        REAPPLY.store(false, Ordering::Release);
        assert_eq!(update_asks(), 0, "none held: the game's own changes alone");
        show("Y", "FatalBlow").unwrap();
        assert_eq!(update_asks(), 1, "shown: read once");
        assert_eq!(update_asks(), 0, "held, unchanged: the ring keeps what it drew");
        assert_eq!(update_asks(), 0);
        show("A", "Talk").unwrap();
        assert_eq!(update_asks(), 1, "another prompt: read once");
        assert_eq!(update_asks(), 0);
        fake::map(SCREEN_AT + 0x1000, 0x1000);
        assert_eq!(update_asks_on(SCREEN_AT + 0x1000), 1, "a new screen with one held: read once");
        assert_eq!(update_asks_on(SCREEN_AT + 0x1000), 0);
        clear();
        assert_eq!(update_asks_on(SCREEN_AT + 0x1000), 1, "given back: once more, to draw the game's own again");
        assert_eq!(update_asks_on(SCREEN_AT + 0x1000), 0);
        assert_eq!(update_asks(), 0, "a new screen with none held: the game's own");
    }

    #[test]
    fn a_held_prompt_keeps_the_ring_open_and_opens_a_shut_one() {
        assert_eq!(close_step(false, Some(1)), (false, false), "none held: the game's own close");
        assert_eq!(close_step(false, Some(0)), (false, false));
        assert_eq!(close_step(true, Some(1)), (false, true), "open already: kept open");
        assert_eq!(close_step(true, Some(0)), (true, true), "shut: opened, and kept open");
        assert_eq!(close_step(true, None), (false, true), "a screen that cannot be read is not called");
    }

    #[test]
    fn a_ring_kept_open_is_not_asked_to_read_again() {
        let _one = fresh();
        show("Y", "Read").unwrap();
        assert!(layout::SCREEN_MODE.write(SCREEN_AT, 1));
        assert!(layout::SCREEN_REAPPLY.write(SCREEN_AT, 0));
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        g.set_x(layout::CLOSE_SCREEN_REG, SCREEN_AT);
        g.set_w(layout::CLOSE_MODE_REG, 1);
        assert_eq!(ring_close(&mut g), 1, "the close skipped");
        assert_eq!(layout::SCREEN_REAPPLY.read(SCREEN_AT), Some(0), "open already: nothing to read again");
        clear();
        assert_eq!(ring_close(&mut g), 0, "none held: the game's close");
    }

    #[test]
    fn each_button_s_value_is_its_name_s_hash() {
        for (name, value) in layout::BUTTONS {
            assert_eq!(crate::flags::hash(name.as_bytes()), value, "{name}: the enum's value is its name's hash");
        }
    }

    #[test]
    fn a_button_or_a_name_the_ring_cannot_show_is_refused() {
        let _one = fresh();
        assert_eq!(show("R", "Talk"), Err(PromptError::Button));
        assert_eq!(show("L", "Talk"), Err(PromptError::Button), "the ring draws no icon for L");
        assert_eq!(show("y", "Talk"), Err(PromptError::Button), "the Switch's button names, as written");
        assert_eq!(show("A", ""), Err(PromptError::Command));
        assert_eq!(show("A", &"x".repeat(64)), Err(PromptError::Command));
        assert_eq!(show("A", "Ta\0lk"), Err(PromptError::Command));
        assert!(show("A", &"x".repeat(63)).is_ok(), "63 bytes fit");
        assert_eq!(shown(), Some(("A".to_owned(), "x".repeat(63))));
        show("Y", "FatalBlow").unwrap();
        assert_eq!(shown(), Some(("Y".to_owned(), "FatalBlow".to_owned())), "what a mod's tests see");
        clear();
        assert_eq!(shown(), None);
    }

    #[test]
    fn a_build_without_every_ring_site_shows_no_prompt() {
        let _one = fresh();
        assert!(available(), "the build the sites are placed in");
        lack_for_tests(true);
        assert!(!available());
        assert_eq!(show("Y", "Read"), Err(PromptError::NotAvailable));
        assert_eq!(shown(), None);
        lack_for_tests(false);
        fake::set_build("fake", "0000000000000000000000000000000000000000");
        assert!(!available(), "a build with no site table");
        assert_eq!(show("Y", "Read"), Err(PromptError::NotAvailable));
    }
}
