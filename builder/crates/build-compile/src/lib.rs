//! The builder's compile stage: the lift's output and the tree's sources into the game's executable and the renderer's
//! module.
//!
//! [`run`] does a compile as [`Options`] ask: it finds the tools ([`toolchain`]), writes the files the build makes
//! itself ([`generated`]), plans every unit with its flags ([`plan`]), works out each unit's key ([`key`]) and takes
//! what the object store already holds ([`store`], [`prebuilt`]), compiles the rest under the memory gate, the longest
//! first ([`schedule`], [`compile`]), and links ([`link`]). It says what it does through the build's [`Reporter`]:
//! a `compile_plan` event, a `unit` event per unit, `eta` as the work goes, the log.
//!
//! It builds the new lift's gen/ folder (docs/dev/reference/builder.md, "The gen/ folder"): the units `units.txt`
//! lists, each one object keyed from the content hash the list gives, and the lift's C against `gen/rt`, whose
//! `a64_config.h` the host is compiled against too (no lift choice is defined on the command line).
//!
//! An unchanged rebuild compiles nothing and links nothing: each object's key is found by its source's recorded hash
//! and its headers' ([`state`]), and each link's record matches. One changed source compiles that unit and relinks its
//! module. No build-wide input is in a unit's key: a mod, a hook or a patch that changes one lifted unit changes that
//! unit's key alone, and a new builder release that writes the same units and the same tree reuses every object
//! (bar `host/version.c` and `gpu/vk/vk_version.cpp`, which carry the version line).

pub mod compile;
pub mod generated;
pub mod hotsplit;
pub mod key;
pub mod link;
pub mod options;
pub mod packages;
pub mod plan;
pub mod prebuilt;
pub mod rust;
pub mod rust_store;
pub mod schedule;
pub mod state;
pub mod store;
pub mod toolchain;
pub mod vk_profile;

pub use options::{EarlyRenderer, GameLink, IrSource, IrText, Mode, Options, RendererReady, Settings};
pub use plan::LTO_CACHE;

use build_core::report::{Event, Reporter, UnitResult};
use build_core::{Error, IoContext, Result};
use compile::{Keys, Made};
use plan::{Layout, Module, Unit};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A unit that did not compile.
#[derive(Clone, Debug)]
pub struct FailedUnit {
    /// Its source's name.
    pub name: String,
    /// Whether the lift wrote it (the driver may lift again; a tree source's failure is not the lift's).
    pub from_lift: bool,
    /// The compiler's last words.
    pub text: String,
    /// Its text, made again from the same lift, came out different and was refused again: the PC's memory, its
    /// processor or the drive changed it (the lift makes the same text from the same inputs, byte for byte).
    pub changed_by_pc: bool,
}

/// Where a build that did not finish stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Units did not compile, even alone.
    Compile,
    /// The game's link (or its check).
    GameLink,
    /// The renderer's link or its check, after the game linked.
    RendererLink,
}

/// A build that did not finish, and what the driver needs to decide what to keep.
#[derive(Clone, Debug)]
pub struct Failure {
    /// Where.
    pub stopped: Stopped,
    /// The units that did not compile.
    pub units: Vec<FailedUnit>,
    /// What the link said, or the check.
    pub text: String,
    /// The objects of the link that failed, by key (the driver may [`store::Store::forget`] them).
    pub objects: Vec<String>,
}

impl Failure {
    /// The error the player reads.
    pub fn error(&self) -> Error {
        match self.stopped {
            Stopped::Compile if !self.units.is_empty() && self.units.iter().all(|u| u.changed_by_pc) => Error::player(
                "compile_failed",
                format!(
                    "The translated game came out damaged twice: {} file(s) ({}) were different each time they were made \
                     from the same translation, which never happens on its own, so this PC's memory, its processor or the \
                     drive changes what the build makes. Turn off any memory or processor overclock (XMP, EXPO), test the \
                     memory, check the drive for errors, then build again.",
                    self.units.len(),
                    self.units.iter().map(|u| u.name.as_str()).collect::<Vec<_>>().join(", ")
                ),
            ),
            Stopped::Compile => Error::player(
                "compile_failed",
                format!(
                    "{} file(s) did not compile: {}{}",
                    self.units.len(),
                    self.units.iter().map(|u| u.name.as_str()).collect::<Vec<_>>().join(", "),
                    self.units
                        .iter()
                        .find_map(|u| compile::first_error(&u.text))
                        .map(|e| format!(". The compiler said: {e}"))
                        .unwrap_or_default()
                ),
            ),
            Stopped::GameLink => {
                Error::player("link_failed", format!("The game did not link: {}", first_line(&self.text)))
            }
            Stopped::RendererLink => {
                Error::player("renderer_link_failed", format!("The renderer did not link: {}", first_line(&self.text)))
            }
        }
    }
}

fn first_line(t: &str) -> &str {
    t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim()
}

/// A compile that finished.
#[derive(Clone, Debug, Default)]
pub struct Built {
    /// Units in all.
    pub units: usize,
    /// Units compiled now.
    pub compiled: usize,
    /// Of those, compiled again alone after failing among others.
    pub retried: usize,
    /// The compilers' seconds, summed over the units (game, renderer).
    pub compiler_seconds: (f64, f64),
    /// The compile's own time, start to end.
    pub seconds: f64,
    /// The game's executable, when linked.
    pub game: Option<PathBuf>,
    /// The game module beside it (`game.so`), when the lifted game is linked apart ([`GameLink::Module`]).
    pub game_module: Option<PathBuf>,
    /// The renderer's module, when linked.
    pub renderer: Option<PathBuf>,
    /// The keys of every object this build used: what a store's clean-up of this work folder keeps.
    pub keys: Vec<String>,
}

/// How a compile ended (an `Err` from [`run`] is a reason the compile could not run at all: a tool missing, a file
/// that cannot be written).
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Every unit compiled and every module linked.
    Built(Built),
    /// The dry run's answer: the units it would compile, the files they read that are missing, and how many of the
    /// third-party units the prebuilt set holds (of how many).
    DryRun {
        /// Units planned.
        units: usize,
        /// Sources missing.
        missing: Vec<PathBuf>,
        /// (held, third-party units).
        prebuilt: (usize, usize),
    },
    /// The release's third-party set written.
    ThirdPartySet {
        /// Objects in it.
        objects: usize,
        /// Their bytes.
        bytes: u64,
    },
    /// The compile or a link failed.
    Failed(Failure),
}

#[cfg(test)]
mod prepare_tests {
    use super::*;

    fn unit(name: &str, module: Module, kind: plan::Kind, source: &str) -> Unit {
        Unit {
            name: name.into(),
            module,
            kind,
            compiler: PathBuf::from("cc"),
            source: PathBuf::from(source),
            object: PathBuf::from(format!("{name}.o")),
            flags: vec![],
            extra: vec![],
            depfile: false,
            third_party: false,
            listed: None,
        }
    }

    #[test]
    fn the_preparation_s_driver_is_the_game_without_the_lifted_game() {
        use plan::Kind::*;
        assert!(in_prepare(&unit("hos_main.c", Module::Game, Tree, "host/hos_main.c")));
        assert!(in_prepare(&unit("opus", Module::Game, ThirdParty, "third_party/opus/x.c")));
        assert!(in_prepare(&unit("a64_rt.c", Module::Game, LiftC, "work/gen/rt/a64_rt.c")));
        assert!(!in_prepare(&unit("a64_module.c", Module::Game, LiftC, "work/gen/rt/a64_module.c")), "no game table");
        assert!(!in_prepare(&unit("table.c", Module::Game, LiftC, "work/gen/table.c")));
        assert!(in_prepare(&unit("locations.c", Module::Game, LiftC, "work/gen/locations.c")));
        for k in [LiftedIr, LiftedHotIr, LiftedColdIr] {
            assert!(!in_prepare(&unit("lifted_1.ll", Module::Game, k, "work/gen/lifted_1.ll")));
        }
        assert!(!in_prepare(&unit("vk_draw.cpp", Module::Renderer, Tree, "gpu/vk/vk_draw.cpp")));
    }

