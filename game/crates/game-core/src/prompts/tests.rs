//! The texts' codes, their rewrite and the font's cmap against the C they were ported from
//! (`tests/support/oracles/prompts_texts.c`, built when a C compiler is there), and the engine callbacks over the stand-in
//! host's guest memory.

use std::path::{Path, PathBuf};
use std::process::Command;

use host_sys::fake;

use super::*;

/// The Switch's A (`HOS_SW_A`).
const SW_A: usize = 0;

/// The default controls: each Switch button on its default pad input, the keyboard's defaults (a few keys), W S A D.
fn default_bind() -> [i32; BINDS] {
    let mut b = [0; BINDS];
    b[..SW_N].copy_from_slice(&SWITCH_PAD);
    for (i, k) in [0x45, 0x51, 0x52, 0, 0x31, 0x32, 0x46, 0x47, 0x5A, 0x43, 0x0D, 0x1B, 0, 0, 0, 0].iter().enumerate() {
        b[SW_N + i] = *k;
    }
    b[BUTTON_BINDS..BUTTON_BINDS + 4].copy_from_slice(&MOVE_DEFAULT);
    // (the Ocarina note rows unset, as by default: no pad input, no key)
    b[NOTE_ROW_PAD..NOTE_ROW_KEY].fill(-1);
    b
}

/// The inputs a pad control can be bound to (`HOS_PAD_N`).
const PAD_N: i32 = host_sys::bindings::PAD_N;

/// `bind` with Ocarina note row `row` (L R A Y X: host/nn_hid.c's `HOS_KEY_OC_NOTE_*`) on this pad input (-1 none) and
/// key (0 none).
fn with_note_row(mut bind: [i32; BINDS], row: usize, pad: i32, key: i32) -> [i32; BINDS] {
    bind[NOTE_ROW_PAD + row] = pad;
    bind[NOTE_ROW_KEY + row] = key;
    bind
}

/// Controls changed: face buttons swapped, an input without an icon, keys moved (one under 0x30: no icon), the movement keys moved.
fn other_bind() -> [i32; BINDS] {
    let mut b = default_bind();
    b.swap(0, 1);
    b.swap(2, 3);
    b[6] = PAD_N; // (past every pad input: the default's icon)
    b[7] = -1;
    b[SW_N] = 0x20;
    b[SW_N + 2] = 0x41;
    b[BUTTON_BINDS] = 0x49;
    b[BUTTON_BINDS + 2] = 0;
    b
}

struct Oracle(PathBuf);

