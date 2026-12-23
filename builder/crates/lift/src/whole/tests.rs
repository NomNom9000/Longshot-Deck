//! The whole lift on a small synthetic image (instructions assembled here, none from the game): its files, each C
//! file and unit compiled by clang where there is one, and the cache's hits and misses.

use super::*;
use build_core::report::Format;
use std::process::Command;

#[test]
fn the_worker_count_does_not_change_which_functions_are_kept() {
    assert!(per_function(&[], 3, Some).is_empty());
    let entries = [2, 4, 6, 8, 10, 12, 14];
    for jobs in [0, 1, 3, 10] {
        let seen = [const { AtomicUsize::new(0) }; 7];
        let kept = per_function(&entries, jobs, |e| {
            seen[e as usize / 2 - 1].fetch_add(1, Ordering::Relaxed);
            (e % 4 == 0).then_some(e / 4)
        });
        assert_eq!(kept, BTreeMap::from([(4, 1), (8, 2), (12, 3)]));
        assert!(seen.into_iter().all(|n| n.into_inner() == 1));
    }
}

#[test]
fn a_fixed_cutoff_changes_the_lift_key_even_at_the_default_size() {
    let mut o = LiftOptions::new("image", "gen");
    let adaptive = base_key(&o);
    o.fixed_split = true;
    assert_ne!(base_key(&o), adaptive);
}

const BASE: u64 = 0x8000_0000;
const F0: u64 = BASE + 0x10;
const F1: u64 = BASE + 0x20;
const HOOK: u64 = BASE + 0x30;
/// The made-up image's build id.
const BUILD: &str = "00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff";

/// A scratch folder of its own for a test.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("longshot-builder-whole-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(mem: &mut [u8], at: u64, bytes: &[u8]) {
    let at = (at - BASE) as usize;
    mem[at..at + bytes.len()].copy_from_slice(bytes);
}

/// An image folder: one module, `main`, its MOD0 at 0x200 with an empty dynamic section; code from 0x10: f0 calls
/// f1, f1 calls the hooked address; three hooks (a host function, an NVN function, an import to stub).
fn image_dir(dir: &Path) -> PathBuf {
    let mut mem = vec![0u8; 0x1000];
    put(&mut mem, BASE + 4, &0x200u32.to_le_bytes());
    let code: [(u64, u32); 8] = [
        (F0, 0x9400_0004),       // bl f1
        (F0 + 4, 0x9100_0400),   // add x0, x0, #1
        (F0 + 8, 0xd65f_03c0),   // ret
        (F1, 0x9100_0400),       // add x0, x0, #1
        (F1 + 4, 0x9400_0003),   // bl HOOK
        (F1 + 8, 0xd65f_03c0),   // ret
        (HOOK, 0xd65f_03c0),     // (the hooked address: not lifted)
        (HOOK + 4, 0xd65f_03c0), // (another)
    ];
    for (pc, w) in code {
        put(&mut mem, pc, &w.to_le_bytes());
    }
    put(&mut mem, BASE + 0x200, b"MOD0");
    put(&mut mem, BASE + 0x204, &0x20i32.to_le_bytes()); // (the dynamic section at 0x220: a DT_NULL)
    let image = dir.join("image");
    std::fs::create_dir_all(&image).unwrap();
    std::fs::write(image.join("image.bin"), &mem).unwrap();
    let json = format!(
        r#"{{"base": {BASE}, "end": {}, "modules": [{{"name": "main", "base": {BASE}, "size": 4096,
            "build_id": "{BUILD}", "init": {}, "segments": [{{"name": ".text", "addr": {}, "size": 256}},
            {{"name": ".rodata", "addr": {}, "size": 256}}]}}],
            "hooks": [{{"addr": {HOOK}, "c": "imp_hosted", "sym": "hosted"}},
                      {{"addr": {}, "c": "imp_nvnFoo", "sym": "nvnFoo"}},
                      {{"addr": {}, "c": "imp__ZN2nn3svc3BarEv", "sym": "_ZN2nn3svc3BarEv"}}],
            "exports": {{"nnMain": {F0}}}}}"#,
        BASE + 0x1000,
        F0,
        BASE + 0x10,
        BASE + 0x200,
        HOOK + 4,
        HOOK + 8,
    );
    std::fs::write(image.join("image.json"), json).unwrap();
    let host = dir.join("host");
    std::fs::create_dir_all(&host).unwrap();
    std::fs::write(host.join("a.c"), "void imp_hosted(Ctx *c) { }\n").unwrap();
    let mut npdm = vec![0u8; 0x80];
    npdm[..4].copy_from_slice(b"META");
    npdm[0xE] = 44;
    npdm[0x1C..0x20].copy_from_slice(&0x10_0000u32.to_le_bytes());
    std::fs::write(dir.join("main.npdm"), npdm).unwrap();
    image
}

fn options(dir: &Path) -> LiftOptions {
    let mut o = LiftOptions::new(image_dir(dir), dir.join("gen"));
    o.host = Some(dir.join("host"));
    o.npdm = Some(dir.join("main.npdm"));
    o.sizing = Sizing { budget: 1, hot_budget: 1, cold_budget: 1 }; // (a unit per function)
    o.jobs = 2;
    o
}

fn quiet() -> Reporter {
    Reporter::to(Format::Text, Box::new(std::io::sink()))
}

/// clang (or `CC`); a test fails without one, unless `LONGSHOT_NO_CLANG=1` says to pass over what needs it.
fn clang() -> Option<String> {
    let cc = std::env::var("CC").unwrap_or_else(|_| "clang".into());
    let found = Command::new(&cc).arg("--version").output().ok().filter(|o| o.status.success()).map(|_| cc);
    if found.is_none() && std::env::var("LONGSHOT_NO_CLANG").as_deref() != Ok("1") {
        panic!("no clang to compile the lift's files with (LONGSHOT_NO_CLANG=1 passes over these checks)");
    }
    found
}

fn compiles(cc: &str, file: &Path, include: &Path) {
    let out = file.with_extension("o");
    let r = Command::new(cc)
        .args(["-c", "-O1", "-Wall", "-Werror", "-Wno-unused-command-line-argument", "-Wno-override-module", "-mcx16"])
        .arg("-I")
        .arg(include)
        .arg(file)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}: {}", file.display(), String::from_utf8_lossy(&r.stderr));
}

/// The site tables of one site, `t.one`, of form `at` in f1 (found by its add and its bl), in `dir/tables-<at>`.
fn site_tables(dir: &Path, at: &str) -> PathBuf {
    let t = dir.join(format!("tables-{at}"));
    std::fs::create_dir_all(t.join("sites")).unwrap();
    let def = format!(
        "format = 1\n\n[[site]]\nname = \"t.one\"\ndoc = \"f1 is called\"\nat = \"{at}\"\nshape = \"event\"\n\
         thread = \"serial\"\nsignature = \"91000400 94000003\"\nbuilds.{} = {{ fn = \"f_{F1:08x}\" }}\n",
        &BUILD[..8]
    );
    std::fs::write(t.join("sites").join("sites.toml"), def).unwrap();
    t
}

#[test]
fn writes_every_file_and_they_compile() {
    let dir = scratch("files");
    let o = options(&dir);
    let out = run(&o, &quiet()).unwrap();
    assert_eq!(out.how, How::Lifted);
    assert_eq!(out.functions, 2);
    assert_eq!(out.edited, 0);
    assert_eq!(out.units.len(), 2);
    let gen_dir = &o.gen_dir;
    let c_files = ["table.c", "imports.c", "locations.c", "image.c", "rt/a64.h", "rt/a64_rt.c"];
    for f in c_files.into_iter().chain(["functions.txt", UNITS_FILE, KEY_FILE]) {
        assert!(gen_dir.join(f).is_file(), "{f}");
    }
    let table = std::fs::read_to_string(gen_dir.join("table.c")).unwrap();
    assert!(table.contains("const uint32_t a64_fn_count = 5;"), "{table}");
    let hook = format!("void f_{HOOK:08x}(A64CtxBiased *A64_NOESC c) {{ imp_hosted(a64_ctx_unbias(c)); }}");
    assert!(table.contains(&hook), "{table}");
    let imports = std::fs::read_to_string(gen_dir.join("imports.c")).unwrap();
    assert!(imports.contains("nvn2_dispatch(c, \"nvnFoo\", k)") && imports.contains("\"_ZN2nn3svc3BarEv\", &seen"));
    assert!(!imports.contains("imp_hosted"));
    let image_c = std::fs::read_to_string(gen_dir.join("image.c")).unwrap();
    assert!(image_c.contains(&format!("module_init[] = {{{F0:#x}ULL}}")), "{image_c}");
    assert!(image_c.contains("const A64Image a64_image = {") && image_c.contains(".main_priority = 44,"), "{image_c}");
    let functions = std::fs::read_to_string(gen_dir.join("functions.txt")).unwrap();
    assert_eq!(functions, format!("{F0:08x} 3 lifted_{F0:08x}.ll\n{F1:08x} 3 lifted_{F1:08x}.ll\n"));
    if let Some(cc) = clang() {
        let rt = gen_dir.join("rt");
        for f in ["table.c", "imports.c", "locations.c", "image.c", "rt/a64_rt.c", "rt/a64_fp.c", "rt/a64_module.c"] {
            compiles(&cc, &gen_dir.join(f), &rt);
        }
        for u in &out.units {
            compiles(&cc, &gen_dir.join(format!("{}.ll", u.name)), &rt);
        }
    }
}

#[test]
fn the_named_locations_are_checked_and_written_or_none() {
    let dir = scratch("named");
    let mut o = options(&dir);
    run(&o, &quiet()).unwrap();
    let none = std::fs::read_to_string(o.gen_dir.join("locations.c")).unwrap();
    assert!(none.contains("a64_locations_resolved") && none.contains("return 0;"), "no tables: none\n{none}");

    // (a function the lift found and a datum in main's read-only data)
    let t = site_tables(&dir, "entry");
    let locs = t.join("sites").join("sites.toml");
    let sites = std::fs::read_to_string(&locs).unwrap();
    let key = &BUILD[..8];
    let named = format!(
        "{sites}\n[[location]]\nname = \"t.fn\"\nbuilds.{key} = {{ fn = \"f_{F0:08x}\" }}\n\
         [[location]]\nname = \"t.datum\"\nbuilds.{key} = {{ data = {:#x} }}\n",
        BASE + 0x800
    );
    std::fs::write(&locs, &named).unwrap();
    o.tables = Some(t.clone());
    run(&o, &quiet()).unwrap();
    let c = std::fs::read_to_string(o.gen_dir.join("locations.c")).unwrap();
    let (datum, func) = (c.find("\"t.datum\"").unwrap(), c.find("\"t.fn\"").unwrap());
    assert!(datum < func, "in name order: {c}");
    assert!(c.contains(&format!("{:#x}ULL", BASE + 0x800)) && c.contains(&format!("{F0:#x}ULL")), "{c}");
    if let Some(cc) = clang() {
        compiles(&cc, &o.gen_dir.join("locations.c"), &o.gen_dir.join("rt"));
    }

    // (the game's list names them: one it has not stops the lift)
    let list = t.join("crates").join("game-core").join("src");
    std::fs::create_dir_all(&list).unwrap();
    std::fs::write(list.join("locations.rs"), "locations! {\n    t_fn = \"t.fn\",\n}\n").unwrap();
    let e = run(&o, &quiet()).unwrap_err().to_string();
    assert!(e.contains("t.datum") && e.contains("locations.rs has no t_datum"), "{e}");
    std::fs::write(list.join("locations.rs"), "locations! {\n    t_fn = \"t.fn\",\n    t_datum = \"t.datum\",\n}\n")
        .unwrap();
    run(&o, &quiet()).unwrap();

    // (a datum in the code, a function the lift did not find: each named)
    std::fs::write(&locs, named.replace(&format!("{:#x}", BASE + 0x800), &format!("{F1:#x}"))).unwrap();
    let e = run(&o, &quiet()).unwrap_err().to_string();
    assert!(e.contains("t.datum") && e.contains("not in main's data"), "{e}");
    std::fs::write(&locs, named.replace(&format!("f_{F0:08x}"), &format!("f_{HOOK:08x}"))).unwrap();
    let e = run(&o, &quiet()).unwrap_err().to_string();
    assert!(e.contains("t.fn") && e.contains("not a function the lift found"), "{e}");
}

#[test]
fn an_unchanged_lift_is_skipped_and_a_change_rewrites_its_units() {
    let dir = scratch("cache");
    let mut o = options(&dir);
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Lifted);
    let again = run(&o, &quiet()).unwrap();
    assert_eq!(again.how, How::Unchanged);
    assert_eq!(again.units.len(), 2);

    // (a site in f1: its unit alone is lifted again, with the site's hook)
    o.tables = Some(site_tables(&dir, "entry"));
    let edited = run(&o, &quiet()).unwrap();
    assert_eq!((edited.how, edited.units_lifted, edited.edited), (How::Lifted, 1, 1));
    let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F1:08x}.ll"))).unwrap();
    assert!(unit.contains("@hos_site_on_t_one"), "{unit}");
    let listed = std::fs::read_to_string(o.gen_dir.join(EDITS_FILE)).unwrap();
    assert!(listed.starts_with(&format!("{F1:08x} ")) && listed.trim_end().ends_with("site: t.one"), "{listed}");
    // (the site's form changed in its table: again f1's unit alone)
    o.tables = Some(site_tables(&dir, "return"));
    let moved = run(&o, &quiet()).unwrap();
    assert_eq!((moved.units_lifted, moved.units_written), (1, 1));
    let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F1:08x}.ll"))).unwrap();
    assert!(unit.contains(&format!("define void @f_1{F1:08x}(")), "the body under its wrapper: {unit}");
    // (the core's values changed, its sites not: the lift writes the values' symbols, so the key holds them and the
    // build lifts again)
    let t = o.tables.clone().unwrap();
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Unchanged);
    let file = t.join("sites").join("sites.toml");
    let more = std::fs::read_to_string(&file).unwrap()
        + "\n[[value]]\nname = \"t.value\"\ntype = \"uint32_t\"\nsymbol = \"hos_t_value\"\n";
    std::fs::write(&file, more).unwrap();
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Lifted, "a value added, the same key");

    // (a unit file damaged or removed is written again)
    o.tables = None;
    run(&o, &quiet()).unwrap();
    std::fs::remove_file(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
    let repaired = run(&o, &quiet()).unwrap();
    assert_eq!((repaired.how, repaired.units_lifted), (How::Lifted, 1));

    // (a unit lifted again to the same text: its file is left as it was, its time too)
    let unit = o.gen_dir.join(format!("lifted_{F1:08x}.ll"));
    let before = std::fs::metadata(&unit).unwrap().modified().unwrap();
    let list = std::fs::read_to_string(o.gen_dir.join(UNITS_FILE)).unwrap();
    let key = units::parse_list(&list)[&format!("lifted_{F1:08x}")].key.clone();
    std::fs::write(o.gen_dir.join(UNITS_FILE), list.replace(&key, "stale")).unwrap();
    o.force = true;
    let same = run(&o, &quiet()).unwrap();
    o.force = false;
    assert_eq!((same.units_lifted, same.units_written), (1, 0));
    assert_eq!(std::fs::metadata(&unit).unwrap().modified().unwrap(), before);

    // (an instruction of f1 changed, as an ExeFS patch does: f1's unit alone)
    let bin = o.image.join("image.bin");
    let mut mem = std::fs::read(&bin).unwrap();
    put(&mut mem, F1, &0x9100_0800u32.to_le_bytes()); // add x0, x0, #2
    std::fs::write(&bin, mem).unwrap();
    let patched = run(&o, &quiet()).unwrap();
    assert_eq!((patched.units_lifted, patched.units_written), (1, 1));

    // (another codegen option: every unit)
    o.codegen.callee_saved = false;
    assert_eq!(run(&o, &quiet()).unwrap().units_lifted, 2);
}

