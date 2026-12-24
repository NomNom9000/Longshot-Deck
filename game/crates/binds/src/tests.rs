use super::control::{A, ACT_FIRST, ACT_LAST, B, HUD, LS, PLUS, SPRINT, WALK, X, Y, ZL};
use super::*;

const R: usize = 6 + 1;
const RS: usize = 5;
const ZR: usize = 9;
const MOVE_UP: usize = 16;
const CAM_UP: usize = 20;
const NOTE_L: usize = 24;
const EAST: i32 = pad::EAST;
const SOUTH: i32 = pad::SOUTH;
const NORTH: i32 = pad::NORTH;
const LSTICK: i32 = pad::LSTICK;
const RSTICK: i32 = 8;
const LPADDLE: i32 = 18;
const PADDLE: i32 = 17;
const SHIFT: i32 = 0x10;

fn key(c: u8) -> i32 {
    i32::from(c)
}

fn file(text: &str) -> Table {
    Table::from_lines(|k| {
        text.lines().filter_map(|l| l.split_once('=')).find(|(n, _)| *n == k).map(|(_, v)| v.to_owned())
    })
    .0
}

/// The table written as the file's lines and read back, as the next start does.
fn restarted(t: &Table) -> Table {
    let lines = t.lines();
    Table::from_lines(|k| lines.iter().find(|(n, v)| n == k && !v.is_empty()).map(|(_, v)| v.clone())).0
}

#[test]
fn sprint_turned_on_keeps_its_buttons_over_a_restart() {
    let mut t = Table::default();
    t.sprint_layout(true);
    let mut again = restarted(&t);
    assert_eq!(again, t);
    assert_eq!((again.pad(SPRINT, 0), again.key(SPRINT, 0), again.pad(LS, 0)), (LSTICK, SHIFT, -1));
    again.sprint_layout(false);
    assert_eq!(again, Table::default(), "off after a restart puts back what on moved");
}

#[test]
fn a_new_install_gives_sprint_nothing_until_turned_on() {
    let mut t = Table::default();
    assert_eq!((t.pad(SPRINT, 0), t.key(SPRINT, 0)), (-1, 0));
    assert_eq!((t.key(B, 0), t.pad(LS, 0)), (SHIFT, LSTICK));
    t.sprint_layout(true);
    assert_eq!((t.key(B, 0), t.pad(B, 0)), (key(b'V'), SOUTH));
    assert_eq!((t.pad(LS, 0), t.pad(LS, 1), t.key(LS, 0)), (-1, -1, 0x11));
    let once = t.clone();
    t.sprint_layout(true);
    assert_eq!(t, once, "on again moves nothing");
    t.sprint_layout(false);
    assert_eq!(t, Table::default());
}

#[test]
fn sprints_layout_leaves_what_the_player_chose() {
    // (LS has a second input: it keeps it)
    let mut t = file("pad_ls=7,17\n");
    t.sprint_layout(true);
    assert_eq!((t.pad(SPRINT, 0), t.pad(LS, 0), t.pad(LS, 1)), (LSTICK, PADDLE, -1));
    t.sprint_layout(false);
    assert_eq!((t.pad(SPRINT, 0), t.pad(LS, 0), t.pad(LS, 1)), (-1, LSTICK, PADDLE));

    let rebound = "key_b=66,0\nkey_x=16,0\npad_ls=8\npad_rs=7\n";
    let mut t = file(rebound);
    t.sprint_layout(true);
    assert_eq!(t, file(rebound), "B, Shift and the press rebound: all kept");

    // (V already Y's: B keeps Shift, Sprint gets no key, the press still)
    let mut t = file("key_y=1,86\n");
    t.sprint_layout(true);
    assert_eq!((t.key(B, 0), t.key(Y, 1), t.key(SPRINT, 0), t.pad(SPRINT, 0)), (SHIFT, key(b'V'), 0, LSTICK));

    let own = "key_sprint=71,0\npad_sprint=18\n";
    let mut t = file(own);
    t.sprint_layout(true);
    t.sprint_layout(false);
    assert_eq!(t, file(own), "Sprint bound by the player");
}

