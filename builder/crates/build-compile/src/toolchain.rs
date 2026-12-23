//! The tools the compile runs and what it builds for: clang and
//! clang++ (llvm-mingw's for a Windows game when `LONGSHOT_MINGW` names it; else `LONGSHOT_LLVM`'s, the builder's
//! tools/llvm; else an emsdk checkout's, `EMSDK`; else the PATH's), the target and the link's flags, the Linux sysroot,
//! and the CPU the game is built for. A player's build gets the compiler, the sysroot and the libraries from the
//! builder's own tools (build-driver's tools/mod.rs), never from the PC's variables.
//!
//! The builder's llvm has no aliases (no links in its bundle): `bin/clang` is the compiler, C++ is it with
//! `--driver-mode=g++` ([`Toolchain::cxx_mode`]), and `bin/ld.lld` the linker clang's `-fuse-ld=lld` runs.

use crate::options::Settings;
use build_core::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variables clang and its linker read that change what they make without showing in a unit's flags, so in no key:
/// `CCC_OVERRIDE_OPTIONS` edits the command line itself, `COMPILER_PATH` and `SDKROOT` choose the programs and the
/// system it builds against, `LIBRARY_PATH`, `CPATH`, `C_INCLUDE_PATH` and `CPLUS_INCLUDE_PATH` add library and header
/// folders. Left out of every run of the compiler ([`clang`]): an object is made from its flags alone.
pub const UNKEYED_ENV: [&str; 7] = [
    "CCC_OVERRIDE_OPTIONS",
    "COMPILER_PATH",
    "LIBRARY_PATH",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "SDKROOT",
];

/// A command running the compiler (a compile, a link, a probe) at `program`: tied to the builder
/// ([`build_core::child`]), without the variables no key holds ([`UNKEYED_ENV`]).
pub fn clang(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = build_core::child::command(program);
    for v in UNKEYED_ENV {
        c.env_remove(v);
    }
    c
}

/// The tools and the target.
#[derive(Clone, Debug)]
pub struct Toolchain {
    /// The game is built for Windows.
    pub windows: bool,
    /// The game is built for macOS.
    pub macos: bool,
    /// The macOS game's architecture (`arm64`/`x86_64`).
    pub arch: String,
    /// llvm-mingw's folder for a Windows game, if that is the route (else the MSVC target, Windows only).
    pub mingw: Option<PathBuf>,
    /// The C compiler.
    pub cc: PathBuf,
    /// The C++ compiler.
    pub cxx: PathBuf,
    /// What makes `cxx` the C++ driver when it is clang itself (`--driver-mode=g++`: no `clang++` beside it), else
    /// nothing: every link run with `cxx` gives these first.
    pub cxx_mode: Vec<String>,
    /// The target's flags for every compile and link (`native_target`, and the sysroot on Linux; on the llvm-mingw
    /// route, `reproducible_object`'s option too, which only a compile takes: a Windows link takes `native_target`).
    pub target: Vec<String>,
    /// The bare target flags, without the sysroot (what a Windows link takes).
    pub native_target: Vec<String>,
    /// What every Windows link adds (`native_link`).
    pub native_link: Vec<String>,
    /// The game's CPU flags: `-march=...`, no contraction, and the CPU `native` stood for.
    pub cpu: Vec<String>,
    /// The third-party code's CPU flags: x86-64-v3 on every CPU that has it, so the release's prebuilt set fits (a build
    /// from source on a CPU without it: native, [`Toolchain::takes_prebuilt`] false).
    pub third_party_cpu: Vec<String>,
    /// What `-march=native` is on this PC (`<cpu>_<tune>_<features' hash>`), when the game is built for it.
    pub native_cpu: Option<String>,
    /// That CPU's features as clang names them (`+avx2`, `-avx512f`), for a link that generates code: clang's driver
    /// hands lld a CPU's name alone, which turns on what this PC (or its OS) has switched off.
    pub native_features: Vec<String>,
    /// `llvm-nm` (or `nm`), for the renderer's symbol check.
    pub nm: Option<PathBuf>,
}

/// A program on the PATH (with Windows' `.exe`).
pub fn which(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".bat", ""] } else { &[""] };
    std::env::split_paths(&path)
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{tool}{e}"))))
        .find(|p| p.is_file())
}

/// Where a tool is: llvm-mingw's for a Windows game, `LONGSHOT_LLVM`'s `bin`, `EMSDK`'s `upstream/bin`, the PATH's;
/// else where the first named of those would be (a path that is not there, for the message).
pub fn find(tool: &str, s: &Settings) -> PathBuf {
    let exe = if cfg!(windows) { ".exe" } else { "" };
    if let Some(m) = &s.mingw {
        let p = m.join("bin").join(format!("{}{exe}", if tool == "lld" { "ld.lld" } else { tool }));
        if p.is_file() {
            return p;
        }
    }
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".bat"] } else { &[""] };
    let folders: Vec<PathBuf> =
        s.llvm.iter().map(|l| l.join("bin")).chain([s.emsdk.join("upstream").join("bin")]).collect();
    // (the builder's llvm names lld ld.lld only)
    let names: &[&str] = if tool == "lld" { &["lld", "ld.lld"] } else { &[tool] };
    for folder in &folders {
        for name in names {
            for e in exts {
                let p = folder.join(format!("{name}{e}"));
                if p.is_file() {
                    return p;
                }
            }
        }
    }
    which(tool).unwrap_or_else(|| folders[0].join(format!("{tool}{}", exts[0])))
}

