//! `longshot-builder dev lift`: the whole lift, from the game's image to gen/ ([`lift::whole`]; builder.md, "The gen/
//! folder"). The options:
//!
//! - `--work <dir>`: the folder holding `image/` (read) and `gen/` (written); or `--image <dir>` and `--gen <dir>`;
//! - `--repo <dir>`: the repository whose `host/` and `game/` (HLE functions, entry hooks; `game/`'s site tables) the lift
//!   reads (`--host <dir>` and `--tables <dir>` name them one by one); `--exefs <dir>` or `--npdm <file>`: the game's
//!   `main.npdm`, for the boot constants;
//! - `--entries <file>` (more entries, hex a line), `--devirt <file>` (`<blr> <target>` a line);
//! - the guest profile: `--profile-generate`, or `--profile <file>` [`--hot-share F`] [`--hot-max N`];
//! - the IR: `--sync-all-at-calls`, `--mark-each`, `--no-simplify`, `--watch-stores` (the write-watch's stores, as
//!   `LONGSHOT_WATCH_STORES=1` makes a build's: docs/dev/reference/reverse-engineering.md); `--split-over
//!   N` (a function of more mid IR instructions is split into pieces for the compiler; 0: none) and `--split-piece N`
//!   (about how many a piece holds); the hot units made for LLVM's hot-cold splitting
//!   as the build makes them, by `LONGSHOT_HOT_SPLIT` (on unless `0`) and `LONGSHOT_HOT_SPLIT_SKIP`, or `--hot-split`
//!   (on), `--no-hot-split` (off) and `--hot-split-skip <list>` over them; the float fast paths of an add, subtract,
//!   multiply, divide, fused multiply-add and square root without their check as the build makes them, by
//!   `LONGSHOT_FP_NATIVE` (on unless an off word), or `--fp-native` (on) and `--no-fp-native` (off) over it; the marks,
//!   the slow calls and the sync written smaller by `LONGSHOT_SLIM` (on unless an off word), or `--slim <0, 1 or parts>` over
//!   it;
//! - `--unit-cost N` (a unit's budget, `--hot-unit-cost N` a hot one's, `--cold-unit-cost N` a cold one's, 0: no cold
//!   units), `--jobs N`, `--store <dir>`, `--force`;
//! - `--output json|text`: the events as JSON Lines, or text (the default).
//!
//! gen/edits.txt lists each function the edits change, its edits' key and what changes it.

use build_core::report::{Format, Reporter};
use lift::whole::{self, LiftOptions, Profiling};
use std::path::PathBuf;
use std::process::ExitCode;

