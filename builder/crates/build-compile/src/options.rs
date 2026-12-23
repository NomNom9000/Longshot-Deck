//! What a compile is asked to do ([`Options`]) and the switches it reads ([`Settings`]).
//!
//! The switches are the environment's (`docs/dev/reference/build.md`, "Build switches"), read once into [`Settings`]
//! by [`Settings::from_env`], or set by the caller: nothing below reads the environment itself.

use std::path::PathBuf;

/// What the compile makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The game: its executable and the renderer's module.
    Game,
    /// The game alone, the renderer neither compiled nor linked (`compile --only game`: a development pack whose
    /// change cannot reach the renderer; never a player's build).
    GameOnly,
    /// The renderer alone, no lift needed (`compile --only renderer`).
    RendererOnly,
    /// Everything up to the compile, without the lift's files (no game here): what would be compiled, and which files
    /// it reads are missing. Nothing is compiled (CI's check of a player's tree).
    DryRun,
    /// The release's set of third-party objects, into this folder ([`crate::prebuilt`]): those alone compiled, nothing
    /// linked, no game needed.
    ThirdPartySet(PathBuf),
}

/// A profile build's half: count branches, or build with a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pgo {
    /// Neither.
    Off,
    /// Count branches for a profile (`=gen`).
    Generate,
    /// Build with this merged profile.
    Use(PathBuf),
}

impl Pgo {
    fn from(value: Option<String>) -> Pgo {
        match value.as_deref().map(str::trim) {
            None | Some("") => Pgo::Off,
            Some("gen") => Pgo::Generate,
            Some(p) => Pgo::Use(PathBuf::from(p)),
        }
    }
}

/// How the game's executable is linked: the lifted game inside it, or apart from it as a game module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameLink {
    /// One executable: the runtime (the host, the game's Rust, the built-in mods) and the lifted game, linked together.
    Static,
    /// `RX_GAME_MODULE` (Linux; a development switch until the builder carries the runtime): the lifted game is a module
    /// of its own, `game.so` beside the runtime's executable, which loads it at the start (host/game_module.c).
    Module {
        /// The guest libc's entry hooks (host/nn_libc.c, every guest memcpy and memset) go into the module, beside the
        /// code that calls them (`RX_GAME_MODULE=1`); else they stay in the runtime, one import's jump a call away
        /// (`RX_GAME_MODULE=runtime-libc`: the measurement's control).
        libc_in_module: bool,
    },
}

impl GameLink {
    /// `RX_GAME_MODULE`'s value: unset or off, one executable; `runtime-libc`, the module with the libc hooks left in
    /// the runtime; any other value on, the module with them inside.
    pub fn parse(value: Option<&str>) -> GameLink {
        match value.map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("runtime-libc") => GameLink::Module { libc_in_module: false },
            v if on(v) => GameLink::Module { libc_in_module: true },
            _ => GameLink::Static,
        }
    }
}

/// An optimisation level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// `-O0`.
    O0,
    /// `-O1`.
    O1,
    /// `-O2`.
    O2,
    /// `-O3`.
    O3,
}

impl Level {
    /// The flag.
    pub fn flag(self) -> &'static str {
        match self {
            Level::O0 => "-O0",
            Level::O1 => "-O1",
            Level::O2 => "-O2",
            Level::O3 => "-O3",
        }
    }

    /// `O1`, `-O2`, `o3`...; `None` for anything else.
    pub fn parse(text: &str) -> Option<Level> {
        match text.trim().trim_start_matches('-').to_ascii_uppercase().as_str() {
            "O0" => Some(Level::O0),
            "O1" => Some(Level::O1),
            "O2" => Some(Level::O2),
            "O3" => Some(Level::O3),
            _ => None,
        }
    }
}

