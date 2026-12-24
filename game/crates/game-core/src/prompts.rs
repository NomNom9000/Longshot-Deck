//! The button prompts in texts while the game runs (was `host/prompts.c`'s live texts): the three engine callbacks
//! `text.boxDraw`, `text.boxLayout` and `font.glyphRender` ([`crate::engine`]), and what they share with the host's
//! prompts.
//!
//! The host serves the prompts' font at the start (`host/prompts.c`, built for one face and the controls then) and,
//! after a change of face or controls, writes the new font's cmap where the game keeps it ([`font_write`]). The game
//! keeps each code's glyph drawn by the code, whatever the font says later, so a text's Switch button codes are
//! rewritten to codes of their own for the face and the pad input (`BIND_BASE..`, a paddle's `PADDLE_BASE..`: never drawn
//! before with another icon; in UTF-8 three bytes, as the game's) as the game lays a box out or draws it, and the box is
//! laid out and drawn anew.
//! The keyboard face's keys take codes given out as they come (`SLOT_BASE..`), each pointed at its key's icon in the
//! font where the game keeps it; the last twenty-five of those codes are the ocarina's note line's ([`NOTE_CODE_BASE`]). The
//! game's one-icon texts are shared (every text box showing a button's icon points at the same bytes), so a code
//! written in a text says its Switch button wherever it is drawn, and each box makes it its own again (#4349).
//!
//! The font as built (`builder/crates/build-assets/src/prompts`): each face's icons at `PAD_BASE + FACE_CODES * face +`
//! the pad input (its d-pad icons from `STATIC_AT`), the keyboard's keys at `KEY_BASE + key code`, and each Switch
//! button's and d-pad icon's code point in a format 4 segment of its own: pointing one at another icon is that segment's
//! idDelta ([`bind_font`], [`font_point`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::layouts::{Tells, tells_play_buttons};
use crate::lock;

// ---- the codes (vk_api.h's HOS_SW_*, HOS_PAD_*, HOS_PROMPT_*; builder/crates/build-assets/src/prompts) ----

/// The Switch's buttons (`HOS_SW_N`).
pub const SW_N: usize = 16;
/// The pad inputs with an icon (`HOS_PAD_ART_N`: the buttons, then the four paddles).
pub const PAD_ART_N: i32 = 21;
/// The first paddle (`HOS_PAD_RPADDLE1`): the inputs before it have an icon of each face's own, the paddles one for all.
const PADDLE: i32 = host_sys::bindings::PADDLE;
/// The paddles.
const PADDLES: u32 = (PAD_ART_N - PADDLE) as u32;
/// The faces (`HOS_PROMPT_N`).
pub const FACES: i32 = 6;
/// The Switch's face (`HOS_PROMPT_SWITCH`).
const SWITCH: i32 = 0;
/// The keyboard face (`HOS_PROMPT_KEYBOARD`).
pub const KEYBOARD: i32 = 5;
/// The controls the prompts follow (`BINDS`): each Switch button's pad input, then its first key, then the first key of
/// each way the keys move (up, down, left, right), then each Ocarina note row's pad input and first key
/// ([`NOTE_ROW_PAD`], [`NOTE_ROW_KEY`]).
pub const BINDS: usize = NOTE_ROW_KEY + NOTE_ROWS;
/// The controls the textures and the layouts follow: the buttons' (`BUTTON_BINDS`).
pub const BUTTON_BINDS: usize = 2 * SW_N;
/// The Ocarina note rows (host/nn_hid.c's `HOS_KEY_OC_NOTE_*`: L, R, A, Y, X).
const NOTE_ROWS: usize = 5;
/// Where [`BINDS`] holds each Ocarina note row's pad input (-1 none), after the movement keys. With Switch 2 a row set
/// plays its note in place of the Switch button (host/nn_hid.c oc_pad_word): the note line shows it ([`note_code`]).
pub const NOTE_ROW_PAD: usize = BUTTON_BINDS + 4;
/// Where [`BINDS`] holds each Ocarina note row's first key (0 none).
pub const NOTE_ROW_KEY: usize = NOTE_ROW_PAD + NOTE_ROWS;

const PAD_BASE: u32 = 0xF700;
const FACE_CODES: u32 = 32;
const STATIC_AT: u32 = 24;
const KEY_BASE: u32 = PAD_BASE + FACE_CODES * FACES as u32;
const SLOT_BASE: u32 = 0xEEC0;
const SLOTS: usize = 320;
/// The spare codes the keyboard's keys are given ([`key_slot`]): all but the note line's.
const KEY_SLOTS: usize = SLOTS - NOTE_CODES;
/// The last spare codes, one per note of the ocarina's note line ([`NOTE_LINE`]'s order) and note icon ([`note_code`]):
/// the `j`th note's icon `i` at `NOTE_CODE_BASE + NOTE_ICONS * j + i`, pointed at that icon's glyph ([`DISC_BASE`]) by
/// every [`font_write`], so a code is never drawn with another icon (the game keeps each code's glyph as first drawn),
/// and saying its note's Switch button, so a text box outside the line that shares the text shows the button as bound
/// (#4349). Never given to a key.
const NOTE_CODES: usize = 5 * NOTE_ICONS;
/// The note icons past the controllers' own: the right stick's ways (up, down, left, right:
/// [`host_sys::bindings::RS_WAYS`]), then the N64's A ([`host_sys::bindings::N64_A`], N64 ocarina button prompts').
const NOTE_ICONS: usize = 5;
const NOTE_CODE_BASE: u32 = SLOT_BASE + KEY_SLOTS as u32;
const STICK_KEYS: u32 = 0xF8C0;
const STICK_GAME: u32 = 0xF8D0;
/// The note icons ([`NOTE_ICONS`]): a note on a way of the right stick, a disc with an arrow pointing that way (up,
/// down, left, right: the ways' order, [`host_sys::bindings::RS_WAYS`]), then a disc with the N64's A cut out
/// (build-assets keys.rs `DISC_BASE`).
const DISC_BASE: u32 = 0xF8E0;
const BIND_BASE: u32 = 0xF000;
/// A Switch button's code on a paddle, after `BIND_BASE`'s: one for every face.
const PADDLE_BASE: u32 = 0xF660;

/// The Switch buttons' code points in the font, in `HOS_SW_*` order.
const SWITCH_CODE: [u32; SW_N] = [
    0xE040, 0xE041, 0xE042, 0xE043, 0xE056, 0xE057, 0xE044, 0xE045, 0xE046, 0xE047, 0xE04B, 0xE04C, 0xE062, 0xE060,
    0xE063, 0xE061,
];
/// The pad input whose icon an unbound Switch button shows (host/nn_hid.c's default controls, `HOS_PAD_*`).
const SWITCH_PAD: [i32; SW_N] = [1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12];
/// The d-pad icons that follow the face, not the controls.
const STATIC_CODE: [u32; 3] = [0xE049, 0xE064, 0xE065];
/// The sticks' icons the keyboard face shows as keys: L down, up, left-right, right, left, up-down, any way; R the
/// same; R's four ways.
const STICK_CODE: [u32; 15] = [
    0xE050, 0xE052, 0xE054, 0xE058, 0xE05A, 0xE05C, 0xE05E, 0xE051, 0xE053, 0xE055, 0xE059, 0xE05B, 0xE05D, 0xE05F,
    0xE068,
];
/// The ways each of L's icons means (a bit each: up, down, left, right).
const STICK_WAYS: [u32; 7] = [2, 1, 12, 8, 4, 3, 15];
/// The keys the build drew on the icons of more than one way (W S A D: host/nn_hid.c's default movement keys).
const MOVE_DEFAULT: [i32; 4] = [0x57, 0x53, 0x41, 0x44];

