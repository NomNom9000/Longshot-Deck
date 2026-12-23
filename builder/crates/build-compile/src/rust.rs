//! The Rust the game links: `liblongshot_rs.a`, the workspace's one staticlib (longshot-rs/, over game/crates/).
//!
//! A player's build compiles no Rust: a release's longshot-builder carries the library for its own platform, built from
//! the tree it carries, in that tree (`longshot-rs/prebuilt/<platform>/`, build-driver's `sources::carried_rust_path`),
//! and a build of that tree for that platform links it ([`Carried`], which build-driver gives only for the carried
//! tree). Any other build (a checkout's: a developer's tree, whatever its Rust; another platform's; a program that
//! carries none) takes it from the object store by a key of its Rust inputs, or builds it there with cargo
//! (`cargo build -p longshot-rs --profile game --target <the game's>`) in one shared folder for the PC
//! ([`crate::rust_store`]): a second checkout of the same Rust runs no cargo, and a change builds only its crates.
//! A player's build time does not grow, and a developer's change is what the game links.

use build_core::report::Reporter;
use build_core::{Error, IoContext, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::rust_store::{self, RustStore};

/// The library's file name (llvm-mingw's and Linux's: `lib<name>.a`).
pub const LIBRARY: &str = "liblongshot_rs.a";

/// The library the program carries, for a build of the tree it carries: built from that tree, for `target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    /// The platform it was built for (the program's own).
    pub target: Target,
    /// The library, as a file.
    pub library: PathBuf,
}

/// The Rust the game is linked with, for one target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Linux, x86-64 (glibc).
    Linux,
    /// Windows through llvm-mingw, the toolchain the host's C uses.
    WindowsGnu,
    /// Windows through MSVC's link (a developer's build without llvm-mingw).
    WindowsMsvc,
    /// macOS on Apple silicon.
    MacosArm64,
    /// macOS on x86-64.
    MacosX64,
}

impl Target {
    /// The target of a game built with `tc`: macOS's architecture, llvm-mingw's Windows, MSVC's, or Linux.
    pub fn of(tc: &crate::toolchain::Toolchain) -> Target {
        if tc.macos {
            return if tc.arch == "arm64" { Target::MacosArm64 } else { Target::MacosX64 };
        }
        match (tc.windows, tc.mingw.is_some()) {
            (false, _) => Target::Linux,
            (true, true) => Target::WindowsGnu,
            (true, false) => Target::WindowsMsvc,
        }
    }

    /// Rust's name of the target.
    pub fn triple(self) -> &'static str {
        match self {
            Target::Linux => "x86_64-unknown-linux-gnu",
            Target::WindowsGnu => "x86_64-pc-windows-gnullvm",
            Target::WindowsMsvc => "x86_64-pc-windows-msvc",
            Target::MacosArm64 => "aarch64-apple-darwin",
            Target::MacosX64 => "x86_64-apple-darwin",
        }
    }

    /// The release's name of the platform.
    pub fn platform(self) -> &'static str {
        match self {
            Target::Linux => "linux-x64",
            Target::WindowsGnu => "windows-x64",
            Target::WindowsMsvc => "windows-x64-msvc",
            Target::MacosArm64 => "macos-arm64",
            Target::MacosX64 => "macos-x64",
        }
    }

    /// The target of Rust's name `triple`, `None` for one the game is never built for.
    pub fn from_triple(triple: &str) -> Option<Target> {
        [Target::Linux, Target::WindowsGnu, Target::WindowsMsvc].into_iter().find(|t| t.triple() == triple)
    }

    /// The platform a release's program for this system carries the library for (llvm-mingw's Windows, or Linux).
    pub fn this_system() -> Target {
        if cfg!(windows) {
            Target::WindowsGnu
        } else if cfg!(target_os = "macos") {
            if cfg!(target_arch = "aarch64") { Target::MacosArm64 } else { Target::MacosX64 }
        } else {
            Target::Linux
        }
    }

    /// The library's file name.
    pub fn library(self) -> &'static str {
        match self {
            Target::WindowsMsvc => "longshot_rs.lib",
            _ => LIBRARY,
        }
    }

    /// What Rust's standard library needs of the system, past what the host already links.
    pub fn system_libs(self) -> &'static [&'static str] {
        match self {
            Target::Linux | Target::MacosArm64 | Target::MacosX64 => &[],
            Target::WindowsGnu | Target::WindowsMsvc => {
                &["-lntdll", "-luserenv", "-lws2_32", "-lbcrypt", "-lsynchronization"]
            } // (std's WaitOnAddress / WakeByAddress*)
        }
    }
}

