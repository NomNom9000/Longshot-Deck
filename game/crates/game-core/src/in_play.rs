//! The In play controls: an input of the player's that jumps, rolls, attacks, puts away or talks while Link is in play,
//! and stays the button it is bound to everywhere else (menus, conversations, cutscenes, the ocarina).
//!
//! The game reads one button, A, for rolling, picking up, throwing, talking, opening and checking, and picks by what is
//! near. So an input can hold several rows here: the prompt the game shows now says which one a press is. A press is
//! decided as it goes down and kept until it is let go, so a jump never turns into a talk halfway through.
//!
//! Beside something A never rolls. With talking or picking up on an input of its own, the roll's press has the game find
//! nothing there while it lasts (the site `player.doAction`), so its A is the roll. No game memory is written.

use crate::controls::{self, Role};
use crate::flags::GameData;
use crate::layout::player::PLAYER_ACTOR;
use crate::lock;
use game_sites::{SiteCx, SiteFn};
use host_sys::time::now_ns;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};

/// The rows, in the order of their controls (`HOS_KEY_ACT_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Row {
    /// Jump.
    Jump,
    /// Roll; pick up and talk too, with no input on the rows for them.
    Roll,
    /// The sword.
    Sword,
    /// Put the sword away.
    PutAway,
    /// Talk, open and check.
    Talk,
    /// Pick up; set down what Link carries.
    PickUp,
}

/// How many rows there are.
pub const ROWS: usize = 6;