/// The build's switches.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The game is built for Windows (on Windows, or `RX_TARGET=windows` with llvm-mingw).
    pub windows: bool,
    /// The game is built for macOS (on macOS).
    pub macos: bool,
    /// The macOS game's architecture: the builder's own, `arm64` or `x86_64`.
    pub arch: String,
    /// `LONGSHOT_MINGW`: llvm-mingw's folder, whose clang, headers and libraries build the Windows game.
    pub mingw: Option<PathBuf>,
    /// `LONGSHOT_LLVM`: the Linux compiler's folder (`bin/clang`, `bin/ld.lld`): the builder's tools/llvm (build-driver's
    /// tools.rs), or a developer's LLVM release.
    pub llvm: Option<PathBuf>,
    /// `EMSDK`: an emsdk checkout, where clang and lld are looked for (`upstream/bin`) when `LONGSHOT_LLVM` names none.
    pub emsdk: PathBuf,
    /// `LONGSHOT_SYSROOT`: the root a Linux build compiles and links against (tools.lock's `sysroot`).
    pub sysroot: Option<PathBuf>,
    /// `RX_MARCH`: the CPU level, else this PC's CPU.
    pub march: Option<String>,
    /// `LONGSHOT_HEADERS`: the Vulkan, SPIR-V and VMA headers (tools.lock's `headers`), looked in first.
    pub headers: Option<PathBuf>,
    /// `LONGSHOT_VULKAN_HEADERS`, `LONGSHOT_SPIRV_HEADERS`, `LONGSHOT_VMA_HEADERS`: a package root or its `include/`.
    pub header_dirs: [Option<PathBuf>; 3],
    /// `LONGSHOT_FFMPEG`: a prefix with FFmpeg's static libraries and dav1d's (tools.lock's `ffmpeg`; Linux: else pkg-config's).
    pub ffmpeg: Option<PathBuf>,
    /// `LONGSHOT_SHADERC`: the folder of the mods' shader compiler's library (tools.lock's `shaderc`), for a game's Rust
    /// cargo builds here, for this system.
    pub shaderc: Option<PathBuf>,
    /// `LONGSHOT_CARGO`: the cargo that builds the game's Rust when the program carries none for the tree (else the
    /// PATH's; [`crate::rust`]).
    pub cargo: Option<PathBuf>,
    /// `LONGSHOT_RUST_STORE_MB`: the size the store's game Rust (its libraries and its shared cargo target folders,
    /// [`crate::rust_store`]) is kept to, in MB; else [`crate::rust_store::DEFAULT_MB`].
    pub rust_store_mb: Option<u64>,
    /// `LONGSHOT_SDL2`: `libSDL2-2.0.so.0` to put beside a Linux game (the file, or the folder that holds it).
    pub sdl2: Option<PathBuf>,
    /// `LONGSHOT_SDL_DIR`: the folder of `SDL2.dll` and `SDL3.dll` for a Windows game (else the tree's third_party/sdl2).
    pub sdl_dir: Option<PathBuf>,
    /// `LONGSHOT_SDL3`: `libSDL3.0.dylib` for a macOS game whose SDL2 is the compat library.
    pub sdl3: Option<PathBuf>,
    /// `LONGSHOT_MOLTENVK`: the approved `libMoltenVK.dylib` for a macOS game.
    pub moltenvk: Option<PathBuf>,
    /// `LONGSHOT_VULKAN_LOADER`: `libvulkan.1.dylib` for a macOS game (else MoltenVK is loaded directly).
    pub vulkan_loader: Option<PathBuf>,
    /// `LONGSHOT_KOSMICKRISP`: `libvulkan_kosmickrisp.dylib` for a macOS arm64 game through the loader.
    pub kosmickrisp: Option<PathBuf>,
    /// `LONGSHOT_OPENXR`: the folder of Khronos' OpenXR loader to put beside the game
    /// ([`crate::OPENXR_LOADER_DLL`], [`crate::OPENXR_LOADER_SO`]: tools.lock's `openxr`); none, no loader beside it.
    pub openxr: Option<PathBuf>,
    /// `LONGSHOT_NGX_SDK`: NVIDIA's NGX SDK (DLSS).
    pub ngx_sdk: Option<PathBuf>,
    /// `LONGSHOT_SL_SDK`: NVIDIA Streamline's SDK, a developer's (DLSS Frame Generation through Streamline, Windows),
    /// else the tree's third_party/streamline for a Windows build with DLSS (packages::sl_sdk).
    pub sl_sdk: Option<PathBuf>,
    /// `LONGSHOT_FSR=1`: AMD FSR 4.
    pub fsr: bool,
    /// `LONGSHOT_TRACY=1`: a Tracy build (a developer's).
    pub tracy: bool,
    /// `LONGSHOT_TRACY_FIBERS=1`: the game's fibers told to Tracy.
    pub tracy_fibers: bool,
    /// `RX_RELEASE=1`: a release (no console window; shaders prepared before the title).
    pub release: bool,
    /// `RX_VK_PGO`: the renderer's profile.
    pub vk_pgo: Pgo,
    /// `RX_HOT_OPT`: the guest profile's hot units' level (O2).
    pub hot_level: Level,
    /// `RX_A64_RT_O2` (on unless off): the lift's runtime (`gen/rt/a64_rt.c`, `a64_fp.c`) at -O2.
    pub a64_rt_o2: bool,
    /// The lifted units' level (`LONGSHOT_IR_LEVEL`, O1).
    pub ir_level: Level,
    /// `RX_COLD_OPT`: the level of the units of the functions the guest profile saw never run (`lifted_cold_*`, O1).
    pub cold_level: Level,
    /// `RX_GAME_MODULE`: the game's link ([`GameLink`]).
    pub game_link: GameLink,
    /// `LONGSHOT_HOT_SPLIT` (on by default, `0` off: [`crate::hotsplit::on`]): the hot units compiled with LLVM's
    /// hot-cold splitting ([`crate::hotsplit`]; the lift reads the same switch and writes them for it).
    pub hot_split: bool,
    /// `RX_HOT_LTO` (on unless off): the hot units, and no others, compiled to ThinLTO bitcode and optimised together at
    /// the game's link (x86-64 Linux and llvm-mingw: plan.rs's `hot_lto_link`).
    pub hot_lto: bool,
    /// `LONGSHOT_MEM_GATE=0`: compilers start by the job count alone.
    pub mem_gate: bool,
    /// `LONGSHOT_OBJ_STORE`: one object store for every work folder; else the work folder's own.
    pub obj_store: Option<PathBuf>,
    /// `LONGSHOT_THIRD_PARTY_OBJECTS`: the prebuilt third-party set (`None`: the tools' own; `Some(None)`: off).
    pub third_party_objects: Option<Option<PathBuf>>,
    /// `LONGSHOT_JOBS`, as given (the driver's `--jobs` wins).
    pub jobs_env: Option<String>,
    /// `LONGSHOT_VERSION`: the release's name, else the tree's `VERSION` file or git's.
    pub version: Option<String>,
    /// The builder's stamp the game says in its channel's `hello` (`LONGSHOT_BUILD_STAMP` in `host/version.c`): set by
    /// the driver from the record's stamp, which the builder that starts the game compares it with. `None`: none.
    pub build_stamp: Option<String>,
}

