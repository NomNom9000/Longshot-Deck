//! The driver end to end on synthetic inputs: a stand-in read stage writes a small image (instructions assembled here,
//! none from the game), the real lift lifts it, a stand-in compile links nothing but files, and the game folder is
//! put together. Then an update (everything reused), and a failed link (what the next build is left). And a mod's
//! patch behind a switch whose version calls where no code is, built with the mod on and with it off.

use build_compile::{Built as Compiled, Failure, Outcome, Stopped};
use build_core::report::{Format, Reporter};
use build_core::{Error, Result};
use build_driver::stages::{AssetPlaces, Assets, Check, Compile, Disk, GameFiles, GameRead, Patches, RomfsPlaced};
use build_driver::{BuildOptions, GameSource, Places, Stages, build, layout};
use game_files::patches::{Kind, PatchFile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const BASE: u64 = 0x8000_0000;

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("driver-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The places of a build of `o`, its cache beside its work folder: a build prunes its cache, never the PC's own here.
fn places(o: &BuildOptions) -> Places {
    let cache = o.work.as_ref().unwrap().with_file_name("cache");
    Places { cache, ..Places::of(o).unwrap() }
}

/// The image's memory: one module, `main`, f0 calling f1 calling a hooked address (builder/crates/lift's own test
/// image), `writes` (offset from main's start, byte: a mod's patch) over it.
fn memory(writes: &[(u64, u8)]) -> Vec<u8> {
    let mut mem = vec![0u8; 0x1000];
    let mut put = |at: u64, b: &[u8]| mem[(at - BASE) as usize..][..b.len()].copy_from_slice(b);
    put(BASE + 4, &0x200u32.to_le_bytes());
    for (pc, w) in [
        (0x10, 0x9400_0004u32), // bl f1
        (0x14, 0x9100_0400),    // add x0, x0, #1
        (0x18, 0xd65f_03c0),    // ret
        (0x20, 0x9100_0400),    // add x0, x0, #1
        (0x24, 0x9400_0003),    // bl the hooked address
        (0x28, 0xd65f_03c0),    // ret
        (0x30, 0xd65f_03c0),
    ] {
        put(BASE + pc, &w.to_le_bytes());
    }
    put(BASE + 0x200, b"MOD0");
    put(BASE + 0x204, &0x20i32.to_le_bytes());
    for &(off, b) in writes {
        mem[off as usize] = b;
    }
    mem
}

/// The image: [`memory`] with `writes`, and its image.json.
fn write_image(image: &Path, writes: &[(u64, u8)]) {
    std::fs::create_dir_all(image).unwrap();
    std::fs::write(image.join("image.bin"), memory(writes)).unwrap();
    let json = format!(
        r#"{{"base": {BASE}, "end": {}, "modules": [{{"name": "main", "base": {BASE}, "size": 4096,
            "build_id": "00ff", "init": {}, "segments": [{{"name": ".text", "addr": {}, "size": 256}},
            {{"name": ".rodata", "addr": {}, "size": 256}}]}}],
            "hooks": [{{"addr": {}, "c": "imp_hosted", "sym": "hosted"}}], "exports": {{"nnMain": {}}}}}"#,
        BASE + 0x1000,
        BASE + 0x10,
        BASE + 0x10,
        BASE + 0x200,
        BASE + 0x30,
        BASE + 0x10,
    );
    std::fs::write(image.join("image.json"), json).unwrap();
}

/// At +14: BL +80. The hook calls f1 and branches back to the caller's RET at +18.
const BL_RETURN_PATCH: &str = "@nsobid-00ff\n@enabled\n114 1B000094\n180 E8FFFF97\n184 E5FFFF17\n";

/// main as the patches meet it: the image above, its code from +10.
fn bl_return_main(d: &Path) -> game_files::nso::Nso {
    use game_files::nso::{Nso, Segment};
    let segment = |name, offset, size| Segment { name, offset, size };
    Nso {
        name: "main".into(),
        build_id: "00ff".into(),
        bss_size: 0,
        segments: [segment(".text", 0x10, 0x100), segment(".rodata", 0x200, 0x100), segment(".data", 0x300, 0x100)],
        image: std::fs::read(d.join("image.bin")).unwrap(),
        mod0: 0x200,
        bss: (0, 0),
        dynamic: Default::default(),
        symbols: vec![],
        relocs: vec![],
        eh_funcs: vec![],
        entries: vec![],
    }
}