/// Whether the tree has Rust for the game (a tree from before longshot-rs has none, and links none).
pub fn has_rust(root: &Path) -> bool {
    root.join("longshot-rs").join("Cargo.toml").is_file()
}

/// The carried library when it is `target`'s: its file, else `None` (cargo builds it).
pub fn carried_for(carried: Option<&Carried>, target: Target) -> Option<&Path> {
    carried.filter(|c| c.target == target).map(|c| c.library.as_path())
}

/// The library to link for `target`: the carried one when it is `target`'s ([`Carried`]: the tree is the one the
/// program carries), else the store's library of the tree's Rust, built there by cargo when it has none (`cargo`:
/// `LONGSHOT_CARGO`'s, else the PATH's), linked into `work`. `None` when the tree has no Rust.
#[allow(clippy::too_many_arguments)]
pub fn library(
    root: &Path,
    work: &Path,
    target: Target,
    carried: Option<&Carried>,
    store: &RustStore,
    cargo: Option<&Path>,
    cc: &[(String, OsString)],
    r: &Reporter,
) -> Result<Option<PathBuf>> {
    if !has_rust(root) {
        return Ok(None);
    }
    if let Some(lib) = carried_for(carried, target) {
        r.log(format!("the game's Rust: the one this builder carries, {}", target.platform()));
        return Ok(Some(lib.to_path_buf()));
    }
    let cargo = cargo.map(Path::to_path_buf).or_else(|| crate::toolchain::which("cargo"));
    // (the root Cargo.toml's workspace holds the builder's crates too: a player's tree, which carries no builder/,
    // cannot be built by cargo, with or without it)
    let checkout = root.join("builder").is_dir();
    let (Some(cargo), true) = (cargo, checkout) else {
        let carried = match carried {
            Some(c) => format!("this builder carries it for {} only", c.target.platform()),
            None => {
                "this builder carries none (it is not a release's, or its tree is not the one it carries)".to_owned()
            }
        };
        let why = if checkout {
            "no cargo was found: install Rust (mise install) or set LONGSHOT_CARGO".to_owned()
        } else {
            "this tree is a player's (it has no builder/), which cargo cannot build: use a release's builder on its own \
             platform, or a checkout"
                .to_owned()
        };
        return Err(Error::player(
            "rust_missing",
            format!("The game's Rust (longshot-rs) for {} cannot be had: {carried}, and {why}.", target.platform()),
        ));
    };
    let built = from_store(root, work, store, target, &cargo, cc, r)?;
    Ok(Some(built))
}

