//! A synthetic hook in main's padding. Its nested call overwrites x30, so it branches back to the instruction after
//! the patched BL. Exercise the files as collected, including the bytes the game and the lift get for a switch.

use super::*;
use crate::nso::{DT_FINI, DT_INIT, DT_INIT_ARRAY, DT_INIT_ARRAYSZ};

const CALL: u32 = 0x44;
const BACK: u32 = CALL + 4;
const HOOK: u32 = 0xa0;
const EXIT: u32 = HOOK + 12;
const RET: u32 = 0xd65f_03c0;
const NOP: u32 = 0xd503_201f;
const GAME: u32 = 0x70;
const OTHER: u32 = 0x80;
type Code = Vec<(u32, u32)>;

fn b(pc: u32, to: u32) -> u32 {
    0x1400_0000 | (to.wrapping_sub(pc) >> 2 & 0x3ff_ffff)
}

fn bl(pc: u32, to: u32) -> u32 {
    b(pc, to) | 0x8000_0000
}

fn cbnz(pc: u32, to: u32) -> u32 {
    0xb500_0000 | ((to.wrapping_sub(pc) >> 2 & 0x7ffff) << 5)
}

fn main_nso() -> Nso {
    let mut n = Nso::parse("main".into(), &crate::nso::tests::synthetic(0xe0, false)).unwrap();
    n.segments[0].size = 0x90;
    n
}

fn put(n: &mut Nso, pc: u32, w: u32) {
    n.image[pc as usize..][..4].copy_from_slice(&w.to_le_bytes());
}

fn hook() -> Code {
    vec![
        (CALL, bl(CALL, HOOK)),
        (HOOK, 0xa9bf_7bfd),
        (HOOK + 4, bl(HOOK + 4, GAME)),
        (HOOK + 8, 0xa8c1_7bfd),
        (EXIT, b(EXIT, BACK)),
    ]
}

// Every mod off: each one that can be is a switch.
fn collect_files(n: &Nso, patches: &[(&str, Code)]) -> Vec<PatchFile> {
    collect_mods(n, &patches.iter().map(|(m, code)| (*m, false, code.clone())).collect::<Vec<_>>())
}

// A second file of the same mod uses pchtxt so it sorts after the IPS.
fn collect_mods(n: &Nso, patches: &[(&str, bool, Code)]) -> Vec<PatchFile> {
    let thread = std::thread::current();
    let d = crate::nup::tests::scratch(thread.name().unwrap().rsplit("::").next().unwrap());
    let mut mods: Vec<Mod> = Vec::new();
    for (m, on, patch) in patches {
        let path = d.join(m);
        let exefs = path.join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        if mods.iter().any(|(name, _, _)| name == m) {
            let mut t = String::from("@nsobid-E0\n@enabled\n");
            for &(pc, w) in patch {
                t.push_str(&format!("{:x} {:08x}\n", pc + 0x100, w.swap_bytes()));
            }
            std::fs::write(exefs.join("z.pchtxt"), t).unwrap();
        } else {
            let records: Vec<_> = patch.iter().map(|(pc, w)| (pc + 0x100, w.to_le_bytes())).collect();
            let bytes = super::tests::ips(&records.iter().map(|(o, w)| (*o, w.as_slice())).collect::<Vec<_>>());
            std::fs::write(exefs.join("E0.ips"), bytes).unwrap();
            mods.push((m.to_string(), path, *on));
        }
    }
    let mut lines = Vec::new();
    let files = collect(n, &mods, |_, _| Ok(()), &mut |line| lines.push(line)).unwrap();
    for f in &files {
        for note in f.note.split("; ").filter(|s| !s.is_empty()) {
            let note = note.strip_prefix("Overlap: ").unwrap_or(note);
            assert!(lines.iter().any(|l| l.contains(note)), "{note}: {lines:?}");
        }
    }
    std::fs::remove_dir_all(d).unwrap();
    files
}

fn word(n: &Nso, files: &[PatchFile], pc: u32) -> u32 {
    let mut n = n.clone();
    apply(&mut n, files).unwrap();
    crate::le::le32(&n.image, pc as usize)
}

fn left(n: &Nso, patches: &[(&str, Code)], pc: u32, why: &str) {
    let files = collect_files(n, patches);
    assert_eq!(word(n, &files, pc), b(pc, BACK));
    let note = &files[0].note;
    for expected in [&format!("main+{pc:X}"), "main+44", why, "may not run as on the console"] {
        assert!(note.contains(expected), "missing {expected:?} in {note:?}");
    }
}