impl Oracle {
    fn build() -> Option<Oracle> {
        let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
        if Command::new(&cc).arg("--version").output().is_err() {
            eprintln!("no C compiler ({cc}): the comparison with the C oracle is left out");
            return None;
        }
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // One folder per build: tests run in parallel, and one test's compiler writing the
        // file another test runs fails that run with "Text file busy".
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("game-prompts-oracle-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let exe = dir.join("prompts_texts");
        let ok = Command::new(&cc)
            .args(["-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror"])
            .arg(repo.join("tests/support/oracles/prompts_texts.c"))
            .arg("-o")
            .arg(&exe)
            .status()
            .ok()?;
        assert!(ok.success(), "the oracle builds");
        Some(Oracle(exe))
    }

    fn dir(&self) -> &Path {
        self.0.parent().expect("a folder")
    }

    fn run(&self, args: &[String]) -> String {
        let out = Command::new(&self.0).args(args).output().expect("the oracle runs");
        assert!(out.status.success(), "the oracle: {:?}", out.status);
        String::from_utf8(out.stdout).expect("text")
    }
}

fn args(face: i32, built: Option<bool>, bind: &[i32; BINDS]) -> Vec<String> {
    let mut v = vec![face.to_string()];
    if let Some(b) = built {
        v.push(i32::from(b).to_string());
    }
    // (the C's controls: the buttons' and the movement keys, the note rows being after it)
    v.extend(bind[..NOTE_ROW_PAD].iter().map(ToString::to_string));
    v
}

/// The oracle's stand-in key_slot, as the Rust's closure: given out in order, a key below 0x30 has no icon.
fn key_slot_of(slots: &mut Vec<(u8, u8)>, b: usize, k: i32) -> Option<u32> {
    if let Some(s) = slots.iter().position(|&(sb, sk)| usize::from(sb) == b && i32::from(sk) == k) {
        return Some(SLOT_BASE + s as u32);
    }
    if slots.len() == SLOTS || k < 0x30 {
        return None;
    }
    slots.push((b as u8, k as u8));
    Some(SLOT_BASE + slots.len() as u32 - 1)
}

#[test]
fn a_pad_faces_dpad_icons_are_its_fixed_ones_of_its_two_ways() {
    // (way 1 up and down, 2 left and right: the builder's dpad_vertical_outline and dpad_horizontal_outline)
    assert_eq!(dpad_icon(1, 1), char::from_u32(0xF700 + 32 + 25));
    assert_eq!(dpad_icon(3, 2), char::from_u32(0xF700 + 3 * 32 + 26));
    assert_eq!(dpad_icon(KEYBOARD, 1), None, "the keys have no D-pad");
    assert_eq!(dpad_icon(0, 3), None);
}

#[test]
fn each_code_shows_what_the_c_showed() {
    let Some(o) = Oracle::build() else { return };
    let given = [(3u8, 0x51u8), (SW_N as u8 + 2, 0x41), (0, 0x45)];
    for face in 0..FACES {
        for built in [false, true] {
            for bind in [default_bind(), other_bind()] {
                for slots0 in [&given[..0], &given[..]] {
                    let mut a = vec!["codes".to_string()];
                    a.extend(args(face, Some(built), &bind));
                    a.push(slots0.len().to_string());
                    for &(b, k) in slots0 {
                        a.extend([b.to_string(), k.to_string()]);
                    }
                    let c_out = o.run(&a);
                    let mut slots = slots0.to_vec();
                    for line in c_out.lines() {
                        let mut it = line.split(' ');
                        let c: u32 = it.next().unwrap().parse().unwrap();
                        let want: i64 = it.next().unwrap().parse().unwrap();
                        let snapshot = slots.clone();
                        let got = text_code(c, face, &bind, built, &snapshot, |b, k| key_slot_of(&mut slots, b, k));
                        // (the note line's disc codes are after the C (#4349): each its Switch button as bound)
                        if let Some(b) = note_code_button(c) {
                            let as_bound = text_code(SWITCH_CODE[b], face, &bind, built, &snapshot, |b, k| {
                                key_slot_of(&mut slots, b, k)
                            });
                            assert_eq!(got, as_bound, "U+{c:04X}, the note line's disc of Switch button {b}");
                            continue;
                        }
                        // (a paddle's codes too (#4360))
                        if (PADDLE_BASE..PADDLE_BASE + SW_N as u32 * PADDLES).contains(&c) {
                            let b = ((c - PADDLE_BASE) / PADDLES) as usize;
                            let as_bound = text_code(SWITCH_CODE[b], face, &bind, built, &snapshot, |b, k| {
                                key_slot_of(&mut slots, b, k)
                            });
                            assert_eq!(got, as_bound, "U+{c:04X}, Switch button {b} on a paddle");
                            continue;
                        }
                        assert_eq!(
                            got.map_or(-1, i64::from),
                            want,
                            "U+{c:04X}, face {face}, keyboard built {built}, {} slots",
                            slots0.len()
                        );
                    }
                }
            }
        }
    }
}

/// UTF-8 of a code point from U+E000 up.
fn utf8(c: u32) -> [u8; 3] {
    [(0xE0 | c >> 12) as u8, (0x80 | (c >> 6 & 0x3F)) as u8, (0x80 | (c & 0x3F)) as u8]
}

#[test]
fn texts_are_rewritten_as_the_c_rewrote_them() {
    let Some(o) = Oracle::build() else { return };
    // (text, the prompts' codes, codes of others, broken sequences, one cut at the end)
    let mut text = b"Press ".to_vec();
    for c in SWITCH_CODE.iter().chain(&STATIC_CODE).chain(&STICK_CODE) {
        text.extend(utf8(*c));
        text.push(b' ');
    }
    for c in [0xE000, 0xEEC0, 0xF000 + 17 * 3 + 4, 0xF700 + 32 + 25, 0xF8C3, 0xF8D2, 0xFFFF] {
        text.extend(utf8(c));
    }
    text.extend([0xEE, 0x41, 0x80, 0xEF, 0x80, 0x41, 0xE3, 0x81, 0x82, 0xEF, 0x81]);
    for face in [0, 2, KEYBOARD] {
        for bind in [default_bind(), other_bind()] {
            let (src, dst) = (o.dir().join("text.in"), o.dir().join("text.out"));
            std::fs::write(&src, &text).unwrap();
            let mut a = vec!["text".to_string()];
            a.extend(args(face, Some(true), &bind));
            a.extend([src.display().to_string(), dst.display().to_string()]);
            let changed = o.run(&a).trim() == "1";
            let mut ours = text.clone();
            let mut slots = Vec::new();
            let got = rewrite(&mut ours, |c| {
                let snapshot = slots.clone();
                text_code(c, face, &bind, true, &snapshot, |b, k| key_slot_of(&mut slots, b, k))
            });
            assert_eq!(got, changed, "face {face}");
            assert_eq!(ours, std::fs::read(&dst).unwrap(), "face {face}");
        }
    }
}

/// A font (behind its header, decrypted) whose cmap's format 4 subtable, shared by two platforms, has a segment of its
/// own for each Switch button, d-pad and stick code and a few slots, the icons' codes by idDelta, and a range by the
/// glyph array.
fn font() -> Vec<u8> {
    font_with(true)
}

/// [`font`], with the note line's icon codes (the last spare codes, [`NOTE_CODE_BASE`]) or without them.
fn font_with(note_codes: bool) -> Vec<u8> {
    let mut f = font_of(6);
    if note_codes {
        f.extend((0..NOTE_CODES as u32).map(|i| NOTE_CODE_BASE + i));
    }
    font_of_singles(f)
}

/// [`font`] with the first `n` spare codes (all [`SLOTS`]: the note line's too).
fn font_with_slots(n: u32) -> Vec<u8> {
    font_of_singles(font_of(n))
}

/// The font's single codes: each Switch button's, d-pad and stick code and the first `slots` spare codes.
fn font_of(slots: u32) -> Vec<u32> {
    let mut singles: Vec<u32> = SWITCH_CODE.iter().chain(&STATIC_CODE).chain(&STICK_CODE).copied().collect();
    singles.extend((0..slots).map(|s| SLOT_BASE + s));
    singles
}

/// The fake font of these single codes ([`font`]).
fn font_of_singles(singles: Vec<u32>) -> Vec<u8> {
    font_of_singles_icons(singles, NOTE_ICONS as u32)
}

/// [`font_of_singles`] with only the first `icons` note icons' glyphs ([`DISC_BASE`]: 4, a font built before the N64's
/// A).
fn font_of_singles_icons(mut singles: Vec<u32>, icons: u32) -> Vec<u8> {
    singles.sort_unstable();
    // (start, end, delta, by the glyph array)
    let mut segs: Vec<(u32, u32, u32, bool)> = singles.iter().map(|&c| (c, c, 1, false)).collect();
    segs.push((0xF000, 0xF00F, 0, true));
    segs.push((PAD_BASE, DISC_BASE + icons - 1, 0x10000 - PAD_BASE + 100, false));
    segs.push((0xFFFF, 0xFFFF, 1, false));
    segs.sort_by_key(|s| s.1);
    let n = segs.len();
    let mut st = Vec::new();
    let w16 = |v: &mut Vec<u8>, x: u32| v.extend((x as u16).to_be_bytes());
    w16(&mut st, 4);
    w16(&mut st, 0); // (length, below)
    w16(&mut st, 0);
    w16(&mut st, 2 * n as u32);
    for _ in 0..3 {
        w16(&mut st, 0);
    }
    for s in &segs {
        w16(&mut st, s.1);
    }
    w16(&mut st, 0);
    for s in &segs {
        w16(&mut st, s.0);
    }
    for s in &segs {
        w16(&mut st, s.2 & 0xFFFF);
    }
    let ranges_at = st.len();
    let glyphs_at = ranges_at + 2 * n;
    for (i, s) in segs.iter().enumerate() {
        w16(&mut st, if s.3 { (glyphs_at - (ranges_at + 2 * i)) as u32 } else { 0 });
    }
    for g in 0..16u32 {
        w16(&mut st, if g == 5 { 0 } else { 3000 + g });
    }
    let len = st.len() as u16;
    st[2..4].copy_from_slice(&len.to_be_bytes());
    let mut cmap = Vec::new();
    w16(&mut cmap, 0);
    w16(&mut cmap, 2);
    for (p, e) in [(0u32, 3u32), (3, 1)] {
        w16(&mut cmap, p);
        w16(&mut cmap, e);
        cmap.extend(20u32.to_be_bytes());
    }
    cmap.extend(&st);
    let mut otf = vec![0, 1, 0, 0];
    w16(&mut otf, 2);
    otf.extend([0; 6]);
    // (a table before the cmap, the cmap after it)
    let head_at = 12 + 32;
    otf.extend(b"head");
    otf.extend([0; 4]);
    otf.extend((head_at as u32).to_be_bytes());
    otf.extend(64u32.to_be_bytes());
    otf.extend(b"cmap");
    otf.extend([0; 4]);
    otf.extend((head_at as u32 + 64).to_be_bytes());
    otf.extend((cmap.len() as u32).to_be_bytes());
    otf.extend([0x55; 64]);
    otf.extend(&cmap);
    otf
}

#[test]
fn fonts_are_bound_and_pointed_as_the_c_bound_them() {
    let Some(o) = Oracle::build() else { return };
    let (src, dst) = (o.dir().join("font.in"), o.dir().join("font.out"));
    let f = font();
    std::fs::write(&src, &f).unwrap();
    for face in 0..FACES {
        for bind in [default_bind(), other_bind()] {
            let mut a = vec!["bind".to_string()];
            a.extend(args(face, None, &bind));
            a.extend([src.display().to_string(), dst.display().to_string()]);
            let bound: i32 = o.run(&a).trim().parse().unwrap();
            let mut ours = f.clone();
            assert_eq!(bind_font(&mut ours, face, &bind), bound, "face {face}");
            assert_eq!(ours, std::fs::read(&dst).unwrap(), "face {face}: the same font");
        }
    }
    for (code, to) in
        [(SLOT_BASE + 2, KEY_BASE + 0x41), (SLOT_BASE + 9, KEY_BASE + 0x41), (0xE040, 0xF005), (0xE040, 0xF00A)]
    {
        let a: Vec<String> =
            ["point".into(), code.to_string(), to.to_string(), src.display().to_string(), dst.display().to_string()]
                .into();
        let done = o.run(&a).trim() == "1";
        let mut ours = f.clone();
        assert_eq!(font_point(&mut ours, code, to), done, "U+{code:04X} to U+{to:04X}");
        assert_eq!(ours, std::fs::read(&dst).unwrap());
    }
    // (broken fonts: nothing, as the C)
    for cut in [0, 11, 40, 60] {
        let mut short = f[..cut].to_vec();
        assert_eq!(bind_font(&mut short, 0, &default_bind()), 0);
        assert!(!font_point(&mut short, 0xE040, 0xF701));
    }
}

#[test]
fn stick_icons_follow_the_movement_keys() {
    assert_eq!(stick_shows(0, &MOVE_DEFAULT), STICK_KEYS);
    assert_eq!(stick_shows(0, &[0x57, 0x49, 0x41, 0x44]), KEY_BASE + 0x49, "down alone, on another key");
    assert_eq!(stick_shows(2, &[0x57, 0x53, 0x49, 0x44]), STICK_GAME + 2, "left-right, one moved: the game's");
    assert_eq!(stick_shows(1, &[0, 0x53, 0x41, 0x44]), STICK_GAME + 1, "a way on no key");
    assert_eq!(stick_shows(9, &[0; 4]), STICK_KEYS + 9, "R's: the mouse's");
}

/// The engine callbacks and the host's font write over guest memory: one test, as they share the game's state.
#[test]
fn the_engine_callbacks_find_the_font_and_rewrite_the_texts() {
    fake::reset();
    // (the text boxes' fields where the core's table puts them, as the lift gives them to the game)
    crate::locations::fake::set_fields(crate::layout::queries::BUILD);
    let f = font();
    let n = f.len() as u32 + 8;
    let mut head = [0u8; 64];
    head.copy_from_slice(&f[..64]);
    // (nothing served yet: the glyphs are not looked at, the texts not rewritten)
    let (slot, face, stream, font_at) = (0x10_0000u64, 0x10_1000u64, 0x10_2000u64, 0x20_0000u64);
    fake::map(0x10_0000, 0x4000);
    fake::map(font_at - 8, 0x2000);
    fake::write_u64(slot + 8, face);
    fake::write_u64(face + 192, stream);
    fake::write_u64(stream, font_at - 8);
    fake::write_u64(stream + 8, u64::from(n));
    fake::write(font_at, &f);
    glyph(slot);
    assert_eq!(super::font_at(), 0);
    set_font_served(n, &head);
    set_keyboard_built(true);
    // (another font of another size: not looked at again)
    fake::write_u64(stream + 8, 99);
    glyph(slot);
    assert_eq!(super::font_at(), 0);
    OTHER_FACE.store(0, Ordering::Relaxed);
    fake::write_u64(stream + 8, u64::from(n));
    glyph(slot);
    assert_eq!(super::font_at(), font_at, "the font behind its header");

    // (a text box: its text at +0xf0, its length at +0x124, its status words at +8)
    let (box_, text, status) = (0x10_3000u64, 0x10_3800u64, 0x10_3400u64);
    let mut t = b"A: ".to_vec();
    t.extend(utf8(SWITCH_CODE[0]));
    t.extend(b" Up: ");
    t.extend(utf8(STATIC_CODE[1]));
    fake::write(text, &t);
    fake::write_u64(box_ + 0xf0, text);
    fake::write_u32(box_ + 0x124, t.len() as u32);
    fake::write_u64(box_ + 8, status);
    fake::write_u32(status, 1);
    fake::write_u32(status + 4, 0x20000);
    let controller = other_bind();
    text_draw(box_);
    assert_eq!(fake::read(text, t.len()), t, "before the font changed: the texts as the game has them");

    // (the font written anew: the texts follow, the box laid out again as its status allows)
    let mut moved = f.clone();
    moved[0] ^= 1;
    assert_eq!(font_write(&mut moved, 2, &controller), FontWrite::Moved, "the font's head not what the game holds");
    let mut short = f[..f.len() - 4].to_vec();
    assert_eq!(font_write(&mut short, 2, &controller), FontWrite::None, "another length");
    let mut new = f.clone();
    assert!(bind_font(&mut new, 2, &other_bind()) > 0);
    assert_eq!(font_write(&mut new, 2, &controller), FontWrite::Written);
    assert_eq!(fake::read(font_at, new.len()), new);
    text_draw(box_);
    let now = fake::read(text, t.len());
    let a = text_code(SWITCH_CODE[0], 2, &other_bind(), true, &[], |_, _| None).unwrap();
    let up = text_code(STATIC_CODE[1], 2, &other_bind(), true, &[], |_, _| None).unwrap();
    assert_eq!(&now[3..6], &utf8(a));
    assert_eq!(&now[11..14], &utf8(up));
    assert_eq!(
        u32::from_le_bytes(fake::read(status, 4).try_into().unwrap()),
        1 | 0x20000,
        "laid out again (drawn: not allowed)"
    );

    // (the keyboard face: a button on a key takes a slot, pointed at the key's icon where the game keeps the font)
    let keys = default_bind();
    let mut keyboard = f.clone();
    assert!(bind_font(&mut keyboard, KEYBOARD, &keys) > 0);
    let controller_text = now;
    fake::write(text, &t);
    text_layout(box_);
    assert_eq!(fake::read(text, t.len()), controller_text, "the replacement font is pending");

    let mut moved = keyboard.clone();
    moved[0] ^= 1;
    let mut short = keyboard[..keyboard.len() - 4].to_vec();
    for (candidate, expected) in [(&mut moved, FontWrite::Moved), (&mut short, FontWrite::None)] {
        assert_eq!(font_write(candidate, KEYBOARD, &keys), expected);
        assert_eq!(fake::read(font_at, new.len()), new);
        fake::write(text, &t);
        text_layout(box_);
        assert_eq!(fake::read(text, t.len()), controller_text, "the replacement font was rejected");
    }

    assert_eq!(font_write(&mut keyboard, KEYBOARD, &keys), FontWrite::Written);
    fake::write(text, &t);
    assert!(text_needs_refresh(box_), "the new installed mapping invalidates the old text");
    assert_eq!(fake::read(text, t.len()), t, "the refresh probe leaves the original text alone");
    assert_eq!(fake::read(font_at, keyboard.len()), keyboard, "the probe does not allocate a keyboard slot");

    // (the already requested layout runs after another face and bindings have been installed)
    let mut newest = f.clone();
    let newest_face = 3;
    assert!(bind_font(&mut newest, newest_face, &keys) > 0);
    assert_eq!(font_write(&mut newest, newest_face, &keys), FontWrite::Written);
    text_layout(box_);
    let now = fake::read(text, t.len());
    let newest_a = text_code(SWITCH_CODE[0], newest_face, &keys, true, &[], |_, _| None).unwrap();
    assert_ne!(newest_a, a, "the latest controller mapping differs from the earlier one");
    assert_ne!(newest_a, SLOT_BASE, "the probe's anticipated keyboard code was superseded");
    assert_eq!(&now[3..6], &utf8(newest_a), "native layout uses the most recently installed font");
    assert!(lock(&LIVE_FONT).slots.is_empty(), "the superseded keyboard slot remains unused");
    assert!(!text_needs_refresh(box_), "native layout clears the pending refresh");
    assert_eq!(fake::read(font_at, newest.len()), newest);

    // (a later keyboard install can still use the first slot)
    assert_eq!(font_write(&mut keyboard, KEYBOARD, &keys), FontWrite::Written);
    text_layout(box_);
    let now = fake::read(text, t.len());
    assert_eq!(&now[3..6], &utf8(SLOT_BASE), "A on E: the first slot");
    assert!(!text_needs_refresh(box_), "the native layout has refreshed the text");
    let q = fake::read(font_at, f.len());
    let mut want = keyboard.clone();
    assert!(font_point(&mut want, SLOT_BASE, KEY_BASE + 0x45));
    assert_eq!(q, want, "the slot pointed at E's icon");
    // (the next font written keeps the slot on its key)
    let mut again = f.clone();
    assert_eq!(font_write(&mut again, KEYBOARD, &keys), FontWrite::Written);
    let mut want = f.clone();
    assert!(font_point(&mut want, SLOT_BASE, KEY_BASE + 0x45));
    for c in 0..NOTE_CODES as u32 {
        assert!(
            font_point(&mut want, NOTE_CODE_BASE + c, DISC_BASE + c % NOTE_ICONS as u32),
            "the note line's codes too, on their icons"
        );
    }
    assert_eq!(fake::read(font_at, f.len()), want);
}

#[test]
fn a_font_served_ready_has_the_texts_follow_from_their_first_draw() {
    fake::reset();
    set_keyboard_built(true);
    let f = font_with_slots(SLOTS as u32);
    let head: [u8; 64] = f[..64].try_into().unwrap();
    let (box_, text) = (0x30_0000u64, 0x30_2000u64);
    fake::map(box_, 0x4000);
    crate::locations::fake::set_fields(crate::layout::queries::BUILD);
    icon_box(box_, text, SWITCH_CODE[SW_A], b"T_KeyA_00\0");
    let bind = default_bind();
    let mut pad = f.clone();
    font_start(&mut pad, 2, &bind);
    assert!(!text_needs_refresh(box_), "not served yet: its codes mean nothing");
    set_font_served(f.len() as u32 + 8, &head);
    assert_eq!(font_at(), 0, "no glyph of it drawn yet");
    text_layout(box_);
    let a = text_code(SWITCH_CODE[SW_A], 2, &bind, true, &[], |_, _| None).unwrap();
    assert_eq!(fake::read(text, 3), utf8(a));

    // (the keyboard's: every key a hint can show has its code in the font served, those of the In play controls too)
    crate::in_play::set_inputs([[None; 6], [None, Some(0x51), None, None, None, Some(0x52)]]);
    let mut keys = f.clone();
    font_start(&mut keys, KEYBOARD, &bind);
    fake::write(text, &utf8(SWITCH_CODE[SW_A]));
    text_layout(box_);
    let slot = icons_of(&fake::read(text, 3))[0] - SLOT_BASE;
    let slots = lock(&LIVE_FONT).slots.clone();
    assert_eq!(slots[slot as usize], (SW_A as u8, 0x45), "A on E");
    assert!([0x51, 0x52].iter().all(|&k| slots.contains(&(SW_A as u8, k))), "{slots:?}");
    let served = keys.clone();
    for (s, &(_, k)) in slots.iter().enumerate() {
        assert!(font_point(&mut keys, SLOT_BASE + s as u32, KEY_BASE + u32::from(k)));
    }
    assert_eq!(keys, served, "each code already on its key's icon");
    crate::in_play::set_inputs([[None; 6]; 2]);
}

/// The codes here are the font's as the builder makes it (build-assets' prompts): the faces (the Switch, build-assets'
/// FACES, then the keyboard), the code points, the bases, the sticks' icons and ways, the default controls and movement
/// keys.
#[test]
fn the_codes_are_the_fonts_as_built() {
    use build_assets::prompts::{faces, glyphs, keys};

    assert_eq!(
        usize::try_from(FACES).unwrap(),
        faces::FACES.len() + 2,
        "the Switch, build-assets' FACES, then the keyboard"
    );
    assert_eq!(KEYBOARD, FACES - 1);
    assert_eq!(usize::try_from(PAD_ART_N).unwrap(), faces::PADS.len());
    assert_eq!((PADDLE as usize, PADDLES as usize), (faces::PADDLE, faces::PADDLE_ICON.len()));
    for (pad, icon) in (PADDLE..).zip(faces::PADDLE_ICON) {
        // (no controller known: a paddle's usual name, the Controls page's)
        let name = host_sys::bindings::pad_name(pad, -1, false);
        assert_eq!(icon.strip_prefix("steamdeck_button_"), Some(name.to_lowercase().as_str()), "input {pad}'s icon");
    }
    assert_eq!(SW_N, faces::SW.len());
    assert_eq!(
        (PAD_BASE, FACE_CODES, STATIC_AT, BIND_BASE, PADDLE_BASE),
        (glyphs::PAD_BASE, glyphs::FACE_CODES, glyphs::STATIC_AT, glyphs::BIND_BASE, glyphs::PADDLE_BASE)
    );
    assert_eq!(
        (KEY_BASE, SLOT_BASE, SLOTS, STICK_KEYS, STICK_GAME, DISC_BASE),
        (keys::KEY_BASE, keys::SLOT_BASE, keys::SLOTS as usize, keys::STICK_KEYS, keys::STICK_GAME, keys::DISC_BASE)
    );
    assert_eq!(*host_sys::bindings::RS_WAYS.start(), 26, "the discs in the ways' order from HOS_PAD_RS_UP");
    assert_eq!(SWITCH_CODE, faces::SWITCH);
    assert_eq!(STATIC_CODE, faces::STATIC.map(|(c, _)| c));
    assert_eq!(STICK_CODE, keys::STICKS.map(|(c, _, _)| c));
    let pad_names = SWITCH_PAD.map(|p| faces::PADS[usize::try_from(p).unwrap()]);
    assert_eq!(pad_names, faces::DEFAULT, "an unbound Switch button's pad input is build-assets' DEFAULT");

    // (L's icons first, then R's; a bit a way: up, down, left, right)
    let ways: Vec<u32> = keys::STICKS
        .iter()
        .take_while(|(_, s, _)| *s == keys::Stick::Move)
        .map(|(_, _, w)| w.chars().map(|c| 1u32 << "udlr".find(c).unwrap()).sum())
        .collect();
    assert_eq!(ways, STICK_WAYS);
    assert!(keys::STICKS[ways.len()..].iter().all(|(_, s, _)| *s == keys::Stick::Cam));
    assert_eq!(MOVE_DEFAULT, ['u', 'd', 'l', 'r'].map(|w| i32::try_from(keys::move_key(w)).unwrap()));

    // (the code points don't overlap)
    assert!(faces::PADS.len() <= STATIC_AT as usize && STATIC_AT as usize + STATIC_CODE.len() <= FACE_CODES as usize);
    const {
        assert!(KEY_BASE + 256 <= STICK_KEYS && STICK_KEYS + 16 <= STICK_GAME && STICK_GAME + 16 <= DISC_BASE);
    }
    const {
        assert!(SLOT_BASE as usize + SLOTS <= BIND_BASE as usize);
    }
}

/// The prompts' font as the builder makes it (build-assets' [`faces_font`](build_assets::prompts::glyphs::faces_font)),
/// from Kenney's fonts and a stand-in for the game's icon font: Kenney's keyboard font, a glyph of its own for each of the
/// game's codes.
fn built_font() -> Vec<u8> {
    use build_assets::font::FontEdit;
    use build_assets::prompts::{faces, glyphs, keys};
    use std::collections::{BTreeMap, BTreeSet};

    let third_party = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../third_party");
    let mut kenney = BTreeMap::new();
    for dir in ["kenney_input", "kenney_input_keyboard"] {
        for file in std::fs::read_dir(third_party.join(dir)).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|x| x == "otf") {
                kenney.insert(path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap());
            }
        }
    }
    let keyboard = FontEdit::new(&kenney[keys::FONT]).unwrap();
    let codes: BTreeSet<u32> = faces::SWITCH
        .into_iter()
        .chain(faces::SWITCH_ICON)
        .chain(faces::STATIC.map(|(c, _)| c))
        .chain(keys::STICKS.map(|(c, _, _)| c))
        .collect();
    let drawn: BTreeSet<u16> =
        keyboard.cmap().into_values().filter(|&g| keyboard.outline(g).bounds().is_some()).collect();
    assert!(drawn.len() >= codes.len());
    let game = keyboard.write(&codes.into_iter().zip(drawn).collect(), &BTreeSet::new()).unwrap();
    let fonts = glyphs::Fonts { game: &game, label: None, kenney: &kenney };
    glyphs::faces_font(&fonts, &faces::all_faces()).unwrap().font
}