/// The code whose icon the keyboard face shows for stick icon `i` ([`STICK_CODE`]'s order) with these movement keys
/// (`mv`: the first key of up, down, left, right, 0 none). R's: the mouse's, as built. L's: the keys drawn on it at the
/// build (W A S D) while its ways are on those keys. On others, one way shows its key's icon; several ways, or a way
/// on no key, the game's own stick icon, since the font has no picture of other keys together.
#[must_use]
pub fn stick_shows(i: usize, mv: &[i32]) -> u32 {
    if i >= 7 {
        return STICK_KEYS + i as u32;
    }
    let ways = STICK_WAYS[i];
    for m in 0..4 {
        if ways >> m & 1 != 0 && mv[m] != MOVE_DEFAULT[m] {
            return if ways == 1 << m && mv[m] != 0 { KEY_BASE + mv[m] as u32 } else { STICK_GAME + i as u32 };
        }
    }
    STICK_KEYS + i as u32
}

/// The code that shows `c`'s button now for this face and these controls ([`BINDS`]), `None` when `c` is no button's.
/// `keyboard_built`: the build drew the keyboard face. `slots`: the keyboard's codes given out (each: the Switch button,
/// or `SW_N` + a stick icon, and its key). `key_slot`: the code of a button on a key, given out if it is new (`None`
/// when it cannot be).
pub fn text_code(
    c: u32,
    face: i32,
    bind: &[i32; BINDS],
    keyboard_built: bool,
    slots: &[(u8, u8)],
    mut key_slot: impl FnMut(usize, i32) -> Option<u32>,
) -> Option<u32> {
    let mut stick = if keyboard_built {
        (0..15).find(|&i| c == STICK_CODE[i] || c == STICK_KEYS + i as u32 || c == STICK_GAME + i as u32)
    } else {
        None
    };
    let mut b = SWITCH_CODE.iter().position(|&s| s == c).or_else(|| note_code_button(c));
    if (SLOT_BASE..SLOT_BASE + KEY_SLOTS as u32).contains(&c)
        && let Some(&(button, _)) = slots.get((c - SLOT_BASE) as usize)
    {
        b = Some(usize::from(button));
    }
    if let Some(x) = b.filter(|&x| x >= SW_N) {
        stick = Some(x - SW_N);
    }
    if let Some(stick) = stick {
        // (a stick's: the keyboard's keys as they are bound now, or the game's own icon)
        let shows =
            if face == KEYBOARD { stick_shows(stick, &bind[BUTTON_BINDS..]) } else { STICK_GAME + stick as u32 };
        if !(KEY_BASE..KEY_BASE + 256).contains(&shows) {
            return Some(shows);
        }
        // (a key's icon: the code the game drew for this stick before may show another key, so one of its own)
        return Some(key_slot(SW_N + stick, (shows - KEY_BASE) as i32).unwrap_or(STICK_GAME + stick as u32));
    }
    let mut k = STATIC_CODE.iter().position(|&s| s == c);
    b = b.or_else(|| pad_code_button(c));
    if (PAD_BASE + STATIC_AT..PAD_BASE + FACE_CODES * FACES as u32).contains(&c) {
        let at = (c - PAD_BASE) % FACE_CODES;
        if (STATIC_AT..STATIC_AT + 3).contains(&at) {
            k = Some((at - STATIC_AT) as usize);
        }
    }
    if let Some(k) = k {
        return Some(PAD_BASE + FACE_CODES * face as u32 + STATIC_AT + k as u32);
    }
    let b = b?;
    Some(button_code(b, b, face, bind, key_slot))
}

/// The code of Switch button `b` in a text showing the icon of Switch button `shown` (itself, unless the ocarina's note
/// line shows another: [`note_code`]) for this face and these controls: the key on `shown` (the keyboard face, when it
/// has one), else the face's icon of the pad input on `shown`. The code says `b`, so [`text_code`] gives it back.
fn button_code(
    b: usize,
    shown: usize,
    face: i32,
    bind: &[i32; BINDS],
    mut key_slot: impl FnMut(usize, i32) -> Option<u32>,
) -> u32 {
    if face == KEYBOARD && bind[SW_N + shown] != 0 {
        // (its key's code; none: the Switch's icon, as unbound)
        if let Some(s) = key_slot(b, bind[SW_N + shown]) {
            return s;
        }
    }
    pad_code(b, bind[shown], default_pad(face, bind, shown), face)
}

/// The pad input whose icon Switch button `b` shows while its own has none: its default in the layout the other face
/// buttons are on. Layout preset Xbox / PC has A B X Y on the pad inputs 0 to 3, Swap Face A and B there. An input another
/// of them is on is that one's, so the free one of the two; both free or both taken, the one of the layout more of them
/// are on; as many on each, or none on any, Layout preset Auto's for the controller shown: the Switch's with its prompts
/// (the keyboard's as the Switch's), Xbox / PC with another's (host/prompts.c `default_pad`, the pictures').
fn default_pad(face: i32, bind: &[i32; BINDS], b: usize) -> i32 {
    const PC: [i32; 4] = [0, 1, 2, 3];
    let own = SWITCH_PAD[b];
    let Some(&pc) = PC.get(b) else { return own };
    let others = || (0..PC.len()).filter(|&s| s != b);
    let taken = |input: i32| others().any(|s| bind[s] == input);
    let on = |layout: &[i32]| others().filter(|&s| bind[s] == layout[s]).count();
    match (taken(pc), taken(own)) {
        (true, false) => own,
        (false, true) => pc,
        _ => {
            let (on_pc, on_own) = (on(&PC), on(&SWITCH_PAD));
            let as_pc = if on_pc == on_own { face != SWITCH && face != KEYBOARD } else { on_pc > on_own };
            if as_pc { pc } else { own }
        }
    }
}

/// The code of Switch button `b` showing the face's icon of pad input `pad`; of `default` when `pad` has none
/// ([`has_icon`]).
fn pad_code(b: usize, pad: i32, default: i32, face: i32) -> u32 {
    let pad = if has_icon(pad) { pad } else { default };
    if pad >= PADDLE {
        return PADDLE_BASE + b as u32 * PADDLES + (pad - PADDLE) as u32;
    }
    BIND_BASE + (face as u32 * SW_N as u32 + b as u32) * PADDLE as u32 + pad as u32
}