/// An on/off switch, the game's rule (`gpu/vk/compat/longshot_env.h`): unset or off ([`build_core::switch`]) is off,
/// any other value on.
pub fn on(value: Option<&str>) -> bool {
    value.is_some_and(|v| build_core::switch(v) != Some(false))
}

fn path(value: Option<String>) -> Option<PathBuf> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Settings {
    /// The switches as the environment sets them.
    pub fn from_env() -> Settings {
        Settings::from_lookup(|name| std::env::var(name).ok())
    }

    /// The switches as `get` gives each variable (a test's table).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Settings {
        let windows = cfg!(windows) || get("RX_TARGET").is_some_and(|t| t.eq_ignore_ascii_case("windows"));
        // (macOS is built on macOS alone, for the builder's own architecture: plan.rs's cx16 and the LLVM build key on it)
        let macos = !windows && cfg!(target_os = "macos");
        let arch = if macos {
            if cfg!(target_arch = "aarch64") { "arm64".into() } else { "x86_64".into() }
        } else {
            "x86_64".into()
        };
        let home = get(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
        let emsdk = path(get("EMSDK")).unwrap_or_else(|| {
            if cfg!(windows) { PathBuf::from(r"C:\emsdk") } else { PathBuf::from(home).join("emsdk") }
        });
        let level = |name: &str, default: Level| get(name).and_then(|v| Level::parse(&v)).unwrap_or(default);
        let third_party_objects = match get("LONGSHOT_THIRD_PARTY_OBJECTS").map(|v| v.trim().to_string()) {
            None => None,
            Some(v) if v.is_empty() => None,
            Some(v) if !on(Some(&v)) => Some(None),
            Some(v) => Some(Some(PathBuf::from(v))),
        };
        Settings {
            windows,
            macos,
            arch,
            mingw: if windows { path(get("LONGSHOT_MINGW")) } else { None },
            llvm: path(get("LONGSHOT_LLVM")),
            emsdk,
            sysroot: path(get("LONGSHOT_SYSROOT")),
            march: get("RX_MARCH").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
            headers: path(get("LONGSHOT_HEADERS")),
            header_dirs: [
                path(get("LONGSHOT_VULKAN_HEADERS")),
                path(get("LONGSHOT_SPIRV_HEADERS")),
                path(get("LONGSHOT_VMA_HEADERS")),
            ],
            ffmpeg: path(get("LONGSHOT_FFMPEG")),
            shaderc: path(get("LONGSHOT_SHADERC")),
            cargo: path(get("LONGSHOT_CARGO")),
            rust_store_mb: get("LONGSHOT_RUST_STORE_MB").and_then(|v| v.trim().parse().ok()),
            // (a folder: the target's library in it, the name the game folder takes it by: build-compile lib.rs)
            sdl2: path(get("LONGSHOT_SDL2")).map(|p| {
                if p.is_dir() { p.join(if macos { "libSDL2-2.0.0.dylib" } else { "libSDL2-2.0.so.0" }) } else { p }
            }),
            sdl_dir: path(get("LONGSHOT_SDL_DIR")),
            sdl3: path(get("LONGSHOT_SDL3")),
            moltenvk: path(get("LONGSHOT_MOLTENVK")),
            vulkan_loader: path(get("LONGSHOT_VULKAN_LOADER")),
            kosmickrisp: path(get("LONGSHOT_KOSMICKRISP")),
            openxr: path(get("LONGSHOT_OPENXR")),
            ngx_sdk: path(get("LONGSHOT_NGX_SDK")),
            sl_sdk: path(get("LONGSHOT_SL_SDK")),
            fsr: get("LONGSHOT_FSR").as_deref() == Some("1"),
            tracy: get("LONGSHOT_TRACY").as_deref() == Some("1"),
            tracy_fibers: get("LONGSHOT_TRACY_FIBERS").as_deref() == Some("1"),
            release: get("RX_RELEASE").as_deref() == Some("1"),
            vk_pgo: Pgo::from(get("RX_VK_PGO")),
            hot_level: level("RX_HOT_OPT", Level::O2),
            // (on unless set off)
            a64_rt_o2: get("RX_A64_RT_O2").is_none_or(|v| build_core::switch(&v) != Some(false)),
            ir_level: level("LONGSHOT_IR_LEVEL", Level::O1),
            cold_level: level("RX_COLD_OPT", Level::O1),
            game_link: GameLink::parse(get("RX_GAME_MODULE").as_deref()),
            hot_split: crate::hotsplit::on(get("LONGSHOT_HOT_SPLIT").as_deref()),
            hot_lto: get("RX_HOT_LTO").is_none_or(|v| build_core::switch(&v) != Some(false)),
            mem_gate: get("LONGSHOT_MEM_GATE").as_deref() != Some("0"),
            obj_store: path(get("LONGSHOT_OBJ_STORE")).filter(|p| p.as_os_str() != "0"),
            third_party_objects,
            jobs_env: get("LONGSHOT_JOBS"),
            version: get("LONGSHOT_VERSION"),
            build_stamp: None,
        }
    }
}

