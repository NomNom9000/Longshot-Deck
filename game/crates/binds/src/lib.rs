//! The controls' bindings: the gamepad inputs (by position, `HOS_PAD_*`) and the keys (Windows key codes) that press
//! each control, by the control's number (`HOS_SW_*`, then `HOS_KEY_*`, `gpu/vk/vk_api.h`).
//!
//! The game owns them (`longshot-game`'s `binds`): it loads the table from the settings file's `pad_<name>` and
//! `key_<name>` lines, changes it by these rules and writes the lines back with each change. The host
//! (`host/nn_hid.c`) only reads a copy ([`Slots`]). No state of its own, no I/O.

/// The controls.
pub const N: usize = 38;
/// The Switch's buttons, the first of them (`HOS_SW_N`).
pub const SWITCH_N: usize = 16;
/// The gamepad's inputs a control can take (`HOS_PAD_N`): 0 to `PAD_N - 1`.
pub const PAD_N: i32 = 21;

/// The controls by their number, each its setting's name after `bind_` and its lines' after `pad_` and `key_`.
pub const NAMES: [&str; N] = [
    "a",
    "b",
    "x",
    "y",
    "ls",
    "rs",
    "l",
    "r",
    "zl",
    "zr",
    "plus",
    "minus",
    "left",
    "up",
    "right",
    "down",
    "move_up",
    "move_down",
    "move_left",
    "move_right",
    "cam_up",
    "cam_down",
    "cam_left",
    "cam_right",
    "note_l",
    "note_r",
    "note_a",
    "note_y",
    "note_x",
    "walk",
    "toggle_hud",
    "sprint",
    "act_jump",
    "act_roll",
    "act_sword",
    "act_put_away",
    "act_talk",
    "act_pick_up",
];

pub mod chord;

/// The controls the rules name.
pub mod control {
    /// A.
    pub const A: usize = 0;
    /// B.
    pub const B: usize = 1;
    /// X.
    pub const X: usize = 2;
    /// Y.
    pub const Y: usize = 3;
    /// The left stick's press.
    pub const LS: usize = 4;
    /// ZL.
    pub const ZL: usize = 8;
    /// Plus.
    pub const PLUS: usize = 10;
    /// The first of the ocarina's note controls.
    pub const NOTE_FIRST: usize = 24;
    /// The last of them.
    pub const NOTE_LAST: usize = 28;
    /// Walk.
    pub const WALK: usize = 29;
    /// The HUD shortcut.
    pub const HUD: usize = 30;
    /// Sprint.
    pub const SPRINT: usize = 31;
    /// The first of the In play controls: jump, then roll, the sword, put away, talk and pick up.
    pub const ACT_FIRST: usize = 32;
    /// The last of them.
    pub const ACT_LAST: usize = 37;
}
use control::{A, ACT_FIRST, ACT_LAST, B, HUD, LS, NOTE_FIRST, NOTE_LAST, SPRINT, WALK, X, Y};

/// The gamepad's inputs the rules name (`HOS_PAD_*`).
pub mod pad {
    /// The bottom face button.
    pub const SOUTH: i32 = 0;
    /// The right face button.
    pub const EAST: i32 = 1;
    /// The left face button.
    pub const WEST: i32 = 2;
    /// The top face button.
    pub const NORTH: i32 = 3;
    /// The left stick's press.
    pub const LSTICK: i32 = 7;
    /// The right stick pushed up, the first of its four ways (up, down, left, right: `HOS_PAD_RS_*`), past the inputs
    /// every control takes ([`super::PAD_N`]): only the ocarina's notes take them ([`super::pad_takes`]).
    pub const RS_UP: i32 = 26;
    /// The right stick pushed down.
    pub const RS_DOWN: i32 = 27;
    /// The right stick pushed left.
    pub const RS_LEFT: i32 = 28;
    /// The right stick pushed right, the last of its ways.
    pub const RS_RIGHT: i32 = 29;
    /// The N64's A as an ocarina note's icon (`HOS_PAD_N64_A`, host/prompts_parts.h): a picture only, never an input,
    /// so no control binds it (N64 ocarina button prompts, host/prompts_binds.c).
    pub const N64_A: i32 = 30;
}

/// [`Table::faces`] over any reader of the gamepad slots (`pad(control, slot)`, -1 none).
pub fn faces_of(pad: impl Fn(usize, usize) -> i32) -> chord::Faces {
    let bit = |p: i32| u32::try_from(p).ok().filter(|&p| p < 32).map_or(0, |p| 1u32 << p);
    [A, B, X, Y].map(|c| bit(pad(c, 0)) | bit(pad(c, 1)))
}

/// [`Table::controls_pressed`] over any reader of the gamepad slots (`pad(control, slot)`, -1 none).
pub fn controls_pressed_of(raw: u32, pad: impl Fn(usize, usize) -> i32) -> u32 {
    let bit = |p: i32| u32::try_from(p).ok().filter(|&p| p < 32).map_or(0, |p| 1u32 << p);
    let raw = raw & !(bit(pad(HUD, 0)) | bit(pad(HUD, 1)));
    (0..SWITCH_N)
        .filter(|&c| [pad(c, 0), pad(c, 1)].into_iter().any(|p| raw & bit(p) != 0))
        .fold(0, |all, c| all | 1 << c)
}