/// The Switch button a code [`pad_code`] gave says, `None` for any other code.
fn pad_code_button(c: u32) -> Option<usize> {
    if (PADDLE_BASE..PADDLE_BASE + SW_N as u32 * PADDLES).contains(&c) {
        return Some(((c - PADDLE_BASE) / PADDLES) as usize);
    }
    let pads = FACES as u32 * SW_N as u32 * PADDLE as u32;
    (BIND_BASE..BIND_BASE + pads).contains(&c).then(|| ((c - BIND_BASE) / PADDLE as u32 % SW_N as u32) as usize)
}

/// The input whose icon a text's code shows on this face (the keyboard's: a key; a code [`pad_code`] gave: its pad input,
/// a paddle's on every face), `None` for the Switch's own code or another face's.
fn input_shown(c: u32, face: i32, slots: &[(u8, u8)]) -> Option<i32> {
    if face == KEYBOARD {
        return slots.get(c.checked_sub(SLOT_BASE)? as usize).map(|&(_, key)| i32::from(key));
    }
    if (PADDLE_BASE..PADDLE_BASE + SW_N as u32 * PADDLES).contains(&c) {
        return Some(PADDLE + ((c - PADDLE_BASE) % PADDLES) as i32);
    }
    let at = c.checked_sub(BIND_BASE)?;
    (at / PADDLE as u32 / SW_N as u32 == face as u32).then(|| (at % PADDLE as u32) as i32)
}

/// The text of Switch button `b`'s icon as the game's own texts have it, with its end.
pub(crate) fn switch_icon(b: usize) -> [u8; 4] {
    let mut text = [0; 4];
    if let Some(c) = char::from_u32(SWITCH_CODE[b]) {
        c.encode_utf8(&mut text);
    }
    text
}

/// Whether the font has an icon for pad input `pad`: none bound has none, nor a paddle in a font built before theirs
/// ([`PADDLES_BUILT`]).
fn has_icon(pad: i32) -> bool {
    (0..PADDLE).contains(&pad) || (PADDLE..PAD_ART_N).contains(&pad) && PADDLES_BUILT.load(Ordering::Relaxed)
}

// ---- the ocarina's note line ----

/// The Switch buttons of the line under the ocarina's staff while it waits for a note ("Play a note", then these), in
/// its order: L, R, Y, X, A (the low D, F, B, the high D, A). Pressed for the notes, not as bound: the Ocarina note rows
/// decide which inputs play (host/nn_hid.c oc_notes, oc_pad_word).
const NOTE_LINE: [usize; 5] = [6, 7, 3, 2, 0];
/// Each of the line's notes' Ocarina note row ([`NOTE_ROW_PAD`]'s order: L, R, A, Y, X).
const NOTE_ROW: [usize; 5] = [0, 1, 3, 4, 2];
/// The line's icons are text panes of their own, `T_Icon_00` to `_04` (the hints' layouts, `PaGuideKeyOcarinaInput_00`
/// and `_01`: builder/crates/build-assets/src/prompts/layout.rs HINTS), each a text box of one icon: its pane's name
/// (a pointer to it); how far apart the game makes the five (one text box each, in the panes' order) is a text box's
/// size ([`box_fields`]).
const BOX_NAME: u64 = 0x108;

/// A text box's fields where the core's table puts them in this build (`ui.textBoxText`, `ui.textBoxBytes`,
/// `ui.textBoxSize`: game/sites/sites.toml): its text (a pointer to UTF-8), its text's bytes, and its size (a part's
/// boxes' step). `None` on a build that gives none: there the prompts leave the game's texts as it wrote them.
fn box_fields() -> Option<[u64; 3]> {
    use crate::locations::{Location, fields};
    fields([Location::ui_textBoxText, Location::ui_textBoxBytes, Location::ui_textBoxSize]).ok()
}

/// The Switch button a text's code is of (the Switch's own code, a keyboard slot's, a note line disc's or a code
/// [`text_code`] gave), `None` for any other code.
fn button_of(c: u32, slots: &[(u8, u8)]) -> Option<usize> {
    if let Some(b) = SWITCH_CODE.iter().position(|&s| s == c).or_else(|| note_code_button(c)) {
        return Some(b);
    }
    if (SLOT_BASE..SLOT_BASE + KEY_SLOTS as u32).contains(&c) {
        return slots.get((c - SLOT_BASE) as usize).map(|&(b, _)| usize::from(b)).filter(|&b| b < SW_N);
    }
    pad_code_button(c)
}

/// The face buttons' icons on the pause menu's Basic Controls picture, which is prepared once, at the start, for the
/// controller and the bindings of then: its face and their inputs, `None` for a button not on a face input (its label is
/// elsewhere on the picture).
#[derive(Debug, Clone, Copy)]
struct Picture {
    face: i32,
    inputs: [Option<i32>; 4],
}

impl Picture {
    const NONE: Self = Self { face: 0, inputs: [None; 4] };

    fn made(&self) -> bool {
        self.inputs.iter().any(Option::is_some)
    }

    /// The code the picture was prepared with for an input: it says no button.
    fn prepared(&self, input: i32) -> u32 {
        PAD_BASE + FACE_CODES * self.face as u32 + input as u32
    }

    /// The button a prepared code is of.
    fn button(&self, c: u32) -> Option<usize> {
        self.inputs.iter().position(|i| i.is_some_and(|i| self.prepared(i) == c))
    }

    /// The code button `b` shows now: its In play input's, a face button too, else as prepared.
    fn code(&self, b: usize) -> Option<u32> {
        let own = (*self.inputs.get(b)?)?;
        let input = crate::in_play::hint_input(b, false, false).filter(|i| (0..4).contains(i));
        Some(input.map_or_else(|| self.prepared(own), |i| pad_code(b, i, i, self.face)))
    }
}

/// The Basic Controls picture was prepared for this face and these pad inputs.
pub fn set_picture(face: i32, binds: &[i32; SW_N]) {
    let inputs = core::array::from_fn(|b| Some(binds[b]).filter(|i| (0..4).contains(i)));
    lock(&LIVE_FONT).picture = Picture { face, inputs };
}

/// The one icon a text of 3 bytes shows, `None` for any other text.
fn icon_of(text: [u8; 3]) -> Option<u32> {
    let mut code = None;
    rewrite(&mut { text }, |c| {
        code = Some(c);
        None
    });
    code
}

/// The slot `T_Icon_0<j>` names (a pane's name, its 10 bytes with the end), `None` for another name.
fn icon_slot(name: &[u8]) -> Option<usize> {
    (name.len() == 10 && name[..8] == *b"T_Icon_0" && name[9] == 0).then(|| usize::from(name[8].wrapping_sub(b'0')))
}

