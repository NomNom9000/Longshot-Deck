//! The game's settings and the renderer, #2434 (`MkwVkRenderer` version 71, `host/rx_backend.c`): the typed snapshot
//! the game hands over ([`apply`], `game/settings_abi.h`, [`crate::settings_abi`]) and what only the renderer knows,
//! its capabilities ([`capabilities`]) and its status ([`status`]), `game/settings_caps.h` mirrored here; and, from
//! version 74, the game's actions ([`action`]) and a mod's screen effects ([`effects`]), typed.
//!
//! With the feature `fake` the renderer is a stand-in: [`apply`] keeps the last snapshot ([`fake_applied`]), and the
//! capabilities and the status are a test's ([`fake_set`]).

use crate::settings_abi::LsSettings;

/// `LS_CAPS_LAYOUT`: moves on with any change of [`LsCapabilities`] or [`LsRendererStatus`].
pub const CAPS_LAYOUT: u32 = 30;
/// `LS_CAPS_SIZES`: the output sizes, at most.
pub const CAPS_SIZES: usize = 64;
/// `LS_CAPS_NAMES`: the monitors and the GPUs, at most.
pub const CAPS_NAMES: usize = 8;
/// `LS_CAPS_NAME_BYTES`: a name's bytes, its NUL included.
pub const CAPS_NAME_BYTES: usize = 128;
/// `LS_CAPS_ID_BYTES`: a device's id's bytes, its NUL included (`settings_abi::ID_BYTES`): a longer one is not listed.
pub const CAPS_ID_BYTES: usize = 512;
/// `LS_CAPS_LIST`: a longer list's entries, at most.
pub const CAPS_LIST: usize = 16;
/// `LS_CAPS_LANGS`: the languages, at most.
pub const CAPS_LANGS: usize = 32;
/// `LS_CAPS_WHY_BYTES`: a reason's text key, its NUL included.
pub const CAPS_WHY_BYTES: usize = 128;
/// `LS_CAPS_LOCKS`: the settings a lock reason is given for, at most.
pub const CAPS_LOCKS: usize = 12;
/// `LS_CAPS_KEY_BYTES`: a setting's key, its NUL included.
pub const CAPS_KEY_BYTES: usize = 32;

/// `LsLocked`: a setting the renderer cannot change here now, and why (a text key).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LsLocked {
    /// Its .ini key.
    pub key: [u8; CAPS_KEY_BYTES],
    /// Why, a text key the game translates.
    pub why: [u8; CAPS_WHY_BYTES],
}

impl Default for LsLocked {
    fn default() -> Self {
        Self { key: [0; CAPS_KEY_BYTES], why: [0; CAPS_WHY_BYTES] }
    }
}
/// `LS_STATUS_TEXT_BYTES`: a status line's text (a device's id or name), its NUL included.
pub const STATUS_TEXT_BYTES: usize = 256;
/// `LS_FX_WHY_BYTES`: an effect's reason's bytes, its NUL included.
pub const FX_WHY_BYTES: usize = 128;

/// The capabilities' bits, `LS_CAP_*`, by name: the names `api::settings::decl::CAPABILITIES` lists, in its order.
pub const CAP_NAMES: [&str; 25] = [
    "dlss",
    "fsr3",
    "fsr4",
    "xess",
    "dlssFg",
    "builtinFg",
    "fsr3Fg",
    "framegen",
    "hdr",
    "reflex",
    "antiLag",
    "intel",
    "presentQueue",
    "gyro",
    "nfc",
    "microphone",
    "laptop",
    "fsr4Lite",
    "dlss5",
    "dlss5Model",
    "simTurf",
    "sgsr2",
    "rayTracing",
    "vrs",
    "fsr4Fg",
];

/// `LsSize`: an output size.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LsSize {
    /// Its width.
    pub w: u16,
    /// Its height.
    pub h: u16,
    /// The picture it makes: the Aspect ratio's widening to the monitor's shape.
    pub picture_w: u16,
    /// Its height.
    pub picture_h: u16,
    /// 1: the monitor's own size, "(native)".
    pub native: u8,
    /// 1: the game's own reduced size, "(reduced)".
    pub reduced: u8,
    /// 1: the player's own, Custom output size's.
    pub custom: u8,
    /// (0)
    pub reserved: u8,
}

/// `LsRendererStatus.row_bits` (`LS_ROW_*`): the chosen audio output is not connected.
pub const ROW_OUTPUT_MISSING: u32 = 1 << 0;
/// The chosen fullscreen monitor is not connected.
pub const ROW_MONITOR_MISSING: u32 = 1 << 1;
/// The chosen microphone is not connected.
pub const ROW_MIC_MISSING: u32 = 1 << 2;
/// `HOS_AUDIO_DEVICE` chooses the audio output for this run.
pub const ROW_OUTPUT_FORCED: u32 = 1 << 3;
/// The window is the Output resolution's size: no Window scaling filter.
pub const ROW_FILTER_UNNEEDED: u32 = 1 << 4;
/// The heap and active DLSS mode make the model row's K draw as CNN (E).
pub const ROW_DLSS_SMALL_VRAM: u32 = 1 << 5;
/// Steam Deck / handheld APU: handheld frame-rate divisor hints apply.
pub const ROW_HANDHELD: u32 = 1 << 6;
/// Frame generation holds NVIDIA Reflex at On over the row's Off.
pub const ROW_REFLEX_FG: u32 = 1 << 7;
/// MFG Unlocker (a community mod, NVIDIA GPU only) is loaded beside the game's program while DLSS FG can run on an RTX 20
/// or 30: the Frame gen. multiplier's 2x and up are tagged experimental.
pub const ROW_MFG_UNLOCKER_FROM_2X: u32 = 1 << 8;
/// The same on an RTX 40, whose own DLSS FG makes 2x: its 3x and up are tagged experimental.
pub const ROW_MFG_UNLOCKER_FROM_3X: u32 = 1 << 9;
/// `Game's own` upscaler runs fallback upscaling on this GPU (`vk_shader.cpp`, `vk_draw.cpp`).
pub const ROW_GAME_UPSCALE_FALLBACK: u32 = 1 << 10;
/// `Game's own` upscaler runs software matrix multiplies on this GPU (`vk_coopmat.cpp`, `vk_shader.cpp`).
pub const ROW_GAME_UPSCALE_SOFTWARE: u32 = 1 << 11;
/// Adaptive or foveated attachment VRS is active now (`vk_main.cpp`, `settings/caps.cpp`).
pub const ROW_VRS_ATTACH_ACTIVE: u32 = 1 << 12;
/// Device booted with attachment VRS enabled, so VRS modes switch live (`vk_main.cpp`, `settings/caps.cpp`).
pub const ROW_VRS_BOOTED: u32 = 1 << 13;