/// Apple's SDK for a macOS build: `LONGSHOT_SYSROOT` (the SDK root) when it is a folder, else `xcrun --show-sdk-path`.
fn darwin_sdk(s: &Settings) -> Option<PathBuf> {
    if let Some(p) = &s.sysroot
        && p.is_dir()
    {
        return Some(p.clone());
    }
    let out = std::process::Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-path"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    p.is_dir().then_some(p)
}

/// `path`, or the player told how to get it.
pub fn need(path: PathBuf, s: &Settings) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path);
    }
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Err(Error::player(
        "compiler_missing",
        format!(
            "{} not found: the builder's tools are incomplete (its tools/ folder), or a developer's LONGSHOT_LLVM names \
             an LLVM release's folder (now {}), EMSDK an emsdk checkout (now {}), or {name} is on PATH",
            path.display(),
            s.llvm.as_deref().map_or("unset".into(), |p| p.display().to_string()),
            s.emsdk.display()
        ),
    ))
}

/// x86-64-v3, what every prebuilt part of a release is built for, feature by feature, as LLVM defines the level
/// (llvm/lib/TargetParser/X86TargetParser.cpp: v2's CX16, LAHF-SAHF, POPCNT, SSE3, SSE4.1, SSE4.2, SSSE3, then v3's
/// AVX, AVX2, BMI, BMI2, F16C, FMA, LZCNT, MOVBE, XSAVE): (clang's `-target-feature` name, `/proc/cpuinfo`'s flag, the
/// name a player is told). The check ([`missing_v3`]) and the refusal's message ([`cpu_too_old`]) read this one list.
/// The OS's support (OSXSAVE, the YMM state enabled) is in both sources: clang's `-march=native` drops AVX's features
/// where the OS has not enabled them, and Linux takes `avx` out of `/proc/cpuinfo` so.
pub const V3: &[(&str, &str, &str)] = &[
    ("cx16", "cx16", "CX16"),
    ("sahf", "lahf_lm", "LAHF-SAHF"),
    ("popcnt", "popcnt", "POPCNT"),
    ("sse3", "pni", "SSE3"),
    ("sse4.1", "sse4_1", "SSE4.1"),
    ("sse4.2", "sse4_2", "SSE4.2"),
    ("ssse3", "ssse3", "SSSE3"),
    ("avx", "avx", "AVX"),
    ("avx2", "avx2", "AVX2"),
    ("bmi", "bmi1", "BMI1"),
    ("bmi2", "bmi2", "BMI2"),
    ("f16c", "f16c", "F16C"),
    ("fma", "fma", "FMA"),
    ("lzcnt", "abm", "LZCNT"),
    ("movbe", "movbe", "MOVBE"),
    ("xsave", "xsave", "XSAVE"),
];
/// The first entries of [`V3`] that are x86-64-v2's.
const V2_LEN: usize = 7;

/// What clang makes of `flags` (a `-march`): its target CPU, tune CPU and features, from `-###`.
fn probe(cc: &Path, flags: &[String]) -> Option<(String, String, Vec<String>)> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut ask = clang(cc);
    ask.args(flags).args(["-###", "-x", "c", "-c", null, "-o", null]);
    let out = build_core::child::output(&mut ask).ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let words: Vec<&str> = text.split_whitespace().map(|w| w.trim_matches('"')).collect();
    let (mut cpu, mut tune, mut feats) = (String::new(), String::new(), Vec::new());
    for w in words.windows(2) {
        match w[0] {
            "-target-cpu" => cpu = w[1].to_string(),
            "-tune-cpu" => tune = w[1].to_string(),
            "-target-feature" => feats.push(w[1].to_string()),
            _ => {}
        }
    }
    (!cpu.is_empty() && cpu != "native").then_some((cpu, tune, feats))
}

/// `-march=native`'s name for the keys and the crash window (`host_cpu.native_cpu`): `<cpu>_<tune>_<first 10 of the
/// sorted features' SHA-1>`.
fn native_name(cpu: &str, tune: &str, feats: &[String]) -> String {
    let mut f = feats.to_vec();
    f.sort();
    let h = build_base::key::sha1_hex(f.join(" ").as_bytes());
    format!("{cpu}_{}_{}", if tune.is_empty() { cpu } else { tune }, &h[..10])
}
/// The features of [`V3`] a CPU lacks, by the names a player is told: `has` answers for clang's names (`cpuinfo`
/// false) or `/proc/cpuinfo`'s (true).
pub fn missing_v3(cpuinfo: bool, has: impl Fn(&str) -> bool) -> Vec<&'static str> {
    V3.iter().filter(|(c, i, _)| !has(if cpuinfo { i } else { c })).map(|f| f.2).collect()
}