/// The Windows key codes the rules name.
mod vk {
    pub const LBUTTON: u8 = 0x01;
    pub const RBUTTON: u8 = 0x02;
    pub const MBUTTON: u8 = 0x04;
    pub const XBUTTON1: u8 = 0x05;
    pub const XBUTTON2: u8 = 0x06;
    pub const TAB: u8 = 0x09;
    pub const SHIFT: u8 = 0x10;
    pub const CONTROL: u8 = 0x11;
    pub const CAPITAL: u8 = 0x14;
    pub const SPACE: u8 = 0x20;
    pub const LEFT: u8 = 0x25;
    pub const UP: u8 = 0x26;
    pub const RIGHT: u8 = 0x27;
    pub const DOWN: u8 = 0x28;
}

/// The keyboards the default keys are laid out for: 0 QWERTY, 1 AZERTY, 2 QWERTZ, 3 Dvorak, 4 Colemak (the Keyboard
/// layout setting's value less one; its Auto, 0, the system's keyboard).
pub const KEYBOARDS: usize = 5;

/// Each keyboard's keys at a US keyboard's letter keys: by the US letter (`A` first), the Windows key code the same
/// place gives on that keyboard. Windows names a letter key by the letter the layout puts on it, so the default keys,
/// written by their US places, are these codes on another keyboard. M keeps its letter on every keyboard: it opens the
/// map (minus), a key found by its name (AZERTY has a comma at the US M's place, and its M at the US semicolon's).
const PLACES: [[u8; 26]; KEYBOARDS] = [
    *b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    *b"QBCDEFGHIJKLMNOPARSTUVZXYW",
    *b"ABCDEFGHIJKLMNOPQRSTUVWXZY",
    // (Dvorak: the US Q, W, E and Z places hold ' , . and ;)
    [
        b'A', b'X', b'J', b'E', 0xBE, b'U', b'I', b'D', b'C', b'H', b'T', b'N', b'M', b'B', b'R', b'L', 0xDE, b'P',
        b'O', b'Y', b'G', b'K', 0xBC, b'Q', b'F', 0xBA,
    ],
    // (Colemak: the US P place holds ;)
    [
        b'A', b'B', b'C', b'S', b'F', b'T', b'D', b'H', b'U', b'N', b'E', b'I', b'M', b'K', b'Y', 0xBA, b'Q', b'P',
        b'R', b'G', b'L', b'V', b'W', b'X', b'J', b'Z',
    ],
];

/// A default key (a US keyboard's) as `keyboard` has it: a letter by its place, every other key as it is.
#[must_use]
pub fn key_on(keyboard: usize, code: u8) -> u8 {
    match PLACES.get(keyboard) {
        Some(places) if code.is_ascii_uppercase() => places[usize::from(code - b'A')],
        _ => code,
    }
}

/// The Switch's buttons on a Switch pad's own: their default inputs.
const PAD_DEFAULT: [i32; SWITCH_N] = [1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12];
/// The In play layouts by the setting's value: the inputs of jump, roll, the sword, put away, talk and pick up.
const IN_PLAY_LAYOUTS: [(i64, [i32; 6]); 3] = {
    use pad::{EAST, NORTH, SOUTH, WEST};
    [
        // the game's
        (0, [-1; 6]),
        // the action game's
        (1, [SOUTH, EAST, WEST, NORTH, SOUTH, NORTH]),
        // Adventure
        (3, [EAST, SOUTH, WEST, NORTH, SOUTH, SOUTH]),
    ]
};
const PC_FACE: [i32; 4] = [pad::SOUTH, pad::EAST, pad::WEST, pad::NORTH];

/// The default keys (those of totk-pc-recomp's docs/controls.md, github.com/valentderah/totk-pc-recomp, MIT): the
/// mouse's left button Y and right button ZL, WASD the left stick, the arrows or IJKL the camera, Caps Lock walk. Plus
/// is Tab alone: Enter is the key Steam Input's Desktop layout sends for a pad's A when the game is started outside
/// Steam, so every A press also opened the game's pause menu (#1992, #1563).
#[allow(clippy::byte_char_slices, reason = "a table of pairs of key codes, each pair written alike")]
const KEY_DEFAULT: [[u8; 2]; N] = [
    [b'E', 0],
    [vk::SHIFT, 0],
    [vk::SPACE, 0],
    [vk::LBUTTON, 0],
    [vk::CONTROL, 0],
    [b'C', 0],
    [b'Q', 0],
    [b'R', 0],
    [b'Z', vk::RBUTTON],
    [b'X', b'F'],
    [vk::TAB, 0],
    [b'M', 0],
    [b'1', 0],
    [b'2', 0],
    [b'3', 0],
    [b'4', 0],
    [b'W', 0],
    [b'S', 0],
    [b'A', 0],
    [b'D', 0],
    [vk::UP, b'I'],
    [vk::DOWN, b'K'],
    [vk::LEFT, b'J'],
    [vk::RIGHT, b'L'],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [vk::CAPITAL, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
    [0, 0],
];

/// Sprint's moves, as `sprint_auto_bind` holds them (`HOS_SPRINT_AUTO_*`): what turning Sprint on moved, so that
/// turning it off puts back no more than that.
const AUTO_KEY: u32 = 1;
const AUTO_B: u32 = 2;
const AUTO_PAD: u32 = 4;
const AUTO_LS_SHIFT: u32 = 3;
/// V, where B's Shift goes (by its place, as the default keys: [`Table::key_v`]).
const KEY_V: u8 = b'V';

/// `HOS_REBIND_ONE_KEY`: a key binds that slot alone, else slot 0 with the second key cleared.
pub const REBIND_ONE_KEY: u64 = 1 << 61;
/// `HOS_REBIND_PROBE`: only the conflicts are reported, nothing changes.
pub const REBIND_PROBE: u64 = 1 << 62;
/// `HOS_REBIND_SWAP`: each control that used the input gets the slot's old one.
pub const REBIND_SWAP: u64 = 1 << 63;

/// A set of inputs (`HOS_BIND_PAD`, `HOS_BIND_KEY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// The gamepad's: a `HOS_PAD_*` code, -1 none.
    Pad,
    /// The keyboard's and the mouse's: a Windows key code, 0 none.
    Key,
}