#[test]
fn switched_hook_returns_to_its_only_caller() {
    let n = main_nso();
    let files = collect_files(&n, &[("hook", hook())]);
    assert_eq!(word(&n, &from_json(&to_json(&files)).unwrap(), EXIT), RET);
    assert_eq!(word(&n, &files, CALL), bl(CALL, HOOK));
    assert_eq!(files[0].note, "the branch at main+AC back to the call at main+44 made a return");
    let table = crate::switches::table_text(&n, &files).unwrap();
    for (i, byte) in RET.to_le_bytes().into_iter().enumerate() {
        let at = EXIT as usize + i;
        assert!(table.contains(&format!("write\t{at:x}\t{:02x}\tgame\n", n.image[at])));
        assert!(table.contains(&format!("write\t{at:x}\t{byte:02x}\t0\n")));
    }
    let mut code = hook();
    code.push((0x300, 1));
    let noted = collect_files(&n, &[("hook", code)]);
    assert!(noted[0].note.starts_with("1 byte in words the dynamic linker relocates left out; "));
    assert!(noted[0].note.ends_with(&files[0].note));
}

#[test]
fn both_ways_back_are_returns() {
    let n = main_nso();
    let mut code = hook();
    code.extend([(HOOK + 4, cbnz(HOOK + 4, 0xc0)), (0xc0, b(0xc0, BACK))]);
    let files = collect_files(&n, &[("hook", code)]);
    assert_eq!((word(&n, &files, EXIT), word(&n, &files, 0xc0)), (RET, RET));
    assert_eq!(files[0].note.matches("made a return").count(), 2);
}

#[test]
fn the_last_file_writing_the_branch_owns_the_return() {
    let n = main_nso();
    let mut first = hook();
    first.push((EXIT, NOP));
    let files = collect_files(&n, &[("hook", first), ("hook", vec![(EXIT, b(EXIT, BACK))])]);
    assert_eq!(word(&n, &files[..1], EXIT), NOP);
    assert_eq!(word(&n, &files, EXIT), RET);
    assert!(!files[0].note.contains("made a return") && files[1].note.contains("made a return"));
}

#[test]
fn another_branch_or_call_can_enter_the_hook() {
    for w in [b(OTHER, HOOK + 8), bl(OTHER, HOOK), cbnz(OTHER, EXIT)] {
        let mut code = hook();
        code.push((OTHER, w));
        left(&main_nso(), &[("hook", code)], EXIT, "entered from elsewhere");
    }
    let mut n = main_nso();
    n.segments[0].size = 0xb0;
    put(&mut n, HOOK, NOP);
    put(&mut n, HOOK + 4, RET);
    put(&mut n, OTHER, bl(OTHER, HOOK));
    left(&n, &[("hook", hook())], EXIT, "entered from elsewhere");
    let mut recursive = hook();
    recursive.push((HOOK + 4, bl(HOOK + 4, HOOK)));
    left(&main_nso(), &[("hook", recursive)], EXIT, "entered from elsewhere");
}

#[test]
fn code_above_can_fall_in() {
    let mut code = hook();
    code.push((HOOK - 4, NOP));
    left(&main_nso(), &[("hook", code)], EXIT, "entered from elsewhere");
}

#[test]
fn unwind_symbols_and_relocations_are_entries() {
    for entry in ["unwind", "symbol", "relative", "abs64", "init", "fini", "init array"] {
        let mut n = main_nso();
        let pc = u64::from(HOOK + 8);
        match entry {
            "unwind" => n.eh_funcs.push(pc),
            "symbol" => n.symbols[1].value = pc,
            "relative" => n.relocs[0].addend = pc as i64,
            "abs64" => {
                n.relocs[0].kind = RelocKind::Abs64;
                n.relocs[0].symbol = Some(1);
                n.relocs[0].addend = pc as i64 - n.symbols[1].value as i64;
            }
            "init" | "fini" => {
                n.dynamic.insert(if entry == "init" { DT_INIT } else { DT_FINI }, vec![pc]);
            }
            _ => {
                n.dynamic.insert(DT_INIT_ARRAY, vec![0x330]);
                n.dynamic.insert(DT_INIT_ARRAYSZ, vec![8]);
                n.image[0x330..0x338].copy_from_slice(&pc.to_le_bytes());
            }
        }
        left(&n, &[("hook", hook())], EXIT, "entered from elsewhere");
    }
}