/// The library for `target` from the store ([`crate::rust_store`]): the one of the tree's Rust inputs' key when the
/// store has it (no cargo runs), else cargo's build in the store's shared folder, put in under that key. Either way
/// linked into `work` (`work/rust/<library>`), what the link reads.
fn from_store(
    root: &Path,
    work: &Path,
    store: &RustStore,
    target: Target,
    cargo: &Path,
    cc: &[(String, OsString)],
    r: &Reporter,
) -> Result<PathBuf> {
    let t = std::time::Instant::now();
    let inputs = rust_store::gather(root)?;
    let toolchain = rust_store::toolchain(cargo, root)?;
    let env = rust_store::affecting_env(std::env::vars());
    let key_text = inputs.key_text(&toolchain, target.triple(), cc, &env);
    let key = inputs.key(&toolchain, target.triple(), cc, &env);
    let file = target.library();
    let at = work.join("rust").join(file);
    let place = |lib: &Path| -> Result<PathBuf> {
        crate::store::place(lib, &at)?;
        Ok(at.clone())
    };
    // (a work folder's old rust-target/, from before the store, is left: a work folder may be shared (a base's
    // pack-work), and what it holds is not this build's to remove)
    let lib = store.lib_dir(&key).join(file);
    if lib.is_file() {
        rust_store::mark(&store.lib_dir(&key));
        r.log(format!(
            "the game's Rust: from the store, {} ({} files hashed, {:.2} s, no cargo)",
            &key[..12],
            inputs.files.len(),
            t.elapsed().as_secs_f64()
        ));
        return place(&lib);
    }
    let shared = store.work(&rust_store::work_name(&toolchain, &inputs));
    let waited = std::time::Instant::now();
    let _lock = rust_store::WorkLock::take(&shared)?;
    if waited.elapsed().as_secs() >= 1 {
        r.log(format!("the game's Rust: waited {:.1} s for another build's cargo", waited.elapsed().as_secs_f64()));
    }
    // (that build may have made this one)
    if lib.is_file() {
        rust_store::mark(&store.lib_dir(&key));
        r.log(format!("the game's Rust: from the store, {} (made by the build waited for)", &key[..12]));
        return place(&lib);
    }
    let src = shared.join("src");
    let copied = rust_store::sync(&inputs, &src)?;
    let target_dir = shared.join("target");
    rust_store::mark(&shared);
    let dropped = drop_stale_sys(&target_dir, target, cc);
    if dropped > 0 {
        r.log(format!(
            "the game's Rust: the C compilers cargo is given changed: {dropped} -sys crates' builds dropped (their \
             CMake caches name the old compiler)"
        ));
    }
    let tc = std::time::Instant::now();
    // (no --locked: the manifest cargo is given has only longshot-rs's crates as members, so cargo trims the copied
    // Cargo.lock of the others' packages; the versions it keeps are the lock's)
    let out = std::process::Command::new(cargo)
        .args(["build", "--profile", "game", "-p", "longshot-rs", "--target", target.triple()])
        .arg("--manifest-path")
        .arg(src.join("Cargo.toml"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", &target_dir)
        .envs(cc.iter().map(|(k, v)| (k, v)))
        .envs(remap_flags(target, &src, cc))
        .output()
        .at(cargo)?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let mut tail = said.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        // (the target's standard library missing: rustup's toolchain has only its host's; mise.toml's lists the game's)
        if said.contains("can't find crate for `core`") || said.contains("can't find crate for `std`") {
            tail.push_str(&format!(
                "\n(the Rust target {} is not installed: mise install, or rustup target add {})",
                target.triple(),
                target.triple()
            ));
        }
        return Err(Error::tool("cargo build -p longshot-rs", tail));
    }
    let built = target_dir.join(target.triple()).join("game").join(file);
    if !built.is_file() {
        return Err(Error::tool("cargo build -p longshot-rs", format!("no {} after the build", built.display())));
    }
    let lib = store.put(&key, file, &built, &key_text)?;
    r.log(format!(
        "the game's Rust: built with cargo for {} in the store's shared folder ({copied} files copied in, {:.1} s), \
         stored as {}",
        target.triple(),
        tc.elapsed().as_secs_f64(),
        &key[..12]
    ));
    let gone = store.evict(&shared, &store.lib_dir(&key));
    if !gone.is_empty() {
        r.log(format!(
            "the game's Rust: the store over its {} MB: {} least recently used let go ({} MB)",
            store.cap >> 20,
            gone.len(),
            gone.iter().map(|g| g.1).sum::<u64>() >> 20
        ));
    }
    place(&lib)
}

/// `--remap-path-prefix` of the shared sources (`src`) to `/longshot`, so what cargo builds names no folder of the PC:
/// added to the flags cargo reads for the target (RUSTFLAGS when the environment sets it, as cargo then reads only
/// it; else the target's, after any [`cc_env`] gives).
fn remap_flags(target: Target, src: &Path, cc: &[(String, OsString)]) -> Vec<(String, OsString)> {
    let remap = format!("--remap-path-prefix={}=/longshot", src.display());
    let name = format!("CARGO_TARGET_{}_RUSTFLAGS", target.triple().replace('-', "_").to_ascii_uppercase());
    if let Some(mut v) = std::env::var_os("RUSTFLAGS") {
        // (cargo then reads RUSTFLAGS alone: the target's flags [`cc_env`] gives, the CPU level among them, go in it)
        if let Some((_, own)) = cc.iter().find(|(k, _)| *k == name) {
            v.push(" ");
            v.push(own);
        }
        v.push(format!(" {remap}"));
        return vec![("RUSTFLAGS".into(), v)];
    }
    let mut v = cc
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var_os(&name))
        .unwrap_or_default();
    if !v.is_empty() {
        v.push(" ");
    }
    v.push(remap);
    vec![(name, v)]
}