/// The refusal of a release's build on a CPU without x86-64-v3: what the release is built for, what this PC's CPU lacks,
/// and what works on it instead (a build from source, which is built for this CPU).
fn cpu_too_old(missing: &[&str]) -> Error {
    Error::player(
        "cpu_too_old",
        format!(
            "this PC's CPU lacks {}: this version of Longshot is prebuilt for x86-64-v3 CPUs ({}; Intel Haswell (4th \
             generation Core, 2013) or AMD Excavator or Ryzen, and newer). The Longshot Launcher's build-from-source \
             versions (main, or a pull request) are built for this CPU and work on it: choose one there (the first \
             build takes longer, and they are not tested releases). To check a CPU: on Linux `lscpu | grep avx2` \
             prints a line when it has AVX2; on Windows, CPU-Z lists AVX2 under Instructions, or look up the CPU's \
             name from Task Manager (Performance tab)",
            missing.join(", "),
            V3[V2_LEN..].iter().map(|f| f.2).collect::<Vec<_>>().join(", ")
        ),
    )
}

/// What a compile is, for its CPU level ([`cpu_flags`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    /// A release's build (a stable's or a nightly's tools, their [`ORIGIN_FILE`] `release`): it takes the prebuilt
    /// x86-64-v3 parts, so a CPU without v3 is refused (`cpu_too_old`).
    Release,
    /// A build from source (a checkout, or `from-source`'s builder of main or a pull request): the game at
    /// `-march=native` on any CPU; without v3, the third-party code too, compiled here (never the prebuilt set).
    Source,
    /// The release's third-party set (`compile --third-party-objects`): x86-64-v3 whatever this CPU is, nothing run.
    ThirdPartySet,
}

/// The file at a tree's root that says where its tools come from: `release` (`longshot-packager release sources`, a
/// stable's or a nightly's) or `source` (`from-source`). A checkout has none: a build from source.
pub const ORIGIN_FILE: &str = "BUILD_ORIGIN";

impl Build {
    /// A tree's build: [`Build::Release`] when its [`ORIGIN_FILE`] says `release`, else (`source`, none, anything
    /// else: the side that builds for this CPU) [`Build::Source`].
    pub fn of_tree(root: &Path) -> Build {
        let v = std::fs::read_to_string(root.join(ORIGIN_FILE)).unwrap_or_default();
        if v.trim() == "release" { Build::Release } else { Build::Source }
    }
}

/// The features of [`V3`] this PC's CPU lacks, from `/proc/cpuinfo` where clang could not tell (none where it cannot be
/// read, as on Windows: the CPU is taken to have them).
fn missing_v3_of_cpuinfo() -> Vec<&'static str> {
    let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") else { return Vec::new() };
    let Some(line) = text.lines().find(|l| l.starts_with("flags")) else { return Vec::new() };
    let flags: Vec<&str> = line.split_whitespace().collect();
    missing_v3(true, |f| flags.contains(&f))
}

/// Whether the CPU this program runs on has every feature of [`V3`] its OS has enabled ([`this_cpu_level`]):
/// `from-source` makes no x86-64-v3 third-party set for a CPU that could not use it.
pub fn this_cpu_has_v3() -> bool {
    this_cpu_level() == "x86-64-v3"
}

/// The x86-64 level of the CPU this program runs on, as its OS has enabled it (cpuid and XCR0, as Rust's
/// `is_x86_feature_detected!` reads them; LAHF-SAHF, which it cannot ask, is taken as there), capped at x86-64-v3:
/// `x86-64-v3` with every feature of [`V3`], else `x86-64-v2` with every one of its first [`V2_LEN`], else `x86-64`.
/// A level by name, never `native`: `from-source` compiles the cloth's kernels for it, and the name keys that build.
pub fn this_cpu_level() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::is_x86_feature_detected as d;
        let v2 = d!("cmpxchg16b") && d!("popcnt") && d!("sse3") && d!("sse4.1") && d!("sse4.2") && d!("ssse3");
        let v3 = d!("avx")
            && d!("avx2")
            && d!("bmi1")
            && d!("bmi2")
            && d!("f16c")
            && d!("fma")
            && d!("lzcnt")
            && d!("movbe")
            && d!("xsave");
        if v2 && v3 {
            "x86-64-v3"
        } else if v2 {
            "x86-64-v2"
        } else {
            "x86-64"
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        "x86-64"
    }
}