impl Row {
    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// The game's A and Y in the controller word (host/nn_hid.c's `B_A`, `B_Y`).
const A: u64 = 1;
const Y: u64 = 1 << 3;

/// The flag that names the prompt the game shows now ("Talk", "Open"; "Empty" for none).
const PROMPT: u32 = crate::layout::state_tap::FLAG_PROMPT;
/// The prompt beside a pot, a rock or grass.
const PICK_UP: &str = "Have";
/// The prompt of a finishing blow, which is the sword's.
const FATAL_BLOW: &str = "FatalBlow";

/// The site that keeps the game from finding anything beside Link.
const NOTHING_NEAR: &str = "player.doAction";
/// Until when the roll's press keeps it so, on the host's clock; 0 no roll.
static ROLLS_UNTIL: AtomicI64 = AtomicI64::new(0);
/// How long from the press: Link's update takes it a frame or two after it is read, and looks at no A held longer.
const ROLL_NS: i64 = 100_000_000;
/// What the game offered as that roll was pressed ([`offers`]): it offers nothing while the roll keeps it from looking.
static ROLLED_BESIDE: AtomicU8 = AtomicU8::new(0);

/// The first input of each row, the gamepad's then the keyboard's.
static INPUTS_NOW: Mutex<[[Option<i32>; ROWS]; 2]> = Mutex::new([[None; ROWS]; 2]);
/// The face button (A, B, X, Y: 0 to 3) on each of them.
static FACES_NOW: Mutex<[[Option<usize>; ROWS]; 2]> = Mutex::new([[None; ROWS]; 2]);
/// The face the last prompt went on: it stays there while the ring shows it out, once the game asks for none.
static LAST: Mutex<Option<usize>> = Mutex::new(None);

/// The first input of each row now, the gamepad's then the keyboard's (the bindings').
pub fn set_inputs(inputs: [[Option<i32>; ROWS]; 2]) {
    set(&INPUTS_NOW, inputs);
}

/// The face button (A, B, X, Y: 0 to 3) on each row's first input now, the gamepad's then the keyboard's.
pub fn set_faces(faces: [[Option<usize>; ROWS]; 2]) {
    set(&FACES_NOW, faces);
}

fn set<T: PartialEq + Copy>(table: &Mutex<T>, now: T) {
    if std::mem::replace(&mut *lock(table), now) != now {
        crate::action_prompt::read_again();
    }
}

/// The face button (A, B, X, Y: 0 to 3) the game's prompt on A goes on now, `None` where it stays: the one whose input
/// does it in play. `keyboard`: the prompts show the keyboard's keys.
#[must_use]
pub fn prompt_face(keyboard: bool) -> Option<usize> {
    if !moves_hints() {
        no_prompt_input();
        return None;
    }
    // (as the ring reads it: the flag itself is a frame behind, and the ring would draw the label on A first)
    let prompt = GameData::current()?.text_this_frame(PROMPT)?;
    if prompt == crate::layout::action_prompt::EMPTY {
        return *lock(&LAST);
    }
    let row = match prompt.as_str() {
        PICK_UP => Some(Row::PickUp),
        p if offers_talk(p) => Some(Row::Talk),
        _ => None,
    };
    let face = row.and_then(|row| row_face(done_by(row, keyboard), keyboard));
    set_prompt_row(face.unwrap_or(0), row);
    *lock(&LAST) = face;
    face
}

/// The face button the game's prompt on `button` (B, X, Y: 1 to 3) goes on now, `None` where it stays: "Finish" on the
/// input of the sword.
#[must_use]
pub fn other_prompt_face(button: usize, keyboard: bool) -> Option<usize> {
    if !crate::debug::flight_shortcut_ready() || plays_notes() {
        no_prompt_input();
        return None;
    }
    let row = row_of(button)?;
    let face = row_face(row, keyboard);
    set_prompt_row(face.unwrap_or(button), Some(row));
    face
}

/// The face button the ring's prompt is on and the row that does what it says, for [`ring_input`]: an input on no face
/// button (a shoulder, a key of its own) leaves the prompt on the game's button, and one that is a face button's second
/// would show its first.
static PROMPT_ROW: Mutex<Option<(usize, Row)>> = Mutex::new(None);

pub(crate) fn set_prompt_row(face: usize, row: Option<Row>) {
    *lock(&PROMPT_ROW) = row.map(|row| (face, row));
}

/// The ring shows its button's own input: a mod's prompt, or the game's out of play.
pub(crate) fn no_prompt_input() {
    set_prompt_row(0, None);
}

/// The input the ring's `button` (A, B, X, Y: 0 to 3) shows for the prompt on it, a gamepad's or a key with `keyboard`,
/// `None` for its own.
#[must_use]
pub(crate) fn ring_input(button: usize, keyboard: bool) -> Option<i32> {
    let (_, row) = (*lock(&PROMPT_ROW)).filter(|&(on, _)| on == button)?;
    row_input(done_by(row, keyboard), keyboard)
}

/// The row whose input does what `row` is for: the roll picks up and talks where that row has no input.
fn done_by(row: Row, keyboard: bool) -> Row {
    let rolls = matches!(row, Row::PickUp | Row::Talk) && row_input(row, keyboard).is_none();
    if rolls { Row::Roll } else { row }
}

/// Whether the prompts went from a gamepad's to the keyboard's or back since the last call, with a row bound: the
/// ring's prompt may be on another button there.
pub(crate) fn device_changed(keyboard: bool) -> bool {
    static KEYBOARD: AtomicBool = AtomicBool::new(false);
    moves_hints() && KEYBOARD.swap(keyboard, Ordering::AcqRel) != keyboard
}

fn row_input(row: Row, keyboard: bool) -> Option<i32> {
    lock(&INPUTS_NOW)[usize::from(keyboard)][row as usize]
}

fn row_face(row: Row, keyboard: bool) -> Option<usize> {
    lock(&FACES_NOW)[usize::from(keyboard)][row as usize]
}

/// The row that presses the game's `button` in play: B, X or Y's, 1 to 3.
fn row_of(button: usize) -> Option<Row> {
    match 1 << button {
        Y => Some(Row::Sword),
        b if b == controls::button(Role::Jump) => Some(Row::Jump),
        b if b == controls::button(Role::Cancel) => Some(Row::PutAway),
        _ => None,
    }
}

/// The input that presses the game's `button` (A, B, X, Y: 0 to 3) in play, for the hints of what the buttons do now
/// ("Dive", "Put Away", "Set Down"), or with empty hands without `now`: a gamepad's, or a key with `keyboard`. `None`
/// where no row has one: the button is pressed as it is bound, as every one is while the ocarina waits for notes (the
/// scarecrow's hint is one of these).
#[must_use]
pub fn hint_input(button: usize, keyboard: bool, now: bool) -> Option<i32> {
    if plays_notes() {
        return None;
    }
    let input = |rows: &[Row]| rows.iter().find_map(|&r| row_input(r, keyboard));
    match 1 << button {
        // (what Link carries is set down by what picks up, or by the roll where that has no input or puts it away)
        A if now && carrying() => input(&[Row::PickUp])
            .filter(|&i| !(carrying_from_bag() && input(&[Row::PutAway]) == Some(i)))
            .or_else(|| input(&[Row::Roll])),
        A => input(&[Row::Roll]),
        _ => input(&[row_of(button)?]),
    }
}

/// Whether a row has an input, so that a hint may show another than its button's.
#[must_use]
pub fn moves_hints() -> bool {
    lock(&INPUTS_NOW).iter().flatten().any(Option::is_some)
}

fn plays_notes() -> bool {
    crate::video::note_wait() == crate::video::NoteWait::Buttons
}

fn carrying() -> bool {
    crate::player::actor().is_some_and(crate::actors::carries)
}

fn carrying_from_bag() -> bool {
    crate::player::actor().is_some_and(crate::actors::carries_from_bag)
}

/// What a press can do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Now {
    /// Link is in play: no menu, event, load or note wait.
    pub playing: bool,
    /// The game offers something to talk to, open or check, and Link is not locked on to an enemy.
    pub talk: bool,
    /// The game offers to pick something up.
    pub pick_up: bool,
    /// Link has something in his hands.
    pub carrying: bool,
    /// What he has there goes back in the bag when put away.
    pub from_bag: bool,
    /// The roll can roll beside something: this game build has the site for it.
    pub rolls_beside: bool,
    /// The game's Swap Jump Controls is on.
    pub swapped: bool,
}