/// The glyph of `code` in a font (its first format 4 subtable), 0 none.
fn glyph_in(otf: &[u8], code: u32) -> u32 {
    let Some(Ok((off, len))) = cmap_of(otf) else { return 0 };
    let cmap = &otf[off..off + len];
    cmap4_subtables(cmap).first().map_or(0, |&(so, sn)| cmap4_glyph(&cmap[so..so + sn], code))
}

/// Where each contour of an outline starts, 0 to 1 across and up its box.
fn in_its_box(o: &build_assets::font::outline::Outline) -> Vec<(f64, f64)> {
    let (x0, y0, x1, y1) = o.bounds().unwrap();
    o.contours.iter().map(|c| ((c.start.0 - x0) / (x1 - x0), (c.start.1 - y0) / (y1 - y0))).collect()
}

#[test]
fn a_control_shows_the_icon_of_the_pad_input_it_is_on() {
    // (#4360: each Switch button on each pad input, the paddles too, in the font the builder makes: the icon a text's code
    // draws and the one the font's own code is pointed at are the input's, no other input's, so never the default's)
    let font = built_font();
    let built = build_assets::font::FontEdit::new(&font).unwrap();
    let deck = include_bytes!("../../../../../third_party/kenney_input/kenney_input_steam_deck.otf");
    let deck = build_assets::font::FontEdit::new(deck).unwrap();
    for face in 0..KEYBOARD {
        // (the icon of button `b` on input `pad`)
        let icon_on = |b: usize, pad: i32| {
            let mut bind = default_bind();
            bind[b] = pad;
            let code = text_code(SWITCH_CODE[b], face, &bind, true, &[], |_, _| None).unwrap();
            assert_eq!(button_of(code, &[]), Some(b), "U+{code:04X} says its button");
            let again = text_code(code, face, &bind, true, &[], |_, _| None).unwrap();
            assert_eq!(again, code, "a text drawn again");
            let mut served = font.clone();
            bind_font(&mut served, face, &bind);
            let icon = glyph_in(&font, code);
            assert_eq!(
                glyph_in(&served, SWITCH_CODE[b]),
                icon,
                "face {face}, button {b} on input {pad}: the font's own"
            );
            icon
        };
        let icons: Vec<u32> = (0..PAD_ART_N).map(|pad| icon_on(0, pad)).collect();
        for (pad, icon) in icons.iter().enumerate() {
            assert_ne!(*icon, 0, "face {face}, input {pad}: an icon");
            assert_eq!(icons.iter().position(|i| i == icon), Some(pad), "face {face}, input {pad}: an icon of its own");
        }
        // (each paddle's own glyph, in proportion to its box: R4 is not L5)
        for (pad, name) in (PADDLE..).zip(build_assets::prompts::faces::PADDLE_ICON) {
            let (got, want) =
                (built.outline(icons[pad as usize] as u16), deck.outline(deck.glyph_by_name(name).unwrap()));
            let (got, want) = (in_its_box(&got), in_its_box(&want));
            assert_eq!(got.len(), want.len(), "face {face}, input {pad}: {name}");
            let near = got.iter().zip(&want).all(|(g, w)| (g.0 - w.0).abs() < 0.02 && (g.1 - w.1).abs() < 0.02);
            assert!(near, "face {face}, input {pad}: {name}");
        }
        for b in 1..SW_N {
            for pad in 0..PAD_ART_N {
                assert_eq!(icon_on(b, pad), icons[pad as usize], "face {face}, button {b} on input {pad}");
            }
        }
        // (the ocarina's note line: a note row on a paddle)
        for pad in PADDLE..PAD_ART_N {
            let bind = with_note_row(default_bind(), 0, pad, 0);
            let code = note_code(0, 0, face, &bind, |_, _| None);
            assert_eq!(glyph_in(&font, code), icons[pad as usize], "face {face}, the low D on input {pad}");
        }
    }
}