/// The bindings alone, as the host copies them (`game.h` `GameBinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots {
    /// Each control's gamepad inputs, -1 none.
    pub pad: [[i8; 2]; N],
    /// Each control's keys, 0 none.
    pub key: [[u8; 2]; N],
}

impl Slots {
    /// Control `i`'s inputs: the keyboard's with `keys`, else the gamepad's.
    fn inputs(&self, keys: bool, i: usize) -> [i32; 2] {
        if keys { self.key[i].map(i32::from) } else { self.pad[i].map(i32::from) }
    }

    /// The first input of each In play control, `None` for one with none: what the game's hints show for it. The
    /// keyboard's with `keys`, else the gamepad's.
    #[must_use]
    pub fn act_inputs(&self, keys: bool) -> [Option<i32>; ACT_LAST - ACT_FIRST + 1] {
        // (no input: a key's 0, a gamepad's -1)
        core::array::from_fn(|i| self.inputs(keys, ACT_FIRST + i).into_iter().find(|&c| c >= i32::from(keys)))
    }

    /// The game's face button (A, B, X, Y: 0 to 3) on each of [`act_inputs`](Self::act_inputs), `None` where it is on
    /// none of them: what the game's prompt for it shows.
    #[must_use]
    pub fn act_faces(&self, keys: bool) -> [Option<usize>; ACT_LAST - ACT_FIRST + 1] {
        self.act_inputs(keys)
            .map(|input| [A, B, X, Y].into_iter().find(|&f| input.is_some_and(|i| self.inputs(keys, f).contains(&i))))
    }
}

/// Whether a control takes gamepad inputs: all but the stick's and the camera's directions and Walk.
#[must_use]
pub fn has_pad(i: usize) -> bool {
    i < SWITCH_N || is_note(i) || is_act(i) || i == HUD || i == SPRINT
}

/// The ocarina's note controls: outside the sharing rules, one input can be a note and its other control at once.
fn is_note(i: usize) -> bool {
    (NOTE_FIRST..=NOTE_LAST).contains(&i)
}

/// The In play controls: outside the sharing rules too, an input is one of them while Link is in play and its other
/// control everywhere else.
fn is_act(i: usize) -> bool {
    (ACT_FIRST..=ACT_LAST).contains(&i)
}

/// The controls that trade gamepad inputs: the Switch's buttons and Sprint.
fn pad_swaps(i: usize) -> bool {
    i < SWITCH_N || i == SPRINT
}

/// The controls that take a key from each other.
fn key_swaps(i: usize) -> bool {
    !is_note(i) && !is_act(i) && i != HUD
}

fn takes_mouse(i: usize) -> bool {
    !is_note(i) && !is_act(i)
}

fn is_mouse(code: i32) -> bool {
    [vk::LBUTTON, vk::RBUTTON, vk::MBUTTON, vk::XBUTTON1, vk::XBUTTON2].iter().any(|&b| i32::from(b) == code)
}

/// Whether control `i` takes gamepad input `code`: every control with gamepad inputs takes the buttons, the triggers and
/// the paddles (0 to [`PAD_N`] - 1), and the ocarina's notes the right stick's ways too ([`pad::RS_UP`] to
/// [`pad::RS_RIGHT`]), which play them as the N64's C buttons did; while the ocarina waits for a note the stick is then
/// the notes', not the camera's (host/nn_hid.c oc_notes).
#[must_use]
pub fn pad_takes(i: usize, code: i32) -> bool {
    has_pad(i) && ((0..PAD_N).contains(&code) || (is_note(i) && (pad::RS_UP..=pad::RS_RIGHT).contains(&code)))
}

/// A pad code control `i`'s slot can hold, -1 none (`None`: not one).
fn pad_slot(i: usize, code: i32) -> Option<i8> {
    (code == -1 || pad_takes(i, code)).then(|| i8::try_from(code).ok()).flatten()
}

/// A line's number as C's `atoi` reads it: the leading digits, 0 when there are none.
fn atoi(text: &str) -> i64 {
    let t = text.trim_start();
    let (sign, t) = match t.strip_prefix('-') {
        Some(t) => (-1, t),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    sign * t
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| n.saturating_mul(10).saturating_add(i64::from(d - b'0')))
}

/// The controls' bindings and Sprint's moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    slots: Slots,
    /// What Sprint's layout moved (`sprint_auto_bind`).
    sprint_auto: u32,
    /// The keyboard the default keys are laid out for ([`KEYBOARDS`], `key_layout`).
    keyboard: usize,
    /// The default keys a layout left empty because a key the player chose was at their new place: a bit for each slot
    /// (`button * 2 + slot`), kept (`key_vacated`) so that the layout that ends the collision gives them back.
    vacated: u128,
}