/// A compile.
#[derive(Clone, Debug)]
pub struct Options {
    /// The builder's source tree: `host/`, `gpu/`, `third_party/`, `assets/`.
    pub root: PathBuf,
    /// The work folder: the Windows resources the driver writes (`longshot_game.res`), the toolchain's probes.
    pub work: PathBuf,
    /// The lift's output (docs/dev/reference/builder.md, "The gen/ folder"): `units.txt` and its units, `table.c`,
    /// `imports.c`, `locations.c`, `image.c`, `rt/`.
    pub gen_dir: PathBuf,
    /// The build's folder: the objects, the executable and the renderer's module, the compile's state.
    pub build_dir: PathBuf,
    /// What to make.
    pub mode: Mode,
    /// Compilers at once (`--jobs`); `None`: `LONGSHOT_JOBS`, else one per CPU thread but one.
    pub jobs: Option<usize>,
    /// The object store's folder: one the builder's updates leave alone (a per-user cache the driver chooses), else
    /// `LONGSHOT_OBJ_STORE`, else the work folder's `objects/`.
    pub store: Option<PathBuf>,
    /// The switches.
    pub settings: Settings,
    /// Where a lifted unit's text comes from when its file is not in gen/ (the lift keeps no texts by default):
    /// made as the compile needs it, and given to the compiler on its standard input.
    pub ir_text: Option<IrSource>,
    /// Told as soon as the renderer and the shader preparation's driver are linked, while the game's units still
    /// compile (their units go first): the driver starts the preparation then.
    pub early: Option<EarlyRenderer>,
    /// The build's memory gate, shared with what runs beside the compile (the shader preparation), so one
    /// `LONGSHOT_MEM_LIMIT_GB` holds them all; `None`: the compile's own, from the environment. Unused when the
    /// switches turn the gate off (`LONGSHOT_MEM_GATE=0`).
    pub gate: Option<std::sync::Arc<build_core::memory::Gate>>,
    /// The game's Rust the program carries, given only for a build of the tree it carries (build-driver's): linked
    /// instead of cargo's build when it is the game's platform's ([`crate::rust`]).
    pub carried_rust: Option<crate::rust::Carried>,
}