#[test]
fn adr_and_adrp_add_take_an_interior_address() {
    for refs in [
        vec![(OTHER, 0x1000_0000 | ((EXIT - OTHER) << 3))],
        vec![(OTHER, 0x9000_0003), (OTHER + 16, 0x9100_0061 | (EXIT << 10))],
    ] {
        let mut code = hook();
        code.extend(refs);
        left(&main_nso(), &[("hook", code)], EXIT, "entered from elsewhere");
    }
}

#[test]
fn game_code_on_either_path_keeps_the_branch() {
    let mut n = main_nso();
    let mut code = hook();
    code.push((HOOK + 4, cbnz(HOOK + 4, GAME)));
    left(&n, &[("hook", code)], EXIT, "game's code");
    put(&mut n, OTHER, b(OTHER, BACK));
    left(&n, &[("hook", vec![(CALL, bl(CALL, HOOK)), (HOOK, b(HOOK, OTHER))])], OTHER, "game's code");
}

#[test]
fn an_identical_instruction_written_by_the_hook_counts() {
    let mut n = main_nso();
    n.segments[0].size = 0xb0;
    put(&mut n, HOOK + 8, hook()[3].1);
    let files = collect_files(&n, &[("hook", hook())]);
    assert_eq!(word(&n, &files, EXIT), RET);
    assert!(files[0].note.contains("made a return"));
}

#[test]
fn a_conditional_way_back_stays_beside_a_return() {
    let n = main_nso();
    let mut code = hook();
    let cond = cbnz(HOOK + 8, BACK);
    code.push((HOOK + 8, cond));
    let files = collect_files(&n, &[("hook", code)]);
    assert_eq!(word(&n, &files, HOOK + 8), cond);
    assert!(files[0].note.contains("main+A8") && files[0].note.contains("the way back is conditional"));
    assert_eq!(word(&n, &files, EXIT), RET);
}

#[test]
fn an_indirect_jump_is_reported() {
    let n = main_nso();
    let mut code = hook();
    code.push((HOOK + 4, 0xd61f_0200)); // br x16
    let files = collect_files(&n, &[("hook", code)]);
    assert_eq!(word(&n, &files, EXIT), b(EXIT, BACK));
    assert!(files[0].note.contains("indirect jump") && files[0].note.contains("may not run as on the console"));
}

#[test]
fn ordinary_returns_calls_into_game_code_and_hooks_entered_with_b_stay_quiet() {
    let n = main_nso();
    let mut ordinary = hook();
    ordinary.push((EXIT, RET));
    for code in [
        vec![(CALL, bl(CALL, GAME)), (HOOK, b(HOOK, BACK))],
        vec![(CALL, bl(CALL, HOOK)), (HOOK, RET), (OTHER, b(OTHER, EXIT)), (EXIT, b(EXIT, BACK))],
        ordinary,
    ] {
        let files = collect_files(&n, &[("hook", code.clone())]);
        assert!(files[0].note.is_empty());
        for (pc, w) in code.into_iter().collect::<BTreeMap<_, _>>() {
            assert_eq!(word(&n, &files, pc), w);
        }
    }
}

#[test]
fn a_trampoline_that_jumps_on_through_a_register_stays_quiet() {
    // As code-module mods hook the game: the BL's routine jumps to the module's hook with BR (which returns to the
    // caller itself), or, with no hook loaded, tail calls the function the BL called. No branch comes back to the call.
    let n = main_nso();
    let br_x16 = 0xd61f_0200;
    let cbz_x16 = |pc: u32, to: u32| 0xb400_0010 | ((to.wrapping_sub(pc) >> 2 & 0x7ffff) << 5);
    for code in [
        vec![(CALL, bl(CALL, HOOK)), (HOOK, br_x16)],
        vec![
            (CALL, bl(CALL, HOOK)),
            (HOOK, cbz_x16(HOOK, HOOK + 8)),
            (HOOK + 4, br_x16),
            (HOOK + 8, b(HOOK + 8, GAME)),
        ],
    ] {
        let files = collect_files(&n, &[("hook", code.clone())]);
        assert!(files[0].note.is_empty(), "{}", files[0].note);
        for (pc, w) in code.into_iter().collect::<BTreeMap<_, _>>() {
            assert_eq!(word(&n, &files, pc), w);
        }
    }
}