#[test]
fn a_font_from_before_the_paddles_icons_shows_the_defaults() {
    // (a developer's runtime over a base built before them: the default's icon, not a blank)
    let mut built = built_font();
    let font = build_assets::font::FontEdit::new(&built).unwrap();
    let paddles = |c: u32| {
        (PADDLE_BASE..PADDLE_BASE + SW_N as u32 * PADDLES).contains(&c)
            || (PAD_BASE..KEY_BASE).contains(&c)
                && (PADDLE as u32..PAD_ART_N as u32).contains(&((c - PAD_BASE) % FACE_CODES))
    };
    let codes = font.cmap().into_iter().filter(|&(c, _)| !paddles(c)).collect();
    let mut older = font.write(&codes, &SWITCH_CODE.into_iter().collect()).unwrap();
    let mut on_paddle = default_bind();
    on_paddle[0] = PADDLE;
    // (what the host chooses a control's first or second input by, before the font is bound)
    assert!(font_has_paddles(&built));
    assert!(!font_has_paddles(&older));
    assert!(!font_has_paddles(&built[..60]));
    bind_font(&mut older, 1, &on_paddle);
    let default = text_code(SWITCH_CODE[0], 1, &default_bind(), true, &[], |_, _| None).unwrap();
    let code = text_code(SWITCH_CODE[0], 1, &on_paddle, true, &[], |_, _| None).unwrap();
    let icon = guide_icon(1, PADDLE);
    // (the next font bound has them: tests sharing a process find the paddles built)
    bind_font(&mut built, 1, &on_paddle);
    assert_eq!(code, default);
    assert_ne!(glyph_in(&older, SWITCH_CODE[0]), 0);
    assert_eq!(glyph_in(&older, SWITCH_CODE[0]), glyph_in(&older, default));
    assert_eq!(icon, None);
    assert!(guide_icon(1, PADDLE).is_some());
}

/// What a text's code draws, as the font is built (build-assets' glyphs: a `BIND_BASE` code is its face's icon of its
/// pad input, a `STICK_GAME` code the game's own stick icon, a slot the key it is pointed at, a note line code the disc
/// or the N64's A it is pointed at).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shows {
    /// A face's icon of a pad input (`HOS_PAD_*`).
    Pad(u32, u32),
    /// The game's stick icon ([`STICK_CODE`]'s order: 7 R down, 8 R up, 10 R right, 11 R left).
    Stick(u32),
    /// A key's icon.
    Key(u32),
    /// A note's disc on a way of the right stick (0 up, 1 down, 2 left, 3 right), or 4 the N64's A (N64 ocarina button
    /// prompts').
    Disc(u32),
    /// Anything else: the code as it is.
    Code(u32),
}

fn shows(c: u32) -> Shows {
    let pads = FACES as u32 * SW_N as u32 * PADDLE as u32;
    if (BIND_BASE..BIND_BASE + pads).contains(&c) {
        let at = c - BIND_BASE;
        return Shows::Pad(at / PADDLE as u32 / SW_N as u32, at % PADDLE as u32);
    }
    if (STICK_GAME..STICK_GAME + 15).contains(&c) {
        return Shows::Stick(c - STICK_GAME);
    }
    // (a note line code: the icon the font where the game keeps it draws there, if it is one)
    if (NOTE_CODE_BASE..NOTE_CODE_BASE + NOTE_CODES as u32).contains(&c) {
        let g = guest_glyph(c);
        return (0..NOTE_ICONS as u32)
            .find(|&w| g != 0 && guest_glyph(DISC_BASE + w) == g)
            .map_or(Shows::Code(c), Shows::Disc);
    }
    if (SLOT_BASE..SLOT_BASE + SLOTS as u32).contains(&c)
        && let Some(&(_, k)) = lock(&LIVE_FONT).slots.get((c - SLOT_BASE) as usize)
    {
        return Shows::Key(u32::from(k));
    }
    Shows::Code(c)
}

/// The glyph the font where the game keeps it draws for `code` (its first format 4 subtable), 0 none.
fn guest_glyph(code: u32) -> u32 {
    let otf = fake::read(super::font_at(), lock(&FONT_SERVED).0 as usize - 8);
    let Some(Ok((off, len))) = cmap_of(&otf) else { return 0 };
    let cmap = &otf[off..off + len];
    cmap4_subtables(cmap).first().map_or(0, |&(so, sn)| cmap4_glyph(&cmap[so..so + sn], code))
}

/// The icons of a text, in order.
fn icons_of(t: &[u8]) -> Vec<u32> {
    let mut v = Vec::new();
    let mut copy = t.to_vec();
    rewrite(&mut copy, |c| {
        v.push(c);
        None
    });
    v
}

/// The font written live for an Xbox pad on the default controls: the controls.
fn xbox_font_live() -> [i32; BINDS] {
    let bind = default_bind();
    let mut font = font_found();
    assert!(bind_font(&mut font, 1, &bind) > 0);
    assert_eq!(font_write(&mut font, 1, &bind), FontWrite::Written);
    bind
}

/// A text box at `box_` whose text, at `text`, is the icon `code`, on a pane named `pane`.
fn icon_box(box_: u64, text: u64, code: u32, pane: &[u8]) {
    fake::write(text, &utf8(code));
    fake::write(text + 16, pane);
    fake::write_u64(box_ + 0xf0, text);
    fake::write_u32(box_ + 0x124, 3);
    fake::write_u64(box_ + 0x108, text + 16);
}

#[test]
fn the_ring_shows_its_prompts_input() {
    crate::in_play::set_inputs([[None, Some(1), None, None, None, Some(9)], [None; 6]]);
    let bind = xbox_font_live();
    let (box_, text) = (0x30_0000u64, 0x30_2000u64);
    fake::map(box_, 0x4000);
    icon_box(box_, text, SWITCH_CODE[SW_A], b"T_KeyA_00\0");
    hint_layout(0x60_0000, "DoCommand_00", &[box_; 5], 300.0, &[300.0; 6]);
    let shows = || {
        text_draw(box_);
        icons_of(&fake::read(text, 3))
    };
    assert_eq!(shows(), [pad_code(SW_A, bind[SW_A], 0, 1)], "no prompt read yet: as bound");
    crate::in_play::set_prompt_row(0, Some(crate::in_play::Row::PickUp));
    assert_eq!(shows(), [pad_code(SW_A, 9, 0, 1)], "the shoulder that picks up");
    crate::in_play::no_prompt_input();
    assert_eq!(shows(), [pad_code(SW_A, bind[SW_A], 0, 1)], "its own again");
    crate::in_play::set_inputs([[None; 6]; 2]);
}

#[test]
fn one_prompt_after_another_on_the_same_button_has_its_icon_laid_out_again() {
    use crate::in_play::{ALONE, Row, set_inputs, set_prompt_row};
    // (talking on one shoulder, picking up on the other)
    set_inputs([[None, Some(1), None, None, Some(10), Some(9)], [None; 6]]);
    xbox_font_live();
    let (box_, text) = (0x30_0000u64, 0x30_2000u64);
    fake::map(box_, 0x4000);
    icon_box(box_, text, SWITCH_CODE[ALONE], b"T_KeyL_00\0");
    hint_layout(0x60_0000, "DoCommand_00", &[box_; 5], 300.0, &[300.0; 6]);
    let pane = guest_u64(box_ + 8).unwrap();
    let marked = || {
        fake::write_u64(pane, 0xffff_ffff << 32); // (no bit set, each allowed)
        ring_icons_again();
        guest_u32(pane).unwrap()
    };
    set_prompt_row(ALONE, Some(Row::PickUp));
    text_layout(box_);
    assert_eq!(icons_of(&fake::read(text, 3)), [pad_code(ALONE, 9, 0, 1)]);
    assert_eq!(marked(), 0, "the same prompt: left as it is");
    set_prompt_row(ALONE, Some(Row::Talk));
    assert_eq!(marked(), 0x12_0000, "another input on it: laid out again");
    text_layout(box_);
    assert_eq!(icons_of(&fake::read(text, 3)), [pad_code(ALONE, 10, 0, 1)]);
    assert_eq!(marked(), 0, "once");
    crate::in_play::no_prompt_input();
    set_inputs([[None; 6]; 2]);
}