#[test]
fn turning_sprint_off_keeps_later_edits() {
    // (the same input chosen again: it is the player's from then on)
    let mut t = Table::default();
    t.sprint_layout(true);
    t.set(Set::Key, SPRINT, 0, SHIFT);
    t.set(Set::Pad, SPRINT, 0, LSTICK);
    let mut t = restarted(&t);
    t.sprint_layout(false);
    assert_eq!((t.key(SPRINT, 0), t.pad(SPRINT, 0)), (SHIFT, LSTICK));

    // (B's V and LS's input rebound: left as they are)
    let mut t = Table::default();
    t.sprint_layout(true);
    t.set(Set::Key, B, 0, key(b'V'));
    t.set(Set::Pad, LS, 0, PADDLE);
    t.sprint_layout(false);
    assert_eq!((t.key(SPRINT, 0), t.key(B, 0)), (0, key(b'V')));
    assert_eq!((t.pad(SPRINT, 0), t.pad(LS, 0)), (LSTICK, PADDLE));

    // (Sprint's key rebound: B, left alone, goes back to the now free Shift)
    let mut t = Table::default();
    t.sprint_layout(true);
    t.set(Set::Key, SPRINT, 0, key(b'G'));
    t.sprint_layout(false);
    assert_eq!((t.key(SPRINT, 0), t.key(B, 0), t.pad(LS, 0)), (key(b'G'), SHIFT, LSTICK));

    // (... unless the player gave Shift to X since)
    let mut t = Table::default();
    t.sprint_layout(true);
    t.set(Set::Key, SPRINT, 0, key(b'G'));
    t.set(Set::Key, X, 1, SHIFT);
    t.sprint_layout(false);
    assert_eq!((t.key(B, 0), t.key(X, 1)), (key(b'V'), SHIFT));
}

#[test]
fn the_files_lines_are_read_over_the_defaults() {
    let t = file("key_move_up=90,0\npad_move_up=0\npad_a=1,17\npad_b=0\npad_x=3,99\n");
    assert_eq!(t.key(MOVE_UP, 0), key(b'Z'));
    assert_eq!(t.pad(MOVE_UP, 0), -1, "no gamepad input for a keys-only control");
    assert_eq!((t.pad(A, 0), t.pad(A, 1)), (EAST, PADDLE));
    assert_eq!(t.pad(B, 1), -1, "an old one-value line");
    assert_eq!(t.pad(X, 1), -1, "an input past the pad's");
    assert_eq!(t.key(PLUS, 0), 9);
    // (a file from before Walk that gave Caps Lock away: Walk has no key)
    let (t, taken) = Table::from_lines(|k| (k == "key_a").then(|| "20,0".to_owned()));
    assert!(taken && t.key(WALK, 0) == 0);
}

#[test]
fn a_number_too_long_to_hold_is_no_input() {
    let long = "9".repeat(40);
    let t = file(&format!("pad_a={long}\nkey_a={long},{long}\nsprint_auto_bind={long}\n"));
    assert_eq!((t.pad(A, 0), t.key(A, 0), t.key(A, 1), t.sprint_auto()), (-1, 0, 0, 0));
}

#[test]
fn a_gamepad_input_trades_places_and_leaves_no_button_without_one() {
    let mut t = file("pad_a=1,17\n");
    t.set(Set::Pad, B, 1, PADDLE);
    assert_eq!((t.pad(A, 1), t.pad(B, 1)), (-1, PADDLE));
    t.set(Set::Pad, B, 1, -1);
    t.set(Set::Pad, A, 1, PADDLE);
    let y = t.pad(Y, 0);
    t.set(Set::Pad, B, 1, y);
    assert_eq!((t.pad(B, 1), t.pad(Y, 0)), (-1, y), "another's only input into an empty slot: refused");
    t.set(Set::Pad, B, 1, EAST);
    assert_eq!((t.pad(B, 1), t.pad(A, 0), t.pad(A, 1)), (EAST, PADDLE, -1));
    t.set(Set::Pad, CAM_UP, 0, SOUTH);
    assert_eq!(t.pad(CAM_UP, 0), -1);
}

#[test]
fn a_key_is_taken_from_the_others_but_not_by_notes_or_the_hud() {
    let mut t = Table::default();
    t.set(Set::Key, CAM_UP, 0, key(b'E'));
    assert_eq!((t.key(A, 0), t.key(CAM_UP, 0)), (0, key(b'E')));
    t.set(Set::Key, NOTE_L, 0, key(b'E'));
    t.set(Set::Key, HUD, 0, key(b'E'));
    assert_eq!(t.key(CAM_UP, 0), key(b'E'));
    t.set(Set::Key, NOTE_L, 1, 1);
    assert_eq!(t.key(NOTE_L, 1), 0, "a note is never a mouse button");
}