impl Toolchain {
    /// The toolchain the settings choose, on this PC. `log` gets the lines the build log says of it.
    pub fn find(s: &Settings, work: &Path, build: Build, log: &dyn Fn(&str)) -> Result<Toolchain> {
        let cc = need(find("clang", s), s)?;
        // (no clang++ beside clang, as in the builder's llvm: clang itself, as the C++ driver)
        let beside = cc.with_file_name(format!("clang++{}", if cfg!(windows) { ".exe" } else { "" }));
        let (cxx, cxx_mode) = if s.mingw.is_none() && cc.parent().is_some() && !beside.exists() {
            (cc.clone(), vec!["--driver-mode=g++".to_string()])
        } else {
            (need(find("clang++", s), s)?, Vec::new())
        };
        let mingw = s.mingw.clone().filter(|_| s.windows);
        let native_target: Vec<String> = if s.macos {
            // (Apple's SDK and a 14.4 deployment target: the game's Mach-O target, separate from this builder's own)
            let sdk = darwin_sdk(s);
            let mut v = vec!["-arch".into(), s.arch.clone(), "-mmacosx-version-min=14.4".into()];
            if let Some(sdk) = sdk {
                v.push("-isysroot".into());
                v.push(sdk.display().to_string());
            }
            v
        } else if mingw.is_some() {
            // (-fms-extensions: __try/__except and __declspec, which clang takes on this target too)
            vec!["--target=x86_64-w64-mingw32".into(), "-fms-extensions".into(), "-D_CRT_SECURE_NO_WARNINGS".into()]
        } else if cfg!(windows) {
            vec!["--target=x86_64-pc-windows-msvc".into(), "-fms-extensions".into(), "-D_CRT_SECURE_NO_WARNINGS".into()]
        } else {
            vec![]
        };
        let mut target = native_target.clone();
        if mingw.is_some() {
            target.push(reproducible_object());
        }
        if !s.windows
            && !s.macos
            && let Some(root) = &s.sysroot
        {
            target.push(format!("--sysroot={}", root.display()));
        }
        let native_link = if s.macos {
            // (ld64.lld when the toolchain has one, else Apple's ld: never ld.lld's ELF driver)
            let lld = find("ld64.lld", s);
            let ld = if lld.is_file() { lld } else { need(find("ld", s), s)? };
            vec![format!("--ld-path={}", ld.display())]
        } else if mingw.is_some() {
            // (its own lld; the C++ runtime and winpthread linked in, so no DLLs of the toolchain go beside the game.
            // /nodefaultlib: libraries built with Microsoft's compiler (the CPM cache's FFmpeg) ask for its C runtime;
            // the MinGW one stands in, with host/mingw_msvc_shims.c for what it lacks)
            let mut l = vec!["-fuse-ld=lld".to_string(), "-static".to_string(), reproducible(true)];
            l.extend(["libcmt", "oldnames", "libvcruntime", "msvcrt"].map(|x| format!("-Wl,-Xlink=/nodefaultlib:{x}")));
            l
        } else if cfg!(windows) {
            // (-fuse-ld=lld through -B: clang ignores --ld-path for the MSVC target and ran Microsoft's link.exe.
            // oldnames: recent Windows SDKs no longer ship it, issue 439)
            let dir = lld_link(s, work)?;
            vec![
                "-fuse-ld=lld".into(),
                format!("-B{}", dir.display()),
                "-Wl,/nodefaultlib:oldnames".into(),
                reproducible(false),
            ]
        } else {
            vec![]
        };
        let (cpu, third_party_cpu, native) = cpu_flags(&cc, &target, s, build, log)?;
        let (native_cpu, native_features) = native.map(|c| (c.name, c.features)).unzip();
        let nm = which("llvm-nm").or_else(|| which("nm"));
        Ok(Toolchain {
            windows: s.windows,
            macos: s.macos,
            arch: s.arch.clone(),
            mingw,
            cc,
            cxx,
            cxx_mode,
            target,
            native_target,
            native_link,
            cpu,
            third_party_cpu,
            native_cpu,
            native_features: native_features.unwrap_or_default(),
            nm,
        })
    }

    /// Whether the prebuilt third-party set (x86-64-v3) may be taken: the third-party code is built for v3 here.
    pub fn takes_prebuilt(&self) -> bool {
        self.third_party_cpu.iter().any(|f| f == "-march=x86-64-v3")
    }

    /// A link.exe-style option (`/map:x`): as it is for the MSVC target, through lld's MinGW driver for llvm-mingw.
    pub fn link_opt(&self, opt: &str) -> String {
        if self.mingw.is_some() { format!("-Wl,-Xlink={opt}") } else { format!("-Wl,{opt}") }
    }