    /// The early shader preparation's driver is linked with the game's Rust, as the game is: a link without it made
    /// every Rust function the host calls a stand-in (data), and the driver's first call into one a SIGSEGV ("The
    /// shaders were not prepared now (the game was stopped by signal 11)", a Linux player's first build). A tree with
    /// Rust, a cargo that writes its library and a compiler that writes down what it is asked to link.
    #[cfg(unix)]
    #[test]
    fn the_preparation_s_driver_links_cargo_s_build_of_the_game_s_rust() {
        use std::os::unix::fs::PermissionsExt;
        let d = testdir("prepare-rust");
        let (root, work) = (d.join("tree"), d.join("work"));
        for dir in [root.join("longshot-rs"), root.join("builder"), work.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(root.join("longshot-rs/Cargo.toml"), "[package]\nname = \"longshot-rs\"\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let script = |name: &str, body: &str| {
            let f = d.join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{body}")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            f
        };
        let lib = work.join("rust").join(rust::LIBRARY);
        let cargo = script(
            "cargo",
            "[ \"$1\" = -V ] && exit 0\nd=\"$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/game\"\nmkdir -p \"$d\" && : > \"$d/liblongshot_rs.a\"\n",
        );
        let asked = d.join("asked.txt");
        // (-dumpmachine, the link's probe, says nothing; a link writes its command, one argument a line, and its output)
        let cc = script(
            "cc",
            &format!(
                "for a; do [ \"$a\" = -dumpmachine ] && exit 1; done\nprintf '%s\\n' \"$@\" >> '{}'\n\
                 while [ $# -gt 0 ]; do [ \"$1\" = -o ] && : > \"$2\"; shift; done\n",
                asked.display()
            ),
        );
        let mut o = Options::new(&root, &work);
        let cargo_path = cargo.display().to_string();
        o.settings = Settings::from_lookup(|n| (n == "LONGSHOT_CARGO").then(|| cargo_path.clone()));
        let tc = toolchain::Toolchain {
            windows: false,
            macos: false,
            arch: "x86_64".into(),
            mingw: None,
            cc,
            cxx: "clang++".into(),
            cxx_mode: vec![],
            target: vec![],
            native_target: vec![],
            native_link: vec![],
            cpu: vec![],
            third_party_cpu: vec![],
            native_cpu: None,
            native_features: vec![],
            nm: None,
        };
        let l = Layout::of(&o);
        std::fs::create_dir_all(&l.out).unwrap();
        let mut host = unit("hos_main.c", Module::Game, plan::Kind::Tree, "host/hos_main.c");
        host.object = d.join("hos_main.o");
        std::fs::write(&host.object, "").unwrap();
        let p = plan::Plan { units: vec![host], link_game: true, ..Default::default() };
        let r = build_core::report::Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let driver = link_prepare(&o, &r, &tc, &l, &p, "cc", 2, &RustLink::default()).unwrap();
        assert!(driver.is_some(), "the driver is linked");
        let asked = std::fs::read_to_string(&asked).unwrap();
        assert!(
            asked.lines().any(|a| Path::new(a) == lib),
            "the driver's link has the game's Rust, {}: {asked}",
            lib.display()
        );
    }

    #[test]
    fn the_preparation_s_driver_links_the_game_s_rust() {
        let tc = toolchain::Toolchain {
            windows: false,
            mingw: None,
            macos: false,
            arch: String::new(),
            cc: "clang".into(),
            cxx: "clang++".into(),
            cxx_mode: vec![],
            target: vec![],
            native_target: vec![],
            native_link: vec![],
            cpu: vec![],
            third_party_cpu: vec![],
            native_cpu: None,
            native_features: vec![],
            nm: None,
        };
        let p = plan::Plan { ffmpeg_linux_libs: vec!["libavcodec.a".into()], ..Default::default() };
        let rust = ["/w/rust-target/liblongshot_rs.a".to_string()];
        let cmd = prepare_link_command(&tc, &p, Path::new("/w/prepare/longshot"), Path::new("/w/objs.rsp"), &rust, 4);
        let at = |a: &str| cmd.iter().position(|x| x == a).unwrap_or_else(|| panic!("{a} in {cmd:?}"));
        assert!(at("@/w/objs.rsp") < at(&rust[0]), "the objects that call into the Rust come before its archive");
        assert!(at(&rust[0]) < at("-lpthread"), "the Rust's own needs after it");
        assert!(at(&rust[0]) < at("-lstdc++"), "the C++ runtime the Rust's shader compiler needs, after it");
    }

    /// A real link with the PC's clang and lld: a C object calling into an archive of C++ (as the host calls into the
    /// game's Rust, which carries shaderc) links with the driver's command. Without the C++ runtime it said
    /// "undefined symbol: std::nothrow ... basic_istringstream", and the shaders were prepared only after the compile.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_preparation_s_driver_links_the_c_plus_plus_in_the_game_s_rust() {
        let (Some(clang), Some(_)) = (toolchain::which("clang"), toolchain::which("ld.lld")) else {
            assert_eq!(std::env::var("LONGSHOT_NO_CLANG").as_deref(), Ok("1"), "no clang and ld.lld to link with");
            return;
        };
        let d = crate::testdir("prepare-cxx");
        std::fs::write(
            d.join("cxx.cc"),
            "#include <new>\n#include <sstream>\n#include <string>\n\
             extern \"C\" int parse(const char *s) { int *p = new (std::nothrow) int(0); \
             std::istringstream in{std::string(s)}; in >> *p; int v = *p; delete p; return v; }\n",
        )
        .unwrap();
        std::fs::write(d.join("main.c"), "int parse(const char *);\nint main(void) { return parse(\"7\") - 7; }\n")
            .unwrap();
        let run = |args: &[&str]| {
            let st = std::process::Command::new(&clang).current_dir(&d).args(args).status().unwrap();
            assert!(st.success(), "clang {args:?}");
        };
        run(&["-x", "c++", "-c", "-O1", "cxx.cc", "-o", "cxx.o"]);
        run(&["-c", "-O1", "main.c", "-o", "main.o"]);
        let st = std::process::Command::new("llvm-ar")
            .current_dir(&d)
            .args(["rcs", "librs.a", "cxx.o"])
            .status()
            .or_else(|_| std::process::Command::new("ar").current_dir(&d).args(["rcs", "librs.a", "cxx.o"]).status())
            .unwrap();
        assert!(st.success(), "ar");
        let rsp = d.join("objs.rsp");
        link::response_file(&rsp, &[d.join("main.o")]).unwrap();
        let tc = toolchain::Toolchain {
            windows: false,
            mingw: None,
            macos: false,
            arch: String::new(),
            cc: clang.clone(),
            cxx: "clang++".into(),
            cxx_mode: vec![],
            target: vec![],
            native_target: vec![],
            native_link: vec![],
            cpu: vec![],
            third_party_cpu: vec![],
            native_cpu: None,
            native_features: vec![],
            nm: None,
        };
        let exe = d.join("driver");
        let rust = [d.join("librs.a").display().to_string()];
        let cmd = prepare_link_command(&tc, &plan::Plan::default(), &exe, &rsp, &rust, 2);
        let out = std::process::Command::new(&cmd[0]).args(&cmd[1..]).output().unwrap();
        assert!(out.status.success(), "the driver links: {}", String::from_utf8_lossy(&out.stderr));
        assert!(std::process::Command::new(&exe).status().unwrap().success(), "and runs");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_names_a_link_left_undefined_become_stand_ins() {
        let said = "ld.lld: error: undefined symbol: a64_fn_count\n>>> referenced by hos_main.c\n\
                    ld.lld: error: undefined symbol: hos_main_base\nld.lld: error: undefined symbol: a64_fn_count\n\
                    ld.lld: error: undefined symbol: operator new(unsigned long)\n";
        let names = undefined_names(said);
        assert_eq!(names, ["a64_fn_count", "hos_main_base"], "each once, C names only");
        let c = stand_ins_c(&names);
        assert!(c.contains("char a64_fn_count[256];") && c.contains("char hos_main_base[256];"));
        // (COFF's: lld's MinGW driver and lld-link say them the same way)
        let coff = "ld.lld: error: undefined symbol: lifted_boot\n>>> referenced by host.o:(main)\n\n\
                    lld-link: error: undefined symbol: a64_image\n>>> referenced by host.o:(.refptr.a64_image)\n";
        assert_eq!(undefined_names(coff), ["a64_image", "lifted_boot"]);
    }

    /// The Windows game's early shader preparation's driver, linked by llvm-mingw as a Windows player's build links
    /// the game: named as the game, every lifted name the host names stood in for (lld lists only 20 undefined names
    /// unless told otherwise, and one link more must have them all), and the game's manifest in it (the segment heap
    /// the preparation counts its workers by; UTF-8 and long paths). With the llvm-mingw `LONGSHOT_MINGW` names
    /// (Linux's, as the Windows compile check has it), which the workspace's test run has none of: asked for by name.
    #[test]
    #[ignore = "links with llvm-mingw: LONGSHOT_MINGW=<llvm-mingw> cargo test -p build-compile -- --ignored the_windows_preparation"]
    fn the_windows_preparation_s_driver_stands_in_for_every_lifted_name_and_has_the_game_s_manifest() {
        let mingw = std::env::var_os("LONGSHOT_MINGW").map(PathBuf::from).filter(|m| m.join("bin").is_dir());
        let mingw = mingw.expect("no llvm-mingw to link with: LONGSHOT_MINGW names its folder");
        let d = testdir("prepare-windows");
        let (root, work) = (d.join("tree"), d.join("work"));
        for dir in [&root, &work] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut o = Options::new(&root, &work);
        let m = mingw.display().to_string();
        o.settings = Settings::from_lookup(|n| match n {
            "RX_TARGET" => Some("windows".into()),
            "LONGSHOT_MINGW" => Some(m.clone()),
            "RX_MARCH" => Some("x86-64-v3".into()),
            _ => None,
        });
        let tc = toolchain::Toolchain::find(&o.settings, &work, toolchain::Build::Source, &|_| {}).unwrap();
        assert!(tc.windows && tc.mingw.is_some());
        let l = Layout::of(&o);
        std::fs::create_dir_all(&l.out).unwrap();
        let names: Vec<String> = (0..25).map(|i| format!("lifted_{i:02}")).collect();
        let mut c: String = names.iter().map(|n| format!("extern char {n}[];\n")).collect();
        c += &format!(
            "int main(int argc, char **argv) {{ (void)argv; char *t[] = {{{}}}; return argc > 99 ? t[argc][0] : 0; }}\n",
            names.join(", ")
        );
        std::fs::write(d.join("host.c"), c).unwrap();
        let made = toolchain::clang(&tc.cc)
            .args(&tc.target)
            .args(["-c", "-O2", "-o"])
            .arg(d.join("host.o"))
            .arg(d.join("host.c"))
            .status()
            .unwrap();
        assert!(made.success());
        let mut host = unit("hos_main.c", Module::Game, plan::Kind::Tree, "host/hos_main.c");
        host.object = d.join("host.o");
        // (the lifted game's own unit: left out, its object never made)
        let lifted = unit("lifted_1.ll", Module::Game, plan::Kind::LiftedIr, "work/gen/lifted_1.ll");
        let p = plan::Plan { units: vec![host, lifted], link_game: true, ..Default::default() };
        let r = build_core::report::Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let exe = link_prepare(&o, &r, &tc, &l, &p, "cc", 2, &RustLink::default()).unwrap().expect("linked");
        assert_eq!(exe, l.out.join("prepare").join("longshot-game.exe"));
        let image = std::fs::read(&exe).unwrap();
        assert!(image.starts_with(b"MZ"), "a PE executable");
        let stand_ins = std::fs::read_to_string(l.out.join("prepare/lifted_stand_ins.c")).unwrap();
        for n in &names {
            assert!(stand_ins.contains(&format!(" {n}[256];")), "{n} stood in for");
        }
        let has = |what: &str| image.windows(what.len()).any(|w| w == what.as_bytes());
        assert!(has("<heapType") && has("SegmentHeap</heapType>"), "the game's manifest, with the segment heap");
        assert!(has("<activeCodePage") && has("<longPathAware"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A test's own folder, in cargo's target folder (CARGO_TARGET_DIR, else the workspace root's target/, which
/// .gitignore leaves out): never inside the checkout's tracked tree, where a VCS would take its files for sources.
/// (The root by its ancestors, not `../../..`: Windows' `std::path::absolute` resolves `..`, Unix's keeps it, and a
/// test comparing a path the code made absolute with its own would differ on one of them.)
#[cfg(test)]
pub(crate) fn testdir(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).expect("builder/crates/build-compile");
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |t| root.join(t));
    let d =
        target.join("test-scratch").join(format!("{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The folders a key names instead of spelling them ([`key::Anchors`]).
fn anchors(o: &Options, tc: &toolchain::Toolchain, p: &plan::Plan) -> key::Anchors {
    let mut a = key::Anchors::new();
    a.add("root", &o.root);
    a.add("work", &o.work);
    for (name, cc) in [("cc", &tc.cc), ("cxx", &tc.cxx)] {
        // (the compiler's install: its own headers, wherever the tools were unpacked)
        if let Some(prefix) = std::fs::canonicalize(cc).ok().and_then(|c| c.parent()?.parent().map(Path::to_path_buf)) {
            a.add(name, &prefix);
        }
    }
    let s = &o.settings;
    for (name, dir) in [("sysroot", &s.sysroot), ("mingw", &s.mingw), ("ffmpeg", &s.ffmpeg)] {
        if let Some(d) = dir {
            a.add(name, d);
        }
    }
    if let Some([v, sp, vma]) = &p.vk_headers {
        a.add("vulkan", v);
        a.add("spirv", sp);
        a.add("vma", vma);
    }
    for (name, dir) in [("ffmpeg_windows", &p.ffmpeg_windows), ("dav1d", &p.dav1d), ("ngx", &p.ngx), ("sl", &p.sl)] {
        if let Some(d) = dir {
            a.add(name, d);
        }
    }
    a
}

fn object_name(u: &Unit) -> String {
    u.object.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What a compile works out before it compiles anything.
struct Prepared {
    l: Layout,
    state: state::State,
    tc: toolchain::Toolchain,
    p: plan::Plan,
    store: store::Store,
    set: Option<prebuilt::Prebuilt>,
    compilers: HashMap<PathBuf, String>,
    anchors: key::Anchors,
}

/// The tools found, the build's own files written, the plan made, the store opened.
fn prepare(o: &Options, r: &Reporter) -> Result<Prepared> {
    let l = Layout::of(o);
    for d in [&l.obj, &l.made] {
        std::fs::create_dir_all(d).at(d)?;
    }
    let state = state::State::load(&l.out);
    let log = |s: &str| r.log(s);
    let build = match o.mode {
        Mode::ThirdPartySet(_) => toolchain::Build::ThirdPartySet,
        _ => toolchain::Build::of_tree(&o.root),
    };
    let tc = toolchain::Toolchain::find(&o.settings, &o.work, build, &log)?;

    // ---- the files the build writes
    let describe = generated::version::describe(&o.root, o.settings.version.as_deref());
    r.log(format!("version: {describe}"));
    let version = generated::version::define(&describe);
    let renderer = !matches!(o.mode, Mode::GameOnly);
    let shader_stamp = if renderer {
        generated::gen_shaders::check(&o.root)?;
        generated::write(
            &l.made.join("ui_fonts.cpp"),
            generated::fonts_cpp(&o.root.join("third_party/fonts/libertinus"))?.as_bytes(),
        )?;
        let pre = generated::reshade_preprocessor(&o.root.join("third_party/reshade_fx/source"))?;
        generated::write(&l.made.join("reshade_preprocessor.cpp"), pre.as_bytes())?;
        Some(generated::shader_stamp::stamp(&o.root.join("gpu/vk"))?)
    } else {
        None
    };

    // ---- the compilers, and the plan
    let mut compilers = HashMap::new();
    for cc in [&tc.cc, &tc.cxx] {
        let id = state.compiler(cc, || key::compiler_identity(cc))?;
        compilers.insert(cc.clone(), id);
    }
    let vk_pgo = if renderer {
        vk_profile::choose(&o.settings.vk_pgo, &o.root, &o.work, &tc.cc, &tc.target, &log)?
    } else {
        o.settings.vk_pgo.clone()
    };
    let api_version = generated::version::api_define(&o.root).at(o.root.join("gpu/vk/vk_api.h"))?;
    let inputs = plan::Inputs { options: o, tc: &tc, layout: &l, version, api_version, shader_stamp, vk_pgo };
    let p = plan::plan(&inputs)?;
    for n in &p.notes {
        r.log(n.as_str());
    }
    let store = store::Store::open(&o.store_dir());
    let set_dir = match &o.mode {
        // (the release's set: compiled, but for the objects a set named outright (LONGSHOT_THIRD_PARTY_OBJECTS: the last
        // release's, `longshot-packager release last-objects`) holds by their keys, taken as they are; never the set written now)
        Mode::ThirdPartySet(out) => match &o.settings.third_party_objects {
            Some(Some(seed)) if seed != out => Some(seed.clone()),
            _ => None,
        },
        // (a build from source on a CPU without x86-64-v3 compiles its third-party code for this CPU: never the set)
        _ if !tc.takes_prebuilt() => None,
        _ => prebuilt::folder(&o.settings.third_party_objects, &o.root),
    };
    let set = set_dir.as_deref().and_then(prebuilt::Prebuilt::open);
    let anchors = anchors(o, &tc, &p);
    Ok(Prepared { l, state, tc, p, store, set, compilers, anchors })
}

/// What a unit would come to, as [`preview`] tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Its object is the one in the build already.
    UpToDate,
    /// Its object would be taken from the store (or the prebuilt set).
    Stored,
    /// It would be compiled.
    Compile,
}

/// One unit of a preview.
#[derive(Clone, Debug)]
pub struct Preview {
    /// The unit, with its flags.
    pub unit: Unit,
    /// Its base key.
    pub base: String,
    /// Its object key, when known now.
    pub key: Option<String>,
    /// What it would come to.
    pub fate: Fate,
}

/// What [`run`] would compile, and every unit's flags and keys, compiling nothing and linking nothing (the build's own
/// generated files are written; the prebuilt set's objects found are copied into the store).
pub fn preview(o: &Options, r: &Reporter) -> Result<Vec<Preview>> {
    let pr = prepare(o, r)?;
    let mut keys = Keys::new(pr.anchors.clone(), &pr.state, &pr.store, pr.set.as_ref(), pr.compilers.clone());
    keys.ir = o.ir_text.clone();
    let mut out = Vec::new();
    for u in &pr.p.units {
        // (a lifted unit whose text is not made yet: its key is not known, and it would be made and compiled)
        let base = keys.base(u)?.unwrap_or_default();
        let key = if base.is_empty() { None } else { keys.find(&base, u.third_party) };
        let fate = match &key {
            Some(k) if compile::up_to_date(&u.object, k) => Fate::UpToDate,
            Some(_) => Fate::Stored,
            None => Fate::Compile,
        };
        out.push(Preview { unit: u.clone(), base, key, fate });
    }
    let _ = pr.state.save();
    Ok(out)
}

/// Does the compile [`Options`] ask for, saying what it does through `r`.
pub fn run(o: &Options, r: &Reporter) -> Result<Outcome> {
    let t0 = Instant::now();
    let Prepared { l, state, tc, p, store, set, compilers, anchors } = prepare(o, r)?;
    let mut keys = Keys::new(anchors, &state, &store, set.as_ref(), compilers);
    keys.ir = o.ir_text.clone();
    let units = &p.units;

    if o.mode == Mode::DryRun {
        let missing: Vec<PathBuf> = units.iter().filter(|u| !u.source.is_file()).map(|u| u.source.clone()).collect();
        let tp: Vec<&Unit> = units.iter().filter(|u| u.third_party && u.source.is_file()).collect();
        let held = match &set {
            Some(s) => tp
                .iter()
                .filter(|u| keys.base(u).ok().flatten().is_some_and(|b| s.holds(&b, |h| keys.header(h))))
                .count(),
            None => 0,
        };
        r.log(format!("dry run: {} files to compile besides the lift's, {} missing", units.len(), missing.len()));
        // (a release's check: the program carries the game's Rust for this tree and platform, so a player's build
        // compiles no Rust; `longshot-builder dev release dry-run` looks for the line)
        if rust::has_rust(&o.root) {
            let held = rust::carried_for(o.carried_rust.as_ref(), rust::Target::of(&tc)).is_some();
            r.log(format!(
                "dry run: the game's Rust: {}",
                if held { "carried for this tree" } else { "not carried: cargo would build it" }
            ));
        }
        for m in &missing {
            r.log(format!("    missing: {}", m.display()));
        }
        let _ = state.save();
        return Ok(Outcome::DryRun { units: units.len(), missing, prebuilt: (held, tp.len()) });
    }

    // ---- each unit's key, what the store holds, and the compile of the rest
    let jobs = build_core::jobs::chosen(o.jobs, o.settings.jobs_env.as_deref())?;
    let gate = o
        .settings
        .mem_gate
        .then(|| o.gate.clone().unwrap_or_else(|| std::sync::Arc::new(build_core::memory::Gate::from_env())));
    let compdb_dir = l.out.clone();
    let lift_dir = l.gen_dir.clone();
    let cc_id = keys.compilers[&tc.cc].clone();
    // (the renderer and the shader preparation's driver first, linked as soon as their units are, on a thread of their
    // own while the game's units compile, the driver told then: o.early. Never for a game of another system, a Windows
    // game built on Linux, whose driver could not run here)
    let tell = o
        .early
        .as_ref()
        .filter(|_| p.link_game && tc.windows == cfg!(windows) && units.iter().any(|u| u.module == Module::Renderer));
    let wanted = |u: &Unit| u.module == Module::Renderer || in_prepare(u);
    // (the game's Rust, cargo's build of it a minute cold, on a thread of its own beside the C: the links take it)
    let rust = RustLink::default();
    let c = std::thread::scope(|sc| {
        if p.link_game && !matches!(o.mode, Mode::ThirdPartySet(_)) {
            let (tc, l, rust) = (&tc, &l, &rust);
            sc.spawn(move || rust.start(o, r, tc, l));
        }
        let then = || {
            let Some(tell) = tell else { return };
            let (tc, l, p, cc_id, rust) = (&tc, &l, &p, &cc_id, &rust);
            sc.spawn(move || {
                let t = Instant::now();
                let module = match link_renderer(o, r, tc, l, p, cc_id, jobs) {
                    Ok(Ok(Some(m))) => m,
                    _ => return, // (the link after the compile says why)
                };
                match link_prepare(o, r, tc, l, p, cc_id, jobs, rust) {
                    Ok(Some(driver)) => {
                        r.log(format!(
                            "the renderer and the shader preparation's driver linked early ({:.1}s): the preparation starts",
                            compile::since(t)
                        ));
                        tell.0.ready(&module, &driver);
                    }
                    Ok(None) => {}
                    Err(e) => r.log(format!("the shader preparation's driver: {e}")),
                }
            });
        };
        let early = tell.map(|_| Early { wanted: &wanted, then: &then });
        compile_all(
            units,
            &keys,
            &Session { jobs, gate: gate.as_deref(), reporter: r, compdb: Some((&compdb_dir, &lift_dir)), early },
        )
    })?;
    state.save()?;
    if !c.failed.is_empty() {
        return Ok(Outcome::Failed(Failure {
            stopped: Stopped::Compile,
            units: c.failed,
            text: String::new(),
            objects: Vec::new(),
        }));
    }
    let (key, base, compiled, retried, seconds_by) = (c.keys, c.bases, c.compiled, c.retried, c.seconds_by);
    let used: Vec<String> = key.iter().flatten().cloned().collect();

    if let Mode::ThirdPartySet(out) = &o.mode {
        let made: Vec<(&Unit, String, String)> =
            units.iter().enumerate().filter_map(|(i, u)| Some((u, base[i].clone()?, key[i].clone()?))).collect();
        let objects = prebuilt::write(out, &o.root, &store, &made)?;
        let bytes = objects.values().map(|h| h.size).sum();
        r.log(format!("the third-party objects: {} in {} ({} MB)", objects.len(), out.display(), bytes >> 20));
        return Ok(Outcome::ThirdPartySet { objects: objects.len(), bytes });
    }

    // ---- the links
    let linked = links(o, r, &tc, &l, &p, &cc_id, jobs, &rust)?;
    let _ = state.save();
    match linked {
        Err(mut f) => {
            let renderer = f.stopped == Stopped::RendererLink;
            f.objects = units
                .iter()
                .enumerate()
                .filter(|(_, u)| (u.module == Module::Renderer) == renderer)
                .filter_map(|(i, _)| key[i].clone())
                .collect();
            Ok(Outcome::Failed(f))
        }
        Ok(Linked { game, game_module, renderer }) => Ok(Outcome::Built(Built {
            units: units.len(),
            compiled: compiled + retried,
            retried,
            compiler_seconds: seconds_by,
            seconds: compile::since(t0),
            game,
            game_module,
            renderer,
            keys: used,
        })),
    }
}

/// How the compile of a list of units is run.
pub struct Session<'a> {
    /// Compilers at once.
    pub jobs: usize,
    /// The memory gate (`None`: the job count alone).
    pub gate: Option<&'a build_core::memory::Gate>,
    /// Where events go.
    pub reporter: &'a Reporter,
    /// Where to write `compile_commands.json`, and the lift's folder it leaves out.
    pub compdb: Option<(&'a Path, &'a Path)>,
    /// Units to compile before the others, and what to do once they all are ([`Early`]).
    pub early: Option<Early<'a>>,
}

/// Units to compile first, and what is done (in the compile's own thread: quick) once every one of them is: the
/// renderer's and the shader preparation's driver's, for their links while the game's units compile ([`run`]).
pub struct Early<'a> {
    /// Whether a unit is one of them.
    pub wanted: &'a (dyn Fn(&Unit) -> bool + Sync),
    /// Called once, when the last of them is compiled (at once when none needs compiling); never after a failure.
    pub then: &'a (dyn Fn() + Sync),
}

/// What [`compile_all`] made of the units.
#[derive(Debug, Default)]
pub struct Compiled {
    /// Each unit's base key (`None`: a lifted unit whose text was made, its object stored by its key).
    pub bases: Vec<Option<String>>,
    /// Each unit's object key (`None`: compiled but not stored, or failed).
    pub keys: Vec<Option<String>>,
    /// Units compiled now (retried ones included).
    pub compiled: usize,
    /// Units compiled again alone after failing among others.
    pub retried: usize,
    /// Units that did not compile, alone either.
    pub failed: Vec<FailedUnit>,
    /// The compilers' seconds, summed (game, renderer).
    pub seconds_by: (f64, f64),
}

/// Every unit's key worked out, what the store holds taken, and the rest compiled under the gate, the longest first;
/// a unit that failed among others (out of memory, most likely) compiled again alone at the end.
pub fn compile_all(units: &[Unit], keys: &Keys, s: &Session) -> Result<Compiled> {
    let (r, state, store, jobs) = (s.reporter, keys.state, keys.store, s.jobs);
    let bases = parallel(units.len(), jobs, |i| keys.base(&units[i]));
    let mut base = Vec::with_capacity(units.len());
    for b in bases {
        base.push(b?);
    }
    let mut key: Vec<Option<String>> = vec![None; units.len()];
    let mut work = Vec::new();
    for (i, u) in units.iter().enumerate() {
        if let Some(k) = base[i].as_deref().and_then(|b| keys.find(b, u.third_party)) {
            if compile::up_to_date(&u.object, &k) {
                store.used(&k);
                key[i] = Some(k);
                continue;
            }
            if compile::take(u, &k, store)? {
                key[i] = Some(k);
                continue;
            }
        }
        work.push(i);
    }
    for (i, u) in units.iter().enumerate() {
        if key[i].is_some() {
            r.send(Event::Unit { name: u.name.clone(), seconds: 0.0, result: UnitResult::Cached });
        }
    }
    r.send(Event::CompilePlan { changed: work.len(), total: units.len() });
    if let Some((dir, lift_dir)) = s.compdb {
        let compdb: Vec<(Vec<String>, PathBuf, PathBuf)> = units
            .iter()
            .filter(|u| u.source.parent() != Some(lift_dir))
            .map(|u| (compile::command(u), u.source.clone(), u.object.clone()))
            .collect();
        link::write_compdb(dir, &compdb);
    }

    // (a lifted unit's text not in gen/: the size the lift listed, or estimated)
    let size =
        |u: &Unit| std::fs::metadata(&u.source).map_or_else(|_| u.listed.as_ref().map_or(0, |l| l.bytes), |m| m.len());
    let mut expect = vec![0.0; units.len()];
    let mut need = vec![0u64; units.len()];
    for &i in &work {
        let u = &units[i];
        let n = object_name(u);
        expect[i] = compile::seconds(u, size(u), state.seconds(&n));
        need[i] = compile::mem_need(u, size(u), state.peak_mb(&n));
    }
    // (the longest first: no long one starts late and runs alone at the end; the early ones before all others, the
    // longest of them first)
    let early = |i: usize| s.early.as_ref().is_some_and(|e| (e.wanted)(&units[i]));
    work.sort_by(|&a, &b| early(b).cmp(&early(a)).then(expect[b].total_cmp(&expect[a])).then(a.cmp(&b)));
    let mut early_left = work.iter().filter(|&&i| early(i)).count();
    let early_then = || {
        if let Some(e) = &s.early {
            (e.then)();
        }
    };
    if early_left == 0 {
        early_then();
    }
    let eta_workers = s.gate.map_or(jobs, |g| g.expected(jobs, 1500));
    let mut pending: HashMap<usize, f64> = work.iter().map(|&i| (i, expect[i])).collect();
    let eta = |pending: &HashMap<usize, f64>| {
        let v: Vec<f64> = pending.values().copied().collect();
        schedule::eta(&v, eta_workers).round() as u64
    };
    r.send(Event::Eta { seconds: eta(&pending) });
    r.log(format!("{} units, {} to compile, {jobs} jobs", units.len(), work.len()));
    let t_compile = Instant::now();
    // (the progress by each unit's share of the expected time, not by the count: the longest go first, and the many
    // small ones are a tenth of the time)
    let total_expected: f64 = work.iter().map(|&i| expect[i]).sum::<f64>().max(1e-9);
    let mut done_expected = 0.0;
    r.progress(0.0);
    let mut failed: Vec<(usize, String, bool, Option<String>)> = Vec::new();
    let mut fatal: Option<Error> = None;
    let mut seconds_by = (0.0, 0.0);
    let mut compiled = 0usize;
    let one = |i: usize, ticket: Option<&build_core::memory::Ticket<'_>>| {
        let t = Instant::now();
        let mut peak = 0;
        let made = compile::compile(&units[i], base[i].as_deref(), keys, ticket, &mut peak);
        (made, compile::since(t), peak)
    };
    let mut record = |i: usize, made: &Made, secs: f64, peak: u64, again: bool| {
        let u = &units[i];
        if u.module == Module::Renderer {
            seconds_by.1 += secs
        } else {
            seconds_by.0 += secs
        };
        let n = object_name(u);
        if !matches!(made, Made::Failed { .. }) {
            state.set_seconds(&n, secs);
            if peak > 0 {
                state.set_peak_mb(&n, peak);
            }
        }
        let mb = size(u) >> 20;
        let result = match (made, again) {
            (Made::Failed { .. }, _) => UnitResult::Failed,
            (Made::Stored(_), _) => UnitResult::Cached,
            (_, true) => UnitResult::Retried,
            _ => UnitResult::Compiled,
        };
        r.send(Event::Unit { name: u.name.clone(), seconds: secs, result });
        if result != UnitResult::Failed {
            done_expected += expect[i];
            r.progress(done_expected / total_expected);
        }
        if result != UnitResult::Failed {
            r.log(format!(
                "  {:<24} {mb:>4} MB  {secs:>6.0}s  ({:.0}s){}",
                u.name,
                compile::since(t_compile),
                if again { ", alone" } else { "" }
            ));
        }
    };
    schedule::run(jobs, s.gate, &work, &need, one, |i, (made, secs, peak)| match made {
        Ok(m) => {
            record(i, &m, secs, peak, false);
            if early(i) && !matches!(m, Made::Failed { .. }) {
                early_left -= 1;
                if early_left == 0 {
                    early_then();
                }
            }
            match m {
                Made::Compiled(k) => {
                    key[i] = Some(k);
                    compiled += 1;
                }
                Made::Stored(k) => key[i] = Some(k),
                Made::Unstored => compiled += 1,
                Made::Failed { text, killed, made } => {
                    let retry = killed || !cfg!(unix) || made.is_some();
                    r.trace(|| {
                        tracing::warn!(code = "compile_attempt_failed", unit = %units[i].name, retry, seconds = secs,
                        "not compiled: {} ({secs:.0}s){}:\n{}", units[i].name,
                        if retry { ", tried again alone at the end" } else { "" }, compile::short(&text, 1500))
                    });
                    failed.push((i, text, killed, made));
                    return true;
                }
            }
            pending.remove(&i);
            r.send(Event::Eta { seconds: eta(&pending) });
            true
        }
        Err(e) => {
            // (an object or its stamp not writable, the compiler gone: no more starts, the running ones end)
            fatal.get_or_insert(e);
            false
        }
    });
    if let Some(e) = fatal {
        return Err(e);
    }
    // (a compiler that ran out of memory beside the others dies by a signal: a player's 24 MB chunk did. The units that
    // failed compile again one at a time, with all the memory, before the build gives up)
    let mut still = Vec::new();
    let mut retried = 0;
    let mut changed = Vec::new(); // (lifted units whose text came out different when made again)
    for (i, text, killed, first) in std::mem::take(&mut failed) {
        // (a compile error is said once: only a compiler the system stopped is worth a try alone. Windows does not
        // always tell an out-of-memory end from another, so there every failure is tried again. A lifted unit whose
        // text was made now is tried again too: its text is made again, and the lift makes the same text from the
        // same inputs, so one that comes out different was changed by the PC's memory or processor, and compiles
        // now (players' builds stopped on one-character typos in the lift's output: main's #2305))
        if !killed && cfg!(unix) && first.is_none() {
            r.send(Event::Unit { name: units[i].name.clone(), seconds: 0.0, result: UnitResult::Failed });
            r.trace(|| tracing::error!(code = "compile_failed", unit = %units[i].name, retried = false, "FAILED {}:\n{text}", units[i].name));
            still.push(FailedUnit {
                name: units[i].name.clone(),
                from_lift: units[i].kind.from_lift(),
                text,
                changed_by_pc: false,
            });
            continue;
        }
        let (made, secs, peak) = one(i, None);
        let made = made?;
        record(i, &made, secs, peak, true);
        // (made again and other than the first: the first was the PC's. A refused text that compiles when made again
        // (a compile error, not a compiler the system stopped) was another text too)
        let differed = first.is_some()
            && match &made {
                Made::Failed { made: again, .. } => again.is_some() && *again != first,
                _ => !killed,
            };
        if differed && !matches!(made, Made::Failed { .. }) {
            changed.push(units[i].name.clone());
        }
        match made {
            Made::Compiled(k) => {
                key[i] = Some(k);
                retried += 1;
            }
            Made::Stored(k) => key[i] = Some(k),
            Made::Unstored => retried += 1,
            Made::Failed { text, .. } => {
                r.trace(|| tracing::error!(code = "compile_failed", unit = %units[i].name, retried = true, seconds = secs, "FAILED {} ({secs:.0}s, alone too):\n{text}", units[i].name));
                still.push(FailedUnit {
                    name: units[i].name.clone(),
                    from_lift: units[i].kind.from_lift(),
                    text,
                    changed_by_pc: differed,
                });
                continue;
            }
        }
        pending.remove(&i);
        r.send(Event::Eta { seconds: eta(&pending) });
    }
    if !changed.is_empty() {
        r.warn(
            "translation_damaged",
            format!(
                "{} translated file(s) ({}) came out different when made again from the same translation, which never \
                 happens on its own: this PC's memory, its processor or the drive changed what the build made. They were \
                 compiled again. If this keeps happening, turn off any memory or processor overclock (XMP, EXPO), test \
                 the memory and check the drive for errors.",
                changed.len(),
                changed.join(", ")
            ),
        );
    }
    r.log(format!("compiled in {:.0}s, {} failed", compile::since(t_compile), still.len()));
    r.log(format!(
        "compiler time (summed across parallel jobs): host and game {:.1}s, renderer {:.1}s",
        seconds_by.0, seconds_by.1
    ));
    Ok(Compiled { bases: base, keys: key, compiled, retried, failed: still, seconds_by })
}

/// `f` over `0..n`, on up to `jobs` threads, the results in order.
fn parallel<T: Send>(n: usize, jobs: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<Option<T>>> = std::sync::Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..jobs.clamp(1, n.max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let v = f(i);
                    out.lock().unwrap_or_else(|p| p.into_inner())[i] = Some(v);
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(|p| p.into_inner()).into_iter().flatten().collect()
}

/// The game's Windows resources: Longshot's desktop and window icons, and the
/// name Windows shows for the exe when the driver wrote it (`<work>/longshot_game.res`; a resource of an older
/// builder with a game icon in it is kept without the icon); and the manifest.
fn exe_resources(o: &Options, l: &Layout) -> Result<Vec<PathBuf>> {
    use generated::res;
    let mut out = Vec::new();
    let shell = match std::fs::read(o.root.join("assets/longshot-desktop.ico")) {
        Ok(ico) => Ok(ico),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::read(o.root.join("assets/longshot.ico")),
        Err(e) => return Err(Error::io(o.root.join("assets/longshot-desktop.ico"), e)),
    };
    if let Ok(ico) = shell {
        let shell = res::ico_images(&ico)?;
        let window = match std::fs::read(o.root.join("assets/longshot-window.ico")) {
            Ok(ico) => res::ico_images(&ico)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(Error::io(o.root.join("assets/longshot-window.ico"), e)),
        };
        let brand = o.work.join("longshot_brand.res");
        generated::write(&brand, &res::icon_res(&shell, &window))?;
        out.push(brand);
    }
    let named = o.work.join("longshot_game.res");
    if let Ok(cached) = std::fs::read(&named) {
        let mut use_named = named.clone();
        if !out.is_empty() {
            let title_only = res::without_icons(&cached)?;
            if title_only != cached {
                if title_only == res::icon_res(&[], &[]) {
                    use_named = PathBuf::new();
                } else {
                    use_named = o.work.join("longshot_game_title_only.res");
                    generated::write(&use_named, &title_only)?;
                }
            }
        }
        if !use_named.as_os_str().is_empty() {
            out.push(use_named);
        }
    }
    let manifest = l.out.join("longshot_manifest.res");
    generated::write(&manifest, &res::manifest_res())?;
    out.push(manifest);
    Ok(out)
}

/// The game's file name (build_core::game_layout::program_name).
pub(crate) fn game_exe_name(linux: bool) -> &'static str {
    build_core::game_layout::program_name(!linux)
}

/// A file copied beside the game when it is not there with the same bytes.
fn beside(from: &Path, to: &Path) -> Result<()> {
    if !from.is_file() {
        return Ok(());
    }
    // (the same bytes already there: left alone; a different file of the same size is copied too)
    let same = std::fs::metadata(to).map(|m| m.len()).ok() == std::fs::metadata(from).map(|m| m.len()).ok()
        && matches!((std::fs::read(from), std::fs::read(to)), (Ok(a), Ok(b)) if a == b);
    if !same {
        // (copied to a temporary name first and renamed over the old copy, so a failed copy leaves the installed one in place)
        // (a fresh name for each copy (process id and a counter), so it is never a configured input sitting in the same folder)
        // (fs::copy keeps its source's permissions, a read-only one too (Homebrew's 0444 dylibs, a package store's DLL): the
        // copy is made the owner's to write. Windows refuses a rename over a read-only file, so an older read-only copy is
        // made writable first there; its rename says why if that fails. Unix renames over one as it is)
        let tmp = build_base::fsx::temporary(to);
        #[cfg(windows)]
        let _ = owner_writable(to);
        let placed = std::fs::copy(from, &tmp)
            .at(&tmp)
            .and_then(|_| owner_writable(&tmp))
            .and_then(|()| std::fs::rename(&tmp, to).at(to));
        if let Err(e) = placed {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(())
}

/// `path` made writable by its owner when it is a read-only file (build_base::fsx::owner_writable). A link is left as
/// it is, never its target's permissions changed; nothing there, nothing to do.
fn owner_writable(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.permissions().readonly() => {
            std::fs::set_permissions(path, build_base::fsx::owner_writable(m.permissions())).at(path)
        }
        _ => Ok(()),
    }
}

/// The OpenXR loader `name` from the tool's folder `from` (`LONGSHOT_OPENXR`) in the build folder `out`, by [`beside`]
/// (the same bytes left alone, other bytes renamed in over the last copy, a read-only one too); a tool folder without it
/// is an error that names the variable. With no tool, an earlier build's taken out, so the finish installs none.
fn place_loader(from: Option<&Path>, out: &Path, name: &str) -> Result<()> {
    let to = out.join(name);
    match from {
        Some(dir) if !dir.join(name).is_file() => Err(Error::format(
            dir.join(name).display().to_string(),
            format!("LONGSHOT_OPENXR (tools.lock's openxr) has no {name}"),
        )),
        Some(dir) => beside(&dir.join(name), &to),
        None => {
            // (Windows may refuse a read-only file's removal: made writable first, the removal says why if that fails)
            #[cfg(windows)]
            let _ = owner_writable(&to);
            build_base::fsx::remove_file(&to)
        }
    }
}

#[cfg(test)]
mod place_loader_tests {
    use super::*;

    #[test]
    fn the_loader_is_the_tool_s_every_time_and_none_without_it() {
        let d = crate::testdir("place-loader");
        let (tool, out) = (d.join("tools/openxr"), d.join("build"));
        std::fs::create_dir_all(&tool).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let src = tool.join(OPENXR_LOADER_SO);
        std::fs::write(&src, b"loader 2").unwrap();
        std::fs::write(out.join(OPENXR_LOADER_SO), b"loader 1").unwrap();
        place_loader(Some(&tool), &out, OPENXR_LOADER_SO).unwrap();
        assert_eq!(std::fs::read(out.join(OPENXR_LOADER_SO)).unwrap(), b"loader 2", "the same size, replaced");
        place_loader(None, &out, OPENXR_LOADER_SO).unwrap();
        assert!(!out.join(OPENXR_LOADER_SO).exists(), "no tool: the earlier build's taken out");
        place_loader(None, &out, OPENXR_LOADER_SO).unwrap();
        assert!(place_loader(Some(&d.join("none")), &out, OPENXR_LOADER_SO).is_err(), "a tool without its file");
        // (the same bytes again: left alone, nothing but the loader in the folder, no temporary copy)
        std::fs::write(&src, b"loader 2").unwrap();
        place_loader(Some(&tool), &out, OPENXR_LOADER_SO).unwrap();
        let before = std::fs::metadata(out.join(OPENXR_LOADER_SO)).unwrap().modified().unwrap();
        place_loader(Some(&tool), &out, OPENXR_LOADER_SO).unwrap();
        assert_eq!(std::fs::metadata(out.join(OPENXR_LOADER_SO)).unwrap().modified().unwrap(), before, "left alone");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1, "no temporary copy left");
        // (a read-only source, as a package store's: its copy is the builder's to replace and remove. On Windows, which
        // refuses a rename over a read-only file (and may refuse its removal), what LONGSHOT_OPENXR naming a read-only DLL
        // comes to)
        let set_readonly = |path: &Path, ro: bool| {
            let mut p = std::fs::metadata(path).unwrap().permissions();
            p.set_readonly(ro);
            std::fs::set_permissions(path, p).unwrap();
        };
        let copy = out.join(OPENXR_LOADER_SO);
        std::fs::write(&src, b"loader 3").unwrap();
        set_readonly(&src, true);
        place_loader(Some(&tool), &out, OPENXR_LOADER_SO).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"loader 3");
        assert!(!std::fs::metadata(&copy).unwrap().permissions().readonly(), "the copy is writable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let (from, mode) = (
                std::fs::metadata(&src).unwrap().permissions().mode() & 0o777,
                std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            );
            assert_eq!(mode, from | 0o200, "the source's mode and the owner's write bit alone: {from:o}, {mode:o}");
        }
        // (a read-only copy an older build left (beside() kept the source's attribute): replaced by new bytes...)
        set_readonly(&src, false);
        std::fs::write(&src, b"loader 4").unwrap();
        set_readonly(&copy, true);
        place_loader(Some(&tool), &out, OPENXR_LOADER_SO).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"loader 4", "a read-only copy replaced");
        assert!(!std::fs::metadata(&copy).unwrap().permissions().readonly());
        // (...and taken out by a build without the tool)
        set_readonly(&copy, true);
        place_loader(None, &out, OPENXR_LOADER_SO).unwrap();
        assert!(!copy.exists(), "a read-only copy taken out");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "no temporary copy left");
        place_loader(None, &out, OPENXR_LOADER_SO).unwrap();
        assert!(!out.join(OPENXR_LOADER_SO).exists());
    }
}