/// Which of the note line's icons a text box is ([`NOTE_LINE`]'s index): its pane `T_Icon_0<j>` showing that note's
/// button (`code`, its text's one icon), and the five boxes around it `T_Icon_00` to `_04` in order, each showing its
/// note's button, as the game has it or as the line shows it either way ([`note_code`]). A pane of that name in another
/// hint, showing other buttons, is left as bound. The box itself is the game's own, being laid out or drawn; the others
/// are guesses, read without faulting ([`crate::mem::copy`]): `lines`, the first boxes of the last two lines found (the
/// ocarina's hint and the scarecrow's may be up at once), kept only while the ocarina's wait they were found in is on
/// ([`crate::video::note_wait_now`]): its hint is up then, so their memory is still theirs. Once the wait is over the
/// hint may go and another be made in its memory, with panes of the same names (the game's hints share them), so from
/// then on a line is checked whole at each draw. A box of the line no longer showing its note forgets it.
fn note_box(box_: u64, code: u32, slots: &[(u8, u8)], lines: &mut NoteLines) -> Option<usize> {
    // (a disc's code says its note's button too, [`NOTE_CODE_BASE`])
    let shows = |k: usize, c: u32| button_of(c, slots) == Some(NOTE_LINE[k]);
    let mut name = [0u8; 10];
    guest::read_bytes(guest_u64(box_ + BOX_NAME)?, &mut name).ok()?;
    let j = icon_slot(&name).filter(|&j| j < NOTE_LINE.len())?;
    let [text_at, bytes_at, boxes_apart] = box_fields()?;
    let first = box_.checked_sub(j as u64 * boxes_apart)?;
    let wait = crate::video::note_wait_now();
    if lines.wait != wait {
        *lines = NoteLines { wait, first: [0; 2] };
    }
    let known = lines.first.iter().position(|&f| f == first);
    if !shows(j, code) {
        if let Some(i) = known {
            lines.first[i] = 0;
        }
        return None;
    }
    if known.is_some() {
        return Some(j);
    }
    let guessed = |k: usize| -> Option<()> {
        let b = first + k as u64 * boxes_apart;
        let mut name = [0u8; 10];
        if !crate::mem::copy_bytes(crate::mem::copy::<u64>(b, BOX_NAME)?, 0, &mut name) || icon_slot(&name) != Some(k) {
            return None;
        }
        let mut text = [0u8; 3];
        let at = crate::mem::copy::<u64>(b, text_at).filter(|&t| t != 0)?;
        if crate::mem::copy::<u32>(b, bytes_at)? != 3 || !crate::mem::copy_bytes(at, 0, &mut text) {
            return None;
        }
        shows(k, icon_of(text)?).then_some(())
    };
    (0..NOTE_LINE.len()).filter(|&k| k != j).try_for_each(guessed)?;
    if wait.is_some() {
        lines.first = [first, lines.first[0]];
    }
    Some(j)
}

/// The code of the note line's `j`th icon ([`NOTE_LINE`]) for this face and these controls: the input that plays its
/// note in the column the face shows (host/nn_hid.c oc_notes), its Ocarina note row's when the row has one there, else
/// its Switch button's as bound: on the keyboard face the row's key, on a pad face the row's pad input, a way of the
/// right stick shown as its disc and the N64's A (N64 ocarina button prompts', host/prompts_binds.c) as its own
/// ([`NOTE_CODE_BASE`]). Each code still says the note's Switch button, so every other text box drawing the same text
/// shows the button as bound: the game's one-icon texts are shared (#4349). `icons`: the note icons whose codes the font
/// written has (bit `i` icon `i`, [`note_icon`]); without one (a build without the keyboard face has no spare codes, one
/// older than an icon not that icon) a note on it shows its button as bound.
fn note_code(
    j: usize,
    icons: u8,
    face: i32,
    bind: &[i32; BINDS],
    mut key_slot: impl FnMut(usize, i32) -> Option<u32>,
) -> u32 {
    let b = NOTE_LINE[j];
    let (pad, key) = (bind[NOTE_ROW_PAD + NOTE_ROW[j]], bind[NOTE_ROW_KEY + NOTE_ROW[j]]);
    if face == KEYBOARD {
        if key != 0
            && let Some(s) = key_slot(b, key)
        {
            return s;
        }
    } else if let Some(i) = note_icon(pad) {
        if icons & 1 << i != 0 {
            return NOTE_CODE_BASE + (NOTE_ICONS * j + i) as u32;
        }
        if !NOTE_DISCS_SAID.load(Ordering::Relaxed) && !NOTE_DISCS_SAID.swap(true, Ordering::Relaxed) {
            host_sys::log::info(
                "prompts: this build's icon font has no codes for some of the ocarina's note icons (no keyboard face, or \
                 built before them): the note line shows those notes' buttons as bound",
            );
        }
    } else if pad >= 0 {
        return pad_code(b, pad, default_pad(face, bind, b), face);
    }
    button_code(b, b, face, bind, key_slot)
}

/// The note icon ([`NOTE_ICONS`]) of a note row's pad input: a way of the right stick's disc, or the N64's A, `None` for a
/// controller's own input.
fn note_icon(pad: i32) -> Option<usize> {
    use host_sys::bindings::{N64_A, RS_WAYS};
    if RS_WAYS.contains(&pad) {
        usize::try_from(pad - RS_WAYS.start()).ok()
    } else {
        (pad == N64_A).then_some(NOTE_ICONS - 1)
    }
}

/// The Switch button a note line icon's code says ([`NOTE_CODE_BASE`]), `None` for any other code.
fn note_code_button(c: u32) -> Option<usize> {
    (NOTE_CODE_BASE..NOTE_CODE_BASE + NOTE_CODES as u32)
        .contains(&c)
        .then(|| NOTE_LINE[(c - NOTE_CODE_BASE) as usize / NOTE_ICONS])
}

/// A text's codes (UTF-8; the prompts' are 3 bytes from U+E000 to U+FFFF) each made what `code` says; `true` when one
/// changed.
pub fn rewrite(s: &mut [u8], mut code: impl FnMut(u32) -> Option<u32>) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i + 2 < s.len() {
        if (s[i] != 0xEE && s[i] != 0xEF) || s[i + 1] & 0xC0 != 0x80 || s[i + 2] & 0xC0 != 0x80 {
            i += 1;
            continue;
        }
        let was = u32::from(s[i] & 0x0F) << 12 | u32::from(s[i + 1] & 0x3F) << 6 | u32::from(s[i + 2] & 0x3F);
        if let Some(c) = code(was).filter(|&c| c != was) {
            s[i] = (0xE0 | c >> 12) as u8;
            s[i + 1] = (0x80 | (c >> 6 & 0x3F)) as u8;
            s[i + 2] = (0x80 | (c & 0x3F)) as u8;
            changed = true;
        }
        i += 3;
    }
    changed
}

// ---- the font's cmap ----

fn rd16(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 2).map_or(0, |p| u32::from(p[0]) << 8 | u32::from(p[1]))
}
fn rd32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |p| u32::from_be_bytes([p[0], p[1], p[2], p[3]]))
}
fn wr16(b: &mut [u8], at: usize, v: u32) {
    if let Some(p) = b.get_mut(at..at + 2) {
        p.copy_from_slice(&(v as u16).to_be_bytes());
    }
}