#[test]
fn a_plain_lift_after_an_instrumented_one_lifts_every_unit_again() {
    let dir = scratch("instrumented");
    let mut o = options(&dir);
    o.profiling = Profiling::Generate;
    let generated = run(&o, &quiet()).unwrap();
    let unit = |u: &Listed| std::fs::read_to_string(o.gen_dir.join(format!("{}.ll", u.name))).unwrap();
    assert!(generated.units.iter().all(|u| unit(u).contains("@lsp.counts")), "every unit instrumented");
    // (the same gen/, the profile off: no unit, nor its content key and so its object, is kept from the instrumented
    // lift)
    o.profiling = Profiling::Off;
    let plain = run(&o, &quiet()).unwrap();
    assert_eq!((plain.how, plain.units_lifted), (How::Lifted, 2));
    for u in &plain.units {
        assert!(!unit(u).contains("@lsp."), "{} still instrumented", u.name);
        let before = generated.units.iter().find(|g| g.name == u.name).unwrap();
        assert_ne!(u.key, before.key, "{}: the unit key of the instrumented lift", u.name);
    }
    // (and back: an instrumented lift writes them all again)
    o.profiling = Profiling::Generate;
    let again = run(&o, &quiet()).unwrap();
    assert!(again.units.iter().all(|u| unit(u).contains("@lsp.counts")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_the_texts_kept_a_unit_s_text_is_made_when_asked_the_same_as_its_file() {
    let dir = scratch("texts");
    let kept = options(&dir);
    let with_files = run(&kept, &quiet()).unwrap();
    let mut o = kept.clone();
    o.gen_dir = dir.join("gen-texts");
    o.keep_text = false;
    let (out, session) = run_with(&o, &quiet()).unwrap();
    assert_eq!(out.how, How::Lifted);
    assert_eq!(out.key, with_files.key, "the same lift");
    assert!(out.units.iter().all(Listed::is_pending), "listed by their keys, no texts made");
    let ll = |d: &Path| -> usize {
        std::fs::read_dir(d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".ll")).count()
    };
    assert_eq!(ll(&o.gen_dir), 0, "no unit files");
    // (made from the lift's session, and from one worked out again: each the text the kept lift wrote)
    for texts in [Texts::new(o.clone(), session), Texts::new(o.clone(), None)] {
        for u in &with_files.units {
            let file = std::fs::read_to_string(kept.gen_dir.join(format!("{}.ll", u.name))).unwrap();
            assert_eq!(texts.text(&format!("{}.ll", u.name)).unwrap(), file);
        }
        texts.finish(true).unwrap();
    }
    assert!(texts_not_of_this_lift(&o));
    // (the list now holds each unit's content key, as the kept lift's does; the next lift is unchanged, makes nothing)
    let list = units::parse_list(&std::fs::read_to_string(o.gen_dir.join(UNITS_FILE)).unwrap());
    let kept_list = units::parse_list(&std::fs::read_to_string(kept.gen_dir.join(UNITS_FILE)).unwrap());
    assert_eq!(list, kept_list);
    let again = run(&o, &quiet()).unwrap();
    assert_eq!(again.how, How::Unchanged);
    // (a lift with the texts kept again writes them)
    o.keep_text = true;
    let back = run(&o, &quiet()).unwrap();
    assert_eq!((back.how, back.units_lifted), (How::Lifted, 2));
    assert_eq!(ll(&o.gen_dir), 2);
}

/// Whether asking for a text of a lift gen/ no longer holds is refused.
fn texts_not_of_this_lift(o: &LiftOptions) -> bool {
    let mut other = o.clone();
    other.codegen.callee_saved = !other.codegen.callee_saved;
    Texts::new(other, None).text(&format!("lifted_{F0:08x}.ll")).is_err()
}

#[test]
fn the_store_learns_the_text_keys_made_in_different_work_folders() {
    let dir = scratch("store-texts");
    let _gone = Gone(dir.clone());
    let mut o = options(&dir);
    o.store = Some(dir.join("store"));
    o.keep_text = false;
    let (first, session) = run_with(&o, &quiet()).unwrap();
    assert_eq!(first.units.len(), 2);
    assert!(first.units.iter().all(Listed::is_pending));
    let a = Texts::new(o.clone(), session);
    // Both folders started with the same pending list. Neither may replace what the other learned.
    o.gen_dir = dir.join("second");
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Restored);
    let b = Texts::new(o.clone(), None);
    let x = a.text(&format!("{}.ll", first.units[0].name)).unwrap();
    let y = b.text(&format!("{}.ll", first.units[1].name)).unwrap();
    // A failed build never fills the shared list.
    let mut failed = o.clone();
    failed.gen_dir = dir.join("failed");
    assert_eq!(run(&failed, &quiet()).unwrap().how, How::Restored);
    let bad = Texts::new(failed, None);
    bad.text(&format!("{}.ll", first.units[0].name)).unwrap();
    bad.finish(false).unwrap();
    let local = units::parse_list(&std::fs::read_to_string(bad.o.gen_dir.join(UNITS_FILE)).unwrap());
    assert_eq!(local[&first.units[0].name].content, build_base::key::sha1_hex(x.as_bytes()));
    assert!(local[&first.units[1].name].is_pending());
    o.gen_dir = dir.join("after-failure");
    assert!(run(&o, &quiet()).unwrap().units.iter().all(Listed::is_pending));
    o.gen_dir = dir.join("second");
    a.finish(true).unwrap();
    let list = units::parse_list(&std::fs::read_to_string(o.gen_dir.join(UNITS_FILE)).unwrap());
    assert!(list.values().all(Listed::is_pending), "an earlier hard link is unchanged");
    b.finish(true).unwrap();
    o.gen_dir = dir.join("third");
    let next = run(&o, &quiet()).unwrap();
    assert_eq!(next.how, How::Restored);
    for (unit, text) in first.units.iter().zip([x, y]) {
        let u = next.units.iter().find(|u| u.name == unit.name).unwrap();
        assert_eq!(u.content, build_base::key::sha1_hex(text.as_bytes()));
        assert_eq!(u.bytes, text.len() as u64);
    }
}

#[test]
fn the_store_gives_a_lift_to_another_folder() {
    let dir = scratch("store");
    let mut o = options(&dir);
    o.store = Some(dir.join("store"));
    let first = run(&o, &quiet()).unwrap();
    o.gen_dir = dir.join("gen2");
    let second = run(&o, &quiet()).unwrap();
    assert_eq!(second.how, How::Restored);
    assert_eq!(second.key, first.key);
    for u in &first.units {
        let a = std::fs::read(dir.join("gen").join(format!("{}.ll", u.name))).unwrap();
        assert_eq!(a, std::fs::read(o.gen_dir.join(format!("{}.ll", u.name))).unwrap());
    }
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Unchanged);
}

/// A scratch folder taken out when the test ends, passed or not.
struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A store that cannot keep a lift (here a file where its folder goes, which root cannot remove as a folder either; on
/// Windows, an antivirus holding a file) costs a later build a lift, never the lift that is done: it goes on, says so,
/// and no part of the save is taken for the lift.
#[test]
fn a_store_that_cannot_keep_the_lift_fails_no_lift() {
    let dir = scratch("store-refuses");
    let _gone = Gone(dir.clone());
    let mut o = options(&dir);
    let key = run(&o, &quiet()).unwrap().key;
    let store = dir.join("store");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join(&key), "not a folder").unwrap();
    o.store = Some(store.clone());
    for n in 2..4 {
        o.gen_dir = dir.join(format!("gen{n}"));
        let (done, log) = logged(&o);
        assert_eq!(done.how, How::Lifted, "lift {n}");
        assert!(o.gen_dir.join(KEY_FILE).is_file(), "lift {n}: its key written");
        assert!(log.contains("lift: not kept in the store for other work folders: "), "lift {n}: {log}");
    }
    assert!(store.join(&key).is_file(), "nothing of the save left in its place");
}

/// A store that cannot be used (a file where its folder goes), or whose lift cannot be taken whole (a file in gen/
/// where one of its folders goes), costs the build a lift, never the build: it lifts, says why, and what a restore
/// that stopped part way placed is not taken for the lift.
#[test]
fn a_store_that_cannot_be_used_or_restored_from_fails_no_lift() {
    let dir = scratch("store-unusable");
    let _gone = Gone(dir.clone());
    let mut o = options(&dir);
    std::fs::write(dir.join("store-file"), "not a folder").unwrap();
    o.store = Some(dir.join("store-file"));
    let (done, log) = logged(&o);
    assert_eq!(done.how, How::Lifted);
    assert!(log.contains("lift: the store of lifts not used: "), "{log}");
    assert!(o.gen_dir.join(KEY_FILE).is_file(), "its key written");
    // (a store holding this lift, one more file in it under a folder; gen2 has a file where that folder goes: the
    // restore stops after it took the key out and placed some of the lift's files)
    let store = dir.join("store");
    o.store = Some(store.clone());
    o.force = true;
    let whole = run(&o, &quiet()).unwrap();
    o.force = false;
    std::fs::create_dir_all(store.join(&whole.key).join("zz")).unwrap();
    std::fs::write(store.join(&whole.key).join("zz").join("f"), "x").unwrap();
    o.gen_dir = dir.join("gen2");
    std::fs::create_dir_all(&o.gen_dir).unwrap();
    std::fs::write(o.gen_dir.join("zz"), "a file").unwrap();
    let (done, log) = logged(&o);
    assert_eq!(done.how, How::Lifted);
    assert!(log.contains("lift: not taken from the store: "), "{log}");
    for u in &whole.units {
        let name = format!("{}.ll", u.name);
        assert_eq!(std::fs::read(dir.join("gen").join(&name)).unwrap(), std::fs::read(o.gen_dir.join(&name)).unwrap());
    }
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Unchanged);
}