impl Default for Table {
    fn default() -> Self {
        let mut slots = Slots { pad: [[-1; 2]; N], key: KEY_DEFAULT };
        for (i, (slot, code)) in slots.pad.iter_mut().zip(PAD_DEFAULT).enumerate() {
            slot[0] = pad_slot(i, code).unwrap_or(-1);
        }
        Self { slots, sprint_auto: 0, keyboard: 0, vacated: 0 }
    }
}

impl Table {
    /// The bindings for the host.
    #[must_use]
    pub fn slots(&self) -> &Slots {
        &self.slots
    }

    /// The table the settings file's lines make (`line`: a key's text, `None` for no line); what the file leaves out
    /// keeps its default. The second value: whether a file from before the Walk control gave its default key to
    /// another control, which keeps it (Walk then has none).
    #[must_use]
    pub fn from_lines(line: impl Fn(&str) -> Option<String>) -> (Self, bool) {
        let mut t = Self::default();
        if let Some(v) = line("key_layout")
            && let Ok(keyboard) = usize::try_from(atoi(&v))
            && keyboard < KEYBOARDS
        {
            t.keyboard = keyboard;
            t.slots.key = t.key_defaults();
        }
        let mut walk_named = false;
        let code = |i: usize, text: &str| {
            let n = atoi(text);
            let digits = text.trim_start().trim_start_matches(['+', '-']);
            let n = if digits.starts_with(|c: char| c.is_ascii_digit()) { n } else { -1 };
            i32::try_from(n).ok().filter(|&c| c >= 0).and_then(|c| pad_slot(i, c)).unwrap_or(-1)
        };
        // (an In play control takes no mouse click, in a file written by hand either)
        let key = |i: usize, text: &str| {
            u8::try_from(atoi(text)).ok().filter(|&k| !(is_act(i) && is_mouse(i32::from(k)))).unwrap_or(0)
        };
        for (i, name) in NAMES.iter().enumerate() {
            if has_pad(i)
                && let Some(v) = line(&format!("pad_{name}"))
            {
                let (a, b) = v.split_once(',').map_or((v.as_str(), None), |(a, b)| (a, Some(b)));
                t.slots.pad[i] = [code(i, a), b.map_or(-1, |b| code(i, b))];
            }
            if let Some(v) = line(&format!("key_{name}")) {
                let (a, b) = v.split_once(',').map_or((v.as_str(), None), |(a, b)| (a, Some(b)));
                t.slots.key[i] = [key(i, a), b.map_or(0, |b| key(i, b))];
                walk_named |= i == WALK;
            }
        }
        if let Some(v) = line("sprint_auto_bind")
            && let Ok(flags) = u32::try_from(atoi(&v))
            && i64::from(flags) < (i64::from(PAD_N) + 1) << AUTO_LS_SHIFT
        {
            t.sprint_auto = flags;
        }
        if let Some(v) = line("key_vacated")
            && let Ok(mask) = v.trim().parse::<u128>()
        {
            t.vacated = mask;
        }
        let walk = KEY_DEFAULT[WALK][0];
        let taken = !walk_named && t.slots.key.iter().enumerate().any(|(i, k)| i != WALK && k.contains(&walk));
        if taken {
            t.slots.key[WALK][0] = 0;
        }
        (t, taken)
    }

    /// The file's lines: `pad_<name>=<input>[,<second>]` for a control with gamepad inputs, `key_<name>=<first>,<second>`
    /// for every one, and `sprint_auto_bind` (empty text: no line, as for an In play control with no input).
    #[must_use]
    pub fn lines(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let auto = self.sprint_auto_valid(self.sprint_auto);
        out.push(("sprint_auto_bind".to_owned(), if auto == 0 { String::new() } else { auto.to_string() }));
        out.push(("key_layout".to_owned(), if self.keyboard == 0 { String::new() } else { self.keyboard.to_string() }));
        let vacated = self.vacated_valid();
        out.push(("key_vacated".to_owned(), if vacated == 0 { String::new() } else { vacated.to_string() }));
        for (i, name) in NAMES.iter().enumerate() {
            let unset = |keys| is_act(i) && self.slots.act_inputs(keys)[i - ACT_FIRST].is_none();
            if has_pad(i) {
                let [a, b] = self.slots.pad[i];
                let text = if b >= 0 { format!("{a},{b}") } else { a.to_string() };
                out.push((format!("pad_{name}"), if unset(false) { String::new() } else { text }));
            }
            let [a, b] = self.slots.key[i];
            out.push((format!("key_{name}"), if unset(true) { String::new() } else { format!("{a},{b}") }));
        }
        out
    }

    /// The input bound to a control's slot (0 or 1): a gamepad's code (-1 none), a key's (0 none).
    #[must_use]
    pub fn binding(&self, set: Set, button: usize, slot: usize) -> i32 {
        let none = if set == Set::Pad { -1 } else { 0 };
        if button >= N || slot > 1 {
            return none;
        }
        match set {
            Set::Pad => i32::from(self.slots.pad[button][slot]),
            Set::Key => i32::from(self.slots.key[button][slot]),
        }
    }

    fn pad(&self, button: usize, slot: usize) -> i32 {
        self.binding(Set::Pad, button, slot)
    }