/// A format 4 subtable's arrays: (its segments, where the ends, starts, deltas and range offsets begin); `None` when
/// they do not fit in `st`.
fn cmap4_arrays(st: &[u8]) -> Option<(usize, [usize; 4])> {
    let segs = (rd16(st, 6) / 2) as usize;
    if 14 + 8 * segs + 2 > st.len() {
        return None;
    }
    let ends = 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    Some((segs, [ends, starts, deltas, deltas + 2 * segs]))
}

/// The glyph of a code point in a format 4 subtable (`st`, its bytes), 0 none.
#[must_use]
pub fn cmap4_glyph(st: &[u8], code: u32) -> u32 {
    let Some((segs, [ends, starts, deltas, ranges])) = cmap4_arrays(st) else { return 0 };
    for i in 0..segs {
        if rd16(st, ends + 2 * i) < code {
            continue;
        }
        let start = rd16(st, starts + 2 * i);
        if start > code {
            return 0;
        }
        let ro = rd16(st, ranges + 2 * i) as usize;
        let delta = rd16(st, deltas + 2 * i);
        if ro == 0 {
            return (code + delta) & 0xFFFF;
        }
        let g = ranges + 2 * i + ro + 2 * (code - start) as usize;
        if g + 2 > st.len() {
            return 0;
        }
        let gid = rd16(st, g);
        return if gid != 0 { (gid + delta) & 0xFFFF } else { 0 };
    }
    0
}

/// A code point's own segment (one code, by idDelta alone) pointed at glyph `gid`; `false` when it has none.
pub fn cmap4_point(st: &mut [u8], code: u32, gid: u32) -> bool {
    let Some((segs, [ends, starts, deltas, ranges])) = cmap4_arrays(st) else { return false };
    for i in 0..segs {
        if rd16(st, starts + 2 * i) == code && rd16(st, ends + 2 * i) == code && rd16(st, ranges + 2 * i) == 0 {
            wr16(st, deltas + 2 * i, gid.wrapping_sub(code) & 0xFFFF);
            return true;
        }
    }
    false
}

/// The face's icons in one subtable: each Switch button's segment pointed at the face's icon of its pad input
/// (unbound: its default's; the keyboard face: the icon of its first key, if it has one), the d-pad's at the face's,
/// and the sticks' at the keyboard's for the movement keys now ([`stick_shows`]; a key without an icon: the game's
/// own) or the game's own; how many buttons bound.
fn cmap4_bind(st: &mut [u8], face: i32, bind: &[i32; BINDS]) -> i32 {
    if cmap4_arrays(st).is_none() {
        return 0;
    }
    let base = PAD_BASE + FACE_CODES * face as u32;
    let keys = face == KEYBOARD;
    let mut done = 0;
    for b in 0..SW_N {
        let k = if keys { bind[SW_N + b] } else { 0 };
        let kid = if k != 0 { cmap4_glyph(st, KEY_BASE + k as u32) } else { 0 };
        if kid != 0 && cmap4_point(st, SWITCH_CODE[b], kid) {
            done += 1;
            continue;
        }
        let pad = bind[b];
        let bound = has_icon(pad);
        let gid = cmap4_glyph(st, base + if bound { pad } else { default_pad(face, bind, b) } as u32);
        if gid != 0 && cmap4_point(st, SWITCH_CODE[b], gid) && bound && !keys {
            done += 1;
        }
    }
    for (k, &code) in STATIC_CODE.iter().enumerate() {
        let gid = cmap4_glyph(st, base + STATIC_AT + k as u32);
        if gid != 0 {
            cmap4_point(st, code, gid);
        }
    }
    let mv: [i32; 4] = core::array::from_fn(|m| if keys { bind[BUTTON_BINDS + m] } else { 0 });
    for (i, &code) in STICK_CODE.iter().enumerate() {
        // (a font built without the keyboard face has none of these: nothing changes)
        let mut gid = if keys { cmap4_glyph(st, stick_shows(i, &mv)) } else { 0 };
        if gid == 0 {
            gid = cmap4_glyph(st, STICK_GAME + i as u32);
        }
        if gid != 0 {
            cmap4_point(st, code, gid);
        }
    }
    done
}

/// The font's cmap table (its offset and length in `otf`), `None` without one; `Err` when its record is broken.
fn cmap_of(otf: &[u8]) -> Option<Result<(usize, usize), ()>> {
    cmap_in(otf, otf.len())
}

/// [`cmap_of`] from the font's first bytes (`dir`: its table directory, or more) and its length `n`.
fn cmap_in(dir: &[u8], n: usize) -> Option<Result<(usize, usize), ()>> {
    let otf = dir;
    if n < 12 || otf.len() < 12 {
        return None;
    }
    let tables = rd16(otf, 4) as usize;
    let mut t = 0;
    while t < tables && 12 + 16 * (t + 1) <= n && 12 + 16 * (t + 1) <= otf.len() {
        let rec = 12 + 16 * t;
        t += 1;
        if &otf[rec..rec + 4] != b"cmap" {
            continue;
        }
        let (off, len) = (rd32(otf, rec + 8) as usize, rd32(otf, rec + 12) as usize);
        if off > n || len > n - off || len < 4 {
            return Some(Err(()));
        }
        return Some(Ok((off, len)));
    }
    None
}

/// Each format 4 subtable of the cmap (`cmap`): its offset in it and its length.
fn cmap4_subtables(cmap: &[u8]) -> Vec<(usize, usize)> {
    let len = cmap.len();
    let mut v = Vec::new();
    let subs = rd16(cmap, 2) as usize;
    let mut s = 0;
    while s < subs && 4 + 8 * (s + 1) <= len {
        let so = rd32(cmap, 4 + 8 * s + 4) as usize;
        s += 1;
        // (so + 14 would wrap past 4 GB)
        if so > len || len - so < 14 || rd16(cmap, so) != 4 {
            continue;
        }
        let sl = rd16(cmap, so + 2) as usize;
        v.push((so, sl.min(len - so)));
    }
    v
}

/// Whether a format 4 subtable (`st`) has the paddles' icons.
fn cmap4_paddles(st: &[u8]) -> bool {
    cmap4_glyph(st, PAD_BASE + PADDLE as u32) != 0
}

/// Whether the decrypted font (`otf`, behind its 8-byte header) has the paddles' icons: what [`bind_font`] finds, for the
/// host to choose each control's input by before it binds the font (host/prompts.c `find_built`).
#[must_use]
pub fn font_has_paddles(otf: &[u8]) -> bool {
    let Some(Ok((off, len))) = cmap_of(otf) else { return false };
    let cmap = &otf[off..off + len];
    cmap4_subtables(cmap).last().is_some_and(|&(so, sn)| cmap4_paddles(&cmap[so..so + sn]))
}