    /// Linker options, each an argument of its own after `-Xlinker`. The ones that name a file are in the work folder,
    /// which the player chooses, and the compiler splits `-Wl,` at every comma: a comma in that folder's path cut the
    /// map's path in two and stopped the link.
    pub fn linker(&self, opts: &[String]) -> Vec<String> {
        opts.iter()
            .flat_map(|o| {
                let o = if self.mingw.is_some() { format!("-Xlink={o}") } else { o.clone() };
                ["-Xlinker".to_string(), o]
            })
            .collect()
    }
}

/// lld's /Brepro for a Windows link (llvm-mingw's driver, `mingw`, takes it through -Xlink): the image's time stamp a
/// hash of its contents, not the time of the link, so a link of the same inputs makes the same bytes. Without it every
/// relink (a game folder typed in another case, another --jobs) gave the renderer other bytes, and the shader
/// preparation, keyed by its SHA-1, ran again: minutes, with nothing changed.
fn reproducible(mingw: bool) -> String {
    if mingw { "-Wl,-Xlink=/Brepro".into() } else { "-Wl,/Brepro".into() }
}

/// clang's option for a Windows object with no time stamp in its COFF header, the compile's [`reproducible`]: the same
/// source compiles to the same bytes, which the object store and an unchanged relink go by (every compile's, on the
/// llvm-mingw route: [`Toolchain::target`]).
fn reproducible_object() -> String {
    "-mno-incremental-linker-compatible".into()
}

/// (MSVC route) lld under the name lld-link (lld picks its COFF linker from its own file name), made on first use in
/// the work folder's tools: the folder to give clang's `-B`.
fn lld_link(s: &Settings, work: &Path) -> Result<PathBuf> {
    let dir = work.join("tools");
    let lld = need(find("lld", s), s)?;
    place_lld_link(&lld, &dir)?;
    Ok(dir)
}

/// `lld` as `<dir>/lld-link.exe`, checked against it every build (its SHA-1): a copy that is not lld's bytes (another
/// tools release, or a file put there) is placed again, never run.
fn place_lld_link(lld: &Path, dir: &Path) -> Result<()> {
    let path = dir.join("lld-link.exe");
    // (a hard link of lld is lld: nothing to hash)
    if path.is_file()
        && (build_base::fsx::same_file(&path, lld) || crate::key::file_sha1(&path)? == crate::key::file_sha1(lld)?)
    {
        return Ok(());
    }
    build_base::fsx::link_or_copy(lld, &path)?;
    Ok(())
}

/// The CPU flags, the game's and the third-party code's. The game is built for this PC's own CPU (`-march=native`, its
/// name in `LONGSHOT_NATIVE_CPU`, which the crash window shows and the key holds) and the third-party code for
/// x86-64-v3, so the release's prebuilt set fits. A CPU without v3's features: a release's build is refused
/// (`cpu_too_old`); a build from source builds the third-party code for this CPU too, its name in the flags (so in the
/// keys) as the game's, and the prebuilt set is not taken ([`Toolchain::takes_prebuilt`]). Where clang cannot name the
/// CPU, both are built for the level `/proc/cpuinfo` shows (x86-64-v2 or x86-64), never an unnamed native. `RX_MARCH`
/// chooses instead (a developer's own level, not checked). No contraction: a C expression is rounded as written (the
/// exact bodies and FPX1's proofs assume it).
type CpuFlags = (Vec<String>, Vec<String>, Option<Cpu>);

/// What clang says this CPU is: its name ([`native_name`]), its features and those of [`V3`] it lacks.
#[derive(Clone, Debug)]
struct Cpu {
    name: String,
    features: Vec<String>,
    missing: Vec<&'static str>,
}

fn cpu_flags(cc: &Path, target: &[String], s: &Settings, build: Build, log: &dyn Fn(&str)) -> Result<CpuFlags> {
    // (Apple silicon: -mcpu=native, not the x86-64 levels below, whose AVX2 test an arm64 CPU can never pass)
    // The CPU clang resolves native to is named in the flags (LONGSHOT_NATIVE_CPU, as x86-64's), so in the object keys:
    // one Apple silicon generation's objects are never restored on another. Where clang cannot say, apple-m1, the first.
    if s.macos && s.arch == "arm64" {
        let _ = build;
        let mut f = target.to_vec();
        f.extend(["-mcpu=native".to_string(), "-ffp-contract=off".to_string()]);
        let cpu = match probe(cc, &f) {
            Some((c, t, feats)) => {
                let name = native_name(&c, &t, &feats);
                log(&format!("the game is built for this Mac's CPU ({name})"));
                vec![
                    "-mcpu=native".to_string(),
                    "-ffp-contract=off".to_string(),
                    format!("-DLONGSHOT_NATIVE_CPU={name}"),
                ]
            }
            None => {
                log("clang does not say what -mcpu=native is on this Mac: the game is built for apple-m1");
                vec!["-mcpu=apple-m1".to_string(), "-ffp-contract=off".to_string()]
            }
        };
        return Ok((cpu.clone(), cpu, None));
    }
    if s.macos {
        // (an x86_64 Mac or Rosetta: the v2 baseline, never v3/native, so the image runs where it is made)
        let _ = (cc, target, build, log);
        let cpu = vec!["-march=x86-64-v2".to_string(), "-ffp-contract=off".to_string()];
        return Ok((cpu.clone(), cpu, None));
    }
    let probed = if s.march.as_deref().is_some_and(|m| m != "native") {
        None
    } else {
        let mut f = target.to_vec();
        f.extend(["-march=native".to_string(), "-ffp-contract=off".to_string()]);
        probe(cc, &f).map(|(c, t, feats)| Cpu {
            name: native_name(&c, &t, &feats),
            missing: missing_v3(false, |w| feats.iter().any(|f| f == &format!("+{w}"))),
            features: feats,
        })
    };
    choose(s.march.as_deref(), build, probed, missing_v3_of_cpuinfo, log)
}