#[test]
fn defaults_and_one_controls_reset() {
    let mut t = Table::default();
    assert!((0..N).all(|i| t.is_default(i, false, false)));
    assert!(t.is_default(N, false, false));
    t.set(Set::Pad, A, 1, PADDLE);
    assert!(!t.is_default(A, false, false));
    assert!(!t.is_default(SPRINT, true, false), "Sprint on: Shift and the left stick, not yet bound");
    t.set(Set::Pad, ZL, 1, LPADDLE);
    t.set(Set::Key, ZL, 0, key(b'Q'));
    t.set(Set::Key, ZL, 1, 0);
    t.set(Set::Key, R, 0, key(b'P'));
    t.reset(ZL, false, false);
    assert!(t.is_default(ZL, false, false) && !t.is_default(R, false, false));
    t.reset(N, false, false);
    assert_eq!(t.key(R, 0), key(b'P'));

    t.apply_preset(1);
    t.set(Set::Key, A, 0, key(b'Q'));
    t.reset(A, false, true);
    assert!(t.is_default(A, false, true));
    assert_eq!(t.pad(A, 0), pad::SOUTH);
    assert_eq!(t.pad(B, 0), pad::EAST);
}

#[test]
fn reset_all_lays_sprint_out_again_while_it_is_on() {
    let mut t = file("key_a=80,0\n");
    t.reset_all(false);
    assert_eq!(t, Table::default());
    t.reset_all(true);
    assert_eq!((t.key(SPRINT, 0), t.pad(SPRINT, 0)), (SHIFT, LSTICK));
}

#[test]
fn a_rebind_asks_before_it_takes_an_input() {
    let mut t = Table::default();
    let bit = |c: usize| 1u64 << c;
    assert_eq!(t.rebind(Set::Key, X, 0, key(b'E'), 0), (false, bit(A)));
    assert_eq!((t.key(X, 0), t.key(A, 0)), (0x20, key(b'E')));
    t.set(Set::Key, Y, 0, key(b'E'));
    assert_eq!(t.rebind(Set::Key, X, 0, key(b'E'), bit(A)), (false, bit(Y)));
    assert!(t.rebind(Set::Key, X, 0, key(b'E'), bit(Y)).0);
    assert_eq!((t.key(X, 0), t.key(Y, 0)), (key(b'E'), 0));

    t.set(Set::Pad, A, 1, PADDLE);
    assert_eq!(t.rebind(Set::Pad, X, 0, EAST, 0), (false, bit(A)));
    assert_eq!((t.pad(X, 0), t.pad(A, 0)), (NORTH, EAST));
    assert!(t.rebind(Set::Pad, X, 0, EAST, bit(A)).0);
    assert_eq!((t.pad(X, 0), t.pad(A, 0), t.pad(A, 1)), (EAST, PADDLE, -1));
    let (done, conflicts) = t.rebind(Set::Pad, Y, 1, EAST, 0);
    assert!(!done);
    assert!(t.rebind(Set::Pad, Y, 1, EAST, conflicts).0);
    assert_eq!((t.pad(Y, 1), t.pad(X, 0)), (EAST, -1));
    assert_eq!(t.rebind(Set::Pad, NOTE_L, 0, EAST, 0), (true, 0));
    assert_eq!(t.pad(Y, 1), EAST);
}

#[test]
fn a_swap_gives_each_control_the_old_input_and_a_probe_changes_nothing() {
    let mut t = Table::default();
    let before = t.clone();
    assert_eq!(t.rebind(Set::Key, X, 0, key(b'E'), REBIND_PROBE), (false, 1 << A));
    assert_eq!(t, before);
    assert!(t.rebind(Set::Key, X, 0, key(b'E'), (1 << A) | REBIND_SWAP | REBIND_ONE_KEY).0);
    assert_eq!((t.key(X, 0), t.key(A, 0)), (key(b'E'), 0x20));
    assert!(t.rebind(Set::Pad, RS, 0, LSTICK, (1 << LS) | REBIND_SWAP).0);
    assert_eq!((t.pad(RS, 0), t.pad(LS, 0)), (LSTICK, RSTICK));
}