struct Args {
    o: LiftOptions,
    json: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut o = LiftOptions::new(PathBuf::new(), PathBuf::new());
    let (mut work, mut repo, mut exefs) = (None::<PathBuf>, None::<PathBuf>, None::<PathBuf>);
    let (mut share, mut max, mut profile, mut generate) = (0.95, 4000, None::<PathBuf>, false);
    let mut json = false;
    // (unset: the environment's, as the build reads it)
    let (mut hot_split, mut hot_split_skip) = (None::<&str>, None::<String>);
    let mut native = None::<bool>;
    let mut slim = None::<String>;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or(format!("{arg} needs {what}"));
        let number = |v: String| v.parse::<u64>().map_err(|_| format!("{arg} needs a number"));
        let read = |e: build_core::Error| e.to_string();
        match arg.as_str() {
            "--work" => work = Some(value("a folder")?.into()),
            "--image" => o.image = value("a folder")?.into(),
            "--gen" => o.gen_dir = value("a folder")?.into(),
            "--repo" => repo = Some(value("a folder")?.into()),
            "--host" => o.host = Some(value("a folder")?.into()),
            "--tables" => o.tables = Some(value("a folder")?.into()),
            "--exefs" => exefs = Some(value("a folder")?.into()),
            "--npdm" => o.npdm = Some(value("a file")?.into()),
            "--entries" => o.entries = whole::read_entries(&PathBuf::from(value("a file")?)).map_err(read)?,
            "--devirt" => o.devirt = whole::read_pairs(&PathBuf::from(value("a file")?)).map_err(read)?,
            "--profile-generate" => generate = true,
            "--profile" => profile = Some(value("a file")?.into()),
            "--hot-share" => {
                share = value("a share")?.parse().map_err(|_| "--hot-share needs a number from 0 to 1")?;
                if !(0.0..=1.0).contains(&share) {
                    return Err("--hot-share needs a number from 0 to 1".into());
                }
            }
            "--hot-max" => max = number(value("a number")?)? as usize,
            "--sync-all-at-calls" => o.codegen.callee_saved = false,
            "--watch-stores" => o.codegen.watch_stores = true,
            "--slim" => slim = Some(value("a list of parts")?),
            "--mark-each" => o.mark_each = true,
            "--no-simplify" => o.no_simplify = true,
            "--split-over" => {
                o.fixed_split = true;
                o.split.over = number(value("a number")?)? as usize;
            }
            "--split-piece" => {
                o.fixed_split = true;
                o.split.piece = number(value("a number")?)?.max(1) as usize;
            }
            "--unit-cost" => o.sizing.budget = number(value("a number")?)?.max(1),
            "--hot-unit-cost" => o.sizing.hot_budget = number(value("a number")?)?.max(1),
            "--cold-unit-cost" => o.sizing.cold_budget = number(value("a number")?)?,
            "--jobs" => o.jobs = number(value("a number")?)?.max(1) as usize,
            "--store" => o.store = Some(value("a folder")?.into()),
            "--force" => o.force = true,
            "--fp-native" => native = Some(true),
            "--no-fp-native" => native = Some(false),
            "--hot-split" => hot_split = Some("1"),
            "--no-hot-split" => hot_split = Some("0"),
            "--hot-split-skip" => hot_split_skip = Some(value("a list of entries")?),
            "--output" => {
                let v = it.next().ok_or_else(|| "--output needs a value".to_string())?;
                json = match crate::output::Output::parse(v)? {
                    crate::output::Output::Json => true,
                    crate::output::Output::Text | crate::output::Output::User => false,
                    crate::output::Output::RecompLauncher => return Err("dev lift: --output json or text".into()),
                }
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if let Some(w) = work {
        if o.image.as_os_str().is_empty() {
            o.image = w.join("image");
        }
        if o.gen_dir.as_os_str().is_empty() {
            o.gen_dir = w.join("gen");
        }
    }
    if let Some(r) = repo {
        o.host.get_or_insert_with(|| r.join("host"));
        o.tables.get_or_insert_with(|| r.join("game"));
    }
    if let Some(e) = exefs {
        o.npdm.get_or_insert_with(|| e.join("main.npdm"));
    }
    if o.image.as_os_str().is_empty() || o.gen_dir.as_os_str().is_empty() {
        return Err("--work, or --image and --gen, are needed".into());
    }
    o.fp_native = native
        .unwrap_or_else(|| build_driver::stages::fp_native_on(build_driver::env("LONGSHOT_FP_NATIVE").as_deref()));
    let slim = slim.or_else(|| build_driver::env("LONGSHOT_SLIM"));
    o.codegen.slim = build_driver::stages::slim(slim.as_deref()).map_err(|e| format!("--slim: {e}"))?;
    let on = hot_split.map(str::to_string).or_else(|| build_driver::env("LONGSHOT_HOT_SPLIT"));
    let skip = hot_split_skip.or_else(|| build_driver::env("LONGSHOT_HOT_SPLIT_SKIP"));
    o.hot_split = build_driver::stages::hot_split(on.as_deref(), skip.as_deref())
        .map_err(|w| format!("--hot-split-skip (or LONGSHOT_HOT_SPLIT_SKIP): {w:?} is not a function's entry (hex)"))?;
    o.profiling = match (generate, profile) {
        (true, Some(_)) => return Err("--profile-generate and --profile: one or the other".into()),
        (true, None) => Profiling::Generate,
        (false, Some(path)) => Profiling::Use { path, share, max },
        (false, None) => Profiling::Off,
    };
    Ok(Args { o, json })
}

/// The command; `args` are those after `lift`.
pub fn run(args: &[String]) -> ExitCode {
    let a = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            crate::output::error(format_args!("longshot-builder dev lift: {e}"));
            return ExitCode::from(2);
        }
    };
    let json = a.json || crate::output::chosen() == crate::output::Output::Json;
    let r = Reporter::stdout(if json { Format::Json } else { Format::Text });
    match lift(&a.o, &r) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            r.error(&e);
            ExitCode::FAILURE
        }
    }
}