/// [`cpu_flags`]' choice, from what was probed (`probed`: clang's answer; `cpuinfo`: the features `/proc/cpuinfo`
/// lacks, asked only where clang could not tell).
fn choose(
    march: Option<&str>,
    build: Build,
    probed: Option<Cpu>,
    cpuinfo: impl Fn() -> Vec<&'static str>,
    log: &dyn Fn(&str),
) -> Result<CpuFlags> {
    let with = |m: &str| vec![format!("-march={m}"), "-ffp-contract=off".to_string()];
    if let Some(m) = march.filter(|m| *m != "native") {
        if m != "x86-64-v3" {
            log(&format!("the game is built for {m} (RX_MARCH)"));
        }
        return Ok((with(m), with(m), None));
    }
    let missing = match &probed {
        Some(c) => c.missing.clone(),
        None if march.is_some() => {
            return Err(Error::player(
                "cpu_unknown",
                "clang does not say what -march=native is on this PC: set RX_MARCH to a CPU level",
            ));
        }
        None => cpuinfo(),
    };
    if !missing.is_empty() && build == Build::Release {
        return Err(cpu_too_old(&missing));
    }
    let named = |n: &str| {
        let mut c = with("native");
        c.push(format!("-DLONGSHOT_NATIVE_CPU={n}"));
        c
    };
    let cpu = match &probed {
        Some(c) => {
            log(&format!("the game is built for this PC's CPU ({})", c.name));
            named(&c.name)
        }
        None if missing.is_empty() => with("x86-64-v3"),
        None => {
            let v2 = V3[..V2_LEN].iter().all(|f| !missing.contains(&f.2));
            with(if v2 { "x86-64-v2" } else { "x86-64" })
        }
    };
    let third = if missing.is_empty() || build == Build::ThirdPartySet {
        with("x86-64-v3")
    } else {
        log(&format!(
            "this CPU lacks {}: a build from source, so its third-party code is built for this CPU too (the prebuilt \
             third-party objects, x86-64-v3, are not taken)",
            missing.join(", ")
        ));
        cpu.clone()
    };
    Ok((cpu, third, probed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probed CPU lacking `missing` (players' names), for [`choose`].
    fn cpu(missing: &[&'static str]) -> Option<Cpu> {
        Some(Cpu {
            name: "ivybridge_ivybridge_0123456789".into(),
            features: vec!["-avx2".into()],
            missing: missing.to_vec(),
        })
    }

    fn choose_for(build: Build, probed: Option<Cpu>, cpuinfo: &[&'static str]) -> Result<CpuFlags> {
        let info = cpuinfo.to_vec();
        choose(None, build, probed, move || info.clone(), &|_| {})
    }

    const NOT_V3: &[&str] = &["AVX2", "BMI1", "BMI2", "F16C", "FMA", "LZCNT", "MOVBE"];

    #[test]
    fn every_feature_of_llvms_x86_64_v3_is_checked_and_each_one_missing_is_said() {
        let names: Vec<&str> = V3.iter().map(|f| f.0).collect();
        for f in ["avx", "avx2", "bmi", "bmi2", "f16c", "fma", "lzcnt", "movbe", "xsave", "sse4.2", "popcnt"] {
            assert!(names.contains(&f), "{f}");
        }
        assert_eq!(missing_v3(false, |f| f != "bmi" && f != "lzcnt"), ["BMI1", "LZCNT"]);
        assert_eq!(missing_v3(true, |f| f != "abm" && f != "xsave"), ["LZCNT", "XSAVE"]);
        assert!(missing_v3(false, |_| true).is_empty());
        let e = choose_for(Build::Release, cpu(&["BMI1", "F16C"]), &[]).unwrap_err();
        assert_eq!(e.code(), "cpu_too_old");
        let text = e.to_string();
        assert!(text.contains("lacks BMI1, F16C:") && text.contains("build-from-source"), "{text}");
    }

    #[test]
    fn a_releases_build_on_a_cpu_without_v3_is_refused_even_unprobed() {
        assert_eq!(choose_for(Build::Release, cpu(NOT_V3), &[]).unwrap_err().code(), "cpu_too_old");
        assert_eq!(choose_for(Build::Release, None, &["AVX2"]).unwrap_err().code(), "cpu_too_old");
    }

    #[test]
    fn a_build_from_source_on_a_cpu_without_v3_is_native_and_named_and_takes_no_prebuilt_set() {
        let (game, third, name) = choose_for(Build::Source, cpu(NOT_V3), &[]).unwrap();
        let named = ["-march=native", "-DLONGSHOT_NATIVE_CPU=ivybridge_ivybridge_0123456789"];
        for f in named {
            assert!(game.iter().any(|g| g == f) && third.iter().any(|t| t == f), "{f}: {game:?} {third:?}");
        }
        assert!(!third.iter().any(|f| f == "-march=x86-64-v3"), "the prebuilt set would be taken: {third:?}");
        let native = name.unwrap();
        assert_eq!(
            (native.name.as_str(), &native.features[..]),
            ("ivybridge_ivybridge_0123456789", &["-avx2".to_string()][..])
        );
        // (clang could not name it: the level cpuinfo shows, never an unnamed native)
        let (game, third, _) = choose_for(Build::Source, None, &["AVX2"]).unwrap();
        assert_eq!((game[0].as_str(), third[0].as_str()), ("-march=x86-64-v2", "-march=x86-64-v2"));
        let (game, _, _) = choose_for(Build::Source, None, &["SSE4.2", "AVX2"]).unwrap();
        assert_eq!(game[0], "-march=x86-64");
        // (the release's set itself stays v3, and is not refused)
        let (_, third, _) = choose_for(Build::ThirdPartySet, cpu(NOT_V3), &[]).unwrap();
        assert_eq!(third[0], "-march=x86-64-v3");
    }

    #[test]
    fn a_v3_cpu_builds_as_before_for_a_release_and_from_source() {
        for b in [Build::Release, Build::Source] {
            let (game, third, _) = choose_for(b, cpu(&[]), &[]).unwrap();
            assert!(
                game.iter().any(|f| f == "-march=native") && game.iter().any(|f| f.starts_with("-DLONGSHOT_NATIVE"))
            );
            assert_eq!(third, ["-march=x86-64-v3", "-ffp-contract=off"]);
        }
    }

    #[test]
    fn the_origin_is_the_trees_marker_and_none_is_a_build_from_source() {
        let d = crate::testdir("build-origin");
        assert_eq!(Build::of_tree(&d), Build::Source);
        std::fs::write(d.join(ORIGIN_FILE), "release\n").unwrap();
        assert_eq!(Build::of_tree(&d), Build::Release);
        // (a source build named like a release is still one)
        std::fs::write(d.join("VERSION"), "v3.1.0\n").unwrap();
        std::fs::write(d.join(ORIGIN_FILE), "source\n").unwrap();
        assert_eq!(Build::of_tree(&d), Build::Source);
    }

    #[test]
    fn the_compiler_runs_without_the_variables_no_key_holds() {
        let c = clang("clang");
        let envs: Vec<(String, Option<String>)> = c
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for v in UNKEYED_ENV {
            assert!(envs.contains(&(v.to_string(), None)), "{v} left in: {envs:?}");
        }
    }

    #[test]
    fn lld_link_is_lld_s_bytes_every_build() {
        let d = std::env::temp_dir().join(format!("build-compile-lld-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let lld = d.join("lld");
        std::fs::write(&lld, b"lld 1").unwrap();
        place_lld_link(&lld, &d.join("tools")).unwrap();
        // (a file put at its name, or the tools moved on: lld's bytes again; a new file, as one written in place
        // through a hard link would be lld itself)
        std::fs::remove_file(d.join("tools/lld-link.exe")).unwrap();
        std::fs::write(d.join("tools/lld-link.exe"), b"something else").unwrap();
        place_lld_link(&lld, &d.join("tools")).unwrap();
        assert_eq!(std::fs::read(d.join("tools/lld-link.exe")).unwrap(), b"lld 1");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A Windows image linked twice from the same object, a second apart: the same bytes with [`reproducible`], other
    /// bytes (the link's time) without. With the PC's clang and lld, as tests/compile_link.rs (none: passed over only
    /// with LONGSHOT_NO_CLANG=1).
    #[test]
    fn a_windows_link_of_the_same_inputs_makes_the_same_bytes() {
        let Some(cc) = which("clang") else {
            assert_eq!(std::env::var("LONGSHOT_NO_CLANG").as_deref(), Ok("1"), "no clang to link with");
            return;
        };
        let d = crate::testdir("toolchain-brepro");
        std::fs::write(d.join("m.c"), "int mainCRTStartup(void) { return 0; }\n").unwrap();
        // (lld as lld-link through -B, as the MSVC route links: llvm-mingw has no lld-link, only ld.lld)
        let mut b = Vec::new();
        let mut path = std::env::var_os("PATH").unwrap_or_default();
        if let Some(lld) = which("lld").or_else(|| which("ld.lld")) {
            place_lld_link(&lld, &d.join("tools")).unwrap();
            b.push(format!("-B{}", d.join("tools").display()));
            // (llvm-mingw's lld needs the DLLs beside it, which are not beside its new name: found on the PATH)
            let beside = lld.parent().map(Path::to_path_buf).into_iter();
            path = std::env::join_paths(beside.chain(std::env::split_paths(&path))).unwrap();
        }
        let link = |out: &str, extra: &[String]| {
            let status = clang(&cc)
                .env("PATH", &path)
                .args(&b)
                .args(["--target=x86_64-pc-windows-msvc", "-fuse-ld=lld", "-nostdlib", "-O1", "-o"])
                .arg(d.join(out))
                .arg(d.join("m.c"))
                .args(["-Wl,/entry:mainCRTStartup", "-Wl,/subsystem:console"])
                .args(extra)
                .status()
                .unwrap();
            assert!(status.success(), "{out}");
            std::fs::read(d.join(out)).unwrap()
        };
        let flag = [reproducible(false)];
        let (a, plain_a) = (link("a.exe", &flag), link("pa.exe", &[]));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let (b, plain_b) = (link("b.exe", &flag), link("pb.exe", &[]));
        assert_eq!(a, b, "the same inputs, the same bytes");
        assert_ne!(plain_a, plain_b, "without it, the link's time is in the image");
        assert_eq!(reproducible(true), "-Wl,-Xlink=/Brepro", "llvm-mingw's driver: the COFF option through -Xlink");
    }

    /// A Windows object compiled twice from the same source, a second apart, with [`reproducible_object`]: the same
    /// bytes, and no time stamp in its COFF header. With the PC's clang, as the link's check above.
    #[test]
    fn a_windows_object_of_the_same_source_is_the_same_bytes() {
        let Some(cc) = which("clang") else {
            assert_eq!(std::env::var("LONGSHOT_NO_CLANG").as_deref(), Ok("1"), "no clang to compile with");
            return;
        };
        let d = crate::testdir("toolchain-object-time");
        std::fs::write(d.join("m.c"), "int f(int x) { return x * 3; }\n").unwrap();
        let compile = |out: &str, extra: &[String]| {
            let status = clang(&cc)
                .args(["--target=x86_64-w64-mingw32", "-c", "-O1", "-o"])
                .arg(d.join(out))
                .arg(d.join("m.c"))
                .args(extra)
                .status()
                .unwrap();
            assert!(status.success(), "{out}");
            std::fs::read(d.join(out)).unwrap()
        };
        let flag = [reproducible_object()];
        let a = compile("a.o", &flag);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let b = compile("b.o", &flag);
        assert_eq!(a, b, "the same source, the same bytes");
        // (the COFF header's TimeDateStamp, bytes 4 to 8: none. Without the option llvm-mingw's clang writes the
        // compile's time there; whether another clang does by default is its own, so only the option's answer is asked)
        assert_eq!(a.get(4..8), Some(&[0u8; 4][..]), "no time stamp in the object's header");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn native_s_name_is_the_cpu_and_the_features_hash() {
        let n = native_name("znver4", "", &["+b".into(), "+a".into()]);
        assert_eq!(n, format!("znver4_znver4_{}", &build_base::key::sha1_hex(b"+a +b")[..10]));
    }

    #[test]
    fn a_missing_compiler_says_what_to_set() {
        let s = Settings::from_lookup(|n| (n == "EMSDK").then(|| "/nowhere".to_string()));
        let e = need(PathBuf::from("/nowhere/upstream/bin/clang"), &s).unwrap_err();
        assert_eq!(e.code(), "compiler_missing");
        assert!(e.to_string().starts_with("/nowhere/upstream/bin/clang not found: the builder's tools are incomplete"));
        assert!(e.to_string().contains("LONGSHOT_LLVM names an LLVM release's folder (now unset), EMSDK an emsdk"));
    }

    #[test]
    fn the_builder_s_llvm_comes_before_emsdk_and_the_path() {
        let d = crate::testdir("toolchain-llvm");
        let bin = d.join("llvm/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // (Windows' programs are named with .exe, as find looks for them)
        let exe = std::env::consts::EXE_SUFFIX;
        for f in ["clang", "ld.lld"] {
            std::fs::write(bin.join(format!("{f}{exe}")), "").unwrap();
        }
        let llvm = d.join("llvm").display().to_string();
        let s = Settings::from_lookup(|n| match n {
            "LONGSHOT_LLVM" => Some(llvm.clone()),
            "EMSDK" => Some("/nowhere".into()),
            _ => None,
        });
        assert_eq!(find("clang", &s), bin.join(format!("clang{exe}")));
        assert_eq!(find("lld", &s), bin.join(format!("ld.lld{exe}")));
    }
}