/// What the links made.
struct Linked {
    game: Option<PathBuf>,
    game_module: Option<PathBuf>,
    renderer: Option<PathBuf>,
}

type Links = std::result::Result<Linked, Failure>;

fn link_failure(stopped: Stopped, text: String) -> Links {
    Err(Failure { stopped, units: Vec::new(), text, objects: Vec::new() })
}

/// The game's executable and the renderer's module, linked (or found as the last links left them).
#[allow(clippy::too_many_arguments)]
fn links(
    o: &Options,
    r: &Reporter,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    cc_id: &str,
    jobs: usize,
    rust: &RustLink,
) -> Result<Links> {
    let s = &o.settings;
    let linux = !tc.windows && !tc.macos;
    let log = |t: &str| r.log(t);
    let objs = |m: Module| p.units.iter().filter(|u| u.module == m).map(|u| u.object.clone()).collect::<Vec<_>>();
    // (lld's own threads: the link runs alone, after the compile, with the build's workers)
    let threads = tc.linker(&[if linux {
        format!("--threads={jobs}")
    } else if tc.windows {
        format!("/threads:{jobs}")
    } else {
        String::new()
    }]);
    // (Windows' are WINDOWS_HOST_LIBS, in windows_exe_link)
    let host_libs: Vec<String> =
        if linux { ["-lpthread", "-ldl", "-lm"].map(String::from).to_vec() } else { Vec::new() };
    let mut game = None;
    let mut game_module = None;
    // (RX_GAME_MODULE: the module first, whose imports the executable then keeps and exports)
    let mut import_files = Vec::new();
    let mut imports = link::Imports::default();
    if p.link_game && p.split {
        let so = l.out.join(GAME_MODULE_SO);
        match link_game_module(r, tc, l, p, cc_id, &threads, &so)? {
            Ok(i) => imports = i,
            Err(f) => return Ok(Err(f)),
        }
        let (script, list) = (l.out.join("game_imports.ld"), l.out.join("game_imports.list"));
        link::write_import_lists(&script, &list, &imports)?;
        import_files =
            vec![script.display().to_string(), format!("-Wl,--export-dynamic-symbol-list={}", list.display())];
        game_module = Some(so);
    }
    if p.link_game {
        let exe = l.out.join(game_exe_name(!tc.windows));
        let rsp = l.out.join("objs.rsp");
        link::response_file(&rsp, &objs(Module::Game))?;
        let rust_link = rust.get(o, r, tc, l)?;
        let mut cmd: Vec<String>;
        if tc.macos {
            // (Mach-O: the C driver, Apple's SDK/deployment target, dead stripping, the host's symbols the renderer reads by
            // name exported, and a map; no ELF flags. The hot-order file is not produced by the Rust lift, so it is omitted.)
            cmd = vec![if s.tracy { &tc.cxx } else { &tc.cc }.display().to_string()];
            if s.tracy {
                cmd.extend(tc.cxx_mode.iter().cloned());
            }
            cmd.extend(tc.target.iter().cloned());
            cmd.extend(tc.native_link.iter().cloned());
            cmd.extend(["-o".into(), exe.display().to_string()]);
            cmd.extend(tc.linker(&[
                "-map".into(),
                format!("{}.map", exe.display()),
                "-dead_strip".into(),
                "-undefined".into(),
                "error".into(),
                "-headerpad_max_install_names".into(),
                "-exported_symbol".into(),
                "_hos_posix_*".into(),
                "-exported_symbol".into(),
                "_hos_sdl_audio_*".into(),
                "-rpath".into(),
                "@executable_path".into(),
            ]));
            cmd.push(format!("@{}", rsp.display()));
            cmd.extend(rust_link.iter().cloned());
            // (the game's Rust carries C++, the mods' shader compiler's: the system's libc++ after it, as linux_cxx_runtime)
            cmd.push("-lc++".into());
            cmd.extend(p.ffmpeg_macos_libs.iter().cloned());
            cmd.extend(host_libs.iter().cloned());
        } else if linux {
            // (Tracy's client is C++: the C++ driver links, its runtime inside, its C API exported for the renderer)
            cmd = vec![if s.tracy { &tc.cxx } else { &tc.cc }.display().to_string()];
            if s.tracy {
                cmd.extend(tc.cxx_mode.iter().cloned());
            }
            cmd.extend(tc.target.iter().cloned());
            cmd.extend(["-fuse-ld=lld".into(), "-o".into(), exe.display().to_string()]);
            cmd.extend(tc.linker(&[format!("-Map={}.map", exe.display())]));
            // (--export-dynamic-symbol: the window's state, which the renderer's own Win32 calls read by name)
            // (the guest profile's call graph orders the functions: hfsort, not lld's default cdsort, which took 10.6 s
            // of an 11.4 s link of the game with its profile, every relink; hfsort 0.9 s in all, and the same fps,
            // 1 % low and game time in play: docs/dev/reference/builder.md, the compile)
            cmd.extend([
                "-Wl,--gc-sections".into(),
                "-Wl,--call-graph-profile-sort=hfsort".into(),
                "-Wl,--export-dynamic-symbol=hos_posix_*".into(),
                // (the file layer's client, which the renderer's own copy of host/hos_file_linux.c finds by name)
                "-Wl,--export-dynamic-symbol=game_builder_file_fd".into(),
                format!("@{}", rsp.display()),
            ]);
            cmd.extend(linux_file_wraps());
            cmd.extend(linux_file_exports());
            cmd.extend(rust_link.iter().cloned());
            cmd.extend(import_files.iter().cloned());
            if s.tracy {
                cmd.extend(
                    ["-Wl,--export-dynamic-symbol=___tracy_*", "-static-libstdc++", "-static-libgcc"].map(String::from),
                );
            } else {
                cmd.extend(linux_cxx_runtime());
            }
            cmd.extend(p.ffmpeg_linux_libs.iter().cloned());
            cmd.extend(host_libs.iter().cloned());
        } else {
            cmd = windows_exe_link(o, tc, l, p, &exe, &rsp, &rust_link, true)?;
            if s.tracy {
                // (the client's sockets, the user name it shows the viewer, and its C API's import library for the renderer)
                cmd.extend(["-lws2_32".into(), "-lsecur32".into()]);
                cmd.extend(tc.linker(&[format!("/implib:{}", l.out.join("longshot_tracy.lib").display())]));
            }
        }
        if !p.split {
            cmd.extend(p.hot_lto_link.iter().cloned());
        }
        cmd.extend(threads.iter().cloned());
        let t = Instant::now();
        let res = link::run(&cmd, &exe, cc_id, &log)?;
        if !res.ok {
            let undefined = res.undefined();
            r.trace(|| tracing::error!(code = "link_failed", output = %exe.display(), undefined = undefined.len(), seconds = compile::since(t), "link FAILED: {} undefined symbols", undefined.len()));
            let text = if undefined.is_empty() {
                compile::short(&res.said, 3000)
            } else {
                undefined.iter().take(60).cloned().collect::<Vec<_>>().join("\n")
            };
            r.log(text.as_str());
            return Ok(link_failure(Stopped::GameLink, text));
        }
        if let Some(too_big) = link::image_too_big(&exe) {
            r.log(too_big.as_str());
            return Ok(link_failure(Stopped::GameLink, too_big));
        }
        if !res.skipped {
            let mb = std::fs::metadata(&exe).map_or(0, |m| m.len() >> 20);
            r.log(format!("linked {}: {mb} MB ({:.0}s)", exe.display(), compile::since(t)));
        }
        if game_module.is_some() {
            // (the design's export-list check: every import of the module defined by the executable, else the module
            // would not load, RTLD_NOW naming one symbol at a time)
            let missing = link::missing_exports(&exe, &imports)?;
            if !missing.is_empty() {
                let text = format!(
                    "link FAILED: the game module needs {} symbol(s) the game's executable does not export: {}",
                    missing.len(),
                    missing.iter().take(60).cloned().collect::<Vec<_>>().join(", ")
                );
                r.log(text.as_str());
                let _ = std::fs::remove_file(&exe);
                return Ok(link_failure(Stopped::GameLink, text));
            }
            r.log(format!(
                "the game module's {} imports ({} weak) are the executable's exports",
                imports.strong.len() + imports.weak.len(),
                imports.weak.len()
            ));
        }
        if linux {
            if let Some(sdl) = s.sdl2.as_ref().filter(|p| p.exists()) {
                std::fs::copy(sdl, l.out.join("libSDL2-2.0.so.0")).at(sdl)?; // (tools.lock's sdl)
            }
            place_loader(s.openxr.as_deref(), &l.out, OPENXR_LOADER_SO)?;
        } else if tc.macos {
            // (the runtime dylibs beside the game: SDL by name, MoltenVK directly or under the loader, SDL3 for the compat SDL2;
            // FFmpeg stays where the compile linked it (an absolute prefix), for this Mac's own build)
            for (path, name) in [
                (s.sdl2.as_ref(), "libSDL2-2.0.0.dylib"),
                (s.moltenvk.as_ref(), "libMoltenVK.dylib"),
                (s.sdl3.as_ref(), "libSDL3.0.dylib"),
                (s.vulkan_loader.as_ref(), "libvulkan.1.dylib"),
                (s.kosmickrisp.as_ref(), "libvulkan_kosmickrisp.dylib"),
            ] {
                let at = l.out.join(name);
                if let Some(p) = path.filter(|p| p.is_file()) {
                    beside(p, &at)?;
                } else if at.exists() {
                    // (not packaged this time: an earlier build's would be packaged again, and the game would load it)
                    std::fs::remove_file(&at).at(&at)?;
                }
            }
            // (under the loader, each packaged driver's manifest beside it, the one the game names in VK_DRIVER_FILES
            // (host/posix/darwin_vulkan.c): the loader finds no system driver on a Mac without one. A driver not packaged
            // this time loses the manifest an earlier build wrote)
            let loader = s.vulkan_loader.as_ref().is_some_and(|p| p.is_file());
            for (path, lib, json, portability) in [
                (s.moltenvk.as_ref(), "libMoltenVK.dylib", "vulkan_moltenvk_icd.json", true),
                (s.kosmickrisp.as_ref(), "libvulkan_kosmickrisp.dylib", "vulkan_kosmickrisp_icd.json", false),
            ] {
                let at = l.out.join(json);
                if loader && path.is_some_and(|p| p.is_file()) {
                    std::fs::write(&at, icd_manifest(lib, portability)).at(&at)?;
                } else if at.exists() {
                    std::fs::remove_file(&at).at(&at)?;
                }
            }
        } else {
            ffmpeg_dlls_into(p, &l.out)?;
            // (SDL2.dll is sdl2-compat over SDL3, the controllers' library: host/pad_sdl.c. The builder's sdl tool, else
            // the tree's third_party/sdl2)
            let sdl = s.sdl_dir.clone().unwrap_or_else(|| o.root.join("third_party/sdl2"));
            for f in ["SDL2.dll", "SDL3.dll"] {
                beside(&sdl.join(f), &l.out.join(f))?;
            }
            place_loader(s.openxr.as_deref(), &l.out, OPENXR_LOADER_DLL)?;
        }
        game = Some(exe);
    }
    let module = match link_renderer(o, r, tc, l, p, cc_id, jobs)? {
        Ok(m) => m,
        Err(f) => return Ok(Err(f)),
    };
    Ok(Ok(Linked { game, game_module, renderer: module }))
}