#[test]
fn a_site_table_with_no_sites_lifts_the_same_files() {
    // (parity gate 1's game-free half, docs/dev/reference/parity-gates.md: the files written with a site table present
    // and empty are byte for byte the files written with none, the key's file aside, and no function is edited)
    let dir = scratch("gate1");
    let bare = options(&dir.join("bare"));
    run(&bare, &quiet()).unwrap();
    let mut empty = options(&dir.join("empty"));
    let t = dir.join("tables");
    std::fs::create_dir_all(t.join("sites")).unwrap();
    std::fs::write(t.join("sites").join("sites.toml"), "format = 1\n").unwrap();
    empty.tables = Some(t);
    let out = run(&empty, &quiet()).unwrap();
    assert_eq!(out.edited, 0);
    let files = |dir: &Path| -> BTreeMap<String, Vec<u8>> {
        let mut all = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    let rel = p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                    if rel != KEY_FILE {
                        all.insert(rel, std::fs::read(&p).unwrap());
                    }
                }
            }
        }
        all
    };
    let (a, b) = (files(&bare.gen_dir), files(&empty.gen_dir));
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>(), "other files");
    for (name, bytes) in &a {
        assert!(&b[name] == bytes, "{name} differs with an empty site table");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setjmp_owner_with_more_calls_than_a_slot_holds_stops_the_lift() {
    let dir = scratch("setjmp5");
    let o = options(&dir);
    let image = image::Image::load(&o.image).unwrap();
    let mut plan = discover(&o, &image).unwrap();
    // (four: each a return address of the slot)
    let four: Vec<u64> = (0..4).map(|i| F1 + 4 * i).collect();
    plan.setjmp_owners.insert(F1, four.clone());
    check_setjmp_owners(&plan).unwrap();
    let f = Program::new(&image, &plan, &::edits::Edits::new()).lift(F0).unwrap().body;
    assert!(
        f.to_string().contains(&format!("with setjmp ({:x}, {:x}, {:x}, {:x})", four[0], four[1], four[2], four[3]))
    );
    // (a synthetic owner of five: refused, by its name, not cut to four)
    plan.setjmp_owners.insert(F1, (0..5).map(|i| F1 + 4 * i).collect());
    let e = check_setjmp_owners(&plan).unwrap_err().to_string();
    assert!(e.contains(&format!("f_{F1:08x}")) && e.contains("5 setjmp calls"), "{e}");
    let lifted = Program::new(&image, &plan, &::edits::Edits::new()).lift(F0);
    assert_eq!(lifted.err(), Some(Skip::SetjmpReturns { owner: F1, count: 5 }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_call_of_a_setjmp_owner_takes_a_host_setjmp() {
    let dir = scratch("setjmp");
    let o = options(&dir);
    let image = image::Image::load(&o.image).unwrap();
    let mut plan = discover(&o, &image).unwrap();
    plan.setjmp_owners.insert(F1, vec![F1 + 8]);
    let f = Program::new(&image, &plan, &::edits::Edits::new()).lift(F0).unwrap().body;
    assert!(f.to_string().contains(&format!("with setjmp ({:x}, 0, 0, 0)", F1 + 8)), "{f}");
    let mut m = llvm::Module::new(llvm::Options::default());
    m.add(&f, llvm::Runs::default());
    let text = m.finish();
    assert!(text.contains("call i32 @recomp_sj_setjmp(ptr") && text.contains("returns_twice"), "{text}");
    // (the host keeps the context's address, to find its slots by: not `nocapture`)
    assert!(text.contains("declare ptr @recomp_sj_push(ptr, i64, i64, i64, i64)"), "{text}");
    if let Some(cc) = clang() {
        let path = dir.join("setjmp.ll");
        std::fs::write(&path, text).unwrap();
        compiles(&cc, &path, &dir);
    }
}

#[test]
fn a_host_store_on_the_gpu_bitmap_marks_when_either_of_its_pages_is_the_gpu_s() {
    // (A64_MARK as the lifted code marks: a store from a page the GPU does not map into one it does marks both, and one
    // from a page it maps into one it does not, each with its group's summary)
    let Some(cc) = clang() else { return };
    let d = scratch("mark-bitmap");
    let rt = d.join("rt");
    std::fs::create_dir_all(&rt).unwrap();
    let config = files::RUNTIME.iter().find(|(n, _)| *n == "a64_config.h").unwrap().1;
    std::fs::write(rt.join("a64_config.h"), config.replace("0x8000000ULL", "0x1000ULL")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rt/a64.h"), rt.join("a64.h")).unwrap();
    let c = d.join("m.c");
    std::fs::write(
        &c,
        "#include \"a64.h\"\n#include <stdint.h>\n#include <string.h>\nuint8_t a64_dirty[A64_DIRTY_BYTES];\n\
         uint8_t a64_gpu_pages[A64_DIRTY_PAGES / 8];\n\
         int main(void) {\n    a64_gpu_pages[0] = 2; /* page 1 the GPU's, page 0 not */\n\
             A64_MARK(0x0f00, 0x200); /* from page 0 into page 1 */\n\
             A64_MARK(0x2f00, 0x200); /* pages 2 and 3, neither the GPU's */\n\
             int ok = a64_dirty[0] && a64_dirty[1] && !a64_dirty[2] && !a64_dirty[3];\n\
             ok = ok && a64_dirty[A64_DIRTY_PAGES] && !a64_dirty[A64_DIRTY_PAGES + 1]; /* group 0's summary alone */\n\
             memset(a64_dirty, 0, sizeof a64_dirty); /* each store across groups on a clean table */\n\
             a64_gpu_pages[0x20] = 1; /* page 0x100, group 1's first */\n\
             A64_MARK(0xfff00, 0x200); /* page 0xff (group 0) into 0x100 (group 1): its last page alone the GPU's */\n\
             ok = ok && a64_dirty[0xff] && a64_dirty[0x100] && a64_dirty[A64_DIRTY_PAGES] && a64_dirty[A64_DIRTY_PAGES + 1];\n\
             memset(a64_dirty, 0, sizeof a64_dirty);\n\
             a64_gpu_pages[0x20] = 0;\n\
             a64_gpu_pages[0x3f] = 0x80; /* page 0x1ff (group 1's last) the GPU's, page 0x200 (group 2's first) not */\n\
             A64_MARK(0x1fff00, 0x200); /* from page 0x1ff into 0x200: its first page alone the GPU's */\n\
             ok = ok && a64_dirty[0x1ff] && a64_dirty[0x200] && a64_dirty[A64_DIRTY_PAGES + 1] && a64_dirty[A64_DIRTY_PAGES + 2];\n\
             return !ok;\n}\n",
    )
    .unwrap();
    let exe = d.join("m");
    let r = Command::new(&cc).args(["-O1", "-mcx16", "-I"]).arg(&rt).arg(&c).arg("-o").arg(&exe).output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(
        Command::new(&exe).status().unwrap().success(),
        "both pages marked, and only those, with their groups' summary"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_mods_own_sites_are_placed_keyed_and_listed() {
    let dir = scratch("mod-sites");
    let mut o = options(&dir);
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Lifted);
    assert!(!o.gen_dir.join("mod_sites.txt").exists(), "no mods' sites: no list");
    let table = |sig: &str| {
        format!(
            "format = 1\n[[site]]\nname = \"call\"\ndoc = \"f1 is called\"\nat = \"entry\"\nshape = \"event\"\n\
             thread = \"worker\"\nsignature = \"{sig}\"\nargs = [\"x0:ptr:obj\"]\n"
        )
    };
    let m =
        |id: &str, sig: &str| sites::modsites::ModTable { id: id.into(), hash: "sha256:00".into(), text: table(sig) };
    // (one found once in f1, one found nowhere: the second is listed with why, and changes nothing)
    o.mod_sites = vec![m("a/b", "91000400 94000003"), m("c/d", "91000800")];
    let placed = run(&o, &quiet()).unwrap();
    assert_eq!((placed.how, placed.edited), (How::Lifted, 1));
    let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F1:08x}.ll"))).unwrap();
    assert!(unit.contains("@hos_site_on_modsite_s0") && unit.contains("hos_site_fn_modsite_s0"), "{unit}");
    let list = std::fs::read_to_string(o.gen_dir.join("mod_sites.txt")).unwrap();
    let lines: Vec<&str> = list.lines().collect();
    assert_eq!(lines[1], "a/b\tsha256:00\tcall\t0\tworker\tevent\tentry\t0\t-\tx0:ptr:obj\t-\t", "{list}");
    assert!(lines[2].starts_with("c/d\tsha256:00\tcall\t-\t") && lines[2].ends_with("not found in this game's code"));
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Unchanged, "the same mods: the same key");
    // (the list taken away: the lift's key holds it, so the hook goes and so does the list)
    o.mod_sites.clear();
    let plain = run(&o, &quiet()).unwrap();
    assert_eq!((plain.how, plain.edited), (How::Lifted, 0));
    assert!(!o.gen_dir.join("mod_sites.txt").exists());
}

#[test]
fn a_function_a_switch_changes_is_lifted_for_each_state_and_tests_the_switch() {
    let dir = scratch("switches");
    let mut o = options(&dir);
    // (a mod's patch, built in as with its switch on: f0's `bl X` (X a ret no one else calls) made a nop)
    let x = BASE + 0x40;
    let mut mem = std::fs::read(o.image.join("image.bin")).unwrap();
    put(&mut mem, x, &0xd65f_03c0u32.to_le_bytes());
    put(&mut mem, F0 + 4, &0xd503_201fu32.to_le_bytes());
    std::fs::write(o.image.join("image.bin"), &mem).unwrap();
    let bl_x = 0x9400_0000u32 | ((x - (F0 + 4)) / 4) as u32;
    let mut table = String::from("# test\nswitch\t0\ta/mod\n");
    for (i, (game, nop)) in bl_x.to_le_bytes().into_iter().zip(0xd503_201fu32.to_le_bytes()).enumerate() {
        let off = F0 + 4 - BASE + i as u64;
        table.push_str(&format!("write\t{off:x}\t{game:02x}\tgame\nwrite\t{off:x}\t{nop:02x}\t0\n"));
    }
    o.switches = switches::Switches::parse(&table).unwrap();
    assert_eq!(o.switches.mods.len(), 1);
    assert_eq!(o.switches.places.len(), 4);
    let out = run(&o, &quiet()).unwrap();
    assert_eq!(out.functions, 3, "X, which the game's own word calls, is a function");
    let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
    let version = mir::version_symbol(F0, 0);
    assert!(unit.contains(&format!("define void @{version}(")), "{unit}");
    assert!(unit.contains(&format!("musttail call void @{version}(ptr %c)")), "{unit}");
    assert!(unit.contains("@hos_patch_on = external global [0 x i8]"), "{unit}");
    let (own, other) = unit.split_at(unit.find(&format!("define void @{version}(")).unwrap());
    let call_x = format!("call void @f_{x:08x}(ptr %c)");
    assert!(other.contains(&call_x), "the version calls X: {other}");
    assert!(!own.contains(&call_x), "the function as built (switch on) does not: {own}");
    if let Some(cc) = clang() {
        for u in &out.units {
            compiles(&cc, &o.gen_dir.join(format!("{}.ll", u.name)), &o.gen_dir.join("rt"));
        }
    }

    // (the switches are in the lift's key; which is on is not: the table names no state)
    let key = out.key.clone();
    o.switches = switches::Switches::default();
    let none = run(&o, &quiet()).unwrap();
    assert_ne!(none.key, key);
    assert_eq!(none.functions, 2);
    let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
    assert!(!unit.contains("hos_patch_on") && !unit.contains("__s0"), "{unit}");
}

#[test]
fn a_function_a_switch_changes_keeps_the_counts_of_a_profile_of_the_game_s_own_code() {
    // (as above: f0's `bl X` made a nop by a mod's switch, built in on)
    let dir = scratch("switch-profile");
    let mut o = options(&dir);
    let x = BASE + 0x40;
    let mut mem = std::fs::read(o.image.join("image.bin")).unwrap();
    put(&mut mem, x, &0xd65f_03c0u32.to_le_bytes());
    put(&mut mem, F0 + 4, &0xd503_201fu32.to_le_bytes());
    std::fs::write(o.image.join("image.bin"), &mem).unwrap();
    let bl_x = 0x9400_0000u32 | ((x - (F0 + 4)) / 4) as u32;
    let mut table = String::from("# test\nswitch\t0\ta/mod\n");
    for (i, (game, nop)) in bl_x.to_le_bytes().into_iter().zip(0xd503_201fu32.to_le_bytes()).enumerate() {
        let off = F0 + 4 - BASE + i as u64;
        table.push_str(&format!("write\t{off:x}\t{game:02x}\tgame\nwrite\t{off:x}\t{nop:02x}\t0\n"));
    }
    o.switches = switches::Switches::parse(&table).unwrap();
    // (a profile recorded without the mod: f0 hashed by the game's own words, the bl there)
    let image = image::Image::load(&o.image).unwrap();
    let (plan, switched) = discover_switched(&o, &image, &quiet()).unwrap();
    assert!(switched.contains_key(&F0));
    let game = switches::game_view(&image, &o.switches);
    let pcs: Vec<u64> = plan.functions[&F0].pcs().collect();
    let own = profile::code_hash(pcs.iter().map(|&pc| game.insn(pc).unwrap_or(0)));
    let built = profile::code_hash(pcs.iter().map(|&pc| image.insn(pc).unwrap_or(0)));
    assert_ne!(own, built, "the switch changes f0's words");
    let p = dir.join("guest.profile");
    std::fs::write(&p, format!("longshot-guest-profile 1 build x\nf {F0:x} {own:x} 4242\nb {F0:x} 4242\n")).unwrap();
    o.profiling = Profiling::Use { path: p, share: 1.0, max: 10 };
    run(&o, &quiet()).unwrap();
    let name = std::fs::read_dir(&o.gen_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.ends_with(&format!("{F0:08x}.ll")))
        .expect("f0's unit");
    assert!(name.starts_with("lifted_hot_"), "f0 is hot by the profile's counts: {name}");
    let unit = std::fs::read_to_string(o.gen_dir.join(&name)).unwrap();
    // (each definition's `!prof` node, as the module writes them at its end: the counts a function's entry carries)
    let entry_count = |symbol: &str| -> Option<&str> {
        let line = unit[unit.find(&format!("define void @{symbol}("))?..].lines().next()?;
        let node = line.split("!prof ").nth(1)?.split_whitespace().next()?;
        unit.lines().find(|l| l.starts_with(&format!("{node} = ")))
    };
    let version = mir::version_symbol(F0, 0);
    let counts = "function_entry_count\", i64 4242";
    assert!(
        entry_count(&format!("f_{F0:08x}")).is_some_and(|n| n.contains(counts)),
        "the function keeps its counts: {unit}"
    );
    assert!(
        entry_count(&version).is_some_and(|n| n.contains(counts)),
        "and its version, which runs switched off: {unit}"
    );
}

#[test]
fn a_stub_called_only_with_a_mods_module_is_not_cold_for_want_of_a_record() {
    // (f0: bl STUB; ret. The stub's slot holds f1; the profile was played where f0 called f1 past the stub)
    let (stub, slot) = (BASE + 0x40, BASE + 0x80);
    let unit_of_stub = |second_module: &str| {
        let dir = scratch(&format!("stub-profile-{second_module}"));
        let mut o = options(&dir);
        o.entries.insert(F1);
        let mut mem = std::fs::read(o.image.join("image.bin")).unwrap();
        mem.resize(0x2000, 0);
        for (pc, w) in [
            (F0, 0x9400_0000 | ((stub - F0) / 4) as u32),
            (F0 + 4, 0xd65f_03c0),
            (F1 + 4, 0xd65f_03c0),
            (stub, 0x9000_0010),      // adrp x16, the page
            (stub + 4, 0xf940_4211),  // ldr x17, [x16, #0x80]
            (stub + 8, 0x9102_0210),  // add x16, x16, #0x80
            (stub + 12, 0xd61f_0220), // br x17
            (slot, F1 as u32),
            (BASE + 0x1004, 0x200), // (the second module's MOD0)
            (BASE + 0x1204, 0x20),
        ] {
            put(&mut mem, pc, &w.to_le_bytes());
        }
        put(&mut mem, BASE + 0x1200, b"MOD0");
        std::fs::write(o.image.join("image.bin"), &mem).unwrap();
        let json = std::fs::read_to_string(o.image.join("image.json")).unwrap();
        let end = format!("\"end\": {}", BASE + 0x1000);
        assert!(json.contains(&end) && json.contains("}],\n            \"hooks\""), "{json}");
        let more = format!(
            "}}, {{\"name\": \"{second_module}\", \"base\": {0}, \"size\": 4096, \"build_id\": \"\", \"init\": 0, \
             \"segments\": [{{\"name\": \".text\", \"addr\": {0}, \"size\": 256}}]}}],\n            \"hooks\"",
            BASE + 0x1000
        );
        let json = json.replace(&end, &format!("\"end\": {}", BASE + 0x2000));
        std::fs::write(o.image.join("image.json"), json.replace("}],\n            \"hooks\"", &more)).unwrap();
        let image = image::Image::load(&o.image).unwrap();
        let plan = discover(&o, &image).unwrap();
        assert!(plan.plt.contains_key(&stub), "a stub of its own");
        let p = dir.join("guest.profile");
        let ran = |e: u64| {
            let hash = profile::code_hash(plan.functions[&e].pcs().map(|pc| image.insn(pc).unwrap_or(0)));
            format!("f {e:x} {hash:x} 4242\nb {e:x} 4242\n")
        };
        std::fs::write(&p, format!("longshot-guest-profile 1 build {BUILD}\n{}{}", ran(F0), ran(F1))).unwrap();
        o.profiling = Profiling::Use { path: p, share: 1.0, max: 10 };
        run(&o, &quiet()).unwrap();
        let unit = std::fs::read_dir(&o.gen_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .find(|n| n.ends_with(&format!("{stub:08x}.ll")))
            .expect("the stub's unit");
        let _ = std::fs::remove_dir_all(&dir);
        unit
    };
    assert!(unit_of_stub("subsdk0").starts_with("lifted_cold_"), "no one calls it: it never runs");
    assert_eq!(unit_of_stub("mod0.subsdk9"), format!("lifted_{stub:08x}.ll"), "f0 calls it");
}

#[test]
fn the_switch_table_is_read_as_the_lift_needs_it() {
    let t = "# x\nswitch\t0\ta\nswitch\t1\tb\nwrite\t10\taa\tgame\nwrite\t10\t01\t0\nwrite\t10\t02\t1\n\
             write\t20\t00\tgame\nwrite\t20\t05\talways\n";
    let s = switches::Switches::parse(t).unwrap();
    assert_eq!(s.mods.len(), 2);
    assert_eq!(
        s.places,
        [switches::Place { offset: 0x10, game: 0xaa, writers: vec![(0, 1), (1, 2)] }],
        "a byte built in for good is the image's"
    );
    assert_eq!(s.key_text(), "switches 2 10:aa,0=01,1=02");
    for bad in ["switch\t1\ta\n", "switch\t0\ta\nwrite\t10\t00\t1\n", "write\t10\t00\n", "nonsense\n"] {
        assert!(switches::Switches::parse(bad).is_err(), "{bad:?}");
    }
}

/// A word of the all-on image replaced by `game` when the switch is off.
fn switch_word(offset: u64, game: u32, on: u32) -> switches::Switches {
    let mut table = String::from("switch\t0\ta/mod\n");
    for (i, (a, b)) in game.to_le_bytes().into_iter().zip(on.to_le_bytes()).enumerate() {
        let off = offset + i as u64;
        table.push_str(&format!("write\t{off:x}\t{a:02x}\tgame\nwrite\t{off:x}\t{b:02x}\t0\n"));
    }
    switches::Switches::parse(&table).unwrap()
}

#[test]
fn a_call_still_missing_on_the_last_round_requires_a_build() {
    let dir = scratch("switch-rounds");
    let mut o = options(&dir);
    let mut image = image::Image::load(&o.image).unwrap();
    let chain = [F0, BASE + 0x40, BASE + 0x60, BASE + 0x80];
    let known = BASE + 0xf0;
    let mut table = String::from("switch\t0\tcall\nswitch\t1\tfirst\nswitch\t2\tlast\n");
    for pair in chain.windows(2) {
        let (pc, next) = (pair[0], pair[1]);
        let off = pc - BASE;
        // Switch 0 makes an ADD a BL. Either later writer sends the BL to the known entry.
        // Only switch 0 on by itself calls the next link, a combination the initial BL scan never sees.
        let dst = ((known - pc) / 4) as u8;
        for (i, byte) in [dst, 0, 0, 0x94, 0xc0, 0x03, 0x5f, 0xd6].into_iter().enumerate() {
            image.set_byte(pc + i as u64, byte);
        }
        let step = (next - pc) / 4;
        let top = off + 3;
        table.push_str(&format!(
            "write\t{off:x}\t{step:02x}\tgame\nwrite\t{off:x}\t{dst:02x}\t1\nwrite\t{off:x}\t{dst:02x}\t2\n\
            write\t{top:x}\t91\tgame\nwrite\t{top:x}\t94\t0\n"
        ));
    }
    for pc in [chain[3], known] {
        for (i, byte) in 0xd65f_03c0u32.to_le_bytes().into_iter().enumerate() {
            image.set_byte(pc + i as u64, byte);
        }
    }
    o.switches = switches::Switches::parse(&table).unwrap();
    let err = discover_switched(&o, &image, &quiet()).unwrap_err().to_string();
    assert!(err.contains("80000080") && ["first", "last", "call"].iter().all(|m| err.contains(m)), "{err}");
}

#[test]
fn a_switch_version_cannot_call_a_non_function() {
    let dir = scratch("switch-stray");
    let mut o = options(&dir);
    let image = image::Image::load(&o.image).unwrap();
    // With the patch off, BL into .rodata. No discovery round can supply that function, so the mod is built in.
    o.switches = switch_word(0x14, 0x9400_007b, image.word(F0 + 4).unwrap());
    let err = discover_switched(&o, &image, &quiet()).unwrap_err();
    assert_eq!(err.code(), "unsafe_patch_switch");
    // (the call is the game's own code's: built in either way, the mod keeps no call of its own there)
    assert!(matches!(&err, Error::PatchSwitch { no_code, .. } if no_code.is_empty()), "{err:?}");
    let err = err.to_string();
    assert!(err.contains("a/mod") && err.contains("80000200"), "{err}");

    // The same if the bad call is in the all-on image and the plain state is safe.
    let mut image = image;
    let plain = image.word(F0 + 4).unwrap();
    for (i, b) in 0x9400_007bu32.to_le_bytes().into_iter().enumerate() {
        image.set_byte(F0 + 4 + i as u64, b);
    }
    o.switches = switch_word(0x14, plain, 0x9400_007b);
    let err = discover_switched(&o, &image, &quiet()).unwrap_err();
    let Error::PatchSwitch { mods, no_code, .. } = &err else { panic!("{err}") };
    assert!(mods.contains("a/mod"), "{err}");
    // (built in on, f0 keeps the patch's call into .rodata; built in off, it is the game's own)
    let on = build_core::NoCode { entry: F0, target: BASE + 0x200, mods: BTreeMap::from([("a/mod".into(), true)]) };
    assert_eq!(no_code, &[on]);
}

#[test]
fn the_address_taken_only_with_a_switch_off_is_an_entry() {
    let dir = scratch("switch-adr");
    let mut o = options(&dir);
    let image = image::Image::load(&o.image).unwrap();
    let target = BASE + 0x44;
    // adr x0, #0x30 in place of the patched add at BASE + 0x14
    o.switches = switch_word(0x14, 0x1000_0180, image.word(F0 + 4).unwrap());
    let (plan, _) = discover_switched(&o, &image, &quiet()).unwrap();
    assert!(plan.functions.contains_key(&target), "an indirect call can reach the game's ADR target");
}

#[test]
fn two_switches_writing_a_data_table_version_its_reader() {
    let dir = scratch("switch-table");
    let mut o = options(&dir);
    let mut image = image::Image::load(&o.image).unwrap();
    let entry = BASE + 0x50;
    // cmp w0,#0; b.hi default; adrp/add x1,table; ldrb w2,[x1,w0,uxtw];
    // adr x3,cases; add x3,x3,x2,lsl #2; br x3. Four cases, all RET.
    for (i, w) in [
        0x7100_001fu32,
        0x5400_0148,
        0x9000_0001,
        0x910a_0021,
        0x3860_4822,
        0x1000_0063,
        0x8b02_0863,
        0xd61f_0060,
        0xd65f_03c0,
        0xd65f_03c0,
        0xd65f_03c0,
        0xd65f_03c0,
    ]
    .into_iter()
    .enumerate()
    {
        for (j, b) in w.to_le_bytes().into_iter().enumerate() {
            image.set_byte(entry + (4 * i + j) as u64, b);
        }
    }
    image.set_byte(BASE + 0x280, 2);
    let mut d = cfg::Discovery::new(
        &image,
        cfg::Inputs { entries: BTreeSet::from([entry]), eh_starts: vec![entry, entry + 0x30], ..Default::default() },
    );
    d.run();
    let plan = d.plan(&o.image);
    let br = entry + 0x1c;
    let cases = entry + 0x20;
    assert_eq!(plan.jump_tables[&br], [cases + 8]);
    o.switches = switches::Switches::parse(
        "switch\t0\tfirst\nswitch\t1\tlast\nswitch\t2\tunrelated\nwrite\t280\t00\tgame\n\
         write\t280\t01\t0\nwrite\t280\t02\t1\nwrite\t281\t00\tgame\nwrite\t281\t09\t2\n",
    )
    .unwrap();
    let planned = switches::plan(&image, &plan, &[entry, entry + 0x30], &o.switches).unwrap();
    let reader = planned.functions.get(&entry).expect("a switch writes the BR's table");
    assert_eq!(reader.switches, [0, 1]);
    assert_eq!(reader.states(), [0, 1, 2]);
    for (v, target) in reader.versions.iter().zip([cases, cases + 4, cases + 8]) {
        assert_eq!(v.jump_tables[&br], [target]);
        assert!(v.function.contains(target));
    }
}

#[test]
fn a_lift_off_the_runtime_s_fixed_abi_is_refused() {
    // (a game module's IR has builder/rt/a64_config.h's choices: polls off would not load into the runtime)
    let dir = scratch("abi");
    let mut o = options(&dir);
    o.codegen.polls = false;
    let e = run(&o, &quiet()).unwrap_err().to_string();
    assert!(e.contains("polls differ from the runtime's fixed lift ABI"), "{e}");
    assert!(!o.gen_dir.join("table.c").exists(), "nothing written");
    o.codegen.polls = true;
    o.codegen.ctx_bias = 0;
    let e = run(&o, &quiet()).unwrap_err().to_string();
    assert!(e.contains("the context pointer's bias differ"), "{e}");
    assert!(!o.gen_dir.join("table.c").exists(), "nothing written");
    // (the frozen header is written as builder/rt holds it)
    o.codegen.ctx_bias = llvm::abi::CTX_BIAS;
    run(&o, &quiet()).unwrap();
    let written = std::fs::read_to_string(o.gen_dir.join("rt/a64_config.h")).unwrap();
    assert_eq!(written, include_str!("../../../../rt/a64_config.h"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_far_host_function_is_cached_through_a_module_thunk_and_the_callee_is_the_module_s() {
    // (a64_rt.c with every host function taken as far, as the runtime's host calls are from a game module: a cached
    // BLR keeps a thunk of the module's, which tail-calls the host function; and the replace sites' callee is read and
    // put back through the module's get and set)
    let Some(cc) = clang() else { return };
    let d = scratch("far");
    let rt = d.join("rt");
    std::fs::create_dir_all(&rt).unwrap();
    for (n, t) in files::RUNTIME {
        std::fs::write(rt.join(n), t).unwrap();
    }
    let c = d.join("far.c");
    std::fs::write(
        &c,
        "#include \"a64.h\"\n#include <stdio.h>\n\
         static void lifted(A64CtxBiased *A64_NOESC c) { a64_ctx_unbias(c)->x[0] = 1; }\n\
         static int host_runs;\n\
         static void host(A64CtxBiased *A64_NOESC c) { host_runs++; a64_ctx_unbias(c)->x[0] = 42; }\n\
         const uint32_t a64_fn_count = 1;\nconst uint32_t a64_fn_addr[] = {0x1000};\nconst A64Fn a64_fn_ptr[] = {lifted};\n\
         const uint32_t a64_ph_bucket_shift = 0;\nconst uint32_t a64_ph_num_slots = 0;\nconst uint8_t a64_ph_pilots[] = {0};\n\
         const uint32_t a64_ph_addr[] = {0};\nconst A64Fn a64_ph_ptr[] = {0};\n\
         A64Fn a64_lookup_host(uint64_t addr) { return addr == 0x6000000 ? host : NULL; }\n\
         int main(void) {\n\
             static Ctx c;\n    uint64_t site[2] = {0, 0};\n\
             a64_icall_site(a64_ctx_bias(&c), 0x6000000, site);\n    if (c.x[0] != 42 || !site[0]) return 1;\n\
             const A64Fn t = a64_lookup(0x6000000);\n    if (!t || t == host || a64_far_count() != 1) return 2;\n\
             c.x[0] = 0;\n    a64_icall_site(a64_ctx_bias(&c), 0x6000000, site);\n    if (c.x[0] != 42 || host_runs != 2) return 3;\n\
             a64_icall_site(a64_ctx_bias(&c), 0x1000, site);\n    if (c.x[0] != 1 || a64_far_count() != 1) return 4;\n\
             a64_site_callee_set(0x80001234);\n    if (a64_site_callee_get() != 0x80001234) return 5;\n\
             return 0;\n}\n",
    )
    .unwrap();
    let exe = d.join("far");
    let r = Command::new(&cc)
        .args(["-O1", "-mcx16", "-DA64_TEST_ALL_FAR", "-I"])
        .arg(&rt)
        .arg(&c)
        .arg(rt.join("a64_rt.c"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let ran = Command::new(&exe).status().unwrap();
    assert!(ran.success(), "far.c failed its check {:?}", ran.code());
    let _ = std::fs::remove_dir_all(&d);
}

/// A bitmap byte's value (`v`, in a flattened body's `lines`): through bit tests to branches alone, each to a block of page
/// marks that joins the branch's other edge, whose phis take the same value from both: it decides whether a write marks,
/// never what the function returns or stores.
fn gpu_page_test(lines: &[String], v: &str, what: &str) {
    let block_of = |at: usize| lines[..at].iter().rev().find_map(|l| l.strip_suffix(':')).unwrap_or("");
    let words = |l: &str| l.split([' ', ',']).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    // (a pointer into the dirty-page table, @a64_dirty: a getelementptr chain whose base is the table, the summary's
    // bytes included)
    let into_dirty = |p: &str| {
        let mut p = p.to_string();
        for _ in 0..lines.len() {
            let Some(def) = lines.iter().find_map(|l| l.strip_prefix(&format!("{p} = getelementptr "))) else {
                return false;
            };
            let base = def.split_once(", ptr ").map_or("", |(_, b)| b);
            if base.starts_with("@a64_dirty,") {
                return true;
            }
            match base.split_once(',') {
                Some((b, _)) if b.starts_with('%') => p = b.to_string(),
                _ => return false,
            }
        }
        false
    };
    let (mut todo, mut branches) = (vec![v.to_string()], 0);
    while let Some(x) = todo.pop() {
        for (at, l) in lines.iter().enumerate() {
            let w = words(l);
            if !w.iter().skip(1).any(|o| *o == x) || w.first() == Some(&x) {
                continue;
            }
            match w.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                [r, "=", op, ..] if ["zext", "trunc", "lshr", "and", "or", "icmp"].contains(&op) => todo.push(r.into()),
                ["br", "i1", _, "label", a, "label", b] => {
                    branches += 1;
                    let head = |t: &str| format!("{}:", t.trim_start_matches('%'));
                    let body = |t: &str| -> Vec<&str> {
                        let at = lines.iter().position(|l| *l == head(t));
                        let at = at.unwrap_or_else(|| panic!("{what}: no block {t}"));
                        lines[at + 1..]
                            .iter()
                            .map(String::as_str)
                            .take_while(|l| !l.ends_with(':'))
                            .filter(|l| !l.is_empty())
                            .collect()
                    };
                    let marks_then = |m: &str, join: &str| {
                        let b = body(m);
                        b.split_last().is_some_and(|(end, rest)| {
                            fn store_to(l: &str) -> Option<&str> {
                                l.strip_prefix("store atomic i8 1, ptr ").and_then(|r| r.split_whitespace().next())
                            }
                            *end == format!("br label {join}")
                                && rest.iter().any(|l| store_to(l).is_some())
                                && rest.iter().all(|l| {
                                    store_to(l).is_some_and(into_dirty)
                                        || l.split_whitespace().nth(2).is_some_and(|op| {
                                            ["getelementptr", "lshr", "and", "add", "or", "trunc", "zext"].contains(&op)
                                        })
                                })
                        })
                    };
                    let (marks, join) = if marks_then(b, a) { (b, a) } else { (a, b) };
                    assert!(marks_then(marks, join), "{what}: the bitmap's branch {l} to no block of marks only");
                    // (the join's phis: the same value from the marks' block as from the branch's own)
                    let (from, m) = (format!("%{}", block_of(at)), marks.to_string());
                    for phi in body(join).iter().filter(|l| l.contains(" = phi ")) {
                        let of = |b: &str| {
                            phi.split('[').skip(1).find_map(|e| {
                                let (val, blk) = e.trim_end_matches([']', ',', ' ']).split_once(", ")?;
                                (blk.trim() == b).then(|| val.trim().to_string())
                            })
                        };
                        assert!(
                            of(&m).is_some() && of(&m) == of(&from),
                            "{what}: {phi} tells the marks' edge from {from}'s"
                        );
                    }
                }
                _ => panic!("{what}: the bitmap's byte {v} reaches {l}"),
            }
        }
    }
    // (and it decides a branch: a load of it that nothing reads is no mark's test)
    assert!(branches > 0, "{what}: the bitmap's byte {v} decides no branch");
}

#[test]
fn gpu_page_test_takes_a_mark_and_refuses_a_chosen_value() {
    let ir = |join: &str| -> Vec<String> {
        format!(
            "26:\n%p = getelementptr inbounds nuw i8, ptr @a64_gpu_pages, i64 %i\n%b = load atomic i8, ptr %p monotonic, align 1\n\
             %z = zext i8 %b to i32\n%t = and i32 %z, 1\n%c = icmp eq i32 %t, 0\nbr i1 %c, label %58, label %49\n49:\n\
             %d = getelementptr inbounds nuw i8, ptr @a64_dirty, i64 %i\nstore atomic i8 1, ptr %d release, align 1\n\
             br label %58\n\n58:\n{join}\nret i64 %r"
        )
        .lines()
        .map(String::from)
        .collect()
    };
    gpu_page_test(&ir("%r = phi i64 [ 1, %10 ], [ 0, %49 ], [ 0, %26 ]"), "%b", "same value");
    // (the broken variants: a value chosen by the bitmap, and the byte returned)
    let chosen = std::panic::catch_unwind(|| gpu_page_test(&ir("%r = phi i64 [ 1, %49 ], [ 0, %26 ]"), "%b", "chosen"));
    assert!(chosen.is_err(), "a phi that tells the marks' edge from the branch's passed");
    let returned = std::panic::catch_unwind(|| gpu_page_test(&ir("%r = zext i8 %b to i64"), "%b", "returned"));
    assert!(returned.is_err(), "the bitmap's byte returned passed");
    let unused =
        std::panic::catch_unwind(|| gpu_page_test(&ir("%r = phi i64 [ 0, %49 ], [ 0, %26 ]"), "%unread", "unused"));
    assert!(unused.is_err(), "a bitmap byte that decides no branch passed");
    // (and a store the bitmap decides into guest memory, not the dirty-page table)
    let guest: Vec<String> = ir("%r = phi i64 [ 0, %49 ], [ 0, %26 ]")
        .into_iter()
        .map(|l| l.replace("ptr @a64_dirty, i64 %i", "ptr %guest, i64 %i"))
        .collect();
    let to_guest = std::panic::catch_unwind(|| gpu_page_test(&guest, "%b", "to guest memory"));
    assert!(to_guest.is_err(), "a store into guest memory the bitmap decides passed");
}

#[test]
fn the_exclusive_monitor_reads_and_writes_guest_memory_sequentially_consistent() {
    // (#1507: LDXR, LDAXR, STXR, STLXR and the pairs lower to the runtime's recomp_ldxr, recomp_stxr, recomp_ldxp and
    // recomp_stxp whatever their acquire and release bits, so their ordering is these functions' own (sem's
    // each_memory_ordering_class_lowers_with_its_ordering pins the calls). Built at -O2 as the game builds the runtime,
    // on its own and as a game module's (build-compile's MODULE_C_FLAGS), each is checked at each size it takes: a
    // wrapper per size calls it with the size a constant, flattened (every call inlined, so a call left is one out of
    // reach), its body that size's path alone. Its atomic loads and compare-exchanges are its accesses at that size's
    // widths, all seq_cst; its only other atomics are the page marks, release stores of one byte into the dirty-page
    // table, which each store makes, every path to one through a compare-exchange)
    let Some(cc) = clang() else { return };
    // (a line as LLVM reads it, for its ordering: comments, attached metadata (alias scopes and the like), `volatile`
    // and `weak` dropped: a weak compare-exchange may fail spuriously, as STXR may)
    // (where a pointer of a body's lines points into rt/a64.h's dirty-page table, @a64_dirty: None, not into it; Ok((false,
    // page)) the mark of page index `page` (A64_DIRTY_AT: `and (lshr <address>, 12), <pages - 1>`); Ok((true, page)) the
    // summary byte of that page's group, past the marks (A64_DIRTY_SUM: the marks' size plus `lshr <page>, 8`); Err, into
    // it at an offset these checks do not read. The offset is read as the sum of its terms, however LLVM writes the
    // additions: a getelementptr chain, a constant getelementptr as the base, an array type's leading 0, `add` or `or
    // disjoint` (Clang 18 and Clang 23 differ in each); no flag is asked for)
    fn dirty_target(lines: &[String], p: &str) -> Option<Result<(bool, String), String>> {
        let def = |n: &str| lines.iter().find_map(|l| l.strip_prefix(n).and_then(|r| r.strip_prefix(" = ")));
        // (a getelementptr's base and its byte offsets' terms, from what follows `getelementptr`)
        fn gep(g: &str) -> Option<(String, Vec<String>)> {
            let mut g = g.trim_start();
            while let Some(r) = ["inbounds ", "nuw ", "nusw "].iter().find_map(|f| g.strip_prefix(f)) {
                g = r.trim_start();
            }
            let (ty, after) = g.split_once(", ptr ")?;
            let (base, mut terms, tail) = match after.strip_prefix("getelementptr ") {
                Some(c) => {
                    let (open, close) = (c.find('(')?, c.rfind(')')?);
                    let (b, t) = gep(&format!("{} {}", &c[..open], &c[open + 1..close]))?;
                    (b, t, &c[close + 1..])
                }
                None => {
                    let (b, t) = after.split_once(',').unwrap_or((after, ""));
                    (b.trim().to_string(), Vec::new(), t)
                }
            };
            let mut own: Vec<String> =
                tail.split(',').filter_map(|i| i.split_whitespace().last()).map(String::from).collect();
            // (an array of bytes' leading index steps over whole arrays: 0 only; any other element is not read)
            if ty.starts_with('[') && ty.ends_with(" x i8]") && own.first().map(String::as_str) == Some("0") {
                own.remove(0);
            } else if ty != "i8" {
                own.push(format!("?{ty}"));
            }
            terms.extend(own);
            Some((base, terms))
        }
        let words = |n: &str| def(n.trim_end_matches(',')).map(|r| r.split_whitespace().collect::<Vec<_>>());
        let mut terms = Vec::new();
        let mut p = p.to_string();
        let reached = (0..8).any(|_| {
            let Some((base, t)) = def(&p).and_then(|r| r.strip_prefix("getelementptr ")).and_then(gep) else {
                return false;
            };
            terms.extend(t);
            p = base;
            p == "@a64_dirty"
        });
        if !reached && p != "@a64_dirty" {
            return None;
        }
        // (the terms summed: constants added up, `add` and `or disjoint` opened, what is left the offset's values)
        let (mut sum, mut values) = (0u64, Vec::new());
        while let Some(t) = terms.pop() {
            if let Ok(c) = t.parse::<u64>() {
                sum += c;
                continue;
            }
            let w = words(&t).unwrap_or_default();
            let adds = w.first() == Some(&"add") || w[..w.len().min(2)] == ["or", "disjoint"];
            match w.iter().position(|&x| x == "i64") {
                Some(i) if adds && t.starts_with('%') && w.len() == i + 3 && values.len() + terms.len() < 8 => {
                    terms.extend([w[i + 1].trim_end_matches(','), w[i + 2]].map(String::from))
                }
                _ => values.push(t),
            }
        }
        let mask = (llvm::abi::DIRTY_PAGES - 1).to_string();
        let page = |n: &str| match words(n).as_deref() {
            Some(["and", "i64", x, m]) if *m == mask => matches!(words(x).as_deref(), Some(["lshr", "i64", _, "12"])),
            _ => false,
        };
        let shift = llvm::abi::DIRTY_SUM_SHIFT.to_string();
        Some(match (sum, &values[..]) {
            (0, [v]) if page(v.as_str()) => Ok((false, v.clone())),
            (s, [g]) if s == llvm::abi::DIRTY_PAGES => match words(g.as_str()).as_deref() {
                Some(["lshr", "i64", v, n]) if *n == shift && page(v) => {
                    Ok((true, v.trim_end_matches(',').to_string()))
                }
                _ => Err(format!("the marks' size plus {g}")),
            },
            _ => Err(format!("{sum} plus {values:?}")),
        })
    }
    // (a store's operands, `store <type> <value>, ptr <pointer>, align <n>` split at the commas outside brackets of any
    // kind: a value may be a constant expression or a vector with commas of its own)
    fn store_ops(line: &str) -> Vec<&str> {
        let (mut depth, mut cut) = (0i32, vec![0]);
        for (i, c) in line.char_indices() {
            depth += "([{<".contains(c) as i32 - ")]}>".contains(c) as i32;
            if c == ',' && depth == 0 {
                cut.push(i + 1);
            }
        }
        cut.push(line.len() + 1);
        cut.windows(2).map(|w| line[w[0]..w[1] - 1].trim()).collect()
    }
    // (a value's definition in a body's lines)
    fn def<'a>(lines: &'a [String], n: &str) -> Option<&'a str> {
        lines.iter().find_map(|l| l.strip_prefix(n).and_then(|r| r.strip_prefix(" = ")))
    }
    // (a pointer operand as written, `%x` or a constant expression whole, its ordering words after it left out)
    fn pointer(op: &str) -> Option<&str> {
        let op = op.strip_prefix("ptr ")?;
        Some(if op.contains('(') { op } else { op.split_whitespace().next()? })
    }
    // (the objects a pointer may be made from, followed through GEPs' bases, casts, a select's values and a phi's, and
    // through integers (ptrtoint, inttoptr, arithmetic: every value in them): `@global`s and `%x`s from allocas; and
    // whether some path ends at another: an argument, a value read from memory, a call's)
    fn objects(lines: &[String], p: &str) -> (Vec<String>, bool) {
        let (mut found, mut other, mut todo, mut seen) = (Vec::new(), false, vec![p.to_string()], Vec::new());
        while let Some(p) = todo.pop() {
            if seen.contains(&p) {
                continue;
            }
            seen.push(p.clone());
            if let Some(at) = p.find('@') {
                let g = &p[at..];
                found.push(g[..g.find([',', ' ', ')']).unwrap_or(g.len())].to_string());
                continue;
            }
            let Some(d) = def(lines, &p) else {
                other = true;
                continue;
            };
            let ops = store_ops(d);
            let next: Option<Vec<String>> = match d.split_whitespace().next() {
                Some("alloca") => {
                    found.push(p);
                    Some(Vec::new())
                }
                Some("getelementptr") => ops.get(1).and_then(|o| pointer(o)).map(|b| vec![b.to_string()]),
                Some("bitcast" | "addrspacecast") => d.split_whitespace().nth(2).map(|b| vec![b.to_string()]),
                Some("select") => ops.get(1..).and_then(|vs| vs.iter().map(|o| pointer(o).map(String::from)).collect()),
                // (a phi's `[ value, %block ]`s, each split at its commas outside brackets: a value may be a constant
                // expression with commas of its own)
                Some("phi") => ops
                    .iter()
                    .map(|o| store_ops(o.get(o.find('[')? + 1..o.rfind(']')?)?).first().map(|v| v.to_string()))
                    .collect(),
                Some(
                    "inttoptr" | "ptrtoint" | "zext" | "sext" | "trunc" | "freeze" | "add" | "sub" | "mul" | "shl"
                    | "lshr" | "ashr" | "and" | "or" | "xor",
                ) => Some(
                    d.split(|c: char| c.is_whitespace() || ",()[]".contains(c))
                        .filter(|w| w.starts_with(['%', '@']))
                        .map(String::from)
                        .collect(),
                ),
                _ => None,
            };
            match next {
                Some(n) => todo.extend(n),
                None => other = true,
            }
        }
        (found, other)
    }
    // (the module's text, and the table's names in it: @a64_dirty and each alias whose aliasee names one of them)
    struct Ir<'a> {
        text: &'a str,
        table: Vec<String>,
    }
    // (whether a text names one of names: as a whole name, not another name that starts with it)
    fn names_one(names: &[String], text: &str) -> bool {
        names.iter().any(|g| {
            text.match_indices(g.as_str()).any(|(at, n)| {
                !text[at + n.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || "-$._".contains(c))
            })
        })
    }
    fn ir_of(text: &str) -> Ir<'_> {
        let mut table = vec!["@a64_dirty".to_string()];
        loop {
            let more: Vec<String> = text
                .lines()
                .filter_map(|l| l.split_once(" = "))
                .filter(|(g, rest)| {
                    rest.split_whitespace().any(|w| w == "alias")
                        && !table.iter().any(|t| t == g)
                        && names_one(&table, rest)
                })
                .map(|(g, _)| g.to_string())
                .collect();
            if more.is_empty() {
                return Ir { text, table };
            }
            table.extend(more);
        }
    }
    fn names_table(module: &Ir, text: &str) -> bool {
        names_one(&module.table, text)
    }
    // (whether a value read from a global may point into the table: unless the global is a constant this module
    // defines for good, its initializer naming no table: not a declaration (`external`), nor a definition another may
    // replace (weak, linkonce, common, available_externally))
    fn global_may(module: &Ir, g: &str) -> bool {
        let init = module.text.lines().find_map(|l| l.strip_prefix(g).and_then(|r| r.strip_prefix(" = ")));
        let replaceable = [
            "external",
            "extern_weak",
            "weak",
            "weak_odr",
            "linkonce",
            "linkonce_odr",
            "common",
            "available_externally",
        ];
        init.is_none_or(|i| {
            let w: Vec<&str> = i.split_whitespace().collect();
            !w.contains(&"constant") || w.iter().any(|x| replaceable.contains(x)) || names_table(module, i)
        })
    }
    // (an atomic's pointer: its first operand's, `atomicrmw <op> ptr <p>` or `cmpxchg ptr <p>`, a constant expression
    // whole)
    fn target(line: &str) -> Option<&str> {
        let first = store_ops(line).first().copied()?;
        pointer(&first[first.find("ptr ")?..])
    }
    // (what a line of a body writes to memory, and where: a store's value, an exchange's new value, a read-modify-write's
    // operand)
    fn written(line: &str) -> Option<(&str, &str)> {
        let ops = store_ops(line);
        if line.starts_with("store ") {
            Some((ops.first().copied()?, pointer(ops.get(1).copied()?)?))
        } else if line.contains(" = atomicrmw ") {
            Some((ops.get(1).copied()?, target(line.split_once(" = ")?.1)?))
        } else if line.contains(" = cmpxchg ") {
            Some((ops.get(2).copied()?, target(line.split_once(" = ")?.1)?))
        } else {
            None
        }
    }
    // (whether a pointer of a body's lines may point into the dirty-page table at all, at whatever offset: the table (or
    // an alias of it) in it as written (a constant expression in place), or a value made from one that may, followed
    // through each of its operands, integers too (ptrtoint, arithmetic, inttoptr), a select's values (not its
    // condition), an inbounds GEP's base (its result stays in the base's object; another GEP's indices too), a call's
    // arguments (llvm.ptrmask's answer is in its pointer's object); a value read back from memory (a load's, or the old
    // value an exchange or a read-modify-write answers): from a global, unless the global is a constant whose
    // initializer names no table; from other memory, when the body writes such a value anywhere the read may see it (two
    // allocas or globals apart never); not a comparison; a plain store's check)
    // (each value is walked once: `seen`, the values walked so far)
    fn into_table(lines: &[String], module: &Ir, p: &str, seen: &mut Vec<String>) -> bool {
        if names_table(module, p) {
            return true;
        }
        if !p.starts_with('%') || seen.iter().any(|s| s == p) {
            return false;
        }
        seen.push(p.to_string());
        let Some(d) = def(lines, p) else {
            return false;
        };
        // (a value read from memory: a load's, or the old value an exchange or a read-modify-write answers)
        let read_from = if d.starts_with("load ") {
            Some(store_ops(d).get(1).copied().and_then(pointer))
        } else if d.starts_with("cmpxchg ") || d.starts_with("atomicrmw ") {
            Some(target(d))
        } else {
            None
        };
        if let Some(from) = read_from {
            let Some(from) = from else {
                return true;
            };
            // (each object the address may be made from: a global by its initializer; constant globals alone, nothing more)
            let (read, other) = objects(lines, from);
            if read.iter().any(|o| o.starts_with('@') && global_may(module, o)) {
                return true;
            }
            if !other && read.iter().all(|o| o.starts_with('@')) {
                return false;
            }
            let apart = |q: &str| {
                let (qs, q_other) = objects(lines, q);
                !other && !q_other && qs.iter().all(|q| !read.contains(q))
            };
            return lines.iter().filter_map(|l| written(l)).any(|(v, q)| !apart(q) && mentions(lines, module, v, seen));
        }
        if d.starts_with("icmp ") || d.starts_with("fcmp ") {
            return false;
        }
        if d.starts_with("getelementptr inbounds ")
            && let Some(base) = store_ops(d).get(1).copied().and_then(pointer)
        {
            return mentions(lines, module, base, seen);
        }
        let d = d.strip_prefix("select ").map_or(d, |s| s.split_once(", ").map_or(s, |(_, values)| values));
        mentions(lines, module, d, seen)
    }
    // (whether a text names the table, or a value that may point into it)
    fn mentions(lines: &[String], module: &Ir, text: &str, seen: &mut Vec<String>) -> bool {
        names_table(module, text)
            || text
                .split(|c: char| c.is_whitespace() || ",[]()".contains(c))
                .any(|w| into_table(lines, module, w, seen))
    }
    fn tidy(l: &str) -> String {
        let l = l.split(';').next().unwrap_or("").split(", !").next().unwrap_or("");
        l.split_whitespace().filter(|w| !["volatile", "weak"].contains(w)).collect::<Vec<_>>().join(" ")
    }
    // (whether every path from the entry to a page mark passes a compare-exchange first: the blocks walked from the
    // entry, each walk stopping at a compare-exchange)
    // (whether a line `found` picks is reached from the function's entry on a path through no line `stop` picks)
    fn reached(lines: &[String], stop: &dyn Fn(&str) -> bool, found: &dyn Fn(&str) -> bool) -> bool {
        let mut blocks: Vec<(String, Vec<&str>)> = vec![(String::new(), Vec::new())];
        for l in lines {
            match l.strip_suffix(':') {
                // (the entry block, when clang names it)
                Some(label) if blocks.len() == 1 && blocks[0].1.is_empty() => blocks[0].0 = format!("%{label}"),
                Some(label) => blocks.push((format!("%{label}"), Vec::new())),
                None => blocks.last_mut().unwrap().1.push(l),
            }
        }
        let (mut seen, mut todo) = (vec![false; blocks.len()], vec![0]);
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let lines = &blocks[i].1;
            let stop = lines.iter().position(|l| stop(l)).unwrap_or(lines.len());
            if lines[..stop].iter().any(|l| found(l)) {
                return true;
            }
            if stop < lines.len() {
                continue;
            }
            for l in lines {
                for (at, _) in l.match_indices("label %") {
                    let to = &l[at + 6..];
                    let to = &to[..to.find([',', ' ', ']']).unwrap_or(to.len())];
                    todo.extend(blocks.iter().position(|(name, _)| name == to));
                }
            }
        }
        false
    }
    // (each wrapper: the function, its call, the widths of its loads and of its compare-exchanges (exactly these, each as
    // many times), whether it marks)
    let sizes = [("i8", 1), ("i16", 2), ("i32", 4), ("i64", 8)];
    type Wrapper = (String, String, Vec<&'static str>, Vec<&'static str>, bool);
    let mut wrappers: Vec<Wrapper> = Vec::new();
    for (ty, n) in sizes {
        wrappers.push((format!("ldxr_{n}"), format!("uint64_t r = recomp_ldxr(c, a, {n})"), vec![ty], vec![], false));
        wrappers.push((format!("stxr_{n}"), format!("uint32_t r = recomp_stxr(c, a, {n}, x)"), vec![], vec![ty], true));
    }
    for (n, loads, swap) in [(4, vec!["i64"], "i64"), (8, vec!["i64", "i64"], "i128")] {
        wrappers.push((
            format!("ldxp_{n}"),
            format!("int r = 0; recomp_ldxp(c, a, {n}, lo, hi)"),
            loads,
            vec![],
            false,
        ));
        wrappers.push((
            format!("stxp_{n}"),
            format!("uint32_t r = recomp_stxp(c, a, {n}, x, y)"),
            vec![],
            vec![swap],
            true,
        ));
    }
    let mut c = String::from("#include \"a64_rt.c\"\n");
    for (name, body, ..) in &wrappers {
        c += &format!(
            "__attribute__((flatten)) uint64_t t_{name}(GuestContext *c, uint64_t a, uint64_t x, uint64_t y, uint64_t *lo, \
             uint64_t *hi) {{ {body}; return r; }}\n"
        );
    }
    let d = scratch("monitor");
    let rt = d.join("rt");
    std::fs::create_dir_all(&rt).unwrap();
    for (n, t) in files::RUNTIME {
        std::fs::write(rt.join(n), t).unwrap();
    }
    std::fs::write(d.join("sizes.c"), c).unwrap();
    for module in [&[][..], &["-fPIC", "-fvisibility=hidden", "-DA64_GAME_MODULE"]] {
        let ll = d.join("sizes.ll");
        let r = Command::new(&cc)
            .args(["-O2", "-mcx16", "-fno-strict-aliasing", "-S", "-emit-llvm", "-I"])
            .arg(&rt)
            .args(module)
            .arg(d.join("sizes.c"))
            .arg("-o")
            .arg(&ll)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        // (clang on Windows writes the IR with CRLF line ends)
        let text = std::fs::read_to_string(&ll).unwrap().replace("\r\n", "\n");
        let ir = ir_of(&text);
        for (name, _, loads, swaps, marking) in &wrappers {
            let at = text.find(&format!(" @t_{name}(")).unwrap_or_else(|| panic!("no t_{name}"));
            let body = &text[at..at + text[at..].find("\n}\n").expect("the function's end")];
            let lines: Vec<String> = body.lines().skip(1).map(tidy).collect();
            let marks = |p: &str| dirty_target(&lines, p).is_some();
            // (the wrapper's guest address, its second parameter, and the bytes its store writes: A64_MARK's two pages are
            // its first byte's and its last's)
            let head = body.lines().next().and_then(|d| d.split_once(&format!("@t_{name}("))).map(|(_, ps)| ps);
            let a =
                head.and_then(|ps| ps.split_whitespace().filter(|w| w.starts_with('%')).nth(1)).expect("its address");
            let a = a.trim_end_matches([',', ')']);
            let width: u64 = match name.split_once('_') {
                Some(("stxp", n)) => 2 * n.parse::<u64>().unwrap(),
                Some((_, n)) => n.parse().unwrap(),
                None => unreachable!(),
            };
            let def = |n: &str| lines.iter().find_map(|l| l.strip_prefix(n).and_then(|r| r.strip_prefix(" = ")));
            let words = |n: &str| def(n.trim_end_matches(',')).map(|r| r.split_whitespace().collect::<Vec<_>>());
            // (a page index, `and (lshr X, 12), <pages - 1>`: X as the address plus a constant, the constant taken modulo
            // the bits the index reads (2^39), as LLVM may set the others freely; None, X from anything else)
            let offset = |page: &str| -> Option<u64> {
                let bits = (llvm::abi::DIRTY_PAGES << 12) - 1;
                let w = words(page)?;
                let x = match w[..] {
                    ["and", "i64", x, _] => x.trim_end_matches(','),
                    _ => return None,
                };
                let w = words(x)?;
                let x = match w[..] {
                    ["lshr", "i64", x, "12"] => x.trim_end_matches(','),
                    _ => return None,
                };
                if x == a {
                    return Some(0);
                }
                let w = words(x)?;
                let plain: Vec<&str> = w.iter().copied().filter(|f| !["nuw", "nsw"].contains(f)).collect();
                let (y, k) = match (&plain[..], &w[..]) {
                    (["add", "i64", y, k], _) | (_, ["or", "disjoint", "i64", y, k]) => (*y, *k),
                    _ => return None,
                };
                (y.trim_end_matches(',') == a).then(|| k.parse::<i64>().ok().map(|k| k as u64 & bits)).flatten()
            };
            // (each block's page marks and summary bytes: (the line's place, the page))
            let mut table: std::collections::BTreeMap<&str, [Vec<(usize, String)>; 2]> = Default::default();
            let (mut loaded, mut swapped, mut from, mut block) = (Vec::new(), Vec::new(), Vec::new(), "");
            for (at, line) in lines.iter().enumerate() {
                if let Some(label) = line.strip_suffix(':') {
                    block = label;
                }
                let t: Vec<&str> = line.split_whitespace().collect();
                if t.iter().any(|w| ["call", "invoke", "callbr"].contains(w)) {
                    // (a call's accesses are not in this body: the check would miss them)
                    assert!(
                        line.contains("@llvm.") && !line.contains("@llvm.mem"),
                        "t_{name} {module:?}: calls out: {line}"
                    );
                }
                // (a plain store that may write the dirty-page table: a mark without its ordering, or a mark or summary
                // byte cleared. Its pointer read whole: a value, followed through what makes it, or a constant written in
                // the store itself)
                if t.first() == Some(&"store") && t.get(1) != Some(&"atomic") {
                    let ops = store_ops(line);
                    let op = ops.get(1).and_then(|o| o.strip_prefix("ptr ")).expect("a store's pointer");
                    let plain = into_table(&lines, &ir, op, &mut Vec::new());
                    assert!(!plain, "t_{name} {module:?}: a plain store into the dirty-page table: {line}");
                }
                if !["atomic", "cmpxchg", "fence"].iter().any(|w| line.contains(w)) {
                    continue;
                }
                match t[..] {
                    [_, "=", "load", "atomic", ty, "ptr", p, "seq_cst,", "align", _] => {
                        loaded.push(ty.trim_end_matches(','));
                        from.push(p.to_string())
                    }
                    [_, "=", "cmpxchg", "ptr", _, ty, _, ty2, _, "seq_cst", "seq_cst,", "align", _] if ty == ty2 => {
                        swapped.push(ty)
                    }
                    ["store", "atomic", "i8", "1,", "ptr", p, "release,", "align", "1"] if marks(p) => {
                        match dirty_target(&lines, p) {
                            Some(Ok((sum, page))) => table.entry(block).or_default()[sum as usize].push((at, page)),
                            why => panic!(
                                "t_{name} {module:?}: a mark at an offset these checks do not read ({why:?}): {line}"
                            ),
                        }
                    }
                    // (a mark's test of the GPU page bitmap, rt/a64.h A64_GPU_PAGE: a relaxed load of a byte of
                    // @a64_gpu_pages, not guest memory)
                    [v, "=", "load", "atomic", "i8,", "ptr", p, "monotonic,", "align", "1"]
                        if lines.iter().any(|l| {
                            l.starts_with(&format!("{} = getelementptr ", p.trim_end_matches(',')))
                                && l.contains(" ptr @a64_gpu_pages,")
                        }) =>
                    {
                        gpu_page_test(&lines, v, &format!("t_{name} {module:?}"))
                    }
                    _ => panic!("t_{name} {module:?}: {line}"),
                }
            }
            // (a mark: after the compare-exchange that wrote, on every path, so that it is never cleared before the bytes)
            let swap = |l: &str| l.contains(" cmpxchg ");
            let early = reached(&lines, &swap, &|l| l.starts_with("store atomic i8 1, ptr "));
            assert!(!early, "t_{name} {module:?}: a mark before a compare-exchange:\n{body}");
            // (each load on every path to a return: no path, a reservation's cached value's say, answers without it; the
            // bitmap's relaxed loads, the only monotonic ones the match above lets through, are a mark's, not the guest's)
            for load in lines.iter().filter(|l| l.contains(" = load atomic ") && !l.contains(" monotonic,")) {
                let skipped = reached(&lines, &|l| l == load.as_str(), &|l| l.starts_with("ret "));
                assert!(!skipped, "t_{name} {module:?}: a return without {load}:\n{body}");
            }
            let marked: usize = table.values().map(|[pages, _]| pages.len()).sum();
            assert_eq!(marked > 0, *marking, "t_{name} {module:?}: its marks:\n{body}");
            // (in each block that marks, its page marks and then the summary bytes of the same pages' groups: A64_MARK's
            // two of each, a summary on no other path than its pages' marks, and after them)
            for (b, [pages, sums]) in &table {
                let of = |v: &Vec<(usize, String)>| {
                    let mut p: Vec<String> = v.iter().map(|(_, p)| p.clone()).collect();
                    p.sort_unstable();
                    p
                };
                assert_eq!(
                    of(pages),
                    of(sums),
                    "t_{name} {module:?}: block {b}: the summary bytes of other pages:\n{body}"
                );
                let after = pages.iter().map(|(at, _)| at).max() < sums.iter().map(|(at, _)| at).min();
                assert!(after, "t_{name} {module:?}: block {b}: a summary byte before a page's mark:\n{body}");
                // (A64_MARK's two page marks, of its first byte's page and its last's: not one pair, nor a page past it)
                let mut got: Vec<Option<u64>> = pages.iter().map(|(_, p)| offset(p)).collect();
                got.sort_unstable();
                assert_eq!(
                    got,
                    vec![Some(0), Some(width - 1)],
                    "t_{name} {module:?}: block {b}: the page marks are not its first byte's and its last's:\n{body}"
                );
            }
            // (each load its own address: LDXP's second doubleword is not its first again)
            let mut distinct = from.clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert_eq!(distinct.len(), from.len(), "t_{name} {module:?}: two loads of one address:\n{body}");
            for (got, want) in [(&mut loaded, loads), (&mut swapped, swaps)] {
                got.sort_unstable();
                let mut want = want.clone();
                want.sort_unstable();
                assert_eq!(*got, want, "t_{name} {module:?}:\n{body}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A lift of `o`, and what its log said (text).
fn logged(o: &LiftOptions) -> (LiftOutcome, String) {
    #[derive(Clone)]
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
    let buf = Buf(Arc::new(Mutex::new(Vec::new())));
    let out = run(o, &Reporter::to(Format::Text, Box::new(buf.clone()))).unwrap();
    let text = String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned();
    (out, text)
}

#[test]
fn the_busiest_hot_functions_hold_four_fifths_of_the_visits() {
    type Case<'a> = (&'a [(u64, u64)], &'a [u64]);
    let cases: [Case<'_>; 5] = [
        (&[], &[]),
        (&[(3, 7)], &[7]),
        (&[(80, 1), (10, 2), (10, 3)], &[1]),
        // (the one that passes the line is in)
        (&[(7, 1), (2, 2), (1, 3)], &[1, 2]),
        // (80 of 100 with entry 3, which 4 and 5 ran as often as)
        (&[(50, 9), (10, 1), (10, 2), (10, 3), (10, 4), (10, 5)], &[1, 2, 3, 4, 5, 9]),
    ];
    for (ranked, busiest) in cases {
        assert_eq!(speed_hot(ranked), BTreeSet::from_iter(busiest.iter().copied()), "{ranked:?}");
    }
}

/// The image's f1 with `insn` in a block of its own: `cbz x2, 1f; <insn>; 1: ret`. The code's hash.
fn skipping_image(o: &LiftOptions, insn: u32) -> u64 {
    let bin = o.image.join("image.bin");
    let mut mem = std::fs::read(&bin).unwrap();
    let code: [u32; 3] = [0xb400_0042, insn, 0xd65f_03c0];
    for (i, w) in code.iter().enumerate() {
        put(&mut mem, F1 + 4 * i as u64, &w.to_le_bytes());
    }
    std::fs::write(&bin, mem).unwrap();
    profile::code_hash(code)
}

/// The units a lift of `o` makes with f0's visits and f1's lines in a profile of the image's build: each one's key and
/// text, by its name.
fn profiled(o: &mut LiftOptions, f0: u64, f1: &str, share: f64, max: usize) -> BTreeMap<String, (String, String)> {
    let hash = profile::code_hash([0x9400_0004, 0x9100_0400, 0xd65f_03c0]);
    let path = o.gen_dir.with_file_name("guest.profile");
    let head = format!("{} 1 build {BUILD}\nf {F0:x} {hash:016x} {f0}\nb {F0:x} {f0}\n", profile::MAGIC);
    std::fs::write(&path, head + f1).unwrap();
    o.profiling = Profiling::Use { path, share, max };
    let units = run(o, &quiet()).unwrap().units.into_iter();
    let text = |name: &str| std::fs::read_to_string(o.gen_dir.join(format!("{name}.ll"))).unwrap();
    units.map(|u| (u.name.clone(), (u.key, text(&u.name)))).collect()
}

#[test]
fn unvisited_regular_checks_are_shared_only_with_an_owner() {
    if llvm::ASM_ARCH != "x86_64" {
        return;
    }
    let dir = scratch("regular-marks");
    let mut o = options(&dir);
    o.codegen.slim = llvm::Slim::ON;
    o.hot_split = Some(BTreeSet::new());
    let name = format!("lifted_{F1:08x}");
    let ran = format!("b {:x} 1\n", F1 + 4);
    let unit = |o: &mut LiftOptions, hash: u64, visits: &str, max: usize| {
        let f1 = format!("f {F1:x} {hash:016x} 1\nb {F1:x} 1\n{visits}");
        profiled(o, 1000, &f1, 0.5, max).remove(&name).unwrap()
    };
    let store = skipping_image(&o, 0xf900_0020); // str x0, [x1]
    let shared = unit(&mut o, store, "", 1);
    let inline = unit(&mut o, store, &ran, 1);
    let stale = unit(&mut o, store ^ 1, "", 1);
    let local = unit(&mut o, store, "", 0);
    assert_ne!(inline.0, shared.0);
    assert_ne!(shared.0, local.0);
    assert!(shared.1.contains("call preserve_allcc void @lifter.mark.w8.check("), "{}", shared.1);
    // (no hot function, so no owner: the unit's own helper, named after it)
    let (all, own) = ("preserve_allcc void @lifter.mark.w8(", format!("preserve_allcc void @lifter.mark.w8.{name}("));
    for (ir, mark) in [(&inline.1, all), (&stale.1, all), (&local.1, own.as_str())] {
        assert!(ir.contains(&format!("call {mark}")) && ir.contains("load atomic i8,"), "{ir}");
    }
    assert!(local.1.contains(&format!("define internal {own}")), "{}", local.1);
    assert_eq!(unit(&mut o, store, "", 1), shared);

    let call = skipping_image(&o, 0xd63f_0020); // blr x1
    let shared = unit(&mut o, call, "", 1);
    assert!(shared.1.contains("call void @lifter.a64_icall_site("), "{}", shared.1);
    for (hash, visits, max) in [(call, ran.as_str(), 1), (call ^ 1, "", 1), (call, "", 0)] {
        let (_, ir) = unit(&mut o, hash, visits, max);
        assert!(!ir.contains("@lifter.a64_icall_site") && ir.contains("load atomic i64, ptr @s."), "{ir}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_first_hot_unit_defines_the_helpers_of_the_lift() {
    if llvm::ASM_ARCH != "x86_64" {
        return;
    }
    let dir = scratch("shared-helpers");
    let mut o = options(&dir);
    o.codegen.slim = llvm::Slim::ON;
    o.hot_split = Some(BTreeSet::new());
    let hash = skipping_image(&o, 0xf900_0020); // str x0, [x1]
    let ran = format!("f {F1:x} {hash:016x} 1\nb {F1:x} 1\n");
    let middle = format!("f {F1:x} {hash:016x} 0\nb {:x} 5\n", F1 + 4);
    let owner = format!("lifted_hot_{F0:08x}");
    let (hot, regular, cold) =
        (format!("lifted_hot_{F1:08x}"), format!("lifted_{F1:08x}"), format!("lifted_cold_{F1:08x}"));
    // (f1 never ran; was entered in its middle alone, so it ran, its store's block too; is hot, but f0 has the visits;
    // is as hot as f0)
    let (check, exact) = ("@lifter.mark.w8.check(", "@lifter.mark.w8(");
    let mut seen = Vec::new();
    for (f0, f1, share, name, attrs, mark) in [
        (1000, "", 0.5, &cold, " #1 {", check),
        (1000, middle.as_str(), 0.5, &regular, " #0 !prof", exact),
        (1000, ran.as_str(), 1.0, &hot, " optsize #0 !prof", check),
        (1, ran.as_str(), 1.0, &hot, " #0 !prof", exact),
    ] {
        let units = profiled(&mut o, f0, f1, share, 4000);
        let defines: Vec<_> = units.iter().map(|(n, (_, ir))| (n, ir.matches("define hidden ").count())).collect();
        assert_eq!(defines.iter().filter(|(_, n)| *n > 0).collect::<Vec<_>>(), [&(&owner, 14 + 1 + 2)], "{defines:?}");
        let first = &units[&owner].1;
        assert!(first.contains(&format!("void @f_{F0:08x}(ptr noalias nocapture %c) #0 !prof")), "{first}");
        let (key, ir) = &units[name];
        assert!(ir.contains(&format!("void @f_{F1:08x}(ptr noalias nocapture %c){attrs}")), "{name}:\n{ir}");
        assert!(ir.contains("attributes #1 = { nounwind uwtable cold minsize optsize }"), "{ir}");
        // (hot code asks the shared check, but the busiest and a block that ran as often as one in 32,768 of all, which
        // have its test inline and call the exact one)
        assert!(ir.contains(&format!("declare hidden preserve_allcc void {mark}")), "{name}:\n{ir}");
        assert!(!ir.contains("define internal"), "{name}:\n{ir}");
        seen.push(key.clone());
        if let Some(cc) = clang() {
            for unit in units.keys() {
                compiles(&cc, &o.gen_dir.join(format!("{unit}.ll")), &o.gen_dir.join("rt"));
            }
        }
    }
    // (the last two have the same counts of f1: the line between the busiest and the others moved past it)
    assert_ne!(seen[2], seen[3]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_hot_split_is_in_the_key_only_when_on() {
    let dir = scratch("hot-split");
    let mut o = options(&dir);
    // (the options' own value: off. The build's switch is on by default and sets it,
    // build_driver::stages::lift_options; longshot-builder's tests/hot_split.rs checks that default)
    assert_eq!(o.hot_split, None, "LiftOptions::new: off until the build sets it");
    // (off, the options' text is a lift's without the option, so no unit's key moves)
    let plain = format!("{:?} mark_each={} no_simplify={} split={:?}", o.codegen, o.mark_each, o.no_simplify, o.split);
    let plain = if llvm::ASM_ARCH == "x86_64" { plain } else { format!("{plain} asm={}", llvm::ASM_ARCH) };
    assert_eq!(codegen_text(&o), plain);
    // (a profile of the made-up build: f0 ran most and is hot, f1 ran once; their words as image_dir has them)
    let hash = profile::code_hash([0x9400_0004, 0x9100_0400, 0xd65f_03c0]);
    let f1_hash = profile::code_hash([0x9100_0400, 0x9400_0003, 0xd65f_03c0]);
    let profile = dir.join("guest.profile");
    let text = format!(
        "{} 1 build {BUILD}\nf {F0:x} {hash:016x} 1000\nb {F0:x} 1000\nf {F1:x} {f1_hash:016x} 1\nb {F1:x} 1\n",
        profile::MAGIC
    );
    std::fs::write(&profile, text).unwrap();
    o.profiling = Profiling::Use { path: profile, share: 0.5, max: 4000 };
    let text = |o: &LiftOptions, name: &str| std::fs::read_to_string(o.gen_dir.join(format!("{name}.ll"))).unwrap();
    let by_name =
        |units: &[Listed]| -> BTreeMap<String, Listed> { units.iter().map(|u| (u.name.clone(), u.clone())).collect() };
    let hot = format!("lifted_hot_{F0:08x}");
    let off = run(&o, &quiet()).unwrap();
    let off_units = by_name(&off.units);
    assert!(off_units.contains_key(&hot), "f0 in a hot unit: {:?}", off_units.keys());
    let off_texts: BTreeMap<String, String> = off_units.keys().map(|n| (n.clone(), text(&o, n))).collect();
    let key_file = std::fs::read_to_string(o.gen_dir.join(KEY_FILE)).unwrap();
    assert_eq!(hot_split_of(&o.gen_dir), Some(None), "off: no line in the key file: {key_file}");
    assert_eq!(hot_split_of(&dir.join("nowhere")), None);
    // (on: the lift's key moves, and among the units' keys the hot unit's alone: the others' texts are the same either
    // way. These functions have no branch, so the hot unit's text is the same too: the switch adds weights to branches
    // never taken alone, llvm's hotsplit_tests)
    o.hot_split = Some(BTreeSet::new());
    let on = run(&o, &quiet()).unwrap();
    assert_ne!(on.key, off.key);
    assert_eq!(on.units_lifted, 1, "the hot unit alone lifted again");
    for u in &on.units {
        if u.name == hot {
            assert_ne!(u.key, off_units[&u.name].key, "{}", u.name);
        } else {
            assert_eq!(u.key, off_units[&u.name].key, "{}: not a hot unit, its key as off", u.name);
        }
        assert_eq!(text(&o, &u.name), off_texts[&u.name], "{}", u.name);
    }
    assert_eq!(hot_split_of(&o.gen_dir), Some(Some(BTreeSet::new())));
    // (f0 left out: another key for the lift and for f0's hot unit; f1, no hot function, left out: the units' keys as
    // on, the lift's not: it holds the whole list)
    let on_units = by_name(&on.units);
    o.hot_split = Some(BTreeSet::from([F1]));
    let f1_left = run(&o, &quiet()).unwrap();
    assert_ne!(f1_left.key, on.key);
    for u in &f1_left.units {
        assert_eq!(u.key, on_units[&u.name].key, "{}", u.name);
    }
    o.hot_split = Some(BTreeSet::from([F0]));
    let left = run(&o, &quiet()).unwrap();
    assert_ne!(left.key, on.key);
    assert_ne!(by_name(&left.units)[&hot].key, on_units[&hot].key);
    // (and not the off key either: a left-out unit's text is not off's, the guard's weights are in it)
    assert_ne!(by_name(&left.units)[&hot].key, off_units[&hot].key);
    assert_eq!(hot_split_of(&o.gen_dir), Some(Some(BTreeSet::from([F0]))));
    // (and off again: the first lift's key and units)
    o.hot_split = None;
    let back = run(&o, &quiet()).unwrap();
    assert_eq!(back.key, off.key);
    assert_eq!(by_name(&back.units), off_units);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_loop_polls_loops_and_jumps_out_poll_and_code_that_runs_once_does_not() {
    let dir = scratch("loop_polls");
    let mut o = options(&dir);
    let polls = |o: &LiftOptions, last: u32| {
        // (the image is the same for both settings of the part, so a key without it would keep the first's unit)
        let bin = o.image.join("image.bin");
        let mut mem = std::fs::read(&bin).unwrap();
        // f0: `b 2f; 1: ret; 2: <last>; ret`
        for (i, w) in [0x1400_0002u32, 0xd65f_03c0, last, 0xd65f_03c0].into_iter().enumerate() {
            put(&mut mem, F0 + 4 * i as u64, &w.to_le_bytes());
        }
        std::fs::write(&bin, mem).unwrap();
        run(o, &quiet()).unwrap();
        let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
        unit.matches("call void @a64_poll_cur()").count()
    };
    for (name, last, want) in [
        ("b 1b: code that runs once", 0x17ff_ffff, [1, 0]),
        ("cbnz x0, 2b: a loop", 0xb500_0000, [1, 1]),
        ("br x0: a jump that may come back", 0xd61f_0000, [0, 1]),
    ] {
        for (on, want) in [false, true].into_iter().zip(want) {
            o.codegen.slim.loop_polls = on;
            assert_eq!(polls(&o, last), want, "{name}, loop_polls {on}");
        }
    }
    // f0: `bl f1; ret` (the call makes f1 a function), f1: `b f0`, a tail call down
    let bin = o.image.join("image.bin");
    let mut mem = std::fs::read(&bin).unwrap();
    for (pc, w) in [(F0, 0x9400_0004u32), (F0 + 4, 0xd65f_03c0), (F1, 0x17ff_fffc)] {
        put(&mut mem, pc, &w.to_le_bytes());
    }
    std::fs::write(&bin, mem).unwrap();
    for (on, want) in [(false, 0), (true, 1)] {
        o.codegen.slim.loop_polls = on;
        run(&o, &quiet()).unwrap();
        let unit = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F1:08x}.ll"))).unwrap();
        assert!(unit.contains(&format!("musttail call void @f_{F0:08x}(")), "{unit}");
        assert_eq!(unit.matches("call void @a64_poll_cur()").count(), want, "a tail call down, loop_polls {on}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The image with f0: `x9 = 5; bl f1; x9 = 6; ret` and f1: `<f1's first word>; ret`, as `o` reads it.
fn summary_image(o: &LiftOptions, f1_first: u32) {
    let bin = o.image.join("image.bin");
    let mut mem = std::fs::read(&bin).unwrap();
    for (pc, w) in [
        (F0, 0xd280_00a9u32),   // mov x9, #5
        (F0 + 4, 0x9400_0003),  // bl f1
        (F0 + 8, 0xd280_00c9),  // mov x9, #6
        (F0 + 12, 0xd65f_03c0), // ret
        (F1, f1_first),
        (F1 + 4, 0xd65f_03c0), // ret
    ] {
        put(&mut mem, pc, &w.to_le_bytes());
    }
    std::fs::write(&bin, mem).unwrap();
}

#[test]
fn a_caller_is_lifted_again_when_its_callee_stops_giving_a_register_back() {
    let dir = scratch("summaries-changes");
    let mut o = options(&dir);
    o.codegen.slim = llvm::Slim::ON;
    let unit0 = || std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
    let lift = |f1_first: u32| {
        summary_image(&o, f1_first);
        // (f0: x19 = 5; bl f1; x0 = x19; ret)
        let bin = o.image.join("image.bin");
        let mut mem = std::fs::read(&bin).unwrap();
        put(&mut mem, F0, &0xd280_00b3u32.to_le_bytes());
        put(&mut mem, F0 + 8, &0xaa13_03e0u32.to_le_bytes());
        std::fs::write(&bin, mem).unwrap();
        run(&o, &quiet()).unwrap().units_lifted
    };
    lift(0xd280_0029); // mov x9, #1
    let before = unit0();
    assert_eq!(lift(0xd280_0033), 2, "mov x19, #1: f1's unit and its caller's"); // (nothing else of f1's is new to f0)
    assert_ne!(unit0(), before, "x19 read back after the call");
}

/// The units of `code` in place of the image's, by address, where main's unwind table has the functions `spans`, `label`
/// is an entry, and a mod's module has the code at 0x800.
fn cut_units(
    name: &str,
    code: &[(u64, u32)],
    spans: &[std::ops::Range<u64>],
    label: u64,
) -> impl Fn(u64) -> String + use<> {
    let dir = scratch(name);
    let mut o = options(&dir);
    o.codegen.slim = llvm::Slim::ON;
    let json = o.image.join("image.json");
    let module = format!(
        r#"}}, {{"name": "mod0.subsdk9", "base": {0}, "size": 1024, "build_id": "", "init": 0,
            "segments": [{{"name": ".text", "addr": {1}, "size": 64}}]}}],
            "entries": [{label}], "hooks"#,
        BASE + 0x800,
        BASE + 0x810,
    );
    let text = std::fs::read_to_string(&json).unwrap();
    let (head, tail) = text.split_once("\"hooks").unwrap();
    let head = head.trim_end().trim_end_matches("}],");
    std::fs::write(&json, format!("{head}{module}{tail}")).unwrap();
    let bin = o.image.join("image.bin");
    let mut mem = std::fs::read(&bin).unwrap();
    for &(pc, w) in code {
        put(&mut mem, pc, &w.to_le_bytes());
    }
    // (the module's MOD0 at 0xa00, its empty dynamic section 0x20 after; main's .eh_frame_hdr at 0x280, its FDEs from 0x2c0)
    put(&mut mem, BASE + 0x804, &0x200u32.to_le_bytes());
    put(&mut mem, BASE + 0xa00, b"MOD0");
    put(&mut mem, BASE + 0xa04, &0x20u32.to_le_bytes());
    let mut words = |at: u64, words: &[u32]| {
        for (i, w) in words.iter().enumerate() {
            put(&mut mem, BASE + at + 4 * i as u64, &w.to_le_bytes());
        }
    };
    let count = spans.len() as u32;
    words(0x210, &[0x80, 0x8c + 8 * count]);
    words(0x280, &[0x3B03_1B01, 0, count]);
    for (i, span) in (0u32..).zip(spans) {
        let (start, size, fde) = ((span.start - BASE) as u32, (span.end - span.start) as u32, 0x2c0 + 16 * i);
        words(0x28c + 8 * u64::from(i), &[start.wrapping_sub(0x280), fde - 0x280]);
        words(fde.into(), &[12, 1, start.wrapping_sub(fde + 8), size]);
    }
    std::fs::write(&bin, mem).unwrap();
    run(&o, &quiet()).unwrap();
    move |at| std::fs::read_to_string(o.gen_dir.join(format!("lifted_{at:08x}.ll"))).unwrap()
}

/// The B at `from` to `to`, which is after it.
fn b(from: u64, to: u64) -> u32 {
    0x1400_0000 | ((to - from) / 4) as u32
}

/// The BL at `from` to `to`, which is after it.
fn bl(from: u64, to: u64) -> u32 {
    0x8000_0000 | b(from, to)
}

#[test]
fn a_caller_is_lifted_again_when_the_thunk_it_calls_goes_elsewhere() {
    const RET: u32 = 0xd65f_03c0;
    let dir = scratch("thunk-key");
    let o = options(&dir);
    let (thunk, one, other) = (BASE + 0x80, BASE + 0x90, BASE + 0xa0);
    let lift = |to: u64| {
        let bin = o.image.join("image.bin");
        let mut mem = std::fs::read(&bin).unwrap();
        // (f0: bl thunk; ret. f1 calls both functions the thunk may go to, so that they are functions)
        for (pc, w) in [
            (F0, bl(F0, thunk)),
            (F0 + 4, RET),
            (F1, bl(F1, one)),
            (F1 + 4, bl(F1 + 4, other)),
            (F1 + 8, RET),
            (thunk, b(thunk, to)),
            (one, RET),
            (other, RET),
        ] {
            put(&mut mem, pc, &w.to_le_bytes());
        }
        std::fs::write(&bin, mem).unwrap();
        let lifted = run(&o, &quiet()).unwrap().units_lifted;
        let text = std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
        assert!(text.contains(&format!("call void @f_{to:08x}(")), "{text}");
        assert!(!text.contains(&format!("call void @f_{thunk:08x}(")), "{text}");
        lifted
    };
    lift(one);
    assert_eq!(lift(other), 2, "the thunk's unit and its caller's");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_thunk_of_a_label_or_with_one_beside_it_is_called_itself() {
    const RET: u32 = 0xd65f_03c0;
    // (c: x0 += 1; ret. x, a label in c's unwind span: the same. Three thunks: to c; to x; and to c, with another
    // function in its own span)
    let (c, x) = (BASE + 0x80, BASE + 0x88);
    let (to_c, to_x, shared, beside) = (BASE + 0x70, BASE + 0x74, BASE + 0x60, BASE + 0x64);
    let code = [
        (F0, bl(F0, to_c)),
        (F0 + 4, bl(F0 + 4, to_x)),
        (F0 + 8, bl(F0 + 8, shared)),
        (F0 + 12, RET),
        (F1, bl(F1, c)),
        (F1 + 4, bl(F1 + 4, beside)),
        (F1 + 8, RET),
        (shared, b(shared, c)),
        (beside, RET),
        (to_c, b(to_c, c)),
        (to_x, b(to_x, x)),
        (c, 0x9100_0400),
        (c + 4, RET),
        (x, 0x9100_0400),
        (x + 4, RET),
    ];
    let text = cut_units("thunk-label", &code, &[shared..shared + 8, c..c + 0x10], x)(F0);
    let called = |e: u64| text.contains(&format!("call void @f_{e:08x}("));
    assert_eq!([c, to_x, shared].map(called), [true; 3], "{text}");
    assert_eq!([to_c, x].map(called), [false; 2], "{text}");
}

/// One function in the unwind table.
fn one(span: std::ops::Range<u64>) -> Vec<std::ops::Range<u64>> {
    std::iter::once(span).collect()
}

/// The place of X`n` in the context, as a unit writes it.
fn place(n: u32) -> String {
    format!("ptr %c, i64 {}\n", 8 * i64::from(n) - llvm::abi::CTX_BIAS as i64)
}

#[test]
fn a_function_that_jumps_into_its_own_middle_leaves_every_register_there() {
    // (f0: x9 = 5; br x1, to x, a label whose address data holds. x: x0 = x9 + 1; ret)
    let code = [(F0, 0xd280_00a9), (F0 + 4, 0xd61f_0020), (F0 + 8, 0x9100_0520), (F0 + 12, 0xd65f_03c0)];
    let unit = cut_units("cut-scratch", &code, &one(F0..F0 + 16), F0 + 8);
    assert!(unit(F0).contains(&place(9)), "x9 is not stored for the code at x: {}", unit(F0));

    // (f1: x19 = 5; bl c; x0 = x19; ret. c: saves x19 and x30; x19 = x0; br x1, to x. x: x0 = x19 + 1; loads them back;
    // ret. What x loads back is what f1 finds in the context: c stores nothing over it)
    let (c, x) = (BASE + 0x80, BASE + 0x8c);
    let code = [
        (F1, 0xd280_00b3),
        (F1 + 4, 0x9400_0017),
        (F1 + 8, 0xaa13_03e0),
        (F1 + 12, 0xd65f_03c0),
        (c, 0xa9bf_7bf3),
        (c + 4, 0xaa00_03f3),
        (c + 8, 0xd61f_0020),
        (x, 0x9100_0660),
        (x + 4, 0xa8c1_7bf3),
        (x + 8, 0xd65f_03c0),
    ];
    let unit = cut_units("cut-own", &code, &one(c..c + 0x18), x);
    let text = unit(c);
    let body = &text[text.find(&format!("define void @f_{c:08x}(")).unwrap()..];
    let body = &body[..body.find("\n}").unwrap()];
    assert_eq!(body.matches(&place(19)).count(), 2, "x19 loaded once and stored once, for x: {body}");
}

#[test]
fn a_caller_reads_again_what_a_cut_function_may_not_give_back() {
    // (f1: x19 = 5; bl c; x0 = x19; ret. c: x19 = x0; br x1, to x, a label. x: x0 = x19 + 1; ret, x19 as c left it)
    let (c, x) = (BASE + 0x80, BASE + 0x88);
    let code = [
        (F1, 0xd280_00b3),
        (F1 + 4, 0x9400_0017),
        (F1 + 8, 0xaa13_03e0),
        (F1 + 12, 0xd65f_03c0),
        (c, 0xaa00_03f3),
        (c + 4, 0xd61f_0020),
        (x, 0x9100_0660),
        (x + 4, 0xd65f_03c0),
    ];
    let text = cut_units("cut-caller", &code, &one(c..c + 0x10), x)(F1);
    let (_, after) = text.split_once(&format!("call void @f_{c:08x}(")).unwrap();
    let (after, _) = after.split_once("\n}").unwrap();
    let again = |l: &str| l.trim_start().starts_with("store ") && l.ends_with(", ptr %r.x19");
    assert!(after.lines().any(again), "x19 is not read again after the call: {text}");
}

#[test]
fn a_host_function_only_a_cut_function_calls_is_known() {
    // (c: x9 = 5; bl HOOK; br x1, to x, a label. x: ret)
    let (c, x) = (BASE + 0x80, BASE + 0x8c);
    let bl = 0x9400_0000 | (((HOOK.wrapping_sub(c + 4)) >> 2) as u32 & 0x03ff_ffff);
    // (f1 calls it in the made-up program: not here)
    let code = [(F1 + 4, 0xd65f_03c0), (c, 0xd280_00a9), (c + 4, bl), (c + 8, 0xd61f_0020), (x, 0xd65f_03c0)];
    let unit = cut_units("cut-host", &code, &one(c..c + 0x10), x);
    assert!(unit(c).contains(&format!("call void @f_{HOOK:08x}(")), "{}", unit(c));
}

#[test]
fn a_function_nested_in_another_does_not_hide_its_label() {
    // (c: x9 = 5; br x1, to x, a label. n: ret, a function of its own inside c's. x: x0 = x9 + 1; ret)
    let (c, n, x) = (BASE + 0x80, BASE + 0x88, BASE + 0x8c);
    let code = [(c, 0xd280_00a9), (c + 4, 0xd61f_0020), (n, 0xd65f_03c0), (x, 0x9100_0520), (x + 4, 0xd65f_03c0)];
    let unit = cut_units("cut-nested", &code, &[c..c + 0x14, n..n + 4], x);
    assert!(unit(c).contains(&place(9)), "x9 is not stored for the code at x: {}", unit(c));
}

#[test]
fn a_mod_that_jumps_back_into_a_function_leaves_every_register_there() {
    // (f0: x9 = 5; b module. module: x3 = x4 + 0x18; br x3, to x, in f0. x: x0 = x9 + 1; ret)
    let module = BASE + 0x810;
    let code = [
        (F0, 0xd280_00a9),
        (F0 + 4, 0x1400_0000 | ((module - F0 - 4) / 4) as u32),
        (F0 + 8, 0x9100_0520),
        (F0 + 12, 0xd65f_03c0),
        (module, 0x5280_0302),
        (module + 4, 0x72a0_0002),
        (module + 8, 0x8b02_0083),
        (module + 12, 0xd61f_0060),
    ];
    // (and where main's unwind table does not have f0)
    for (name, span) in [("cut-mod", F0..F0 + 16), ("cut-mod-loose", BASE + 0x80..BASE + 0x84)] {
        let unit = cut_units(name, &code, &one(span), module);
        assert!(unit(F0).contains(&place(9)), "{name}: x9 is not stored for the code at x: {}", unit(F0));
    }
}

#[test]
fn a_host_function_that_looks_at_a_kept_register_or_never_returns_is_known_by_its_name() {
    // (f0: x19 = 5; bl f1; x0 = x19; ret. f1: x19 = 6; bl HOOK; ret)
    let units = |symbol: &str| {
        let dir = scratch(&format!("host-{symbol}"));
        let mut o = options(&dir);
        o.codegen.slim = llvm::Slim::ON;
        for file in [o.image.join("image.json"), dir.join("host/a.c")] {
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains("imp_hosted"));
            std::fs::write(&file, text.replace("imp_hosted", &format!("imp_{symbol}"))).unwrap();
        }
        let bin = o.image.join("image.bin");
        let mut mem = std::fs::read(&bin).unwrap();
        for (pc, w) in [
            (F0, 0xd280_00b3u32),
            (F0 + 4, 0x9400_0003),
            (F0 + 8, 0xaa13_03e0),
            (F0 + 12, 0xd65f_03c0),
            (F1, 0xd280_00d3),
        ] {
            put(&mut mem, pc, &w.to_le_bytes());
        }
        std::fs::write(&bin, mem).unwrap();
        run(&o, &quiet()).unwrap();
        let unit = |at: u64| std::fs::read_to_string(o.gen_dir.join(format!("lifted_{at:08x}.ll"))).unwrap();
        (unit(F0), unit(F1))
    };
    let passed = place(19);
    for (symbol, looks, returns) in [
        ("hosted", false, true),
        ("_ZN2nn2os13GetSystemTickEv", true, true),
        ("_ZN2nn4diag6detail9AbortImplEv", false, false),
        ("_ZN2nn6detail21UnexpectedDefaultImplEv", false, false),
    ] {
        let (f0, f1) = units(symbol);
        let before = f1.split(&format!("call void @f_{HOOK:08x}(")).next().unwrap();
        assert_eq!(before.contains(&passed), looks, "{symbol}: x19 stored for it: {f1}");
        // (f1 gives x19 back to no one if it does not return)
        let after = f0.split(&format!("call void @f_{F1:08x}(")).nth(1).unwrap();
        let read = after.lines().any(|l| l.contains("store") && l.ends_with("ptr %r.x19"));
        assert_eq!(read, returns, "{symbol}: x19 read back after f1: {f0}");
    }
}

/// The lines of `function`'s definition in `unit` that store to the context before its call of f1.
fn stores_before_the_call(unit: &str, function: &str) -> usize {
    let body = &unit[unit.find(&format!("define void @{function}(")).unwrap()..];
    let body = &body[..body.find("\n}").unwrap()];
    let call = body.find(&format!("@f_{F1:08x}(")).unwrap_or_else(|| panic!("no call of f1 in {function}: {body}"));
    body[..call].lines().filter(|l| l.trim_start().starts_with("store ")).count()
}

#[test]
fn a_caller_is_lifted_again_with_a_store_when_its_callee_starts_reading_a_register() {
    let dir = scratch("summaries");
    let mut o = options(&dir);
    o.codegen.slim = llvm::Slim::ON;
    let add_x0 = 0x9100_0400; // add x0, x0, #1: f1 reads x0, not x9
    let add_x9 = 0x9100_0520; // add x0, x9, #1: f1 reads x9
    let unit0 = || std::fs::read_to_string(o.gen_dir.join(format!("lifted_{F0:08x}.ll"))).unwrap();
    summary_image(&o, add_x0);
    assert_eq!(run(&o, &quiet()).unwrap().how, How::Lifted);
    let f0 = format!("f_{F0:08x}");
    let before = stores_before_the_call(&unit0(), &f0);
    // (f1 alone changed: f0's unit too, with x9 stored for its call)
    summary_image(&o, add_x9);
    let out = run(&o, &quiet()).unwrap();
    assert_eq!(out.units_lifted, 2, "f1's unit and its caller's");
    assert!(stores_before_the_call(&unit0(), &f0) > before, "x9 stored before the call: {}", unit0());

    // (the call in a switch's version alone: f0 as built has a nop there, the game's own word is the call)
    let nop = 0xd503_201fu32;
    let mut table = String::from("# test\nswitch\t0\ta/mod\n");
    for (i, (game, on)) in 0x9400_0003u32.to_le_bytes().into_iter().zip(nop.to_le_bytes()).enumerate() {
        let off = F0 + 4 - BASE + i as u64;
        table.push_str(&format!("write\t{off:x}\t{game:02x}\tgame\nwrite\t{off:x}\t{on:02x}\t0\n"));
    }
    o.switches = switches::Switches::parse(&table).unwrap();
    summary_image(&o, add_x0);
    let mut mem = std::fs::read(o.image.join("image.bin")).unwrap();
    put(&mut mem, F0 + 4, &nop.to_le_bytes());
    std::fs::write(o.image.join("image.bin"), &mem).unwrap();
    run(&o, &quiet()).unwrap();
    let version = mir::version_symbol(F0, 0);
    let before = stores_before_the_call(&unit0(), &version);
    put(&mut mem, F1, &add_x9.to_le_bytes());
    std::fs::write(o.image.join("image.bin"), &mem).unwrap();
    let out = run(&o, &quiet()).unwrap();
    assert_eq!(out.units_lifted, 2, "f1's unit and the unit of the version that calls it");
    assert!(stores_before_the_call(&unit0(), &version) > before, "x9 stored before the version's call: {}", unit0());
    if let Some(cc) = clang() {
        for u in &out.units {
            compiles(&cc, &o.gen_dir.join(format!("{}.ll", u.name)), &o.gen_dir.join("rt"));
        }
    }
}

#[test]
fn dynamic_denormals_set_beside_fp_native_keys_as_fp_native_alone() {
    let dir = scratch("fpenv-key");
    let mut o = options(&dir);
    let off = codegen_text(&o);
    o.fp_native = true;
    let native = codegen_text(&o);
    assert_ne!(native, off, "fp_native makes the units' denormal mode dynamic");
    o.codegen.dynamic_denormals = true;
    assert_eq!(codegen_text(&o), native, "the same units, the same key");
    let _ = std::fs::remove_dir_all(&dir);
}