/// The lift, the work folder of its gen/ held as a build holds it: a compile checks the lift's runtime header against its
/// tree under that lock and then reads the units, so a lift here waits for no one but may not replace them in between
/// ([`build_base::lock::WorkLock`]; another build there: refused). Only a work folder's gen/ (the one `dev compile --work`
/// reads): a lift into another folder holds no one off. A lift whose image is not there answers so first, with no lift
/// run and no folder or lock made; the lift checks the image again under the lock. A gen/ named through a file is
/// refused at once (gen_not_a_folder), as is one whose path ends in `..` (gen_path_ends_in_parent: on Linux and macOS a
/// `..` goes through links, so the work folder of the folder it reaches can't be told). No lock where the lock's file
/// can't be made (a folder this user may not write: no build can hold it either).
fn lift(o: &LiftOptions, r: &Reporter) -> build_core::Result<()> {
    whole::image_there(&o.image)?;
    // (the path as the system takes it: made absolute, which on Windows also takes `..` off by name; trailing separators
    // and `.` off, so that a gen/ that is a file is seen as one; on Linux `..` kept, as it goes through what is before it)
    let named: std::path::PathBuf = std::path::absolute(&o.gen_dir).unwrap_or(o.gen_dir.clone()).components().collect();
    if matches!(named.components().next_back(), Some(std::path::Component::ParentDir)) {
        return Err(build_core::Error::player(
            "gen_path_ends_in_parent",
            format!(
                "The lift's gen/ folder {} ends in `..`, which names no folder by its name: name the gen/ folder itself.",
                o.gen_dir.display()
            ),
        ));
    }
    // (one look at each: a folder renamed meanwhile is not taken for a file)
    if let Some(file) = named.ancestors().find(|a| std::fs::metadata(a).is_ok_and(|m| !m.is_dir())) {
        return Err(build_core::Error::player(
            "gen_not_a_folder",
            format!(
                "The lift's gen/ folder {} runs through {}, a file, not a folder.",
                o.gen_dir.display(),
                file.display()
            ),
        ));
    }
    let _lock = match work_of(&o.gen_dir).map(|w| build_base::lock::WorkLock::take(&w)) {
        Some(Err(e)) if e.code() == "work_folder_busy" => return Err(e),
        Some(Ok(lock)) => Some(lock),
        Some(Err(_)) | None => None,
    };
    whole::run(o, r).map(|_| ())
}