#[test]
fn the_lifted_hook_leaves_the_callers_epilogue_in_the_caller() {
    use game_files::{patches, switches};
    use lift::whole::{LiftOptions, discover};

    let d = scratch("bl-return");
    write_image(&d, &[]);
    let mut image = image::Image::load(&d).unwrap();
    let n = bl_return_main(&d);
    let patch = BL_RETURN_PATCH;
    std::fs::create_dir(d.join("exefs")).unwrap();
    std::fs::write(d.join("exefs/hook.pchtxt"), patch).unwrap();
    // The earlier switch writes the hook's call to f1 as the later switch does, so they dispute no byte and both keep
    // their switches. This gives the hook a translated version with just its own switch on, as well as the all-on one.
    let earlier = d.join("earlier");
    std::fs::create_dir_all(earlier.join("exefs")).unwrap();
    std::fs::write(earlier.join("exefs/earlier.pchtxt"), "@nsobid-00ff\n@enabled\n180 E8FFFF97\n").unwrap();
    let mods = [("earlier".into(), earlier, false), ("hook".into(), d.clone(), false)];
    let files = patches::collect(&n, &mods, |_, _| Ok(()), &mut |_| {}).unwrap();
    let options = LiftOptions::new(&d, &d);
    let (_, original) = patches::parse_pchtxt(patch, n.image.len() as u64).unwrap();
    for (off, byte) in original {
        assert!(image.set_byte(BASE + off as u64, byte));
    }
    let caller = BASE + 0x10;
    let back = BASE + 0x18;
    let hook = BASE + 0x80;
    let before = discover(&options, &image).unwrap();
    let edits = Default::default();
    let lifted = lift::Program::new(&image, &before, &edits).lift(hook).unwrap();
    assert!(lifted.body.blocks().any(|(_, block)| block.pc == back), "the original B runs the caller's RET");

    for &(off, byte) in files.iter().flat_map(|f| &f.writes) {
        assert!(image.set_byte(BASE + off, byte));
    }
    let after = discover(&options, &image).unwrap();
    assert!(after.functions[&caller].pcs().any(|pc| pc == back));
    assert_eq!(after.functions[&hook].pcs().collect::<Vec<_>>(), [hook, hook + 4]);
    let lifted = lift::Program::new(&image, &after, &edits).lift(hook).unwrap();
    assert!(lifted.body.blocks().all(|(_, block)| block.pc != back));
    let table = lift::whole::switches::Switches::parse(&switches::table_text(&n, &files).unwrap()).unwrap();
    let states = lift::whole::switches::plan(&image, &after, &[], &table).unwrap();
    let off = &states.functions[&caller].versions[0];
    assert_eq!(off.words[&(BASE + 0x14)], 0x9100_0400, "switch off restores the caller's ADD");
    let switched = &states.functions[&hook];
    assert_eq!(switched.switches, [0, 1]);
    let hook_only = switched.versions.iter().find(|v| v.state == 2).unwrap();
    assert_eq!(hook_only.function.pcs().collect::<Vec<_>>(), [hook, hook + 4]);
    let exit = hook + 4;
    assert_eq!(hook_only.words.get(&exit).copied().or_else(|| image.word(exit)), Some(0xd65f_03c0));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn two_mods_with_the_same_hook_return_in_every_switch_state() {
    use game_files::{patches, switches};
    use lift::whole::{LiftOptions, discover};

    // Identical copies of the hook dispute no byte, so each mod keeps its own switch, and the earlier one on alone
    // supplies the whole hook: every state's version of it returns.
    let d = scratch("bl-return-twice");
    write_image(&d, &[]);
    let mut image = image::Image::load(&d).unwrap();
    let n = bl_return_main(&d);
    let mut mods = Vec::new();
    for m in ["first", "second"] {
        let dir = d.join(m);
        std::fs::create_dir_all(dir.join("exefs")).unwrap();
        std::fs::write(dir.join("exefs/hook.pchtxt"), BL_RETURN_PATCH).unwrap();
        mods.push((m.to_string(), dir, false));
    }
    let files = patches::collect(&n, &mods, |_, _| Ok(()), &mut |_| {}).unwrap();
    for &(off, byte) in files.iter().flat_map(|f| &f.writes) {
        assert!(image.set_byte(BASE + off, byte));
    }
    let after = discover(&LiftOptions::new(&d, &d), &image).unwrap();
    let (hook, exit) = (BASE + 0x80, BASE + 0x84);
    assert_eq!(after.functions[&hook].pcs().collect::<Vec<_>>(), [hook, exit], "both on");
    assert_eq!(image.word(exit), Some(0xd65f_03c0), "both on");
    let table = lift::whole::switches::Switches::parse(&switches::table_text(&n, &files).unwrap()).unwrap();
    let states = lift::whole::switches::plan(&image, &after, &[], &table).unwrap();
    let switched = &states.functions[&hook];
    assert_eq!(switched.switches, [0, 1]);
    for (state, on) in [(1, "first"), (2, "second")] {
        let version = switched.versions.iter().find(|v| v.state == state).unwrap();
        assert_eq!(version.function.pcs().collect::<Vec<_>>(), [hook, exit], "{on} on alone");
        assert_eq!(version.words.get(&exit).copied().or_else(|| image.word(exit)), Some(0xd65f_03c0), "{on} on alone");
    }
    std::fs::remove_dir_all(d).unwrap();
}

/// A mod's code module as a file: `code` (offset in `.text`, word) over a `.text` of 0x100 bytes that starts with
/// `b +0x40` and the MOD0 header's offset, a `.rodata` with an empty dynamic section, a `.data` and a bss.
fn code_module(code: &[(usize, u32)]) -> Vec<u8> {
    let mut img = vec![0u8; 0x400];
    let w32 = |img: &mut [u8], at: usize, v: u32| img[at..at + 4].copy_from_slice(&v.to_le_bytes());
    w32(&mut img, 0, 0x1400_0010); // b +0x40
    w32(&mut img, 4, 0x10);
    img[0x10..0x14].copy_from_slice(b"MOD0");
    // (the dynamic section, the bss's start and end, and an empty .eh_frame_hdr, from MOD0)
    for (k, to) in [0x200u32, 0x380, 0x3c0, 0x3c0, 0x3c0].into_iter().enumerate() {
        w32(&mut img, 0x14 + 4 * k, to - 0x10);
    }
    for &(at, w) in code {
        w32(&mut img, at, w);
    }
    let mut raw = vec![0u8; 0x100];
    raw[..4].copy_from_slice(b"NSO0");
    let mut body = Vec::new();
    for (i, (at, size)) in [(0usize, 0x100usize), (0x100, 0x200), (0x300, 0x80)].into_iter().enumerate() {
        raw[0x10 + 0x10 * i..0x14 + 0x10 * i].copy_from_slice(&((0x100 + body.len()) as u32).to_le_bytes());
        raw[0x14 + 0x10 * i..0x18 + 0x10 * i].copy_from_slice(&(at as u32).to_le_bytes());
        raw[0x18 + 0x10 * i..0x1c + 0x10 * i].copy_from_slice(&(size as u32).to_le_bytes());
        raw[0x60 + 4 * i..0x64 + 4 * i].copy_from_slice(&(size as u32).to_le_bytes());
        body.extend_from_slice(&img[at..at + size]);
    }
    raw[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    raw.extend_from_slice(&body);
    raw
}

/// A code module's hook (Weather and Time 2.2.0's, #4359) calls a helper with BL, and the helper never returns: it
/// jumps back into the hook's own way out, which loads X30 again and returns once. On the console the BL is a B (its
/// return address is never read). Lifted as a call, the helper ran the hook's way out and returned into the hook,
/// which ran it a second time: its frame popped twice, the game's function above it with SP too high.
#[test]
fn a_bl_whose_return_address_nothing_reads_runs_the_hooks_way_out_once() {
    use lift::whole::{LiftOptions, discover};

    let d = scratch("bl-no-way-back");
    let module = code_module(&[
        (0x40, 0xa9bf_7bfd), // hook: stp x29, x30, [sp, #-16]!
        (0x44, 0x9100_03fd), //       mov x29, sp
        (0x48, 0x9400_0006), //       bl helper
        (0x4c, 0xd503_201f), //       nop (after the call)
        (0x50, 0xa8c1_7bfd), // out:  ldp x29, x30, [sp], #16
        (0x54, 0xd65f_03c0), //       ret
        (0x60, 0x17ff_fffc), // helper: b out
    ]);
    let exefs = d.join("weather").join("exefs");
    std::fs::create_dir_all(&exefs).unwrap();
    std::fs::write(exefs.join("subsdk9"), module).unwrap();
    let mut files = game_files::modules::collect(&[("weather".into(), d.join("weather"), true)], &mut |_| {});
    assert!(files.iter().all(|f| f.built), "{:?}", files.iter().map(|f| &f.note).collect::<Vec<_>>());
    let main = game_files::nso::Nso::parse("main".into(), &nso(&memory(&[]))).unwrap();
    let opts = image::build::Options::default();
    let modules = image::build::layout(vec![main], &mut files, &opts, &mut |_| {}).unwrap();
    let built = image::build::Image::build(modules, &[], &opts).unwrap();
    let base = built.modules.iter().find(|m| m.nso.name == "mod0.subsdk9").unwrap().base;
    let dir = d.join("image");
    built.write(&dir).unwrap();
    let image = image::Image::load(&dir).unwrap();

    let plan = discover(&LiftOptions::new(&dir, &dir), &image).unwrap();
    let (start, after, helper) = (base, base + 0x4c, base + 0x60);
    let pcs: Vec<u64> = plan.functions[&start].pcs().collect();
    assert!(!pcs.contains(&after), "the hook goes on after the helper's call, into its way out again: {pcs:x?}");
    // (the helper stays a function of its own, which a branch through a register may reach, and runs the way out)
    let theirs: Vec<u64> = plan.functions.get(&helper).map(|f| f.pcs().collect()).unwrap_or_default();
    assert!(theirs.contains(&(base + 0x54)), "the helper runs the hook's way out: {theirs:x?}");
    let lifted = lift::Program::new(&image, &plan, &Default::default()).lift(start).unwrap();
    assert!(lifted.body.blocks().all(|(_, block)| block.pc != after));
    let tail = format!("Tail({helper})");
    assert!(
        lifted.body.blocks().any(|(_, block)| format!("{:?}", block.term).contains(&tail)),
        "the hook tail-calls the helper"
    );
    std::fs::remove_dir_all(d).unwrap();
}

/// A made-up mod of the read stage's tests: its folder's name, its module's file name, where in main its patch hooks
/// (0: it brings no patch), whether its module's own code calls main, and the address its module is linked for.
#[derive(Clone, Copy)]
struct CodeMod {
    name: &'static str,
    file: &'static str,
    hook: u64,
    calls_main: bool,
    linked: u64,
}

/// Where a console's loader puts a mod's module here, from main's start: after main and `subsdk0`, a page each.
const LINKED: u64 = 0x2000;
/// The stub's place in each mod's module.
const STUB: u64 = 0x60;
/// What a mod's data patch writes, a word of main's `.data` for each mod, which is 0 in the game.
const DATA: u32 = 0x5a5a_5a5a;

/// Where the `n`th mod's data patch writes.
fn data(n: usize) -> u64 {
    0x340 + 4 * n as u64
}

/// What main has at each hook.
const HOOKED: u32 = 0x9100_0400; // add x0, x0, #1

/// The B (or, `link`, the BL) at `from` to `to`.
fn branch(from: u64, to: u64, link: bool) -> u32 {
    let words = (to.wrapping_sub(from) as i64 / 4) as u32 & 0x03ff_ffff;
    (if link { 0x9400_0000 } else { 0x1400_0000 }) | words
}

/// The first word of the `n`th mod's stub, which no other module has: `movz x9, #n`.
fn mark(n: usize) -> u32 {
    0xd280_0009 | (n as u32 + 1) << 5
}

/// A made-up mod as its folder has it: its module files and its patch files, by name.
struct FileMod {
    name: &'static str,
    modules: Vec<(&'static str, Vec<u8>)>,
    patches: Vec<(&'static str, String)>,
}

/// A patch file that writes `words` into main.
fn pchtxt(words: &[(u64, u32)]) -> String {
    let line = |&(at, word): &(u64, u32)| format!("{:X} {:08X}\n", 0x100 + at, word.swap_bytes());
    format!("@nsobid-00ff\n@enabled\n{}", words.iter().map(line).collect::<String>())
}

/// The files of the `n`th mod: its patches a word of data and a B from its hook to its stub, the stub a word of its own
/// and a B back to the instruction after the hook.
fn files_of(n: usize, m: &CodeMod) -> FileMod {
    let mut code = vec![
        (0x40, 0xa9bf_7bfd), // stp x29, x30, [sp, #-16]!
        (0x44, if m.calls_main { branch(m.linked + 0x44, 0x50, true) } else { 0xd503_201f }),
        (0x48, 0xa8c1_7bfd), // ldp x29, x30, [sp], #16
        (0x4c, 0xd65f_03c0), // ret
    ];
    let mut patches = Vec::new();
    if m.hook != 0 {
        code.push((STUB as usize, mark(n)));
        code.push((STUB as usize + 4, branch(m.linked + STUB + 4, m.hook + 4, false)));
        patches.push(("hook.pchtxt", pchtxt(&[(m.hook, branch(m.hook, m.linked + STUB, false))])));
        patches.push(("data.pchtxt", pchtxt(&[(data(n), DATA)])));
    }
    FileMod { name: m.name, modules: vec![(m.file, code_module(&code))], patches }
}

/// `mods` through the builder's read stage ([`read_files`]).
fn read_mods(d: &Path, mods: &[CodeMod]) -> (Patches, image::Image) {
    read_files(d, &mods.iter().enumerate().map(|(n, m)| files_of(n, m)).collect::<Vec<_>>())
}

/// `mods` (the first the highest in the list) through the builder's read stage, over a made-up main, `subsdk0` and
/// `sdk`: each accepted and on. The patches as the read stage left them, and the image.
fn read_files(d: &Path, mods: &[FileMod]) -> (Patches, image::Image) {
    use game_files::code_mods::code_hash;

    let exefs = d.join("exefs");
    std::fs::create_dir_all(&exefs).unwrap();
    let mut main: Vec<(usize, u32)> = vec![(0x40, 0xd65f_03c0)]; // ret
    for hook in (0x50..0xf0).step_by(0x10) {
        main.extend([(hook, HOOKED), (hook + 4, 0xd65f_03c0)]);
    }
    let mut main = code_module(&main);
    main[0x40..0x42].copy_from_slice(&[0x00, 0xff]); // (its build id)
    std::fs::write(exefs.join("main"), main).unwrap();
    for f in ["subsdk0", "sdk"] {
        std::fs::write(exefs.join(f), code_module(&[(0x40, 0xd65f_03c0)])).unwrap();
    }
    let profile = d.join("profile");
    let (mut list, mut trust) = (Vec::new(), Vec::new());
    for m in mods {
        let dir = profile.join("mods").join(m.name);
        std::fs::create_dir_all(dir.join("exefs")).unwrap();
        let patches = m.patches.iter().map(|(f, text)| (f, text.as_bytes()));
        for (f, bytes) in m.modules.iter().map(|(f, bytes)| (f, bytes.as_slice())).chain(patches) {
            std::fs::write(dir.join("exefs").join(f), bytes).unwrap();
        }
        let read = code_mods::InTree { tree: &code_mods::Fs, dir: &dir };
        let (id, from) = (format!("local/{}", m.name), code_mods::from_content(&read));
        let hash = code_hash(&code_mods::code_files(&read, true));
        list.push(format!(r#"{{"id":"{id}","on":true}}"#));
        trust.push(format!(r#"{{"id":"{id}","from":"{from}","accepted":"{hash}"}}"#));
    }
    std::fs::write(profile.join("profile.json"), format!(r#"{{"v":1,"mods":[{}]}}"#, list.join(","))).unwrap();
    std::fs::write(profile.join("trust.json"), format!(r#"{{"mods":[{}]}}"#, trust.join(","))).unwrap();

    let stage = build_driver::read::ReadStage;
    let r = Reporter::to(Format::Json, Box::new(std::fs::File::create(d.join("report.jsonl")).unwrap()));
    let mut patches = stage.patches(&exefs, Some(&profile), &d.join("tables"), &BTreeSet::new(), &r).unwrap();
    let modules: usize = mods.iter().map(|m| m.modules.len()).sum();
    assert_eq!(patches.modules.len(), modules, "every mod's code is read");
    let dir = d.join("image");
    stage.image(&exefs, &mut patches, &BTreeSet::new(), &dir, &r).unwrap();
    (patches, image::Image::load(&dir).unwrap())
}

/// The mods of `mods` that are built in, each checked to run as it does alone: its hook in main goes to its own stub,
/// the stub back to the instruction after the hook, and its module's call reaches main's function. The hook of one that
/// is left out is the game's own again, and so is what its data patch wrote where the whole mod goes.
fn built_in(mods: &[CodeMod], patches: &Patches, image: &image::Image) -> Vec<&'static str> {
    use a64::Kind;

    let at = |pc: u64| Kind::of(image.word(pc).unwrap(), pc);
    let mut built = Vec::new();
    for (n, m) in mods.iter().enumerate() {
        let id = format!("local/{}", m.name);
        let file = patches.modules.iter().find(|f| f.mod_name == id).unwrap();
        let hook = BASE + m.hook;
        if m.hook != 0 {
            let (code, word) = (image.word(hook).unwrap(), image.word(BASE + data(n)).unwrap());
            assert_eq!(code == HOOKED, !file.built, "{id}: its code patch without its module, or the other way round");
            assert_eq!(word == DATA, !file.whole_mod, "{id}: the data patch of a mod left out, or not that of one on");
        }
        if !file.built {
            continue;
        }
        built.push(m.name);
        let base = file.place.unwrap().0;
        if m.hook != 0 {
            let Kind::B(stub) = at(hook) else { panic!("{id}: no hook in main") };
            assert_eq!(image.word(stub), Some(mark(n)), "{id}: its hook goes to {stub:#x}, not into its own module");
            assert_eq!(at(stub + 4), Kind::B(hook + 4), "{id}: its stub does not come back to its hook");
        }
        if m.calls_main {
            assert_eq!(at(base + 0x44), Kind::Bl(BASE + 0x50), "{id}: its call does not reach the game's function");
        }
    }
    built
}

/// Two mods whose modules have different names, each linked where the console puts a mod's module: both alone run, and
/// together the image has the second one a page further on, where nothing its patch and its code branch to is.
#[test]
fn two_mods_linked_for_one_place_never_run_each_others_code() {
    let first = CodeMod { name: "first", file: "subsdk8", hook: 0x60, calls_main: true, linked: LINKED };
    let second = CodeMod { name: "second", file: "subsdk9", hook: 0x80, calls_main: true, linked: LINKED };
    for (name, mods) in [("first", vec![first]), ("second", vec![second])] {
        let d = scratch(&format!("module-alone-{name}"));
        let (patches, image) = read_mods(&d, &mods);
        assert_eq!(built_in(&mods, &patches, &image), [name], "alone");
        std::fs::remove_dir_all(d).unwrap();
    }
    // (whichever is lower in the list, and whichever of the two the file names put first)
    for mods in [[first, second], [second, first]] {
        let d = scratch(&format!("modules-{}-last", mods[1].name));
        let (patches, image) = read_mods(&d, &mods);
        let built = built_in(&mods, &patches, &image);
        assert!(built.contains(&mods[1].name), "the lower mod in the list stays: {built:?}");
        for m in patches.modules.iter().filter(|m| !m.built) {
            assert!(m.note.contains(&format!("local/{}", mods[1].name)), "why names the other mod: {}", m.note);
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A module may reach the game by its own code alone, with no patch file beside it.
#[test]
fn a_module_with_no_patch_never_calls_into_the_wrong_place() {
    let mods = [
        CodeMod { name: "a", file: "subsdk3", hook: 0, calls_main: true, linked: LINKED },
        CodeMod { name: "b", file: "subsdk4", hook: 0, calls_main: true, linked: LINKED },
        CodeMod { name: "c", file: "subsdk5", hook: 0x70, calls_main: false, linked: LINKED },
    ];
    let d = scratch("modules-no-patch");
    let (patches, image) = read_mods(&d, &mods);
    let built = built_in(&mods, &patches, &image);
    assert!(built.contains(&"c"), "the lowest in the list stays: {built:?}");
    std::fs::remove_dir_all(d).unwrap();
    // (no patch file in any mod)
    let d = scratch("modules-no-patch-at-all");
    let (patches, image) = read_mods(&d, &mods[..2]);
    assert_eq!(built_in(&mods[..2], &patches, &image), ["b"]);
    std::fs::remove_dir_all(d).unwrap();
}

/// The loader takes one file of a name: of two mods with one, the code of the lower in the list stays, and the rest of
/// both.
#[test]
fn two_mods_with_a_module_of_one_name_keep_the_laters_code() {
    let mods = [
        CodeMod { name: "first", file: "subsdk9", hook: 0x60, calls_main: false, linked: LINKED },
        CodeMod { name: "second", file: "subsdk9", hook: 0x80, calls_main: false, linked: LINKED },
    ];
    let d = scratch("modules-one-name");
    let (patches, image) = read_mods(&d, &mods);
    assert_eq!(built_in(&mods, &patches, &image), ["second"]);
    assert!(patches.modules.iter().all(|f| !f.whole_mod), "the higher mod's files, scripts and data patches stay");
    std::fs::remove_dir_all(d).unwrap();
}

/// A mod that loses its code only keeps a data patch with the game's own instruction in it where another mod's change of
/// that instruction is refused for one of the game's hook sites: there is nothing for it to undo.
#[test]
fn a_data_patch_stays_where_the_code_it_would_undo_is_refused() {
    let code = |name, hook| CodeMod { name, file: "subsdk9", hook, calls_main: false, linked: LINKED };
    let at = 0x50;
    let run = |site: bool| {
        let d = scratch(&format!("modules-refused-{site}"));
        if site {
            // (a site hooked at the instruction the first mod changes)
            let sites = d.join("tables").join("sites");
            std::fs::create_dir_all(&sites).unwrap();
            let words = format!("{:08x} {:08x}", HOOKED, 0xd65f_03c0u32);
            let first = format!("d65f03c0 00000000 00000000 00000000 {words}");
            let site = format!(
                "format = 1\n[[site]]\nname = \"test.step\"\ndoc = \"d\"\nbuilds.00ff0000 = {{ fn = \"f_80000040\" }}\n\
                 at = \"after\"\nshape = \"data\"\nthread = \"worker\"\nsignature = \"{first}\"\n\
                 signature_offset = 0x0\noffset = 0x10\n"
            );
            std::fs::write(sites.join("sites.toml"), site).unwrap();
        }
        let mut upper = files_of(1, &code("upper", 0x60));
        upper.patches[1].1 = pchtxt(&[(at, HOOKED), (data(1), DATA)]);
        let changes = vec![("change.pchtxt", pchtxt(&[(at, 0xd503_201f)]))];
        let high = FileMod { name: "high", modules: Vec::new(), patches: changes };
        let (patches, image) = read_files(&d, &[high, upper, files_of(2, &code("lower", 0x80))]);
        let got = (
            patches.files[0].kind,
            image.word(BASE + at).unwrap(),
            image.word(BASE + data(1)).unwrap(),
            image.word(BASE + 0x60).unwrap(),
        );
        std::fs::remove_dir_all(d).unwrap();
        got
    };
    use game_files::patches::Kind;
    assert_eq!(run(true), (Kind::Refused, HOOKED, DATA, HOOKED), "the change is refused: the data patch stays");
    assert_eq!(run(false), (Kind::Code, 0xd503_201f, 0, HOOKED), "the change is in the game: it is not undone");
}

/// A mod made for its place behind another mod's module, not for the one it has alone, still loads with that mod.
#[test]
fn a_module_linked_for_its_place_behind_another_loads_there() {
    let mods = [
        CodeMod { name: "first", file: "subsdk8", hook: 0x60, calls_main: true, linked: LINKED },
        CodeMod { name: "behind", file: "subsdk9", hook: 0x80, calls_main: true, linked: LINKED + 0x1000 },
    ];
    let d = scratch("modules-behind");
    let (patches, image) = read_mods(&d, &mods);
    assert_eq!(built_in(&mods, &patches, &image), ["first", "behind"]);
    std::fs::remove_dir_all(d).unwrap();
}

/// The names of `mods` with every module of theirs built in, through the read stage: with a `?` where the build says
/// that it is not sure of one.
fn stay(name: &str, mods: &[FileMod]) -> Vec<String> {
    let d = scratch(name);
    let (patches, _) = read_files(&d, mods);
    let built = |m: &&FileMod| {
        let id = format!("local/{}", m.name);
        patches.modules.iter().filter(|f| f.mod_name == id).all(|f| f.built)
    };
    let said = std::fs::read_to_string(d.join("report.jsonl")).unwrap();
    let doubt =
        |m: &FileMod| said.lines().any(|l| l.contains("mod_not_sure") && l.contains(&format!("\"local/{} ", m.name)));
    let named = |m: &FileMod| format!("{}{}", m.name, if doubt(m) { "?" } else { "" });
    let names = mods.iter().filter(built).map(named).collect();
    std::fs::remove_dir_all(d).unwrap();
    names
}

/// A mod with only a module that runs at any address.
fn anywhere(name: &'static str, file: &'static str) -> FileMod {
    files_of(0, &CodeMod { name, file, hook: 0, calls_main: false, linked: LINKED })
}

/// A lone code mod whose hooks call functions its module does not name, at the console's place or made for one behind
/// another mod's: there is nothing for it to be in the way of.
#[test]
fn a_lone_mod_with_unnamed_functions_stays() {
    for linked in [LINKED, LINKED + 0x1000] {
        let hook = pchtxt(&[(0x60, branch(0x60, linked + 0x60, true))]);
        let code = code_module(&[(0x40, 0xd65f_03c0), (0x60, 0xd65f_03c0)]);
        let lone = FileMod { name: "lone", modules: vec![("subsdk9", code)], patches: vec![("hook.pchtxt", hook)] };
        assert_eq!(stay("module-lone", &[lone]), ["lone"]);
    }
}

/// Behind another mod's module, with hooks that call functions its module does not name: it works, so it stays, with a
/// word to the player: nothing but the place shows that it does.
#[test]
fn a_mod_linked_behind_another_with_unnamed_functions_stays() {
    let hook = pchtxt(&[(0x80, branch(0x80, LINKED + 0x1060, true))]);
    let code = code_module(&[(0x40, 0xd65f_03c0), (0x60, 0xd65f_03c0)]);
    let behind = FileMod { name: "behind", modules: vec![("subsdk9", code)], patches: vec![("hook.pchtxt", hook)] };
    let first = CodeMod { name: "first", file: "subsdk8", hook: 0x60, calls_main: true, linked: LINKED };
    assert_eq!(stay("module-behind-unnamed", &[behind, files_of(1, &first)]), ["behind?", "first"]);
}

/// A module of two pages linked behind another of two, but built in behind one of a single page: its hook still goes
/// into it, a page past the code it was made for.
#[test]
fn a_module_a_page_from_its_place_never_runs() {
    let mods = [
        CodeMod { name: "behind", file: "subsdk9", hook: 0x80, calls_main: true, linked: LINKED + 0x2000 },
        CodeMod { name: "first", file: "subsdk8", hook: 0x60, calls_main: true, linked: LINKED },
    ];
    let d = scratch("modules-a-page-off");
    let mut files = [files_of(0, &mods[0]), files_of(1, &mods[1])];
    files[0].modules[0].1[0x3c..0x40].copy_from_slice(&0x1040u32.to_le_bytes()); // (its bss: a second page)
    let (patches, image) = read_files(&d, &files);
    assert_eq!(built_in(&mods, &patches, &image), ["first"]);
    std::fs::remove_dir_all(d).unwrap();
}

/// Code only a mod's patches enter, which no table of its module names, calls the game's `sdk`: behind another mod's
/// module `sdk` is a page on.
#[test]
fn code_only_a_patch_enters_never_calls_into_the_wrong_place() {
    let to_sdk = |from: u64| branch(from, 0x1040, true); // (a function of sdk's, right after the module)
    let stub = code_module(&[
        (0x40, 0xd65f_03c0), // ret
        (0x60, to_sdk(0x60)),
        (0x64, branch(LINKED + 0x64, 0x64, false)),
    ]);
    let hook = pchtxt(&[(0x60, branch(0x60, LINKED + 0x60, false))]);
    let one = FileMod { name: "one", modules: vec![("subsdk8", stub)], patches: vec![("hook.pchtxt", hook)] };
    assert_eq!(stay("module-stub", &[one, anywhere("any", "subsdk9")]), ["any"]);
    // (in a mod's second module, entered from its first)
    let enters = code_module(&[(0x40, branch(0x40, 0x1060, true)), (0x44, 0xd65f_03c0)]);
    let entered = code_module(&[(0x40, 0xd65f_03c0), (0x60, to_sdk(0x60)), (0x64, 0xd65f_03c0)]);
    let two = FileMod { name: "two", modules: vec![("subsdk7", enters), ("subsdk8", entered)], patches: Vec::new() };
    assert_eq!(stay("module-stub-second", &[two, anywhere("any", "subsdk9")]), ["any"]);
}

/// What a mod's code shows of its place beside another's module: the mod is left out, or stays, with a word to the
/// player or without.
const OUT: &str = "";
const WARNED: &str = "one?";
const FINE: &str = "one";

/// `one`, a mod of the module `words` are the code of, beside a mod whose module runs anywhere, `other`, and alone,
/// where it always stays and the build says nothing.
fn beside(what: &str, module: &[u8], other: &'static str) -> Vec<String> {
    let one = || FileMod { name: "one", modules: vec![("subsdk8", module.to_vec())], patches: Vec::new() };
    assert_eq!(stay(&format!("{what}-alone"), &[one()]), [FINE], "{what}, alone");
    stay(&format!("{what}-beside"), &[one(), anywhere("any", other)])
}

/// The mods that stay where `one` does as `shows` says.
fn with_any(shows: &'static str) -> Vec<&'static str> {
    [shows, "any"].into_iter().filter(|s| !s.is_empty()).collect()
}

/// A module of the code `words` and a return. `full`: its bss ends where its last page does.
fn ending(words: &[u32], full: bool) -> Vec<u8> {
    let words = words.iter().chain(&[0xd65f_03c0]).enumerate().map(|(i, &w)| (0x40 + 4 * i, w));
    let mut module = code_module(&words.collect::<Vec<_>>());
    if full {
        module[0x3c..0x40].copy_from_slice(&0xc80u32.to_le_bytes());
    }
    module
}

/// The page right after a module is the next one's: code that goes to it needs `sdk` there, and so does code that reads
/// it, but where the module ends right before it and something of its own with no bytes may be there. The module's own
/// end is there too, which code compares with; where nothing shows which of the two it is, the build says so.
#[test]
fn the_page_after_a_module_is_the_next_ones() {
    const ADRP: u32 = 0xb000_0000; // adrp x0, the next page
    const ADR: u32 = 0x1000_7e00; // adr x0, the same address (from 0x40)
    const TAKE: u32 = 0x9100_0000; // add x0, x0, #0
    const COPY: u32 = 0xaa00_03e9; // mov x9, x0
    const READ: [u32; 2] = [0xf940_0000, 0xf940_0120]; // ldr x0, [x0]; ldr x0, [x9]
    const GO: u32 = 0xd61f_0200; // br x16
    const DONE: u32 = 0xd280_0000; // mov x0, #0
    // (what it shows in a module that ends inside its last page, and in one that fills it)
    let cases: [(&str, &[u32], [&'static str; 2]); 23] = [
        ("called", &[branch(0x40, 0x1000, true)], [OUT; 2]),
        // (add x16, x0, #0; then br x16, blr x16)
        ("gone-to-by-register", &[ADRP, 0x9100_0010, GO], [OUT; 2]),
        ("called-by-register", &[ADRP, 0x9100_0010, 0xd63f_0200], [OUT; 2]),
        ("gone-to-by-a-copied-page", &[ADRP, COPY, 0x9100_0130, GO], [OUT; 2]), // add x16, x9, #0
        ("read", &[ADRP, READ[0]], [OUT, WARNED]),
        ("read-in-it", &[ADRP, 0x9100_2000, READ[0]], [OUT, WARNED]), // add x0, x0, #8
        ("read-by-a-copy", &[ADRP, TAKE, COPY, READ[1]], [OUT, WARNED]),
        ("read-by-adr", &[ADR, READ[0]], [OUT, WARNED]),
        ("read-by-an-unsigned-index", &[ADRP, TAKE, 0xf862_5800], [OUT, WARNED]), // ldr x0, [x0, w2, uxtw #3]
        // (adrp x0, this page; add x0, x0, #0xff8; ldr xzr, [x0], #8, which moves on to the page after)
        ("read-after-a-dropped-load", &[0x9000_0000, 0x913f_e000, 0xf840_841f, READ[0]], [OUT, WARNED]),
        ("word-not-known", &[ADRP, 0xd940_0001, DONE], [WARNED; 2]), // ldapur x1, [x0], of a later architecture
        ("read-behind-a-test", &[ADRP, 0xb400_0041, READ[0], DONE], [WARNED; 2]), // cbz x1, +8
        ("written-by-an-index", &[ADRP, TAKE, 0xf822_681f, DONE], [WARNED; 2]), // str xzr, [x0, x2]
        ("end-kept", &[ADRP, TAKE, 0xf900_03e0, DONE], [WARNED; 2]), // str x0, [sp]
        ("page-kept", &[ADRP, 0xf900_03e0, DONE], [WARNED; 2]),
        ("end-handed-over", &[0xb000_0008, 0x9100_0108], [WARNED; 2]), // adrp x8, the next page; add x8, x8, #0
        ("place-in-it-returned", &[ADRP, 0x9100_2000], [WARNED; 2]),
        // (cmp x1, x0; cmp x2, x9; add x0, x0, #0xfff; ldur x0, [x0, #-8])
        ("end", &[ADRP, TAKE, 0xeb00_003f, DONE], [FINE; 2]),
        ("end-by-adr", &[ADR, 0xeb00_003f, DONE], [FINE; 2]),
        ("end-by-a-copy", &[ADRP, TAKE, COPY, 0xeb09_005f, DONE], [FINE; 2]),
        ("end-rounded-up", &[ADRP, TAKE, 0x913f_fc00, DONE], [FINE; 2]),
        ("last-word", &[ADRP, TAKE, 0xf85f_8000], [FINE; 2]),
        // (add x1, x0, #0; adrp x0, this page; add x0, x0, #0x40; mov x1, #0: the start, in the same register)
        ("register-used-again", &[ADRP, 0x9100_0001, 0x9000_0000, 0x9101_0000, 0xd280_0001], [FINE; 2]),
    ];
    for (name, words, shows) in cases {
        for (full, shows) in [false, true].into_iter().zip(shows) {
            let stays = beside(&format!("module-end-{name}-{full}"), &ending(words, full), "subsdk9");
            assert_eq!(stays, with_any(shows), "{name}, full: {full}");
        }
        // (the page is the mod's own second module's, right behind the first; then another's, between them)
        let modules = || vec![("subsdk7", ending(words, false)), ("subsdk9", ending(&[], false))];
        let two = || FileMod { name: "one", modules: modules(), patches: Vec::new() };
        let behind = stay(&format!("module-end-two-{name}"), &[two(), anywhere("any", "subsdk6")]);
        assert_eq!(behind, ["one", "any"], "{name}, two back to back");
        let between = stay(&format!("module-end-between-{name}"), &[two(), anywhere("any", "subsdk8")]);
        assert_eq!(between, with_any(shows[0]), "{name}, another between the two");
    }
}

/// A module's start: the page before it is the one's in front. Its own first page and the rest of its last one, past
/// where its data ends, move with it.
#[test]
fn the_page_before_a_module_is_another_ones() {
    const OWN: u32 = 0x9000_0000; // adrp x0, this page
    const FRONT: u32 = 0xf0ff_ffe0; // adrp x0, the page before
    let cases: [(&str, &[u32], &'static str); 7] = [
        ("called", &[branch(0x40, -0xfc0i64 as u64, true)], OUT),
        ("last-word", &[FRONT, 0xf947_fc00], OUT), // ldr x0, [x0, #0xff8]
        ("gone-to-by-register", &[FRONT, 0x9101_0010, 0xd61f_0200], OUT), // add x16, x0, #0x40; br x16
        ("returned", &[FRONT, 0x9102_0000], WARNED), // add x0, x0, #0x80
        ("own-start", &[OWN, 0x9100_0000, 0xf940_0000], FINE), // add x0, x0, #0; ldr x0, [x0]
        ("own-start-called", &[branch(0x40, 0, true)], FINE),
        ("own-last-page", &[OWN, 0xf947_fc00], FINE),
    ];
    for (name, words, shows) in cases {
        let stays = beside(&format!("module-start-{name}"), &ending(words, false), "subsdk7");
        assert_eq!(stays, with_any(shows), "{name}");
    }
}

/// A mod's second patch file puts the game's own instruction back over its first one's branch: the branch is never in
/// the game, so it needs no place. In the other order it is.
#[test]
fn a_branch_a_mods_later_file_takes_back_needs_no_place() {
    let hook = || pchtxt(&[(0x80, branch(0x80, LINKED + 0x40, false))]);
    let back = || pchtxt(&[(0x80, HOOKED)]);
    let fixed =
        || files_of(1, &CodeMod { name: "fixed", file: "subsdk8", hook: 0x60, calls_main: true, linked: LINKED });
    for (name, patches, stays) in [
        ("back", vec![("a.pchtxt", hook()), ("b.pchtxt", back())], vec!["taken", "fixed"]),
        ("hooked", vec![("a.pchtxt", back()), ("b.pchtxt", hook())], vec!["fixed"]),
    ] {
        let taken = FileMod { patches, ..anywhere("taken", "subsdk9") };
        assert_eq!(stay(&format!("module-taken-{name}"), &[taken, fixed()]), stays, "{name}");
    }
}

/// Modules that run at any address load together, wherever the others put them.
#[test]
fn modules_that_run_anywhere_load_together() {
    let any = |name, file| CodeMod { name, file, hook: 0, calls_main: false, linked: LINKED };
    let fixed = CodeMod { name: "fixed", file: "subsdk2", hook: 0x60, calls_main: true, linked: LINKED };
    let mods = [any("a", "subsdk7"), fixed, any("b", "subsdk8")];
    let d = scratch("modules-anywhere");
    let (patches, image) = read_mods(&d, &mods);
    assert_eq!(built_in(&mods, &patches, &image), ["a", "fixed", "b"]);
    std::fs::remove_dir_all(d).unwrap();
}

/// The read stage, standing in: the exefs is main.npdm alone, the image the one above, the romfs nothing.
struct FakeGame {
    romfs_done: AtomicBool,
}

impl GameFiles for FakeGame {
    fn check(&self, _: &GameSource) -> Result<Check> {
        Ok(Check { ok: true, build: "00ff0000".into(), text: "supported".into() })
    }
    fn disk(&self, _: &Path) -> Disk {
        Disk { free: Some(1 << 20), spinning: Some(false) }
    }
    fn check_writable(&self, out: &Path) -> Result<()> {
        std::fs::create_dir_all(out).map_err(|e| Error::io(out, e))
    }
    fn read_exefs(&self, _: &GameSource, exefs: &Path, _: &Path, _: &Reporter) -> Result<GameRead> {
        let mut npdm = vec![0u8; 0x80];
        npdm[..4].copy_from_slice(b"META");
        npdm[0xE] = 44;
        npdm[0x1C..0x20].copy_from_slice(&0x10_0000u32.to_le_bytes());
        std::fs::create_dir_all(exefs).unwrap();
        build_base::fsx::write_if_changed(&exefs.join("main.npdm"), &npdm)?;
        Ok(GameRead { build_id: "00ff".into(), title: None })
    }
    fn patches(&self, _: &Path, _: Option<&Path>, _: &Path, _: &BTreeSet<String>, _: &Reporter) -> Result<Patches> {
        Ok(Patches::default())
    }
    fn image(&self, _: &Path, _: &mut Patches, _: &BTreeSet<String>, image: &Path, _: &Reporter) -> Result<()> {
        if !image.join("image.bin").is_file() {
            write_image(image, &[]);
        }
        Ok(())
    }
    fn romfs(&self, _: &GameSource, out: &Path, staging: &Path, _: &Reporter) -> Result<RomfsPlaced> {
        // (staged: nothing of the game folder changes before the swap)
        assert!(!out.join("longshot_romfs.idx").exists() || out.join("longshot_build.json").is_file());
        std::fs::create_dir_all(staging).unwrap();
        std::fs::write(staging.join("longshot_romfs.idx"), b"LSRI").unwrap();
        self.romfs_done.store(true, Ordering::SeqCst);
        Ok(RomfsPlaced { files: 1, bytes: 4, ..RomfsPlaced::default() })
    }
}

/// The compile, standing in: the gen/ files are there, and the "executable" lists the units.
struct FakeCompile {
    fail: AtomicBool,
}

impl Compile for FakeCompile {
    fn compile(&self, o: &build_compile::Options, _: &Reporter) -> Result<Outcome> {
        let units = build_compile::plan::lifted_units(&o.gen_dir)?;
        for f in build_compile::plan::LIFT_C {
            assert!(o.gen_dir.join(f).is_file(), "{f}");
        }
        assert!(o.settings.release);
        if self.fail.load(Ordering::SeqCst) {
            return Ok(Outcome::Failed(Failure {
                stopped: Stopped::GameLink,
                units: vec![],
                text: "undefined symbol: f_80000020".into(),
                objects: vec![],
            }));
        }
        std::fs::create_dir_all(&o.build_dir).unwrap();
        let exe = o.build_dir.join(build_core::game_layout::program_name(o.settings.windows));
        let names: Vec<String> = units.iter().map(|u| u.0.clone()).collect();
        std::fs::write(&exe, names.join("\n")).unwrap();
        let vk = o.build_dir.join("longshot_vk.so");
        std::fs::write(&vk, b"vk").unwrap();
        Ok(Outcome::Built(Compiled { units: units.len(), game: Some(exe), renderer: Some(vk), ..Compiled::default() }))
    }
}

/// The OpenXR loader's file for the build's system.
fn loader_name(windows: bool) -> &'static str {
    if windows { build_compile::OPENXR_LOADER_DLL } else { build_compile::OPENXR_LOADER_SO }
}

/// [`FakeCompile`], with the OpenXR loader in the build folder as `place_loader` leaves it: tools.lock's, or none.
struct LoaderCompile {
    loader: AtomicBool,
}

impl Compile for LoaderCompile {
    fn compile(&self, o: &build_compile::Options, r: &Reporter) -> Result<Outcome> {
        let out = FakeCompile { fail: AtomicBool::new(false) }.compile(o, r)?;
        let at = o.build_dir.join(loader_name(o.settings.windows));
        if self.loader.load(Ordering::SeqCst) {
            std::fs::write(&at, b"the loader").unwrap();
        } else {
            let _ = std::fs::remove_file(&at);
        }
        Ok(out)
    }
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn events(buf: &Buf) -> Vec<serde_json::Value> {
    let text = String::from_utf8(std::mem::take(&mut *buf.0.lock().unwrap())).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// A tree with what the driver reads of one: host/ (a host function), the site tables' folder (game/), the others empty.
fn tree(d: &Path) -> PathBuf {
    let root = d.join("tree");
    for sub in ["host", "game/sites", "gpu/vk", "third_party/stb_image", "assets/licenses", "builder/crates/ui/fonts"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    std::fs::write(root.join("host/a.c"), "void imp_hosted(Ctx *c) { }\n").unwrap();
    std::fs::write(root.join("third_party/stb_image/LICENSE"), "MIT\n").unwrap();
    std::fs::write(root.join("assets/licenses/rust-crates.txt"), "Rust crates fixture\n").unwrap();
    let fonts = root.join("builder/crates/ui/fonts");
    std::fs::write(fonts.join("LongshotDisplay-OFL.txt"), "OFL fixture\n").unwrap();
    std::fs::write(fonts.join("LongshotDisplay-SOURCE.md"), "Source fixture\n").unwrap();
    std::fs::write(root.join("VERSION"), "v9.9-test\n").unwrap();
    // (a checkout's runtime header, of this builder's game module ABI: a tree named by --root without one is refused)
    std::fs::create_dir_all(root.join("builder/rt")).unwrap();
    let abi = format!("#define A64_MODULE_ABI {}\n", lift::whole::module_abi_here());
    std::fs::write(root.join("builder/rt/a64.h"), abi).unwrap();
    root
}

/// A player's report: their game, set to Chinese in its menu, came back in English after a launcher update, which named
/// English. A game from before game_language= kept the menu's choice in language.txt alone, which the build writes again.
/// Its language.txt is the menu's only when it was written after the folder's last build (the build writes its record after
/// language.txt): one the build wrote is the build's own language, which the player never chose.
#[test]
fn an_update_from_an_older_game_keeps_the_language_its_menu_chose() {
    for chose in [true, false] {
        let d = scratch(if chose { "menu-language" } else { "build-language" });
        let root = tree(&d);
        std::fs::write(root.join("game/features.txt"), "game_language\n").unwrap();
        let nup = d.join("game.nup");
        std::fs::write(&nup, b"stand-in").unwrap();
        // (an older game's flat folder: language.txt at its root, zh-Hans, and a record without the feature; the menu's choice
        // written after the build, or the build's own language written before its record)
        let out = d.join("Longshot");
        std::fs::create_dir_all(&out).unwrap();
        let (txt, record) = (out.join("language.txt"), out.join(build_driver::folder::RECORD_FILE));
        std::fs::write(&txt, build_driver::folder::language_text("zh-Hans")).unwrap();
        build_driver::folder::Record::new("v0", &GameSource::Nup(nup.clone()), &[]).write(&out).unwrap();
        if chose {
            written_after(&txt, &record);
        } else {
            written_after(&record, &txt);
        }
        // (a profile the game never ran with yet: no settings.ini)
        let profile = d.join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        let settings = profile.join("settings/settings.ini");
        let mut o = BuildOptions::new(GameSource::Nup(nup), &out);
        (o.root, o.work, o.store, o.jobs) = (Some(root), Some(d.join("work")), Some(d.join("store")), Some(2));
        (o.language, o.profile, o.prepare_shaders, o.update) =
            (Some("en-US".into()), Some(profile.clone()), false, true);
        let game = FakeGame { romfs_done: AtomicBool::new(false) };
        let compile = FakeCompile { fail: AtomicBool::new(false) };
        let lift = build_driver::stages::LiftStage;
        let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
        let p = places(&o);
        let r = Reporter::to(Format::Json, Box::new(Buf::default()));

        build::build(&o, &p, &st, &r).unwrap();
        assert_eq!(build_driver::folder::folder_language(&out), None, "no language.txt after the build");
        assert!(!txt.exists() && !out.join("config/language.txt").exists(), "the leftover language.txt removed");
        if !chose {
            assert_eq!(
                std::fs::read_to_string(&settings).ok().as_deref(),
                Some("game_language=en-US\n"),
                "the older build's own language is not taken for a choice: the update's seeds the profile"
            );
            std::fs::remove_dir_all(&d).unwrap();
            continue;
        }
        assert_eq!(
            std::fs::read_to_string(&settings).ok().as_deref(),
            Some("game_language=zh-Hans\n"),
            "the menu's choice kept in the profile's settings"
        );

        // ---- the next update, of a profile with no choice: the update's language seeds it, no language.txt is written
        std::fs::remove_file(&settings).unwrap();
        o.language = Some("fr".into());
        build::build(&o, &p, &st, &r).unwrap();
        assert_eq!(build_driver::folder::folder_language(&out), None);
        assert_eq!(std::fs::read_to_string(&settings).ok().as_deref(), Some("game_language=fr\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// The first update to a game with game_language= asks for the language the older game's menu chose: the choice is still
/// kept in the profile, since that update's folder has the feature, and the next update, asking for another language,
/// would otherwise write over the only place the choice was.
#[test]
fn a_menu_choice_is_kept_when_the_first_update_asks_for_the_same_language() {
    let d = scratch("same-language");
    let root = tree(&d);
    std::fs::write(root.join("game/features.txt"), "game_language\n").unwrap();
    let nup = d.join("game.nup");
    std::fs::write(&nup, b"stand-in").unwrap();
    let out = d.join("Longshot");
    std::fs::create_dir_all(&out).unwrap();
    let (txt, record) = (out.join("language.txt"), out.join(build_driver::folder::RECORD_FILE));
    std::fs::write(&txt, build_driver::folder::language_text("zh-Hans")).unwrap();
    build_driver::folder::Record::new("v0", &GameSource::Nup(nup.clone()), &[]).write(&out).unwrap();
    written_after(&txt, &record);
    let profile = d.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let settings = profile.join("settings/settings.ini");
    let mut o = BuildOptions::new(GameSource::Nup(nup), &out);
    (o.root, o.work, o.store, o.jobs) = (Some(root), Some(d.join("work")), Some(d.join("store")), Some(2));
    (o.language, o.profile, o.prepare_shaders, o.update) = (Some("zh-Hans".into()), Some(profile.clone()), false, true);
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = places(&o);
    let r = Reporter::to(Format::Json, Box::new(Buf::default()));

    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(
        std::fs::read_to_string(&settings).ok().as_deref(),
        Some("game_language=zh-Hans\n"),
        "the menu's choice kept in the profile though the update asked for it too"
    );
    // ---- the second update asks for English (the launcher's): the build's language.txt says so, the profile keeps zh-Hans
    o.language = Some("en-US".into());
    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(build_driver::folder::folder_language(&out), None, "no language.txt");
    assert_eq!(std::fs::read_to_string(&settings).ok().as_deref(), Some("game_language=zh-Hans\n"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// `path`'s modified time set two seconds after `other`'s (a file system's clock is coarse: FAT's is two seconds)
fn written_after(path: &Path, other: &Path) {
    let t = std::fs::metadata(other).unwrap().modified().unwrap() + std::time::Duration::from_secs(2);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

/// The build's language goes into the profile's settings when the profile has no choice of its own, and never into a
/// language.txt (the maintainer's call: the launcher plays only builds of a builder that has game_language=).
#[test]
fn a_build_seeds_the_profile_s_language_when_it_has_none() {
    let d = scratch("seed-language");
    let root = tree(&d);
    let nup = d.join("game.nup");
    std::fs::write(&nup, b"stand-in").unwrap();
    let out = d.join("Longshot");
    let profile = d.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let settings = profile.join("settings/settings.ini");
    let mut o = BuildOptions::new(GameSource::Nup(nup), &out);
    (o.root, o.work, o.store, o.jobs) = (Some(root), Some(d.join("work")), Some(d.join("store")), Some(2));
    (o.language, o.profile, o.prepare_shaders) = (Some("fr".into()), Some(profile.clone()), false);
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = places(&o);
    let r = Reporter::to(Format::Json, Box::new(Buf::default()));

    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(std::fs::read_to_string(&settings).ok().as_deref(), Some("game_language=fr\n"), "seeded");
    assert!(!out.join("config/language.txt").exists() && !out.join("language.txt").exists(), "no language.txt");
    // ---- the player's choice since (the menu's or the launcher's): an update in another language leaves it
    std::fs::write(&settings, "game_language=ja\nfps=60\n").unwrap();
    (o.language, o.update) = (Some("de".into()), true);
    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "game_language=ja\nfps=60\n", "the choice kept");
    assert!(!out.join("config/language.txt").exists(), "no language.txt");
    std::fs::remove_dir_all(&d).unwrap();
}

/// A build's end lets go of the trees and tools an update replaced: its own lock on its work folder, which holds every one
/// of them, is let go first. Its `done` is still its last event.
#[test]
fn a_build_s_end_lets_go_of_the_trees_an_update_replaced() {
    let d = scratch("prune-at-end");
    let cache = d.join("cache");
    let used = |rel: &str, hours: u64| {
        let p = cache.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
        std::fs::File::create(p.join(build_driver::sources::USED)).unwrap().set_modified(t).unwrap();
        p
    };
    let [tree_old, tree_new, tool_old, tool_new] =
        [("sources/aaaa", 50), ("sources/bbbb", 1), ("tools/llvm-1", 50), ("tools/llvm-2", 1)]
            .map(|(rel, hours)| used(rel, hours));
    let mut o = BuildOptions::new(GameSource::Nup(d.join("game.nup")), d.join("Longshot"));
    (o.root, o.work, o.store) = (Some(tree(&d)), Some(cache.join("work/game-1")), Some(d.join("store")));
    (o.jobs, o.prepare_shaders) = (Some(2), false);
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = Places { cache: cache.clone(), ..Places::of(&o).unwrap() };
    let buf = Buf::default();
    build::build(&o, &p, &st, &Reporter::to(Format::Json, Box::new(buf.clone()))).unwrap();
    assert!(!tree_old.exists() && !tool_old.exists(), "replaced, and unused for two days");
    assert!(tree_new.is_dir() && tool_new.is_dir());
    assert_eq!(events(&buf).last().unwrap()["type"], "done");
    std::fs::remove_dir_all(&d).unwrap();
}

/// A game folder built with tools.lock's openxr, then by a builder without it: the loader the first build put there is
/// taken out (the game would still open it), and a player's own copy stays.
#[cfg(not(target_os = "macos"))] // (a macOS game has no loader: MACOS_BESIDE)
#[test]
fn a_build_without_the_openxr_tool_takes_out_the_loader_an_earlier_one_installed() {
    let d = scratch("openxr-loader");
    let root = tree(&d);
    let nup = d.join("game.nup");
    std::fs::write(&nup, b"stand-in").unwrap();
    let out = d.join("Longshot");
    let mut o = BuildOptions::new(GameSource::Nup(nup), &out);
    (o.root, o.work, o.store, o.jobs) = (Some(root), Some(d.join("work")), Some(d.join("store")), Some(2));
    o.prepare_shaders = false;
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = LoaderCompile { loader: AtomicBool::new(true) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = places(&o);
    let r = Reporter::to(Format::Json, Box::new(Buf::default()));
    let name = loader_name(build_compile::Settings::from_env().windows);
    let loader = out.join(name);
    let noted = || build_driver::folder::installed(&out).contains(&name.to_string());

    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(std::fs::read(&loader).unwrap(), b"the loader", "the tool's, beside the game");
    assert!(noted(), "the builder's own, in the folder's note");

    compile.loader.store(false, Ordering::SeqCst);
    build::build(&o, &p, &st, &r).unwrap();
    assert!(!loader.exists(), "an earlier build's loader taken out");
    assert!(!noted());

    std::fs::write(&loader, b"the player's own").unwrap();
    build::build(&o, &p, &st, &r).unwrap();
    assert_eq!(std::fs::read(&loader).unwrap(), b"the player's own", "a loader the builder never put there stays");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_build_an_update_and_a_failed_link() {
    let d = scratch("build");
    let root = tree(&d);
    let nup = d.join("game.nup");
    std::fs::write(&nup, b"stand-in").unwrap();
    let out = d.join("Longshot");
    let mut o = BuildOptions::new(GameSource::Nup(nup.clone()), &out);
    (o.root, o.work, o.store, o.jobs) = (Some(root), Some(d.join("work")), Some(d.join("store")), Some(2));
    o.language = Some("de".into());
    o.prepare_shaders = false;
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = places(&o);
    let buf = Buf::default();
    let r = Reporter::to(Format::Json, Box::new(buf.clone()));

    let built = build::build(&o, &p, &st, &r).unwrap();
    let ev = events(&buf);
    let stages: Vec<&str> = ev.iter().filter(|e| e["type"] == "stage").map(|e| e["stage"].as_str().unwrap()).collect();
    assert_eq!(stages, ["read", "lift", "compile", "finish"]);
    assert!(ev.iter().all(|e| e["v"] == 1));
    let done = ev.last().unwrap();
    assert_eq!(done["type"], "done", "{done}");
    assert_eq!(done["previous_seconds"], serde_json::Value::Null);
    assert!(ev.iter().any(|e| e["type"] == "warning" && e["code"] == "asset_not_made"));
    assert!(ev.iter().any(|e| e["type"] == "warning" && e["code"] == "shaders_not_prepared"));
    assert!(ev.iter().any(|e| e["type"] == "warning" && e["code"] == "low_disk_space"));
    assert!(game.romfs_done.load(Ordering::SeqCst));
    for f in ["data/image.bin", "longshot_vk.so", "longshot_build.json", "data/longshot_romfs.idx"] {
        assert!(out.join(f).is_file(), "{f} in the game folder");
    }
    assert!(built.exe.is_file());
    assert!(out.join("data/licenses/stb_image/LICENSE").is_file());
    assert_eq!(
        std::fs::read(out.join("data/licenses/rust-crates.txt")).unwrap(),
        b"Rust crates fixture\n",
        "the Rust crates' notices, as the tree has them"
    );
    assert_eq!(build_driver::folder::folder_language(&out), None, "no language.txt");
    assert!(
        std::fs::read_to_string(out.join("config/longshot_options.ini"))
            .unwrap()
            .lines()
            .any(|l| l == "game_language=de"),
        "a build without a profile: the older settings file the game reads into config/settings.toml holds its language"
    );
    let version = std::fs::read_to_string(out.join("longshot_version.txt")).unwrap();
    assert!(version.starts_with("version=v9.9-test\nsource=v9.9-test (source "), "{version}");
    let units = std::fs::read_to_string(&built.exe).unwrap();
    assert!(units.contains("lifted_80000010.ll"), "{units}");

    // ---- a rebuild: the same game, the folder's language (none named), the lift skipped
    let mut u = BuildOptions::new(GameSource::Nup(nup), &out);
    (u.root, u.work, u.store, u.jobs, u.prepare_shaders, u.update) =
        (o.root.clone(), o.work.clone(), o.store.clone(), o.jobs, false, true);
    build::build(&u, &p, &st, &r).unwrap();
    let ev = events(&buf);
    assert!(ev.iter().any(|e| e["type"] == "log" && e["text"].as_str().unwrap().contains("lift: unchanged")));
    assert!(ev.iter().any(|e| e["type"] == "log" && e["text"].as_str().unwrap().contains("0 files copied in")));
    assert!(ev.last().unwrap()["previous_seconds"].is_number());
    assert_eq!(build_driver::folder::folder_language(&out), None, "no language.txt");
    assert!(
        std::fs::read_to_string(out.join("config/longshot_options.ini"))
            .unwrap()
            .lines()
            .any(|l| l == "game_language=de"),
        "a build without a profile: the older settings file the game reads into config/settings.toml holds its language"
    );

    // ---- verify: every file the finish put there checked; damaged, put back from the work folder or by an update
    use build_driver::verify;
    let v = verify::verify(&out, 2).unwrap();
    assert!(v.intact() && v.extra.is_empty(), "{v:?}");
    assert!(v.checked >= 5 && v.excluded.contains(&"config/".to_string()), "{v:?}");
    let ofl = "data/licenses/longshot-display/LongshotDisplay-OFL.txt";
    assert_eq!(std::fs::read_to_string(out.join(ofl)).unwrap(), "OFL fixture\n");
    assert!(out.join("data/licenses/longshot-display/LongshotDisplay-SOURCE.md").is_file());
    std::fs::create_dir_all(out.join("user")).unwrap();
    std::fs::write(out.join("user/save.bin"), b"the player's").unwrap();
    std::fs::write(out.join("data/image.bin"), b"damaged").unwrap();
    std::fs::write(out.join("data/licenses/stb_image/LICENSE"), b"MIT, changed\n").unwrap();
    std::fs::remove_file(out.join("longshot_version.txt")).unwrap();
    std::fs::remove_file(out.join(ofl)).unwrap();
    let v = verify::verify(&out, 2).unwrap();
    assert_eq!(v.missing, [ofl, "longshot_version.txt"]);
    assert_eq!(v.changed, ["data/image.bin", "data/licenses/stb_image/LICENSE"]);
    assert_eq!(verify::repair(&out, &p.work.dir, &v, &r).unwrap(), ["data/image.bin"], "the work folder's image");
    build::build(&u, &p, &st, &r).unwrap();
    let ev = events(&buf);
    assert!(ev.iter().any(|e| e["type"] == "log" && e["text"].as_str().unwrap().contains("2 files copied in")));
    assert!(verify::verify(&out, 2).unwrap().intact(), "the update put back the rest");
    assert_eq!(std::fs::read(out.join("user/save.bin")).unwrap(), b"the player's");

    // ---- a failed link: said with its code, and the lift's key let go for the next build
    compile.fail.store(true, Ordering::SeqCst);
    let e = build::build(&o, &p, &st, &r).unwrap_err();
    assert!(matches!(e, Error::Player { code: "link_failed", .. }), "{e}");
    assert!(!p.work.gen_dir.join(lift::whole::KEY_FILE).exists());
    compile.fail.store(false, Ordering::SeqCst);
    build::build(&o, &p, &st, &r).unwrap();
    assert!(p.work.gen_dir.join(lift::whole::KEY_FILE).exists());
}

#[test]
fn the_default_places() {
    let d = scratch("places");
    let root = tree(&d);
    let mut o = BuildOptions::new(GameSource::Nup(d.join("g.nup")), d.join("Game"));
    o.root = Some(root.clone());
    let p = Places::of(&o).unwrap();
    assert_eq!(p.root, root);
    assert!(p.work.dir.starts_with(layout::cache_root(build_driver::env).join("work")));
    assert!(matches!(GameSource::from_path(&d.join("none")), Err(Error::Player { code: "game_not_found", .. })));
    std::fs::create_dir_all(d.join("dump/exefs")).unwrap();
    assert!(matches!(
        GameSource::from_path(&d.join("dump")),
        Err(Error::Player { code: "game_folder_incomplete", .. })
    ));
}

#[test]
fn a_build_into_the_dump_or_with_its_work_folder_in_it_is_refused_before_anything_is_touched() {
    let d = scratch("dump-overlap");
    let root = tree(&d);
    let dump = d.join("dump");
    for f in ["romfs/System/Resource/a", "exefs/main"] {
        std::fs::create_dir_all(dump.join(f).parent().unwrap()).unwrap();
        std::fs::write(dump.join(f), b"the player's").unwrap();
    }
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let r = Reporter::to(Format::Json, Box::new(Buf::default()));
    let source = GameSource::from_path(&dump).unwrap();
    for (out, work) in [(dump.clone(), d.join("work")), (d.join("Longshot"), dump.clone())] {
        let mut o = BuildOptions::new(source.clone(), &out);
        (o.root, o.work, o.store, o.prepare_shaders) = (Some(root.clone()), Some(work), Some(d.join("store")), false);
        let p = places(&o);
        let e = build::build(&o, &p, &st, &r).unwrap_err();
        assert!(matches!(e, Error::Player { code: "game_files_overlap", .. }), "{e}");
    }
    for f in ["romfs/System/Resource/a", "exefs/main"] {
        assert_eq!(std::fs::read(dump.join(f)).unwrap(), b"the player's", "{f}");
    }
    assert!(!game.romfs_done.load(Ordering::SeqCst));
    assert_eq!(build_base::fsx::files_under(&dump).unwrap().len(), 2, "nothing written into the dump");
}

#[test]
fn a_second_build_into_the_same_game_folder_from_another_work_folder_is_refused() {
    let d = scratch("game-lock");
    let root = tree(&d);
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let out = d.join("Longshot");
    let held = build_base::lock::GameLock::take(&out).unwrap(); // (the other build, in its own work folder)
    let mut o = BuildOptions::new(GameSource::Nup(d.join("game.nup")), &out);
    (o.root, o.work, o.store, o.prepare_shaders) = (Some(root), Some(d.join("work2")), Some(d.join("store")), false);
    let p = places(&o);
    let e = build::build(&o, &p, &st, &Reporter::to(Format::Json, Box::new(Buf::default()))).unwrap_err();
    assert!(matches!(e, Error::Player { code: "game_folder_busy", .. }), "{e}");
    let e = build::index_only(&o.game, &out, &st, &Reporter::to(Format::Json, Box::new(Buf::default()))).unwrap_err();
    assert!(matches!(e, Error::Player { code: "game_folder_busy", .. }), "{e}");
    drop(held);
}

/// `index` points a game folder at its .nup moved elsewhere: the same .nup (its size and its TOC's SHA-256, as the
/// folder's index names them) is indexed and the record names it after, so `update` builds from it; another .nup is
/// refused (`not_the_same_nup`), nothing indexed and the record left naming the old place.
#[test]
fn index_takes_the_same_nup_moved_and_names_it_in_the_record() {
    let d = scratch("index-moved");
    let nup = |romfs: &[u8]| game_files::testkit::NupBuilder {
        titles: vec![(
            0x0400486024dec000,
            0,
            vec![("main".into(), b"NSO0".to_vec(), 0)],
            vec![("a".into(), romfs.to_vec(), 0)],
        )],
    };
    let (old, moved, other) = (d.join("old.nup"), d.join("moved").join("game.nup"), d.join("other.nup"));
    std::fs::write(&old, nup(b"one").build()).unwrap();
    std::fs::create_dir_all(d.join("moved")).unwrap();
    std::fs::copy(&old, &moved).unwrap();
    std::fs::write(&other, nup(b"another").build()).unwrap();
    let out = d.join("Longshot");
    std::fs::create_dir_all(&out).unwrap();
    {
        let n = game_files::nup::Nup::open(&old).unwrap();
        let t = n.pick_title(None).unwrap().clone();
        game_files::romfs::index(&n, &t, &out, &mut |_| {}).unwrap();
    }
    build_driver::folder::Record::new("test", &GameSource::Nup(old.clone()), &[]).write(&out).unwrap();
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let r = || Reporter::to(Format::Json, Box::new(Buf::default()));
    let named = || build_driver::folder::Record::read(&out).unwrap().game;

    let e = build::index_only(&GameSource::from_path(&other).unwrap(), &out, &st, &r()).unwrap_err();
    assert!(matches!(e, Error::Player { code: "not_the_same_nup", .. }), "{e}");
    assert!(!game.romfs_done.load(Ordering::SeqCst), "nothing indexed from another .nup");
    assert_eq!(named(), GameSource::Nup(old.clone()));

    // (make_game's game in bin/, an old builder's exefs copy: the one game there is to play until a build installs
    // one, so the index leaves them)
    std::fs::create_dir_all(out.join("bin")).unwrap();
    std::fs::create_dir_all(out.join(".longshot_exefs")).unwrap();
    for f in ["bin/longshot", "bin/longshot_vk.so", ".longshot_exefs/main"] {
        std::fs::write(out.join(f), b"old game").unwrap();
    }
    build::index_only(&GameSource::from_path(&moved).unwrap(), &out, &st, &r()).unwrap();
    assert!(game.romfs_done.load(Ordering::SeqCst));
    assert_eq!(named(), GameSource::Nup(std::path::absolute(&moved).unwrap()));
    for f in ["bin/longshot", "bin/longshot_vk.so", ".longshot_exefs/main"] {
        assert!(out.join(f).is_file(), "the index removed {f}, with no game installed in its place");
    }
}

/// Assets that are never made: each says so, as a warning of the build.
struct PendingAssets;

fn pending(what: &str) -> Error {
    Error::player("stage_not_ready", format!("This test cannot {what}."))
}

impl Assets for PendingAssets {
    fn texts(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("reword the game's texts"))
    }
    fn prompts(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("draw the button prompts"))
    }
    fn shader_list(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("list the game's shaders"))
    }
    fn pipelines(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("ship the pipeline lists"))
    }
    fn window_icon(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("make the window's icon"))
    }
    fn game_banner(&self, _: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        Err(pending("draw the game's own banner"))
    }
}

/// Assets standing in: the texts as `TEXT` says, written where the finish's assets go.
struct TextAssets(Mutex<&'static str>);

impl Assets for TextAssets {
    fn texts(&self, at: &AssetPlaces<'_>, _: &Reporter) -> Result<()> {
        let f = at.into.join("texts/msg.sarc");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, *self.0.lock().unwrap()).unwrap();
        Ok(())
    }
    fn prompts(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()> {
        PendingAssets.prompts(at, r)
    }
    fn shader_list(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()> {
        PendingAssets.shader_list(at, r)
    }
    fn pipelines(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()> {
        PendingAssets.pipelines(at, r)
    }
    fn window_icon(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()> {
        PendingAssets.window_icon(at, r)
    }
    fn game_banner(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()> {
        PendingAssets.game_banner(at, r)
    }
}

#[test]
fn a_build_whose_compile_fails_leaves_the_old_build_s_assets_in_the_game_folder() {
    let d = scratch("assets-staged");
    let root = tree(&d);
    let game = FakeGame { romfs_done: AtomicBool::new(false) };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let assets = TextAssets(Mutex::new("the first build's"));
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &assets };
    let out = d.join("Longshot");
    let mut o = BuildOptions::new(GameSource::Nup(d.join("game.nup")), &out);
    (o.root, o.work, o.store, o.prepare_shaders) = (Some(root), Some(d.join("work")), Some(d.join("store")), false);
    let p = places(&o);
    let quiet = || Reporter::to(Format::Json, Box::new(Buf::default()));
    build::build(&o, &p, &st, &quiet()).unwrap();
    let text = out.join("data/texts/msg.sarc");
    assert_eq!(std::fs::read_to_string(&text).unwrap(), "the first build's");
    // (the next build's texts are made beside its compile, which fails: the game folder keeps the first build's)
    *assets.0.lock().unwrap() = "the second build's";
    compile.fail.store(true, Ordering::SeqCst);
    assert!(build::build(&o, &p, &st, &quiet()).is_err());
    assert_eq!(std::fs::read_to_string(&text).unwrap(), "the first build's");
    // (the build after, whose compile works, puts them in)
    compile.fail.store(false, Ordering::SeqCst);
    build::build(&o, &p, &st, &quiet()).unwrap();
    assert_eq!(std::fs::read_to_string(&text).unwrap(), "the second build's");
}

/// A mod's patch that makes f0's `add` (main + 0x14) a `bl` into .rodata (main + 0x200), where no code is.
const STRAY: u32 = 0x9400_007b;

/// `mem` as an NSO: one segment of it all, stored plainly, no hash (what the build reads of main again: its bytes).
fn nso(mem: &[u8]) -> Vec<u8> {
    let mut raw = vec![0u8; 0x100];
    raw[..4].copy_from_slice(b"NSO0");
    let size = mem.len() as u32;
    for (i, (at, len)) in [(0, size), (size, 0), (size, 0)].into_iter().enumerate() {
        let file = 0x100 + at;
        raw[0x10 + 0x10 * i..0x14 + 0x10 * i].copy_from_slice(&file.to_le_bytes());
        raw[0x14 + 0x10 * i..0x18 + 0x10 * i].copy_from_slice(&at.to_le_bytes());
        raw[0x18 + 0x10 * i..0x1c + 0x10 * i].copy_from_slice(&len.to_le_bytes());
        raw[0x60 + 4 * i..0x64 + 4 * i].copy_from_slice(&len.to_le_bytes());
    }
    raw.extend_from_slice(mem);
    raw
}

/// [`FakeGame`]'s read stage with one mod, `local/stray`, whose patch ([`STRAY`]) the build takes behind a switch, the
/// mod on or off in the profile: main is in the exefs (the game's own bytes), and the image takes the patch while the
/// build does (the mod on, or its switch).
struct SwitchedGame {
    game: FakeGame,
    on: bool,
}

impl SwitchedGame {
    fn files(&self) -> Vec<PatchFile> {
        let writes = STRAY.to_le_bytes().into_iter().enumerate().map(|(i, b)| (0x14 + i as u64, b)).collect();
        vec![PatchFile {
            mod_name: "local/stray".into(),
            file: "stray.ips".into(),
            hash: "00000000".into(),
            kind: Kind::Code,
            note: String::new(),
            on: self.on,
            writes,
            switch: Some(0),
        }]
    }
}

impl GameFiles for SwitchedGame {
    fn check(&self, game: &GameSource) -> Result<Check> {
        self.game.check(game)
    }
    fn disk(&self, folder: &Path) -> Disk {
        self.game.disk(folder)
    }
    fn check_writable(&self, out: &Path) -> Result<()> {
        self.game.check_writable(out)
    }
    fn read_exefs(&self, game: &GameSource, exefs: &Path, staging: &Path, r: &Reporter) -> Result<GameRead> {
        let read = self.game.read_exefs(game, exefs, staging, r)?;
        build_base::fsx::write_if_changed(&exefs.join("main"), &nso(&memory(&[])))?;
        Ok(read)
    }
    fn patches(&self, exefs: &Path, _: Option<&Path>, _: &Path, _: &BTreeSet<String>, _: &Reporter) -> Result<Patches> {
        let main = game_files::nso::Nso::load(&exefs.join("main"))?;
        let files = self.files();
        Ok(Patches {
            list: game_files::patches::list_text(&files),
            applied: files.len(),
            switches: game_files::switches::table_text(&main, &files).unwrap_or_default(),
            files,
            modules: Vec::new(),
        })
    }
    fn image(&self, _: &Path, p: &mut Patches, _: &BTreeSet<String>, image: &Path, _: &Reporter) -> Result<()> {
        let writes: Vec<(u64, u8)> = p.files.iter().filter(|f| f.takes()).flat_map(|f| f.writes.clone()).collect();
        write_image(image, &writes);
        Ok(())
    }
    fn romfs(&self, game: &GameSource, out: &Path, staging: &Path, r: &Reporter) -> Result<RomfsPlaced> {
        self.game.romfs(game, out, staging, r)
    }
}

/// A whole build of [`SwitchedGame`] (`on`: the mod in the profile) into the game folder it names, with its events.
fn switched_build(name: &str, on: bool) -> (Result<()>, PathBuf, Vec<serde_json::Value>) {
    let d = scratch(name);
    let root = tree(&d);
    let out = d.join("Longshot");
    let mut o = BuildOptions::new(GameSource::Nup(d.join("game.nup")), &out);
    (o.root, o.work, o.store, o.prepare_shaders) = (Some(root), Some(d.join("work")), Some(d.join("store")), false);
    let game = SwitchedGame { game: FakeGame { romfs_done: AtomicBool::new(false) }, on };
    let compile = FakeCompile { fail: AtomicBool::new(false) };
    let lift = build_driver::stages::LiftStage;
    let st = Stages { game: &game, lift: &lift, compile: &compile, assets: &PendingAssets };
    let p = places(&o);
    let buf = Buf::default();
    let built = build::build(&o, &p, &st, &Reporter::to(Format::Json, Box::new(buf.clone()))).map(|_| ());
    (built, out, events(&buf))
}

/// The mod on: built in as the profile has it, its patch still calls where no code is (the version the switch made
/// unsafe is the one the player chose). The build stops, in the player's words, naming the mod and the place.
#[test]
fn a_switched_mod_on_whose_patch_calls_where_no_code_is_stops_the_build() {
    let (built, out, _) = switched_build("switched-stray-on", true);
    let Err(e) = built else {
        panic!("the build accepted local/stray, on, calling into .rodata at 0x80000200");
    };
    assert!(matches!(e, Error::Player { code: "unsafe_patch_switch", .. }), "{e:?}");
    let text = e.to_string();
    assert!(text.contains("local/stray") && text.contains("80000200"), "{text}");
    assert!(!out.join("data/image.bin").exists(), "no game folder put together");
}

/// The mod off: its patch's version (the mod on) calls where no code is, so the mod is no switch but built in as the
/// profile has it, off: the image made again without its patch and lifted again, and the game folder has no switch
/// table (turned on at a start, the version would call into .rodata) and the game's own word in its image.
#[test]
fn a_switched_mod_off_whose_patch_calls_where_no_code_is_built_in_off() {
    let (built, out, ev) = switched_build("switched-stray-off", false);
    built.unwrap();
    assert!(
        !out.join(game_files::switches::FILE).exists(),
        "local/stray still a switch: on at a start, f0 would call into .rodata"
    );
    let image = std::fs::read(out.join("data/image.bin")).unwrap();
    assert_eq!(image[0x14..0x18], 0x9100_0400u32.to_le_bytes(), "f0's own add: the mod off, as the profile has it");
    let logs: Vec<&str> = ev.iter().filter(|e| e["type"] == "log").filter_map(|e| e["text"].as_str()).collect();
    assert!(logs.iter().any(|l| l.contains("local/stray") && l.contains("80000200")), "{logs:#?}");
}