/// (macOS) A Vulkan loader's driver manifest for `lib` beside it (the loader reads a `./` path from the manifest's own
/// folder); `portability`: a driver the loader lists only to an instance that asks for portability drivers (MoltenVK).
fn icd_manifest(lib: &str, portability: bool) -> String {
    format!(
        "{{\n  \"file_format_version\": \"1.0.1\",\n  \"ICD\": {{\n    \"library_path\": \"./{lib}\",\n    \
         \"api_version\": \"1.3.0\",\n    \"is_portability_driver\": {portability}\n  }}\n}}\n"
    )
}

/// The Windows host's system libraries, on the game's link and the shader preparation's driver's. (setupapi:
/// host/hos_sdl.c's pads' containers; winusb and hid: build_core's Switch 2 Pro driver, in the builder's pads: the game
/// links build_core, whose objects name WinUSB's and HID's calls)
const WINDOWS_HOST_LIBS: [&str; 11] = [
    "-lwinhttp",
    "-luser32",
    "-lwinmm",
    "-ladvapi32",
    "-lole32",
    "-lshell32",
    "-lgdi32",
    "-ldbghelp",
    "-lsetupapi",
    "-lwinusb",
    "-lhid",
];

/// The Windows game's executable link at `exe`, its lld's threads and Tracy's parts aside: the objects in `rsp`, the
/// game's Rust (`rust`), the host's system libraries, the game's resources ([`exe_resources`]: its manifest, whose
/// segment heap the shader preparation's worker count reads, and its name and icons), FFmpeg and dav1d, and
/// llvm-mingw's C++ runtime. One command for the game ([`links`], with its `map`) and the shader preparation's driver
/// ([`link_prepare`]), so the driver is the same program as the game but the lifted code.
#[allow(clippy::too_many_arguments)]
fn windows_exe_link(
    o: &Options,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    exe: &Path,
    rsp: &Path,
    rust: &[String],
    map: bool,
) -> Result<Vec<String>> {
    let mut cmd = vec![tc.cc.display().to_string()];
    cmd.extend(tc.native_target.iter().cloned());
    cmd.extend(tc.native_link.iter().cloned());
    cmd.extend(["-o".into(), exe.display().to_string()]);
    if map {
        cmd.extend(tc.linker(&[format!("/map:{}", exe.with_extension("map").display())]));
    }
    cmd.extend([tc.link_opt("/stack:8388608"), format!("@{}", rsp.display())]);
    cmd.extend(rust.iter().cloned());
    cmd.extend(WINDOWS_HOST_LIBS.map(String::from));
    cmd.extend(exe_resources(o, l)?.iter().map(|p| p.display().to_string()));
    if o.settings.release {
        // (no console window)
        cmd.extend([tc.link_opt("/subsystem:windows"), tc.link_opt("/entry:mainCRTStartup")]);
    }
    if let Some(ff) = &p.ffmpeg_windows {
        cmd.extend(packages::ffmpeg_windows_libs(ff).iter().map(|p| p.display().to_string()));
        cmd.extend(["-lbcrypt", "-lmfplat", "-lmfuuid", "-lstrmiids", "-lole32"].map(String::from));
    }
    if let Some(d) = &p.dav1d {
        cmd.push(d.join("lib/libdav1d.a").display().to_string());
    }
    if tc.mingw.is_some() {
        cmd.extend(["-lc++".into(), "-lunwind".into()]); // (llvm-mingw: the C++ parts' runtime, linked in)
    }
    Ok(cmd)
}