/// [`Now`] as the game is. Bounded reads: any thread.
#[must_use]
pub fn read() -> Now {
    if !crate::debug::flight_shortcut_ready() || plays_notes() {
        return Now::default();
    }
    // (another game build, without the flag: nothing would tell a talk from a jump)
    let Some(prompt) = GameData::current().and_then(prompt_shown) else { return Now::default() };
    let now = Now {
        playing: true,
        talk: offers_talk(&prompt) && !locked_on_enemy(),
        pick_up: prompt == PICK_UP,
        carrying: carrying(),
        from_bag: carrying_from_bag(),
        rolls_beside: game_sites::placed(NOTHING_NEAR),
        swapped: controls::jump_swapped().unwrap_or(false),
    };
    if rolling() { still_beside(now, ROLLED_BESIDE.load(Ordering::Acquire)) } else { now }
}

/// The prompt the ring shows, "" where it cannot be read; `None` when this game build has no such flag. The flag itself
/// is a frame behind the ring, and a press in that frame would not be what the label says.
fn prompt_shown(data: GameData) -> Option<String> {
    let flag = data.text_found(PROMPT)?;
    Some(data.text_this_frame(PROMPT).or(flag).unwrap_or_default())
}

/// What the game offers, a bit each.
fn offers(now: Now) -> u8 {
    u8::from(now.talk) | u8::from(now.pick_up) << 1
}

/// `now` with what the game `offered` as the roll was pressed: a pick up right after a roll is one.
fn still_beside(now: Now, offered: u8) -> Now {
    Now { talk: now.talk || offered & 1 != 0, pick_up: now.pick_up || offered & 2 != 0, ..now }
}

fn offers_talk(prompt: &str) -> bool {
    !matches!(prompt, "" | crate::layout::action_prompt::EMPTY | PICK_UP | FATAL_BLOW)
}

fn locked_on_enemy() -> bool {
    crate::player::target()
        .and_then(|t| crate::rules::actor_type(t.address))
        .is_some_and(|t| t.name.starts_with("Enemy_"))
}