    /// Where the game's A, B, X and Y are: each one's gamepad inputs, both slots (0 none). What a chord's `a`, `b`,
    /// `x` and `y` name, any one of them ([`chord`]).
    #[must_use]
    pub fn faces(&self) -> chord::Faces {
        faces_of(|button, slot| self.pad(button, slot))
    }

    /// The Switch's buttons the gamepads' inputs `raw` (a bit a `HOS_PAD_*`) press now, either slot: a bit each by the
    /// control's number (`HOS_SW_*`, the HID's order). An input that is the HUD shortcut's presses none, as in play
    /// (`host/nn_hid.c` `bound_pad_buttons`).
    #[must_use]
    pub fn controls_pressed(&self, raw: u32) -> u32 {
        controls_pressed_of(raw, |button, slot| self.pad(button, slot))
    }

    fn key(&self, button: usize, slot: usize) -> i32 {
        self.binding(Set::Key, button, slot)
    }

    /// Sprint's moves held to what the slots show now: binding swaps can undo them.
    fn sprint_auto_valid(&self, mut flags: u32) -> u32 {
        let keys = &self.slots.key;
        if keys[SPRINT][0] != vk::SHIFT {
            flags &= !AUTO_KEY;
        }
        // (B's move stands on its own: B goes back to Shift while B is still on V and no control the player chose has
        // Shift, Sprint's own automatic Shift aside)
        if keys[B][0] != self.key_v() {
            flags &= !AUTO_B;
        }
        if flags & AUTO_B != 0 {
            let chosen = keys.iter().enumerate().any(|(i, k)| {
                k.iter().enumerate().any(|(s, &c)| c == vk::SHIFT && !(i == SPRINT && s == 0 && flags & AUTO_KEY != 0))
            });
            if chosen {
                flags &= !AUTO_B;
            }
        }
        let alternate = i32::try_from(flags >> AUTO_LS_SHIFT).unwrap_or(i32::MAX) - 1;
        if alternate >= PAD_N
            || alternate == pad::LSTICK
            || self.pad(SPRINT, 0) != pad::LSTICK
            || self.pad(LS, 0) != alternate
            || self.pad(LS, 1) != -1
        {
            flags &= AUTO_KEY | AUTO_B;
        }
        if flags & AUTO_PAD != 0 { flags } else { flags & (AUTO_KEY | AUTO_B) }
    }

    /// One slot set. A gamepad input already bound to a slot trades places with the input being replaced; into an
    /// empty slot it is taken only from a control that keeps another input (none left without one). A key is taken
    /// from the other controls. The ocarina's notes and the HUD shortcut are outside these rules. `code` -1 (pad) or 0
    /// (key) clears the slot. What the slot cannot take changes nothing.
    pub fn set(&mut self, set: Set, button: usize, slot: usize, code: i32) {
        if button >= N || slot > 1 {
            return;
        }
        match set {
            Set::Pad => {
                let Some(new) = pad_slot(button, code) else { return };
                if pad_swaps(button) && code >= 0 && code != self.pad(button, slot) {
                    let old = self.slots.pad[button][slot];
                    let only = |i: usize, k: usize| {
                        pad_swaps(i) && self.slots.pad[i][k] == new && self.slots.pad[i][1 - k] < 0
                    };
                    if old < 0 && (0..N).any(|i| (0..2).any(|k| only(i, k))) {
                        return;
                    }
                    for i in (0..N).filter(|&i| pad_swaps(i)) {
                        for k in 0..2 {
                            if self.slots.pad[i][k] != new {
                                continue;
                            }
                            if old >= 0 {
                                self.slots.pad[i][k] = old;
                            } else if k == 0 {
                                self.slots.pad[i] = [self.slots.pad[i][1], -1];
                            } else {
                                self.slots.pad[i][1] = -1;
                            }
                        }
                    }
                }
                self.slots.pad[button][slot] = new;
            }
            Set::Key => {
                let Ok(new) = u8::try_from(code) else { return };
                if !takes_mouse(button) && is_mouse(code) {
                    return; // (a note or an In play control is a key or a pad button, never a mouse click)
                }
                if key_swaps(button) && new != 0 {
                    for (_, keys) in self.slots.key.iter_mut().enumerate().filter(|(i, _)| key_swaps(*i)) {
                        for k in keys {
                            if *k == new {
                                *k = 0;
                            }
                        }
                    }
                }
                self.slots.key[button][slot] = new;
                // (an edit owns the slot: no layout gives it back)
                self.vacated &= !(1 << (button * 2 + slot));
            }
        }
        let mut flags = self.sprint_auto_valid(self.sprint_auto);
        // (an explicit edit owns the slot even if its value did not change)
        if set == Set::Pad && (button == SPRINT || button == LS) {
            flags &= AUTO_KEY | AUTO_B;
        }
        if set == Set::Key && slot == 0 {
            if button == SPRINT {
                flags &= !AUTO_KEY;
            }
            if button == B {
                flags &= !AUTO_B;
            }
        }
        self.sprint_auto = flags;
    }