/// `LsCapabilities` (`game/settings_caps.h`): what this PC can run.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsCapabilities {
    pub size: u32,
    pub layout: u32,
    pub generation: u64,
    pub has: u32,
    pub vendor: u32,
    pub vram_mb: u32,
    pub refresh_mhz: u32,
    pub framegen_most: u8,
    pub auto_tier: u8,
    pub auto_upscaler: u8,
    pub auto_resolution: u8,
    pub n_sizes: u16,
    pub n_monitors: u16,
    pub n_gpus: u16,
    pub low_spec: u8,
    pub auto_preset_off: u8,
    pub sizes: [LsSize; CAPS_SIZES],
    pub monitors: [[u8; CAPS_NAME_BYTES]; CAPS_NAMES],
    pub gpus: [[u8; CAPS_NAME_BYTES]; CAPS_NAMES],
    /// Selected Fixed frame generation maker's per-frame ceiling (DLSS FG or FSR 4 FG, `1` = 2x;
    /// `0` no maker cap; may differ from the maker producing frames during Auto or fallback).
    pub fg_maker_most: u8,
    /// `1`: `RX_VK_DLSS_FG=1` forced DLSS FG; `2`: `RX_VK_FSR4_FG=1` forced FSR 4 FG.
    pub framegen_by_fixed: u8,
    pub n_reshade_files: u16,
    pub n_outputs: u16,
    pub n_mics: u16,
    pub n_locked: u16,
    pub reserved4: u16,
    pub reshade_files: [[u8; CAPS_NAME_BYTES]; CAPS_LIST],
    pub outputs: [[u8; CAPS_NAME_BYTES]; CAPS_NAMES],
    pub mics: [[u8; CAPS_NAME_BYTES]; CAPS_NAMES],
    pub upscaler_why: [[u8; CAPS_WHY_BYTES]; 3],
    pub locked: [LsLocked; CAPS_LOCKS],
    pub n_aspects: u16,
    pub aspect_monitors: u16,
    pub n_menu_langs: u16,
    pub n_game_langs: u16,
    pub n_nfc_tags: u16,
    pub reserved5: [u16; 3],
    pub aspects: [[u8; CAPS_NAME_BYTES]; CAPS_LIST],
    pub menu_langs: [[u8; CAPS_NAME_BYTES]; CAPS_LANGS],
    pub game_langs: [[u8; CAPS_NAME_BYTES]; CAPS_LANGS],
    pub nfc_tags: [[u8; CAPS_NAME_BYTES]; CAPS_LIST],
    pub auto_fingerprint: u64,
    pub boot_output_w: u32,
    pub boot_output_h: u32,
    pub output_ids: [[u8; CAPS_ID_BYTES]; CAPS_NAMES],
    pub monitor_ids: [[u8; CAPS_ID_BYTES]; CAPS_NAMES],
    pub gpu_ids: [[u8; CAPS_ID_BYTES]; CAPS_NAMES],
}

impl Default for LsCapabilities {
    fn default() -> Self {
        Self {
            size: u32::try_from(std::mem::size_of::<Self>()).unwrap_or(u32::MAX),
            layout: CAPS_LAYOUT,
            generation: 0,
            has: 0,
            vendor: 0,
            vram_mb: 0,
            refresh_mhz: 0,
            framegen_most: 0,
            auto_tier: 0,
            auto_upscaler: 0,
            auto_resolution: 0,
            n_sizes: 0,
            n_monitors: 0,
            n_gpus: 0,
            low_spec: 0,
            auto_preset_off: 0,
            sizes: [LsSize::default(); CAPS_SIZES],
            monitors: [[0; CAPS_NAME_BYTES]; CAPS_NAMES],
            gpus: [[0; CAPS_NAME_BYTES]; CAPS_NAMES],
            fg_maker_most: 0,
            framegen_by_fixed: 0,
            n_reshade_files: 0,
            n_outputs: 0,
            n_mics: 0,
            n_locked: 0,
            reserved4: 0,
            reshade_files: [[0; CAPS_NAME_BYTES]; CAPS_LIST],
            outputs: [[0; CAPS_NAME_BYTES]; CAPS_NAMES],
            mics: [[0; CAPS_NAME_BYTES]; CAPS_NAMES],
            upscaler_why: [[0; CAPS_WHY_BYTES]; 3],
            locked: [LsLocked::default(); CAPS_LOCKS],
            n_aspects: 0,
            aspect_monitors: 0,
            n_menu_langs: 0,
            n_game_langs: 0,
            n_nfc_tags: 0,
            reserved5: [0; 3],
            aspects: [[0; CAPS_NAME_BYTES]; CAPS_LIST],
            menu_langs: [[0; CAPS_NAME_BYTES]; CAPS_LANGS],
            game_langs: [[0; CAPS_NAME_BYTES]; CAPS_LANGS],
            nfc_tags: [[0; CAPS_NAME_BYTES]; CAPS_LIST],
            auto_fingerprint: 0,
            boot_output_w: 0,
            boot_output_h: 0,
            output_ids: [[0; CAPS_ID_BYTES]; CAPS_NAMES],
            monitor_ids: [[0; CAPS_ID_BYTES]; CAPS_NAMES],
            gpu_ids: [[0; CAPS_ID_BYTES]; CAPS_NAMES],
        }
    }
}

impl LsCapabilities {
    /// Whether it has the capability of that name ([`CAP_NAMES`]); false for a name it does not know.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        CAP_NAMES.iter().position(|n| *n == name).is_some_and(|i| (self.has >> i) & 1 == 1)
    }

    /// The output sizes the renderer offers after the game's own, smallest first.
    #[must_use]
    pub fn sizes(&self) -> &[LsSize] {
        &self.sizes[..usize::from(self.n_sizes).min(CAPS_SIZES)]
    }

    /// The monitors' names.
    #[must_use]
    pub fn monitors(&self) -> Vec<String> {
        names(&self.monitors, self.n_monitors)
    }

    /// The ReShade user presets' files, in the User preset file's order.
    #[must_use]
    pub fn reshade_files(&self) -> Vec<String> {
        self.reshade_files.iter().take(usize::from(self.n_reshade_files).min(CAPS_LIST)).map(|b| c_text(b)).collect()
    }

    /// The audio output devices' names, after Default.
    #[must_use]
    pub fn outputs(&self) -> Vec<String> {
        names(&self.outputs, self.n_outputs)
    }

    /// The microphones' names, after Off and Default.
    #[must_use]
    pub fn mics(&self) -> Vec<String> {
        names(&self.mics, self.n_mics)
    }

    /// The Aspect ratio's value past its Game's 16:9, `(shape, the monitor's own)`: the shape of the monitor the host
    /// widened to, `"21:9"`, `""` where it is not known.
    #[must_use]
    pub fn aspects(&self) -> Vec<(String, bool)> {
        list(&self.aspects, self.n_aspects)
            .into_iter()
            .enumerate()
            .map(|(i, s)| (s, i < 16 && (self.aspect_monitors >> i) & 1 == 1))
            .collect()
    }

    /// The Menu language's languages by their own names, after its Auto.
    #[must_use]
    pub fn menu_langs(&self) -> Vec<String> {
        list(&self.menu_langs, self.n_menu_langs)
    }

    /// The Game language's languages.
    #[must_use]
    pub fn game_langs(&self) -> Vec<String> {
        list(&self.game_langs, self.n_game_langs)
    }

    /// The NFC folder's tags, in the NFC tag's order.
    #[must_use]
    pub fn nfc_tags(&self) -> Vec<String> {
        list(&self.nfc_tags, self.n_nfc_tags)
    }

    /// Why DLSS, FSR and XeSS are not offered here (`""` offered), each a text key.
    #[must_use]
    pub fn upscaler_why(&self) -> [String; 3] {
        self.upscaler_why.each_ref().map(|b| c_text(b))
    }

    /// The settings locked now, each `(key, why)`, why a text key.
    #[must_use]
    pub fn locked(&self) -> Vec<(String, String)> {
        self.locked
            .iter()
            .take(usize::from(self.n_locked).min(CAPS_LOCKS))
            .map(|l| (c_text(&l.key), c_text(&l.why)))
            .collect()
    }

    /// The GPUs' names, in the GPU device row's order.
    #[must_use]
    pub fn gpus(&self) -> Vec<String> {
        names(&self.gpus, self.n_gpus)
    }

    /// The audio output devices' ids, each beside its name in [`Self::outputs`].
    #[must_use]
    pub fn output_ids(&self) -> Vec<String> {
        names(&self.output_ids, self.n_outputs)
    }

    /// The monitors' ids, each beside its name in [`Self::monitors`].
    #[must_use]
    pub fn monitor_ids(&self) -> Vec<String> {
        names(&self.monitor_ids, self.n_monitors)
    }

    /// The graphics cards' ids (`vendor:device:index`), each beside its name in [`Self::gpus`].
    #[must_use]
    pub fn gpu_ids(&self) -> Vec<String> {
        names(&self.gpu_ids, self.n_gpus)
    }
}