#[test]
fn each_layout_preset_gives_the_faces_also_after_one_was_cleared() {
    let want = [[EAST, SOUTH, NORTH, 2], [SOUTH, EAST, 2, NORTH], [SOUTH, EAST, NORTH, 2]];
    let faces = [A, B, X, Y];
    for from in 0..3 {
        for cleared in faces {
            for preset in 0..3 {
                let mut t = Table::default();
                t.apply_preset(from);
                t.set(Set::Pad, cleared, 0, -1);
                t.apply_preset(preset);
                let want = want[usize::try_from(preset).unwrap_or(0)];
                assert_eq!(faces.map(|f| t.pad(f, 0)), want, "from {from}, {cleared} cleared, {preset}");
                assert_eq!(t.detect_preset(0, preset), preset);
            }
        }
    }
    // (South ZL's only input and A cleared: Xbox / PC cannot give A South)
    let mut t = Table::default();
    t.set(Set::Pad, ZL, 0, SOUTH);
    t.set(Set::Pad, A, 0, -1);
    t.apply_preset(1);
    assert_eq!((t.pad(ZL, 0), t.detect_preset(0, 1)), (SOUTH, 4));
}

#[test]
fn the_switch_2_pro_preset_gives_every_button_the_pads_own() {
    for from in 0..3 {
        for cleared in 0..SWITCH_N {
            let mut t = Table::default();
            t.apply_preset(from);
            t.set(Set::Pad, cleared, 0, -1);
            t.apply_preset(3);
            assert!((0..SWITCH_N).all(|i| t.pad(i, 0) == PAD_DEFAULT[i]), "from {from}, {cleared} cleared");
            assert_eq!((t.detect_preset(1, 3), t.detect_preset(1, 0), t.detect_preset(0, 3)), (3, 0, 0));
        }
    }
    let mut t = Table::default();
    t.set(Set::Pad, A, 1, PADDLE);
    t.apply_preset(1);
    assert_eq!((t.pad(A, 1), t.detect_preset(0, 1)), (PADDLE, 1), "second inputs kept");
    assert_eq!((ZR, t.pad(ZR, 0)), (9, 16));
}

#[test]
fn plus_is_tab_alone_by_default_and_a_files_own_choice_is_kept() {
    // (#1992: Enter, which controller software sends for a pad's A, is not Plus; an older file's Tab and Enter is moved
    // before the table reads it, longshot-game's migrate_controls)
    let t = Table::default();
    assert_eq!((t.key(PLUS, 0), t.key(PLUS, 1)), (9, 0));
    assert_eq!(file("key_plus=13,0\n").key(PLUS, 0), 13);
}

#[test]
fn the_note_controls_start_unset_and_share_inputs() {
    let mut t = Table::default();
    assert!((NOTE_L..=28).all(|i| t.key(i, 0) == 0 && t.pad(i, 0) == -1));
    t.set(Set::Key, B, 0, key(b'V'));
    t.set(Set::Key, 26, 0, key(b'V'));
    assert_eq!((t.key(B, 0), t.key(26, 0)), (key(b'V'), key(b'V')));
    t.set(Set::Pad, NOTE_L, 0, EAST);
    assert_eq!(t.pad(A, 0), EAST, "a note takes nothing");
    t.set(Set::Pad, B, 0, EAST);
    assert_eq!(t.pad(NOTE_L, 0), EAST, "and nothing is taken from it");
}

const MOVE_LEFT: usize = 18;
const L: usize = 6;
const MINUS: usize = 11;

#[test]
fn each_keyboard_layout_puts_every_default_key_at_its_us_place() {
    // (by the US letter A to Z: each keyboard's key at that place, as Windows names it)
    const ROWS: [&str; KEYBOARDS] = [
        "QWERTYUIOP ASDFGHJKL ZXCVBNM",
        "AZERTYUIOP QSDFGHJKL WXCVBNM",
        "QWERTZUIOP ASDFGHJKL YXCVBNM",
        "',.PYFGCRL AOEUIDHTN ;QJKXBM",
        "QWFPGJLUY; ARSTDHNEI ZXCVBKM",
    ];
    let us = ROWS[0].bytes().filter(|c| *c != b' ');
    let oem = |c: u8| match c {
        b'\'' => 0xDE,
        b',' => 0xBC,
        b'.' => 0xBE,
        b';' => 0xBA,
        c => c,
    };
    for (keyboard, row) in ROWS.iter().enumerate() {
        let theirs: Vec<u8> = row.bytes().filter(|c| *c != b' ').map(oem).collect();
        for (place, code) in us.clone().zip(theirs) {
            assert_eq!(key_on(keyboard, place), code, "keyboard {keyboard}, the US {}", place as char);
        }
        let all: std::collections::BTreeSet<u8> = (b'A'..=b'Z').map(|c| key_on(keyboard, c)).collect();
        assert_eq!(all.len(), 26, "keyboard {keyboard}: two places, one key");
    }
}