#[test]
fn another_file_can_hide_an_entry_even_in_the_same_mod() {
    let mut n = main_nso();
    put(&mut n, OTHER, b(OTHER, HOOK));
    for m in ["other", "hook"] {
        left(&n, &[("hook", hook()), (m, vec![(OTHER, RET)])], EXIT, "another patch");
    }
    let mut n = main_nso();
    put(&mut n, HOOK - 4, NOP);
    left(&n, &[("hook", hook()), ("other", vec![(HOOK - 4, RET)])], EXIT, "another patch");

    // At the boundary with the overlap pass, a data patch can put the game's branch back over the hook file's RET.
    // The final writes decide which instruction enters the routine.
    let mut n = main_nso();
    put(&mut n, OTHER, b(OTHER, HOOK));
    let mut code = hook();
    code.insert(1, (OTHER, RET));
    let file = |name: &str, kind, words: Code| PatchFile {
        mod_name: name.into(),
        file: "E0.ips".into(),
        hash: "0".into(),
        kind,
        note: String::new(),
        on: true,
        switch: None,
        writes: words.into_iter().flat_map(|(pc, w)| (u64::from(pc)..).zip(w.to_le_bytes())).collect(),
    };
    let restore = file("restore", Kind::Data, vec![(OTHER, b(OTHER, HOOK)), (0x330, 1)]);
    let mut files = [file("hook", Kind::Code, code), restore];
    crate::returns::make_returns(&n, &mut files, &mut |_| {}).unwrap();
    assert_eq!(word(&n, &files, EXIT), b(EXIT, BACK));
    assert!(files[0].note.contains("entered from elsewhere"));
}

#[test]
fn a_mixed_switch_state_can_form_an_address() {
    let mut n = main_nso();
    // No ADRP+ADD in the game or with all three mods on. Only "page" on forms the address.
    put(&mut n, OTHER + 4, 0x9100_0061 | (EXIT << 10));
    let patches = [("hook", hook()), ("page", vec![(OTHER, 0x9000_0003)]), ("hide", vec![(OTHER + 4, RET)])];
    left(&n, &patches, EXIT, "another patch");
}

#[test]
fn another_mod_cannot_supply_the_call_for_a_return() {
    let mut code = hook();
    let call = code.remove(0);
    left(&main_nso(), &[("hook", code), ("caller", vec![call])], EXIT, "another patch");
}

#[test]
fn independent_files_do_not_prevent_a_return() {
    let n = main_nso();
    let files = collect_files(&n, &[("hook", hook()), ("other", vec![(OTHER, RET), (0x330, 1)])]);
    assert_eq!(word(&n, &files, EXIT), RET);
    assert!(files[0].note.contains("made a return") && files[1].note.is_empty());
}

#[test]
fn a_later_mod_left_out_of_the_build_hides_no_call() {
    // The later mod, off, writes another instruction over the call. The two mods dispute those bytes, so neither is a
    // switch and the later one is left out: the game and the lift get the hook's call, so its branch back returns.
    let n = main_nso();
    let files = collect_mods(&n, &[("hook", true, hook()), ("later", false, vec![(CALL, 0xd280_0000)])]);
    assert_eq!((files[0].switch, files[1].switch, files[1].kind), (None, None, Kind::Off));
    assert_eq!(word(&n, &files, CALL), bl(CALL, HOOK));
    assert_eq!(word(&n, &files, EXIT), RET);
    assert_eq!(files[0].note, "the branch at main+AC back to the call at main+44 made a return");
}

#[test]
fn two_mods_with_the_same_hook_each_return() {
    // Identical copies dispute no byte, so each mod keeps a switch of its own. The earlier one on alone supplies the
    // whole hook, its branch back too.
    let n = main_nso();
    let files = collect_files(&n, &[("first", hook()), ("second", hook())]);
    assert_eq!((files[0].switch, files[1].switch), (Some(0), Some(1)));
    for (state, on) in [("first", &files[..1]), ("second", &files[1..]), ("both", &files[..])] {
        assert_eq!(word(&n, on, EXIT), RET, "{state} on");
    }
    for f in &files {
        assert_eq!(f.note, "the branch at main+AC back to the call at main+44 made a return");
    }
    let table = crate::switches::table_text(&n, &files).unwrap();
    for (i, byte) in RET.to_le_bytes().into_iter().enumerate() {
        let at = EXIT as usize + i;
        for switch in 0..2 {
            assert!(table.contains(&format!("write\t{at:x}\t{byte:02x}\t{switch}\n")), "{table}");
        }
    }
}

#[test]
fn a_relocation_can_replace_the_branch_after_collection() {
    let mut n = main_nso();
    // The low byte of B is patched. The high bytes already match, but a relocation will overwrite them.
    put(&mut n, EXIT, b(EXIT, BACK) & !0xff);
    n.relocs[0].offset = u64::from(EXIT + 1);
    left(&n, &[("hook", hook())], EXIT, "dynamic linker");
}