    /// A rebind that asks first: `code` bound to a control's slot when the controls that use it already are those
    /// `approved` names (a bit each; none used: 0). Returns whether it bound, and the controls that use it. The flags
    /// [`REBIND_PROBE`] (report only: true when none uses it), [`REBIND_SWAP`] (each of them gets the slot's old input)
    /// and [`REBIND_ONE_KEY`] come in `approved`'s top bits.
    pub fn rebind(&mut self, set: Set, button: usize, slot: usize, code: i32, approved: u64) -> (bool, u64) {
        let takes = match set {
            Set::Pad => button < N && pad_takes(button, code),
            Set::Key => button < N && (1..=255).contains(&code) && (takes_mouse(button) || !is_mouse(code)),
        };
        if !takes || slot > 1 {
            return (false, 0);
        }
        let shared = match set {
            Set::Pad => !pad_swaps(button),
            Set::Key => !key_swaps(button),
        };
        let uses = |t: &Self, i: usize| t.binding(set, i, 0) == code || t.binding(set, i, 1) == code;
        let swaps = |i: usize| if set == Set::Pad { pad_swaps(i) } else { key_swaps(i) };
        let mut conflicts = 0u64;
        if !shared {
            for i in (0..N).filter(|&i| i != button && swaps(i) && uses(self, i)) {
                conflicts |= 1 << i;
            }
        }
        let rows = approved & !(REBIND_PROBE | REBIND_SWAP | REBIND_ONE_KEY);
        let probe = approved & REBIND_PROBE != 0;
        if probe || (conflicts != 0 && conflicts != rows) {
            return (probe && conflicts == 0, conflicts);
        }
        let one_key = approved & REBIND_ONE_KEY != 0;
        let key_slot = if one_key { slot } else { 0 };
        let old = self.binding(set, button, if set == Set::Pad { slot } else { key_slot });
        let had_old = if set == Set::Pad { old >= 0 } else { old > 0 };
        let swapped = approved & REBIND_SWAP != 0 && conflicts != 0 && had_old && old != code;
        let taken = |i: usize| conflicts >> i & 1 != 0;
        if swapped {
            for i in (0..N).filter(|&i| i != button && taken(i)) {
                for k in 0..2 {
                    if self.binding(set, i, k) != code {
                        continue;
                    }
                    match set {
                        Set::Pad => self.slots.pad[i][k] = i8::try_from(old).unwrap_or(-1),
                        Set::Key => self.slots.key[i][k] = u8::try_from(old).unwrap_or(0),
                    }
                }
            }
            match set {
                Set::Pad => self.set(set, button, slot, -1), // (so `set`'s own swap finds nothing to move)
                Set::Key => self.slots.key[button][key_slot] = 0,
            }
        }
        match set {
            Set::Pad => {
                for i in (0..N).filter(|&i| !swapped && taken(i)) {
                    if self.pad(i, 0) == code {
                        let alternate = self.pad(i, 1);
                        self.set(Set::Pad, i, 0, -1);
                        self.set(Set::Pad, i, 1, -1);
                        if alternate >= 0 && alternate != code {
                            self.slots.pad[i][0] = i8::try_from(alternate).unwrap_or(-1);
                        }
                    } else {
                        self.set(Set::Pad, i, 1, -1);
                    }
                }
                // (moving between slots of the same control also leaves only one copy)
                if !shared && self.pad(button, 1 - slot) == code {
                    self.set(Set::Pad, button, 1 - slot, -1);
                }
                self.set(set, button, slot, code);
            }
            Set::Key if one_key => {
                if self.key(button, 1 - slot) == code {
                    self.set(set, button, 1 - slot, 0);
                }
                self.set(set, button, slot, code);
            }
            Set::Key => {
                // (the Controls grid's one key cell: the key alone)
                self.set(set, button, 0, code);
                self.set(set, button, 1, 0);
            }
        }
        (true, conflicts)
    }

    /// A control's default inputs with the Sprint setting at `sprint`: (the pad's, the first key, the second).
    fn defaults_of(&self, button: usize, sprint: bool, pc_layout: bool) -> (i32, i32, i32) {
        let mut primary = if button < SWITCH_N { PAD_DEFAULT[button] } else { -1 };
        if pc_layout && let Some(input) = PC_FACE.get(button) {
            primary = *input;
        }
        let [mut first, second] = self.key_defaults()[button].map(i32::from);
        let shift = i32::from(vk::SHIFT);
        if sprint && button == SPRINT {
            primary = pad::LSTICK;
            first = shift;
        }
        if sprint && button == B {
            let moved = self.sprint_auto_valid(self.sprint_auto) & AUTO_B != 0;
            if moved || self.key(SPRINT, 0) == shift || self.key(SPRINT, 1) == shift {
                first = i32::from(self.key_v());
            }
        }
        if sprint && button == LS && (self.pad(SPRINT, 0) == pad::LSTICK || self.pad(SPRINT, 1) == pad::LSTICK) {
            primary = -1;
        }
        (primary, first, second)
    }

    /// Whether a control's inputs are its defaults.
    #[must_use]
    pub fn is_default(&self, button: usize, sprint: bool, pc_layout: bool) -> bool {
        if button >= N {
            return true;
        }
        let (primary, first, second) = self.defaults_of(button, sprint, pc_layout);
        self.pad(button, 0) == primary
            && self.pad(button, 1) == -1
            && self.key(button, 0) == first
            && self.key(button, 1) == second
    }