#[test]
fn azerty_moves_wasd_to_zqsd_and_keeps_a_key_the_player_chose() {
    let mut t = Table::default();
    t.set(Set::Key, X, 0, key(b'G'));
    t.set_keyboard(1, false);
    let moves = [16, 17, 18, 19].map(|i| t.key(i, 0));
    assert_eq!(moves, b"ZSQD".map(key));
    assert_eq!((t.key(L, 0), t.key(ZL, 0), t.key(MINUS, 0)), (key(b'A'), key(b'W'), key(b'M')));
    assert_eq!(t.key(X, 0), key(b'G'), "the player's own key stays");
    assert!((0..N).filter(|&i| i != X).all(|i| t.is_default(i, false, false)), "the rest is AZERTY's defaults");
    let again = restarted(&t);
    assert_eq!((again.keyboard(), again.key(MOVE_UP, 0)), (1, key(b'Z')), "kept over a restart");
    t.set_keyboard(0, false);
    assert_eq!(t.key(MOVE_UP, 0), key(b'W'), "QWERTY again");
    assert_eq!(t.key(X, 0), key(b'G'));
}

#[test]
fn a_default_whose_new_key_the_player_took_is_left_empty() {
    let mut t = Table::default();
    t.set(Set::Key, X, 0, key(b'Q')); // (L's Q taken: L has no key)
    t.set_keyboard(1, false);
    assert_eq!((t.key(X, 0), t.key(MOVE_LEFT, 0)), (key(b'Q'), 0), "AZERTY's Q is the player's X");
    assert_eq!(t.key(L, 0), 0, "L had lost its key to X");
}

#[test]
fn a_note_sharing_the_new_key_does_not_empty_the_default() {
    let mut t = Table::default();
    t.set(Set::Key, NOTE_L, 0, key(b'Q')); // (a note shares its key with the rest)
    t.set_keyboard(1, false);
    assert_eq!((t.key(NOTE_L, 0), t.key(MOVE_LEFT, 0)), (key(b'Q'), key(b'Q')), "AZERTY's Q is both");
}

#[test]
fn reset_and_sprint_follow_the_keyboard() {
    let mut t = Table::default();
    t.set_keyboard(3, false);
    t.sprint_layout(true);
    assert_eq!(t.key(B, 0), key(b'K'), "Dvorak's key at the US V");
    assert_eq!(t.key(MOVE_UP, 0), 0xBC);
    t.set(Set::Key, MOVE_UP, 0, key(b'W'));
    t.reset_all(true);
    assert_eq!((t.keyboard(), t.key(MOVE_UP, 0), t.key(B, 0)), (3, 0xBC, key(b'K')));
    t.set_keyboard(4, true);
    assert_eq!((t.key(MOVE_UP, 0), t.key(B, 0), t.key(SPRINT, 0)), (key(b'W'), key(b'V'), SHIFT));
    assert!((0..N).all(|i| t.is_default(i, true, false)), "Colemak's defaults, Sprint on");
}

#[test]
fn a_default_a_layout_left_empty_comes_back_when_the_collision_goes_away() {
    let mut t = Table::default();
    t.set(Set::Key, X, 0, key(b'Q')); // (L's Q taken: L has no key)
    t.set_keyboard(1, false);
    assert_eq!(t.key(MOVE_LEFT, 0), 0, "AZERTY's Q is the player's X");
    let kept = restarted(&t);
    assert_eq!(kept.key(MOVE_LEFT, 0), 0, "still empty over a restart");
    t.set_keyboard(0, false);
    assert_eq!((t.key(MOVE_LEFT, 0), t.key(X, 0)), (key(b'A'), key(b'Q')), "QWERTY's A is free: given back");
    let mut again = kept;
    again.set_keyboard(0, false);
    assert_eq!(again.key(MOVE_LEFT, 0), key(b'A'), "given back after a restart too");
}