/// A shared FFmpeg's DLLs copied into folder `to` (beside the game, or the shader preparation's driver), which the
/// executable imports; the static one (tools.lock's) has none.
fn ffmpeg_dlls_into(p: &plan::Plan, to: &Path) -> Result<()> {
    if let Some(bin) = p.ffmpeg_windows.as_ref().map(|f| f.join("bin")).filter(|b| b.is_dir()) {
        for e in std::fs::read_dir(&bin).at(&bin)?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".dll") && packages::FFMPEG_LIBS.iter().any(|lib| n.starts_with(&format!("{lib}-"))) {
                std::fs::copy(e.path(), to.join(&n)).at(to.join(&n))?;
            }
        }
    }
    Ok(())
}

/// The file calls the confined game's file layer wraps (host/hos_file_linux.c), at the executable's link and the
/// renderer's (Linux): every call of these in the link (the host's C, the renderer's C++ and its static libstdc++, the
/// game's Rust std) goes to its `__wrap_` function, which calls the real one first and asks the builder on `EACCES`.
pub const LINUX_FILE_WRAPS: [&str; 30] = [
    "open",
    "open64",
    "openat",
    "openat64",
    "creat",
    "creat64",
    "fopen",
    "fopen64",
    "freopen",
    "freopen64",
    "opendir",
    "mkdir",
    "mkdirat",
    "rmdir",
    "unlink",
    "unlinkat",
    "remove",
    "rename",
    "renameat",
    "renameat2",
    "truncate",
    "truncate64",
    "mkstemp",
    "mkstemp64",
    "mkostemp",
    "mkostemp64",
    // (_FORTIFY_SOURCE's opens: libstdc++.a's std::filesystem calls __openat_2)
    "__open_2",
    "__open64_2",
    "__openat_2",
    "__openat64_2",
];