/// What is told the renderer is ready before the game is: its module and the preparation's driver (lib.rs
/// `link_prepare`).
pub trait RendererReady: Send + Sync {
    /// The renderer's module and the preparation's driver, both linked.
    fn ready(&self, module: &std::path::Path, driver: &std::path::Path);
}

/// A [`RendererReady`], shared.
#[derive(Clone)]
pub struct EarlyRenderer(pub std::sync::Arc<dyn RendererReady>);

impl std::fmt::Debug for EarlyRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EarlyRenderer")
    }
}

/// What makes a lifted unit's text on demand (the lift's `lift::whole::Texts`, through the driver).
pub trait IrText: Send + Sync {
    /// The text of the unit whose file would be `name` (`lifted_*.ll`).
    fn text(&self, name: &str) -> build_core::Result<String>;
}

/// An [`IrText`], shared.
#[derive(Clone)]
pub struct IrSource(pub std::sync::Arc<dyn IrText>);

impl std::fmt::Debug for IrSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IrSource")
    }
}

impl Options {
    /// A compile of the game in `work` (the lift's output in `<work>/gen`, the build in `<work>/build`), from the tree
    /// at `root`, with the environment's switches.
    pub fn new(root: impl Into<PathBuf>, work: impl Into<PathBuf>) -> Options {
        let settings = Settings::from_env();
        let mode = Mode::Game;
        let work: PathBuf = work.into();
        Options {
            root: root.into(),
            gen_dir: work.join("gen"),
            build_dir: work.join("build"),
            work,
            mode,
            jobs: None,
            store: None,
            settings,
            ir_text: None,
            early: None,
            gate: None,
            carried_rust: None,
        }
    }

    /// The object store's folder.
    pub fn store_dir(&self) -> PathBuf {
        self.store.clone().or_else(|| self.settings.obj_store.clone()).unwrap_or_else(|| self.work.join("objects"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn settings(vars: &[(&str, &str)]) -> Settings {
        let m: HashMap<String, String> = vars.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        Settings::from_lookup(|n| m.get(n).cloned())
    }

    #[test]
    fn the_switches_read_from_the_environment() {
        let s = settings(&[]);
        assert!(s.a64_rt_o2 && s.mem_gate);
        assert_eq!((s.hot_level, s.ir_level, s.cold_level), (Level::O2, Level::O1, Level::O1));
        let s = settings(&[
            ("RX_COLD_OPT", "O0"),
            ("RX_HOT_OPT", "O1"),
            ("RX_VK_PGO", "/p.profdata"),
            ("RX_A64_RT_O2", ""),
            ("LONGSHOT_IR_LEVEL", "-O2"),
            ("LONGSHOT_THIRD_PARTY_OBJECTS", "0"),
        ]);
        assert_eq!((s.hot_level, s.ir_level, s.cold_level), (Level::O1, Level::O2, Level::O0));
        assert_eq!(s.vk_pgo, Pgo::Use("/p.profdata".into()));
        assert!(!s.a64_rt_o2, "RX_A64_RT_O2 set but empty is off");
        assert_eq!(s.third_party_objects, Some(None));
        assert_eq!(settings(&[("RX_VK_PGO", "gen")]).vk_pgo, Pgo::Generate);
    }

    #[test]
    fn hot_lto_is_on_unless_its_value_is_off() {
        assert!(settings(&[]).hot_lto);
        for (value, on) in [("1", true), ("on", true), ("true", true), ("0", false), ("off", false), ("no", false)] {
            assert_eq!(settings(&[("RX_HOT_LTO", value)]).hot_lto, on, "{value:?}");
        }
        assert!(!settings(&[("RX_HOT_LTO", "false")]).hot_lto && !settings(&[("RX_HOT_LTO", "")]).hot_lto);
    }

    #[test]
    fn the_openxr_loader_s_folder_is_its_variable_s() {
        assert_eq!(settings(&[]).openxr, None);
        assert_eq!(
            settings(&[("LONGSHOT_OPENXR", "/t/openxr")]).openxr.as_deref(),
            Some(std::path::Path::new("/t/openxr"))
        );
    }

    #[test]
    fn the_game_module_switch_reads_its_three_links() {
        assert_eq!(settings(&[]).game_link, GameLink::Static);
        for off in ["", "0", "off"] {
            assert_eq!(settings(&[("RX_GAME_MODULE", off)]).game_link, GameLink::Static, "{off:?}");
        }
        assert_eq!(settings(&[("RX_GAME_MODULE", "1")]).game_link, GameLink::Module { libc_in_module: true });
        assert_eq!(
            settings(&[("RX_GAME_MODULE", " Runtime-Libc ")]).game_link,
            GameLink::Module { libc_in_module: false }
        );
    }
}