#[test]
fn a_slot_the_player_emptied_is_not_given_back_by_a_layout() {
    let mut t = Table::default();
    t.set(Set::Key, X, 0, key(b'Q'));
    t.set_keyboard(1, false);
    t.set(Set::Key, MOVE_LEFT, 0, key(b'G')); // (the player binds it, then clears it)
    t.set(Set::Key, MOVE_LEFT, 0, 0);
    t.set_keyboard(0, false);
    assert_eq!(t.key(MOVE_LEFT, 0), 0, "the player's own empty slot stays empty");
}

#[test]
fn b_on_v_the_player_chose_stays_on_v() {
    let mut t = Table::default();
    t.set(Set::Pad, SPRINT, 0, -1);
    t.set(Set::Key, SPRINT, 0, SHIFT); // (Shift is Sprint's: B's default is V)
    t.set(Set::Key, B, 0, key(b'V'));
    assert_eq!(t.sprint_auto(), 0, "Sprint's layout did not put B on V");
    t.set_keyboard(3, true);
    assert_eq!(t.key(B, 0), key(b'V'), "the player's V stays on Dvorak");
}

#[test]
fn only_the_note_controls_take_the_right_sticks_ways() {
    let mut t = Table::default();
    let ways = pad::RS_UP..=pad::RS_RIGHT;
    for (i, way) in (NOTE_L + 1..=28).zip(ways.clone()) {
        t.set(Set::Pad, i, 0, way);
        assert_eq!(t.pad(i, 0), way, "note {i}");
    }
    assert_eq!(t.rebind(Set::Pad, NOTE_L, 1, pad::RS_DOWN, 0), (true, 0), "a note and its way, shared");
    assert_eq!(t.pad(NOTE_L, 1), pad::RS_DOWN);
    let r = t.pad(R, 0);
    t.set(Set::Pad, R, 0, pad::RS_UP);
    assert_eq!(t.pad(R, 0), r, "a Switch button takes no way");
    assert_eq!(t.rebind(Set::Pad, R, 0, pad::RS_UP, 0), (false, 0));
    assert_eq!(t.rebind(Set::Pad, SPRINT, 1, pad::RS_UP, 0), (false, 0));
    for code in [21, 25, 30] {
        assert_eq!(t.rebind(Set::Pad, NOTE_L, 0, code, 0), (false, 0), "{code}: no input a note takes");
    }
    let back = restarted(&t);
    assert_eq!((25..=28).map(|i| back.pad(i, 0)).collect::<Vec<_>>(), ways.clone().collect::<Vec<_>>());
    assert_eq!(back.pad(NOTE_L, 1), pad::RS_DOWN);
    assert_eq!(file(&format!("pad_r={}", pad::RS_UP)).pad(R, 0), -1, "a file's way on a Switch button: none");
    assert!(ways.clone().all(|w| pad_takes(NOTE_L, w) && !pad_takes(R, w) && !pad_takes(SPRINT, w)));
}

#[test]
fn the_faces_are_where_the_games_a_b_x_y_are() {
    let mut t = Table::default();
    assert_eq!(t.faces(), chord::NINTENDO_FACES);
    t.apply_preset(1);
    assert_eq!(t.faces(), [1 << SOUTH, 1 << EAST, 1 << 2, 1 << NORTH], "Xbox / PC");
    let slots = |control: usize, slot: usize| match (control, slot) {
        (A, 1) => NORTH,
        (Y, 0) => 2,
        (Y, 1) => 18,
        _ => -1,
    };
    assert_eq!(faces_of(slots), [1 << NORTH, 0, 0, 1 << 2 | 1 << 18], "a face's both inputs, either slot");
}

#[test]
fn the_hud_shortcut_s_button_presses_no_control_as_in_play() {
    let mut t = Table::default();
    let a = t.binding(Set::Pad, A, 0);
    let raw = 1u32 << a;
    assert_eq!(t.controls_pressed(raw), 1, "A's input: the game's A");
    // (the Toggle HUD shortcut on that input: it owns it, the game reads no A from it)
    t.set(Set::Pad, HUD, 0, a);
    assert_eq!(t.binding(Set::Pad, A, 0), a, "A keeps it in the table");
    assert_eq!(t.controls_pressed(raw), 0);
}