/// The first `n` of the names, each up to its NUL, read as UTF-8 (a byte that is not: replaced).
/// The first `n` texts of a list of any length.
fn list<const N: usize>(texts: &[[u8; CAPS_NAME_BYTES]; N], n: u16) -> Vec<String> {
    texts.iter().take(usize::from(n).min(N)).map(|b| c_text(b)).collect()
}

fn names<const B: usize>(list: &[[u8; B]; CAPS_NAMES], n: u16) -> Vec<String> {
    list.iter()
        .take(usize::from(n).min(CAPS_NAMES))
        .map(|b| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            String::from_utf8_lossy(&b[..end]).into_owned()
        })
        .collect()
}

/// `LsRendererStatus` (`game/settings_caps.h`): what the renderer does now.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsRendererStatus {
    pub size: u32,
    pub layout: u32,
    pub upscaler: u8,
    pub memory_tier: u8,
    pub measured_tier: u8,
    pub render_thread: u8,
    pub hdr_native: u8,
    pub vibration: u8,
    pub menu_open: u8,
    pub input_held: u8,
    pub dynres: u8,
    pub native_zstd: u8,
    pub render_state: u8,
    pub dynres_scale: i32,
    pub jitter: [i32; 3],
    pub preview_seconds: i32,
    pub question: i32,
    pub mic_state: i32,
    pub mic_levels: [i32; 2],
    pub menu_lang: [u8; 16],
    pub close_asked: u8,
    pub pipeline_list: u8,
    pub auto_load: u8,
    pub auto_load_serial: u32,
    pub fg_maker: u8,
    pub fg_unavailable: u8,
    pub fg_skip: u8,
    pub fg_most: u8,
    pub dlss_why: u8,
    pub hdr_sdr_why: u8,
    pub nfc_scan: u8,
    pub gyro_calibration: u8,
    pub running_upscaler: u8,
    pub nfc_scan_name: [u8; STATUS_TEXT_BYTES],
    pub row_bits: u32,
    pub dlss_env_preset: u8,
    pub fg_bits: u8,
    pub fg_running: u8,
    pub fg_through: u8,
    pub picture_size: [u16; 2],
}

/// `LsRendererStatus.fg_bits`'s (`game/settings_caps.h` `LS_FG_*`).
pub const FG_STREAMLINE: u8 = 1 << 0;
/// The Frame generation rows want Streamline started or stopped, which takes a restart.
pub const FG_STREAMLINE_RESTART: u8 = 1 << 1;
/// The Upscaler alone keeps Streamline out: NGX makes DLSS FG's frames.
pub const FG_UPSCALER_KEEPS_OUT: u8 = 1 << 2;
/// Frame generation's change waits for a restart (the replay's queue's global priority follows it).
pub const FG_WAITS_RESTART: u8 = 1 << 3;
/// The DLSS FG through row alone takes a restart (its own, which `FG_STREAMLINE_RESTART` then leaves out).
pub const FG_THROUGH_RESTART: u8 = 1 << 4;
/// Frame generation's Auto runs DLSS FG at a fixed multiplier.
pub const FG_AUTO_DLSS: u8 = 1 << 5;
/// Auto is the renderer's own: DLSS FG's 2x is past the display at the game's frame rate cap.
pub const FG_AUTO_NO_FIT: u8 = 1 << 6;
/// Auto is the renderer's own: `RX_VK_FG_AUTO_DLSS=0`.
pub const FG_AUTO_SWITCH: u8 = 1 << 7;

/// A NUL-ended field's text.
#[must_use]
pub fn c_text(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

impl LsRendererStatus {
    /// The menu's language now, its BCP-47 code; `""` none.
    #[must_use]
    pub fn menu_lang(&self) -> String {
        c_text(&self.menu_lang)
    }
}

impl Default for LsRendererStatus {
    fn default() -> Self {
        Self {
            size: u32::try_from(std::mem::size_of::<Self>()).unwrap_or(u32::MAX),
            layout: CAPS_LAYOUT,
            upscaler: 0,
            memory_tier: 0,
            measured_tier: 0,
            render_thread: 0,
            hdr_native: 0,
            vibration: 0,
            menu_open: 0,
            input_held: 0,
            dynres: 0,
            native_zstd: 0,
            render_state: 0,
            dynres_scale: 0,
            jitter: [0; 3],
            preview_seconds: 0,
            question: 0,
            mic_state: 0,
            mic_levels: [0; 2],
            menu_lang: [0; 16],
            close_asked: 0,
            pipeline_list: 0,
            auto_load: 0,
            auto_load_serial: 0,
            fg_maker: 0,
            fg_unavailable: 0,
            fg_skip: 0,
            fg_most: 0,
            dlss_why: 0,
            hdr_sdr_why: 0,
            nfc_scan: 0,
            gyro_calibration: 0,
            running_upscaler: 0,
            nfc_scan_name: [0; STATUS_TEXT_BYTES],
            row_bits: 0,
            dlss_env_preset: 0,
            fg_bits: 0,
            fg_running: 0,
            fg_through: 0,
            picture_size: [0; 2],
        }
    }
}

/// The game's settings handed to the renderer: `now` as the game holds them, `at_start` as this run started with
/// them (a setting that applies at the next start is read from it). True: taken; false: no renderer, one before
/// version 71, or a snapshot of another layout.
pub fn apply(now: &'static LsSettings, at_start: &'static LsSettings) -> bool {
    #[cfg(not(feature = "fake"))]
    if let Some(part) = GAME_PART.get() {
        (part.applied)(now, at_start);
    }
    // SAFETY: both point at whole snapshots kept for the run (`'static`): the renderer keeps the pointers and reads
    // their fields per use.
    unsafe { crate::host::rx_settings_apply(now, at_start) == 1 }
}

/// What this PC can run; `None` with no renderer, or before the card is chosen.
#[must_use]
pub fn capabilities() -> Option<LsCapabilities> {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = LsCapabilities::default();
        // SAFETY: out is a whole LsCapabilities the renderer fills.
        let ok = unsafe { crate::ffi::rx_capabilities(&raw mut out) } == 1;
        (ok && out.layout == CAPS_LAYOUT).then(|| {
            if let Some(part) = GAME_PART.get() {
                (part.capabilities)(&mut out);
            }
            out
        })
    }
    #[cfg(feature = "fake")]
    {
        fake::CAPS_ASKED.with(|n| n.set(n.get() + 1));
        fake::lock(&fake::CAPS).clone()
    }
}

/// Whether the Insert menu is open or the mods' UI holds the game's input (`input_held`), from [`status`]; the fake
/// renderer's option 1 in the fake game.
#[must_use]
pub fn menu_open() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        with_status(|s| s.is_some_and(|s| s.input_held != 0))
    }
    #[cfg(feature = "fake")]
    {
        // (the fake game's menu opens by its option, whatever status a test gives)
        crate::fake::renderer_option(1).unwrap_or(0) != 0
    }
}

/// The game's settings as the host reads them now (the latest snapshot, `game_settings()`); `None` before the game's
/// first. The fake game's: the last one [`apply`] handed over.
#[must_use]
pub fn now() -> Option<&'static LsSettings> {
    // SAFETY: null or a published snapshot, which is never freed nor written in the run (settings_now.rs publish_host
    // fills it before its pointer's Release store, and game_settings loads that with Acquire): the reference reads
    // the whole snapshot the load found, as a copy of it would.
    unsafe { crate::host::game_settings().as_ref() }
}