/// [`LINUX_FILE_WRAPS`] exported by the executable under their plain names (host/hos_file_linux.c's
/// hos_file_foreign): the executable is first in every library's lookup, so the other libraries' file calls (Mesa's,
/// the Vulkan loader's, a Vulkan layer's) reach the same file layer as the game's own.
#[must_use]
pub fn linux_file_exports() -> Vec<String> {
    LINUX_FILE_WRAPS.iter().map(|n| format!("-Wl,--export-dynamic-symbol={n}")).collect()
}

/// [`LINUX_FILE_WRAPS`] as the link's arguments.
#[must_use]
pub fn linux_file_wraps() -> Vec<String> {
    LINUX_FILE_WRAPS.iter().map(|n| format!("-Wl,--wrap={n}")).collect()
}

/// The game module's file, beside the game's executable (host/game_module.c looks there).
pub const GAME_MODULE_SO: &str = "game.so";

/// The game module (Linux): its objects linked `-shared` with ls_game_module its one export (the version script),
/// its sections collected and its functions ordered by the guest profile as the one executable's are; and what it
/// imports. Its replace sites' thread-local (`hos_site_callee`, a64_rt.c) stays general-dynamic: a module opened
/// after the start may not use the static TLS block, so each access goes through `__tls_get_addr`.
fn link_game_module(
    r: &Reporter,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    cc_id: &str,
    threads: &[String],
    so: &Path,
) -> Result<std::result::Result<link::Imports, Failure>> {
    let log = |t: &str| r.log(t);
    let objs: Vec<PathBuf> =
        p.units.iter().filter(|u| u.module == Module::GameModule).map(|u| u.object.clone()).collect();
    let rsp = l.out.join("game_objs.rsp");
    link::response_file(&rsp, &objs)?;
    let script = l.out.join("game.ver");
    build_base::fsx::write_if_changed(&script, link::MODULE_VERSION_SCRIPT.as_bytes())?;
    let mut cmd = vec![tc.cc.display().to_string()];
    cmd.extend(tc.target.iter().cloned());
    cmd.extend(["-fuse-ld=lld".into(), "-shared".into(), "-o".into(), so.display().to_string()]);
    cmd.extend(tc.linker(&[format!("-Map={}.map", so.display())]));
    cmd.extend([
        format!("-Wl,--version-script={}", script.display()),
        "-Wl,-Bsymbolic".into(),
        "-Wl,--gc-sections".into(),
        "-Wl,--call-graph-profile-sort=hfsort".into(),
        format!("@{}", rsp.display()),
        "-lm".into(),
    ]);
    cmd.extend(p.hot_lto_link.iter().cloned());
    cmd.extend(threads.iter().cloned());
    let t = Instant::now();
    let res = link::run(&cmd, so, cc_id, &log)?;
    if !res.ok {
        let text = compile::short(&res.said, 3000);
        r.log(format!("the game module's link FAILED ({:.0}s)", compile::since(t)));
        r.log(text.as_str());
        return Ok(link_failure_of(text));
    }
    if let Some(too_big) = link::image_too_big(so) {
        r.log(too_big.as_str());
        return Ok(link_failure_of(too_big));
    }
    if !res.skipped {
        let mb = std::fs::metadata(so).map_or(0, |m| m.len() >> 20);
        r.log(format!("linked {}: {mb} MB ({:.0}s)", so.display(), compile::since(t)));
    }
    Ok(Ok(link::module_imports(so)?))
}