#[test]
fn the_in_play_layout_moves_no_other_control() {
    for preset in 0..=3 {
        let mut before = Table::default();
        before.apply_preset(preset);
        let mut t = before.clone();
        t.apply_in_play(1);
        assert_eq!(t.detect_in_play(), 1);
        assert!((0..ACT_FIRST).all(|i| t.pad(i, 0) == before.pad(i, 0) && t.key(i, 0) == before.key(i, 0)));
        assert_eq!(restarted(&t), t, "kept over a restart");
        // (a Layout preset chosen after it leaves it, and no In play layout undoes it)
        t.apply_preset(1);
        assert_eq!(t.detect_in_play(), 1);
        t.apply_preset(preset);
        t.apply_in_play(0);
        assert_eq!(t, before);
    }
}

#[test]
fn each_in_play_layout_is_its_own() {
    let mut t = Table::default();
    for (layout, inputs) in
        [(3, [EAST, SOUTH, pad::WEST, NORTH, SOUTH, SOUTH]), (1, [SOUTH, EAST, pad::WEST, NORTH, SOUTH, NORTH])]
    {
        t.apply_in_play(layout);
        assert_eq!((ACT_FIRST..=ACT_LAST).map(|i| t.pad(i, 0)).collect::<Vec<_>>(), inputs, "{layout}");
        assert_eq!(t.detect_in_play(), layout);
        assert_eq!(restarted(&t).detect_in_play(), layout, "kept over a restart");
    }
    let before = t.clone();
    t.apply_in_play(2);
    assert_eq!(t, before, "Custom binds nothing");
}

#[test]
fn an_in_play_control_shares_its_input() {
    let mut t = Table::default();
    let (a, b) = (t.pad(A, 0), t.key(B, 0));
    t.set(Set::Pad, ACT_FIRST, 0, a);
    t.set(Set::Key, ACT_FIRST, 0, b);
    t.set(Set::Key, ACT_LAST, 0, b);
    assert_eq!((t.pad(A, 0), t.key(B, 0)), (a, b), "the Switch's buttons keep theirs");
    assert_eq!((t.pad(ACT_FIRST, 0), t.key(ACT_FIRST, 0), t.key(ACT_LAST, 0)), (a, b, b));
    assert_eq!(t.detect_in_play(), 2, "Custom");
    t.set(Set::Key, ACT_FIRST, 1, 1);
    assert_eq!(t.key(ACT_FIRST, 1), 0, "never a mouse click");
    t.set(Set::Pad, ACT_FIRST, 0, -1);
    assert_eq!(t.detect_in_play(), 2, "keys alone: Custom too");
    t.apply_in_play(0);
    assert_eq!(t, Table::default(), "the game's layout clears the keys");
}

#[test]
fn an_in_play_control_s_prompt_is_the_face_on_its_input() {
    let mut t = Table::default();
    assert_eq!(t.slots().act_faces(false)[0], None);
    t.apply_in_play(1);
    // (Nintendo: the bottom button is the game's B; Xbox / PC: its A)
    assert_eq!(t.slots().act_faces(false)[0], Some(B));
    t.apply_preset(1);
    assert_eq!(t.slots().act_faces(false)[0], Some(A));
    assert_eq!(t.slots().act_inputs(false), [0, 1, 2, 3, 0, 3].map(Some));
    assert_eq!((t.slots().act_inputs(true), t.slots().act_faces(true)), ([None; 6], [None; 6]), "no key bound");
    assert_eq!(t.slots().act_faces(false), [A, B, X, Y, A, Y].map(Some));
}

#[test]
fn an_in_play_control_in_the_file_is_no_mouse_click_and_has_no_line_until_it_is_set() {
    let t = file("key_act_jump=1,74\nkey_a=1\n");
    assert_eq!((t.key(ACT_FIRST, 0), t.key(ACT_FIRST, 1), t.key(A, 0)), (0, 74, 1));
    let mut t = Table::default();
    let act =
        |t: &Table| t.lines().into_iter().filter(|(k, v)| k.contains("_act_") && !v.is_empty()).collect::<Vec<_>>();
    assert_eq!(act(&t), []);
    t.set(Set::Pad, ACT_FIRST, 0, 9);
    assert_eq!(act(&t), [("pad_act_jump".to_owned(), "9".to_owned())]);
    let empty = file("pad_act_jump=\nkey_act_jump=\n");
    assert_eq!(empty, Table::default(), "taken away again");
}