/// What the renderer does now; `None` with no renderer.
#[must_use]
pub fn status() -> Option<LsRendererStatus> {
    #[cfg(not(feature = "fake"))]
    {
        with_status(|s| s.cloned())
    }
    #[cfg(feature = "fake")]
    {
        fake::lock(&fake::STATUS).clone()
    }
}

/// [`status`] lent to `f`, not copied: this thread's own, which only this thread writes.
#[cfg(not(feature = "fake"))]
fn with_status<R>(f: impl FnOnce(Option<&LsRendererStatus>) -> R) -> R {
    // (made by the renderer once a present on each thread, not at each read: a frame's readers (the settings host's
    // step, gfx.renderer(), the HDR mod) share one. What it says moves on at a present anyway: the HDR it presents,
    // the menu's state as the next frame shows it)
    thread_local! {
        static KEPT: std::cell::RefCell<Option<(i64, i64, Option<LsRendererStatus>)>> = const { std::cell::RefCell::new(None) };
    }
    // (the game's presents move on with every frame it shows, minimised or not (host/nvn_native.c counts the
    // game's present calls, not the window's); a status older than STATUS_KEPT_NS is asked again all the same, so
    // a game that stops presenting (a hang, a long load) never reads one frozen)
    const STATUS_KEPT_NS: i64 = 50_000_000;
    let present = crate::time::present_count();
    let now = crate::time::now_ns();
    let fresh =
        KEPT.with(|k| k.borrow().as_ref().is_some_and(|(at, made, _)| *at == present && now - *made < STATUS_KEPT_NS));
    if !fresh {
        // (made with the cell let go: the game's part runs the game's code)
        let expected_size = u32::try_from(std::mem::size_of::<LsRendererStatus>()).unwrap_or(0);
        let mut out = LsRendererStatus { size: expected_size, ..LsRendererStatus::default() };
        // SAFETY: out is a whole LsRendererStatus the renderer fills.
        let ok = unsafe { crate::ffi::rx_renderer_status(&raw mut out) } == 1;
        let s = (ok && out.layout == CAPS_LAYOUT && out.size == expected_size).then(|| {
            if let Some(part) = GAME_PART.get() {
                (part.status)(&mut out);
            }
            out
        });
        KEPT.with(|k| *k.borrow_mut() = Some((present, now, s)));
    }
    KEPT.with(|k| f(k.borrow().as_ref().and_then(|(_, _, s)| s.as_ref())))
}

/// `LsStartupView` (`game/settings_caps.h`): the start-up screen as the renderer has it now.
#[repr(C)]
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsStartupView {
    pub size: u32,
    pub layout: u32,
    pub on: u32,
    pub fraction: f32,
    pub fade: f32,
    pub serial: u32,
    pub version: [u8; 64],
    pub run_name: [u8; 96],
    pub step: [u8; 48],
    pub title: [u8; 128],
    pub pct: [u8; 16],
    pub left: [u8; 128],
    pub right: [u8; 128],
    pub hint: [u8; 256],
    pub menu_lang: [u8; 16],
}

const _: () = assert!(std::mem::size_of::<LsStartupView>() == 904);

impl Default for LsStartupView {
    fn default() -> Self {
        Self {
            size: u32::try_from(std::mem::size_of::<Self>()).unwrap_or(0),
            layout: CAPS_LAYOUT,
            on: 0,
            fraction: -1.0,
            fade: 0.0,
            serial: 0,
            version: [0; 64],
            run_name: [0; 96],
            step: [0; 48],
            title: [0; 128],
            pct: [0; 16],
            left: [0; 128],
            right: [0; 128],
            hint: [0; 256],
            menu_lang: [0; 16],
        }
    }
}

/// The start-up screen as the renderer has it now; `None` with no renderer (or one before version 78). The fake
/// host's: the last [`fake_startup`] set.
#[must_use]
pub fn startup_view() -> Option<LsStartupView> {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = LsStartupView::default();
        // SAFETY: out is a whole LsStartupView the renderer fills.
        let ok = unsafe { crate::ffi::rx_startup_view(&raw mut out) } == 1;
        (ok && out.layout == CAPS_LAYOUT).then_some(out)
    }
    #[cfg(feature = "fake")]
    {
        fake::lock(&fake::STARTUP).clone()
    }
}

/// The fake host's start-up screen (the tests').
#[cfg(feature = "fake")]
pub fn fake_startup(v: Option<LsStartupView>) {
    *fake::lock(&fake::STARTUP) = v;
}

/// `LsPipelineList` (`game/settings_caps.h`): Save my pipeline list's facts, as the renderer gives them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LsPipelineList {
    /// `sizeof(LsPipelineList)`.
    pub size: u32,
    /// [`CAPS_LAYOUT`].
    pub layout: u32,
    /// `longshot_pipeline_states.bin`, written out.
    pub path: [u8; 1024],
    /// The renderer's version.
    pub version: [u8; 64],
    /// The GPU and its driver.
    pub device: [u8; 320],
    /// The upscaler that runs.
    pub upscaler: i32,
    /// The Render resolution's value.
    pub resolution: i32,
    /// The 3D's size at it, 0 x 0 dynamic.
    pub render: [u32; 2],
    /// The picture's size.
    pub output: [u32; 2],
    /// 0 off, 1 Auto, else Fixed.
    pub framegen: i32,
    /// 0 off, 1 Expanded, 2 Native.
    pub hdr: i32,
}

impl Default for LsPipelineList {
    fn default() -> Self {
        // SAFETY: integers and byte arrays: all zeros is a value of each.
        unsafe { std::mem::zeroed() }
    }
}

/// Save my pipeline list's facts, the list written out first; `None` with no renderer that gives them.
#[must_use]
pub fn pipeline_list() -> Option<LsPipelineList> {
    let mut out = LsPipelineList::default();
    // SAFETY: out is a whole LsPipelineList the renderer fills.
    let ok = unsafe { crate::host::rx_pipeline_list(&raw mut out) } == 1;
    (ok && out.layout == CAPS_LAYOUT).then_some(out)
}

/// `text` put on the system's clipboard by the window's thread.
pub fn clipboard_put(text: &str) {
    // SAFETY: len bytes that live for the call; the host copies them.
    unsafe { crate::host::rx_clipboard_put(text.as_ptr().cast(), text.len()) }
}

/// `LS_STATS_*` (`game/settings_caps.h`): how much [`frame_stats`] measures, each level holding the ones before it.
pub const STATS_FPS: i32 = 1;
/// And the frame time.
pub const STATS_FRAME_TIME: i32 = 2;
/// And the graph's columns.
pub const STATS_GRAPH: i32 = 3;
/// And the frame's parts, the GPU's time, the shaders built and the draws left out.
pub const STATS_BREAKDOWN: i32 = 4;
/// And the renderer's counters.
pub const STATS_DEV: i32 = 5;
/// A bit over the levels: and the render lines.
pub const STATS_RENDER: i32 = 16;
/// `LS_STATS_PARTS`.
pub const STATS_PARTS: usize = 7;
/// `LS_STATS_RT_PARTS`.
pub const STATS_RT_PARTS: usize = 3;
/// `LS_STATS_DEV_LINES`.
pub const STATS_DEV_LINES: usize = 11;
/// `LS_STATS_COLUMNS`.
pub const STATS_COLUMNS: usize = 64;

/// `LsStatsColumn` (`game/settings_caps.h`): one column of the 4 s graph, its slowest frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsStatsColumn {
    pub at_ns: i64,
    pub ms: f32,
    pub part: [f32; STATS_PARTS],
    pub rt: [f32; STATS_RT_PARTS],
    pub marked: u32,
}

const _: () = assert!(std::mem::size_of::<LsStatsColumn>() == 56);