#[test]
fn the_basic_controls_picture_follows_an_in_play_layout_set_after_the_start() {
    xbox_font_live();
    let (box_, text) = (0x30_0000u64, 0x30_2000u64);
    fake::map(box_, 0x4000);
    // (prepared with A at the bottom and X on a shoulder)
    let face = 3;
    let mut binds = [0; SW_N];
    binds[..4].copy_from_slice(&[0, 1, 9, 3]);
    set_picture(face, &binds);
    let prepared = |input: i32| PAD_BASE + FACE_CODES * face as u32 + input as u32;
    icon_box(box_, text, prepared(0), b"T_IconR_00\0");
    hint_layout(0x60_0000, "PaControllerKeyR_00", &[box_; 5], 300.0, &[300.0; 6]);
    let shows = || {
        text_draw(box_);
        icons_of(&fake::read(text, 3))
    };
    let roll = |input: i32| crate::in_play::set_inputs([[None, Some(input), None, None, None, None], [None; 6]]);
    assert_eq!(shows(), [prepared(0)], "no row bound: as prepared");
    roll(1);
    assert_eq!(shows(), [pad_code(SW_A, 1, 1, face)], "the roll's input, as that controller draws it");
    roll(2);
    assert_eq!(shows(), [pad_code(SW_A, 2, 2, face)], "another layout");
    roll(9);
    assert_eq!(shows(), [prepared(0)], "a shoulder: its label is elsewhere on the picture");
    fake::write(text, &utf8(prepared(9)));
    roll(1);
    assert_eq!(shows(), [prepared(9)], "X prepared on a shoulder: left there");
    crate::in_play::set_inputs([[None; 6]; 2]);
}

/// The layout of an ocarina hint's line as the game built it, at `at`: its panes (its text, then the line's five
/// icons, whose text boxes point at theirs), each at `built`, the file having each where `file` says. The panes.
fn hint_layout(at: u64, name: &str, line: &[u64], built: f32, file: &[f32; 6]) -> Vec<u64> {
    use crate::layout::menus;
    fake::map(at, 0x4000);
    let (layout, res, names, objects) = (at, at + 0x200, at + 0x400, at + 0x500);
    let (records, strings, panes) = (at + 0x600, at + 0x1000, at + 0x2000);
    let string = |i: u64, s: &str| {
        fake::write(strings + 0x20 * i, format!("{s}\0").as_bytes());
        strings + 0x20 * i
    };
    assert!(menus::LAYOUT_RES.write(layout, res) && menus::LAYOUT_PANES.write(layout, panes));
    assert!(menus::LAYOUT_COUNT.write(layout, 6) && menus::RES_NAME.write(res, string(0, name)));
    assert!(menus::RES_PANE_NAMES.write(res, names));
    fake::write_u64(res + 0x28, objects);
    fake::write_u64(res + 0x30, names);
    fake::write_u64(res + 0x38, 8 << 32 | 6);
    (0..6u64)
        .map(|i| {
            let pane = panes + menus::PANE_SIZE * i;
            let named = if i == 0 { "T_Guide_00".to_owned() } else { format!("T_Icon_0{}", i - 1) };
            fake::write_u64(names + 8 * i, string(i + 1, &named));
            fake::write_u64(objects + 8 * i, records + 0x44 * i);
            fake::write_u32(records + 0x44 * i + 0x1c, file[i as usize].to_bits());
            fake::write_u32(pane + 4, 0x2_0060);
            assert!(menus::PANE_LAYOUT.write(pane, layout) && menus::OVERLAY_LOCAL_X.write(pane, built));
            if i > 0 {
                fake::write_u64(line[i as usize - 1] + 8, pane);
            }
            pane
        })
        .collect()
}

#[test]
fn an_ocarina_hint_on_screen_has_its_icons_where_the_file_has_them_now() {
    // (#4416: the hint's panes are built once, as the area loads, and the prompts space its icons in the file after it:
    // an LB on the fourth icon was drawn over the fifth. Its text and first two icons are its animation's to place)
    use crate::layout::menus;
    crate::video::start_note_wait_for_tests();
    let f = font_found();
    let bind = with_note_row(default_bind(), 4, 9, 0);
    let mut font = f.clone();
    assert!(bind_font(&mut font, 1, &bind) > 0);
    assert_eq!(font_write(&mut font, 1, &bind), FontWrite::Written);
    let (boxes, texts, names) = (0x30_0000u64, 0x30_2000u64, 0x30_3000u64);
    fake::map(boxes, 0x4000);
    let line: Vec<u64> = (0..5).map(|k| boxes + 0x260 * k).collect();
    for ((i, &b), button) in (0u64..).zip(&line).zip([6, 7, 3, 2, 0]) {
        fake::write(texts + 16 * i, &utf8(SWITCH_CODE[button]));
        fake::write(names + 16 * i, format!("T_Icon_0{i}\0").as_bytes());
        fake::write_u64(b + 0xf0, texts + 16 * i);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, names + 16 * i);
    }
    let draw = || line.iter().for_each(|&b| text_draw(b));
    let x = |panes: &[u64]| -> Vec<f32> { panes.iter().map(|&p| menus::OVERLAY_LOCAL_X.read(p).unwrap()).collect() };
    let moved = |panes: &[u64]| -> Vec<bool> {
        panes
            .iter()
            .map(|&p| {
                let was = guest_u32(p).unwrap();
                fake::write_u32(p, 0);
                was & menus::OVERLAY_DIRTY_TRANSFORM != 0
            })
            .collect()
    };

    let spread = [-147.0, 27.0, 148.0, 269.0, 359.0, 480.0];
    for (k, name) in (0u64..).zip(["PaGuideKeyOcarinaInput_00", "PaGuideKeyOcarinaInput_01", "PaGuideKeyCapture_00"]) {
        let at = 0x60_0000 + 0x1_0000 * k;
        let panes = hint_layout(at, name, &line, 300.0, &spread);
        draw();
        assert_eq!(x(&panes), [300.0, 300.0, 300.0, 269.0, 359.0, 480.0], "{name}");
        assert_eq!(moved(&panes), [false, false, false, true, true, true], "{name}: the game told to place them");
        draw();
        assert_eq!(moved(&panes), [false; 6], "{name}: there already, left alone");
        // (the hint's buttons changed while it is up, the file's places with them)
        fake::write_u32(at + 0x600 + 0x44 * 4 + 0x1c, 390f32.to_bits());
        draw();
        assert_eq!(x(&panes)[3..], [269.0, 390.0, 480.0], "{name}: changed while it is up");
        assert_eq!(moved(&panes), [false, false, false, false, true, false], "{name}: only the one moved");
    }

    // (left as built: another layout showing the same five; a pane past its layout's; and no place a file can mean)
    let panes = hint_layout(0x70_0000, "PaGuideKey_00", &line, 300.0, &spread);
    draw();
    assert_eq!(x(&panes), [300.0; 6], "another layout's");
    let panes = hint_layout(0x71_0000, "PaGuideKeyCapture_00", &line, 300.0, &spread);
    assert!(menus::LAYOUT_COUNT.write(0x71_0000, 5));
    draw();
    assert_eq!(x(&panes)[5], 300.0, "past its layout's panes");
    let panes = hint_layout(0x72_0000, "PaGuideKeyCapture_00", &line, 300.0, &[f32::NAN; 6]);
    draw();
    assert_eq!(x(&panes), [300.0; 6], "no place");
}

/// `bind` with the Ocarina note rows as kingo's N64 layout (#1303): the low D (L) on the pad input of Switch A, F (R)
/// on the right stick's down, A (A) right, B (Y) left, the high D (X) up (host_sys RS_WAYS: 26 up, 27 down, 28 left,
/// 29 right). The line (L R Y X A) then shows: A's input, then the discs down, left, up, right.
fn stick_rows(bind: [i32; BINDS]) -> [i32; BINDS] {
    let a = bind[0];
    [(0, a), (1, 27), (2, 29), (3, 28), (4, 26)].into_iter().fold(bind, |b, (row, pad)| with_note_row(b, row, pad, 0))
}

/// `bind` with the Ocarina note rows' pad inputs as N64 ocarina button prompts show them (host/prompts_binds.c): the low
/// D (L) the N64's A (host_sys N64_A, 30), the others as [`stick_rows`].
fn n64_rows(bind: [i32; BINDS]) -> [i32; BINDS] {
    with_note_row(stick_rows(bind), 0, host_sys::bindings::N64_A, 0)
}

/// The fake game's memory reset and [`font`] served and found where the game keeps it, as the engine callbacks' test
/// finds it; the font.
fn font_found() -> Vec<u8> {
    font_found_of(font())
}

/// [`font_found`] of this font.
fn font_found_of(f: Vec<u8>) -> Vec<u8> {
    fake::reset();
    // (the text boxes' fields where the core's table puts them, as the lift gives them to the game)
    crate::locations::fake::set_fields(crate::layout::queries::BUILD);
    let n = f.len() as u32 + 8;
    let mut head = [0u8; 64];
    head.copy_from_slice(&f[..64]);
    let (slot, face, stream, font_at) = (0x10_0000u64, 0x10_1000u64, 0x10_2000u64, 0x20_0000u64);
    fake::map(0x10_0000, 0x4000);
    fake::map(font_at - 8, 0x2000);
    fake::write_u64(slot + 8, face);
    fake::write_u64(face + 192, stream);
    fake::write_u64(stream, font_at - 8);
    fake::write_u64(stream + 8, u64::from(n));
    fake::write(font_at, &f);
    set_font_served(n, &head);
    set_keyboard_built(true);
    OTHER_FACE.store(0, Ordering::Relaxed);
    glyph(slot);
    assert_eq!(super::font_at(), font_at);
    f
}