/// The C compilers the build scripts' `cc` takes for `target` (cargo's variables for its run): for llvm-mingw's
/// Windows, the toolchain's own clang and clang++ with its target flags, and an `llvm-ar` (llvm-mingw's, else the
/// LLVM's the settings name). (Without them cc looks for `x86_64-w64-mingw32-clang` on the PATH, which a cross build
/// on Linux need not have and the trimmed llvm-mingw of the Windows builder does not.) For Linux with the pinned
/// sysroot: the toolchain's clang with `--sysroot`, so the game's Rust's C (QuickJS) is compiled against the glibc
/// the game links with, not the PC's newer headers (whose `__isoc23_strtol` the sysroot's glibc lacks: the link
/// fails); without a sysroot, none, the PATH's as before.
///
/// And for every target, the game's CPU level (`-Ctarget-cpu`, the C's `-march`: [`target_cpu`]) in the target's
/// RUSTFLAGS, so the game's Rust is built for the CPU its C and lifted code are. Being in these variables, it is in
/// the Rust store's key.
///
/// And the mods' shader compiler's library ([`shaderc_dir`]).
pub fn cc_env(
    target: Target,
    tc: &crate::toolchain::Toolchain,
    s: &crate::options::Settings,
) -> Vec<(String, OsString)> {
    let mut env = compilers_env(target, tc, s);
    if let Some(dir) = shaderc_dir(target, s) {
        env.push(("SHADERC_LIB_DIR".into(), dir));
    }
    if let Some(cpu) = target_cpu(&tc.cpu) {
        let name = format!("CARGO_TARGET_{}_RUSTFLAGS", target.triple().replace('-', "_").to_ascii_uppercase());
        let flag = format!("-Ctarget-cpu={cpu}");
        match env.iter_mut().find(|(k, _)| *k == name) {
            Some((_, v)) => {
                v.push(" ");
                v.push(&flag);
            }
            None => env.push((name, OsString::from(flag))),
        }
    }
    env
}

/// The `SHADERC_LIB_DIR` the shaderc crate is given: the tool's library folder for this system. For another system's
/// game none of it fits, nor the checkout's that .cargo/config.toml names, so an empty one, and the crate compiles the
/// C++ itself (with CMake). `None` leaves the checkout's.
fn shaderc_dir(target: Target, s: &crate::options::Settings) -> Option<OsString> {
    if target != Target::this_system() {
        return Some(OsString::new());
    }
    s.shaderc.as_ref().map(|d| d.join("lib").into_os_string())
}

/// The `-Ctarget-cpu` of the C's CPU flags (their last `-march=`): `x86-64-v3`, `native` or `RX_MARCH`'s level.
pub fn target_cpu(cpu: &[String]) -> Option<&str> {
    cpu.iter().rev().find_map(|f| f.strip_prefix("-march=")).filter(|m| !m.is_empty())
}