/// `LsFrameStats` (`game/settings_caps.h`): the frame statistics a mod reads (longshot/stats).
#[repr(C)]
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsFrameStats {
    pub size: u32,
    pub layout: u32,
    pub detail: u32,
    pub frames: u32,
    pub framegen: u32,
    pub render_thread: u32,
    pub vram_over: u32,
    pub shaders_built: i32,
    pub draws_left_out: i32,
    pub framegen_with: u32,
    pub fps: f64,
    pub game_fps: f64,
    pub target_ms: f64,
    pub frame_ms: f64,
    pub low_fps: f64,
    pub gpu_ms: f64,
    pub part: [f64; STATS_PARTS],
    pub rt: [f64; STATS_RT_PARTS],
    pub scroll: f64,
    pub columns: [LsStatsColumn; STATS_COLUMNS],
    pub framegen_by: [u8; 32],
    pub dev: [[u8; 32]; STATS_DEV_LINES],
    pub version: [u8; 64],
    pub cpu: [u8; 96],
    pub gpu: [u8; 96],
    pub driver: [u8; 96],
    pub render: [[u8; 128]; 2],
    pub nr: [[u8; 32]; 2],
    pub slot_ns: i64,
}

const _: () = assert!(std::mem::size_of::<LsFrameStats>() == 4824);

impl Default for LsFrameStats {
    fn default() -> Self {
        Self {
            size: u32::try_from(std::mem::size_of::<Self>()).unwrap_or(0),
            layout: CAPS_LAYOUT,
            detail: 0,
            frames: 0,
            framegen: 0,
            render_thread: 0,
            vram_over: 0,
            shaders_built: 0,
            draws_left_out: 0,
            framegen_with: 0,
            fps: 0.0,
            game_fps: 0.0,
            target_ms: 0.0,
            frame_ms: 0.0,
            low_fps: 0.0,
            gpu_ms: 0.0,
            part: [0.0; STATS_PARTS],
            rt: [0.0; STATS_RT_PARTS],
            scroll: 0.0,
            columns: [LsStatsColumn::default(); STATS_COLUMNS],
            framegen_by: [0; 32],
            dev: [[0; 32]; STATS_DEV_LINES],
            version: [0; 64],
            cpu: [0; 96],
            gpu: [0; 96],
            driver: [0; 96],
            render: [[0; 128]; 2],
            nr: [[0; 32]; 2],
            slot_ns: 0,
        }
    }
}

/// `text` into a fixed field, cut at a whole character to leave its NUL (the fake's and the tests').
pub fn put_text(field: &mut [u8], text: &str) {
    field.fill(0);
    let mut n = text.len().min(field.len().saturating_sub(1));
    while n > 0 && !text.is_char_boundary(n) {
        n -= 1;
    }
    field[..n].copy_from_slice(&text.as_bytes()[..n]);
}

/// The frame statistics now, measured from this read on at `detail` (`STATS_*`, [`STATS_RENDER`]'s bit too); `None`
/// with no renderer (or one before version 79), and while the start-up screen shows. The fake host's: the last
/// [`fake_stats`] set, and the detail asked (more than 0) is kept ([`fake_stats_asked`]).
#[must_use]
pub fn frame_stats(detail: i32) -> Option<LsFrameStats> {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = LsFrameStats::default();
        // SAFETY: out is a whole LsFrameStats the renderer fills.
        let ok = unsafe { crate::ffi::rx_frame_stats(&raw mut out, detail) } == 1;
        (ok && out.layout == CAPS_LAYOUT).then_some(out)
    }
    #[cfg(feature = "fake")]
    {
        if detail > 0 {
            *fake::lock(&fake::STATS_ASKED) = detail;
        }
        fake::lock(&fake::STATS).clone()
    }
}

/// `LS_STATS_SAMPLES`: the most frames one [`frame_samples`] read gives.
pub const STATS_SAMPLES: usize = 4096;

/// The renderer's frames presented after `since_ns` (the host's clock), oldest first, the last 4 s at most (each an
/// [`LsStatsColumn`]: its present on the host's clock, its time, its parts when measured), [`STATS_SAMPLES`] at most
/// (the newest). Empty with no renderer (or one before version 87). The fake host's: the last [`fake_samples`] set.
#[must_use]
pub fn frame_samples(since_ns: i64) -> Vec<LsStatsColumn> {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = vec![LsStatsColumn::default(); STATS_SAMPLES];
        // SAFETY: out holds STATS_SAMPLES columns, the most the renderer writes.
        let n = unsafe { crate::ffi::rx_frame_samples(out.as_mut_ptr(), STATS_SAMPLES as i32, since_ns) };
        out.truncate(usize::try_from(n).unwrap_or(0).min(STATS_SAMPLES));
        out
    }
    #[cfg(feature = "fake")]
    {
        let all = fake::lock(&fake::SAMPLES);
        let mut v: Vec<LsStatsColumn> = all.iter().filter(|s| s.at_ns > since_ns).copied().collect();
        let over = v.len().saturating_sub(STATS_SAMPLES);
        v.drain(..over);
        v
    }
}

/// The fake host's raw frames (the tests'), oldest first.
#[cfg(feature = "fake")]
pub fn fake_samples(v: Vec<LsStatsColumn>) {
    *fake::lock(&fake::SAMPLES) = v;
}

/// The fake host's frame statistics (the tests').
#[cfg(feature = "fake")]
pub fn fake_stats(v: Option<LsFrameStats>) {
    *fake::lock(&fake::STATS) = v;
}

/// (the stand-in renderer) The detail the last [`frame_stats`] asked for, 0 none.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_stats_asked() -> i32 {
    *fake::lock(&fake::STATS_ASKED)
}

/// (the stand-in renderer) Forget the detail asked.
#[cfg(feature = "fake")]
pub fn fake_stats_forget() {
    *fake::lock(&fake::STATS_ASKED) = 0;
}