#[test]
fn the_ocarina_note_line_follows_the_note_rows_on_the_right_stick() {
    // (the game's state as the engine callbacks' test has it: each test in a process of its own, as nextest runs them)
    // (the ocarina waiting for a note, as the line is up: a line found is kept for the wait)
    crate::video::start_note_wait_for_tests();
    // (the line under the ocarina's staff as it waits for a note: "Play a note" L R Y X A, each icon a text box of its
    // own, panes T_Icon_00 to _04. The rows as the N64 played: the low D on A's input, the others the right stick's
    // ways, host/nn_hid.c oc_notes)
    let f = font_found();

    // (a text box: its text at +0xf0, its length at +0x124, its status words at +8, its pane's name at +0x108; the
    // line's five 0x260 apart, as the game makes them)
    let (sw_a, sw_b, sw_x, sw_y, sw_l, sw_r) = (0, 1, 2, 3, 6, 7);
    let (boxes, apart, texts, names, status) = (0x30_0000u64, 0x260u64, 0x30_2000u64, 0x30_3000u64, 0x30_3800u64);
    fake::map(boxes, 0x4000);
    let make_box = |b: u64, name: &str, button: usize, i: u64| {
        let (t, nm) = (texts + 16 * i, names + 16 * i);
        fake::write(t, &utf8(SWITCH_CODE[button]));
        let mut z = name.as_bytes().to_vec();
        z.push(0);
        fake::write(nm, &z);
        fake::write_u64(b + 0xf0, t);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, nm);
        fake::write_u64(b + 8, status + 8 * i);
        fake::write_u32(status + 8 * i, 1);
        fake::write_u32(status + 8 * i + 4, 0x20000);
    };
    let line: Vec<u64> = (0..5).map(|k| boxes + k * apart).collect();
    for (k, (&b, button)) in line.iter().zip([sw_l, sw_r, sw_y, sw_x, sw_a]).enumerate() {
        make_box(b, &format!("T_Icon_0{k}"), button, k as u64);
    }
    // (B, "Cancel", in a pane of its own; and another hint's T_Icon_00 showing L with no note line around it)
    let cancel = boxes + 6 * apart;
    make_box(cancel, "T_B_00", sw_b, 6);
    let other = boxes + 10 * apart;
    make_box(other, "T_Icon_00", sw_l, 10);
    // (a T_Icon_04 showing A at the start of its memory: the line's other boxes would be in memory nothing maps, left
    // unread)
    let lone = 0x50_0000u64;
    fake::map(lone, 0x1000);
    make_box(lone, "T_Icon_04", sw_a, 11);
    let draw = |all: &[u64]| -> Vec<Shows> {
        all.iter()
            .map(|&b| {
                text_draw(b);
                shows(icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0])
            })
            .collect()
    };
    let install = |face: i32, bind: &[i32; BINDS]| {
        let mut font = f.clone();
        assert!(bind_font(&mut font, face, bind) > 0);
        assert_eq!(font_write(&mut font, face, bind), FontWrite::Written);
    };
    let all: Vec<u64> = line.iter().copied().chain([cancel, other, lone]).collect();

    // (an Xbox pad, the default controls: Switch A on the pad's east button, as the Switch has it)
    let plain = default_bind();
    let stick = stick_rows(plain);
    let xbox = 1;
    let as_bound = |b: usize| shows(text_code(SWITCH_CODE[b], xbox, &plain, true, &[], |_, _| None).unwrap());
    let switch2: Vec<Shows> = [sw_l, sw_r, sw_y, sw_x, sw_a, sw_b, sw_l, sw_a].into_iter().map(as_bound).collect();
    let n64 = vec![
        Shows::Pad(xbox as u32, plain[sw_a] as u32),
        Shows::Disc(1),
        Shows::Disc(2),
        Shows::Disc(0),
        Shows::Disc(3),
    ];

    install(xbox, &plain);
    assert_eq!(draw(&all), switch2, "no row set: L R Y X A and B as bound");

    install(xbox, &stick);
    let mut want = n64.clone();
    want.extend([as_bound(sw_b), as_bound(sw_l), as_bound(sw_a)]);
    assert_eq!(
        draw(&all),
        want,
        "the low D on A's input, the others their discs; Cancel, another hint's L and a lone A as bound"
    );
    assert_eq!(
        u32::from_le_bytes(fake::read(status, 4).try_into().unwrap()) & 0x20000,
        0x20000,
        "the box laid out again"
    );
    assert_eq!(draw(&all), want, "drawn again: the line still known as the note line");

    // (the rows cleared while the line is up: its buttons again; set again: the discs again)
    install(xbox, &plain);
    assert_eq!(draw(&all), switch2, "the rows cleared");
    install(xbox, &stick);
    assert_eq!(draw(&line), n64, "the rows set again");
    // (one row moved to another way: its disc follows on a code of its own, and the code it had stays on its disc: the
    // game keeps each code's glyph as first drawn, whatever the font says later)
    let code = |b: u64| icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0];
    let down = code(line[1]);
    install(xbox, &with_note_row(stick, 1, 26, 0));
    assert_eq!(draw(&line[1..2]), [Shows::Disc(0)], "F on the stick's up");
    assert_ne!(code(line[1]), down, "F on another code: the one it had was drawn as the down disc");
    assert_eq!(shows(down), Shows::Disc(1), "the code it had still on the down disc");

    // (N64 ocarina button prompts: host/prompts_binds.c shows the rows as the N64's A and C buttons, whatever plays them:
    // the low D the N64's A, on a code of its own; the others their ways' discs. The other boxes still as bound)
    install(xbox, &n64_rows(plain));
    let mut want = vec![Shows::Disc(4), Shows::Disc(1), Shows::Disc(2), Shows::Disc(0), Shows::Disc(3)];
    want.extend([as_bound(sw_b), as_bound(sw_l), as_bound(sw_a)]);
    assert_eq!(draw(&all), want, "the low D the N64's A, the others the C buttons' arrows");
    assert_eq!(note_code_button(code(line[0])), Some(sw_l), "the N64's A's code says L, the low D's button");
    assert_eq!(draw(&all), want, "drawn again");

    // (the keyboard face: the rows have no key, so each note its button's key, as it plays there)
    install(KEYBOARD, &stick);
    let keyed: Vec<Shows> = draw(&line);
    assert_eq!(keyed[..2], [Shows::Key(plain[SW_N + sw_l] as u32), Shows::Key(plain[SW_N + sw_r] as u32)]);
    assert_eq!(keyed[3..], [Shows::Key(plain[SW_N + sw_x] as u32), Shows::Key(plain[SW_N + sw_a] as u32)]);

    // (a box of the line found showing another button, its memory another hint's since: the line forgotten, its low D
    // back to L as bound)
    install(xbox, &stick);
    assert_eq!(draw(&line), n64);
    fake::write(guest_u64(line[4] + 0xf0).unwrap(), &utf8(SWITCH_CODE[sw_b]));
    draw(&line[4..]);
    assert_eq!(draw(&line[..1]), [as_bound(sw_l)], "the line forgotten");

    // (the line found again; then drawn as the wait is over, a song playing back, the line whole: still the line's
    // icons, the line checked whole)
    fake::write(guest_u64(line[4] + 0xf0).unwrap(), &utf8(SWITCH_CODE[sw_a]));
    assert_eq!(draw(&line), n64, "the line found again");
    crate::video::force_note_wait_for_tests(crate::video::NoteWait::Off);
    assert_eq!(draw(&line), n64, "the line drawn after the wait");
    // (the hint gone, no wait on, another made in its memory, its panes named as the line's are, as the game's hints
    // share their names: a lone T_Icon_00 showing L, the boxes after it no longer the line's. As bound: with no wait
    // on, nothing is kept)
    let names_at: Vec<u64> = line.iter().map(|&b| guest_u64(b + 0x108).unwrap()).collect();
    fake::write(guest_u64(line[0] + 0xf0).unwrap(), &utf8(SWITCH_CODE[sw_l]));
    for &b in &line[1..] {
        fake::write_u64(b + 0x108, names + 0x400);
    }
    fake::write(names + 0x400, b"T_Other\0");
    assert_eq!(draw(&line[..1]), [as_bound(sw_l)], "another hint's L where the line was");
    // (the line made again and found in a wait; the next wait, the same in its memory: a new wait forgets the line. As
    // bound)
    for (&b, &at) in line.iter().zip(&names_at) {
        fake::write_u64(b + 0x108, at);
    }
    crate::video::start_note_wait_for_tests();
    assert_eq!(draw(&line), n64, "the line found in a wait");
    // (kept while the wait is on: a neighbour's name unreadable, which would fail the line were it read again)
    fake::write_u64(line[1] + 0x108, 0x7000_0000);
    assert_eq!(draw(&line[..1]), n64[..1], "the line kept in its wait");
    fake::write_u64(line[1] + 0x108, names_at[1]);
    crate::video::start_note_wait_for_tests();
    fake::write(guest_u64(line[0] + 0xf0).unwrap(), &utf8(SWITCH_CODE[sw_l]));
    for &b in &line[1..] {
        fake::write_u64(b + 0x108, names + 0x400);
    }
    assert_eq!(draw(&line[..1]), [as_bound(sw_l)], "another hint's L in the next wait");
}

#[test]
fn the_ocarina_note_lines_icons_leave_the_prompts_sharing_their_texts_as_bound() {
    // (the game's one-icon texts are shared: every text box showing a button's icon points at the same bytes, the note
    // line's T_Icon_04 (A) and the pause menu's Select alike, as a probe build logged. A text the line rewrites for a
    // note on the right stick is then drawn by the other boxes too, which show their button as bound)
    crate::video::start_note_wait_for_tests();
    let f = font_found();
    let (sw_a, sw_x, sw_y, sw_l, sw_r) = (0, 2, 3, 6, 7);
    let (boxes, apart, texts, names, status) = (0x30_0000u64, 0x260u64, 0x30_2000u64, 0x30_3000u64, 0x30_3800u64);
    fake::map(boxes, 0x4000);
    // (a box whose text is at text, its pane named name; i: where its name and status words go)
    let make_box = |b: u64, name: &str, text: u64, i: u64| {
        let nm = names + 16 * i;
        let mut z = name.as_bytes().to_vec();
        z.push(0);
        fake::write(nm, &z);
        fake::write_u64(b + 0xf0, text);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, nm);
        fake::write_u64(b + 8, status + 8 * i);
        fake::write_u32(status + 8 * i, 1);
        fake::write_u32(status + 8 * i + 4, 0x20000);
    };
    // (the line, L R Y X A, each its button's shared text)
    let notes = [sw_l, sw_r, sw_y, sw_x, sw_a];
    let text_of = |button: usize| texts + 16 * button as u64;
    for &button in &notes {
        fake::write(text_of(button), &utf8(SWITCH_CODE[button]));
    }
    let line: Vec<u64> = (0..5).map(|k| boxes + k * apart).collect();
    for (k, (&b, &button)) in line.iter().zip(&notes).enumerate() {
        make_box(b, &format!("T_Icon_0{k}"), text_of(button), k as u64);
    }
    // (other hints' boxes on the same texts: the pause menu's Select (A) and Save as New (X), and prompts of R and Y)
    let others: Vec<(u64, usize)> = [sw_a, sw_x, sw_r, sw_y]
        .iter()
        .enumerate()
        .map(|(i, &button)| (boxes + (8 + 2 * i as u64) * apart, button))
        .collect();
    for (i, &(b, button)) in others.iter().enumerate() {
        make_box(b, "T_Icon_00", text_of(button), 8 + i as u64);
    }
    let draw = |b: u64| -> Shows {
        text_draw(b);
        shows(icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0])
    };

    // (an Xbox pad, the default controls; the rows R A Y X on the right stick's ways)
    let bind = stick_rows(default_bind());
    let xbox = 1;
    let mut installed = f.clone();
    assert!(bind_font(&mut installed, xbox, &bind) > 0);
    assert_eq!(font_write(&mut installed, xbox, &bind), FontWrite::Written);
    let as_bound = |b: usize| shows(text_code(SWITCH_CODE[b], xbox, &bind, true, &[], |_, _| None).unwrap());
    let discs = [Shows::Disc(1), Shows::Disc(2), Shows::Disc(0), Shows::Disc(3)];
    assert_eq!(line[1..].iter().map(|&b| draw(b)).collect::<Vec<_>>(), discs, "the line: R Y X A their discs");

    // (another box on A's text drawn while the line is up, the two on screen at once: each draws its own, laid out
    // again)
    assert_eq!(draw(others[0].0), as_bound(sw_a), "A's other box while the line is up");
    assert_eq!(draw(line[4]), discs[3], "the line's A drawn after it: its disc again");

    // (the ocarina put away, the wait over; the pause menu opened: its prompts as bound, not the line's discs)
    crate::video::force_note_wait_for_tests(crate::video::NoteWait::Off);
    for &(b, button) in &others {
        assert_eq!(draw(b), as_bound(button), "Switch button {button}, sharing its text with the note line");
    }

    // (the ocarina taken out again: the line's icons the discs again)
    crate::video::start_note_wait_for_tests();
    assert_eq!(line.iter().map(|&b| draw(b)).collect::<Vec<_>>()[1..], discs, "the line again");
}