/// What a press is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// The game's button, 0 none.
    pub button: u64,
    /// It is the roll beside something: the game is to find nothing there.
    pub rolls: bool,
}

/// The game's button a press of an input with `rows` (a bit a [`Row`]) is now: `None` where the input stays the button
/// it is bound to. `bound`: the rows that have an input, so that rolling does not talk or pick up in their place.
#[must_use]
pub fn press(rows: u32, now: Now, bound: u32) -> Option<Press> {
    let has = |r: Row| rows & r.bit() != 0;
    let apart = |r: Row| bound & r.bit() != 0;
    let plain = |button| Some(Press { button, rolls: false });
    if !now.playing {
        return None;
    }
    // (a Bombchu is put away by the input that puts away, though it sets down a pot)
    let puts_away = now.from_bag && has(Row::PutAway);
    if (now.talk && has(Row::Talk)) || ((now.pick_up || now.carrying) && has(Row::PickUp) && !puts_away) {
        return plain(A);
    }
    if has(Row::Jump) {
        return plain(controls::button_with(Role::Jump, now.swapped));
    }
    if has(Row::Sword) {
        return plain(Y);
    }
    if has(Row::PutAway) {
        return plain(controls::button_with(Role::Cancel, now.swapped));
    }
    if has(Row::Roll) {
        let beside = (now.talk && apart(Row::Talk)) || (now.pick_up && apart(Row::PickUp));
        let does_both = (now.talk && !apart(Row::Talk)) || (now.pick_up && !apart(Row::PickUp));
        // (with nothing offered it only rolls too: the game may offer what has its own input a frame after the press)
        let only = beside || (!does_both && (apart(Row::Talk) || apart(Row::PickUp)));
        return match (only && now.rolls_beside, beside) {
            (true, _) => Some(Press { button: A, rolls: true }),
            (false, true) => plain(0),
            (false, false) => plain(A),
        };
    }
    None
}

/// The presses a read began: a roll's keeps the game from finding anything beside Link, another A of these controls
/// ends that at once (a pick up right after a roll).
pub fn note_rolls(presses: &Presses) {
    for (press, now) in &presses.begun {
        if press.rolls {
            ROLLED_BESIDE.store(offers(*now), Ordering::Release);
            ROLLS_UNTIL.store(now_ns() + ROLL_NS, Ordering::Release);
        } else if press.button == A {
            ROLLS_UNTIL.store(0, Ordering::Release);
        }
    }
}

/// Whether a roll's press keeps the game from finding anything now: a recording holds it beside the buttons.
pub fn rolling() -> bool {
    let until = ROLLS_UNTIL.load(Ordering::Acquire);
    until != 0 && now_ns() < until
}

/// [`rolling`] as a recording had it at this read of the controllers.
pub fn play_rolling(rolls: bool) {
    ROLLS_UNTIL.store(if rolls { now_ns() + ROLL_NS } else { 0 }, Ordering::Release);
}

/// `player.doAction`: non-zero finds nothing beside Link.
fn on_do_action(cx: &mut SiteCx<'_, '_>) -> i32 {
    i32::from(rolling() && is_links(cx.guest().x(19), crate::player::actor()))
}

/// Whether the player object `player` is Link's, whose actor is `link` (Dark Link has one too).
fn is_links(player: u64, link: Option<u64>) -> bool {
    link.is_some() && PLAYER_ACTOR.read(player) == link
}

/// This module's engine callback, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[(NOTHING_NEAR, on_do_action)];

/// The most inputs the rows hold: six rows, two gamepad inputs and two keys each.
pub const INPUTS: usize = 24;

/// An input the rows hold, at one read of the controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Input {
    /// Which it is: a gamepad's code, or a key's.
    pub id: u32,
    /// The rows it is bound to, a bit each.
    pub rows: u32,
    /// Whether it is down.
    pub down: u32,
}

/// The presses under way.
#[derive(Debug, Default)]
pub struct Presses {
    held: Vec<(u32, Option<Press>)>,
    /// Those that went down at the last read, with what the game was then.
    begun: Vec<(Press, Now)>,
}