    /// One control's inputs back to its defaults, each slot set as an edit sets it.
    pub fn reset(&mut self, button: usize, sprint: bool, pc_layout: bool) {
        if button >= N {
            return;
        }
        let (primary, first, second) = self.defaults_of(button, sprint, pc_layout);
        if has_pad(button) {
            self.set(Set::Pad, button, 1, -1);
            self.set(Set::Pad, button, 0, primary);
        }
        self.set(Set::Key, button, 0, first);
        self.set(Set::Key, button, 1, second);
    }

    /// Every control back to its defaults (the Controls page's Reset to defaults): with Sprint on, its layout again.
    pub fn reset_all(&mut self, sprint: bool) {
        let keyboard = self.keyboard;
        *self = Self::default();
        self.keyboard = keyboard;
        self.slots.key = self.key_defaults();
        if sprint {
            self.sprint_layout(true);
        }
    }

    /// Sprint turned on: it gets Shift and the left stick's press where they are still the defaults' (Shift on B, which
    /// moves to V when no control has V; the press on LS, which keeps its other input), and only when Sprint has none of
    /// its own. Off: those go back to B and LS. A control the player rebound is left as it is.
    pub fn sprint_layout(&mut self, on: bool) {
        let mut moved = self.sprint_auto_valid(self.sprint_auto);
        let shift = i32::from(vk::SHIFT);
        let key_v = self.key_v();
        let v = i32::from(key_v);
        let used = |t: &Self, code: u8| t.slots.key.iter().any(|k| k.contains(&code));
        if on {
            if self.key(SPRINT, 0) == 0 && self.key(SPRINT, 1) == 0 {
                if self.key(B, 0) == shift && !used(self, key_v) {
                    self.set(Set::Key, B, 0, v);
                    moved |= AUTO_B;
                }
                if !used(self, vk::SHIFT) {
                    self.set(Set::Key, SPRINT, 0, shift);
                    moved |= AUTO_KEY;
                }
            }
            if self.pad(SPRINT, 0) < 0 && self.pad(SPRINT, 1) < 0 && self.pad(LS, 0) == pad::LSTICK {
                let other = self.pad(LS, 1); // (LS's Input 2 moves into its Input 1)
                self.set(Set::Pad, LS, 1, -1);
                self.set(Set::Pad, LS, 0, other);
                self.set(Set::Pad, SPRINT, 0, pad::LSTICK);
                if self.pad(SPRINT, 0) == pad::LSTICK {
                    moved |= AUTO_PAD | (u32::try_from(other + 1).unwrap_or(0) << AUTO_LS_SHIFT);
                }
            }
            self.sprint_auto = self.sprint_auto_valid(moved);
            return;
        }
        if moved & AUTO_B != 0 {
            self.set(Set::Key, B, 0, shift); // (taken from Sprint; V is free again)
        } else if moved & AUTO_KEY != 0 {
            self.set(Set::Key, SPRINT, 0, 0);
        }
        if moved & AUTO_PAD != 0 {
            let other = self.pad(LS, 0);
            self.set(Set::Pad, SPRINT, 0, -1);
            self.set(Set::Pad, LS, 0, pad::LSTICK);
            if other >= 0 {
                self.set(Set::Pad, LS, 1, other);
            }
        }
        self.sprint_auto = 0;
    }

    /// A Layout preset's inputs bound: 0 to 2 the face buttons (Nintendo, Xbox / PC, Swap Face), 3 every button the
    /// Switch pad's own. Another value binds nothing.
    pub fn apply_preset(&mut self, preset: i64) {
        const WANT: [[i32; 4]; 3] =
            [[pad::EAST, pad::SOUTH, pad::NORTH, pad::WEST], PC_FACE, [pad::SOUTH, pad::EAST, pad::NORTH, pad::WEST]];
        let wanted: Vec<(usize, i32)> = match preset {
            0..=2 => [A, B, X, Y].into_iter().zip(WANT[usize::try_from(preset).unwrap_or(0)]).collect(),
            3 => (0..SWITCH_N).zip(PAD_DEFAULT).collect(),
            _ => return,
        };
        // (again while a button is not the preset's: an empty Input 1 stays as it is when the input asked for is
        // another button's only one, and that button may take its own new input later in the same pass)
        for _ in 0..wanted.len() {
            let mut done = true;
            for &(button, code) in &wanted {
                if self.pad(button, 0) != code {
                    self.set(Set::Pad, button, 0, code);
                    done = false;
                }
            }
            if done {
                break;
            }
        }
    }

    /// The In play layout's inputs bound on the gamepad ([`IN_PLAY_LAYOUTS`]): the game's (0) clears the keys too, the
    /// others leave them alone. Another value binds nothing.
    pub fn apply_in_play(&mut self, layout: i64) {
        let Some((_, inputs)) = IN_PLAY_LAYOUTS.iter().find(|(l, _)| *l == layout) else { return };
        for (i, &input) in (ACT_FIRST..=ACT_LAST).zip(inputs) {
            self.slots.pad[i] = [pad_slot(i, input).unwrap_or(-1), -1];
            if layout == 0 {
                self.slots.key[i] = [0; 2];
            }
        }
    }

    /// The In play layout the bindings make now: one of [`IN_PLAY_LAYOUTS`], else 2, Custom (as the game's
    /// with a key on a row is).
    #[must_use]
    pub fn detect_in_play(&self) -> i64 {
        let pads = |inputs: &[i32; 6]| (ACT_FIRST..).zip(inputs).all(|(i, &c)| self.slots.inputs(false, i) == [c, -1]);
        let keys = self.slots.act_inputs(true) != [None; 6];
        IN_PLAY_LAYOUTS.iter().find(|(l, inputs)| pads(inputs) && !(*l == 0 && keys)).map_or(2, |(l, _)| *l)
    }