/// The face and the controls into the decrypted font's format 4 subtables (`otf`: the font behind its 8-byte header);
/// how many buttons bound (the last subtable's).
pub fn bind_font(otf: &mut [u8], face: i32, bind: &[i32; BINDS]) -> i32 {
    let Some(Ok((off, len))) = cmap_of(otf) else { return 0 };
    let cmap = &mut otf[off..off + len];
    let mut seen: Vec<usize> = Vec::new();
    let mut done = 0;
    for (so, sn) in cmap4_subtables(cmap) {
        // (platforms 0 and 3 share one subtable)
        if seen.contains(&so) {
            continue;
        }
        if seen.len() < 8 {
            seen.push(so);
        }
        PADDLES_BUILT.store(cmap4_paddles(&cmap[so..so + sn]), Ordering::Relaxed);
        done = cmap4_bind(&mut cmap[so..so + sn], face, bind);
    }
    done
}

/// Each format 4 subtable of the decrypted font (`otf`): `code`'s own segment pointed at the glyph of `to`; `false`
/// when it has no glyph there (or `code` no segment of its own).
pub fn font_point(otf: &mut [u8], code: u32, to: u32) -> bool {
    let Some(Ok((off, len))) = cmap_of(otf) else { return false };
    cmap_point(&mut otf[off..off + len], code, to)
}

/// [`font_point`] in the font's cmap table alone.
fn cmap_point(cmap: &mut [u8], code: u32, to: u32) -> bool {
    let mut done = false;
    for (so, sn) in cmap4_subtables(cmap) {
        let st = &mut cmap[so..so + sn];
        let gid = cmap4_glyph(st, to);
        // (platforms 0 and 3 share one: the same written twice)
        if gid != 0 {
            done |= cmap4_point(st, code, gid);
        }
    }
    done
}

// ---- what the game runs with (the host's prompts.c sets it) ----

/// The font has been replaced since startup, or was served ready for it ([`font_start`]): the texts' codes are rewritten
/// from then on.
static FONT_READY: AtomicBool = AtomicBool::new(false);
/// The build drew the keyboard face.
static KEYBOARD_BUILT: AtomicBool = AtomicBool::new(false);
/// The font has the paddles' icons (each [`bind_font`] looks): one from a build before them, which a developer's runtime
/// may run over, does not, and a control on a paddle shows its default's icon there.
static PADDLES_BUILT: AtomicBool = AtomicBool::new(true);
/// The served font: its length (header included; 0 none served) and its first 64 bytes decrypted (the tables'
/// directory, which a binding leaves as is).
static FONT_SERVED: Mutex<(u32, [u8; 64])> = Mutex::new((0, [0; 64]));
/// Where the game keeps the served font, decrypted (behind its header), 0 not seen.
static FONT_AT: AtomicU64 = AtomicU64::new(0);
/// The last FreeType face found to be another font: its glyphs not looked at again.
static OTHER_FACE: AtomicU64 = AtomicU64::new(0);

struct LiveFont {
    /// The face and controls used to build the installed live font.
    installed: Option<(i32, [i32; BINDS])>,
    /// Each allocated keyboard code's Switch button (or `SW_N` + a stick icon) and key.
    slots: Vec<(u8, u8)>,
    /// The ocarina's note lines found ([`note_box`]).
    lines: NoteLines,
    /// The note icons whose codes the font written has pointed at them ([`NOTE_CODE_BASE`]; bit `i` icon `i`).
    note_icons: u8,
    /// The pause menu's Basic Controls picture.
    picture: Picture,
}

/// The ocarina's note lines found in a wait ([`note_box`]): the wait (`None`: none on, nothing kept) and their first
/// boxes, 0 none.
struct NoteLines {
    wait: Option<u32>,
    first: [u64; 2],
}

// Serializes font installation, keyboard slot writes and the text changes that use them.
static LIVE_FONT: Mutex<LiveFont> = Mutex::new(LiveFont {
    installed: None,
    slots: Vec::new(),
    lines: NoteLines { wait: None, first: [0; 2] },
    note_icons: 0,
    picture: Picture::NONE,
});
static SLOTS_FULL_SAID: AtomicBool = AtomicBool::new(false);
static NOTE_DISCS_SAID: AtomicBool = AtomicBool::new(false);

/// The host: the build drew the keyboard face (or not).
pub fn set_keyboard_built(on: bool) {
    KEYBOARD_BUILT.store(on, Ordering::Relaxed);
}

/// The host: the font served, `n` bytes with its header, `head` its first 64 bytes decrypted. The texts follow it at once
/// when it was made ready for them ([`font_start`]).
pub fn set_font_served(n: u32, head: &[u8; 64]) {
    *lock(&FONT_SERVED) = (n, *head);
    if lock(&LIVE_FONT).installed.is_some() {
        FONT_READY.store(true, Ordering::Release);
    }
}

/// Where the game keeps the served font (0 not found yet).
#[must_use]
pub fn font_at() -> u64 {
    FONT_AT.load(Ordering::Acquire)
}

/// Copy the live native prompt face for the overlay renderer. The fixed icon code points
/// are available across binding changes, even when the game remaps its own text.
pub fn guide_font() -> Option<Vec<u8>> {
    let _live = lock(&LIVE_FONT);
    let (n, head) = *lock(&FONT_SERVED);
    let n = usize::try_from(n.checked_sub(8)?).ok()?;
    if !(64..=4 * 1024 * 1024).contains(&n) || font_at() == 0 {
        return None;
    }
    let bytes = guest_read(font_at(), n)?;
    bytes.starts_with(&head).then_some(bytes)
}

/// The fixed glyph for an already resolved key or pad input in the native prompt face.
pub fn guide_icon(face: i32, input: i32) -> Option<char> {
    let code = if face == KEYBOARD && KEYBOARD_BUILT.load(Ordering::Relaxed) && (1..256).contains(&input) {
        KEY_BASE + u32::try_from(input).ok()?
    } else if (0..KEYBOARD).contains(&face) && has_icon(input) {
        PAD_BASE + FACE_CODES * u32::try_from(face).ok()? + u32::try_from(input).ok()?
    } else {
        return None;
    };
    char::from_u32(code)
}

/// The glyph of one of a pad face's fixed D-pad icons in the native prompt face: `way` 0 the whole D-pad, 1 its up and
/// down, 2 its left and right (`STATIC_CODE`'s order).
pub fn dpad_icon(face: i32, way: u32) -> Option<char> {
    if !(0..KEYBOARD).contains(&face) || way >= STATIC_CODE.len() as u32 {
        return None;
    }
    char::from_u32(PAD_BASE + FACE_CODES * u32::try_from(face).ok()? + STATIC_AT + way)
}

/// The guest bytes at `a` copied out, `None` when any may not be read.
fn guest_read(a: u64, n: usize) -> Option<Vec<u8>> {
    let mut v = vec![0u8; n];
    guest::read_bytes(a, &mut v).ok()?;
    Some(v)
}