/// What the game asks the renderer to do (`LS_ACTION_*`, `game/settings_caps.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    /// A button of the renderer's, by its key.
    Press(&'a str),
    /// The menu's question answered: 0 the one Back gives, 1 yes.
    Answer(i32),
    /// A mod's screen effect's player switch: the mod's id, the effect's index among the mod's, on.
    Effect {
        /// The mod's id.
        mod_id: &'a str,
        /// The effect's index.
        index: i32,
        /// The player's switch.
        on: bool,
    },
    /// A mod's debug page opened in play (the menu closes).
    Debug(&'a str),
    /// The page the menu shows now, by its id (a tab's, or the page a link opened): the microphone test runs while it
    /// is Audio.
    Page(&'a str),
    /// Closing the menu asks the game first (`close_asked`), or not.
    HoldClose(bool),
    /// The menu closed, as the player closes it.
    Close,
    /// The pipeline cache saved now, whole.
    SaveCache,
    /// The menu opened, as its key opens it.
    Open,
}

/// `LsRendererAction` (`game/settings_caps.h`).
#[repr(C)]
#[derive(Debug)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsRendererAction {
    pub size: u32,
    pub layout: u32,
    pub kind: u32,
    pub value: i32,
    pub on: i32,
    pub reserved: i32,
    pub key: *const std::ffi::c_char,
}

/// `LsEffectStatus` (`game/settings_caps.h`): one of a mod's screen effects as the renderer runs it.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(missing_docs, reason = "each field is game/settings_caps.h's, which says what it holds")]
pub struct LsEffectStatus {
    pub point: u8,
    pub on: u8,
    pub player_on: u8,
    pub state: u8,
    pub gpu_us: u32,
    pub why: [u8; FX_WHY_BYTES],
}

impl Default for LsEffectStatus {
    fn default() -> Self {
        Self { point: 0, on: 0, player_on: 0, state: 0, gpu_us: 0, why: [0; FX_WHY_BYTES] }
    }
}

impl LsEffectStatus {
    /// Why it is stopped or not drawn, `""` none.
    #[must_use]
    pub fn why(&self) -> String {
        let end = self.why.iter().position(|&b| b == 0).unwrap_or(self.why.len());
        String::from_utf8_lossy(&self.why[..end]).into_owned()
    }
}

/// The game's part of what the renderer's link says and does (`api::services::devices`): the capabilities' device
/// lists and the status's device facts, which the game fills, and the actions it takes itself (its devices' buttons,
/// Restart and Quit), which never reach the renderer.
#[derive(Clone, Copy)]
pub struct GamePart {
    /// A snapshot handed to the renderer, with the run's start's ([`apply`]).
    pub applied: fn(&LsSettings, &LsSettings),
    /// The device lists put into the renderer's capabilities.
    pub capabilities: fn(&mut LsCapabilities),
    /// The device facts put into the renderer's status.
    pub status: fn(&mut LsRendererStatus),
    /// An action looked at first: `Some` is its answer, the game's own.
    pub action: fn(&Action<'_>) -> Option<i32>,
}

#[cfg(not(feature = "fake"))]
static GAME_PART: std::sync::OnceLock<GamePart> = std::sync::OnceLock::new();

/// The game's part, set once at the start (the stand-in renderer says what a test gives it, and takes none).
pub fn set_game_part(part: GamePart) {
    #[cfg(not(feature = "fake"))]
    {
        let _ = GAME_PART.set(part);
    }
    #[cfg(feature = "fake")]
    {
        let _ = part;
    }
}

/// The answer to an [`Action`], the game's own first ([`GamePart`]), else the renderer's: 1 done, 0 no such button,
/// mod or question, -2 refused (also a key with a NUL in it); 0 with no renderer or one before version 74.
#[must_use]
pub fn action(a: Action<'_>) -> i32 {
    #[cfg(not(feature = "fake"))]
    if let Some(answer) = GAME_PART.get().and_then(|p| (p.action)(&a)) {
        return answer;
    }
    let (kind, key, value, on) = match a {
        Action::Press(k) => (1, k, 0, false),
        Action::Answer(v) => (2, "", v, false),
        Action::Effect { mod_id, index, on } => (3, mod_id, index, on),
        Action::Debug(k) => (4, k, 0, false),
        Action::HoldClose(on) => (5, "", i32::from(on), false),
        Action::Close => (6, "", 0, false),
        Action::SaveCache => (7, "", 0, false),
        Action::Page(k) => (8, k, 0, false),
        Action::Open => (9, "", 0, false),
    };
    let Ok(key) = std::ffi::CString::new(key) else { return -2 };
    let raw = LsRendererAction {
        size: u32::try_from(std::mem::size_of::<LsRendererAction>()).unwrap_or(u32::MAX),
        layout: CAPS_LAYOUT,
        kind,
        value,
        on: i32::from(on),
        reserved: 0,
        key: key.as_ptr(),
    };
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: raw and its key live for the call; the renderer reads them during it alone.
        unsafe { crate::ffi::rx_renderer_action(&raw const raw) }
    }
    #[cfg(feature = "fake")]
    {
        let _ = raw;
        if let Action::Effect { mod_id, index, on } = a {
            // (the renderer keeps the player's switch of the mod's `index`th effect; it runs while both switches are on)
            let mut list = fake::lock(&fake::EFFECTS);
            let at = usize::try_from(index).ok();
            if let Some((_, e)) = list.iter_mut().filter(|(m, _)| m == mod_id).nth(at.unwrap_or(usize::MAX)) {
                e.player_on = u8::from(on);
                e.state = if e.on != 0 && on { 1 } else { 0 };
            }
        }
        fake::lock(&fake::ACTIONS).push(format!("{a:?}"));
        1
    }
}

/// A mod's screen effects as the renderer runs them, in the order they run; none with no renderer.
#[must_use]
pub fn effects(mod_id: &str) -> Vec<LsEffectStatus> {
    #[cfg(not(feature = "fake"))]
    {
        let Ok(id) = std::ffi::CString::new(mod_id) else { return Vec::new() };
        // SAFETY: a count alone (no out).
        let n = unsafe { crate::ffi::rx_renderer_effects(id.as_ptr(), std::ptr::null_mut(), 0) };
        let Ok(n) = usize::try_from(n) else { return Vec::new() };
        let mut out = vec![LsEffectStatus::default(); n];
        let cap = i32::try_from(n).unwrap_or(i32::MAX);
        // SAFETY: out holds cap whole entries the renderer fills.
        let got = unsafe { crate::ffi::rx_renderer_effects(id.as_ptr(), out.as_mut_ptr(), cap) };
        out.truncate(usize::try_from(got).unwrap_or(0).min(n));
        out
    }
    #[cfg(feature = "fake")]
    {
        fake::lock(&fake::EFFECTS).iter().filter(|(m, _)| m == mod_id).map(|(_, e)| e.clone()).collect()
    }
}

/// The Output resolution's live preview (`LS_PREVIEW_*`, MkwVkRenderer.output_preview, version 76), which the game
/// drives: asked for, its seconds, kept or put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    /// Asked for, of a width and height: 1 taken, 0 not.
    Request(u32, u32),
    /// -1 waiting, positive the seconds left, -2 ended, 0 none or refused before it showed.
    Seconds,
    /// Kept: 1 taken, 0 too late.
    Keep,
    /// Put back.
    Revert,
}

/// The renderer's answer to a [`Preview`] op; 0 with no renderer (none taken, none under way).
#[must_use]
pub fn preview(op: Preview) -> i32 {
    let (code, w, h) = match op {
        Preview::Request(w, h) => (1, w, h),
        Preview::Seconds => (2, 0, 0),
        Preview::Keep => (3, 0, 0),
        Preview::Revert => (4, 0, 0),
    };
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: plain numbers.
        unsafe { crate::ffi::rx_output_preview(code, w, h) }
    }
    #[cfg(feature = "fake")]
    {
        let _ = (code, w, h);
        let mut f = fake::lock(&fake::PREVIEW);
        f.ops.push(op);
        match op {
            Preview::Request(..) => i32::from(f.take),
            Preview::Seconds => f.seconds,
            Preview::Keep => i32::from(f.keep),
            Preview::Revert => 1,
        }
    }
}

/// (the stand-in renderer) What [`preview`] answers: a request taken, the seconds, a keep taken.
#[cfg(feature = "fake")]
pub fn fake_set_preview(take: bool, seconds: i32, keep: bool) {
    let mut f = fake::lock(&fake::PREVIEW);
    (f.take, f.seconds, f.keep) = (take, seconds, keep);
}

/// (the stand-in renderer) The preview ops [`preview`] was handed, taken.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_take_preview_ops() -> Vec<Preview> {
    std::mem::take(&mut fake::lock(&fake::PREVIEW).ops)
}

/// (the stand-in renderer) The effects [`effects`] gives, by mod id, in order.
#[cfg(feature = "fake")]
pub fn fake_set_effects(effects: Vec<(String, LsEffectStatus)>) {
    *fake::lock(&fake::EFFECTS) = effects;
}

/// (the stand-in renderer) The actions [`action`] was handed, as `{:?}` of each, taken.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_take_actions() -> Vec<String> {
    std::mem::take(&mut *fake::lock(&fake::ACTIONS))
}

/// (the stand-in renderer: a test sets what it reports) The capabilities and the status [`capabilities`] and
/// [`status`] give.
#[cfg(feature = "fake")]
pub fn fake_set(caps: Option<LsCapabilities>, status: Option<LsRendererStatus>) {
    *fake::lock(&fake::CAPS) = caps;
    *fake::lock(&fake::STATUS) = status;
}