impl Presses {
    /// One read of the controllers: the game's buttons the rows press, and the inputs they take from the buttons they
    /// are bound to (a bit each, by place in `inputs`). `now` is asked only when an input is down.
    pub fn step(&mut self, inputs: &[Input], now: impl FnOnce() -> Now) -> (u64, u32) {
        self.begun.clear();
        self.held.retain(|(id, _)| inputs.iter().any(|i| i.id == *id && i.down != 0));
        if inputs.iter().all(|i| i.down == 0) {
            return (0, 0);
        }
        let now = now();
        let bound = inputs.iter().fold(0, |all, i| all | i.rows);
        let (mut buttons, mut taken) = (0, 0);
        for (at, input) in inputs.iter().enumerate().take(INPUTS).filter(|(_, i)| i.down != 0) {
            let button = match self.held.iter().find(|(id, _)| *id == input.id) {
                Some((_, button)) => *button,
                None => {
                    let button = press(input.rows, now, bound);
                    self.held.push((input.id, button));
                    self.begun.extend(button.map(|p| (p, now)));
                    button
                }
            };
            if let Some(Press { button, .. }) = button {
                taken |= 1 << at;
                // (a jump held as a menu opens presses nothing there)
                if now.playing {
                    buttons |= button;
                }
            }
        }
        (buttons, taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{B, X};
    use crate::flags::tests::text_changing;
    use crate::locations::Location;
    use host_sys::fake;

    const PLAY: Now = Now {
        playing: true,
        talk: false,
        pick_up: false,
        carrying: false,
        from_bag: false,
        rolls_beside: true,
        swapped: false,
    };
    const TALK: Now = Now { talk: true, ..PLAY };
    const POT: Now = Now { pick_up: true, ..PLAY };

    /// [`super::press`]'s button, with the Talk row on some input (`split`) or on none.
    fn press(rows: u32, now: Now, split: bool) -> Option<u64> {
        super::press(rows, now, if split { rows | Row::Talk.bit() } else { rows }).map(|p| p.button)
    }

    fn rows(r: &[Row]) -> u32 {
        r.iter().fold(0, |all, r| all | r.bit())
    }

    fn down(id: u32, r: &[Row]) -> Input {
        Input { id, rows: rows(r), down: 1 }
    }

    fn holds(at: Location, holder: u64, to: u64) {
        fake::map(holder, 0x1000);
        fake::write_u64(holder, holder + 0x100);
        fake::write_u64(holder + 0x100, to);
        crate::locations::fake::set(at, holder);
    }

    /// The game's prompt is `prompt` this frame, its flag a frame behind.
    fn game_asks(prompt: &str) {
        let data = text_changing(PROMPT, "Empty", prompt);
        crate::locations::fake::reset();
        holds(Location::flags_manager, 0x8100_0000, data.addr());
    }

    #[test]
    fn each_row_presses_the_games_button_for_it() {
        for (row, plain, swapped) in [(Row::Jump, X, B), (Row::Roll, A, A), (Row::Sword, Y, Y), (Row::PutAway, B, X)] {
            assert_eq!(press(rows(&[row]), PLAY, true), Some(plain), "{row:?}");
            assert_eq!(press(rows(&[row]), Now { swapped: true, ..PLAY }, true), Some(swapped), "{row:?} swapped");
        }
    }

    #[test]
    fn a_prompt_on_b_x_or_y_goes_where_its_row_is() {
        set_faces([[Some(0), Some(1), Some(2), Some(3), None, None], [None; ROWS]]);
        assert_eq!([1, 2, 3].map(row_of), [Some(Row::PutAway), Some(Row::Jump), Some(Row::Sword)]);
        assert_eq!(row_of(0), None, "A has several");
        assert_eq!(other_prompt_face(3, false), None, "not in play: as bound");
        fake::set_now(1);
        crate::session::note_player_seen();
        assert_eq!([1, 2, 3].map(|b| other_prompt_face(b, false)), [Some(3), Some(0), Some(2)], "Finish: the sword's");
        set_inputs([[None, None, Some(9), None, None, None], [None, Some(0x45), None, None, None, None]]);
        assert_eq!(
            (other_prompt_face(3, false), ring_input(2, false)),
            (Some(2), Some(9)),
            "the sword's input, on its button"
        );
        assert_eq!(ring_input(3, false), None, "the ring's other buttons: their own");
        assert_eq!(other_prompt_face(3, true), None, "no key on its row");
        assert_eq!(ring_input(3, true), None, "Finish: as bound, never the roll's key");
    }

    #[test]
    fn a_prompt_shows_an_input_that_is_no_face_button() {
        game_asks(PICK_UP);
        set_inputs([[None, Some(1), None, None, None, Some(9)], [None, Some(0x45), None, None, None, None]]);
        set_faces([[None, Some(0), None, None, None, None]; 2]);
        assert_eq!((prompt_face(false), ring_input(0, false)), (None, Some(9)), "a shoulder picks up: on A's place");
        assert_eq!(ring_input(0, true), Some(0x45), "the keyboard's prompts since: its key, not the shoulder's number");
        assert_eq!((prompt_face(true), ring_input(0, true)), (Some(0), Some(0x45)), "no key picks up: the roll's");
        assert!(device_changed(true) && !device_changed(true), "read again, once");
        assert!(device_changed(false));
        no_prompt_input();
        assert_eq!(ring_input(0, false), None, "a mod's prompt: its button's own");
        set_faces([[None; ROWS]; 2]);
        assert_eq!((prompt_face(false), ring_input(0, false)), (None, Some(9)), "no input on a face button");
        set_inputs([[None; ROWS]; 2]);
        assert_eq!((prompt_face(false), ring_input(0, false)), (None, None), "the game's own layout");
        assert!(!device_changed(true), "no row: the ring is left to the game");
    }

    #[test]
    fn a_hint_shows_the_input_that_presses_its_button() {
        text_changing(PROMPT, "Empty", PICK_UP);
        set_inputs([[Some(10), Some(11), Some(12), Some(13), Some(14), Some(15)], [None; ROWS]]);
        let hints = |keyboard| [0, 1, 2, 3, 4].map(|b| hint_input(b, keyboard, true));
        assert_eq!(hints(false), [Some(11), Some(13), Some(10), Some(12), None], "Dive, Put Away, Dash, the sword; L");
        assert_eq!(hints(true), [None; 5], "no key on a row: as bound");
        assert!(moves_hints());
        crate::video::force_note_wait_for_tests(crate::video::NoteWait::Buttons);
        assert_eq!(hints(false), [None; 5], "notes: as bound");
        crate::video::force_note_wait_for_tests(crate::video::NoteWait::Off);
        set_inputs([[None; ROWS]; 2]);
        assert_eq!(hints(false), [None; 5]);
        assert!(!moves_hints());
    }

    #[test]
    fn an_input_with_jump_and_talk_talks_only_with_a_prompt() {
        let both = rows(&[Row::Jump, Row::Talk]);
        assert_eq!(press(both, PLAY, true), Some(X));
        assert_eq!(press(both, TALK, true), Some(A));
        assert_eq!(
            press(rows(&[Row::Roll]), Now { rolls_beside: false, ..TALK }, true),
            Some(0),
            "a game build that cannot roll there: the roll does not talk"
        );
        assert_eq!(press(rows(&[Row::Roll]), TALK, false), Some(A), "no Talk row: the game's own A");
        assert_eq!(press(rows(&[Row::Talk]), PLAY, true), None, "nothing to talk to: the button it is bound to");
    }

    #[test]
    fn with_pick_up_on_another_input_the_roll_rolls_beside_a_pot() {
        let (roll, top) = (rows(&[Row::Roll]), rows(&[Row::PutAway, Row::PickUp]));
        let bound = roll | top | Row::Talk.bit();
        let on = |button, rolls| Some(Press { button, rolls });
        assert_eq!(super::press(top, POT, bound), on(A, false), "picks up");
        assert_eq!(super::press(top, PLAY, bound), on(B, false), "no pot: puts the sword away");
        assert_eq!(
            super::press(top, Now { carrying: true, ..PLAY }, bound),
            on(A, false),
            "sets down what it picked up"
        );
        let bombchu = Now { carrying: true, from_bag: true, ..PLAY };
        assert_eq!(super::press(top, bombchu, bound), on(B, false), "puts a Bombchu away");
        assert_eq!(super::press(Row::PickUp.bit(), bombchu, bound), on(A, false), "an input that only sets down");
        assert_eq!(super::press(roll, POT, bound), on(A, true));
        assert_eq!(super::press(roll, TALK, bound), on(A, true), "beside a person too");
        assert_eq!(super::press(roll, PLAY, bound), on(A, true), "nothing offered yet: never a late talk or pick up");
        for (own, offered, other) in [(Row::PickUp, POT, TALK), (Row::Talk, TALK, POT)] {
            let bound = roll | own.bit();
            assert_eq!(super::press(roll, PLAY, bound), on(A, true), "{own:?} alone: never a late one either");
            assert_eq!(super::press(roll, offered, bound), on(A, true), "{own:?} has its own input");
            assert_eq!(super::press(roll, other, bound), on(A, false), "the other has none: the roll does it");
        }
        assert_eq!(super::press(roll, PLAY, roll), on(A, false), "neither row: the game's own A");
        assert_eq!(super::press(roll, POT, roll), on(A, false), "no Pick up row: the roll picks up");
        assert_eq!(super::press(roll, Now { rolls_beside: false, ..POT }, bound), on(0, false), "never a pick up");
    }

    #[test]
    fn a_press_goes_by_the_prompt_the_ring_shows_this_frame() {
        let g = text_changing(PROMPT, "Empty", PICK_UP);
        assert_eq!(g.text(PROMPT).as_deref(), Some("Empty"), "the flag is a frame behind");
        assert_eq!(prompt_shown(g).as_deref(), Some(PICK_UP));
        let other = text_changing(PROMPT + 1, "Empty", PICK_UP);
        assert_eq!(prompt_shown(other), None, "a game build without the flag");
    }

    #[test]
    fn a_menu_an_event_or_the_ocarina_s_notes_are_not_play() {
        const EVENTS: u64 = 0x8102_0000;
        use crate::video::{NoteWait, force_note_wait_for_tests as note_wait};
        let _menus = crate::lock(&crate::menus::PAUSE_TESTS);
        crate::menus::forget_screens();
        game_asks(PICK_UP);
        fake::map(EVENTS, 0x1000);
        holds(Location::state_eventMgr, 0x8101_0000, EVENTS);
        fake::set_now(1);
        crate::session::note_player_seen();
        let now = read();
        assert!(now.playing && now.pick_up && !now.talk, "{now:?}");

        fake::write_u64(EVENTS + crate::layout::travel::EVENT_PLAYING.offset(), 1);
        assert_eq!(read(), Now::default(), "a cutscene, a conversation");
        fake::write_u64(EVENTS + crate::layout::travel::EVENT_PLAYING.offset(), 0);
        assert!(read().playing);

        note_wait(NoteWait::Buttons);
        assert_eq!(read(), Now::default(), "the ocarina's notes");
        note_wait(NoteWait::Off);

        crate::menus::note_screen(crate::layout::menus::PAUSE_SCREEN_VTABLE);
        assert_eq!(read(), Now::default(), "the pause menu");
        crate::menus::forget_screens();
        assert!(read().playing);
    }

    #[test]
    fn one_input_can_roll_talk_and_pick_up() {
        let all = rows(&[Row::Roll, Row::Talk, Row::PickUp]);
        let on = |now| super::press(all, now, all | Row::Jump.bit());
        assert_eq!(on(PLAY), Some(Press { button: A, rolls: true }), "a roll, never a late talk or pick up");
        for now in [TALK, POT, Now { carrying: true, ..PLAY }] {
            assert_eq!(on(now), Some(Press { button: A, rolls: false }), "{now:?}");
        }
    }

    #[test]
    fn only_links_player_object_finds_nothing() {
        fake::reset();
        let (player, link) = (0x8000_0000, 0x8001_0000);
        fake::map(player, 0x1000);
        assert!(PLAYER_ACTOR.write(player, link));
        assert!(is_links(player, Some(link)));
        assert!(!is_links(player, Some(link + 0x1000)), "another character's");
        assert!(!is_links(player, None), "Link not there");
    }

    #[test]
    fn a_roll_keeps_the_game_from_finding_a_pot_until_another_a() {
        let pads =
            |roll, top| [Input { down: roll, ..down(1, &[Row::Roll]) }, Input { down: top, ..down(3, &[Row::PickUp]) }];
        let rolling = || ROLLS_UNTIL.load(Ordering::Acquire) != 0;
        fake::set_now(1_000);
        let mut p = Presses::default();
        let mut read = |roll, top, now| {
            let got = p.step(&pads(roll, top), || now);
            note_rolls(&p);
            got
        };
        assert_eq!(read(1, 0, POT), (A, 1));
        assert!(rolling());
        assert_eq!(read(0, 0, POT), (0, 0));
        assert!(rolling(), "let go at once: Link's update may not have had it yet");
        assert_eq!(still_beside(PLAY, ROLLED_BESIDE.load(Ordering::Acquire)), POT, "the pot is still there");
        assert_eq!(read(0, 1, POT), (A, 2));
        assert!(!rolling(), "the pick up finds the pot");
        assert_eq!(read(1, 0, POT), (A, 1));
        fake::set_now(1_000 + ROLL_NS);
        assert!(!super::rolling(), "over: the game looks again");
        // (a replay's reads)
        play_rolling(true);
        assert!(super::rolling());
        play_rolling(false);
        assert!(!super::rolling());
    }

    #[test]
    fn out_of_play_or_unbound_an_input_is_its_own_button() {
        assert_eq!(press(rows(&[Row::Jump]), Now::default(), false), None);
        assert_eq!(press(0, PLAY, false), None);
        assert_eq!(Presses::default().step(&[], || panic!("nothing down: nothing read")), (0, 0));
    }

    #[test]
    fn a_press_keeps_its_meaning_until_it_is_let_go() {
        let mut p = Presses::default();
        let bottom = [down(0, &[Row::Jump, Row::Talk])];
        let up = [Input { down: 0, ..bottom[0] }];
        assert_eq!(p.step(&bottom, || PLAY), (X, 1));
        assert_eq!(p.step(&bottom, || TALK), (X, 1), "a jump stays a jump");
        assert_eq!(p.step(&bottom, Now::default), (0, 1), "a menu opened: neither the jump nor the button");
        assert_eq!(p.step(&up, || TALK), (0, 0));
        assert_eq!(p.step(&bottom, || TALK), (A, 1));
        assert_eq!(p.step(&up, || TALK), (0, 0));
        assert_eq!(p.step(&bottom, Now::default), (0, 0), "pressed in a menu");
        assert_eq!(p.step(&bottom, || PLAY), (0, 0), "still the menu's press");
    }

    #[test]
    fn a_prompt_goes_on_the_button_that_does_it() {
        set_inputs([[None, Some(1), None, None, Some(2), Some(3)], [None, Some(0x45), None, None, None, None]]);
        set_faces([[None, Some(2), None, None, Some(0), Some(1)], [None, Some(3), None, None, None, None]]);
        for (prompt, pad, key) in [("Have", Some(1), Some(3)), ("Talk", Some(0), Some(3)), ("FatalBlow", None, None)] {
            game_asks(prompt);
            assert_eq!([false, true].map(prompt_face), [pad, key], "{prompt}: no key of its own, the roll's");
        }
    }

    #[test]
    fn the_prompts_that_talk() {
        for p in ["Talk", "Open", "Check", "Grab"] {
            assert!(offers_talk(p), "{p}");
        }
        for p in ["", "Empty", "Have", "FatalBlow"] {
            assert!(!offers_talk(p), "{p}");
        }
    }
}