#[test]
fn without_the_disc_codes_the_ocarina_note_line_shows_its_buttons_as_bound() {
    // (a build without the keyboard face: its font has no spare codes, so none for the line's discs. A note on a way of
    // the right stick shows its button as bound; a row's pad input still shows)
    crate::video::start_note_wait_for_tests();
    let f = font_found_of(font_with(false));
    let (boxes, apart, texts, names) = (0x30_0000u64, 0x260u64, 0x30_2000u64, 0x30_3000u64);
    fake::map(boxes, 0x4000);
    let notes = [6usize, 7, 3, 2, 0];
    let line: Vec<u64> = (0..5).map(|k| boxes + k * apart).collect();
    for (k, (&b, &button)) in line.iter().zip(&notes).enumerate() {
        let (t, nm) = (texts + 16 * k as u64, names + 16 * k as u64);
        fake::write(t, &utf8(SWITCH_CODE[button]));
        fake::write(nm, format!("T_Icon_0{k}\0").as_bytes());
        fake::write_u64(b + 0xf0, t);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, nm);
    }
    let bind = stick_rows(default_bind());
    let xbox = 1;
    let mut installed = f.clone();
    assert!(bind_font(&mut installed, xbox, &bind) > 0);
    assert_eq!(font_write(&mut installed, xbox, &bind), FontWrite::Written);
    let as_bound = |b: usize| shows(text_code(SWITCH_CODE[b], xbox, &bind, true, &[], |_, _| None).unwrap());
    let drawn: Vec<Shows> = line
        .iter()
        .map(|&b| {
            text_draw(b);
            shows(icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0])
        })
        .collect();
    assert_eq!(drawn[0], Shows::Pad(xbox as u32, bind[0] as u32), "the low D its row's pad input, A's");
    let want: Vec<Shows> = notes[1..].iter().map(|&b| as_bound(b)).collect();
    assert_eq!(drawn[1..], want, "R Y X A as bound");
}

#[test]
fn a_font_without_the_n64_a_shows_the_low_d_as_bound() {
    // (a font built before the N64's A: its four discs, no fifth icon. The low D then shows its button as bound and the
    // other notes still their discs. The host shows every note as bound over textures that old (host/prompts_binds.c):
    // this is the font's own guard)
    crate::video::start_note_wait_for_tests();
    let mut singles = font_of(6);
    singles.extend((0..NOTE_CODES as u32).map(|i| NOTE_CODE_BASE + i));
    let f = font_found_of(font_of_singles_icons(singles, 4));
    let (boxes, apart, texts, names) = (0x30_0000u64, 0x260u64, 0x30_2000u64, 0x30_3000u64);
    fake::map(boxes, 0x4000);
    let notes = [6usize, 7, 3, 2, 0];
    let line: Vec<u64> = (0..5).map(|k| boxes + k * apart).collect();
    for (k, (&b, &button)) in line.iter().zip(&notes).enumerate() {
        let (t, nm) = (texts + 16 * k as u64, names + 16 * k as u64);
        fake::write(t, &utf8(SWITCH_CODE[button]));
        fake::write(nm, format!("T_Icon_0{k}\0").as_bytes());
        fake::write_u64(b + 0xf0, t);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, nm);
    }
    let bind = n64_rows(default_bind());
    let xbox = 1;
    let mut installed = f.clone();
    assert!(bind_font(&mut installed, xbox, &bind) > 0);
    assert_eq!(font_write(&mut installed, xbox, &bind), FontWrite::Written);
    assert_eq!(lock(&LIVE_FONT).note_icons, 0b1111, "the four discs, no N64's A");
    let drawn: Vec<Shows> = line
        .iter()
        .map(|&b| {
            text_draw(b);
            shows(icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0])
        })
        .collect();
    let as_bound = shows(text_code(SWITCH_CODE[notes[0]], xbox, &bind, true, &[], |_, _| None).unwrap());
    assert_eq!(drawn[0], as_bound, "the low D's button as bound");
    assert_eq!(drawn[1..], [Shows::Disc(1), Shows::Disc(2), Shows::Disc(0), Shows::Disc(3)], "R Y X A their discs");
}

#[test]
fn the_keys_leave_the_note_lines_codes_to_it() {
    // (a font with every spare code, all but the note line's twenty-five given to keys)
    let f = font_found_of(font_with_slots(SLOTS as u32));
    let bind = stick_rows(default_bind());
    let mut keyboard = f.clone();
    assert!(bind_font(&mut keyboard, KEYBOARD, &bind) > 0);
    assert_eq!(font_write(&mut keyboard, KEYBOARD, &bind), FontWrite::Written);
    let mut live = lock(&LIVE_FONT);
    // (each a button on a key, none of them A on E)
    live.slots = (0..KEY_SLOTS).map(|s| ((s / 200) as u8 + 1, (s % 200) as u8 + 0x30)).collect();
    assert_eq!(key_slot(&mut live.slots, 0, 0x45, true), None, "the next key: no code left for it");
    assert_eq!(live.slots.len(), KEY_SLOTS);
    drop(live);
    // (the next font written: the line's codes on their icons still)
    let mut again = f.clone();
    assert!(bind_font(&mut again, KEYBOARD, &bind) > 0);
    assert_eq!(font_write(&mut again, KEYBOARD, &bind), FontWrite::Written);
    for c in 0..NOTE_CODES as u32 {
        let g = guest_glyph(NOTE_CODE_BASE + c);
        assert!(g != 0 && g == guest_glyph(DISC_BASE + c % NOTE_ICONS as u32), "the line's code {c} on its icon");
    }
    assert_eq!(lock(&LIVE_FONT).note_icons, 0b1_1111, "every icon");
    // (the codes given back: tests sharing a process find none given)
    lock(&LIVE_FONT).slots.clear();
}

#[test]
fn the_ocarina_note_line_shows_the_note_rows_inputs_column_by_column() {
    // (a note row plays its note in place of its Switch button in the column it is bound in (host/nn_hid.c oc_notes), so
    // the line under the staff names the input that plays it on this face: a row's pad input on a pad, its key on the
    // keyboard; the other column the button's. The game's one-icon texts are shared: another box on the same text, the
    // pause menu's Save as New on X's, shows X as bound)
    crate::video::start_note_wait_for_tests();
    let f = font_found();
    let (sw_a, sw_x, sw_y, sw_l, sw_r) = (0, 2, 3, 6, 7);
    let (boxes, apart, texts, names, status) = (0x30_0000u64, 0x260u64, 0x30_2000u64, 0x30_3000u64, 0x30_3800u64);
    fake::map(boxes, 0x4000);
    let make_box = |b: u64, name: &str, text: u64, i: u64| {
        let nm = names + 16 * i;
        fake::write(nm, format!("{name}\0").as_bytes());
        fake::write_u64(b + 0xf0, text);
        fake::write_u32(b + 0x124, 3);
        fake::write_u64(b + 0x108, nm);
        fake::write_u64(b + 8, status + 8 * i);
        fake::write_u32(status + 8 * i, 1);
        fake::write_u32(status + 8 * i + 4, 0x20000);
    };
    let notes = [sw_l, sw_r, sw_y, sw_x, sw_a];
    let text_of = |button: usize| texts + 16 * button as u64;
    for &button in &notes {
        fake::write(text_of(button), &utf8(SWITCH_CODE[button]));
    }
    let line: Vec<u64> = (0..5).map(|k| boxes + k * apart).collect();
    for (k, (&b, &button)) in line.iter().zip(&notes).enumerate() {
        make_box(b, &format!("T_Icon_0{k}"), text_of(button), k as u64);
    }
    let save_as_new = boxes + 8 * apart;
    make_box(save_as_new, "T_Icon_00", text_of(sw_x), 8);
    let draw = |b: u64| -> Shows {
        text_draw(b);
        shows(icons_of(&fake::read(guest_u64(b + 0xf0).unwrap(), 3))[0])
    };
    let draw_line = || line.iter().map(|&b| draw(b)).collect::<Vec<_>>();
    let install = |face: i32, bind: &[i32; BINDS]| {
        let mut font = f.clone();
        assert!(bind_font(&mut font, face, bind) > 0);
        assert_eq!(font_write(&mut font, face, bind), FontWrite::Written);
    };

    // (the rows (L R A Y X): L on the key J alone, R on the D-pad's left and the key K, X on the D-pad's up; Y and A
    // unset, their buttons playing them)
    let (row_l, row_r, row_x) = (0, 1, 4);
    let (dpad_up, dpad_left) = (11, 13);
    let plain = default_bind();
    let bind =
        with_note_row(with_note_row(with_note_row(plain, row_l, -1, 0x4A), row_r, dpad_left, 0x4B), row_x, dpad_up, 0);
    let xbox = 1;
    install(xbox, &bind);
    let as_bound = |face: i32, b: usize| shows(text_code(SWITCH_CODE[b], face, &bind, true, &[], |_, _| None).unwrap());
    assert_eq!(
        draw_line(),
        [
            as_bound(xbox, sw_l),
            Shows::Pad(xbox as u32, dpad_left as u32),
            as_bound(xbox, sw_y),
            Shows::Pad(xbox as u32, dpad_up as u32),
            as_bound(xbox, sw_a)
        ],
        "an Xbox pad: L's row a key alone, so L as bound (the pad's L plays it); R and X the rows' pad inputs; Y, A as bound"
    );

    // (the ocarina put away: X's other box as bound)
    crate::video::force_note_wait_for_tests(crate::video::NoteWait::Off);
    assert_eq!(draw(save_as_new), as_bound(xbox, sw_x), "Save as New, sharing X's text with the line");

    // (the keyboard face: the rows' keys; X's row has none, so X's button's key (R), which plays it there)
    crate::video::start_note_wait_for_tests();
    install(KEYBOARD, &bind);
    assert_eq!(
        draw_line(),
        [
            Shows::Key(0x4A),
            Shows::Key(0x4B),
            as_bound(KEYBOARD, sw_y),
            Shows::Key(bind[SW_N + sw_x] as u32),
            Shows::Key(bind[SW_N + sw_a] as u32)
        ],
        "the keyboard: the rows' keys, else the buttons'"
    );

    // (R's row on a way of the right stick: its disc on a pad; on the keyboard still its key)
    let on_stick = with_note_row(bind, row_r, 27, 0x4B);
    install(xbox, &on_stick);
    assert_eq!(draw_line()[1], Shows::Disc(1), "R on the stick's down");
    install(KEYBOARD, &on_stick);
    assert_eq!(draw_line()[1], Shows::Key(0x4B), "the keyboard: R's row's key");

    // (the rows cleared: the line's buttons as bound again)
    install(xbox, &plain);
    let as_bound = |b: usize| shows(text_code(SWITCH_CODE[b], xbox, &plain, true, &[], |_, _| None).unwrap());
    assert_eq!(draw_line(), notes.map(as_bound), "the rows cleared");
    lock(&LIVE_FONT).slots.clear();
}