fn compilers_env(
    target: Target,
    tc: &crate::toolchain::Toolchain,
    s: &crate::options::Settings,
) -> Vec<(String, OsString)> {
    if target == Target::Linux {
        return linux_cc_env(tc, s);
    }
    if target != Target::WindowsGnu {
        return Vec::new();
    }
    let t = target.triple().replace('-', "_");
    let mut cxx = tc.cxx_mode.clone();
    cxx.extend(tc.native_target.iter().cloned());
    let mut env = vec![
        (format!("CC_{t}"), tc.cc.clone().into_os_string()),
        (format!("CFLAGS_{t}"), flags_text(&tc.native_target)),
        (format!("CXX_{t}"), tc.cxx.clone().into_os_string()),
        (format!("CXXFLAGS_{t}"), flags_text(&cxx)),
        (SHELL_ESCAPED.to_owned(), OsString::from("1")),
    ];
    let ar = crate::toolchain::find("llvm-ar", s);
    if ar.is_file() {
        env.push((format!("AR_{t}"), ar.into_os_string()));
    }
    // (the linker of what cargo links for the target (a dependency's cdylib): llvm-mingw's driver for it, else its
    // clang told the target)
    let upper = t.to_ascii_uppercase();
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let driver = tc.mingw.as_ref().map(|m| m.join("bin").join(format!("x86_64-w64-mingw32-clang{exe}")));
    match driver.filter(|d| d.is_file()) {
        Some(d) => env.push((format!("CARGO_TARGET_{upper}_LINKER"), d.into_os_string())),
        None => {
            env.push((format!("CARGO_TARGET_{upper}_LINKER"), tc.cc.clone().into_os_string()));
            env.push((
                format!("CARGO_TARGET_{upper}_RUSTFLAGS"),
                OsString::from("-Clink-arg=--target=x86_64-w64-mingw32"),
            ));
        }
    }
    env
}

/// Tells `cc` (and the cmake crate, through it) to read `*FLAGS` as shell words, not split at each space.
const SHELL_ESCAPED: &str = "CC_SHELL_ESCAPED_FLAGS";

/// Flags as one `*FLAGS` text read as shell words ([`SHELL_ESCAPED`]): a flag of plain characters as it is, any other
/// (a space in a sysroot's path, a Windows path's backslashes) in single quotes, so it stays one flag.
fn flags_text(flags: &[String]) -> OsString {
    let plain = |f: &str| !f.is_empty() && f.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=+,.:/@%".contains(&b));
    let words: Vec<String> =
        flags.iter().map(|f| if plain(f) { f.clone() } else { format!("'{}'", f.replace('\'', "'\\''")) }).collect();
    OsString::from(words.join(" "))
}

/// The file beside the game's Rust's target folder that records the C compilers cargo was last given ([`cc_env`]).
const CC_STAMP: &str = "cc-env.txt";

/// `cc` as one text: what [`CC_STAMP`] holds.
fn cc_text(cc: &[(String, OsString)]) -> String {
    let mut lines: Vec<String> = cc.iter().map(|(k, v)| format!("{k}={}", v.to_string_lossy())).collect();
    lines.sort();
    lines.join("\n") + "\n"
}

/// When the C compilers cargo is given (`cc`) are not the ones of the last build in `target_dir`, every `-sys`
/// crate's build-script output and fingerprint for `target` dropped, so cargo builds them again from nothing: a
/// crate configured by CMake (shaderc-sys) keeps its compiler in its CMakeCache.txt and refuses another ("You have
/// changed variables that require your cache to be deleted"). A target folder without the record (from before it)
/// counts as changed when it holds any build. The record is then written. Returns how many folders went.
fn drop_stale_sys(target_dir: &Path, target: Target, cc: &[(String, OsString)]) -> usize {
    let stamp = target_dir.join(format!("{CC_STAMP}.{}", target.triple()));
    let want = cc_text(cc);
    if std::fs::read_to_string(&stamp).is_ok_and(|had| had == want) {
        return 0;
    }
    let mut n = 0;
    let profile = target_dir.join(target.triple()).join("game");
    for sub in ["build", ".fingerprint"] {
        let Ok(entries) = std::fs::read_dir(profile.join(sub)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains("-sys-") && e.path().is_dir() && std::fs::remove_dir_all(e.path()).is_ok() {
                n += 1;
            }
        }
    }
    if std::fs::create_dir_all(target_dir).is_ok() {
        let _ = std::fs::write(&stamp, want);
    }
    n
}