fn link_failure_of<T>(text: String) -> std::result::Result<T, Failure> {
    Err(Failure { stopped: Stopped::GameLink, units: Vec::new(), text, objects: Vec::new() })
}

/// The renderer's module, linked (or found as the last link left it); `None` without renderer objects.
fn link_renderer(
    o: &Options,
    r: &Reporter,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    cc_id: &str,
    jobs: usize,
) -> Result<std::result::Result<Option<PathBuf>, Failure>> {
    let s = &o.settings;
    let linux = !tc.windows && !tc.macos;
    let log = |t: &str| r.log(t);
    let vk_objs: Vec<PathBuf> =
        p.units.iter().filter(|u| u.module == Module::Renderer).map(|u| u.object.clone()).collect();
    if vk_objs.is_empty() {
        return Ok(Ok(None));
    }
    let threads = tc.linker(&[if linux {
        format!("--threads={jobs}")
    } else if tc.windows {
        format!("/threads:{jobs}")
    } else {
        String::new()
    }]);
    let vdll = l.out.join(if tc.macos {
        "longshot_vk.dylib"
    } else if linux {
        "longshot_vk.so"
    } else {
        "longshot_vk.dll"
    });
    let vrsp = l.out.join("vk_objs.rsp");
    link::response_file(&vrsp, &vk_objs)?;
    let mut cmd: Vec<String>;
    if tc.macos {
        // (Mach-O: two-level namespace, no undefined symbols, an @rpath install name and @loader_path for the dylibs beside it)
        cmd = vec![tc.cxx.display().to_string()];
        cmd.extend(tc.cxx_mode.iter().cloned());
        cmd.extend(tc.target.iter().cloned());
        cmd.extend(tc.native_link.iter().cloned());
        cmd.extend(["-dynamiclib".into(), "-o".into(), vdll.display().to_string()]);
        cmd.extend(tc.linker(&[
            "-map".into(),
            format!("{}.map", vdll.display()),
            "-dead_strip".into(),
            "-undefined".into(),
            "error".into(),
            "-headerpad_max_install_names".into(),
            "-install_name".into(),
            "@rpath/longshot_vk.dylib".into(),
            "-rpath".into(),
            "@loader_path".into(),
            // (host/posix/win32_posix.c's weak references, which the renderer's own copy leaves unresolved where the host
            // has none: Mach-O resolves a weak one at load only when told it may be absent here)
            "-U".into(),
            "_game_builder_message_box".into(),
            "-U".into(),
            "_hos_log_close".into(),
            // (waveOut's SDL audio, win32_posix.c: the executable's, which exports it; the renderer plays no sound)
            "-U".into(),
            "_hos_sdl_audio_open".into(),
            "-U".into(),
            "_hos_sdl_audio_close".into(),
            "-U".into(),
            "_hos_sdl_audio_alive".into(),
        ]));
        cmd.push(format!("@{}", vrsp.display()));
        // (the system's libc++, the same one the host links: one C++ runtime in the process)
        cmd.push("-stdlib=libc++".into());
    } else if linux {
        // (its C++ runtime inside: the game folder runs where tools.lock's sysroot is older than the system)
        cmd = vec![tc.cxx.display().to_string()];
        cmd.extend(tc.cxx_mode.iter().cloned());
        cmd.extend(tc.target.iter().cloned());
        cmd.extend(["-fuse-ld=lld".into(), "-shared".into(), "-o".into(), vdll.display().to_string()]);
        cmd.extend(tc.linker(&[format!("-Map={}.map", vdll.display())]));
        cmd.extend(["-Wl,-Bsymbolic", "-Wl,--gc-sections", "-static-libstdc++", "-static-libgcc"].map(String::from));
        if plan::vk_lto() {
            if tc.arch.is_empty() || tc.arch == "x86_64" {
                cmd.push("-mtls-dialect=gnu2".to_string());
            }
            cmd.extend(["-flto=thin".to_string(), "-O2".to_string(), format!("-Wl,--thinlto-jobs={jobs}")]);
        }
        cmd.extend(linux_file_wraps());
        cmd.push(format!("@{}", vrsp.display()));
        if let Some(sdk) = &p.ngx {
            cmd.push(packages::ngx_library(sdk, true).display().to_string());
        }
        cmd.extend(["-ldl", "-lpthread", "-lm"].map(String::from));
    } else {
        cmd = vec![tc.cc.display().to_string()];
        cmd.extend(tc.native_target.iter().cloned());
        cmd.extend(tc.native_link.iter().cloned());
        cmd.extend(["-shared".into(), "-o".into(), vdll.display().to_string()]);
        cmd.extend(tc.linker(&[format!("/map:{}", vdll.with_extension("map").display())]));
        cmd.extend([format!("@{}", vrsp.display()), "-luser32".into()]);
        if s.vk_pgo == options::Pgo::Generate {
            cmd.extend(tc.linker(&["/nodefaultlib:clang_rt.profile.lib".into()]));
        }
        if tc.mingw.is_some() {
            cmd.extend(["-lc++".into(), "-lunwind".into()]);
        }
        if let Some(sdk) = &p.ngx {
            // (NVIDIA's library and the registry calls it makes; with llvm-mingw not the C++ runtime it names:
            // vk_ngx_msvc_rt.cpp has what it needs of it)
            cmd.extend([packages::ngx_library(sdk, false).display().to_string(), "-ladvapi32".into()]);
            if tc.mingw.is_some() {
                cmd.push("-Wl,-Xlink=/nodefaultlib:libcpmt".into());
            }
        }
        if s.tracy {
            cmd.push(l.out.join("longshot_tracy.lib").display().to_string());
        }
    }
    cmd.extend(threads.iter().cloned());
    let t = Instant::now();
    let res = link::run(&cmd, &vdll, cc_id, &log)?;
    let name = vdll.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if !res.ok {
        let undefined = res.undefined();
        r.trace(|| tracing::error!(code = "link_failed", output = %name, undefined = undefined.len(), "{name} link FAILED, {} undefined symbols", undefined.len()));
        let text = if undefined.is_empty() {
            compile::short(&res.said, 3000)
        } else {
            undefined.iter().take(60).cloned().collect::<Vec<_>>().join("\n")
        };
        r.log(text.as_str());
        return Ok(Err(Failure { stopped: Stopped::RendererLink, units: Vec::new(), text, objects: Vec::new() }));
    }
    if linux && let Some(bad) = link::vk_unresolved(tc.nm.as_deref(), &vdll, s.tracy)? {
        let text = format!(
            "{name} has {} unresolved symbol(s); it would not load:\n    {}\n  a host function wants \
                 __attribute__((weak)); one of our own globals wants an extern at namespace scope, not inside an \
                 anonymous namespace",
            bad.len(),
            bad.iter().take(20).cloned().collect::<Vec<_>>().join("\n    ")
        );
        r.log(text.as_str());
        // (the module stays: its record would skip the next link, so it goes too, and the check runs again)
        let _ = std::fs::remove_file(format!("{}.linkkey", vdll.display()));
        return Ok(Err(Failure { stopped: Stopped::RendererLink, units: Vec::new(), text, objects: Vec::new() }));
    }
    if !res.skipped {
        let mb = std::fs::metadata(&vdll).map_or(0, |m| m.len() >> 20);
        r.log(format!("linked {}: {mb} MB ({:.0}s)", vdll.display(), compile::since(t)));
    }
    if let Err(f) = link_forwarder(r, tc, l, p, cc_id)? {
        return Ok(Err(f));
    }
    Ok(Ok(Some(vdll)))
}

/// Khronos' OpenXR loader beside a Windows game (tools.lock's `openxr`, `LONGSHOT_OPENXR`): the one the headset loads,
/// from the executable's folder (gpu/vk/vk_headset.cpp).
pub const OPENXR_LOADER_DLL: &str = "openxr_loader.dll";
/// Khronos' OpenXR loader beside a Linux game (tools.lock's `openxr`, `LONGSHOT_OPENXR`): the headset's when the system
/// has none of its own, which it opens first (gpu/vk/vk_headset.cpp).
pub const OPENXR_LOADER_SO: &str = "libopenxr_loader.so.1";

/// (longshot) DLSS 5's forwarder, a library of its own beside the renderer: the renderer calls the community FP16 model
/// through it (gpu/vk/vk_dlss.cpp `NrDirect`; the model refuses a caller whose module name lacks "nvngx.dll").
pub const NR_FORWARDER: &str = "longshot_nvngx.dll_nr.dll";