/// A button on an input without an icon shows its default in the layout the other face buttons are on, in the texts, the
/// ocarina's note line and the font: Layout preset Xbox / PC (a new profile's with an Xbox pad) has A B X Y on the pad inputs 0 to 3, Swap
/// Face A and B there and X and Y as the Switch has them.
#[test]
fn a_button_without_an_icon_shows_its_default_in_the_layout_the_others_are_on() {
    // (past every pad input, as a paddle is in a font from before their icons)
    const NO: i32 = PAD_N;
    let xbox = 1;
    let (nintendo, pc, swap_face) = ([1, 0, 3, 2], [0, 1, 2, 3], [0, 1, 3, 2]);
    let icon = |code: u32| (code - BIND_BASE) as i32 % PADDLE;
    let font_of = |bind: &[i32; BINDS]| {
        let mut f = font();
        bind_font(&mut f, xbox, bind);
        f
    };
    let shown = |on: [i32; 4], b: usize| {
        let mut bind = default_bind();
        bind[..4].copy_from_slice(&on);
        icon(button_code(b, b, xbox, &bind, |_, _| None))
    };
    for layout in [nintendo, pc, swap_face] {
        for b in 0..4 {
            let mut bind = default_bind();
            bind[..4].copy_from_slice(&layout);
            let whole = font_of(&bind);
            bind[b] = NO;
            assert_eq!(shown(bind[..4].try_into().unwrap(), b), layout[b], "{layout:?}, button {b} without an icon");
            assert_eq!(
                font_of(&bind),
                whole,
                "{layout:?}, button {b} without an icon: the font as with it on its default"
            );
            // (its note's row on one too, where the line has one)
            bind[b] = layout[b];
            if let Some(j) = NOTE_LINE.iter().position(|&n| n == b) {
                bind[NOTE_ROW_PAD + NOTE_ROW[j]] = NO;
                assert_eq!(icon(note_code(j, 0, xbox, &bind, |_, _| None)), layout[b], "{layout:?}, note {j}");
            }
        }
    }
    assert_eq!([shown([NO, NO, 2, 3], 0), shown([NO, NO, 2, 3], 1)], [0, 1], "A and B both: X and Y say the layout");
    // (X and Y both: A and B on the south and the east say Xbox / PC, which Swap Face has them on too)
    assert_eq!([shown([0, 1, NO, NO], 2), shown([0, 1, NO, NO], 3)], [2, 3], "X and Y both, A and B as Xbox / PC");
    assert_eq!([shown([1, 0, NO, NO], 2), shown([1, 0, NO, NO], 3)], [3, 2], "X and Y both, A and B as the Switch");
    // (nothing says one: Layout preset Auto's for the controller shown, the keyboard's prompts as the Switch's)
    let mut none = default_bind();
    none[..4].fill(NO);
    none[SW_N..SW_N + 4].fill(0);
    for face in 0..FACES {
        let layout = if face == 0 || face == KEYBOARD { nintendo } else { pc };
        for (b, &on) in layout.iter().enumerate() {
            assert_eq!(icon(button_code(b, b, face, &none, |_, _| None)), on, "face {face}, button {b}");
        }
    }
    none[NOTE_ROW_PAD + NOTE_ROW[4]] = NO;
    assert_eq!(icon(note_code(4, 0, xbox, &none, |_, _| None)), 0, "the A note's");
    let mut whole = none;
    whole[..4].copy_from_slice(&pc);
    assert_eq!(font_of(&none), font_of(&whole), "the font as Xbox / PC");
    assert_eq!(shown([NO, 4, 2, 0], 0), 1, "the south button is Y's, the east one free");
}

/// An icon's code is read back as the input it was given for, as a hint kept out of play needs it.
#[test]
fn an_icons_code_says_its_input() {
    for face in 0..KEYBOARD {
        for b in 0..SW_N {
            for pad in (0..PAD_ART_N).filter(|&p| has_icon(p)) {
                let c = pad_code(b, pad, 0, face);
                assert_eq!(input_shown(c, face, &[]), Some(pad), "face {face}, button {b}, input {pad}");
                // (a paddle's icon is one for every face, the others' are each face's own)
                let other = input_shown(c, (face + 1) % KEYBOARD, &[]);
                assert_eq!(other, (pad >= PADDLE).then_some(pad), "face {face}'s on another, button {b}, input {pad}");
            }
        }
    }
}

#[test]
fn the_hint_row_shows_the_in_play_inputs() {
    use crate::actors::carries;
    use crate::layout::actors as layout;
    use crate::locations::{Location, fake as locations};
    let bind = xbox_font_live();

    // (Link, with his lifter)
    let (link, components, movement, vtable, lifter) =
        (0x8000_0000u64, 0x8001_0000u64, 0x8002_0000u64, 0x8003_0000u64, 0x8004_0000u64);
    for a in [link, components, movement, vtable, lifter] {
        fake::map(a, 0x1000);
    }
    locations::reset();
    locations::set_fields(crate::layout::queries::BUILD);
    locations::set(Location::actors_vtable, vtable);
    fake::write_u64(link, vtable);
    fake::write_u64(link + layout::COMPONENTS.offset(), components);
    fake::write_u64(components + 800, movement);
    fake::write_u64(movement + 24, link);
    fake::write_u64(components + layout::LIFTER.offset(), lifter);
    fake::set_now(1_000);
    crate::player::seen(link);
    let lifts = |state: u32| fake::write_u32(lifter + layout::LIFTER_STATE.offset(), state);

    // (two hints of A, "Set Down" and another layout's, drawing the same text, as the game shares it)
    let (boxes, text) = (0x30_0000u64, 0x30_2000u64);
    fake::map(boxes, 0x4000);
    let (hint, other) = (boxes, boxes + 0x1000);
    for b in [hint, other] {
        icon_box(b, text, SWITCH_CODE[SW_A], b"T_Icon_00\0");
    }
    hint_layout(0x60_0000, "PaGuideKeyCapture_00", &[hint; 5], 300.0, &[300.0; 6]);
    hint_layout(0x61_0000, "PaGuideKey_00", &[other; 5], 300.0, &[300.0; 6]);
    let shows = |b: u64| {
        text_draw(b);
        icons_of(&fake::read(text, 3))
    };
    let a = |input: i32| pad_code(SW_A, input, 0, 1);
    let bound = a(bind[SW_A]);
    let (roll, picks_up) = (bind[1], bind[2]);

    lifts(3);
    assert!(carries(link));
    assert_eq!(shows(hint), [bound], "no In play controls: A, as the game has it");
    crate::in_play::set_inputs([[None, Some(roll), None, None, None, Some(picks_up)], [None; 6]]);
    assert_eq!(shows(hint), [bound], "first drawn out of play (the ocarina's, before its wait): as bound");
    crate::session::note_player_seen();
    assert_eq!(shows(hint), [a(picks_up)], "in play");
    fake::set_now(60_000_000_000);
    assert_eq!(shows(hint), [a(picks_up)], "out of play again: kept");
    crate::session::note_player_seen();
    crate::player::seen(link);
    assert_eq!(shows(hint), [a(picks_up)], "Set Down");
    assert_eq!(shows(other), [bound], "another layout's A");
    for (i, card) in (1u64..).zip(["PaTutorialGuide_00", "PaActionGuide_01"]) {
        hint_layout(0x62_0000 + i * 0x1_0000, card, &[other; 5], 300.0, &[300.0; 6]);
        assert_eq!(shows(other), [a(roll)], "{card}: the roll's, whatever he carries");
    }
    hint_layout(0x66_0000, "PaGuideKey_00", &[other; 5], 300.0, &[300.0; 6]);
    assert_eq!(shows(hint), [a(picks_up)]);
    for state in [0, 1, 4] {
        lifts(state);
        assert!(!carries(link));
        assert_eq!(shows(hint), [a(roll)], "empty hands ({state}): Dive");
    }

    // (a Bombchu in his hands: the input that picks up puts it away here, the roll's sets it down)
    let (bombchu, its, liftable, handle) = (0x8005_0000u64, 0x8006_0000u64, 0x8007_0000u64, 0x8008_0000u64);
    for a in [bombchu, its, liftable, handle] {
        fake::map(a, 0x1000);
    }
    let link_to = lifter + layout::LIFTER_LIFTABLE + layout::CHECKED_LINK_LINK;
    fake::write_u64(link_to + layout::LINK_HANDLE.offset(), handle);
    fake::write_u32(link_to + layout::LINK_ID.offset(), 7);
    fake::write_u32(handle + layout::HANDLE_ID.offset(), 7);
    fake::write_u64(handle + layout::HANDLE_ACTOR.offset(), bombchu);
    fake::write_u64(bombchu + layout::COMPONENTS.offset(), its);
    fake::write_u64(its + layout::LIFTABLE.offset(), liftable);
    crate::in_play::set_inputs([[None, Some(roll), None, Some(picks_up), None, Some(picks_up)], [None; 6]]);
    for (state, puts_away, input) in [(3, 1, roll), (3, 0, picks_up), (0, 1, roll)] {
        lifts(state);
        fake::write(liftable + layout::LIFTABLE_PUTS_AWAY.offset(), &[puts_away]);
        assert_eq!(crate::actors::carries_from_bag(link), (state, puts_away) == (3, 1));
        assert_eq!(shows(hint), [a(input)], "state {state}, {puts_away}");
    }
    crate::in_play::set_inputs([[None; 6]; 2]);
    assert_eq!(shows(hint), [bound], "given back");
}