/// [`cc_env`]'s Linux half: the toolchain's clang and its C++ driver with its target flags (the sysroot among them)
/// for the game's target, when the toolchain builds against a sysroot; nothing otherwise.
fn linux_cc_env(tc: &crate::toolchain::Toolchain, s: &crate::options::Settings) -> Vec<(String, OsString)> {
    if !tc.target.iter().any(|f| f.starts_with("--sysroot=")) {
        return Vec::new();
    }
    let t = Target::Linux.triple().replace('-', "_");
    let mut cxx = tc.cxx_mode.clone();
    cxx.extend(tc.target.iter().cloned());
    let mut env = vec![
        (format!("CC_{t}"), tc.cc.clone().into_os_string()),
        (format!("CFLAGS_{t}"), flags_text(&tc.target)),
        (format!("CXX_{t}"), tc.cxx.clone().into_os_string()),
        (format!("CXXFLAGS_{t}"), flags_text(&cxx)),
        (SHELL_ESCAPED.to_owned(), OsString::from("1")),
    ];
    let ar = crate::toolchain::find("llvm-ar", s);
    if ar.is_file() {
        env.push((format!("AR_{t}"), ar.into_os_string()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_core::report::Format;

    fn linux_toolchain(target: Vec<String>) -> crate::toolchain::Toolchain {
        crate::toolchain::Toolchain {
            windows: false,
            mingw: None,
            macos: false,
            arch: String::new(),
            cc: PathBuf::from("/pinned/llvm/bin/clang"),
            cxx: PathBuf::from("/pinned/llvm/bin/clang"),
            cxx_mode: vec!["--driver-mode=g++".into()],
            target,
            native_target: Vec::new(),
            native_link: Vec::new(),
            cpu: Vec::new(),
            third_party_cpu: Vec::new(),
            native_cpu: None,
            native_features: vec![],
            nm: None,
        }
    }

    /// The game's Rust is built for the C's CPU level, on Linux and on llvm-mingw's Windows, and the flag reaches
    /// cargo's variables beside the remap (with the Windows link flag kept).
    #[test]
    fn the_rust_takes_the_c_s_cpu_level_to_cargo() {
        let s = crate::options::Settings::from_lookup(|_| None);
        let cpu = vec!["-march=x86-64-v3".to_string(), "-ffp-contract=off".to_string()];
        assert_eq!(target_cpu(&cpu), Some("x86-64-v3"));
        assert_eq!(target_cpu(&["-march=native".into(), "-DLONGSHOT_NATIVE_CPU=x".into()]), Some("native"));
        assert_eq!(target_cpu(&[]), None);
        let mut linux = linux_toolchain(Vec::new());
        linux.cpu = cpu.clone();
        let mut windows = linux_toolchain(Vec::new());
        windows.windows = true;
        windows.mingw = Some(PathBuf::from("/no/llvm-mingw"));
        windows.cpu = cpu;
        for (target, tc) in [(Target::Linux, &linux), (Target::WindowsGnu, &windows)] {
            assert_eq!(Target::of(tc), target);
            let name = format!("CARGO_TARGET_{}_RUSTFLAGS", target.triple().replace('-', "_").to_ascii_uppercase());
            let cc = cc_env(target, tc, &s);
            let own = cc.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string_lossy().into_owned());
            let own = own.unwrap_or_else(|| panic!("{target:?}: {cc:?}"));
            assert!(own.contains("-Ctarget-cpu=x86-64-v3"), "{target:?}: {own}");
            if target == Target::WindowsGnu {
                assert!(own.contains("-Clink-arg=--target=x86_64-w64-mingw32"), "the link flag kept: {own}");
            }
            let to_cargo = remap_flags(target, Path::new("/src"), &cc);
            let (_, v) = &to_cargo[0];
            let v = v.to_string_lossy();
            assert!(v.contains("-Ctarget-cpu=x86-64-v3") && v.contains("--remap-path-prefix=/src=/longshot"), "{v}");
        }
    }

    /// A change of the C compilers drops the -sys crates' builds once (their CMake caches name the old compiler), and
    /// the same compilers again drop nothing.
    #[test]
    fn changed_cc_drops_the_sys_builds_once() {
        let d = crate::testdir("rust-cc-stamp");
        let profile = d.join(Target::Linux.triple()).join("game");
        for p in ["build/shaderc-sys-0a/out/build", ".fingerprint/shaderc-sys-0a", "build/serde-1b"] {
            std::fs::create_dir_all(profile.join(p)).unwrap();
        }
        let cc = vec![("CC_x86_64_unknown_linux_gnu".to_string(), OsString::from("/pinned/clang"))];
        assert_eq!(drop_stale_sys(&d, Target::Linux, &cc), 2);
        assert!(!profile.join("build/shaderc-sys-0a").exists() && profile.join("build/serde-1b").is_dir());
        std::fs::create_dir_all(profile.join("build/shaderc-sys-0a/out")).unwrap();
        assert_eq!(drop_stale_sys(&d, Target::Linux, &cc), 0);
        assert!(profile.join("build/shaderc-sys-0a").is_dir());
    }

    /// Linux with the pinned sysroot: the game's Rust's C is compiled by the toolchain's clang against that sysroot
    /// (the PC's newer glibc headers left a `__isoc23_strtol` the sysroot's glibc does not have); without one, the
    /// PATH's compiler as before.
    #[test]
    fn linux_cc_takes_the_sysroot() {
        let s = crate::options::Settings::from_lookup(|_| None);
        let tc = linux_toolchain(vec!["--sysroot=/pinned/sysroot".into()]);
        let env: std::collections::HashMap<_, _> = cc_env(Target::Linux, &tc, &s).into_iter().collect();
        assert_eq!(env["CC_x86_64_unknown_linux_gnu"], OsString::from("/pinned/llvm/bin/clang"));
        assert_eq!(env["CFLAGS_x86_64_unknown_linux_gnu"], OsString::from("--sysroot=/pinned/sysroot"));
        assert_eq!(
            env["CXXFLAGS_x86_64_unknown_linux_gnu"],
            OsString::from("--driver-mode=g++ --sysroot=/pinned/sysroot")
        );
        if Target::this_system() == Target::Linux {
            assert!(cc_env(Target::Linux, &linux_toolchain(Vec::new()), &s).is_empty());
            let mut own = s.clone();
            own.shaderc = Some("/t/shaderc".into());
            assert_eq!(shaderc_dir(Target::Linux, &own), Some(OsString::from("/t/shaderc/lib")));
            assert_eq!(shaderc_dir(Target::WindowsGnu, &own), Some(OsString::new()), "never Linux's for Windows' game");
        }
        assert_eq!(env["CC_SHELL_ESCAPED_FLAGS"], OsString::from("1"));
    }

    /// A flag with a space (a sysroot under a folder with one) or a Windows path stays one flag.
    #[test]
    fn flags_with_spaces_stay_one_flag() {
        let f = ["--sysroot=/home/a b/sysroot".to_string(), "-IC:\\x".into(), "it's".into(), "-O2".into()];
        assert_eq!(flags_text(&f), OsString::from("'--sysroot=/home/a b/sysroot' '-IC:\\x' 'it'\\''s' -O2"));
    }

    fn tree(name: &str) -> PathBuf {
        let d = crate::testdir(name);
        std::fs::create_dir_all(d.join("longshot-rs/src")).unwrap();
        std::fs::create_dir_all(d.join("builder")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(d.join("longshot-rs/Cargo.toml"), "[package]\n").unwrap();
        d
    }

    fn quiet() -> Reporter {
        Reporter::to(Format::Text, Box::new(std::io::sink()))
    }

    /// A cargo that makes the library where `cargo build --target <triple> --profile game` puts it and counts its
    /// builds in `<d>/builds`, says a version for `-V`, with a `rustc` beside it for `-vV`.
    #[cfg(unix)]
    fn fake_cargo(d: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (cargo, rustc) = (bin.join("cargo"), bin.join("rustc"));
        std::fs::write(
            &cargo,
            format!(
                "#!/bin/sh\n[ \"$1\" = -V ] && {{ echo cargo 1; exit 0; }}\necho x >> '{}'\n\
                 while [ \"$1\" != --target ]; do shift; done\nmkdir -p \"$CARGO_TARGET_DIR/$2/game\"\n\
                 echo cargo > \"$CARGO_TARGET_DIR/$2/game/liblongshot_rs.a\"\n",
                d.join("builds").display()
            ),
        )
        .unwrap();
        std::fs::write(&rustc, "#!/bin/sh\necho rustc 1\n").unwrap();
        for f in [&cargo, &rustc] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        cargo
    }

    #[cfg(unix)]
    fn builds(d: &Path) -> usize {
        std::fs::read_to_string(d.join("builds")).map_or(0, |t| t.lines().count())
    }

    #[test]
    fn the_carried_library_is_taken_only_for_its_own_platform() {
        let d = tree("rust-carried");
        let carried = Carried { target: Target::Linux, library: d.join("carried.a") };
        assert_eq!(carried_for(Some(&carried), Target::Linux), Some(carried.library.as_path()));
        assert_eq!(carried_for(Some(&carried), Target::WindowsGnu), None, "another platform's");
        assert_eq!(carried_for(None, Target::Linux), None, "none carried");
        assert_eq!(Target::from_triple("x86_64-pc-windows-gnullvm"), Some(Target::WindowsGnu));
        assert_eq!(Target::from_triple("aarch64-apple-darwin"), None, "a target the game is never built for");
        assert!(!has_rust(&d.join("builder")));
        let r = quiet();
        let store = RustStore::new(&d.join("store"), None);
        assert_eq!(
            library(&d.join("builder"), &d, Target::Linux, Some(&carried), &store, None, &[], &r).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_carried_tree_links_the_carried_library_and_any_other_builds_once_into_the_store() {
        let d = tree("rust-library");
        let work = d.join("work");
        let cargo = fake_cargo(&d);
        let store = RustStore::new(&d.join("store"), None);
        let lib = d.join("carried").join(LIBRARY);
        std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
        std::fs::write(&lib, "carried").unwrap();
        std::fs::write(d.join("longshot-rs/src/lib.rs"), "").unwrap();
        let carried = Carried { target: Target::Linux, library: lib.clone() };
        let r = quiet();
        // (the tree the program carries: its library, cargo never run)
        let got = library(&d, &work, Target::Linux, Some(&carried), &store, Some(&cargo), &[], &r).unwrap().unwrap();
        assert_eq!(got, lib);
        assert_eq!(builds(&d), 0, "cargo did not run");
        // (another tree, or the carried one built for another platform: cargo's build, in the store, linked into work)
        let at = work.join("rust").join(LIBRARY);
        assert_eq!(library(&d, &work, Target::Linux, None, &store, Some(&cargo), &[], &r).unwrap(), Some(at.clone()));
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "cargo\n");
        assert_eq!(builds(&d), 1);
        // (the same Rust again, from another work folder: the store's library, no cargo)
        let other = d.join("other-work");
        let again = library(&d, &other, Target::Linux, None, &store, Some(&cargo), &[], &r).unwrap();
        assert_eq!(again, Some(other.join("rust").join(LIBRARY)));
        assert_eq!(builds(&d), 1, "a hit runs no cargo");
        // (a source changed: cargo again)
        std::fs::write(d.join("longshot-rs/src/lib.rs"), "// changed").unwrap();
        library(&d, &work, Target::Linux, None, &store, Some(&cargo), &[], &r).unwrap();
        assert_eq!(builds(&d), 2);
        library(&d, &work, Target::WindowsGnu, Some(&carried), &store, Some(&cargo), &[], &r).unwrap();
        assert_eq!(builds(&d), 3, "another target, another key");
        // (nothing to build with: a player's tree carries no builder/, so cargo can't build it)
        std::fs::remove_dir_all(d.join("builder")).unwrap();
        let e = library(&d, &work, Target::Linux, None, &store, Some(&cargo), &[], &r).unwrap_err();
        assert!(e.to_string().contains("carries none") && e.to_string().contains("has no builder/"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