/// [`NR_FORWARDER`] linked in the build's folder (or found as the last link left it): its one C file,
/// gpu/vk/dlss_nr_forwarder.c, compiled and linked in one command, run again only when that command or the file
/// changed ([`link::run`]'s record names the source). Only a Windows build with NVIDIA's NGX SDK makes it: the direct
/// path that loads it is under `LONGSHOT_NGX`. `/Brepro`: no time stamp in it, so the same source makes the same bytes
/// (a pack brings it only when it changed). `None` elsewhere
fn link_forwarder(
    r: &Reporter,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    cc_id: &str,
) -> Result<std::result::Result<Option<PathBuf>, Failure>> {
    if !tc.windows || p.ngx.is_none() {
        return Ok(Ok(None));
    }
    let src = l.root.join("gpu/vk/dlss_nr_forwarder.c");
    let dst = l.out.join(NR_FORWARDER);
    let mut cmd = vec![tc.cc.display().to_string()];
    cmd.extend(tc.native_target.iter().cloned());
    cmd.extend(tc.native_link.iter().cloned());
    cmd.extend(["-shared", "-O2", "-g0", "-o"].map(String::from));
    cmd.extend([dst.display().to_string(), src.display().to_string(), tc.link_opt("/Brepro")]);
    let t = Instant::now();
    let res = link::run(&cmd, &dst, cc_id, &|t: &str| r.log(t))?;
    if !res.ok {
        let text = compile::short(&res.said, 3000);
        r.trace(|| tracing::error!(code = "link_failed", output = NR_FORWARDER, "{NR_FORWARDER} link FAILED"));
        r.log(text.as_str());
        return Ok(Err(Failure { stopped: Stopped::RendererLink, units: Vec::new(), text, objects: Vec::new() }));
    }
    if !res.skipped {
        let kb = std::fs::metadata(&dst).map_or(0, |m| m.len() >> 10);
        r.log(format!("linked {}: {kb} KB ({:.1}s)", dst.display(), compile::since(t)));
    }
    Ok(Ok(Some(dst)))
}

/// Whether a unit is in the shader preparation's driver: the game's own units but the lifted game (its units, and the
/// lift's function table, imports and image; the lift's runtime, `gen/rt`, stays, and so does its named locations'
/// table, `locations.c`: data alone, which the game's Rust names). The module's table, `rt/a64_module.c`, stays out:
/// it would name the image's stand-in as an `A64Image`, and the runtime would take that table for a game. Without it
/// the driver is a runtime with no game in it, which `--prepare-shaders` allows (host/game_module.c).
pub fn in_prepare(u: &Unit) -> bool {
    u.module == Module::Game
        && match u.kind {
            plan::Kind::LiftedIr | plan::Kind::LiftedHotIr | plan::Kind::LiftedColdIr => false,
            plan::Kind::LiftC => {
                (u.source.parent().and_then(Path::file_name).is_some_and(|d| d == "rt")
                    && u.source.file_name().is_none_or(|f| f != "a64_module.c"))
                    || u.source.file_name().is_some_and(|f| f == "locations.c")
            }
            _ => true,
        }
}

/// The game's Rust on the links' commands ([`rust_link`]), worked out once for all of them: [`run`] starts it as the
/// compile starts, so cargo's build of longshot-rs runs beside the C rather than after it, and each link waits for it.
#[derive(Default)]
pub struct RustLink(std::sync::OnceLock<std::result::Result<Vec<String>, std::sync::Mutex<Option<Error>>>>);

impl RustLink {
    /// Works it out now, unless it is already (or being, on another thread: then this waits).
    fn start(&self, o: &Options, r: &Reporter, tc: &toolchain::Toolchain, l: &Layout) {
        self.0.get_or_init(|| rust_link(o, r, tc, l).map_err(|e| std::sync::Mutex::new(Some(e))));
    }

    /// The link arguments; a failure is given once as it was, and to a later link by working it out again.
    fn get(&self, o: &Options, r: &Reporter, tc: &toolchain::Toolchain, l: &Layout) -> Result<Vec<String>> {
        self.start(o, r, tc, l);
        match self.0.get() {
            Some(Ok(v)) => Ok(v.clone()),
            Some(Err(e)) => match e.lock().ok().and_then(|mut e| e.take()) {
                Some(e) => Err(e),
                None => rust_link(o, r, tc, l),
            },
            None => rust_link(o, r, tc, l),
        }
    }
}

/// The game's Rust on a link's command (longshot-rs: the library the program carries for this tree, else cargo's
/// build, rust.rs) and the system libraries its standard library needs; nothing for a tree without Rust.
fn rust_link(o: &Options, r: &Reporter, tc: &toolchain::Toolchain, l: &Layout) -> Result<Vec<String>> {
    let target = rust::Target::of(tc);
    let cc = rust::cc_env(target, tc, &o.settings);
    let store = rust_store::RustStore::new(store::Store::open(&o.store_dir()).root(), o.settings.rust_store_mb);
    let carried = o.carried_rust.as_ref();
    let lib = rust::library(&l.root, &l.work, target, carried, &store, o.settings.cargo.as_deref(), &cc, r)?;
    Ok(lib
        .iter()
        .map(|p| p.display().to_string())
        .chain(lib.iter().flat_map(|_| target.system_libs().iter().map(|l| l.to_string())))
        .collect())
}

/// The names a link said were undefined (`undefined symbol: <name>`, lld's words), each once.
fn undefined_names(said: &str) -> Vec<String> {
    let mut v: Vec<String> = said
        .lines()
        .filter_map(|l| l.split("undefined symbol: ").nth(1))
        .map(|n| n.trim().trim_matches(|c| c == '`' || c == '\'').to_string())
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The C of the lifted game's stand-ins: each name a zero-filled weak object (data, never code: a call to one faults
/// at once rather than run something else).
fn stand_ins_c(names: &[String]) -> String {
    let mut c = String::from(
        "/* (the builder) the lifted game's symbols the host names, for the shader preparation's driver: never reached by \
         --prepare-shaders */\n",
    );
    for n in names {
        // (256 bytes: as big as any table the host reads through, gen/image.c's a64_image among them)
        c.push_str(&format!("__attribute__((weak, aligned(16))) char {n}[256];\n"));
    }
    c
}

/// The shader preparation's driver, linked: the game's executable without the lifted game ([`in_prepare`]), so
/// `--prepare-shaders` runs the game's own code for it (it returns before the image and the OS layer) while the
/// game's units still compile. Named as the game is, in a folder of its own (`prepare/longshot-game`, on Windows
/// `prepare/longshot-game.exe`): NVIDIA's Linux driver files its shader cache by the program's file name
/// (host/hos_main.c driver_cache_folder), so play finds what it made (Windows' drivers: not measured yet). The game's
/// Rust is linked in as the game's link has it ([`rust_link`]); the lifted game's symbols the host still names (its
/// table, its boot) are stand-ins ([`stand_ins_c`]). On Windows it is the game's own link ([`windows_exe_link`]: its
/// manifest, whose segment heap gives the preparation its workers, its resources, the same libraries), and a shared
/// FFmpeg's DLLs, which it imports, are put beside it. `None` on macOS, with Tracy (its client is the game's), and when it does not link (said in the log: the
/// preparation then runs after the finish).
#[allow(clippy::too_many_arguments)]
pub fn link_prepare(
    o: &Options,
    r: &Reporter,
    tc: &toolchain::Toolchain,
    l: &Layout,
    p: &plan::Plan,
    cc_id: &str,
    jobs: usize,
    rust: &RustLink,
) -> Result<Option<PathBuf>> {
    if tc.macos || !p.link_game || o.settings.tracy {
        return Ok(None);
    }
    let log = |t: &str| r.log(t);
    let dir = l.out.join("prepare");
    std::fs::create_dir_all(&dir).at(&dir)?;
    let exe = dir.join(game_exe_name(!tc.windows));
    let rsp = dir.join("objs.rsp");
    let objs: Vec<PathBuf> = p.units.iter().filter(|u| in_prepare(u)).map(|u| u.object.clone()).collect();
    let (stand_c, stand_o) = (dir.join("lifted_stand_ins.c"), dir.join("lifted_stand_ins.o"));
    // (the game's Rust as the game's link has it: without it every function of it the host calls would be a stand-in,
    // data, and the driver's first call into it, before its first line of log, a SIGSEGV)
    let rust = rust.get(o, r, tc, l)?;
    let cmd = |with_stand_ins: bool| -> Result<Vec<String>> {
        let mut all = objs.clone();
        if with_stand_ins {
            all.push(stand_o.clone());
        }
        link::response_file(&rsp, &all)?;
        if tc.windows {
            // (/errorlimit:0: every undefined name said, not lld's first 20, so one more link has them all)
            let mut cmd = windows_exe_link(o, tc, l, p, &exe, &rsp, &rust, false)?;
            cmd.push(tc.link_opt("/errorlimit:0"));
            cmd.extend(tc.linker(&[format!("/threads:{jobs}")]));
            return Ok(cmd);
        }
        Ok(prepare_link_command(tc, p, &exe, &rsp, &rust, jobs))
    };
    let t = Instant::now();
    let mut res = link::run(&cmd(stand_o.is_file())?, &exe, cc_id, &log)?;
    if !res.ok {
        let names = undefined_names(&res.said);
        if names.is_empty() {
            r.log(format!("the shader preparation's driver did not link: {}", compile::short(&res.said, 600)));
            return Ok(None);
        }
        std::fs::write(&stand_c, stand_ins_c(&names)).at(&stand_c)?;
        let mut cc = vec![tc.cc.display().to_string()];
        cc.extend(tc.target.iter().cloned());
        cc.extend([
            "-c".into(),
            "-O2".into(),
            stand_c.display().to_string(),
            "-o".into(),
            stand_o.display().to_string(),
        ]);
        let made = build_core::child::output(crate::toolchain::clang(&cc[0]).args(&cc[1..]))
            .map_err(|e| Error::tool(&cc[0], e.to_string()))?;
        if !made.status.success() {
            r.log(format!(
                "the shader preparation's driver: its stand-ins did not compile: {}",
                String::from_utf8_lossy(&made.stderr)
            ));
            return Ok(None);
        }
        res = link::run(&cmd(true)?, &exe, cc_id, &log)?;
        if !res.ok {
            r.log(format!("the shader preparation's driver did not link: {}", compile::short(&res.said, 600)));
            return Ok(None);
        }
        r.log(format!(
            "the shader preparation's driver: {} of the lifted game's symbols stood in for: {}",
            names.len(),
            names.iter().take(12).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if !res.skipped {
        r.log(format!("linked {} ({:.1}s)", exe.display(), compile::since(t)));
    }
    if tc.windows {
        ffmpeg_dlls_into(p, &dir)?;
    }
    Ok(Some(exe))
}

/// The shader preparation's driver's link (Linux): the objects in `rsp`, then FFmpeg's libraries, the game's Rust
/// (`rust`, [`rust_link`]) and the host's system libraries, as the game's own link has them.
fn prepare_link_command(
    tc: &toolchain::Toolchain,
    p: &plan::Plan,
    exe: &Path,
    rsp: &Path,
    rust: &[String],
    jobs: usize,
) -> Vec<String> {
    let mut cmd = vec![tc.cc.display().to_string()];
    cmd.extend(tc.target.iter().cloned());
    cmd.extend(["-fuse-ld=lld".into(), "-o".into(), exe.display().to_string()]);
    cmd.extend([
        "-Wl,--gc-sections".into(),
        "-Wl,--export-dynamic-symbol=hos_posix_*".into(),
        "-Wl,--error-limit=0".into(),
        format!("@{}", rsp.display()),
    ]);
    cmd.extend(p.ffmpeg_linux_libs.iter().cloned());
    cmd.extend(rust.iter().cloned());
    cmd.extend(linux_cxx_runtime());
    cmd.extend(["-lpthread", "-ldl", "-lm"].map(String::from));
    cmd.extend(tc.linker(&[format!("--threads={jobs}")]));
    cmd
}

/// The C++ runtime a Linux link of the game's Rust needs, after it: that Rust carries C++, the mods' shader compiler's
/// (shaderc, glslang), and the C driver links none of its own. Linked in, as the Windows game links llvm-mingw's
/// libc++; an archive nothing calls into adds nothing. The game's link and the shader preparation's driver's both.
fn linux_cxx_runtime() -> [String; 3] {
    ["-Wl,--push-state,-Bstatic", "-lstdc++", "-Wl,--pop-state"].map(String::from)
}

#[cfg(test)]
#[path = "exe_resources_tests.rs"]
mod exe_resources_tests;