fn guest_u64(a: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    guest::read_bytes(a, &mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

fn guest_u32(a: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    guest::read_bytes(a, &mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

/// Prepare the guest font's cmap change. A refresh probe only tests whether this can be applied.
fn guest_font_point(at: u64, n: usize, code: u32, to: u32, apply: bool) -> bool {
    let tables = guest_read(at, 12).map_or(0, |h| rd16(&h, 4) as usize);
    let Some(dir) = guest_read(at, n.min(12 + 16 * tables)) else { return false };
    let Some(Ok((off, len))) = cmap_in(&dir, n) else { return false };
    let Some(mut cmap) = guest_read(at + off as u64, len) else { return false };
    cmap_point(&mut cmap, code, to) && (!apply || guest::write_bytes(at + off as u64, &cmap).is_ok())
}

/// The code of Switch button `b` (or stick icon `b - SW_N`) on key `k` in a text, given out the first time and pointed
/// at the key's icon where the game keeps the font; `None` when the key has no icon, the font is not found, or all are
/// given out.
fn key_slot(slots: &mut Vec<(u8, u8)>, b: usize, k: i32, apply: bool) -> Option<u32> {
    if let Some(s) = slots.iter().position(|&(sb, sk)| usize::from(sb) == b && i32::from(sk) == k) {
        return Some(SLOT_BASE + s as u32);
    }
    let s = slots.len();
    let n = lock(&FONT_SERVED).0;
    let at = font_at();
    // (the slot lock held: the host's writes of the font, font_write, wait)
    if s < KEY_SLOTS
        && at != 0
        && guest_font_point(at, n.saturating_sub(8) as usize, SLOT_BASE + s as u32, KEY_BASE + k as u32, apply)
    {
        if apply {
            slots.push((b as u8, k as u8));
        }
        return Some(SLOT_BASE + s as u32);
    }
    // (said once: every text after asks again)
    if apply && s == KEY_SLOTS && !SLOTS_FULL_SAID.swap(true, Ordering::Relaxed) {
        host_sys::log::info(&format!(
            "prompts: the {KEY_SLOTS} codes for buttons on keys are all given out: a key bound from now on shows the \
             Switch's icon in texts until the next start"
        ));
    }
    None
}

/// Whether a live font has been installed and the HUD can use its text mapping.
#[must_use]
pub fn live_font_ready() -> bool {
    FONT_READY.load(Ordering::Acquire)
}

/// Check or rewrite the button codes of a native text box: its text in UTF-8 and its length where the core's table puts
/// them ([`box_fields`]; none on a build it gives none, and the box is left as it is). Applied to
/// one of the ocarina's note line's icons, it also puts the icon's pane in its place, whatever it returns.
fn text_update(box_: u64, apply: bool) -> bool {
    if !live_font_ready() {
        return false;
    }
    let Some([text_at, bytes_at, _]) = box_fields() else { return false };
    let (Some(text), Some(len)) = (guest_u64(box_ + text_at), guest_u32(box_ + bytes_at)) else { return false };
    if text == 0 || !(3..=65536).contains(&len) {
        return false;
    }
    let mut s = vec![0u8; len as usize];
    // (most texts have no icon (U+E000..: led by 0xEE or 0xEF), and no rewrite gives one: left without the lock)
    if guest::read_bytes(text, &mut s).is_err() || !s.iter().any(|&b| b == 0xEE || b == 0xEF) {
        return false;
    }
    // (read again with the lock held, into the same bytes: boxes on other threads share the text (#4349), and each
    // writes it under the lock)
    let mut live = lock(&LIVE_FONT);
    if guest::read_bytes(text, &mut s).is_err() {
        return false;
    }
    let Some((face, mut bind)) = live.installed else { return false };
    let built = KEYBOARD_BUILT.load(Ordering::Relaxed);
    // (only decode slots that existed before this rewrite. New slots are written to the same installed font.)
    let slots = live.slots.clone();
    // (the ocarina's note line shows the inputs that play each note: its Ocarina note row's)
    let icon = <[u8; 3]>::try_from(&s[..]).ok().and_then(icon_of);
    let note = icon.and_then(|c| note_box(box_, c, &slots, &mut live.lines));
    // (what tells the buttons of play shows the In play inputs that press them. Out of play the hint keeps what it shows,
    // as bound when it is new: the ocarina's, up before its wait begins, is not laid out again, and an icon changed then
    // is not drawn)
    let mut pictured = None;
    if note.is_none()
        && crate::in_play::moves_hints()
        && let Some((c, b)) = icon.and_then(|c| Some((c, button_of(c, &slots).or_else(|| live.picture.button(c))?)))
        && let Some(tells) = guest_u64(box_ + 8).and_then(tells_play_buttons)
    {
        let now = tells == Tells::InPlay;
        let input = if tells == Tells::Ring {
            RING_ICONS[b].store(box_, Ordering::Release);
            crate::in_play::ring_input(b, face == KEYBOARD)
        } else {
            crate::in_play::hint_input(b, face == KEYBOARD, now)
        };
        if tells == Tells::Picture && live.picture.made() {
            pictured = live.picture.code(b);
        } else if let Some(input) = input.and_then(|i| {
            if !now || crate::debug::flight_shortcut_ready() { Some(i) } else { input_shown(c, face, &slots) }
        }) {
            bind[if face == KEYBOARD { SW_N + b } else { b }] = input;
        }
    }
    // (and its icons are where the file has them for those: +8 the box's pane)
    if apply && note.is_some() && guest_u64(box_ + 8).is_some_and(crate::layouts::place_hint_icon) {
        mark_box(box_, crate::layout::menus::OVERLAY_DIRTY_TRANSFORM);
    }
    let icons = live.note_icons;
    rewrite(&mut s, |c| match note {
        _ if pictured.is_some() => pictured,
        Some(j) => Some(note_code(j, icons, face, &bind, |b, k| key_slot(&mut live.slots, b, k, apply))),
        None => text_code(c, face, &bind, built, &slots, |b, k| key_slot(&mut live.slots, b, k, apply)),
    }) && (!apply || guest::write_bytes(text, &s).is_ok())
}

/// Whether the HUD's owning layout pass needs to refresh its current text box for the installed font.
/// This does not change the textbox, the font or its keyboard slots.
#[must_use]
pub fn text_needs_refresh(box_: u64) -> bool {
    text_update(box_, false)
}

fn text_rewrite(box_: u64) -> bool {
    text_update(box_, true)
}

/// The box's status bits set (at +8, its pane, whose first word they are: 0x20000 laid out, 0x100000 drawn, 0x40 its
/// place), as the word after them allows.
fn mark_box(box_: u64, bits: u32) {
    let Some(status) = guest_u64(box_ + 8).filter(|&s| s != 0) else { return };
    let (Some(word), Some(allowed)) = (guest_u32(status), guest_u32(status + 4)) else { return };
    let _ = guest::write_bytes(status, &(word | (bits & allowed)).to_le_bytes());
}

/// The action ring's icons, by the button each is of: their text boxes, 0 until laid out.
static RING_ICONS: [AtomicU64; SW_N] = [const { AtomicU64::new(0) }; SW_N];

/// The ring has read its prompt: an icon that shows another input now is laid out again. The game lays a box out only
/// once it is marked, and one prompt after another on the same button ("Pick Up" then "Talk", each alone) marks none.
pub(crate) fn ring_icons_again() {
    for icon in &RING_ICONS {
        let box_ = icon.load(Ordering::Acquire);
        // (the ring's still: its layout may have been built again since)
        if box_ != 0
            && guest_u64(box_ + 8).and_then(tells_play_buttons) == Some(Tells::Ring)
            && text_needs_refresh(box_)
        {
            mark_box(box_, 0x20000 | 0x100000);
        }
    }
}

/// `text.boxLayout`: as the game lays a text box out (before it looks at the box's status: laid out now).
pub fn text_layout(box_: u64) {
    if text_rewrite(box_) {
        mark_box(box_, 0x20000);
    }
}

/// `text.boxDraw`: as the game draws a text box (each time it shows it): a box rewritten is laid out again at the next
/// update.
pub fn text_draw(box_: u64) {
    if text_rewrite(box_) {
        mark_box(box_, 0x20000 | 0x100000);
    }
}

/// `font.glyphRender`: as FreeType draws a glyph (`slot` its `FT_GlyphSlot`): the font the glyph is of (slot->face at
/// +8, the face's stream at +192: its base and size), the one served? Then where the game keeps it, decrypted
/// (FreeType and the text shaping read it there).
pub fn glyph(slot: u64) {
    let (n, head) = *lock(&FONT_SERVED);
    if font_at() != 0 || n == 0 {
        return;
    }
    let face = guest_u64(slot + 8).unwrap_or(0);
    if face == 0 || face == OTHER_FACE.load(Ordering::Relaxed) {
        return;
    }
    let Some(stream) = guest_u64(face + 192) else { return };
    let (Some(base), Some(size)) = (guest_u64(stream), guest_u64(stream.wrapping_add(8))) else {
        return; // (not readable yet: looked at again)
    };
    if size != u64::from(n) && size != u64::from(n) - 8 {
        // (another font: not looked at again while its glyphs follow each other)
        OTHER_FACE.store(face, Ordering::Relaxed);
        return;
    }
    // (a stream of the file's size may hold the font behind its 8-byte header, or from its start, as on native
    // Windows: the font's own head says which)
    let first = base.wrapping_add(if size == u64::from(n) { 8 } else { 0 });
    let mut unread = false;
    let mut at = 0;
    for a in [first, base] {
        let mut q = [0u8; 64];
        // (the whole font readable there, its first bytes the served font's)
        if host_sys::mem::range(a, u64::from(n) - 8).is_none() || guest::read_bytes(a, &mut q).is_err() {
            unread = true;
        } else if q == head {
            at = a;
            break;
        }
        if a == base {
            break;
        }
    }
    if at == 0 {
        if !unread {
            OTHER_FACE.store(face, Ordering::Relaxed); // (another font of that size)
        }
        return; // (else not readable yet: looked at again)
    }
    FONT_AT.store(at, Ordering::Release);
    host_sys::log::info(&format!("prompts: the font at {at:#x}: the icons in texts follow at once"));
}

/// The codes given out pointed at their icons in `otf`: the keyboard's (`slots`) and the note line's, whose icons the font
/// has for every note are returned (bit `i` icon `i`).
fn point_codes(otf: &mut [u8], slots: &[(u8, u8)]) -> u8 {
    for (s, &(_, k)) in slots.iter().enumerate() {
        font_point(otf, SLOT_BASE + s as u32, KEY_BASE + u32::from(k));
    }
    let mut icons = (1u8 << NOTE_ICONS) - 1;
    for c in 0..NOTE_CODES as u32 {
        let i = c % NOTE_ICONS as u32;
        if !font_point(otf, NOTE_CODE_BASE + c, DISC_BASE + i) {
            icons &= !(1 << i);
        }
    }
    icons
}

/// The font about to be served (`otf`: decrypted, behind its header) made ready for the texts to follow `face` and `bind`
/// from their first draw, once it is served ([`set_font_served`]). A font written later ([`font_write`]) changes the texts
/// already on screen, and a hint the game does not lay out again then shows no icon. The keyboard's codes are given
/// out here, as the font is not in the game's memory yet for [`key_slot`].
pub fn font_start(otf: &mut [u8], face: i32, bind: &[i32; BINDS]) {
    if !(0..FACES).contains(&face) {
        return;
    }
    let mut live = lock(&LIVE_FONT);
    if face == KEYBOARD {
        let slots = &mut live.slots;
        let mut give = |b: usize, k: i32| {
            let slot = (u8::try_from(b).ok()?, u8::try_from(k).ok()?);
            let s = slots.iter().position(|&s| s == slot).unwrap_or(slots.len());
            if s == slots.len() {
                if s == KEY_SLOTS {
                    return None;
                }
                slots.push(slot);
            }
            Some(SLOT_BASE + s as u32)
        };
        let built = KEYBOARD_BUILT.load(Ordering::Relaxed);
        for &c in SWITCH_CODE.iter().chain(&STICK_CODE) {
            let _ = text_code(c, face, bind, built, &[], &mut give);
        }
        for (b, k) in crate::in_play::button_keys() {
            let _ = give(b, k);
        }
    }
    live.note_icons = point_codes(otf, &live.slots);
    live.installed = Some((face, *bind));
}

/// What [`font_write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontWrite {
    /// Written: the texts follow from now on.
    Written,
    /// The game's memory there no longer holds the font (its tables' directory differs).
    Moved,
    /// Nothing to write over: the font not found, not readable, or of another length than the one served.
    None,
}

/// The host's new font (`otf`: decrypted, behind its header) written where the game keeps it, the keyboard's codes
/// given out kept on their keys and the note line's codes on their notes' icons ([`NOTE_CODE_BASE`]), when the font is still
/// there (its tables' directory, which a binding leaves as is).
pub fn font_write(otf: &mut [u8], face: i32, bind: &[i32; BINDS]) -> FontWrite {
    if !(0..FACES).contains(&face) {
        return FontWrite::None;
    }
    let mut live = lock(&LIVE_FONT);
    let n = lock(&FONT_SERVED).0;
    let at = font_at();
    if at == 0 || otf.len() + 8 != n as usize || otf.len() < 64 {
        return FontWrite::None;
    }
    let Some(q) = guest_read(at, 64).filter(|_| host_sys::mem::range(at, otf.len() as u64).is_some()) else {
        return FontWrite::None;
    };
    if q[..] != otf[..64] {
        return FontWrite::Moved;
    }
    let icons = point_codes(otf, &live.slots);
    if guest::write_bytes(at, otf).is_err() {
        return FontWrite::None;
    }
    live.installed = Some((face, *bind));
    live.note_icons = icons;
    live.lines.first = [0; 2];
    FONT_READY.store(true, Ordering::Release);
    FontWrite::Written
}

#[cfg(test)]
mod tests;