/// (the stand-in renderer) Calls to [`capabilities`] on this thread since [`fake_capabilities_reset_asked`].
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_capabilities_asked() -> u64 {
    fake::CAPS_ASKED.with(std::cell::Cell::get)
}

/// (the stand-in renderer) Reset [`fake_capabilities_asked`] to zero.
#[cfg(feature = "fake")]
pub fn fake_capabilities_reset_asked() {
    fake::CAPS_ASKED.with(|n| n.set(0));
}

/// (the stand-in renderer) The last snapshot [`apply`] handed over.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_applied() -> Option<LsSettings> {
    fake::lock(&fake::APPLIED).cloned()
}

#[cfg(feature = "fake")]
pub(crate) mod fake {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use super::{
        LsCapabilities, LsEffectStatus, LsFrameStats, LsRendererStatus, LsSettings, LsStartupView, LsStatsColumn,
    };

    pub(crate) static APPLIED: Mutex<Option<&'static LsSettings>> = Mutex::new(None);
    pub(super) static CAPS: Mutex<Option<LsCapabilities>> = Mutex::new(None);
    thread_local! {
        pub(super) static CAPS_ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    pub(super) static STATUS: Mutex<Option<LsRendererStatus>> = Mutex::new(None);
    pub(super) static STARTUP: Mutex<Option<LsStartupView>> = Mutex::new(None);
    pub(super) static STATS: Mutex<Option<LsFrameStats>> = Mutex::new(None);
    pub(super) static STATS_ASKED: Mutex<i32> = Mutex::new(0);
    pub(super) static SAMPLES: Mutex<Vec<LsStatsColumn>> = Mutex::new(Vec::new());
    pub(super) static EFFECTS: Mutex<Vec<(String, LsEffectStatus)>> = Mutex::new(Vec::new());
    pub(super) static ACTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    pub(super) static PREVIEW: Mutex<FakePreview> =
        Mutex::new(FakePreview { take: false, seconds: 0, keep: false, ops: Vec::new() });

    /// The stand-in preview's answers and the ops it was handed.
    pub(super) struct FakePreview {
        pub take: bool,
        pub seconds: i32,
        pub keep: bool,
        pub ops: Vec<super::Preview>,
    }

    pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPS_H: &str = include_str!("../../../settings_caps.h");

    #[test]
    fn the_settings_layout_is_the_hash_of_the_headers_text() {
        // (the C side computes LS_SETTINGS_LAYOUT from LS_SETTINGS_LAYOUT_TEXT: the same lines, the same FNV-1a)
        let h = include_str!("../../../settings_abi.h");
        let text: String = h
            .lines()
            .skip_while(|l| !l.starts_with("#define LS_SETTINGS_LAYOUT_TEXT"))
            .skip(1)
            .take_while(|l| !l.contains("(end)"))
            .map(|l| l.trim().trim_end_matches(" \\").trim_matches('"').replace("\\n", "\n"))
            .collect();
        assert_eq!(text, crate::settings_abi::LAYOUT_TEXT);
        let fnv = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |a, b| (a ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        assert_eq!(crate::settings_abi::LAYOUT, fnv);
    }

    /// The struct's fields in `settings_caps.h`, in order, as `(type, name)`.
    fn c_fields(name: &str) -> Vec<(String, String)> {
        let start = CAPS_H.find(&format!("typedef struct {name} {{")).unwrap();
        let end = start + CAPS_H[start..].find(&format!("}} {name};")).unwrap();
        // the body, its comments dropped (one may run over several lines)
        let mut body = String::new();
        let mut rest = &CAPS_H[start..end];
        while let Some(open) = rest.find("/*") {
            body += &rest[..open];
            let close = rest[open..].find("*/").expect("a comment is closed");
            rest = &rest[open + close + 2..];
        }
        body += rest;
        let mut out = Vec::new();
        for line in body.lines().skip(1) {
            let code = line.trim().trim_end_matches(';');
            let Some((ty, names)) = code.split_once(' ') else { continue };
            for n in names.split(',') {
                // (a pointer's name: its last word, its star dropped: "const char *key")
                let n = n.trim().rsplit(' ').next().unwrap_or("").trim_start_matches('*');
                let n = n.split('[').next().unwrap_or(n);
                out.push((ty.to_owned(), n.to_owned()));
            }
        }
        out
    }

    #[test]
    fn the_mirrors_are_the_headers_structs() {
        let names = |v: Vec<(String, String)>| v.into_iter().map(|(_, n)| n).collect::<Vec<_>>();
        assert_eq!(
            names(c_fields("LsCapabilities")),
            [
                "size",
                "layout",
                "generation",
                "has",
                "vendor",
                "vram_mb",
                "refresh_mhz",
                "framegen_most",
                "auto_tier",
                "auto_upscaler",
                "auto_resolution",
                "n_sizes",
                "n_monitors",
                "n_gpus",
                "low_spec",
                "auto_preset_off",
                "sizes",
                "monitors",
                "gpus",
                "fg_maker_most",
                "framegen_by_fixed",
                "n_reshade_files",
                "n_outputs",
                "n_mics",
                "n_locked",
                "reserved4",
                "reshade_files",
                "outputs",
                "mics",
                "upscaler_why",
                "locked",
                "n_aspects",
                "aspect_monitors",
                "n_menu_langs",
                "n_game_langs",
                "n_nfc_tags",
                "reserved5",
                "aspects",
                "menu_langs",
                "game_langs",
                "nfc_tags",
                "auto_fingerprint",
                "boot_output_w",
                "boot_output_h",
                "output_ids",
                "monitor_ids",
                "gpu_ids"
            ]
        );
        assert_eq!(
            names(c_fields("LsRendererStatus")),
            [
                "size",
                "layout",
                "upscaler",
                "memory_tier",
                "measured_tier",
                "render_thread",
                "hdr_native",
                "vibration",
                "menu_open",
                "input_held",
                "dynres",
                "native_zstd",
                "render_state",
                "dynres_scale",
                "jitter",
                "preview_seconds",
                "question",
                "mic_state",
                "mic_levels",
                "menu_lang",
                "close_asked",
                "pipeline_list",
                "auto_load",
                "auto_load_serial",
                "fg_maker",
                "fg_unavailable",
                "fg_skip",
                "fg_most",
                "dlss_why",
                "hdr_sdr_why",
                "nfc_scan",
                "gyro_calibration",
                "running_upscaler",
                "nfc_scan_name",
                "row_bits",
                "dlss_env_preset",
                "fg_bits",
                "fg_running",
                "fg_through",
                "picture_size"
            ]
        );
        assert_eq!(std::mem::size_of::<LsSize>(), 12);
        assert_eq!(
            std::mem::size_of::<LsCapabilities>(),
            44 + 12 * CAPS_SIZES
                + 2 * CAPS_NAMES * CAPS_NAME_BYTES
                + 12
                + (CAPS_LIST + 2 * CAPS_NAMES) * CAPS_NAME_BYTES
                + 3 * CAPS_WHY_BYTES
                + CAPS_LOCKS * (CAPS_KEY_BYTES + CAPS_WHY_BYTES)
                + 16
                + (2 * CAPS_LIST + 2 * CAPS_LANGS) * CAPS_NAME_BYTES
                + 16
                + 3 * CAPS_NAMES * CAPS_ID_BYTES,
            "no padding: a multiple of 8"
        );
        assert_eq!(std::mem::size_of::<LsRendererStatus>(), 100 + STATUS_TEXT_BYTES + 4);
        assert!(CAPS_H.contains(&format!("#define LS_STATUS_TEXT_BYTES {STATUS_TEXT_BYTES} ")));
        assert_eq!(names(c_fields("LsRendererAction")), ["size", "layout", "kind", "value", "on", "reserved", "key"]);
        assert_eq!(names(c_fields("LsEffectStatus")), ["point", "on", "player_on", "state", "gpu_us", "why"]);
        assert_eq!(
            names(c_fields("LsStartupView")),
            [
                "size",
                "layout",
                "on",
                "fraction",
                "fade",
                "serial",
                "version",
                "run_name",
                "step",
                "title",
                "pct",
                "left",
                "right",
                "hint",
                "menu_lang"
            ]
        );
        assert_eq!(names(c_fields("LsStatsColumn")), ["at_ns", "ms", "part", "rt", "marked"]);
        assert_eq!(
            names(c_fields("LsFrameStats")),
            [
                "size",
                "layout",
                "detail",
                "frames",
                "framegen",
                "render_thread",
                "vram_over",
                "shaders_built",
                "draws_left_out",
                "framegen_with",
                "fps",
                "game_fps",
                "target_ms",
                "frame_ms",
                "low_fps",
                "gpu_ms",
                "part",
                "rt",
                "scroll",
                "columns",
                "framegen_by",
                "dev",
                "version",
                "cpu",
                "gpu",
                "driver",
                "render",
                "nr",
                "slot_ns"
            ]
        );
        // and the sizes the header's own asserts hold it to
        for (name, size) in [
            ("LsSize", std::mem::size_of::<LsSize>()),
            ("LsCapabilities", std::mem::size_of::<LsCapabilities>()),
            ("LsRendererStatus", std::mem::size_of::<LsRendererStatus>()),
            ("LsEffectStatus", std::mem::size_of::<LsEffectStatus>()),
            ("LsStartupView", std::mem::size_of::<LsStartupView>()),
            ("LsStatsColumn", std::mem::size_of::<LsStatsColumn>()),
            ("LsFrameStats", std::mem::size_of::<LsFrameStats>()),
        ] {
            assert!(CAPS_H.contains(&format!("sizeof({name}) == {size},")), "{name}: settings_caps.h asserts {size}");
        }
        for (name, bit) in [
            ("LS_ROW_OUTPUT_MISSING", ROW_OUTPUT_MISSING),
            ("LS_ROW_MONITOR_MISSING", ROW_MONITOR_MISSING),
            ("LS_ROW_MIC_MISSING", ROW_MIC_MISSING),
            ("LS_ROW_OUTPUT_FORCED", ROW_OUTPUT_FORCED),
            ("LS_ROW_FILTER_UNNEEDED", ROW_FILTER_UNNEEDED),
            ("LS_ROW_DLSS_SMALL_VRAM", ROW_DLSS_SMALL_VRAM),
            ("LS_ROW_HANDHELD", ROW_HANDHELD),
            ("LS_ROW_REFLEX_FG", ROW_REFLEX_FG),
            ("LS_ROW_MFG_UNLOCKER_FROM_2X", ROW_MFG_UNLOCKER_FROM_2X),
            ("LS_ROW_MFG_UNLOCKER_FROM_3X", ROW_MFG_UNLOCKER_FROM_3X),
            ("LS_ROW_GAME_UPSCALE_FALLBACK", ROW_GAME_UPSCALE_FALLBACK),
            ("LS_ROW_GAME_UPSCALE_SOFTWARE", ROW_GAME_UPSCALE_SOFTWARE),
            ("LS_ROW_VRS_ATTACH_ACTIVE", ROW_VRS_ATTACH_ACTIVE),
            ("LS_ROW_VRS_BOOTED", ROW_VRS_BOOTED),
        ] {
            assert!(CAPS_H.contains(&format!("{name} = 1u << {}", bit.trailing_zeros())), "{name}: the header's bit");
        }
        assert!(CAPS_H.contains("uint8_t custom; "), "LsSize's custom");
        assert_eq!(std::mem::size_of::<LsEffectStatus>(), 8 + FX_WHY_BYTES);
        assert!(CAPS_H.contains(&format!("#define LS_FX_WHY_BYTES {FX_WHY_BYTES}")));
        assert!(CAPS_H.contains(&format!("#define LS_CAPS_LAYOUT {CAPS_LAYOUT}u")));
        assert!(CAPS_H.contains(&format!("#define LS_CAPS_SIZES {CAPS_SIZES} ")));
    }

    #[test]
    fn each_capabilitys_bit_is_its_place_in_the_list() {
        let bits: Vec<&str> = CAPS_H.lines().filter_map(|l| l.trim().strip_prefix("LS_CAP_")).collect();
        assert_eq!(bits.len(), CAP_NAMES.len());
        for (i, (line, name)) in bits.iter().zip(CAP_NAMES).enumerate() {
            assert!(line.ends_with(&format!("= 1u << {i},")), "{line}");
            let c: String = name
                .chars()
                .flat_map(|c| if c.is_ascii_uppercase() { vec!['_', c] } else { vec![c.to_ascii_uppercase()] })
                .collect();
            assert!(line.starts_with(&format!("{c} ")), "{line}: {name}");
        }
        let mut caps = LsCapabilities { has: 1 << 8, ..LsCapabilities::default() };
        assert!(caps.has("hdr") && !caps.has("dlss") && !caps.has("nothing"));
        caps.n_gpus = 1;
        caps.gpus[0][..3].copy_from_slice(b"RTX");
        assert_eq!(caps.gpus(), ["RTX"]);
    }

    #[test]
    fn the_frame_stats_mirror_the_header() {
        let names = |v: Vec<(String, String)>| v.into_iter().map(|(_, n)| n).collect::<Vec<_>>();
        assert_eq!(names(c_fields("LsStatsColumn")), ["at_ns", "ms", "part", "rt", "marked"]);
        assert_eq!(
            names(c_fields("LsFrameStats")),
            [
                "size",
                "layout",
                "detail",
                "frames",
                "framegen",
                "render_thread",
                "vram_over",
                "shaders_built",
                "draws_left_out",
                "framegen_with",
                "fps",
                "game_fps",
                "target_ms",
                "frame_ms",
                "low_fps",
                "gpu_ms",
                "part",
                "rt",
                "scroll",
                "columns",
                "framegen_by",
                "dev",
                "version",
                "cpu",
                "gpu",
                "driver",
                "render",
                "nr",
                "slot_ns"
            ]
        );
        for (name, n) in [
            ("LS_STATS_FPS", STATS_FPS),
            ("LS_STATS_FRAME_TIME", STATS_FRAME_TIME),
            ("LS_STATS_GRAPH", STATS_GRAPH),
            ("LS_STATS_BREAKDOWN", STATS_BREAKDOWN),
            ("LS_STATS_DEV", STATS_DEV),
            ("LS_STATS_RENDER", STATS_RENDER),
        ] {
            assert!(CAPS_H.contains(&format!("#define {name} {n} ")), "{name}");
        }
        for (name, n) in [
            ("LS_STATS_PARTS", STATS_PARTS),
            ("LS_STATS_RT_PARTS", STATS_RT_PARTS),
            ("LS_STATS_DEV_LINES", STATS_DEV_LINES),
            ("LS_STATS_COLUMNS", STATS_COLUMNS),
        ] {
            assert!(CAPS_H.contains(&format!("#define {name} {n} ")), "{name}");
        }
    }

    #[test]
    fn put_text_cuts_at_a_whole_character_and_ends_with_its_nul() {
        let mut f = [0xffu8; 6];
        put_text(&mut f, "ab\u{e9}cd");
        assert_eq!(c_text(&f), "ab\u{e9}c");
        put_text(&mut f, "a\u{e9}\u{e9}\u{e9}");
        assert_eq!(c_text(&f), "a\u{e9}\u{e9}", "the third é left out whole");
        assert_eq!(f[5], 0);
    }
}