/// The work folder of the lift writing `gen_dir` when that is a work folder's gen/ (`gen`, in any case where case does not
/// count): its parent, named so that the system reaches the folder the lift writes in, whose lock's file a build there
/// holds however it named the folder. The path is made absolute (on Windows that takes `..` off by name, as Windows
/// does) and its parent kept as named: on Linux and macOS a `..` goes through what is before it, a link's target
/// included, and the system follows it so when it opens the lock's file. A path ending in `..` names no folder by its
/// name, so none here ([`lift`] refuses it). gen/ itself is not followed: a linked gen/ is held in the folder the link
/// is in, as a build holds it.
fn work_of(gen_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    // (`.` and trailing separators off)
    let named: std::path::PathBuf =
        std::path::absolute(gen_dir).unwrap_or(gen_dir.to_path_buf()).components().collect();
    // (on Windows and macOS a folder's name may differ in case: GEN/ is gen/ there, and another folder elsewhere)
    let name = named.file_name()?;
    if !(name == "gen" || cfg!(any(windows, target_os = "macos")) && name.eq_ignore_ascii_case("gen")) {
        return None;
    }
    named.parent().map(std::path::Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn explicit_split_settings_apply_to_hot_functions_too() {
        let flags = ["--work".into(), "test".into()];
        let defaults = parse(&flags).unwrap().o;
        assert!(!defaults.fixed_split);
        for (flag, n) in [("--split-over", 60000), ("--split-piece", 20000)] {
            let mut args = flags.to_vec();
            args.extend([flag.into(), n.to_string()]);
            let o = parse(&args).unwrap().o;
            assert_eq!(o.split, defaults.split);
            assert!(o.fixed_split);
        }
    }

    #[test]
    fn a_lift_alone_holds_its_work_folder_as_a_build_does() {
        // (a build's lock on the work folder: `dev lift --work` there refused as busy before it reads or writes anything;
        // once the build is gone, the same lift goes on (to its image's empty files); `--gen` takes gen/'s parent; a lift
        // into a folder of another name holds no one off; one whose image is not there makes nothing)
        let d = std::env::temp_dir().join(format!("longshot-builder-lift-lock-{}", std::process::id()));
        std::fs::create_dir_all(d.join("image")).unwrap();
        for f in ["image.bin", "image.json"] {
            std::fs::write(d.join("image").join(f), "").unwrap();
        }
        let r = build_core::report::Reporter::stdout(build_core::report::Format::Json);
        let code = |args: &[&str]| {
            let all: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            super::lift(&parse(&all).unwrap().o, &r).unwrap_err().code()
        };
        let s = |p: std::path::PathBuf| p.to_str().unwrap().to_string();
        let (w, image, gen_dir, other) = (s(d.clone()), s(d.join("image")), s(d.join("gen")), s(d.join("gen-a")));
        let held = build_base::lock::WorkLock::take(&d).unwrap();
        let busy = (code(&["--work", &w]), code(&["--image", &image, "--gen", &gen_dir]));
        let elsewhere = code(&["--image", &image, "--gen", &other]);
        // (a gen/ named through a file: Windows takes `..` off by name, so it is the work folder's gen/ and held off; on
        // Linux it goes through the file: refused at once, with no lock taken)
        std::fs::write(d.join("build.log"), "").unwrap();
        let through = code(&["--image", &image, "--gen", &s(d.join("build.log").join("..").join("gen"))]);
        let filed = code(&["--image", &image, "--gen", &s(d.join("build.log"))]);
        // (a gen/ path ending in `..`: refused on Linux and macOS; Windows takes `..` off by name, so there it is d/gen)
        let parent = code(&["--image", &image, "--gen", &s(d.join("gen").join("x").join(".."))]);
        // (a gen/ named through a link and `..`: d2/link is d/image, so on Linux and macOS d2/link/../gen is d/gen, which
        // the lift writes and the build holds; Windows takes `..` off by name, so there it is d2/gen, held by no one)
        let d2 = d.with_extension("other");
        std::fs::create_dir_all(&d2).unwrap();
        let link = d2.join("link");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(d.join("image"), &link).is_ok();
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(d.join("image"))
            .output()
            .is_ok_and(|o| o.status.success());
        let aliased = linked.then(|| code(&["--image", &image, "--gen", &s(link.join("..").join("gen"))]));
        // (the link itself taken away first, never what it leads to)
        let _ = std::fs::remove_file(&link).or_else(|_| std::fs::remove_dir(&link));
        let _ = std::fs::remove_dir_all(&d2);
        let made = d.join("gen").exists();
        drop(held);
        // (a test of this process that starts a program at that moment holds a copy of the lock's file between its fork
        // and its exec: a few tries, as build-base's lock test allows)
        let mut free = code(&["--work", &w]);
        for _ in 0..50 {
            if free != "work_folder_busy" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            free = code(&["--work", &w]);
        }
        let typo = d.join("typo");
        let missing = code(&["--work", &s(typo.clone())]);
        let typo_made = typo.exists();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(busy, ("work_folder_busy", "work_folder_busy"), "a build holds the folder");
        assert!(!made, "nothing written while refused");
        assert_ne!(elsewhere, "work_folder_busy", "a lift into gen-a/ is no work folder's: not held off");
        assert_eq!(
            through,
            if cfg!(windows) { "work_folder_busy" } else { "gen_not_a_folder" },
            "a gen/ through a file"
        );
        assert_eq!(filed, "gen_not_a_folder", "a gen/ that is a file: refused before the image is read");
        assert_eq!(
            parent,
            if cfg!(windows) { "work_folder_busy" } else { "gen_path_ends_in_parent" },
            "a gen/ path ending in `..`"
        );
        if let Some(aliased) = aliased {
            assert_eq!(aliased == "work_folder_busy", !cfg!(windows), "a gen/ through a link and `..`: {aliased}");
        }
        assert_ne!(free, "work_folder_busy", "the folder free: the lift itself");
        assert_eq!(missing, "image_missing", "no image folder: the lift's own answer");
        assert!(!typo_made, "and no folder made for it");
    }

    #[test]
    fn a_lift_s_work_folder_is_gen_s_parent_however_gen_is_named() {
        // (gen/. is gen/, whose parent is the work folder; gen/child/.. is gen/ on Windows, which takes `..` off by name,
        // and no folder by its name elsewhere; a folder of another name is no work folder's gen/; gen/ a link to a folder
        // elsewhere: the work folder that has the link)
        let d = std::env::temp_dir().join(format!("longshot-builder-lift-work-{}", std::process::id()));
        std::fs::create_dir_all(d.join("work").join("gen")).unwrap();
        let found = super::work_of(&d.join("work").join("gen").join("."));
        let through = super::work_of(&d.join("work").join("gen").join("child").join(".."));
        let other = super::work_of(&d.join("work").join("gen-a"));
        let upper = super::work_of(&d.join("work").join("GEN"));
        let relative = super::work_of(std::path::Path::new("gen"));
        std::fs::create_dir_all(d.join("elsewhere").join("out")).unwrap();
        let link = d.join("linked").join("gen");
        std::fs::create_dir_all(d.join("linked")).unwrap();
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(d.join("elsewhere").join("out"), &link).is_ok();
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(d.join("elsewhere").join("out"))
            .output()
            .is_ok_and(|o| o.status.success());
        let linked = made.then(|| super::work_of(&link));
        let _ = std::fs::remove_dir_all(&d);
        let ends = |p: &Option<std::path::PathBuf>, name: &str| p.as_ref().is_some_and(|p| p.ends_with(name));
        assert!(ends(&found, "work"), "gen/. names gen/: its parent the work folder, {found:?}");
        if cfg!(windows) {
            assert!(ends(&through, "work"), "gen/child/.. is gen/ on Windows: its parent the work folder, {through:?}");
        } else {
            assert_eq!(through, None, "a path ending in `..` names no folder by its name (the lift refuses it)");
        }
        assert_eq!(other, None, "gen-a/ is no work folder's gen/");
        if cfg!(any(windows, target_os = "macos")) {
            assert!(
                ends(&upper, "work"),
                "GEN/ is gen/ where case does not count: its parent the work folder, {upper:?}"
            );
        } else {
            assert_eq!(upper, None, "GEN/ is another folder where case counts");
        }
        assert_eq!(relative, Some(std::env::current_dir().unwrap()), "--gen gen: the folder it is named from");
        if let Some(linked) = linked {
            assert!(ends(&linked, "linked"), "a linked gen/: the folder the link is in, {linked:?}");
        }
    }

    #[test]
    fn the_float_fast_paths_go_without_their_check_as_in_a_build_unless_no_fp_native() {
        let native = |args: &[&str]| {
            let mut all: Vec<String> = ["--work", "w"].iter().map(|s| s.to_string()).collect();
            all.extend(args.iter().map(|s| s.to_string()));
            parse(&all).map(|a| a.o.fp_native).unwrap()
        };
        let build = build_driver::stages::fp_native_on(build_driver::env("LONGSHOT_FP_NATIVE").as_deref());
        assert_eq!(native(&[]), build, "as a build in this environment");
        assert!(native(&["--fp-native"]));
        assert!(!native(&["--no-fp-native"]));
    }
}