    /// The Layout preset the bindings make now: 0 Nintendo, 1 Xbox / PC, 2 Swap Face, 3 Switch 2 Pro (every button the
    /// pad's own, the Switch's prompts, a preset other than Nintendo chosen: `now`), 4 Custom. `prompts` the Button
    /// prompts setting (1 Switch).
    #[must_use]
    pub fn detect_preset(&self, prompts: i64, now: i64) -> i64 {
        let faces = [A, B, X, Y].map(|b| self.pad(b, 0));
        if faces == [pad::EAST, pad::SOUTH, pad::NORTH, pad::WEST] {
            let own = prompts == 1 && now != 0 && (0..SWITCH_N).all(|i| self.pad(i, 0) == PAD_DEFAULT[i]);
            return if own { 3 } else { 0 };
        }
        if faces == PC_FACE {
            return 1;
        }
        if faces == [pad::SOUTH, pad::EAST, pad::NORTH, pad::WEST] {
            return 2;
        }
        4
    }

    /// Sprint's moves (`HOS_BIND_SPRINT_AUTO`), held to what the slots show.
    #[must_use]
    pub fn sprint_auto(&self) -> u32 {
        self.sprint_auto_valid(self.sprint_auto)
    }

    /// The keyboard the default keys are laid out for ([`KEYBOARDS`]).
    #[must_use]
    pub fn keyboard(&self) -> usize {
        self.keyboard
    }

    /// The default keys on this table's keyboard.
    fn key_defaults(&self) -> [[u8; 2]; N] {
        KEY_DEFAULT.map(|keys| keys.map(|code| key_on(self.keyboard, code)))
    }

    /// The slots a layout left empty that are still empty (a bit each, `button * 2 + slot`).
    fn vacated_valid(&self) -> u128 {
        (0..N * 2)
            .filter(|&i| self.vacated >> i & 1 != 0 && self.slots.key[i / 2][i % 2] == 0)
            .fold(0, |mask, i| mask | 1 << i)
    }

    /// V on this table's keyboard: where B's Shift goes.
    fn key_v(&self) -> u8 {
        key_on(self.keyboard, KEY_V)
    }

    /// The default keys laid out for `keyboard` ([`KEYBOARDS`]), with Sprint's row at `sprint`: each key still at
    /// its default moves to the key at the same place on that keyboard (WASD becomes ZQSD on AZERTY). A key the player
    /// chose stays, and a default whose new key one of those already has is left empty, and given back by the layout
    /// whose key for it none of those has. B's V, when the player chose it (Sprint's layout did not put it there), is
    /// theirs and stays. Another value changes nothing.
    pub fn set_keyboard(&mut self, keyboard: i64, sprint: bool) {
        let Some(to) = usize::try_from(keyboard).ok().filter(|&k| k < KEYBOARDS && k != self.keyboard) else { return };
        let from = self.keyboard;
        let moved = |code: i32| {
            let place = u8::try_from(code).ok().and_then(|c| PLACES[from].iter().position(|&p| p == c));
            place.map_or(code, |i| i32::from(PLACES[to][i]))
        };
        // (the defaults on the keyboard it goes to: what a slot a layout left empty gets back)
        let mut onto = self.clone();
        onto.keyboard = to;
        let vacated = self.vacated_valid();
        let auto_b = self.sprint_auto_valid(self.sprint_auto) & AUTO_B != 0;
        let mut moving = Vec::new();
        for button in 0..N {
            // (the keys only: the pad's layout does not move them)
            let (_, first, second) = self.defaults_of(button, sprint, false);
            let (_, first_to, second_to) = onto.defaults_of(button, sprint, false);
            for (slot, default, default_to) in [(0, first, first_to), (1, second, second_to)] {
                let code = self.key(button, slot);
                if vacated >> (button * 2 + slot) & 1 != 0 {
                    if default_to != 0 {
                        moving.push((button, slot, default_to));
                    }
                } else if code != 0 && code == default && moved(code) != code {
                    // (B's V is Sprint's layout's only while it moved B there: otherwise the player's own)
                    if sprint && button == B && slot == 0 && !auto_b && code == i32::from(self.key_v()) {
                        continue;
                    }
                    moving.push((button, slot, moved(code)));
                }
            }
        }
        let staying: Vec<(usize, i32)> = (0..N)
            .flat_map(|b| [(b, 0), (b, 1)])
            .filter(|&(b, s)| !moving.iter().any(|m| (m.0, m.1) == (b, s)))
            .map(|(b, s)| (b, self.key(b, s)))
            .filter(|&(_, code)| code != 0)
            .collect();
        for (button, slot, code) in moving {
            // (taken only as `rebind` would take it: the notes and the HUD share their keys with the rest)
            let taken = staying.iter().any(|&(b, c)| c == code && (b == button || (key_swaps(b) && key_swaps(button))));
            self.slots.key[button][slot] = if taken { 0 } else { u8::try_from(code).unwrap_or(0) };
            let bit = 1 << (button * 2 + slot);
            self.vacated = if taken { self.vacated | bit } else { self.vacated & !bit };
        }
        self.keyboard = to;
    }
}

#[cfg(test)]
mod tests;
