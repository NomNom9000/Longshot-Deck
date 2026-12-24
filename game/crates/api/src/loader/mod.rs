//! The loader: the profile's mods found (`LONGSHOT_PROFILE`'s `profile.json` and `mods/`, and the development mods of
//! `LONGSHOT_DEV_MODS`), the list's order and switches, the manifests resolved, the mods started and stopped, and the
//! Mods tab's rows (`host/mods.c`'s list and `host/modapi/loader.c`). A run without a profile has the system mods alone.
//!
//! - [`list`]: `profile.json`'s `"mods"`; [`source`]: where an entry's files are (a manual mod's folder, the mod
//!   store); [`trust`]: the profile's `trust.json`; [`resolve`]: which mods load and in which order;
//!   [`switch`]: the ExeFS patches' switches at a start; [`Loader::mods_stamp`]: the mods as a build would take them
//!   now, as the builder's stamp has them.
//! - [`Loader`]: at the start, every mod found ([`Loader::scan`], on the host's main thread from `game_init`, before
//!   the guest's first instruction): folders of the emulators' layout (`romfs`, `exefs`, `cheats`, an `exefs_patches`
//!   set, whose row says to import it, or that it was), folders with `mod.toml`, packages (`.lsmod`, a `.zip` with
//!   `mod.toml` at its root), Longshot's system mods
//!   (native ones from the compile-time list, script ones from `system_mods/`), one row each, in the list's order
//!   (system mods first); the manifests resolved, the ExeFS patches' state against the build's list, and the Mods
//!   tab's first rows. At the first acquire phase ([`Loader::start`]) the services are told the mods and their grants,
//!   and the mods with code are prepared to start. Each frame at the acquire phase ([`Loader::frame`]): the Mods tab's
//!   edits, the permission prompt's answers, one mod's start (in load order), the native mods' frames, the switches
//!   that take effect at once, and the mods that stopped reaped.
//! - The profile's `profile.json` is the only list: no `mods.json` (nor `longshot_mods.txt` before it) is read, and the
//!   builder reads the profile it was given.
//!
//! What a row's files are served as (the RomFS layers, archives, the size table) is the content layer's: the loader
//! publishes the start's layers from the mods that load ([`Loader::publish_layers`]), in the list's order. Cheats are
//! the cheats system mod's.
//!
//! Hot reload: the loader owns the watch ([`crate::watch`], started at the end of [`Loader::start`]) and reloads a
//! folder script mod when its files change or a reload is asked for ([`Loader::reload`], at the frame's end).
//!
//! Script mods start through [`ScriptHost`]; native system mods through [`Mod`]. After the scan everything here runs
//! on the main thread; the Mods tab's thread reads a published snapshot ([`TabHandle`]) and queues its edits there.

mod arrive;
mod exefs;
mod hot;
pub mod language;
pub mod list;
mod package;
pub mod resolve;
mod scan;
pub mod source;
pub mod stage;
mod stamp;
mod state;
pub mod switch;
mod switching;
pub mod tab;
mod themes;
pub mod trust;
mod view;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use game_sites::MainThread;

use crate::bindings::Permission;
use crate::call::ModId;
use crate::disk::{Disk, DiskError, EntryKind};
use crate::manifest::{self, ManifestPermission, ModManifest, Reader, Version};
use crate::mods::{Enabled, Mod, NativeMod};
use crate::perms::{GrantExtras, Grants};
use crate::script::{ScriptHost, ScriptMod};
use crate::services::Services;
use crate::services::mods_host::fit;
use crate::system::{self, SystemTable};
use crate::watch::{Due, Mode, Reason, Watch};
pub use exefs::{
    Exefs, MODULES_LIST, ModuleBuilt, ModuleState, code_hash, exefs_note, fnv32, folder_code_files, is_code_file,
    modules_note,
};
pub use hot::LayersHost;
use list::ModsList;
pub use package::{ArchivePackages, NoPackages, Package, PackageError, Packages};
use resolve::{ListEntry, OffReason, Resolution};
pub use tab::{ControlRow, Edit, Page, PageStatus, TabHandle, TabRow, TabSnapshot};

/// The most bytes of a `mod.toml` (`MODRT_MANIFEST_MAX`).
pub const MANIFEST_MAX: usize = strict_json::MAX;
/// How deep a mod may sit in the mods folder (`<mods>/contents/<title id>/<name>/romfs`).
pub const FIND_DEPTH: usize = code_mods::FIND_DEPTH;
/// The ExeFS list's most bytes read, and the modules list's.
const NOTE_MAX: usize = 16 << 20;
/// The build's list of the ExeFS patch files it applied, in the game folder (the builder's `game-files` `list_text`).
pub const EXEFS_LIST: &str = "exefs_patches.txt";
/// The build's list of the mods' own hook sites, in the game folder (a line a site: mod, hash, ...; `api::services::hooks`).
pub const MOD_SITES_LIST: &str = "mod_sites.txt";
/// How deep a mod's `romfs` folder is walked (the game's own deepest path has 6 parts).
const ROMFS_DEPTH: usize = 24;
/// Whether the folder `dir` on `disk` has a manifest file, `mod.toml` ([`manifest::file`]).
fn has_manifest_file(disk: &dyn Disk, dir: &Path) -> bool {
    disk.kind(&dir.join(manifest::file::NAME)) == Some(EntryKind::File)
}

/// What the loader is given at the start.
pub struct LoaderConfig {
    /// The files.
    pub disk: Arc<dyn Disk>,
    /// The archive reader.
    pub packages: Arc<dyn Packages>,
    /// The game folder.
    pub game_dir: PathBuf,
    /// The profile the run plays (`LONGSHOT_PROFILE`): its `profile.json` is the list, its `mods/` the manual mods, its
    /// `trust.json` the trust file. `None`: no player's mods (the system mods alone).
    pub profile: Option<PathBuf>,
    /// The development mods' folders (`LONGSHOT_DEV_MODS`: `longshot-builder mod run`, or the game's test mode's),
    /// each a mod's folder, loaded beside the profile's mods and never written into its list.
    pub dev_mods: Vec<PathBuf>,
    /// The game folder's `modcache/`.
    pub cache_dir: PathBuf,
    /// This Longshot's release, `None` when its version is not one (a nightly, a build of a checkout): newer than every
    /// release then ([`resolve::UNRELEASED`]), so a mod's `longshot >= x.y.z` loads on a nightly.
    pub longshot: Option<Version>,
    /// This Longshot's nightly number ([`resolve::nightly_of`]), `None` when it is not a nightly.
    pub nightly: Option<u32>,
    /// This Longshot's API version.
    pub api: (u32, u32),
    /// The game's build id, lower case.
    pub game_build: Option<String>,
    /// The API features this game has.
    pub features: Vec<String>,
    /// The build's script system mods.
    pub system_table: SystemTable,
    /// The native system mods, compiled in: the registry's (`longshot-game`), each its parsed `mod.toml` and its
    /// constructor, which runs only when the mod starts.
    pub native: &'static [NativeMod],
    /// Safe start (`HOS_NO_MODS`): only the `always` system mods, and the list read, never written.
    pub safe_start: bool,
    /// An environment switch's value (`host_sys::paths::switch`).
    pub switch: fn(&str) -> Option<String>,
    /// Whether a player's script may start now: the game is confined, or its sandbox was turned off on purpose.
    pub confined: fn() -> bool,
    /// Why a player's script is held when it may not start, as the host's sandbox says it (empty: no reason given).
    pub held_why: fn() -> String,
    /// The host's sandbox confines the game: it cannot write the profile's `trust.json` (the launcher and `Longshot.exe
    /// mod` do), so a mod's code is not accepted in the Mods tab unless [`LoaderConfig::trust_request`] asks for it.
    pub sandboxed: fn() -> bool,
    /// The builder channel's `request_trust` (the player accepts in a window the builder owns), when the game has one:
    /// `(id, key, value)`, `true` when it was asked. `None` in this build (the modtool's game side fills it).
    pub trust_request: Option<fn(&str, &str, &str) -> bool>,
    /// Built-in mods the player turned off before they were mods (an older build's option, `discord_status=0`): off
    /// until the Mods tab says otherwise.
    pub systems_off: Vec<String>,
}

impl LoaderConfig {
    /// The profile's `mods/`, its manual mods (`None`: no profile, or the game's test mode, which loads its own).
    #[must_use]
    pub fn mods_dir(&self) -> Option<PathBuf> {
        self.profile.as_ref().filter(|_| !tests_switch(self.switch)).map(|p| p.join(profile_mods::MODS))
    }

    /// The profile's `profile.json`, the list (`None`: no profile, or the game's test mode, whose list is its own and
    /// never written).
    #[must_use]
    pub fn list_path(&self) -> Option<PathBuf> {
        self.profile.as_ref().filter(|_| !tests_switch(self.switch)).map(|p| p.join(profile_mods::FILE))
    }

    /// The profile's `trust.json` (also in the game's test mode, read and never written).
    #[must_use]
    pub fn trust_path(&self) -> Option<PathBuf> {
        self.profile.as_deref().map(trust::path)
    }
}

/// The switch that names the development mods' folders (host/longshot_profile.h's `LONGSHOT_DEV_MODS`).
pub const DEV_MODS_SWITCH: &str = "LONGSHOT_DEV_MODS";

/// `LONGSHOT_DEV_MODS`'s folders: joined by the system's path separator (`:` on Linux, `;` on Windows), empty parts
/// left out.
#[must_use]
pub fn dev_mods(value: Option<&str>) -> Vec<PathBuf> {
    value.map(|v| std::env::split_paths(v).filter(|p| !p.as_os_str().is_empty()).collect()).unwrap_or_default()
}

/// Whether the game runs its test mode, by the switch (`HOS_MOD_TESTS` set and not 0).
fn tests_switch(switch: fn(&str) -> Option<String>) -> bool {
    switch("HOS_MOD_TESTS").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Where the game's test mode's next tested mod is ([`Loader::test_row`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestRow {
    /// It is still starting (its entry runs at a frame of its own).
    Starting,
    /// It runs (or loaded its files alone): its id, and the folder its tests are read from.
    Started {
        /// Its id.
        id: String,
        /// Its folder (a package's unpacked one).
        root: PathBuf,
    },
    /// It did not start: its id, and why.
    Failed {
        /// Its id.
        id: String,
        /// Why.
        why: String,
    },
    /// Past the last tested mod.
    End,
}

/// A row's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Switched off.
    Off,
    /// Its `mod.toml` cannot be read, or two copies claim its id.
    Broken,
    /// On, and the resolver does not load it.
    NotLoaded,
    /// Loaded with no script running: its files, its content module.
    Content,
    /// Waits for the player to grant a permission it requires.
    Waits,
    /// Cannot start (an unknown runtime or permission, the game not confined).
    Cannot,
    /// Starts at a next frame.
    Pending,
    /// Running.
    Running,
    /// Its start failed.
    Failed,
    /// Stopped for this session (its faults, or it stopped itself).
    Stopped,
    /// Held back this start (its code not in the game's build).
    Held,
}

/// What a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// A mod of the emulators' layout: files, ExeFS patches, cheats.
    Files {
        /// A `romfs` folder.
        romfs: bool,
        /// An `exefs` folder (or a patch set).
        exefs: bool,
        /// A `cheats` folder.
        cheats: bool,
    },
    /// A mod with a manifest: a folder, or a package.
    Manifest {
        /// A package (`.lsmod`, `.zip`).
        package: bool,
    },
    /// A script system mod (`system_mods/<name>`).
    ScriptSystem,
    /// A native system mod (its index in the compile-time list).
    NativeSystem(usize),
}

/// One copy of a manifest found (a folder, a package, a system mod).
struct Found {
    id: String,
    path: PathBuf,
    rel: String,
    package: bool,
    manifest: Option<Arc<ModManifest>>,
    text: Vec<u8>,
    why: String,
    misplaced: bool,
    system: bool,
    native: Option<usize>,
    /// Why its `mod.toml` was refused, as the reader said it (`None`: taken, or refused for another reason).
    problem: Option<manifest::ManifestError>,
}

impl Found {
    fn ok(&self) -> bool {
        self.manifest.is_some()
    }
}

/// One row of the Mods tab: a mod, whatever its kind.
#[derive(Debug, Clone)]
pub struct Row {
    /// Its id: a manifest's, or `local/` and its path under the mods folder.
    pub id: String,
    /// Its folder or package.
    pub path: PathBuf,
    /// What it is.
    pub kind: RowKind,
    /// Its switch in the Mods tab (what `profile.json` keeps).
    pub enabled: bool,
    /// Its switch at the start.
    pub start_enabled: bool,
    /// On, but its files are not served in this run, and why ([`Loader::hot_files`]). The next start applies it.
    pub deferred: Option<hot::Wait>,
    /// A system mod: first in the list, never moved.
    pub system: bool,
    /// A development mod (`LONGSHOT_DEV_MODS`, the test mode's): on, and never written into the profile's list.
    pub dev: bool,
    /// The player cannot switch it off.
    pub required: bool,
    /// Its state.
    pub state: State,
    /// What its state says.
    pub why: String,
    /// Its faults stopped it (state `Stopped`): their count and the last one's place and reason.
    pub fault_stop: Option<crate::script::FaultStop>,
    /// The version `profile.json` pins.
    pub version: Option<String>,
    /// Its manifest asks to load last (`"order": "last"`): the list keeps it below the mods that don't.
    pub loads_last: bool,
    /// `profile.json` had a `"granted"` list for it (a prompt for more is an update's).
    pub had_granted: bool,
    /// Why it is held back this start.
    pub held: Option<String>,
    /// Its switch takes effect while the game runs.
    pub live: bool,
    /// The start serves files of it (a romfs or patches folder).
    pub files: bool,
    /// It lists `gfx.shader` and holds a `reshade/` folder (as the start found it).
    pub reshade: bool,
    /// (a script mod) the player's grant of `gfx.shader`, as the last frame saw it.
    shader_granted: bool,
    /// It has what only a start or a build makes (code, cheats).
    pub fixed: bool,
    /// Its place in the resolver's load order.
    pub load_order: usize,
    /// (live) the Mods tab's switch now.
    pub switch_on: bool,
    /// The folder its code is read from (a package's unpacked one).
    pub root: Option<PathBuf>,
    /// The grants it started with.
    pub start_grants: Grants,
    /// Its content stage's outputs (`modcache/content/<key>/`), served as its own files.
    pub content_out: Option<PathBuf>,
    /// What the Mods tab says of its content stage: its module failed, or its content could not be made (else empty).
    pub content_note: String,
    /// Its ExeFS patch files against the build's list (a manifest mod with permission or an emulator-layout mod).
    pub exefs: Option<Exefs>,
    /// Its code modules (`exefs/subsdk*`) against the build's list (`exefs_modules.txt`): each file and its state.
    pub modules: Vec<ModuleState>,
    /// The hash of its own hook sites (`sha256:` and the hex of its `sites.toml`), a manifest mod that has them.
    pub code_hash: Option<String>,
    /// What a yes to its code as [`Row::code_hash`] has it grants with it ([`code_grants`]), from the same files.
    pub code_grants: Vec<String>,
    /// Its code waits for the player to accept its warning (the Mods tab's [`Edit::Accept`]).
    pub asks: bool,
    /// A mod of the emulators' layout whose code a manifest mod holds (its converted copy): built with that one. A
    /// patch set's: a manifest mod has its patch files, switched on or not (it was imported).
    pub copied: bool,
    /// Its code is observe-only (`mods_stamp::observe_only`): taken with no acceptance and no warning, never asked
    /// again when it changes.
    pub observe_only: bool,
    /// Its code is accepted and not in the game's build as it is now: it waits for a build.
    pub waits_build: bool,
    /// Its `"granted"` list as the start read it (`profile.json`'s merged with the trust file's unsafe ones), given to the
    /// permissions service at the first acquire phase.
    listed_granted: Option<String>,
    /// Its entry's `"unasked"` and `"takenBack"` lists as the start read them ([`crate::perms::GrantExtras`]), given
    /// with `listed_granted`.
    listed_extras: GrantExtras,
    /// What its entry in the trust file must say in its `"from"` to count ([`Loader::copy_from`]; `None`: no entry
    /// counts, a system mod or one of the emulators' layout without code).
    from: Option<String>,
    /// The `"from"` of the trust file's entry of its id when this copy was bound (the scan's, or a join's while the
    /// game runs): `None` no entry, `Some(None)` one that names no copy. An entry of that copy is this one's to take
    /// over ([`TrustJob::file_from`]).
    bound_from: Option<Option<String>>,
    chosen: Option<usize>,
    reason: Option<OffReason>,
    running: bool,
    turning_off: bool,
    off_why: String,
    confine_wait: bool,
    restart_asked: bool,
    /// Its Start again was kept off by the mods that share a claim its manifest declares
    /// ([`Loader::kept_by_sharers`]): asked again when a claim is given back ([`Loader::frame`]). Apart from a
    /// switch-on kept off the same way, which a switch's pass tries again: no pass starts a row whose switch needs a
    /// restart of the game. A Start again is this session's, as one no sharer kept off is: asked again whatever the
    /// switch of such a row says of the next start (switched off before it was asked); switching the mod off after it
    /// takes it back ([`Loader::edit_one`]).
    restart_deferred: bool,
    /// A built-in mod stopped by its faults starts again by itself at this time (host ns), rate-limited by
    /// [`SYSTEM_RESTART_COOLDOWN_NS`].
    auto_restart_at: Option<i64>,
    /// Host ns timestamp of the last automatic fault-recovery restart attempt for this built-in mod.
    last_auto_restart_ns: Option<i64>,
    gone: bool,
    /// Added while the game runs ([`Loader::sync_mods`]).
    late: bool,
    /// (live) it may be removed while the game runs too.
    hot: bool,
    /// (late) what its folder looked like when it was added.
    sig: u64,
    /// Stopped for a reload: starts again at the next frame (a reap of the old instance is not its stop).
    reloading: bool,
}

impl Row {
    fn new(id: String, path: PathBuf, kind: RowKind, enabled: bool) -> Self {
        Row {
            id,
            path,
            kind,
            enabled,
            start_enabled: enabled,
            deferred: None,
            system: false,
            dev: false,
            required: false,
            state: State::Off,
            why: String::new(),
            fault_stop: None,
            version: None,
            loads_last: false,
            had_granted: false,
            held: None,
            live: false,
            files: false,
            reshade: false,
            shader_granted: false,
            fixed: false,
            load_order: 0,
            switch_on: enabled,
            root: None,
            start_grants: Grants::default(),
            content_out: None,
            content_note: String::new(),
            exefs: None,
            modules: Vec::new(),
            code_hash: None,
            code_grants: Vec::new(),
            asks: false,
            copied: false,
            observe_only: false,
            waits_build: false,
            listed_granted: None,
            listed_extras: GrantExtras::default(),
            from: None,
            bound_from: None,
            chosen: None,
            reason: None,
            running: false,
            turning_off: false,
            off_why: String::new(),
            confine_wait: false,
            restart_asked: false,
            restart_deferred: false,
            auto_restart_at: None,
            last_auto_restart_ns: None,
            gone: false,
            late: false,
            hot: false,
            sig: 0,
            reloading: false,
        }
    }

    fn set(&mut self, state: State, why: impl Into<String>) {
        self.state = state;
        self.why = why.into();
    }

    /// Whether it is a manifest mod (a folder, a package or a system mod).
    #[must_use]
    pub fn is_manifest(&self) -> bool {
        !matches!(self.kind, RowKind::Files { .. })
    }

    fn active(&self) -> bool {
        self.chosen.is_some() && !matches!(self.state, State::Off | State::Broken | State::NotLoaded)
    }
}

/// A native system mod: its registry entry, its instance while it runs.
struct Native {
    def: &'static NativeMod,
    instance: Option<Box<dyn Mod>>,
    /// Its id, made once (each frame's context takes a copy: a count, not a new string).
    id: Option<ModId>,
}

/// An entry of the profile's list as [`ListSink`] is given it: `(id, on, granted, extras)` (`granted`: the entry's
/// `"granted"` JSON array, the player's yes to its permissions in the Mods tab, `None` none; `extras`: its `"unasked"`
/// and `"takenBack"`, #4048).
pub type SinkEntry = (String, bool, Option<String>, GrantExtras);

/// Who writes the profile's switches and order instead of the loader ([`Loader::set_list_sink`]): given each entry the
/// profile had ([`SinkEntry`]) in the new order; `true` when it took them. The confined game cannot write the profile.
pub type ListSink = Box<dyn Fn(&[SinkEntry]) -> bool + Send + Sync>;

/// Why a mod does not start ([`start_grants`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoStart {
    /// It asks for a permission only Longshot's built-in mods may hold (its name): refused before anything starts,
    /// whatever else its manifest says; never asked for.
    SystemOnly(String),
    /// It waits for the player to grant the permissions it requires that are not granted (their names).
    Waits(Vec<String>),
}

impl std::fmt::Display for NoStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoStart::SystemOnly(name) => write!(f, "it asks for {name}, which only Longshot's built-in mods may hold"),
            NoStart::Waits(missing) => write!(f, "it waits for the player to grant: {}", missing.join(", ")),
        }
    }
}

/// The grants a mod's script and content module run with (spec 12.4), or why it does not start: a system mod's, every
/// permission it lists; a player's mod's, those of its permissions and optional ones the player granted (`have`), once
/// it asks for no system-only one and every one it requires is granted.
pub fn start_grants(m: &ModManifest, system: bool, have: &Grants) -> Result<Grants, NoStart> {
    if system {
        return Ok(m.all_permissions().map(|(p, _)| p.clone()).collect());
    }
    if let Some((name, _)) = m.all_permissions().find(|(p, _)| p.schema().system()) {
        return Err(NoStart::SystemOnly(name.to_string()));
    }
    let missing: Vec<String> =
        m.all_permissions().filter(|(p, optional)| !optional && !have.has(p)).map(|(p, _)| p.to_string()).collect();
    if !missing.is_empty() {
        return Err(NoStart::Waits(missing));
    }
    Ok(m.all_permissions().filter(|(p, _)| have.has(p)).map(|(p, _)| p.clone()).collect())
}

/// The loader.
pub struct Loader {
    cfg: LoaderConfig,
    /// The profile's writer when not the loader (the builder's `set_mods`, over its channel).
    list_sink: Option<ListSink>,
    /// The pins the builder's `profile_changed` added, moved or took out since the start: they load at the next.
    profile_moved: Vec<String>,
    found: Vec<Found>,
    rows: Vec<Row>,
    natives: Vec<Native>,
    list: ModsList,
    trust: ModsList,
    trust_path: Option<PathBuf>,
    /// Whether `trust` is the file as last read whole: not while a reading without the lock found it not a list (it
    /// may be part way through a change), when a copy joining is started with none of its unsafe grants.
    trust_whole: bool,
    list_bad: bool,
    unsaved: bool,
    /// The trust file's writer, off the frame ([`Loader::trust_keep`]): made at its first change.
    trust_saver: Option<TrustSaver>,
    /// The mods whose change of the trust file could not be kept, with the permissions it changed: the Mods tab says so
    /// until the file holds what a later change asks of those permissions.
    trust_failed: Vec<(String, Vec<String>)>,
    /// The changes of the trust file asked and not answered yet, the newest of each mod's copy's key (its
    /// [`copy_key`], key, value, its sequence): what the next change of that copy compares with while one is on its
    /// way. None: the file, as the loader last read it.
    trust_queued: Vec<(String, String, String, u64)>,
    /// The sequence of the last change of the trust file asked ([`TrustJob::seq`]).
    trust_seq: u64,
    /// The tab's order and switches when the list was last read or written: what differs is this run's change.
    synced: Vec<(String, bool)>,
    /// The `"granted"` lists the player's answers gave in this run, written into each entry at every write.
    granted_now: Vec<(String, String)>,
    /// The `"unasked"` and `"takenBack"` lists of the same mods as they are now, written with them.
    extras_now: Vec<(String, GrantExtras)>,
    want_start: bool,
    switch_dirty: bool,
    /// The mods that give ReShade presets now (id, folder), as [`Loader::reshade_packs`] last read them.
    reshade_from: Vec<(String, PathBuf)>,
    /// Their set or their files changed since ([`Loader::take_reshade_changed`]).
    reshade_changed: bool,
    /// The texture packs on now (id, folder), as [`Loader::texture_packs`] last read them.
    textures_from: Vec<(String, PathBuf)>,
    /// Their set or their images changed since ([`Loader::take_textures_changed`]).
    textures_changed: bool,
    /// The mods switched while the game runs whose files the layers serve now (ids, in the list's order).
    files_from: Vec<String>,
    /// The mods of `files_from` that are off or gone and still served: nothing could be built without them.
    stale_files: Vec<String>,
    /// Where a change that may need a restart to show is noted: the game's one, a test's its own.
    restart_note: &'static crate::services::restart_note::RestartNote,
    /// While the layers are held: the served mods that were off or gone (`true`) when they were last looked through
    /// for removed files, so that is done once a change and not each frame.
    swept: Vec<(String, bool)>,
    /// The paths the last rebuild of the layers held back to the next start, each with the file it would have served.
    held: Vec<hot::Held>,
    /// The paths of those served as the game's own, the file served before having left.
    reverted: Vec<String>,
    /// The archives the layers serve as one of several mods' copies: what the Mods tab's archive sentences count.
    archives: SharedArchives,
    /// The mods' new actors the layers leave out (`content::merge::Merged::not_added`).
    not_added: BTreeSet<String>,
    tab: TabHandle,
    tab_dirty: bool,
    edits_done: u64,
    /// The system mods found, before the list puts them first.
    pending_systems: Vec<Row>,
    /// The script system mods come from `HOS_SYSTEM_MODS_DIR`'s sources: not hashed at their starts, and watched for
    /// hot reload as folder mods are.
    system_dev: bool,
    /// Hot reload's watch of the mods folder and `profile.json`.
    watch: Arc<Watch>,
    /// The mods' theme files as last looked at.
    themes_seen: themes::Seen,
    /// Shift+F8 was down at the last frame.
    reload_key_was: bool,
    /// [`Loader::scan`] ran.
    scanned: bool,
    /// Each row's id and switch as the start made them ([`Loader::changed`] compares with them), with those of the
    /// mods that joined the running game since.
    start_rows: Vec<(String, u16)>,
    /// The mods removed while the game runs that stay until the next start.
    removed_later: Vec<String>,
    /// The pins the profile names that could not be read while the game runs: they load at the next start.
    pins_missing: Vec<String>,
    /// The content stage's declarations, each mod's, for the runtime's services ([`Loader::start`]).
    content_kept: Vec<(ModId, content::plan::Content)>,
    /// The patch folders the views of the staging pass under way read, shared by its modules (`None`: no pass, a view
    /// reads its own).
    view_pass: Option<Arc<view::PassPatches>>,
    /// The content modules whose stage anew a hot reload did not publish (its rebuild held a path back, or failed): put
    /// back to what they were, they wait for the next start (offered) and are staged again at the next reload.
    content_waits: Vec<String>,
    /// The content stage as it was before the hot reload under way staged anew: put back should its rebuild hold a path.
    staged_before: Option<hot::Staged>,
    /// The mods switched off while the game runs whose files stay served, since a content module below read them, as
    /// the log said once ([`Loader::hot_files`]).
    held_for_readers: Vec<String>,
    /// The content stage's folders served since the game started, which a sweep keeps ([`Loader::sweep_content`]).
    content_served: std::collections::BTreeSet<PathBuf>,
    /// The locks of the content stage's folders this run took, by their files: held until it ends, so no other run's
    /// sweep removes one ([`Loader::sweep_content`]).
    content_locks: std::collections::BTreeMap<PathBuf, crate::disk::FileLock>,
    /// The game's tree schema was looked at this run (made, or found made: the content stage's).
    schema_checked: bool,
    /// What hot reload's rebuild of the layers needs of the game ([`Loader::set_layers_host`]).
    layers_host: Option<Arc<dyn LayersHost>>,
    /// A rebuild of the layers under way off the game's thread, and the edited folders that wait for it.
    rebuilding: Option<hot::Running>,
    edits_waiting: Vec<PathBuf>,
    /// How the start went for the player's mods ([`TabSnapshot::startup_failed`]): taken once.
    startup_failed: Option<u32>,
    /// While it is being taken: the mods that have failed so far, and the player's mods whose own start is still to
    /// come, by id.
    start_failures: Vec<String>,
    start_waiting: Vec<String>,
    /// The resource size table the start served (`None` inside: the game's own), what a rebuild holds files to.
    start_sizes: Option<Option<Vec<u8>>>,
    /// (tests) The changed paths a rebuild holds back, by their path under the RomFS, in place of the size table's.
    #[cfg(test)]
    hold_only: Option<Vec<String>>,
    /// A tool's reading of the start, without the game ([`Loader::offline`]): the API features are not checked.
    offline: bool,
    /// The entries of the mods folders left out by name (`-` or `_` first), each its path under the folder and why
    /// ([`Loader::skipped`]).
    skipped: Vec<(String, String)>,
    /// What the start's resolver was given and decided ([`Loader::resolved`]).
    resolved: Resolved,
}

/// One copy of a mod the start found (a folder, a package, a built-in mod), as [`Loader::copies`] shows it.
#[derive(Debug, Clone, Copy)]
pub struct FoundCopy<'a> {
    /// Its id (a manifest's; `local/` and its path when its `mod.toml` cannot be read).
    pub id: &'a str,
    /// Its folder or package (empty for a built-in Rust mod).
    pub path: &'a Path,
    /// Where it is, as the log names it (its path under the mods folder, `system_mods/<name>`, `(built in) <id>`).
    pub rel: &'a str,
    /// A package (`.lsmod`, `.zip`).
    pub package: bool,
    /// A system mod Longshot ships (a built-in Rust one, or a script one its build's table trusts).
    pub system: bool,
    /// A built-in Rust mod.
    pub native: bool,
    /// Its manifest, when it was taken.
    pub manifest: Option<&'a ModManifest>,
    /// Why it cannot load (`""`: it can).
    pub why: &'a str,
    /// Why its `mod.toml` was refused, as the reader said it.
    pub problem: Option<&'a manifest::ManifestError>,
    /// Another copy of its id stands for it.
    pub left_out: bool,
}

/// What the start's resolver was given and what it decided ([`Loader::resolved`]): the manifests it could choose from,
/// the list (the rows that are on, not held back and not broken, in their order, each with its pin), and its answer.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// Every copy it could choose from ([`resolve::Input::installed`]); the answer's indexes are into this.
    pub installed: Vec<Arc<ModManifest>>,
    /// The list: each id and the version `profile.json` pins.
    pub list: Vec<(String, Option<String>)>,
    /// What it decided.
    pub result: Resolution,
}

/// Why a built-in Rust mod is held back in this game build: a hook site its manifest lists that this build's tables do
/// not place (one of its own the build had no place for, so the build left the whole mod out: `site_table::load`).
/// `None` when every one is placed, or the build is one the tables do not name at all.
fn native_not_here(man: &crate::mods::Manifest) -> Option<String> {
    let lost: Vec<&str> = man.sites.iter().copied().filter(|s| game_sites::placed_in_build(s) == Some(false)).collect();
    (!lost.is_empty()).then(|| {
        format!(
            "not available for your game version: its hook site{} {} {} not placed in this game build",
            if lost.len() == 1 { "" } else { "s" },
            lost.join(", "),
            if lost.len() == 1 { "is" } else { "are" }
        )
    })
}

/// Why a mod with code of its own is held back while the game's build does not have it as it is now.
const WAITS_BUILD: &str = "it waits for a build: its code goes into the game when the game is built again (Restart to \
                           apply in the Mods tab; a game Longshot Builder did not start, at its next start from the builder)";

/// What became of a [`TrustChange`] ([`Loader::trust_grant`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Not in the file (why is in the log).
    No,
    /// Written into it now.
    Written,
    /// In it already: another program kept it since the start.
    Already,
}

/// A change of the trust file the Accept or the start's grant makes ([`Loader::trust_grant`]).
pub(crate) struct TrustChange {
    /// The mod's id.
    pub id: String,
    /// The hash of its code the yes is to.
    pub hash: String,
    /// The yes is given now (the Mods tab's Accept), else it must be in the file already.
    pub accept: bool,
    /// The permissions granted with it ([`Row::code_grants`]).
    pub grants: Vec<String>,
}

/// The trust file's text (`None`: none yet) with `c` made in the entry of the copy `from`: the new text, `None` when the
/// file holds it already, or why not (the yes not in the file, a file that is not a list).
fn trust_change(text: Option<&[u8]>, c: &TrustChange, from: &str) -> Result<Option<String>, String> {
    let mut out: Option<String> = None;
    if c.accept {
        out = Some(trust::edit(text, &c.id, from, "accepted", &c.hash).map_err(|e| e.to_string())?);
    }
    let now = out.as_deref().map(str::as_bytes).or(text);
    let list = match now.filter(|t| !t.is_empty()).map(list::ModsList::parse) {
        None => list::ModsList::default(),
        Some(Ok(l)) => l,
        Some(Err(why)) => return Err(why.to_string()),
    };
    let entry = trust::entry(&list, &c.id, from);
    if !entry.and_then(|e| e.string("accepted")).flatten().is_some_and(|a| a == c.hash) {
        return Err("its code is no longer accepted as it is in the trust file: nothing granted".into());
    }
    let had = trust::names(&trust::granted(None, entry.and_then(|e| e.raw("granted"))).unwrap_or_default());
    let lacks: Vec<&String> = c.grants.iter().filter(|g| trust::is_unsafe(g) && !had.contains(g)).collect();
    if !lacks.is_empty() {
        let all: Vec<String> = had.iter().chain(lacks.iter().copied()).map(|n| format!("\"{n}\"")).collect();
        out =
            Some(trust::edit(now, &c.id, from, "granted", &format!("[{}]", all.join(","))).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// The permissions a yes to a mod's code grants with it (#3316): `exefs`, when its `mod.toml` requires it and its code
/// files `files` (names) have its `exefs/` patches or code modules, which are then in the hash the yes is to. Nothing
/// else: `hooks.unsafe` is not its `sites.toml`'s (a table may name only the game's own sites), and the memory
/// permissions and `native` are not in the code at all; the code warning names none of them, and they stay the
/// permission prompt's to ask.
fn code_grants(m: &ModManifest, files: &[String]) -> Vec<String> {
    let exefs = m.permissions.iter().any(|p| p.to_string() == code_mods::EXEFS)
        && files.iter().any(|f| f.starts_with("exefs/"));
    if exefs { vec![code_mods::EXEFS.to_owned()] } else { Vec::new() }
}

/// Where a confined game's player accepts a mod's code when the game has no builder channel to ask through.
pub const ACCEPT_ELSEWHERE: &str = "Accept this mod's code in the launcher or with `Longshot.exe mod`.";

/// What code of its own a mod brings, as the player reads it: from its code files' names (`sites.toml`, `exefs/...`)
/// and whether it has code modules (`exefs/subsdk*`). Empty when it has none.
#[must_use]
pub fn code_parts(files: &[String], modules: bool) -> String {
    let mut parts = Vec::new();
    if files.iter().any(|f| f == "sites.toml") {
        parts.push("hook sites (sites.toml)");
    }
    if files.iter().any(|f| f.starts_with("exefs/")) {
        parts.push("ExeFS patches");
    }
    if modules {
        parts.push("code modules");
    }
    parts.join(", ")
}

/// The order and the switches with no row: FNV-1a's offset basis (`game/mods.c`'s `MODS_KEY_NONE`).
const KEY_NONE: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a's 64-bit prime.
const KEY_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Whether a row is on and its code waits for a build: its own sites or patches accepted and not built in as they are
/// ([`Row::waits_build`]), ExeFS patch files of it not in the build's list, or a code module of it the build has not
/// taken (a mod built in behind a switch, or with its patches built in, waits for nothing).
fn waits_for_build(r: &Row) -> bool {
    // (code the player has not accepted waits for them, not for a build)
    r.enabled
        && !r.asks
        && (r.waits_build
            || r.exefs.as_ref().is_some_and(|e| e.waiting > 0)
            || r.modules.iter().any(|m| m.state == ModuleBuilt::Waits))
}

/// Whether two host paths name the same file, as the C compared them (any case and either separator on Windows).
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        // (the watch names a folder with `/` between its names, a row with `\`: watch.rs's slashes)
        let (a, b) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// How long a built-in mod stopped by its faults waits before it starts again by itself.
pub const SYSTEM_RESTART_NS: i64 = 5_000_000_000;

/// Minimum cooldown between automatic fault-recovery restart attempts for a built-in mod.
pub const SYSTEM_RESTART_COOLDOWN_NS: i64 = 60_000_000_000;

fn log(text: &str) {
    host_sys::log::info(text);
}

fn warn(text: &str) {
    host_sys::log::warn(text);
}

/// A change of the trust file made off the frame ([`Loader::trust_keep`]): the mod's entry of the copy `from` (the one
/// the loader found), `key` set to `value`, in the file as it is once the profile's edit lock is taken. For
/// `"granted"`, what changed from `before` (the list it was asked from) is made in the entry's list as it is then: a
/// grant another change made since (an Accept's `exefs`) stays.
struct TrustJob {
    path: PathBuf,
    id: String,
    from: String,
    key: String,
    value: String,
    before: String,
    /// The `"from"` of the file's entry of the mod when the row's copy was bound ([`Row::bound_from`]): `None` no
    /// entry, `Some(None)` one that names no copy. Only an entry of another copy than this and that one is a
    /// replacement's.
    file_from: Option<Option<String>>,
    /// The game is confined: it cannot write the file, and the builder is asked.
    confined: bool,
    /// Its place in the order changes were asked: the newest of its copy's key is the one the loader still waits for.
    seq: u64,
    /// Made again after a change not kept ([`Loader::trust_saved`]): not kept either, it is not made again in turn.
    follow_up: bool,
}

/// The trust file as a change's writer left it under the profile's edit lock: the bytes it wrote, or the file it read
/// and left as it was (`Some(None)`: none there). `None`: not seen under the lock (a builder's change, or no lock).
type TrustSeen = Option<Option<Vec<u8>>>;

/// What came of a change of the trust file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrustSaved {
    /// Written (or kept by the builder).
    Kept,
    /// Not made: the mod's entry is a replacement copy's now, left as it is.
    Stale,
    /// Not kept.
    Not,
}

/// The trust file's writer: one thread, the changes in the order they were asked, each answered with whether it was
/// kept.
struct TrustSaver {
    jobs: std::sync::mpsc::Sender<TrustJob>,
    done: std::sync::mpsc::Receiver<(TrustJob, TrustSaved, TrustSeen)>,
    /// Changes sent and not answered yet.
    pending: usize,
    /// What the game's close waits for ([`trust_flush`]).
    shared: Arc<TrustShared>,
}

/// A trust writer's state the game's close reads from any thread: whether it is closing (a change waits for the lock
/// no more), and how many changes are still being made.
#[derive(Default)]
struct TrustShared {
    closing: std::sync::atomic::AtomicBool,
    state: std::sync::Mutex<TrustState>,
    gone: std::sync::Condvar,
    /// The close's grace for a write under way, in ms (0: [`WRITE_STUCK`]; a test's shorter).
    grace_ms: std::sync::atomic::AtomicU64,
}

/// A trust writer's work, under one lock: the changes still being made, whether one is being written (from its first
/// byte until its change is done, the file whole again, put back included), and whether the close stopped new writes.
#[derive(Default)]
struct TrustState {
    left: usize,
    writing: bool,
    stopped: bool,
    /// The close's deadline, published as it starts: no write is admitted from it on, whether or not the close has
    /// woken to stop them yet.
    deadline: Option<std::time::Instant>,
}

impl TrustState {
    /// Whether a write may start `now`: not once the close stopped them, nor past its deadline.
    fn admits(&self, now: std::time::Instant) -> bool {
        !self.stopped && self.deadline.is_none_or(|d| now < d)
    }
}

impl TrustShared {
    fn state(&self) -> std::sync::MutexGuard<'_, TrustState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn add(&self) {
        self.state().left += 1;
    }

    /// A change made or given up: one fewer left, and its write (if it began one) over, together, so the close never
    /// sees a write over and its change not yet counted.
    fn done(&self) {
        let mut st = self.state();
        st.left = st.left.saturating_sub(1);
        st.writing = false;
        self.gone.notify_all();
    }

    /// A write may start: not once the close has stopped new ones. `true`: it is under way until its change is done
    /// ([`Self::done`]), or until it was refused ([`Self::refused`]).
    fn begin_write(&self) -> bool {
        let mut st = self.state();
        if !st.admits(std::time::Instant::now()) {
            return false;
        }
        st.writing = true;
        true
    }

    /// Whether a change may start now ([`TrustState::admits`]): a write, or a request to the builder.
    fn admits_now(&self) -> bool {
        self.state().admits(std::time::Instant::now())
    }

    /// The write under way was refused (the file as it was): over, before the builder is asked, which the close does
    /// not wait for.
    fn refused(&self) {
        self.state().writing = false;
        self.gone.notify_all();
    }

    /// Closing: no change waits for the lock any longer. The changes not started by `until` are not made (no write
    /// starts after it), but a write under way then is waited for until it returns, its putting back included, however
    /// long, so the file is never left part written at exit: a write takes milliseconds, and one still under way past
    /// the grace ([`WRITE_STUCK`]) is said in the log. The changes not made.
    fn close(&self, until: std::time::Instant) -> usize {
        self.closing.store(true, std::sync::atomic::Ordering::Relaxed);
        let grace = until + self.grace();
        let mut said = false;
        let mut st = self.state();
        st.deadline = Some(st.deadline.map_or(until, |d| d.min(until)));
        while st.left > 0 {
            let now = std::time::Instant::now();
            if now < until {
                st = self.gone.wait_timeout(st, until - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                continue;
            }
            // (the deadline passed: no write starts from now, and only one under way is waited for)
            st.stopped = true;
            if !st.writing {
                break;
            } else if now < grace && !said {
                st = self.gone.wait_timeout(st, grace - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            } else {
                if !said {
                    log("mods: the trust file's write is still under way at the game's close: the close waits for it");
                    said = true;
                }
                st = self.gone.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
        st.left
    }

    /// How long past its deadline the close waits for a write under way before saying so ([`WRITE_STUCK`], a test's
    /// own).
    fn grace(&self) -> std::time::Duration {
        match self.grace_ms.load(std::sync::atomic::Ordering::Relaxed) {
            0 => WRITE_STUCK,
            ms => std::time::Duration::from_millis(ms),
        }
    }
}

/// How long past its deadline the game's close waits for a trust write under way before it says in the log that it
/// still waits.
const WRITE_STUCK: std::time::Duration = std::time::Duration::from_secs(10);

/// The trust writers this process started: what the game's close finishes ([`trust_flush`]); and whether the close
/// began, after which a writer starts already stopped (one lock: a writer is either in the list the close finishes, or
/// sees the close).
static TRUST_WRITERS: std::sync::Mutex<(Vec<std::sync::Weak<TrustShared>>, bool)> =
    std::sync::Mutex::new((Vec::new(), false));

/// The game is closing (or restarting): each trust writer stops waiting for the profile's edit lock, starts no write
/// after `wait`, and says in the log each change it could not keep (a revocation the player made then holds for the run
/// that ends, and the file keeps what it held). A write under way at the deadline is waited for until it returns, its
/// putting back included, however long past `wait` (said in the log past [`WRITE_STUCK`]), so the file is never left
/// part written by a normal close; an end the system forces (the host's watchdog) can still cut it. Any thread.
pub fn trust_flush(wait: std::time::Duration) {
    let until = std::time::Instant::now() + wait;
    let writers: Vec<Arc<TrustShared>> = {
        let mut all = TRUST_WRITERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        all.1 = true;
        all.0.iter().filter_map(std::sync::Weak::upgrade).collect()
    };
    for w in writers {
        let left = w.close(until);
        if left > 0 {
            log(&format!(
                "mods: {left} change(s) of unsafe permissions not kept in the trust file: the game closed while they \
                 were made"
            ));
        }
    }
}

impl TrustSaver {
    /// Its thread started over `disk`: `None` when it cannot be.
    fn start(disk: Arc<dyn Disk>) -> Option<Self> {
        let (jobs, asked) = std::sync::mpsc::channel::<TrustJob>();
        let (answer, done) = std::sync::mpsc::channel();
        let shared = Arc::new(TrustShared::default());
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("mods-trust".into())
            .spawn(move || {
                // (every change made, the loader there to hear of it or not)
                for job in asked {
                    let (kept, seen) = trust_save(&*disk, &job, TRUST_TRIES, &theirs);
                    if kept == TrustSaved::Not && theirs.closing.load(std::sync::atomic::Ordering::Relaxed) {
                        log(&format!(
                            "mods: {}: the change of its unsafe permissions was not kept in the trust file: the game \
                             closed while it waited (the file keeps what it held)",
                            job.id
                        ));
                    }
                    let _ = answer.send((job, kept, seen));
                    theirs.done();
                }
            })
            .ok()?;
        let mut writers = TRUST_WRITERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if writers.1 {
            // (the game's close began: a writer started after it writes nothing)
            shared.closing.store(true, std::sync::atomic::Ordering::Relaxed);
            shared.state().stopped = true;
        }
        writers.0.retain(|w| w.strong_count() > 0);
        writers.0.push(Arc::downgrade(&shared));
        Some(TrustSaver { jobs, done, pending: 0, shared })
    }
}

/// A mod's copy as the loader's record of the trust file's changes names it: its id and its `"from"`.
fn copy_key(id: &str, from: &str) -> String {
    format!("{id}\n{from}")
}

/// How many times a change of the trust file waits for the profile's edit lock (the disk's wait each, 500 ms on the
/// system's) before it is said not kept.
const TRUST_TRIES: u32 = 20;

/// Whether the mod's entry in the trust file (`text`) is another copy's than the change's and than the one the file named
/// when the change's copy was bound: the mod was replaced since, and that copy's entry is not this change's to make
/// (a change of the copy that was is made already, or no longer the profile's). The entry of the copy the file named
/// then is this copy's to take over, as ever: the first grant after an update.
fn replaced_copy(text: &[u8], job: &TrustJob) -> bool {
    let Some(l) = ModsList::parse(text).ok() else { return false };
    let Some(e) = l.entry(&job.id) else { return false };
    let now = e.string("from").flatten();
    let replaced = now.as_deref() != Some(job.from.as_str()) && job.file_from.as_ref() != Some(&now);
    if replaced {
        log(&format!(
            "mods: {}: {}: its entry in the trust file is another copy's now (the mod was replaced): left as it is",
            job.id, job.key
        ));
    }
    replaced
}

/// A profile entry's `"unasked"` and `"takenBack"` set as `e` has them, an empty list's key taken out (#4048).
pub(super) fn put_extras(m: &mut list::ListMod, e: &GrantExtras) {
    for (key, value) in [("unasked", &e.unasked), ("takenBack", &e.taken_back)] {
        match value {
            Some(v) => m.set_raw(key, v.clone()),
            None => m.extra.retain(|x| x.key != key),
        }
    }
}

/// The `"granted"` list a change makes of the mod's entry as the file holds it now (`text`): its names, less those the
/// change took back from `before`, and those it added to `before` after them. A name it left as it was stays as the
/// file has it: one another program took away meanwhile is not put back.
fn granted_now(text: Option<&[u8]>, job: &TrustJob) -> String {
    let (before, wanted) = (trust::names(&job.before), trust::names(&job.value));
    let now = text
        .and_then(|t| ModsList::parse(t).ok())
        .and_then(|l| trust::entry(&l, &job.id, &job.from).and_then(|e| e.raw("granted")).map(trust::names))
        .unwrap_or_default();
    let mut out: Vec<String> = now.into_iter().filter(|n| wanted.contains(n) || !before.contains(n)).collect();
    for n in wanted {
        if !before.contains(&n) && !out.contains(&n) {
            out.push(n);
        }
    }
    serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
}

/// One change of the trust file made ([`TrustJob`]), off the frame: a confined game's asked of the builder (it cannot
/// write the file; the builder takes the edit lock itself), else written in place under the profile's edit lock, waited
/// for up to `tries` times, and the builder asked when the write is refused, once the lock is let go. No write and no
/// request to the builder starts once the close has stopped them. What came of it, and the file as it was left under
/// the lock ([`TrustSeen`]).
fn trust_save(disk: &dyn Disk, job: &TrustJob, tries: u32, state: &TrustShared) -> (TrustSaved, TrustSeen) {
    let builder = || {
        // (the close stopped changes: no request to the builder starts either)
        if !state.admits_now() {
            return TrustSaved::Not;
        }
        // (named for the copy the loader found: the builder makes it only while that is the profile's copy, under its
        // lock, since the mod may be replaced between the check below and its write)
        match host_sys::files::trust_set(&job.id, &job.key, &job.value, &job.from) {
            Some(host_sys::files::TrustSet::Kept) => TrustSaved::Kept,
            Some(host_sys::files::TrustSet::Replaced) => {
                log(&format!(
                    "mods: {}: {}: the profile's copy of the mod is another now (it was replaced): left as it is",
                    job.id, job.key
                ));
                TrustSaved::Stale
            }
            Some(host_sys::files::TrustSet::Not) | None => TrustSaved::Not,
        }
    };
    if job.confined {
        // (a confined game reads the file, and never writes it: the builder is not asked for a copy the file no longer
        // names; one replaced after this check the builder finds itself, under the lock)
        if disk.read(&job.path, list::LIST_MAX - 1).is_ok_and(|t| replaced_copy(&t, job)) {
            return (TrustSaved::Stale, None);
        }
        return (builder(), None);
    }
    let Some(dir) = job.path.parent() else { return (TrustSaved::Not, None) };
    for attempt in 0..tries {
        // (the game closing: one try, no more waits)
        if attempt > 0 && state.closing.load(std::sync::atomic::Ordering::Relaxed) {
            return (TrustSaved::Not, None);
        }
        let Some(lock) = disk.edit_lock(dir) else {
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        };
        // (a file that cannot be read, one too large for its readers among them, is left as it is: never taken as
        // none and written over with this one entry)
        let text = match disk.read(&job.path, list::LIST_MAX - 1) {
            Ok(t) => Some(t),
            Err(DiskError::Missing) => None,
            Err(why) => {
                log(&format!("mods: {}: {} not kept: {} cannot be read ({why})", job.id, job.key, job.path.display()));
                return (TrustSaved::Not, None);
            }
        };
        if text.as_deref().is_some_and(|t| replaced_copy(t, job)) {
            return (TrustSaved::Stale, Some(text));
        }
        let value = if job.key == "granted" { granted_now(text.as_deref(), job) } else { job.value.clone() };
        let out = match trust::edit(text.as_deref(), &job.id, &job.from, &job.key, &value) {
            Ok(out) => out,
            Err(why) => {
                log(&format!("mods: {}: {} not kept in {} ({why})", job.id, job.key, job.path.display()));
                return (TrustSaved::Not, Some(text));
            }
        };
        // (the close stopped new writes: the process is ending, and nothing starts writing now; one started is
        // waited for by the close until the file is whole again)
        if !state.begin_write() {
            return (TrustSaved::Not, Some(text));
        }
        let written = disk.write_in_place(&job.path, out.as_bytes());
        if written {
            // (under way until the change is done: the close counts it with its write)
            return (TrustSaved::Kept, Some(Some(out.into_bytes())));
        }
        // (refused, the file as it was: no longer under way, and the builder asked once the lock is let go)
        state.refused();
        drop(lock);
        return match builder() {
            TrustSaved::Not => (TrustSaved::Not, Some(text)),
            saved => (saved, None),
        };
    }
    log(&format!(
        "mods: {}: {}: the profile's edit lock stayed held by another program: not kept in {}",
        job.id,
        job.key,
        job.path.display()
    ));
    (TrustSaved::Not, None)
}

/// Whether a folder in the mods folder sits where its id says: a folder in an owner's folder is at
/// `mods/<owner>/<name>/` of its id (or deeper, as emulators keep folders of folders); a folder directly in the mods
/// folder may hold any id. Byte for byte: ids are lower case, and so are the folders the launcher makes.
#[must_use]
pub fn folder_matches(rel: &str, id: &str) -> bool {
    if !rel.contains('/') {
        return true;
    }
    rel.len() >= id.len()
        && rel.ends_with(id)
        && (rel.len() == id.len() || rel.as_bytes()[rel.len() - id.len() - 1] == b'/')
}

/// An unconverted patch set: its parent folder is `exefs_patches` (any case). The walk already required a patch file
/// there, and the row has no `exefs/` of its own, so the build has not listed it.
fn unconverted_patch_set(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("exefs_patches"))
}

impl Loader {
    /// Why a player's script is not started in this game: the sandbox's own reason when it gave one (what was not
    /// confined and what lets it), else the general one.
    fn held_text(&self) -> String {
        let why = (self.cfg.held_why)();
        if why.trim().is_empty() {
            "the game is not confined (its sandbox could not confine it, or was not asked to: the log's sandbox lines say which), and a mod's script runs only in a confined game, or with HOS_SANDBOX=0".to_owned()
        } else {
            format!("{} (or HOS_SANDBOX=0, unconfined: the player's own choice)", why.trim())
        }
    }

    /// The profile's switches and order written by `sink` from now on, not by the loader (the builder's `set_mods`, when
    /// the game has a channel to it): the profile is the builder's to write while it holds it.
    pub fn set_list_sink(&mut self, sink: ListSink) {
        self.list_sink = Some(sink);
    }

    /// A loader with nothing found yet.
    #[must_use]
    pub fn new(cfg: LoaderConfig) -> Self {
        let natives = cfg.native.iter().map(|def| Native { def, instance: None, id: None }).collect();
        let watch = Watch::new(Mode::from_switch((cfg.switch)("HOS_MODS_WATCH").as_deref()));
        let list = ModsList::default();
        Loader {
            cfg,
            list_sink: None,
            profile_moved: Vec::new(),
            found: Vec::new(),
            rows: Vec::new(),
            natives,
            list,
            trust: ModsList::default(),
            trust_path: None,
            trust_whole: true,
            list_bad: false,
            unsaved: false,
            trust_saver: None,
            trust_failed: Vec::new(),
            trust_queued: Vec::new(),
            trust_seq: 0,
            synced: Vec::new(),
            granted_now: Vec::new(),
            extras_now: Vec::new(),
            want_start: false,
            switch_dirty: false,
            reshade_from: Vec::new(),
            reshade_changed: false,
            textures_from: Vec::new(),
            textures_changed: false,
            files_from: Vec::new(),
            stale_files: Vec::new(),
            restart_note: &crate::services::restart_note::RESTART_NOTE,
            swept: Vec::new(),
            held: Vec::new(),
            reverted: Vec::new(),
            archives: SharedArchives::new(),
            not_added: BTreeSet::new(),
            tab: TabHandle::default(),
            tab_dirty: true,
            edits_done: 0,
            pending_systems: Vec::new(),
            system_dev: false,
            watch,
            themes_seen: themes::Seen::default(),
            reload_key_was: false,
            scanned: false,
            start_rows: Vec::new(),
            removed_later: Vec::new(),
            pins_missing: Vec::new(),
            content_kept: Vec::new(),
            view_pass: None,
            content_waits: Vec::new(),
            staged_before: None,
            held_for_readers: Vec::new(),
            content_served: std::collections::BTreeSet::new(),
            content_locks: std::collections::BTreeMap::new(),
            schema_checked: false,
            layers_host: None,
            rebuilding: None,
            edits_waiting: Vec::new(),
            startup_failed: None,
            start_failures: Vec::new(),
            start_waiting: Vec::new(),
            start_sizes: None,
            #[cfg(test)]
            hold_only: None,
            offline: false,
            skipped: Vec::new(),
            resolved: Resolved::default(),
        }
    }

    /// A loader for a tool that reads what the game's next start would make of the mods (`Longshot.exe mod
    /// installed`, `mod resolve`), without the game: [`Loader::scan`] alone, the API features the game's build has not
    /// checked (the game knows them only when it runs). Give it a disk that writes nothing.
    #[must_use]
    pub fn offline(cfg: LoaderConfig) -> Self {
        let mut l = Self::new(cfg);
        l.offline = true;
        l
    }

    /// Every copy of a mod the start found, in the order it found them.
    #[must_use]
    pub fn copies(&self) -> Vec<FoundCopy<'_>> {
        (0..self.found.len())
            .map(|i| {
                let f = &self.found[i];
                FoundCopy {
                    id: &f.id,
                    path: &f.path,
                    rel: &f.rel,
                    package: f.package,
                    system: f.system,
                    native: f.native.is_some(),
                    manifest: f.manifest.as_deref(),
                    why: &f.why,
                    problem: f.problem.as_ref(),
                    left_out: f.ok() && self.copy_left_out(i),
                }
            })
            .collect()
    }

    /// The entries of the mods folders the start left out by their name (a `-` or `_` first, the player's way to keep a
    /// mod there off): each its path under its folder (`/` between parts) and why.
    #[must_use]
    pub fn skipped(&self) -> &[(String, String)] {
        &self.skipped
    }

    /// What the start's resolver was given and decided (empty before [`Loader::scan`]).
    #[must_use]
    pub fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    /// Hot reload's watch: what the inspector's Reload and the control bridge's `mod_reload` ask through
    /// ([`Watch::request`], any thread).
    #[must_use]
    pub fn watch(&self) -> Arc<Watch> {
        Arc::clone(&self.watch)
    }

    /// The Mods tab's handle: its snapshot and its edits, for the menu's thread.
    #[must_use]
    pub fn tab(&self) -> TabHandle {
        self.tab.clone()
    }

    /// Every row, in the list's order.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether the mod a switch of the build's table names ([`switch`]: its id) is on at this start: its patches'
    /// bytes are set then. A mod no longer in the mods folder is off, and so is a mod of the emulators' layout whose
    /// code the player has not accepted as it is now.
    #[must_use]
    pub fn switch_on(&self, id: &str) -> bool {
        self.row(id).is_some_and(|i| {
            let r = &self.rows[i];
            let taken = r.is_manifest() || (r.code_hash.is_some() && !r.asks);
            taken && r.start_enabled && r.held.is_none()
        })
    }

    fn row(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }

    /// A mod's manifest: the version chosen when it was, else the first copy found.
    #[must_use]
    pub fn manifest(&self, id: &str) -> Option<Arc<ModManifest>> {
        if let Some(i) = self.row(id)
            && let Some(c) = self.rows[i].chosen
        {
            return self.found[c].manifest.clone();
        }
        self.found.iter().find(|f| f.ok() && f.id == id).and_then(|f| f.manifest.clone())
    }

    /// Whether a mod loads (its files are served, its content module and script run): chosen by the resolver, and not
    /// off, broken, not loaded or held.
    #[must_use]
    pub fn loads(&self, id: &str) -> bool {
        self.row(id).is_some_and(|i| self.row_loads(&self.rows[i]))
    }

    /// [`Self::loads`] of a row in hand (no look-up by id).
    #[must_use]
    pub fn row_loads(&self, r: &Row) -> bool {
        if r.deferred.is_some() {
            return false;
        }
        if !r.is_manifest() {
            return r.start_enabled && r.held.is_none();
        }
        r.chosen.is_some() && !matches!(r.state, State::Off | State::Broken | State::NotLoaded | State::Held)
    }

    /// [`Self::manifest`] of a row in hand (no look-up by id).
    #[must_use]
    pub fn row_manifest(&self, r: &Row) -> Option<Arc<ModManifest>> {
        if let Some(c) = r.chosen {
            return self.found[c].manifest.clone();
        }
        self.found.iter().find(|f| f.ok() && f.id == r.id).and_then(|f| f.manifest.clone())
    }

    /// Whether the game runs its test mode (`--mod-tests`, `HOS_MOD_TESTS` set and not 0): the mods tested are the
    /// development mods it was given (`LONGSHOT_DEV_MODS`), each on, and granted what its manifest lists (of the unsafe
    /// tier only what the profile's trust file grants it); the profile's own mods are not looked at, its list is
    /// neither read nor written, and its trust file is read, never written.
    #[must_use]
    pub fn tests_on(&self) -> bool {
        tests_switch(self.cfg.switch)
    }

    /// The game's test mode's `k`-th tested mod (each mod that is not a system mod, in the list's order) and where it
    /// is: still starting, running (or its files loaded, with no script) with its folder, not started with why, or
    /// past the last.
    #[must_use]
    pub fn test_row(&self, k: usize) -> TestRow {
        let Some(r) = self.rows.iter().filter(|r| !r.system).nth(k) else { return TestRow::End };
        match r.state {
            State::Running | State::Content => TestRow::Started {
                id: r.id.clone(),
                root: r
                    .root
                    .clone()
                    .or_else(|| r.chosen.map(|c| self.found[c].path.clone()))
                    .unwrap_or_else(|| r.path.clone()),
            },
            State::Pending => TestRow::Starting,
            _ => TestRow::Failed {
                id: r.id.clone(),
                why: if r.why.is_empty() { "(no reason given)".into() } else { r.why.clone() },
            },
        }
    }

    /// The mods that load, in the list's order (the RomFS layers' order: a lower one wins a file).
    #[must_use]
    pub fn loading(&self) -> Vec<(&str, &Path)> {
        self.rows.iter().filter(|r| self.loads(&r.id)).map(|r| (r.id.as_str(), r.path.as_path())).collect()
    }

    /// The game languages each loading mod adds (its manifest's `gameLanguages`), in the list's order: what
    /// [`crate::game_languages::publish`] is given at the start.
    #[must_use]
    pub fn game_languages(&self) -> Vec<(String, Vec<crate::game_languages::GameLanguage>)> {
        self.rows
            .iter()
            .filter(|r| self.loads(&r.id))
            .filter_map(|r| {
                let m = self.row_manifest(r)?;
                (!m.game_languages.is_empty()).then(|| (r.id.clone(), m.game_languages.clone()))
            })
            .collect()
    }

    // ---- the start ----

    /// The start's finding part, which needs no main thread: `game_init` runs it on the host's main thread, after the
    /// RomFS index and before the guest's first instruction, so the mods' files are served from the game's first read
    /// and the Mods tab has rows before the first frame. The game folder's list carried into the user folder and the
    /// build's note written; the mods found, the list read, the system
    /// mods put first, the manifests resolved, the ExeFS patches' state read, and the tab's first snapshot published.
    /// Once: a second call does nothing.
    pub fn scan(&mut self) {
        if std::mem::replace(&mut self.scanned, true) {
            return;
        }
        if !self.cfg.safe_start {
            self.find_player_mods();
        }
        let player_mods = !self.rows.is_empty();
        self.scan_systems(player_mods);
        if self.rows.is_empty() && self.pending_systems.is_empty() {
            self.start_rows = Vec::new();
            self.publish_rows(None);
            return;
        }
        self.read_trust();
        for i in 0..self.rows.len() {
            self.rows[i].from = self.copy_from(i);
            self.rows[i].bound_from = self.entry_from(i);
        }
        self.read_state();
        if self.tests_on() {
            // (the game's test mode: every mod tested is on, its files and content module too, in a list of the
            // run's own; the system mods are put first after this, as configured)
            for r in &mut self.rows {
                r.enabled = true;
            }
        }
        self.put_systems();
        self.code_status();
        self.grant_accepted_code();
        self.resolve_scan();
        self.exefs_status();
        for r in &mut self.rows {
            r.start_enabled = r.enabled;
            // (the live switch too: a player's and a development mod's row is made off and the list or the run turns
            // it on, so its switch_on was still the made row's, and the first switch's pass stopped it)
            r.switch_on = r.enabled;
        }
        self.start_rows = self.rows.iter().map(|r| (r.id.clone(), self.row_key(r))).collect();
        self.publish_rows(None);
    }

    /// Each manifest mod's own code, as an ExeFS patch is (docs: `unsafe.md`): its hook sites (its `sites.toml`) and,
    /// when its `mod.toml` asks for `exefs`, its `exefs/` patch files ([`Loader::code_files`]). Hashed
    /// ([`code_hash`]), held back until the player accepts its warning (the hash kept as its `"accepted"` in the trust
    /// file; an observe-only mod's, [`Loader::observe_only`], asks nothing and has no warning), then held back whole
    /// until the game's build has its code as it is now: its sites in the build's
    /// `mod_sites.txt` with this hash, and each patch file in `exefs_patches.txt` under its id with its bytes' hash. A
    /// build that could not place its sites (not found in this game, or left out with why) holds it with the build's
    /// reason. A system mod's code is Longshot's own: never asked. Each row's [`Row::code_grants`] are made from the
    /// files its hash is. It writes nothing.
    fn code_status(&mut self) {
        let read = |name: &str, max: usize| {
            self.cfg
                .disk
                .read(&self.cfg.game_dir.join(name), max)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        };
        let sites_text = read(MOD_SITES_LIST, crate::services::hooks::HOOKS_LIST_MAX);
        let exefs_text = read(EXEFS_LIST, NOTE_MAX);
        let modules_text = read(MODULES_LIST, NOTE_MAX);
        let built: Vec<Vec<&str>> =
            sites_text.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t').collect()).collect();
        let patched: Vec<Vec<&str>> = exefs_text
            .lines()
            .chain(modules_text.lines())
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.split('\t').collect())
            .collect();
        // (the manifest mods first: a mod of the emulators' layout is left to a copy of its patches that brings them,
        // switched on and accepted, as the builder chooses: `game_files::code_mods::ordered`)
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        order.sort_by_key(|&i| !self.rows[i].is_manifest());
        // (each with why the build left its mod out whole, when it did)
        let mut brought: Vec<(String, Option<String>)> = Vec::new();
        // (every manifest mod's patches, on or not: an exefs_patches set one of them has is imported)
        let mut converted: Vec<String> = Vec::new();
        for i in order {
            if self.rows[i].system || !(self.rows[i].is_manifest() || self.plain_code_row(i)) {
                continue;
            }
            let files = self.code_files(i);
            if files.is_empty() {
                // (a patch set has no exefs/: its files, named as `mod import` writes them, in a manifest mod)
                if unconverted_patch_set(&self.rows[i].path) {
                    let tree = exefs::DiskTree(&*self.cfg.disk);
                    let set = code_mods::patch_set_files(&code_mods::InTree { tree: &tree, dir: &self.rows[i].path });
                    self.rows[i].copied = code_mods::patch_hash(&set).is_some_and(|h| converted.contains(&h));
                }
                continue;
            }
            let hash = code_hash(&files);
            let id = self.rows[i].id.clone();
            let plain = !self.rows[i].is_manifest();
            let patches = code_mods::patch_hash(&files);
            if !plain {
                converted.extend(patches.clone());
            }
            if plain && let Some((_, left)) = patches.as_ref().and_then(|h| brought.iter().find(|b| b.0 == *h)) {
                log(&format!("mods: {id}: another mod brings the same code (its converted copy): built with that one"));
                self.rows[i].copied = true;
                self.rows[i].held.clone_from(left);
                continue;
            }
            // (an observe-only mod's code asks nothing: its sites can only watch the game's own as events)
            let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
            let observe_only = self.observe_only(i, &names);
            let accepted = observe_only
                || self.trusted(&id).and_then(|e| e.string("accepted")).flatten().is_some_and(|a| a == hash);
            // (what a yes to this code grants, from these files: the Accept and the start's grant take it)
            let grants = if plain || observe_only {
                Vec::new()
            } else {
                self.manifest(&id).map(|m| code_grants(&m, &names)).unwrap_or_default()
            };
            // (why the build left it out whole: another mod's code needs its place)
            let whole = exefs::left_whole(&patched, &id, &files).filter(|_| accepted);
            // (never a development mod's: the builder does not see it)
            if !plain && accepted && self.rows[i].enabled && !self.rows[i].dev {
                brought.extend(patches.map(|h| (h, whole.clone())));
            }
            let mine: Vec<&Vec<&str>> = built.iter().filter(|f| f.len() >= 4 && f[0] == id && f[1] == hash).collect();
            let has_sites = files.iter().any(|(n, _)| n == "sites.toml");
            let sites_in = !has_sites || !mine.is_empty();
            let patches_in = files.iter().filter(|(n, _)| n.starts_with("exefs/")).all(|(n, b)| {
                let (file, fnv) = (&n[6..], format!("{:08x}", fnv32(b)));
                patched.iter().any(|f| f.len() >= 4 && f[0] == id && f[1] == file && f[2] == fnv)
            });
            // (the build's reason, for a mod whose sites it was given and could not place, or left out whole)
            let left = mine
                .iter()
                .find(|f| f[2] == "*" || f.last().is_some_and(|n| !n.is_empty()))
                .map(|f| (f[2] == "*", f.last().map_or("", |n| n.trim()).to_owned()));
            let r = &mut self.rows[i];
            r.observe_only = observe_only;
            r.asks = !accepted;
            r.code_hash = Some(hash);
            r.code_grants = grants;
            r.waits_build = accepted && !(sites_in && patches_in);
            // (left out whole for another mod's code: neither its script nor its files load, of either kind)
            if let Some(why) = whole {
                r.held = Some(why);
                r.fixed = true;
                continue;
            }
            // (a mod of the emulators' layout is not held: its RomFS files and cheats work without its code)
            if plain {
                continue;
            }
            // (its code is the start's: its switch never takes effect while the game runs)
            r.fixed = true;
            if r.asks {
                r.held = Some("its own code changes the game's code: it waits for the player to accept its warning in the Mods tab".into());
            } else if r.waits_build {
                r.held = Some(WAITS_BUILD.into());
            } else if let Some((whole, note)) = left {
                r.held = Some(if whole {
                    format!("the last build left its own hook sites out: {note}")
                } else {
                    format!("not available for your game version: {note}")
                });
            }
        }
    }

    /// At the start, before the grants are read (`resolve_scan`): a mod whose code is accepted as it is now and whose
    /// trust file entry lacks what that yes grants ([`Row::code_grants`]) was accepted in the Mods tab before the Accept
    /// granted it (#3316), and a required permission has no switch: granted it now, kept in the trust file
    /// ([`Loader::trust_grant`]), once. Not in a confined game (the builder refuses a grant added) or the test mode,
    /// nor while the game runs (a mod added then is granted at the next start).
    fn grant_accepted_code(&mut self) {
        if (self.cfg.sandboxed)() || self.tests_on() || !self.cfg.disk.writes() {
            return;
        }
        // (every mod due in one change of the file: the lock taken once, whatever their number)
        let due: Vec<TrustChange> = self
            .rows
            .iter()
            .filter(|r| !r.asks && !r.observe_only && !r.code_grants.is_empty())
            .filter_map(|r| {
                let hash = r.code_hash.clone()?;
                let had = trust::names(
                    &trust::granted(None, self.trusted(&r.id).and_then(|e| e.raw("granted"))).unwrap_or_default(),
                );
                let grants: Vec<String> = r.code_grants.iter().filter(|g| !had.contains(g)).cloned().collect();
                (!grants.is_empty()).then(|| TrustChange { id: r.id.clone(), hash, accept: false, grants })
            })
            .collect();
        if due.is_empty() {
            return;
        }
        for (c, kept) in due.iter().zip(self.trust_grant(&due)) {
            let how = match kept {
                Kept::No => continue,
                Kept::Written => "granted with that yes, as the Mods tab's Accept grants it",
                Kept::Already => "kept already, by another program since the start",
            };
            log(&format!("mods: {}: its code is accepted: {} {how}", c.id, c.grants.join(", ")));
        }
    }

    /// Whether row `i` is a player's mod of the emulators' layout in the profile's `mods/` that may bring code: the
    /// builder builds those it finds there (`code_mods::find`), never a development mod's folder or one whose
    /// `mod.toml` cannot be read.
    fn plain_code_row(&self, i: usize) -> bool {
        let r = &self.rows[i];
        matches!(r.kind, RowKind::Files { exefs: true, .. }) && !r.dev && !has_manifest_file(&*self.cfg.disk, &r.path)
    }

    /// Whether row `i`, a manifest mod with code files `files` (names), is observe-only (`mods_stamp::observe_only` of
    /// them and its `mod.toml`'s permissions: the builder's rule too).
    fn observe_only(&self, i: usize, files: &[String]) -> bool {
        self.manifest(&self.rows[i].id).is_some_and(|m| {
            mods_stamp::observe_only(files, &m.permissions.iter().map(ToString::to_string).collect::<Vec<_>>())
        })
    }

    /// A manifest mod's code files (`code_mods::code_files`, the builder's rule too): its `sites.toml`, and when its
    /// manifest asks for `exefs` a folder's or a pin's ExeFS patches and code modules (never a package's:
    /// `code_mods::exefs_read`).
    fn code_files(&self, i: usize) -> Vec<(String, Vec<u8>)> {
        let r = &self.rows[i];
        if !r.is_manifest() {
            let tree = exefs::DiskTree(&*self.cfg.disk);
            return code_mods::plain_code(&code_mods::InTree { tree: &tree, dir: &r.path });
        }
        let place = match r.kind {
            RowKind::Manifest { package: true } => code_mods::Place::Package,
            _ if self.pinned(&r.path) => code_mods::Place::Pin,
            _ => code_mods::Place::Folder,
        };
        let exefs = code_mods::exefs_read(place) && self.manifest(&r.id).is_some_and(|m| m.lists(Permission::Exefs));
        if place != code_mods::Place::Package {
            return folder_code_files(&*self.cfg.disk, &r.path, exefs);
        }
        let Ok(p) = self.cfg.packages.open(&r.path) else { return Vec::new() };
        code_mods::code_files(&PackageRead(&*p), exefs)
    }

    /// Whether the Mods tab can accept a mod's code: the game writes the trust file (it is not confined), or the
    /// builder's channel asks the player for it.
    #[must_use]
    pub fn accepts_here(&self) -> bool {
        !(self.cfg.sandboxed)() || self.cfg.trust_request.is_some()
    }

    /// The player accepted a mod's code warning (the Mods tab, op 4): its hash kept in the trust file, and what that yes
    /// grants ([`Row::code_grants`], made from the same files as the hash) with it, in one change of the file
    /// ([`Loader::trust_grant`]). A confined game asks the builder; one that cannot write the file keeps the yes and the
    /// grant for this run. Its code is fixed at the start, so the mod stays held until the game is built with its sites
    /// and started again.
    fn accept(&mut self, services: &mut Services, id: &str) {
        let Some(i) = self.row(id) else { return };
        let Some(hash) = self.rows[i].code_hash.clone().filter(|_| self.rows[i].asks) else { return };
        if (self.cfg.sandboxed)() {
            match self.cfg.trust_request {
                Some(ask) if ask(id, "accepted", &hash) => {
                    log(&format!("mods: {id}: its code's acceptance asked of the builder ({hash})"));
                }
                _ => log(&format!("mods: {id}: the confined game cannot keep a yes to its code: {ACCEPT_ELSEWHERE}")),
            }
            return;
        }
        // (what the yes grants, from the files the hash is: no switch on the page grants a required permission, and the
        // code is not asked for again)
        let grants = self.rows[i].code_grants.clone();
        let change = TrustChange { id: id.to_owned(), hash: hash.clone(), accept: true, grants: grants.clone() };
        let kept = self.trust_grant(std::slice::from_ref(&change)) != [Kept::No];
        log(&format!(
            "mods: {id}: the player accepted its code's warning ({hash}){}{}: its code goes into the game when the game is built again",
            if grants.is_empty() { String::new() } else { format!(", granting {}", grants.join(", ")) },
            if kept { "" } else { ", for this run" }
        ));
        let grants: Vec<ManifestPermission> = grants.iter().filter_map(|g| ManifestPermission::parse(g)).collect();
        services.perms.get_mut().accepted(id, &grants);
        let r = &mut self.rows[i];
        r.asks = false;
        r.waits_build = true;
        if r.held.is_some() {
            r.held = Some(WAITS_BUILD.into());
        }
        if r.state == State::Held {
            r.set(State::Held, WAITS_BUILD);
        }
    }

    /// The start's RomFS layers (`content::layers`), published whole before the game's first open: each mod that
    /// loads with files to serve is a layer, in the list's order (a mod lower in it wins a file two mods have; an
    /// archive several mods ship is served as one, each file inside it from the mod that changed it). A
    /// layer's files are its content stage's outputs (their `romfs/`, [`Loader::content_stage`]) and then its own
    /// `romfs` folder's files and folders; a folder named as an archive (its name ends in `.zs`) holds member files
    /// instead. Links are left out (a mod's files are its own folder's; two links back up made the C's walk endless).
    /// A package that loads with RomFS or patch files is unpacked into the cache first (its folder is the one its
    /// start uses then). Nothing is published when no mod has files. How many files were added. After
    /// [`Loader::scan`] (and the content stage); `game_init` publishes [`content::layers::LAYERS`], tests a table of
    /// their own.
    ///
    /// With `rom` (the player's game and the host's files), the merged-file step ([`content::merge`]) makes the files
    /// of the layers' parts and serves them in the place of the files they are made of: each layer's member files, its
    /// typed patches (its `patches/` folder and its stage's), its stage's new packs. Without it the parts are not
    /// applied. With `sizes` (the host's sizes and the cache folder), the resource size table is then fitted to the
    /// files served ([`content::layers::Builder::fit_sizes`]) before the table is published.
    pub fn publish_layers(
        &mut self,
        layers: &content::layers::Layers,
        rom: Option<&dyn content::merge::Rom>,
        sizes: Option<(&dyn content::restbl::SizeHost, &std::path::Path)>,
    ) -> usize {
        // (hot reload: the layers may be rebuilt while the game runs, and the game's opens are noted for the map's
        // reload; not in the game's test mode, at a safe start or with HOS_MODS_WATCH=0)
        if self.watches() {
            layers.enable_rebuilds();
        }
        let mut b = layers.builder();
        let sources = self.layer_sources();
        let (files, layer, merged, archives) =
            build_layers(self.cfg.disk.as_ref(), &self.cfg.cache_dir, &sources, None, &mut b, rom);
        self.files_from = self.files_sources();
        self.archives = archives;
        self.not_added = merged.as_ref().map(|m| m.not_added.clone()).unwrap_or_default();
        // Read-time pack fixes can leave interrupted writes even without file mods.
        if layer == 0
            && let Some(rom) = rom
        {
            content::merge::sweep_temps(rom, &self.cfg.cache_dir.join(content::merge::FILES_DIR));
        }
        if layer == 0 && sizes.is_some() {
            // (the game reads its own size table: what a mod switched on later is checked against)
            self.start_sizes = Some(None);
        }
        if layer > 0 {
            if let Some((host, cache_dir)) = sizes {
                let fit = b.fit_sizes(host, cache_dir);
                self.start_sizes = Some(fit.and_then(|f| f.table));
            }
            b.publish();
            // (the made files no mod that is on uses now, oldest first, while there are too many)
            if let (Some(rom), Some(m)) = (rom, merged) {
                content::merge::sweep(rom, &self.cfg.cache_dir, &m.used, content::merge::FILES_MAX);
                self.sweep_content();
            }
            // (the scan published the tab before the layers existed: the archive sentences are in this snapshot.
            // A rebuild while the game runs takes in the archives it serves, and the tab is published later, with the
            // services)
            self.publish_rows(None);
        }
        files
    }

    /// Where each loading mod's layer comes from, in the list's order: what [`build_layers`] reads of the rows, taken on
    /// the main thread so the layers can be built off it. A package with files is unpacked here, once.
    fn layer_sources(&mut self) -> Vec<LayerSource> {
        (0..self.rows.len()).filter_map(|i| self.layer_source(i)).collect()
    }

    /// Where row `i`'s layer comes from (see [`Loader::layer_sources`]); `None` when it does not load.
    fn layer_source(&mut self, i: usize) -> Option<LayerSource> {
        if !self.loads(&self.rows[i].id) {
            return None;
        }
        self.row_source(i)
    }

    /// [`Loader::layer_source`] whether or not the row loads now (a mod switched off whose files are still served):
    /// `None` when its folder is gone.
    fn row_source(&mut self, i: usize) -> Option<LayerSource> {
        if self.rows[i].gone {
            return None;
        }
        let r = &self.rows[i];
        let switched = r.live && !r.system && self.has_files(r);
        let content = r.content_out.clone();
        let base = self.files_root(i);
        // (the game language the run is played in, when this mod adds it)
        let language = crate::game_languages::active().filter(|a| a.mod_id == self.rows[i].id);
        Some(LayerSource { id: self.rows[i].id.clone(), switched, content, base, language })
    }

    /// Whether the row's `reshade/` folder gives presets now: a mod of the player's that loads (and is not on its way
    /// off) and lists `gfx.shader` (its shaders run on the GPU). A script mod's also needs the player's grant of it, as
    /// its script does, and not to wait for one or be unable to start; a mod with no script is asked nothing.
    fn gives_presets(&self, r: &Row) -> bool {
        !r.id.starts_with("system/")
            && !r.gone
            && matches!(r.kind, RowKind::Manifest { .. })
            && self.row_loads(r)
            && !r.turning_off
            && self.row_manifest(r).is_some_and(|m| {
                m.lists(Permission::GfxShader)
                    && (!m.has_script() || (r.shader_granted && !matches!(r.state, State::Waits | State::Cannot)))
            })
    }

    /// Each script mod's grant of `gfx.shader` now (its presets' [`Self::gives_presets`]): true when one changed.
    fn note_shader_grants(&mut self, services: &Services) -> bool {
        let mut changed = false;
        for i in 0..self.rows.len() {
            let wants =
                self.row_manifest(&self.rows[i]).is_some_and(|m| m.has_script() && m.lists(Permission::GfxShader));
            if !wants {
                continue;
            }
            let shader = ManifestPermission::Plain(Permission::GfxShader);
            // (what it holds: the player's yes, or a quiet mod's given without asking)
            let granted =
                self.row_manifest(&self.rows[i]).is_some_and(|m| services.perms.borrow().granted_for(&m).has(&shader));
            changed |= std::mem::replace(&mut self.rows[i].shader_granted, granted) != granted;
        }
        changed
    }

    fn reshade_sources(&self) -> Vec<(String, PathBuf)> {
        self.rows.iter().filter(|r| self.gives_presets(r)).map(|r| (r.id.clone(), r.path.clone())).collect()
    }

    /// Whether the presets are to be read again since [`Loader::reshade_packs`]: a mod that gives them was switched,
    /// or a watched `reshade/` folder changed. Asked once a change.
    pub fn take_reshade_changed(&mut self) -> bool {
        std::mem::take(&mut self.reshade_changed)
    }

    /// The `reshade/` folders of the mods that give presets now, in the Mods tab's order: for
    /// [`crate::reshade::list`]. A folder that cannot be read whole, or is past [`crate::reshade`]'s limits, keeps its
    /// mod's pack of `before` (the list's now), when it has one.
    pub fn reshade_packs(&mut self, before: &[crate::reshade::Pack]) -> Vec<crate::reshade::Pack> {
        self.reshade_from = self.reshade_sources();
        let mut out = Vec::new();
        for i in 0..self.rows.len() {
            let id = self.rows[i].id.clone();
            if !self.gives_presets(&self.rows[i]) {
                continue;
            }
            let Some(c) = self.rows[i].chosen else { continue };
            let root = if !self.found[c].package {
                self.found[c].path.clone()
            } else if let Some(root) = self.rows[i].root.clone() {
                root
            } else {
                let Ok(p) = self.cfg.packages.open(&self.found[c].path) else { continue };
                if !p.names().iter().any(|n| n.starts_with("reshade/")) {
                    continue;
                }
                match self.unpack(c) {
                    Ok(root) => {
                        self.rows[i].root = Some(root.clone());
                        root
                    }
                    Err(why) => {
                        keep_presets(&mut out, before, &id, &why);
                        continue;
                    }
                }
            };
            match reshade_files(&*self.cfg.disk, &root) {
                Ok(files) if files.is_empty() => {}
                Ok(files) => out.push(crate::reshade::Pack { mod_id: id, files }),
                Err(why) => keep_presets(&mut out, before, &id, &why),
            }
        }
        out
    }

    /// The mods that load and list `gfx.textures` (texture packs, recipes), in the Mods tab's order, each with its
    /// folder (a package's unpacked once, when it holds a `textures/` folder or a `recipe.json`): for
    /// [`crate::textures::start`].
    pub fn texture_packs(&mut self) -> Vec<crate::textures::Pack> {
        self.textures_from = self.texture_sources();
        let mut out = Vec::new();
        for i in 0..self.rows.len() {
            let id = self.rows[i].id.clone();
            if !self.gives_textures(&self.rows[i]) {
                continue;
            }
            let Some(c) = self.rows[i].chosen else { continue };
            let root = if !self.found[c].package {
                self.found[c].path.clone()
            } else if let Some(root) = self.rows[i].root.clone() {
                root
            } else {
                let Ok(p) = self.cfg.packages.open(&self.found[c].path) else { continue };
                if !p.names().iter().any(|n| n.starts_with("textures/") || n == content::textures::recipe::FILE) {
                    continue;
                }
                match self.unpack(c) {
                    Ok(root) => {
                        self.rows[i].root = Some(root.clone());
                        root
                    }
                    Err(why) => {
                        warn(&format!("mods: {id}: its textures are not used: {why}"));
                        continue;
                    }
                }
            };
            out.push(crate::textures::Pack { id, root });
        }
        out
    }

    /// Whether the row is a texture pack or a recipe that is on now.
    fn gives_textures(&self, r: &Row) -> bool {
        matches!(r.kind, RowKind::Manifest { .. })
            && !r.gone
            && !r.turning_off
            && self.row_loads(r)
            && self.row_manifest(r).is_some_and(|m| m.lists(Permission::GfxTextures))
    }

    fn texture_sources(&self) -> Vec<(String, PathBuf)> {
        self.rows.iter().filter(|r| self.gives_textures(r)).map(|r| (r.id.clone(), r.path.clone())).collect()
    }

    /// Whether the texture packs are to be read again since [`Loader::texture_packs`]: a pack was switched, added or
    /// removed, or a watched `textures/` folder changed. Asked once a change.
    pub fn take_textures_changed(&mut self) -> bool {
        std::mem::take(&mut self.textures_changed)
    }

    /// The folder a loading row's files are served from (its `romfs` and `patches` folders are in it), `None` when it
    /// has none. A package with RomFS or patch files is unpacked into the cache.
    fn files_root(&mut self, i: usize) -> Option<PathBuf> {
        match self.rows[i].kind {
            RowKind::Files { .. } => Some(self.rows[i].path.clone()),
            RowKind::NativeSystem(_) => None,
            RowKind::Manifest { .. } | RowKind::ScriptSystem => {
                let c = self.rows[i].chosen?;
                if !self.found[c].package {
                    Some(self.found[c].path.clone())
                } else if let Some(root) = self.rows[i].root.clone() {
                    Some(root)
                } else {
                    let p = self.cfg.packages.open(&self.found[c].path).ok()?;
                    if !p.names().iter().any(|n| package_file_served(n)) {
                        return None;
                    }
                    match self.unpack(c) {
                        Ok(root) => {
                            self.rows[i].root = Some(root.clone());
                            Some(root)
                        }
                        Err(why) => {
                            warn(&format!("mods: {}: its RomFS files are not served: {why}", self.rows[i].id));
                            None
                        }
                    }
                }
            }
        }
    }

    /// The start's part that needs the services, at the first acquire phase: each manifest mod's settings declared (a
    /// native one's), its grants listed and its manifest given, and each mod the scan chose with code prepared to
    /// start (a script starts at the next frames, one a frame, in load order). Runs [`Loader::scan`] first when it has
    /// not run.
    pub fn start(&mut self, main: &MainThread, services: &mut Services) {
        self.scan();
        // (the build's list of the mods' own sites: their slots, for longshot/hooks)
        if self.rows.iter().any(|r| r.code_hash.is_some()) {
            let n = services.sites_read(&self.cfg.game_dir.join(MOD_SITES_LIST));
            log(&format!("mods: the build's list of the mods' own hook sites: {n} line(s)"));
        }
        for i in 0..self.rows.len() {
            if !self.rows[i].is_manifest() {
                continue;
            }
            let id = self.rows[i].id.clone();
            if let RowKind::NativeSystem(k) = self.rows[i].kind {
                // (a native mod's settings: the game's own, its rows the menu's)
                let m = self.natives[k].def.manifest();
                let ver = Version::parse(&m.version, false).unwrap_or_default();
                let settings = services.settings.get_mut();
                settings.declare_native(&id, ver, &m.settings);
                // (a native mod switched off: its rows hidden until it starts)
                settings.set_shown(&id, self.rows[i].enabled);
            }
            let system = self.rows[i].system;
            self.list_grants(services, i, system);
            services.set_manifest(&ModId::new(id.as_str()), self.manifest(&id));
        }
        // (the content stage's declarations, made at game_init on its own services: the session's names)
        for (id, c) in &self.content_kept {
            services.content_added(id, c.clone());
        }
        services.content_not_added(self.not_added.clone());
        let mut pending: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.rows[i].state == State::Pending && self.rows[i].chosen.is_some())
            .collect();
        pending.sort_by_key(|&i| self.rows[i].load_order);
        for i in pending {
            self.prepare(main, services, i);
        }
        // (the start's count begins with what is ruled out already; the others are counted as each has its start)
        self.start_failures =
            (0..self.rows.len()).filter(|&i| self.start_failed(i)).map(|i| self.rows[i].id.clone()).collect();
        self.start_waiting =
            self.rows.iter().filter(|r| !r.system && r.state == State::Pending).map(|r| r.id.clone()).collect();
        self.note_loaded_without_code(main, services);
        self.publish(services);
        self.watch_begin();
    }

    /// The services told which mods are loaded with no code ([`State::Content`]: [`Services::loaded_in_run`]), after
    /// their manifests: the storage of each one that declares save flags is opened there, at its manifest's version.
    fn note_loaded_without_code(&self, main: &MainThread, services: &mut Services) {
        let ids = self
            .rows
            .iter()
            .filter(|r| r.is_manifest() && r.state == State::Content)
            .map(|r| ModId::new(r.id.as_str()))
            .collect();
        services.set_loaded_without_code(main, ids);
    }

    /// The player's mods: the profile's manual mods (its `mods/`), its source mods (the mod store's, as its list names
    /// them) and the development mods, one row per id.
    fn find_player_mods(&mut self) {
        if self.cfg.profile.is_none() && self.cfg.dev_mods.is_empty() {
            log("mods: no profile (LONGSHOT_PROFILE): no player's mods, the system mods alone");
            return;
        }
        if let Some(dir) = self.cfg.mods_dir() {
            if self.cfg.disk.kind(&dir) == Some(EntryKind::Dir) {
                self.find_mods(&dir, "", 0);
            }
            self.find_sources();
            self.find_pins();
            if self.rows.is_empty() {
                log(&format!(
                    "mods: none in {} (a mod: <name>/romfs, <name>/exefs, <name>/cheats, or a folder or package with mod.toml)",
                    dir.display()
                ));
            } else {
                log(&format!("mods: {} mods from the profile ({})", self.rows.len(), dir.display()));
            }
        }
        for dir in self.cfg.dev_mods.clone() {
            let before = self.rows.len();
            let rel = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if self.cfg.disk.kind(&dir) == Some(EntryKind::Dir) && !rel.is_empty() {
                self.find_mods(&dir, &rel, 1);
            }
            if self.rows.len() == before {
                warn(&format!(
                    "mods: {}: a development mod's folder (LONGSHOT_DEV_MODS) with no mod in it",
                    dir.display()
                ));
            }
            for r in &mut self.rows[before..] {
                r.dev = true;
                r.enabled = true;
            }
        }
        self.merge_ids();
    }

    /// The profile's entries checked: a manual mod's entry whose folder is not in `mods/`, and an entry of neither
    /// kind, are said in the log. A source mod (an entry with a version and a hash: [`source::Entry::Source`]) is not
    /// unpacked anywhere: `find_pins` reads it in place in the builder's mod store, at the folder its hash names;
    /// nothing of it is read from `modcache/`, which the game may write.
    fn find_sources(&mut self) {
        let Some(profile) = self.cfg.profile.clone() else { return };
        let Ok(text) = self.cfg.disk.read(&profile.join(profile_mods::FILE), list::LIST_MAX - 1) else { return };
        let Ok(l) = ModsList::parse(&text) else { return };
        for m in &l.mods {
            match source::Entry::of(m) {
                source::Entry::Manual { name } => {
                    let dir = profile.join(profile_mods::MODS).join(&name);
                    if self.cfg.disk.kind(&dir).is_none() {
                        warn(&format!("mods: {}: its folder mods/{name} is not in the profile", m.id));
                    }
                }
                // (a source mod is find_pins': the store read in place)
                source::Entry::Source { .. } => {}
                // (a system mod's entry, or a mod's the scan found, holds its switch alone: no more is needed)
                source::Entry::Bad(why) if !m.id.starts_with("system/") && !self.rows.iter().any(|r| r.id == m.id) => {
                    warn(&format!("mods: {}: the profile's entry is not a mod's: {why}", m.id));
                }
                source::Entry::Bad(_) => {}
            }
        }
    }

    /// The mods under `dir` (`code_mods::walk`, the builder's walk too): a folder with a manifest or of the
    /// emulators' layout is a row, a package with a manifest too, a name starting with `-` or `_` is left out and said.
    fn find_mods(&mut self, dir: &Path, rel: &str, depth: usize) {
        let disk = Arc::clone(&self.cfg.disk);
        let spots = code_mods::walk(&exefs::DiskTree(&*disk), dir, rel, depth);
        for s in spots {
            let (rel, dir) = (s.rel.as_str(), s.path.as_path());
            match s.what {
                code_mods::What::Off => {
                    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let parent = dir.parent().unwrap_or(dir);
                    log(&format!("mods: {}/{name} is off (its name starts with {})", parent.display(), &name[..1]));
                    self.skipped.push((s.rel.clone(), format!("its name starts with {}: left out", &name[..1])));
                }
                code_mods::What::Package => {
                    // (a package: a manifest mod when it holds mod.toml at its root; a plain .zip without one is no row)
                    let id = self.read_found(dir, rel, true);
                    if !id.is_empty() {
                        self.rows.push(Row::new(id, s.path.clone(), RowKind::Manifest { package: true }, false));
                    }
                }
                code_mods::What::Folder { manifest: has_manifest, romfs, exefs, cheats, patch_set } => {
                    let mut id = if has_manifest { Some(self.read_found(dir, rel, false)) } else { None };
                    if let Some(found_id) = &id {
                        // (a folder with a manifest brings no code by the emulator path: a manifest mod's code is the
                        // unsafe tier's, behind its own grant)
                        if exefs || cheats {
                            log(&format!(
                                "mods: {rel}: a folder with a manifest: its cheats are not run, and its exefs patches are its own code, \
                                 built in only when its manifest asks for exefs and the player accepted its warning"
                            ));
                        }
                        let broken = self
                            .found
                            .iter()
                            .rev()
                            .find(|f| &f.id == found_id)
                            .is_some_and(|f| !f.ok() && !f.misplaced);
                        if broken && romfs {
                            log(&format!(
                                "mods: {rel}: its mod.toml cannot be read: its romfs folder is served as an emulator mod's"
                            ));
                            id = None;
                        }
                    }
                    if disk.kind(&dir.join("native")) == Some(EntryKind::Dir) && id.is_some() {
                        warn(&format!(
                            "mods: {rel}: its native/ folder is not built: {}",
                            manifest::permission::NATIVE_GONE
                        ));
                    }
                    let row = match id {
                        Some(id) => Row::new(id, s.path.clone(), RowKind::Manifest { package: false }, false),
                        None => Row::new(
                            format!("local/{rel}"),
                            s.path.clone(),
                            RowKind::Files { romfs, exefs: exefs || patch_set, cheats },
                            true,
                        ),
                    };
                    self.rows.push(row);
                }
            }
        }
    }

    /// The profile's mods from sources (docs/dev/reference/mod-store.md): each entry of the list with a `"version"` and
    /// a `"hash"` and no `"path"`, read from the builder's mod store (`LONGSHOT_MOD_STORE`) through its record
    /// ([`crate::store_disk`]: the disk the game is given lays the store over the files), at the folder
    /// [`crate::store_disk::pin_dir`] names. A pin the store does not hold whole with that content hash is said and
    /// left out: the builder fetches it again at Play. A manual mod (`"path"`, in the profile's `mods/`) is the
    /// folders' scan's.
    fn find_pins(&mut self) {
        let Some(path) = self.cfg.list_path() else { return };
        let Ok(text) = self.cfg.disk.read(&path, list::LIST_MAX - 1) else { return };
        let Ok(list) = ModsList::parse(&text) else { return };
        let Some(store) = (self.cfg.switch)(crate::store_disk::SWITCH).filter(|s| !s.is_empty()) else {
            let n = list.mods.iter().filter(|e| matches!(source::Entry::of(e), source::Entry::Source { .. })).count();
            if n > 0 {
                log(&format!(
                    "mods: no mod store ({}): the profile's {n} source mods are left out, their entries kept",
                    crate::store_disk::SWITCH
                ));
            }
            return;
        };
        let store = PathBuf::from(store);
        let mut n = 0usize;
        for e in &list.mods {
            let Some((version, hash)) = code_mods::pin_wanted(
                e.raw("path").is_some(),
                e.string("version").flatten().as_deref(),
                e.string("hash").flatten().as_deref(),
            ) else {
                continue;
            };
            if self.rows.iter().any(|r| r.id == e.id) {
                continue;
            }
            let dir = code_mods::pin_dir(&store, &e.id, &version, &hash);
            if !has_manifest_file(&*self.cfg.disk, &dir) {
                log(&format!("mods: {} {version}: not in the mod store as the profile pins it: left out", e.id));
                continue;
            }
            let id = self.read_found(&dir, &e.id, false);
            if id != e.id {
                log(&format!("mods: {} {version}: the store's version is another mod ({id}): left out", e.id));
                continue;
            }
            self.rows.push(Row::new(id, dir, RowKind::Manifest { package: false }, false));
            n += 1;
        }
        if n > 0 {
            log(&format!("mods: {n} mods from the mod store {}", store.display()));
        }
    }

    /// A manifest's copy read (a folder's `mod.toml`, or a package's): its row's id (`local/<rel>` when it cannot be
    /// read), `""` for a `.zip` that is no package of a mod.
    fn read_found(&mut self, path: &Path, rel: &str, package: bool) -> String {
        let mut f = Found {
            id: String::new(),
            path: path.to_path_buf(),
            rel: rel.to_owned(),
            package,
            manifest: None,
            text: Vec::new(),
            why: String::new(),
            misplaced: false,
            system: false,
            native: None,
            problem: None,
        };
        let zip = rel.to_ascii_lowercase().ends_with(".zip");
        const NAME: &str = manifest::file::NAME;
        if package {
            match self.cfg.packages.open(path) {
                Err(_) if zip => return String::new(), // (an emulator mod's plain .zip: not the loader's to judge)
                Err(why) => f.why = format!("the package cannot be read: {why}"),
                Ok(p) => match p.manifest() {
                    Ok(false) if zip => return String::new(),
                    Ok(false) if p.read(manifest::file::OLD_NAME, MANIFEST_MAX).is_ok() => {
                        f.why = manifest::file::OLD_FORMAT.into();
                    }
                    Ok(false) => f.why = "the package has no mod.toml at its root".into(),
                    Err(why) => f.why = why.to_string(),
                    Ok(true) => match p.read(NAME, MANIFEST_MAX) {
                        Ok(t) => f.text = t,
                        Err(why) => f.why = format!("its {NAME} cannot be read: {why}"),
                    },
                },
            }
        } else {
            if has_manifest_file(&*self.cfg.disk, path) {
                match self.cfg.disk.read_inside(path, NAME, MANIFEST_MAX) {
                    Ok(t) => f.text = t,
                    Err(e) => f.why = format!("{NAME}: {e}"),
                }
            } else if self.cfg.disk.read_inside(path, manifest::file::OLD_NAME, MANIFEST_MAX).is_ok() {
                f.why = manifest::file::OLD_FORMAT.into();
            } else {
                f.why = "no mod.toml".into();
            }
        }
        if f.why.is_empty() {
            match manifest::parse_toml(&f.text, Reader::Player) {
                Err(e) => {
                    f.why = manifest_why(&e);
                    f.problem = Some(e);
                }
                Ok(m) if !package && !folder_matches(rel, &m.id) => {
                    f.why = format!(
                        "its folder mods/{} is not where its id {} goes: a mod in an owner's folder is at mods/<owner>/<name>/ of its id",
                        rel.chars().take(80).collect::<String>(),
                        m.id
                    );
                    f.problem = Some(manifest::ManifestError { field: "id", message: f.why.clone() });
                    f.misplaced = true;
                }
                Ok(m) => {
                    f.id.clone_from(&m.id);
                    f.manifest = Some(Arc::new(m));
                }
            }
        }
        if f.manifest.is_none() {
            f.id = format!("local/{rel}");
            warn(&format!("mods: {rel}: not a mod that can load: {}", f.why));
        }
        let id = f.id.clone();
        self.found.push(f);
        id
    }

    /// One row per manifest id: a folder wins over a package of its id (its files are the ones served), else the first
    /// found stands for it. Every copy stays found, for the resolver.
    fn merge_ids(&mut self) {
        // (a mod of the emulators' layout that brings code under an id a manifest mod has, `mods/foo` beside its
        // converted copy: the manifest mod is the one, as the builder reads them)
        let taken: Vec<String> = self.rows.iter().filter(|r| r.is_manifest() && !r.dev).map(|r| r.id.clone()).collect();
        let disk = Arc::clone(&self.cfg.disk);
        self.rows.retain(|r| {
            let tree = exefs::DiskTree(&*disk);
            let twin = !r.is_manifest()
                && !r.dev
                && taken.contains(&r.id)
                && !code_mods::plain_code(&code_mods::InTree { tree: &tree, dir: &r.path }).is_empty();
            if twin {
                log(&format!("mods: {}: another mod has its id (its converted copy): left out", r.id));
            }
            !twin
        });
        let mut out: Vec<Row> = Vec::with_capacity(self.rows.len());
        for r in std::mem::take(&mut self.rows) {
            let dup = if r.is_manifest() { out.iter().position(|o| o.is_manifest() && o.id == r.id) } else { None };
            match dup {
                None => out.push(r),
                Some(d) => {
                    // (one rule with the builder's: a folder replaces a package, else the first stays)
                    let place = |k: &RowKind| match k {
                        RowKind::Manifest { package: true } => code_mods::Place::Package,
                        _ => code_mods::Place::Folder,
                    };
                    if code_mods::replaces(place(&out[d].kind), place(&r.kind)) {
                        out[d] = r;
                    }
                }
            }
        }
        self.rows = out;
    }

    /// The `"from"` that binds the trust file's entry of row `i` to its copy (`trust::entry`), read by the game itself:
    /// a mod from the store by its record's source and its id (`code_mods::from_source`), a folder or a package by its
    /// content (`code_mods::from_content`). `None` for a system mod, a mod of the emulators' layout without code, and a
    /// pin whose record cannot be read: no entry counts for it.
    /// The `"from"` of the trust file's entry of row `i`'s id as the loader holds the file now ([`Row::bound_from`]).
    pub(super) fn entry_from(&self, i: usize) -> Option<Option<String>> {
        self.trust.entry(&self.rows[i].id).map(|e| e.string("from").flatten())
    }

    fn copy_from(&self, i: usize) -> Option<String> {
        let r = &self.rows[i];
        if r.system || !(r.is_manifest() || self.plain_code_row(i)) {
            return None;
        }
        if let Some(source) = self.cfg.disk.pin_source(&r.path) {
            return Some(code_mods::from_source(&r.id, &source));
        }
        if self.pinned(&r.path) {
            return None;
        }
        Some(match r.kind {
            RowKind::Manifest { package: true } => {
                let p = self.cfg.packages.open(&r.path).ok()?;
                code_mods::from_content(&PackageRead(&*p))
            }
            _ => code_mods::from_content(&code_mods::InTree { tree: &exefs::DiskTree(&*self.cfg.disk), dir: &r.path }),
        })
    }

    /// The `"from"` the trust file's entry of the mod `id` must name to count for the copy the loader found
    /// ([`Loader::copy_from`]): what the builder binds its own changes of the file to (`modtool::loading_mods`).
    #[must_use]
    pub fn from_of(&self, id: &str) -> Option<&str> {
        self.rows[self.row(id)?].from.as_deref()
    }

    /// The trust file's entry that counts for the mod `id` as loaded: the one bound to its copy (`trust::entry`).
    fn trusted(&self, id: &str) -> Option<&list::ListMod> {
        trust::entry(&self.trust, id, self.from_of(id)?)
    }

    /// The unsafe grants of the mod `id`'s copy last asked of the trust file and still on their way (the file may not
    /// hold them yet).
    fn granted_on_its_way(&self, id: &str) -> Option<String> {
        let copy = copy_key(id, self.from_of(id)?);
        self.trust_queued.iter().find(|(q, k, _, _)| *q == copy && k == "granted").map(|(_, _, v, _)| v.clone())
    }

    /// The trust file's unsafe grants the mod `id`'s copy is started with (JSON text): its entry in the file as last
    /// read whole, less what a change of them on its way takes away (the file may not show that yet); never what the
    /// change grants before the file holds it (the file read since may have none: the tools cleared it, BeanBot's L18).
    /// None while the last reading was not whole: the view kept from before may name a grant taken back since
    /// (BeanBot's L17), so the copy has none and is asked again.
    pub(super) fn saved_unsafe(&self, id: &str) -> Option<String> {
        if !self.trust_whole {
            return None;
        }
        let saved = self.trusted(id).and_then(|e| e.raw("granted"))?;
        let Some(asked) = self.granted_on_its_way(id) else { return Some(saved.to_owned()) };
        let asked = trust::names(&asked);
        let kept: Vec<String> = trust::names(saved).into_iter().filter(|n| asked.contains(n)).collect();
        Some(serde_json::to_string(&kept).unwrap_or_else(|_| "[]".into()))
    }

    /// The profile's `trust.json`, read at the scan: nothing of a file that is not a
    /// list. In the game's test mode too (read, never written): an unsafe permission is granted a tested mod only when
    /// the player granted it there.
    fn read_trust(&mut self) {
        self.trust_path = self.cfg.trust_path();
        let text = self.trust_path.as_ref().and_then(|p| self.cfg.disk.read(p, list::LIST_MAX - 1).ok());
        self.trust_seen(text.as_deref());
    }

    /// The trust file read again while the game runs, without the profile's edit lock (a builder's change, a change
    /// that never got the lock, a rescan): one that is not a list, or cannot be read, may be another program's write
    /// part way, and leaves the view as it was (taking every grant as none would skip a revocation made after it); one
    /// gone is none. The scan's reading ([`Self::read_trust`]) takes nothing of a file that is not a list.
    fn reread_trust(&mut self) {
        self.trust_path = self.cfg.trust_path();
        self.trust_whole = true;
        let Some(p) = self.trust_path.clone() else {
            self.trust = ModsList::default();
            return;
        };
        let why = match self.cfg.disk.read(&p, list::LIST_MAX - 1) {
            Err(DiskError::Missing) => {
                self.trust = ModsList::default();
                return;
            }
            Err(why) => why.to_string(),
            Ok(text) => match ModsList::parse(&text) {
                Ok(t) => {
                    self.trust = t;
                    return;
                }
                Err(why) => why.to_string(),
            },
        };
        // (kept for the comparisons of changes made from now on; a copy joining meanwhile is not granted from it)
        self.trust_whole = false;
        log(&format!(
            "mods: {} read again is not a list or cannot be read ({why}): the trust as last read is kept",
            p.display()
        ));
    }

    /// The loader's view of the trust file from its text (`None`: none, or not readable): nothing of one that is not a
    /// list. Taken from what a writer saw under the profile's edit lock where there is one, never a reading without
    /// it, which could find another program's write part way and take every grant as none.
    fn trust_seen(&mut self, text: Option<&[u8]>) {
        self.trust = ModsList::default();
        self.trust_whole = true;
        let (Some(p), Some(text)) = (&self.trust_path, text) else { return };
        match ModsList::parse(text) {
            Ok(t) => self.trust = t,
            Err(why) => log(&format!(
                "mods: {} is not a list ({why}): no mod's code is accepted and no unsafe permission granted from it",
                p.display()
            )),
        }
    }

    /// The profile's list read: the rows in its order (an id twice: its first entry counts), the others after it by name and
    /// on (a manifest mod it does not name: off, the player has not seen what it asks for).
    fn read_state(&mut self) {
        self.rows.sort_by_key(|a| a.id.to_ascii_lowercase());
        let Some(path) = self.cfg.list_path() else {
            self.put_last();
            self.sync_tab();
            return;
        };
        match self.cfg.disk.read(&path, list::LIST_MAX - 1) {
            Ok(text) => match ModsList::parse(&text) {
                Ok(l) => {
                    self.list = l;
                    log(&format!("mods: the list (the order and the switches) is {}", path.display()));
                }
                Err(why) => {
                    self.list_bad = true;
                    log(&format!(
                        "mods: {} is not a profile's list of mods ({why}): no switch of it is read (emulator mods are on, \
                         Longshot mods off, in the order of the folders' names) until the launcher writes the profile \
                         again (the Mods tab leaves it as it is)",
                        path.display()
                    ));
                }
            },
            Err(crate::disk::DiskError::Missing) => {
                log(&format!(
                    "mods: no list yet ({}): emulator mods are on and Longshot mods off, in the order of the folders' \
                     names",
                    path.display()
                ));
            }
            Err(e) => {
                self.list_bad = true;
                log(&format!("mods: {} is not a list of mods ({e})", path.display()));
            }
        }
        // (once the folders' mods are written down, one the list does not name was copied in since: off, in an
        // emulator's layout too, as a manifest mod's row is made)
        if self.list.recorded() {
            for r in &mut self.rows {
                if !r.is_manifest() && !r.dev && self.list.entry(&r.id).is_none() {
                    r.enabled = false;
                }
            }
        }
        let mut placed = 0;
        for e in &self.list.mods {
            if let Some(i) = (placed..self.rows.len()).find(|&i| self.rows[i].id == e.id) {
                let mut r = self.rows.remove(i);
                // (mod run's folder is on for its run, whatever the profile says of its id)
                r.enabled = e.enabled || r.dev;
                self.rows.insert(placed, r);
                placed += 1;
            }
        }
        self.put_last();
        self.sync_tab();
    }

    /// Whether the copy of `id` the start would take asks to load last: of the copies not left out for another
    /// ([`Loader::copy_left_out`]), the `pin`ned version, else the newest.
    fn asks_last(&self, id: &str, pin: Option<&str>) -> bool {
        let copies = (0..self.found.len())
            .filter(|&i| {
                let f = &self.found[i];
                f.id == id && !f.system && f.ok() && !self.copy_left_out(i)
            })
            .filter_map(|i| self.found[i].manifest.as_deref());
        let pin = pin.and_then(|v| Version::parse(v, false));
        let chosen = copies.filter(|m| pin.is_none_or(|p| m.version == p)).max_by_key(|m| m.version);
        chosen.is_some_and(|m| m.loads_last)
    }

    /// The rows that ask to load last moved below the others, each group keeping the list's order.
    fn put_last(&mut self) {
        for i in 0..self.rows.len() {
            let id = &self.rows[i].id;
            let pin = self.list.entry(id).and_then(|e| e.string("version")).flatten();
            self.rows[i].loads_last = self.rows[i].is_manifest() && self.asks_last(id, pin.as_deref());
        }
        self.rows.sort_by_key(|r| r.loads_last);
    }

    /// The system mods first in the tab's list, each on as `profile.json` says, else as its manifest does.
    fn put_systems(&mut self) {
        let systems = std::mem::take(&mut self.pending_systems);
        for (k, mut row) in systems.into_iter().enumerate() {
            let listed = self.list.entry(&row.id).map(|e| e.enabled);
            if let Some(on) = listed.filter(|_| !row.required) {
                row.enabled = on;
            } else if listed.is_none() && self.cfg.systems_off.iter().any(|id| *id == row.id.as_str()) {
                // (an opt-out from before the mod existed: kept, never published again unasked)
                row.enabled = false;
            }
            if row.required {
                row.enabled = true;
            }
            row.switch_on = row.enabled;
            self.rows.insert(k, row);
        }
        self.sync_tab();
    }

    fn sync_tab(&mut self) {
        self.synced = self.rows.iter().map(|r| (r.id.clone(), r.enabled)).collect();
    }

    /// Changes of the trust file's entries, each of a mod's copy (the one the loader found), made together under the
    /// profile's edit lock (the launcher's and the builder's), taken once, from the file as it is then, so another
    /// program's change since the start stays, and written once. Each [`TrustChange`]: with `accept`, its `hash` kept as
    /// the entry's `"accepted"`; without, the entry must hold `hash` already (else nothing for it: the yes was taken
    /// back, or the entry is another copy's). Then its `grants` of the unsafe tier added to the entry's `"granted"`, its
    /// other grants as they are. Never `profile.json`. What became of each, in order ([`Kept`]): none kept when nothing
    /// could be (a safe start or the test mode, no trust file, the lock held, a file that cannot be read, the write).
    fn trust_grant(&mut self, changes: &[TrustChange]) -> Vec<Kept> {
        let mut held = vec![Kept::No; changes.len()];
        let Some(p) = self.trust_path.clone().filter(|_| !self.cfg.safe_start && !self.tests_on()) else {
            return held;
        };
        let Some(lock) = p.parent().and_then(|dir| self.cfg.disk.edit_lock(dir)) else {
            log("mods: the profile's edit lock is held by another program: its trust file is not changed now");
            return held;
        };
        let mut text = match self.cfg.disk.read(&p, list::LIST_MAX - 1) {
            Ok(t) => Some(t),
            Err(DiskError::Missing) => None,
            Err(why) => {
                log(&format!("mods: {} cannot be read ({why}): nothing kept in it", p.display()));
                return held;
            }
        };
        // (the file as it is left under the lock: what was read, or what is written over it)
        let mut seen = text.clone();
        let mut changed = Vec::new();
        for (k, c) in changes.iter().enumerate() {
            let Some(from) = self.row(&c.id).and_then(|i| self.rows[i].from.clone()) else { continue };
            match trust_change(text.as_deref(), c, &from) {
                Ok(Some(t)) => {
                    text = Some(t.into_bytes());
                    changed.push(k);
                }
                // (kept already, by another program since the start: this run's view reads it)
                Ok(None) => held[k] = Kept::Already,
                Err(why) => log(&format!("mods: {}: not kept in {} ({why})", c.id, p.display())),
            }
        }
        if !changed.is_empty() {
            if text.as_deref().is_some_and(|t| self.cfg.disk.write_in_place(&p, t)) {
                seen = text;
                for k in changed {
                    held[k] = Kept::Written;
                }
            } else {
                log(&format!("mods: {} could not be written: asked again at the next start", p.display()));
            }
        }
        drop(lock);
        self.trust_seen(seen.as_deref());
        held
    }

    /// A yes (or a grant taken back) kept in the trust file, off the frame ([`TrustSaver`]): an unconfined game writes
    /// it in place under the profile's edit lock, a confined one cannot and asks the builder, which keeps a grant taken
    /// back and nothing else (its yes to the rest lasts this run). Made in the mod's entry of the copy the loader found,
    /// in the order asked; what came of it is said at a later frame ([`Loader::trust_answers`]).
    fn trust_keep(&mut self, id: &str, key: &str, value: &str, before: &str) {
        let Some(path) = self.trust_path.clone().filter(|_| !self.cfg.safe_start && !self.tests_on()) else { return };
        let Some(from) = self.row(id).and_then(|i| self.rows[i].from.clone()) else {
            log(&format!("mods: {id}: {key} not kept: no copy of it the trust file can name"));
            return;
        };
        let seq = self.trust_ask(&copy_key(id, &from), key, value);
        let job = TrustJob {
            path,
            id: id.to_owned(),
            from,
            key: key.to_owned(),
            value: value.to_owned(),
            before: before.to_owned(),
            file_from: self.row(id).and_then(|i| self.rows[i].bound_from.clone()),
            confined: (self.cfg.sandboxed)(),
            seq,
            follow_up: false,
        };
        self.trust_send(job);
    }

    /// A change of a copy's key asked: the newest on its way, with the next sequence.
    fn trust_ask(&mut self, copy: &str, key: &str, value: &str) -> u64 {
        self.trust_seq += 1;
        let seq = self.trust_seq;
        match self.trust_queued.iter_mut().find(|(q, k, _, _)| q == copy && k == key) {
            Some(q) => (q.2, q.3) = (value.to_owned(), seq),
            None => self.trust_queued.push((copy.to_owned(), key.to_owned(), value.to_owned(), seq)),
        }
        seq
    }

    /// A change of the trust file given to its writer (started at the first), or made here when there is none.
    fn trust_send(&mut self, job: TrustJob) {
        if self.trust_saver.is_none() {
            self.trust_saver = TrustSaver::start(Arc::clone(&self.cfg.disk));
        }
        let job = match &mut self.trust_saver {
            Some(s) => {
                s.shared.add();
                match s.jobs.send(job) {
                    Ok(()) => {
                        s.pending += 1;
                        return;
                    }
                    Err(e) => {
                        s.shared.done();
                        e.0
                    }
                }
            }
            None => job,
        };
        // (no thread for it: made here, the lock tried once, so the frame waits no longer than it did before)
        let (kept, seen) = trust_save(&*self.cfg.disk, &job, 1, &TrustShared::default());
        self.trust_saved(&job, kept, seen);
    }

    /// The close's grace for a write under way of this loader's writer (a test's, shorter than [`WRITE_STUCK`]).
    #[cfg(test)]
    pub(crate) fn trust_grace(&self, grace: std::time::Duration) {
        if let Some(s) = &self.trust_saver {
            s.shared
                .grace_ms
                .store(u64::try_from(grace.as_millis()).unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// [`trust_flush`] of this loader's writer alone (a test's: others run beside it): the changes not made by then.
    #[cfg(test)]
    pub(crate) fn trust_close(&self, wait: std::time::Duration) -> usize {
        self.trust_saver.as_ref().map_or(0, |s| s.shared.close(std::time::Instant::now() + wait))
    }

    /// What came of the trust file's changes made off the frame since the last ([`Loader::trust_keep`]).
    fn trust_answers(&mut self) {
        let Some(s) = &mut self.trust_saver else { return };
        let mut answered = Vec::new();
        while let Ok(a) = s.done.try_recv() {
            s.pending = s.pending.saturating_sub(1);
            answered.push(a);
        }
        for (job, kept, seen) in answered {
            self.trust_saved(&job, kept, seen);
        }
    }

    /// One change of the trust file made (`kept`) or not: the file read again. One not kept is logged, and the Mods tab
    /// says so while any mod's last change was not kept (a confined game's grant, which the builder refuses by design,
    /// is the log's alone: its yes lasts the run). Its value no longer counts as asked, unless a newer change of the mod
    /// is on its way: the next change is compared with the file.
    fn trust_saved(&mut self, job: &TrustJob, saved: TrustSaved, seen: TrustSeen) {
        let id = job.id.as_str();
        let copy = copy_key(id, &job.from);
        let at = self.trust_queued.iter().position(|(q, k, _, _)| *q == copy && *k == job.key);
        // (the newest asked of its copy's key: nothing of it waits now, and its next change is compared with the file)
        let newest = at.filter(|&i| self.trust_queued[i].3 == job.seq);
        if let Some(i) = newest {
            self.trust_queued.remove(i);
        }
        if saved == TrustSaved::Stale {
            // (a replacement's entry left as it is)
            self.trust_failed.retain(|f| f.0 != id);
        } else if saved == TrustSaved::Kept {
            // (said no longer once the file holds what the change asked for, below: one made behind a change not kept
            // makes only what it changed, and leaves that one's in the file)
        } else {
            log(&format!(
                "mods: {id}: the change of its unsafe permissions could not be kept in the trust file: it holds for this \
                 run, and the file keeps what it held"
            ));
            // (a confined game's widening is the builder's to refuse, by design: its yes lasts the run, as it says)
            let (before, wanted) = (trust::names(&job.before), trust::names(&job.value));
            let widens = before.iter().all(|n| wanted.contains(n));
            if !(job.confined && widens) {
                // (the permissions it changed, which the file may not hold as asked)
                let changed: Vec<String> = before
                    .iter()
                    .filter(|n| !wanted.contains(n))
                    .chain(wanted.iter().filter(|n| !before.contains(n)))
                    .cloned()
                    .collect();
                match self.trust_failed.iter_mut().find(|f| f.0 == id) {
                    Some(f) => {
                        for n in changed {
                            if !f.1.contains(&n) {
                                f.1.push(n);
                            }
                        }
                    }
                    None => self.trust_failed.push((id.to_owned(), changed)),
                }
            }
            // (a newer change of the copy is on its way, made from this one's value: one more after it, from what this one
            // was asked from to the latest, so what this one changed is made. Even when the latest is this one's list
            // again: each change after it makes only what it changed, never this one's change. One more at most: a change
            // made again and not kept is not made again in turn, else two failing behind each other never end. None in a
            // confined game, whose every change asks the builder for its whole list: the newest asks for the latest)
            if newest.is_none()
                && !job.follow_up
                && !job.confined
                && let Some(i) = at
            {
                let latest = self.trust_queued[i].2.clone();
                let seq = self.trust_ask(&copy, &job.key, &latest);
                let again = TrustJob {
                    path: job.path.clone(),
                    id: job.id.clone(),
                    from: job.from.clone(),
                    key: job.key.clone(),
                    value: latest,
                    before: job.before.clone(),
                    file_from: job.file_from.clone(),
                    confined: job.confined,
                    seq,
                    follow_up: true,
                };
                self.trust_send(again);
            }
        }
        // (the file as the writer left it under the lock; read again only when it saw none there)
        match seen {
            Some(text) => self.trust_seen(text.as_deref()),
            None => self.reread_trust(),
        }
        if saved == TrustSaved::Kept
            && let Some(at) = self.trust_failed.iter().position(|f| f.0 == id)
        {
            // (a change not kept earlier is said until the file holds what this one asks of the permissions it changed:
            // a grant another program added meanwhile, an Accept's exefs, is not one of them)
            let asked = trust::names(&job.value);
            let holds = trust::entry(&self.trust, id, &job.from)
                .and_then(|e| e.raw("granted"))
                .map(trust::names)
                .unwrap_or_default();
            let unmade: Vec<String> =
                self.trust_failed[at].1.iter().filter(|n| asked.contains(n) != holds.contains(n)).cloned().collect();
            if job.key != "granted" || unmade.is_empty() {
                self.trust_failed.remove(at);
            } else {
                log(&format!(
                    "mods: {id}: the trust file does not hold what was asked of {unmade:?}: an earlier change was not kept"
                ));
                self.trust_failed[at].1 = unmade;
            }
        }
        self.tab_dirty = true;
    }

    /// The rows' grants as the start read them given to the permissions service: `"granted"` with the trust file's,
    /// then the entry's `"unasked"` and `"takenBack"`.
    fn list_grants(&self, services: &mut Services, i: usize, system: bool) {
        let (id, e) = (&self.rows[i].id, &self.rows[i].listed_extras);
        let perms = services.perms.get_mut();
        perms.listed(id, self.rows[i].listed_granted.as_deref(), system);
        perms.listed_extras(id, e.unasked.as_deref(), e.taken_back.as_deref());
    }

    /// A grant of the player's (the prompt's yes, a switch on the mod's page): its `"granted"` list kept for every
    /// write from now on, and written now: the unsafe tier's in the trust file, the rest in `profile.json`, with the
    /// entry's `"unasked"` and `"takenBack"` (`extras`, [`crate::perms::Perms::extras_json`]).
    fn grants_save(&mut self, id: &str, all: &str, extras: GrantExtras) {
        match self.extras_now.iter_mut().find(|(g, _)| g == id) {
            Some(g) => g.1 = extras,
            None => self.extras_now.push((id.to_owned(), extras)),
        }
        let unsafe_now = trust::granted(None, Some(all)).unwrap_or_else(|| "[]".into());
        // (the last change asked of the trust file while one is on its way, which the file has not reached yet; else the
        // file)
        let had = match self.granted_on_its_way(id) {
            Some(v) => v,
            None => {
                trust::granted(None, self.trusted(id).and_then(|e| e.raw("granted"))).unwrap_or_else(|| "[]".into())
            }
        };
        if unsafe_now != had {
            self.trust_keep(id, "granted", &unsafe_now, &had);
        }
        let Some(json) = trust::granted(Some(all), None) else { return };
        match self.granted_now.iter_mut().find(|(g, _)| g == id) {
            Some(g) => g.1 = json,
            None => self.granted_now.push((id.to_owned(), json)),
        }
        self.write_state();
    }

    // ---- deciding ----

    /// One id, two copies: the folder at its id's place (`mods/<owner>/<name>/`) counts over every other; with none
    /// there, the id's copies must all be in one place (one folder, or packages, which are versions). Why none counts,
    /// when none does.
    fn copies_clash(&self, id: &str) -> Option<String> {
        let at_home =
            |f: &Found| f.ok() && !f.package && !f.system && f.rel.contains('/') && folder_matches(&f.rel, &f.id);
        let mut homes = 0;
        let mut a: Option<&Found> = None;
        let mut b: Option<&Found> = None;
        for f in self.found.iter().filter(|f| f.ok() && !f.system && f.id == id) {
            if at_home(f) {
                homes += 1;
            }
            match a {
                None => a = Some(f),
                Some(first) if b.is_none() && (!f.package || !first.package) => b = Some(f),
                _ => {}
            }
        }
        if homes == 1 {
            return None;
        }
        let (a, b) = (a?, b?);
        Some(format!(
            "two copies of {id} claim its id, mods/{} and mods/{}, and {}: neither loads (remove one)",
            a.rel,
            b.rel,
            if homes > 0 { "both are at its place" } else { "neither is at its place, mods/<owner>/<name>/" }
        ))
    }

    /// Whether copy `i` of its id is left out for another.
    fn copy_left_out(&self, i: usize) -> bool {
        let f = &self.found[i];
        if self.copies_clash(&f.id).is_some() {
            return true;
        }
        let at_home =
            |g: &Found| g.ok() && !g.package && !g.system && g.rel.contains('/') && folder_matches(&g.rel, &g.id);
        if self.found.iter().enumerate().any(|(j, g)| j != i && g.id == f.id && at_home(g)) {
            return !at_home(f);
        }
        let v = f.manifest.as_ref().map(|m| m.version);
        self.found[..i]
            .iter()
            .any(|g| g.ok() && g.id == f.id && f.package && g.package && g.manifest.as_ref().map(|m| m.version) == v)
    }

    fn resolve_with(&self, list: &[ListEntry<'_>], say: bool) -> (Vec<usize>, Resolution) {
        let mut idx = Vec::new();
        for i in 0..self.found.len() {
            let f = &self.found[i];
            if !f.ok() {
                continue;
            }
            let shadowed = self.copy_left_out(i);
            if shadowed && say && self.copies_clash(&f.id).is_none() {
                log(&format!(
                    "mods: {}: {} is left out ({})",
                    f.id,
                    f.rel,
                    if f.package {
                        "a package of the same id and version was found first"
                    } else {
                        "the copy at its id's place, mods/<owner>/<name>/, counts"
                    }
                ));
            }
            if !shadowed {
                idx.push(i);
            }
        }
        let installed: Vec<&ModManifest> =
            idx.iter().map(|&i| self.found[i].manifest.as_deref().expect("ok")).collect();
        let features: Vec<&str> = self.cfg.features.iter().map(String::as_str).collect();
        let input = resolve::Input {
            installed: &installed,
            list,
            longshot: self.cfg.longshot.unwrap_or(resolve::UNRELEASED),
            nightly: self.cfg.nightly,
            api: self.cfg.api,
            game_build: self.cfg.game_build.as_deref(),
            features: if self.offline { None } else { Some(&features) },
        };
        let r = resolve::resolve(&input);
        (idx, r)
    }

    /// The manifests resolved, with no service: each manifest row's pin and grants read, its state when it does not
    /// load, the resolver's choice and load order, and the rows with code marked to start ([`State::Pending`], prepared
    /// by [`Loader::start`]).
    fn resolve_scan(&mut self) {
        // (each manifest row listed: its pin and its grants, profile.json's merged with the trust file's unsafe ones)
        for i in 0..self.rows.len() {
            if !self.rows[i].is_manifest() {
                continue;
            }
            let entry = self.list.entry(&self.rows[i].id).cloned();
            self.listed_state(i, entry.as_ref());
        }
        let mut list = Vec::new();
        for i in 0..self.rows.len() {
            if !self.rows[i].is_manifest() {
                // (one of the emulators' layout is held only when the build left it out whole)
                if let Some(h) = self.rows[i].held.clone().filter(|_| self.rows[i].enabled) {
                    warn(&format!("mods: {}: not loaded: {h}", self.rows[i].id));
                    self.rows[i].set(State::Held, h);
                }
                continue;
            }
            let id = self.rows[i].id.clone();
            let any = self.found.iter().find(|f| f.id == id);
            if let Some(a) = any
                && a.ok()
                && let Some(clash) = self.copies_clash(&id)
            {
                warn(&format!("mods: {id}: not loaded: {clash}"));
                self.rows[i].set(State::Broken, clash);
                continue;
            }
            if let Some(a) = any.filter(|a| !a.ok()) {
                let why = a.why.clone();
                self.rows[i].set(State::Broken, why);
                continue;
            }
            if !self.rows[i].enabled {
                self.rows[i].set(State::Off, "");
                continue;
            }
            if let Some(h) = self.rows[i].held.clone() {
                warn(&format!("mods: {id}: not loaded: {h}"));
                self.rows[i].set(State::Held, h);
                continue;
            }
            list.push(i);
        }
        let entries: Vec<ListEntry<'_>> = list
            .iter()
            .map(|&i| ListEntry { id: &self.rows[i].id, enabled: true, version: self.rows[i].version.as_deref() })
            .collect();
        let (idx, out) = self.resolve_with(&entries, true);
        self.resolved = Resolved {
            installed: idx.iter().filter_map(|&i| self.found[i].manifest.clone()).collect(),
            list: entries.iter().map(|e| (e.id.to_owned(), e.version.map(str::to_owned))).collect(),
            result: out.clone(),
        };
        drop(entries);
        for o in &out.off {
            if let Some(i) = self.row(&o.id) {
                let why = off_why(o.reason, o.other.as_deref());
                warn(&format!("mods: {}: not loaded: {why}", o.id));
                let r = &mut self.rows[i];
                r.reason = Some(o.reason);
                r.set(State::NotLoaded, why);
            }
        }
        for (k, &oi) in out.order.iter().enumerate() {
            let fi = idx[oi];
            let id = self.found[fi].id.clone();
            let Some(i) = self.row(&id) else { continue };
            self.rows[i].chosen = Some(fi);
            self.rows[i].load_order = k;
            let m = Arc::clone(self.found[fi].manifest.as_ref().expect("chosen"));
            if m.runtime.is_none() && self.found[fi].native.is_none() {
                log(&format!("mods: {id} {}: loads (no script)", m.version));
                self.rows[i].set(State::Content, "");
                continue;
            }
            // (prepared at the first acquire phase, with the services: its grants checked, its package unpacked)
            self.rows[i].set(State::Pending, "");
        }
        self.decide_live();
    }

    /// A mod of data alone: files the game is served (`romfs/`, `patches/`), ReShade presets (`gfx.shader` and a
    /// `reshade/` folder), textures (`gfx.textures` and a `textures/` folder), Menu themes (a manifest with `themes`),
    /// any of them, with no code, script or content module, nothing the start makes for the game, and no `recipe.json`
    /// (its render target sizes are made at the start). Such a mod's switch takes effect at once. Its files and
    /// textures only while the mods folder is watched.
    fn data_only(&self, r: &Row, m: &ModManifest) -> bool {
        let picture = |p: &ManifestPermission| *p == Permission::GfxShader || *p == Permission::GfxTextures;
        let files = ROMFS_PARTS.iter().chain(&["patches"]).any(|d| self.has_folder(r, d));
        let textures = self.has_folder(r, "textures");
        !r.fixed
            && r.code_hash.is_none()
            && !["exefs", "native", "cheats"].iter().any(|d| self.has_folder(r, d))
            && m.runtime.is_none()
            && m.entry.is_none()
            && m.content.is_none()
            && m.permissions.iter().chain(&m.optional_permissions).all(picture)
            && m.settings.is_empty()
            && m.save_flags.is_empty()
            && m.saves == manifest::Saves::Shared
            && m.game_languages.is_empty()
            && (!textures || m.lists(Permission::GfxTextures))
            && !(m.lists(Permission::GfxTextures) && self.has_recipe(r))
            && (!(files || textures) || self.watches())
            // (themes need no permission; a mod that asks for gfx.shader brings presets)
            && (files || textures || if m.lists(Permission::GfxShader) { r.reshade } else { !m.themes.is_empty() })
    }

    /// Whether the row is an emulators' layout mod of RomFS files alone, with the mods folder watched: switched at once.
    fn files_alone(&self, r: &Row) -> bool {
        matches!(r.kind, RowKind::Files { romfs: true, exefs: false, cheats: false })
            && r.modules.is_empty()
            && !r.fixed
            // (as the folder is now: code copied in after it was read)
            && !["exefs", "cheats"].iter().any(|d| self.cfg.disk.kind(&r.path.join(d)).is_some())
            && self.watches()
    }

    /// Whether the row's mod has files of data alone that the layers serve.
    fn has_files(&self, r: &Row) -> bool {
        match r.kind {
            RowKind::Files { romfs, .. } => romfs,
            // (a script mod's or a content module's files are the start's and hot reload's)
            RowKind::Manifest { .. } => {
                self.row_manifest(r).is_some_and(|m| !m.has_script() && m.content.is_none())
                    && ROMFS_PARTS.iter().chain(&["patches"]).any(|d| self.has_folder(r, d))
            }
            RowKind::NativeSystem(_) | RowKind::ScriptSystem => false,
        }
    }

    /// The mods switched while the game runs whose files are to be served now.
    pub(super) fn files_sources(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|r| r.live && !r.system && !r.gone && !r.turning_off && self.row_loads(r) && self.has_files(r))
            .map(|r| r.id.clone())
            .collect()
    }

    /// Whether the row's mod holds a `recipe.json`, in its folder or its package.
    fn has_recipe(&self, r: &Row) -> bool {
        let found = r.chosen.map(|c| &self.found[c]).or_else(|| self.found.iter().find(|f| f.id == r.id));
        let Some(f) = found else { return false };
        let name = content::textures::recipe::FILE;
        if !f.package {
            return self.cfg.disk.kind(&f.path.join(name)).is_some();
        }
        self.cfg.packages.open(&f.path).is_ok_and(|p| p.names().iter().any(|n| n == name))
    }

    /// Whether the row's mod holds the folder `name`, in its folder or its package.
    fn has_folder(&self, r: &Row, name: &str) -> bool {
        let found = r.chosen.map(|c| &self.found[c]).or_else(|| self.found.iter().find(|f| f.id == r.id));
        let Some(f) = found else { return false };
        if !f.package {
            return self.cfg.disk.kind(&f.path.join(name)) == Some(EntryKind::Dir);
        }
        let below = format!("{name}/");
        self.cfg.packages.open(&f.path).is_ok_and(|p| p.names().iter().any(|n| n.starts_with(&below)))
    }

    /// Whether a mod's script can start: its runtime is ours, and [`start_grants`] gives it its grants.
    fn can_start(&mut self, services: &mut Services, i: usize) -> bool {
        let r = &self.rows[i];
        let m = self.manifest_of(i);
        if !r.system && m.entry.as_deref().is_none_or(str::is_empty) && m.content.is_none() {
            self.rows[i].set(State::Cannot, "mod.toml names no \"entry\" module");
            return false;
        }
        // (a mod of low-risk permissions with no way off the PC is never asked: given now, kept as given unasked; one
        // the player took back is missing, and asked for)
        if !r.system
            && !m.all_permissions().any(|(p, _)| p.schema().system())
            && let Some(json) = services.perms.get_mut().grant_quiet(&m)
        {
            let id = r.id.clone();
            let extras = services.perms.borrow().extras_json(&id);
            self.grants_save(&id, &json, extras);
        }
        let r = &self.rows[i];
        // (one given unasked is missing once the mod is not quiet: its prompt lists it with the rest)
        let have = services.perms.borrow().granted_for(&m);
        match start_grants(&m, r.system, &have) {
            Ok(grants) => {
                self.rows[i].start_grants = grants;
                true
            }
            Err(NoStart::SystemOnly(name)) => {
                warn(&format!(
                    "mods: {} asks for {name}, a permission only Longshot's built-in mods (system_mods/, installed by its build) may hold: it does not start",
                    r.id
                ));
                self.rows[i].set(State::Cannot, NoStart::SystemOnly(name).to_string());
                false
            }
            Err(no @ NoStart::Waits(_)) => {
                let asks = if services.perms.borrow().prompts_drawn() {
                    "The game asks; they can be granted in profile.json too"
                } else {
                    "This Longshot cannot ask for them yet: grant them in profile.json"
                };
                let listed: Vec<String> =
                    m.all_permissions().filter(|(_, optional)| !optional).map(|(p, _)| format!("\"{p}\"")).collect();
                let why = format!("{no}. {asks}, in the mod's entry: \"granted\": [{}]", listed.join(", "));
                self.rows[i].set(State::Waits, why);
                false
            }
        }
    }

    /// Why mod `id` (its manifest `m`) may not start now: a claim its manifest declares (`items.rewards`,
    /// `items.prices`: a randomizer's) that other running mods share. A declarer holds its claim alone, so it waits
    /// until they give it back (they stop, or remove their last rule), rather than run with its own rules refused and
    /// the sharers' frozen. Never at the start: every mod declares its claims before any runs.
    fn sharers_why(services: &Services, id: &str, m: &ModManifest) -> Option<String> {
        let claims = services.claims.borrow();
        m.claims.iter().find_map(|claim| {
            let sharers = claims.sharers(claim, id);
            match sharers.as_slice() {
                [] => None,
                [one] => Some(format!(
                    "it claims {claim} alone, and {one}, which runs, shares it now: it starts once that mod gives it back (claim: {claim})"
                )),
                many => Some(format!(
                    "it claims {claim} alone, and {}, which run, share it now: it starts once they give it back (claim: {claim})",
                    many.join(", ")
                )),
            }
        })
    }

    /// Row `i` kept off by [`Loader::sharers_why`]: not loaded, saying why (it starts at a switch's pass once the
    /// claim is given back, [`Loader::frame`]).
    fn kept_by_sharers(&mut self, services: &Services, i: usize) -> bool {
        let Some(why) = Self::sharers_why(services, &self.rows[i].id, &self.manifest_of(i)) else { return false };
        warn(&format!("mods: {}: not started: {why}", self.rows[i].id));
        self.rows[i].reason = Some(OffReason::Claim);
        self.rows[i].set(State::NotLoaded, why);
        true
    }

    fn manifest_of(&self, i: usize) -> Arc<ModManifest> {
        let c = self.rows[i].chosen.expect("a chosen row");
        Arc::clone(self.found[c].manifest.as_ref().expect("a chosen copy has its manifest"))
    }

    /// A mod the resolver loads, with code: its grants checked, its package unpacked, and it waits for a next frame to
    /// start ([`State::Pending`]). `false` with its state saying why not; one that waits for permissions has the prompt
    /// ask.
    fn prepare(&mut self, _main: &MainThread, services: &mut Services, i: usize) -> bool {
        let m = self.manifest_of(i);
        if self.kept_by_sharers(services, i) {
            return false;
        }
        if !self.can_start(services, i) {
            let r = &self.rows[i];
            warn(&format!("mods: {} {}: not started: {}", r.id, m.version, r.why));
            if r.state == State::Waits {
                let have = services.perms.borrow().granted_for(&m);
                let missing: Vec<ManifestPermission> = m.permissions.iter().filter(|p| !have.has(p)).cloned().collect();
                services.perms.get_mut().prompt_start(&m, missing, r.had_granted);
            }
            return false;
        }
        let c = self.rows[i].chosen.expect("chosen");
        let root = if self.found[c].native.is_some() {
            Ok(PathBuf::new())
        } else if let Some(root) = self.rows[i].root.clone() {
            // (a package the start unpacked already, for its RomFS files)
            Ok(root)
        } else if self.found[c].package {
            self.unpack(c)
        } else {
            Ok(self.found[c].path.clone())
        };
        match root {
            Err(why) => {
                warn(&format!("mods: {}: not started: {why}", self.rows[i].id));
                self.rows[i].set(State::Cannot, why);
                false
            }
            Ok(root) => {
                self.rows[i].root = Some(root);
                if m.entry.is_none() && self.found[c].native.is_none() {
                    // (a content module and no script: its content is added, its files served, nothing runs)
                    log(&format!(
                        "mods: {} {}: loads (its content module only: {})",
                        self.rows[i].id,
                        m.version,
                        m.content.as_deref().unwrap_or("")
                    ));
                    self.rows[i].set(State::Content, "");
                    return true;
                }
                self.rows[i].set(State::Pending, "");
                services.claims.get_mut().declare(&self.rows[i].id, &m.claims);
                self.want_start = true;
                log(&format!("mods: {} {}: starts at the first frame", self.rows[i].id, m.version));
                true
            }
        }
    }

    /// A package's files unpacked into the cache, checked again against the manifest it was found with.
    fn unpack(&self, c: usize) -> Result<PathBuf, String> {
        let f = &self.found[c];
        let dir = self.cfg.cache_dir.join("packages");
        if !self.cfg.disk.make_dirs(&dir) {
            return Err(format!("the cache folder {} cannot be made", dir.display()));
        }
        let p = self.cfg.packages.open(&f.path).map_err(|why| format!("the package cannot be read: {why}"))?;
        let changed =
            || "the package changed while the game started (its manifest is not the one read before)".to_owned();
        if !p.manifest().map_err(|why| why.to_string())? {
            return Err(changed());
        }
        let name = manifest::file::NAME;
        let text = p.read(name, MANIFEST_MAX).map_err(|why| format!("its {name} cannot be read: {why}"))?;
        if text != f.text {
            return Err(changed());
        }
        p.unpack(&dir).map_err(|why| format!("it cannot be unpacked: {why}"))
    }

    /// Which rows are live: once, from the manifests. A row that is not live keeps what it needs as the start made it.
    fn decide_live(&mut self) {
        for i in 0..self.rows.len() {
            let m = self.manifest(&self.rows[i].id);
            let r = &self.rows[i];
            let live = !r.system
                && r.state != State::Broken
                && if r.is_manifest() {
                    m.as_deref().is_some_and(|m| row_live(r, m) || self.data_only(r, m))
                } else {
                    self.files_alone(r)
                };
            self.rows[i].live = live || (r.system && !r.required && r.state != State::Broken);
        }
        loop {
            let mut changed = false;
            for i in 0..self.rows.len() {
                if self.rows[i].live {
                    continue;
                }
                let Some(m) = self.manifest(&self.rows[i].id) else { continue };
                for d in m.dependencies.iter().filter(|d| d.kind.needs() && !d.is_longshot()) {
                    if let Some(j) = self.row(&d.id)
                        && self.rows[j].live
                    {
                        self.rows[j].live = false;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            self.rows[i].hot = r.live && !r.system && self.blocker(i).is_none();
        }
    }

    // ---- running: the acquire phase ----

    /// The loader's steps of the acquire phase: the Mods tab's edits, the permission prompt's answers, one mod's start,
    /// the native mods' frames, the switches, the mods that stopped reaped, and the tab's snapshot.
    pub fn frame(&mut self, main: &MainThread, services: &mut Services, scripts: &mut dyn ScriptHost) {
        if services.start.borrow().is_none() {
            let held = self.rows.iter().filter(|r| r.held.is_some()).map(|r| r.path.clone()).collect();
            services.set_start(&self.cfg.mods_dir().unwrap_or_default(), !self.cfg.safe_start, held);
        }
        self.trust_answers();
        for e in self.tab.take_edits() {
            self.edit(main, services, e);
            self.edits_done += 1;
            self.tab_dirty = true;
        }
        let answers = services.perms.get_mut().frame(main);
        // (a permission the player just took back: what it holds goes now, not at the next frame)
        services.title_menu_check();
        for (id, json) in answers.saves {
            let extras = services.perms.borrow().extras_json(&id);
            self.grants_save(&id, &json, extras);
        }
        for id in answers.enable {
            self.enable_granted(main, services, &id);
        }
        for id in answers.granted {
            if let Some(i) = self.row(&id)
                && self.rows[i].state == State::Waits
                && self.rows[i].chosen.is_some()
            {
                self.prepare(main, services, i);
                self.tab_dirty = true;
            }
        }
        if self.want_start {
            self.want_start = self.start_pending(main, services, scripts);
            self.tab_dirty = true;
        }
        // (right after a start, before this frame's switches change any row)
        if self.startup_failed.is_none() {
            self.note_starts();
        }
        game_sites::cost_step!("loader.natives", self.native_frames(main, services));
        // (dev.reloading, order 18, and the reloads, before stopping, 19: stopped here, started next frame)
        game_sites::cost_step!("loader.watch", self.watch_frame(main, services, scripts));
        self.auto_restart_frame();
        // (a claim given back: a mod turned on and kept off by the mods that shared it may start now, and a Start
        // again they kept off is asked again)
        if services.claims.get_mut().take_freed() {
            for r in &mut self.rows {
                // (as a Start again no sharer kept off: a live mod off has none, a mod whose switch waits for the
                // next start is this session's whatever that switch says)
                if r.restart_deferred && r.state == State::NotLoaded && (!r.live || r.switch_on) {
                    r.restart_asked = true;
                    self.switch_dirty = true;
                }
            }
            if self.rows.iter().any(|r| r.live && r.switch_on && r.state == State::NotLoaded) {
                self.switch_dirty = true;
            }
        }
        if std::mem::take(&mut self.switch_dirty) {
            self.switch_frame(main, services, scripts);
            self.tab_dirty = true;
        }
        // (the services' events at their points: the save's data, then the settings' and the permissions' changes)
        let events = services.loaded_events(main).into_iter().chain(services.changed_events(main)).collect::<Vec<_>>();
        for ev in events {
            if let Some(n) = crate::services::event_number(ev.path) {
                scripts.fire(main, services, n, &ev.payload, ev.to.as_ref());
            }
        }
        for (id, stop) in scripts.reap(main) {
            self.gone(main, services, &id, &stop);
            self.tab_dirty = true;
        }
        // (a removed mod that has stopped: dropped, and a copy of it elsewhere in the folder found)
        if !self.switch_dirty && self.retire(services) {
            self.sync_mods(services);
            self.note_loaded_without_code(main, services);
        }
        // (a switch, a start or a stop: whether the mods that give presets are others now)
        let granted = self.note_shader_grants(services);
        if (self.tab_dirty || granted) && self.reshade_sources() != self.reshade_from {
            self.reshade_changed = true;
        }
        // (and the themes', read at once, with hot reload's watch off too)
        if self.tab_dirty && self.themes_switched() {
            services.settings.get_mut().themes_changed();
        }
        if self.tab_dirty && self.texture_sources() != self.textures_from {
            self.textures_changed = true;
        }
        if self.tab_dirty {
            self.files_frame(services);
            self.note_loaded_without_code(main, services);
        }
        // (a rebuild of the layers that ended off this thread: taken in)
        self.rebuild_poll(services);
        if self.tab_dirty || self.tab.wants_refresh() {
            game_sites::cost_step!("loader.publish", self.publish(services));
        }
    }

    /// Whether row `i` is a mod of the player's that is on and did not load or start, as the row is now: one with a
    /// manifest, or one of the emulators' layout that the build left out whole (not a converted copy's original: the copy
    /// counts). Not one the player has something to answer first (permissions, its code's warning, a build).
    fn start_failed(&self, i: usize) -> bool {
        let r = &self.rows[i];
        !r.system
            && r.enabled
            && !r.copied
            && !r.asks
            && !r.waits_build
            && r.exefs.as_ref().is_none_or(|e| e.waiting == 0)
            && matches!(r.state, State::Broken | State::NotLoaded | State::Held | State::Cannot | State::Failed)
            && (self.found_of(i).is_some() || r.held.is_some())
    }

    /// Each mod of the start that has had its own start since the last look, noted when that failed. Only the start
    /// itself counts: one a switch took out before its turn is not a failure, and neither is one a switch stops after
    /// it (it did start). Once none is left to start, those that failed and are still on are counted, with those
    /// whose content the start could not add, and the count is the session's.
    fn note_starts(&mut self) {
        let mut waiting = std::mem::take(&mut self.start_waiting);
        let mut failed = std::mem::take(&mut self.start_failures);
        waiting.retain(|id| {
            let Some(i) = self.row(id) else { return false };
            let r = &self.rows[i];
            if r.state == State::Pending && !r.gone {
                return true;
            }
            if matches!(r.state, State::Cannot | State::Failed) && self.start_failed(i) {
                failed.push(id.clone());
            }
            false
        });
        if waiting.is_empty() {
            // (one the player has switched off since it failed is off, like any other)
            let on = failed.iter().filter(|id| self.row(id).is_some_and(|i| self.rows[i].enabled)).count();
            // (and one that started, but whose content the start could not add)
            let less = |r: &&Row| !r.system && r.enabled && !r.content_note.is_empty() && !failed.contains(&r.id);
            let on = on + self.rows.iter().filter(less).count();
            self.startup_failed = Some(u32::try_from(on).unwrap_or(u32::MAX));
            self.tab_dirty = true;
        }
        self.start_waiting = waiting;
        self.start_failures = failed;
    }

    /// The next mod that waits to start, started: one a frame, in load order (its dependencies run before its entry
    /// imports them). `true` while more wait.
    fn start_pending(&mut self, main: &MainThread, services: &mut Services, scripts: &mut dyn ScriptHost) -> bool {
        let Some(i) = (0..self.rows.len())
            .filter(|&i| self.rows[i].state == State::Pending && !self.rows[i].gone)
            .min_by_key(|&i| self.rows[i].load_order)
        else {
            return false;
        };
        let m = self.manifest_of(i);
        let c = self.rows[i].chosen.expect("chosen");
        let id = ModId::new(self.rows[i].id.as_str());
        // (its grants as they are now: a start after the player took one back or granted one in the Mods tab)
        if !self.can_start(services, i) {
            if self.rows[i].state == State::Waits {
                let missing: Vec<ManifestPermission> =
                    m.permissions.iter().filter(|p| !services.perms.borrow().granted_for(&m).has(p)).cloned().collect();
                services.perms.get_mut().prompt_start(&m, missing, true);
            }
            warn(&format!("mods: {id}: not started: {}", self.rows[i].why));
            services.claims.get_mut().undeclare(id.as_str());
            return true;
        }
        let system = self.rows[i].system;
        if !system && !(self.cfg.confined)() {
            let why = self.held_text();
            warn(&format!("mods: {id}: its script is not started: {why}"));
            self.rows[i].set(State::Cannot, &why);
            services.claims.get_mut().undeclare(id.as_str());
            return true;
        }
        if let Some(why) = services.settings.borrow().refused(id.as_str(), &m, system) {
            // (a line of the options file is one setting's: another mod's, or the renderer's own)
            warn(&format!("mods: {id}: not started: {why}"));
            self.rows[i].set(State::Failed, why);
            services.claims.get_mut().undeclare(id.as_str());
            return true;
        }
        let grants = self.rows[i].start_grants.clone();
        services.mod_starting(main, &id, &m, &grants, system);
        let started = if let Some(k) = self.found[c].native {
            self.start_native(main, services, k, &id)
        } else {
            let root = self.rows[i].root.clone().unwrap_or_else(|| self.found[c].path.clone());
            services.set_mod_root(&id, Some(root.clone()));
            let sm = ScriptMod { id: id.clone(), root, entry: m.entry.clone().unwrap_or_default(), system };
            // (its rules and handlers first, so its script's first frame has them in place)
            let started = services
                .rules_start(&id)
                .and_then(|()| services.handlers_start(&id, scripts))
                .and_then(|()| scripts.start(main, services, &sm).map_err(|e| e.0));
            // (a folder reloads when it changes, even after its entry failed: not a package's or a system mod's, but
            // a script system mod's read from HOS_SYSTEM_MODS_DIR's sources)
            let dev_system = system && self.system_dev && matches!(self.rows[i].kind, RowKind::ScriptSystem);
            if !self.found[c].package && (!system || dev_system) && !self.pinned(&self.found[c].path) {
                self.watch.script(id.as_str(), Some(sm.root.as_path()), m.entry.as_deref());
            }
            started
        };
        self.rows[i].reloading = false;
        match started {
            Ok(()) => {
                self.rows[i].running = true;
                self.rows[i].set(State::Running, "");
                log(&format!("script runtime: started {id} {}", m.version));
            }
            Err(why) => {
                warn(&format!("script runtime: {id} did not start: {why}"));
                services.mod_stopped(main, &id);
                self.rows[i].set(State::Failed, why);
            }
        }
        true
    }

    fn start_native(&mut self, main: &MainThread, services: &mut Services, k: usize, id: &ModId) -> Result<(), String> {
        let mut instance = (self.natives[k].def.ctor)();
        services.set_native(id, self.natives[k].def.manifest());
        let grants = services.perms.borrow().running_grants(id.as_str());
        let r = {
            let mut cx = services.cx(main, id, grants);
            instance.start(&mut cx)
        };
        match r {
            Ok(()) => {
                self.natives[k].instance = Some(instance);
                services.settings.get_mut().set_shown(id.as_str(), true);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn native_frames(&mut self, main: &MainThread, services: &mut Services) {
        for i in 0..self.rows.len() {
            let RowKind::NativeSystem(k) = self.rows[i].kind else { continue };
            if self.rows[i].state != State::Running {
                continue;
            }
            let id = self.natives[k].id.get_or_insert_with(|| ModId::new(self.rows[i].id.as_str())).clone();
            let changed = services.settings.get_mut().take_native_changes(&id);
            let grants = services.perms.borrow().running_grants(id.as_str());
            if let Some(inst) = self.natives[k].instance.as_mut() {
                let t = game_sites::cost::begin();
                let mut cx = services.cx(main, &id, grants);
                for key in changed {
                    inst.setting_changed(&mut cx, &key);
                }
                inst.frame(&mut cx);
                game_sites::cost::end(id.as_str(), t);
            }
        }
    }

    /// A mod that stopped (its faults, a switch, its stop): what it made undone, its row's state as why.
    fn gone(&mut self, main: &MainThread, services: &mut Services, id: &ModId, stop: &crate::script::Stop) {
        let why = stop.why.as_str();
        if let Some(i) = self.row(id.as_str())
            && self.rows[i].reloading
            && !self.rows[i].running
        {
            return; // (stopped for a reload, and handled then: it starts again at the next frame)
        }
        services.mod_stopped(main, id);
        services.claims.get_mut().undeclare(id.as_str());
        let Some(i) = self.row(id.as_str()) else { return };
        let r = &mut self.rows[i];
        r.running = false;
        if std::mem::take(&mut r.turning_off) {
            // (switched off, or a mod it needs was: off, not "stopped"; its folder no longer watched)
            r.auto_restart_at = None;
            self.watch.script(id.as_str(), None, None);
            if r.switch_on && !r.off_why.is_empty() {
                let w = r.off_why.clone();
                r.set(State::NotLoaded, w);
            } else {
                r.set(State::Off, "");
            }
            return;
        }
        r.fault_stop.clone_from(&stop.faults);
        if r.system && stop.faults.is_some() {
            // (a built-in mod is never lost for the session to one bad moment: started again after a pause, rate-limited by cooldown)
            let now = host_sys::time::now_ns();
            let delay_at = now.saturating_add(SYSTEM_RESTART_NS);
            let at = match r.last_auto_restart_ns {
                Some(last) => delay_at.max(last.saturating_add(SYSTEM_RESTART_COOLDOWN_NS)),
                None => delay_at,
            };
            let wait_s = at.saturating_sub(now).saturating_add(999_999_999) / 1_000_000_000;
            r.auto_restart_at = Some(at);
            warn(&format!(
                "script runtime: {id}: a built-in mod stopped by its faults: it starts again by itself in {wait_s} s ({why})"
            ));
        }
        r.set(State::Stopped, why);
    }

    /// The built-in mods whose pause after their faults' stop is over asked to start again (at this frame's switches).
    fn auto_restart_frame(&mut self) {
        let now = host_sys::time::now_ns();
        for r in &mut self.rows {
            if r.auto_restart_at.is_some_and(|at| now >= at) {
                r.auto_restart_at = None;
                if r.enabled && r.state == State::Stopped && r.chosen.is_some() {
                    r.last_auto_restart_ns = Some(now);
                    r.restart_asked = true;
                    self.switch_dirty = true;
                    log(&format!("script runtime: {}: starting again by itself, after its faults' stop", r.id));
                }
            }
        }
    }

    fn stop_native(&mut self, main: &MainThread, services: &mut Services, i: usize) {
        let RowKind::NativeSystem(k) = self.rows[i].kind else { return };
        let id = ModId::new(self.rows[i].id.as_str());
        // (switched off: its rows leave the menu, its values stay)
        services.settings.get_mut().set_shown(id.as_str(), false);
        if let Some(mut inst) = self.natives[k].instance.take() {
            let grants = services.perms.borrow().running_grants(id.as_str());
            let mut cx = services.cx(main, &id, grants);
            inst.stop(&mut cx);
        }
    }

    // ---- switched while the game runs ----

    /// Row `i` started again: its start failed or its faults stopped it, or its last Start again was kept off by the
    /// mods that share its claim (asked again as a claim is given back, [`Loader::frame`]).
    fn rows_restart(&mut self, services: &mut Services, i: usize) -> bool {
        let r = &self.rows[i];
        let waits = r.restart_deferred && r.state == State::NotLoaded;
        if r.chosen.is_none() || r.running || !(waits || matches!(r.state, State::Failed | State::Stopped)) {
            return false;
        }
        // (its stop undeclared its claims: declared again for its start, as at a turn-on; kept off while others share
        // one of them, the Start again kept for when they give it back)
        if self.kept_by_sharers(services, i) {
            self.rows[i].restart_deferred = true;
            return false;
        }
        services.claims.get_mut().declare(&self.rows[i].id, &self.manifest_of(i).claims);
        self.rows[i].restart_deferred = false;
        self.rows[i].set(State::Pending, "");
        self.want_start = true;
        true
    }

    // ---- hot reload (api::watch) ----

    /// The watch started at the end of the start, with no mods too (one the launcher adds is found): the mods folder,
    /// `profile.json` and each loaded folder whose files are served. Not in the game's test mode (it runs the files it
    /// started with), at a safe start, or with `HOS_MODS_WATCH=0`; a folder script mod is still known to the watch, so
    /// the inspector's Reload and Shift+F8 reload it.
    fn watch_begin(&mut self) {
        if !self.watches() {
            return;
        }
        // (the presets' folders, of mods off at the start too: one may be turned on)
        for r in &self.rows {
            let found = self.found.iter().find(|f| f.id == r.id);
            if !r.system
                && found.is_some_and(|f| !f.package)
                && !self.pinned(&r.path)
                && self.row_manifest(r).is_some_and(|m| m.lists(Permission::GfxShader))
            {
                self.watch.reshade(&r.path);
            }
        }
        for r in &self.rows {
            let found = self.found.iter().find(|f| f.id == r.id);
            if !r.system
                && found.is_some_and(|f| !f.package)
                && !self.pinned(&r.path)
                && self.row_manifest(r).is_some_and(|m| m.lists(Permission::GfxTextures))
            {
                self.watch.textures(&r.path);
            }
        }
        for r in &self.rows {
            // (a mod switched while the game runs: watched off too, as it may be turned on)
            let switched = r.live && self.has_files(r);
            if r.system || !(self.loads(&r.id) || switched) {
                continue;
            }
            let package = r.chosen.is_some_and(|c| self.found[c].package);
            let module = self.manifest(&r.id).is_some_and(|m| m.content.is_some());
            if !package && !self.pinned(&r.path) && (r.files || switched || module) {
                self.watch.content(&r.path, module);
            }
        }
        let list = self.cfg.list_path();
        let Some(mods) = self.watch_root() else { return };
        self.watch.start(&mods, list.as_deref(), &self.cfg.dev_mods);
    }

    /// The folder the watch's notices cover: the profile's `mods/`; in a game with no profile, `HOS_SYSTEM_MODS_DIR`'s
    /// when the script system mods are read from it (their folders then watched by its notices); else none, and
    /// nothing is watched.
    fn watch_root(&self) -> Option<PathBuf> {
        self.cfg.mods_dir().or_else(|| self.system_dev.then(|| system::source_dir(&self.cfg.switch)).flatten())
    }

    /// Whether `path` is a mod from the store, read through its record: never changed, so never watched (a new
    /// version is a new pin, which `profile_changed` brings: [`Loader::profile_changed`]).
    fn pinned(&self, path: &Path) -> bool {
        (self.cfg.switch)(crate::store_disk::SWITCH)
            .filter(|s| !s.is_empty())
            .is_some_and(|s| crate::store_disk::is_pin(Path::new(&s), path))
    }

    /// The builder said `profile_changed` (an install, an update, a removal, a switch or a trust of the launcher's or
    /// its own): the profile's list read again. A switch it changed is the row's now (a live one at once); a pin added, moved to another
    /// version or taken out is noted, and the tab offers the restart that loads it (the order and the switches'
    /// question, [`Loader::changed`]). Nothing is written back.
    pub fn profile_changed(&mut self) {
        let Some(path) = self.cfg.list_path() else { return };
        let Ok(text) = self.cfg.disk.read(&path, list::LIST_MAX - 1) else { return };
        let Ok(now) = ModsList::parse(&text) else { return };
        let store = (self.cfg.switch)(crate::store_disk::SWITCH).filter(|s| !s.is_empty()).map(PathBuf::from);
        let mut moved = Vec::new();
        for e in &now.mods {
            let pin = (e.string("version").flatten(), e.string("hash").flatten());
            let row = self.rows.iter().position(|r| r.id == e.id);
            if let (Some(store), (Some(v), Some(h))) = (&store, &pin) {
                let dir = crate::store_disk::pin_dir(store, &e.id, v, h);
                // (a mod not here yet is added while the game runs where the folder is watched: sync_mods)
                if row.map_or(!self.watches(), |i| self.rows[i].path != dir) {
                    moved.push(e.id.clone());
                    continue;
                }
            }
            if let Some(i) = row
                && !self.rows[i].system
                && !self.rows[i].gone
                && self.rows[i].enabled != e.enabled
            {
                self.rows[i].enabled = e.enabled;
                // (a live switch takes effect at once, as the tab's own does)
                if self.rows[i].live {
                    self.rows[i].switch_on = e.enabled;
                    self.switch_dirty = true;
                }
            }
        }
        for r in &self.rows {
            if !self.watches() && self.pinned(&r.path) && !now.mods.iter().any(|e| e.id == r.id) {
                moved.push(r.id.clone());
            }
        }
        self.list = now;
        self.sync_tab();
        if moved != self.profile_moved {
            self.profile_moved = moved;
            if !self.profile_moved.is_empty() {
                log(&format!(
                    "mods: the profile's mods changed ({}): they load at the next start",
                    self.profile_moved.join(", ")
                ));
            }
        }
        self.tab_dirty = true;
    }

    /// Whether hot reload watches the mods folder: not in the game's test mode (it runs the files it started with), at
    /// a safe start, or with `HOS_MODS_WATCH=0`.
    fn watches(&self) -> bool {
        let tests = (self.cfg.switch)("HOS_MOD_TESTS").is_some_and(|v| !v.is_empty() && v != "0");
        self.watch.mode().on() && !tests && !self.cfg.safe_start
    }

    /// The watch's step, at the frame's end (before the switches' stops): Shift+F8, then what is due.
    fn watch_frame(&mut self, main: &MainThread, services: &mut Services, scripts: &mut dyn ScriptHost) {
        self.reload_key();
        // (a theme file saved, or a mod that gives themes switched: the list published again, the menu's choices and
        // rows read again)
        if self.watches() && self.themes_frame(host_sys::time::now_ns()) {
            services.settings.get_mut().themes_changed();
        }
        let due = self.watch.frame(main);
        if due.is_empty() {
            return;
        }
        self.files_changed(main, services, &due);
        if !due.content.is_empty() {
            self.hot_layers(services, &due.content);
            // (a switched mod's first files may be what arrived: looked at below)
            self.tab_dirty = true;
        }
        for (id, reason) in &due.reloads {
            self.reload(main, services, scripts, id, *reason);
        }
    }

    /// Shift+F8, every player's: a reload of every watched folder mod (running, failed or stopped), at the press.
    /// Every key reads up while the player's input is not the game's.
    fn reload_key(&mut self) {
        let down = host_sys::input::key_down("F8") == Some(true) && host_sys::input::key_down("Shift") == Some(true);
        if down && !self.reload_key_was {
            self.watch.all();
        }
        self.reload_key_was = down;
    }

    /// What changed besides scripts and served files (those rebuild the layers: [`Loader::hot_layers`]): the profile's
    /// `profile.json` read again, its switches applied ([`Loader::list_switches`]); the mods looked at again, their code
    /// checked against the build's (a mod whose code changed asks for its warning again, or waits for a build: the
    /// Mods tab offers Restart to apply). The mods added or taken away are added or taken out ([`Loader::sync_mods`]).
    fn files_changed(&mut self, main: &MainThread, services: &mut Services, due: &Due) {
        // (the list's own switches and order are no reason to look at the folders again: the loader writes it too)
        let named = due.list
            && self.cfg.list_path().is_some_and(|p| {
                let now = self.cfg.disk.read(&p, list::LIST_MAX - 1).ok().and_then(|t| ModsList::parse(&t).ok());
                now.is_some_and(|now| self.list_names_changed(&now))
            });
        if due.rescan || named {
            self.sync_mods(services);
        }
        if due.list
            && let Some(path) = self.cfg.list_path()
        {
            match self.cfg.disk.read(&path, list::LIST_MAX - 1).map(|t| ModsList::parse(&t)) {
                Ok(Ok(now)) => {
                    let (switches, later) = self.list_switches(&now);
                    for (i, on) in switches {
                        self.edit_one(main, services, i, u8::from(on));
                    }
                    let later: Vec<String> = later.into_iter().filter(|id| self.row(id).is_none()).collect();
                    if !later.is_empty() {
                        log(&format!(
                            "mods: {} changed: {} apply at the next start (no such mod here now)",
                            path.display(),
                            later.join(", ")
                        ));
                    }
                }
                Ok(Err(why)) => log(&format!("mods: {} changed and is not a list of mods ({why})", path.display())),
                Err(e) => log(&format!("mods: {} changed and cannot be read ({e})", path.display())),
            }
        }
        // (a mod's folder removed is a rescan: its presets go too)
        if due.reshade || due.rescan {
            self.reshade_changed = true;
        }
        if due.textures {
            self.textures_changed = true;
        }
        if due.rescan {
            self.reread_trust();
            self.code_status();
            self.publish(services);
            log("mods: the mods' files changed: their code is checked against the build's");
        }
    }

    /// What the profile's list `now` changes while the game runs: each row whose switch it changed (not a system mod's
    /// or a development mod's: theirs are the tab's), with its switch; and the ids it names that have no row, or rows
    /// it no longer names, which apply at the next start.
    #[must_use]
    pub fn list_switches(&self, now: &ModsList) -> (Vec<(usize, bool)>, Vec<String>) {
        let mut switches = Vec::new();
        let mut later = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.system || r.dev || r.gone {
                continue;
            }
            match now.entry(&r.id) {
                Some(e) if e.enabled != r.enabled => switches.push((i, e.enabled)),
                Some(_) => {}
                None if self.list.entry(&r.id).is_some() => later.push(r.id.clone()),
                None => {}
            }
        }
        for e in &now.mods {
            if self.row(&e.id).is_none() && self.list.entry(&e.id).is_none() {
                later.push(e.id.clone());
            }
        }
        (switches, later)
    }

    /// A reload of the folder script mod `id` (its files changed, or it was asked for), at the end of a frame: its
    /// `dev.reloading` (order 18, to it alone, `{reason}`); its `dev.keep` values taken as JSON as the instance holds
    /// them now (one that cannot be keeps its last copy, logged); its stop, without `stopping`, what the
    /// listener asked to write dropped and everything it made undone; then a start from its files in a new runtime at
    /// the next frame, its manifest not read again, with the grants of now. One that does not run (its entry failed,
    /// it stopped) starts again. `false` when `id` has no row, or is neither running nor startable again.
    pub fn reload(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        scripts: &mut dyn ScriptHost,
        id: &str,
        reason: Reason,
    ) -> bool {
        if self.row(id).is_some_and(|i| self.rows[i].gone) {
            return false;
        }
        let why = reason.why();
        let Some(i) = self.row(id) else { return false };
        if !self.rows[i].running {
            // (no instance runs: its entry failed, or it stopped or faulted out; it starts again)
            let again = self.rows_restart(services, i);
            if again {
                log(&format!("script runtime: {id}: starting again ({why})"));
                self.tab_dirty = true;
            }
            return again;
        }
        let mid = ModId::new(id);
        // (its new code compiled first: one that does not leaves the old instance running, the error on its row)
        if let Some(c) = self.rows[i].chosen {
            let m = self.manifest_of(i);
            let root = self.rows[i].root.clone().unwrap_or_else(|| self.found[c].path.clone());
            let sm = ScriptMod {
                id: mid.clone(),
                root,
                entry: m.entry.clone().unwrap_or_default(),
                system: self.rows[i].system,
            };
            if let Err(e) = scripts.check(&sm) {
                warn(&format!(
                    "script runtime: {id}: not reloaded ({why}): its new code does not compile: {e}: the old instance keeps running"
                ));
                self.rows[i].why = format!("Its new code does not compile, the old code still runs: {e}");
                self.tab_dirty = true;
                return true;
            }
        }
        if let Some(n) = crate::services::event_number("dev.reloading") {
            let payload =
                crate::value::Value::Record(vec![("reason".into(), crate::value::Value::String(reason.name().into()))]);
            scripts.fire(main, services, n, &payload, Some(&mid));
        }
        services.writes_drop(&mid); // (what that listener asked to write goes with it, as at a stop)
        if scripts.stopped(&mid) {
            // (it faulted its way out: it stays stopped, reaped at the frame's end, and starts again at its next change)
            return true;
        }
        let mut kept = Vec::new();
        for (key, value) in scripts.take_kept(&mid) {
            match value {
                Ok(j) => kept.push((key, j)),
                Err(e) => warn(&format!(
                    "script runtime: {id}: dev.keep(\"{key}\") is not kept across the reload ({e}): the next instance gets its last copy, or init's"
                )),
            }
        }
        services.dev_kept_at_stop(&mid, kept);
        let stop_why = format!("reloading ({why})");
        log(&format!("script runtime: {id}: {stop_why}"));
        self.rows[i].reloading = true;
        self.rows[i].running = false;
        scripts.stop(main, &mid, &stop_why);
        // (what it made undone now, as at any stop; its claims declared again for its start)
        services.mod_stopped(main, &mid);
        let m = self.manifest_of(i);
        services.claims.get_mut().declare(id, &m.claims);
        self.rows[i].set(State::Pending, "");
        self.want_start = true;
        self.tab_dirty = true;
        true
    }

    /// The yes to a mod's switch-on prompt: it is turned on, as the switch asked.
    fn enable_granted(&mut self, main: &MainThread, services: &mut Services, id: &str) {
        let Some(i) = self.row(id) else { return };
        if self.rows[i].enabled {
            return;
        }
        self.rows[i].enabled = true;
        let live = self.rows[i].live;
        log(&format!(
            "mods: {id} switched on, its permissions granted ({})",
            if live { "at once" } else { "at the next start" }
        ));
        self.write_state();
        if live {
            self.rows[i].switch_on = true;
            self.switch_dirty = true;
        }
        let _ = (main, services);
    }

    // ---- the Mods tab's edits (made here, on the main thread) ----

    fn edit(&mut self, main: &MainThread, services: &mut Services, e: Edit) {
        match e {
            Edit::Switch { id, on } => {
                if let Some(i) = self.row(&id) {
                    self.edit_one(main, services, i, if on { 1 } else { 0 });
                } else {
                    log(&format!("mods: the Mods tab's change of {id} is dropped: no such mod now"));
                }
            }
            Edit::Move { id, up } => {
                if let Some(i) = self.row(&id) {
                    self.edit_one(main, services, i, if up { 2 } else { 3 });
                }
            }
            Edit::MoveTo { id, to } => match (self.row(&id), self.row(&to)) {
                (Some(i), Some(j)) => self.move_to(i, j),
                _ => log(&format!("mods: the Mods tab's move of {id} is dropped: no such mod now")),
            },
            Edit::Setting { id, key, json } => {
                if !services.menu_setting(main, &id, &key, json.as_deref()) {
                    log(&format!(
                        "mods: {id}: the Mods tab's value of its setting {key} is not one of its values, or its row is \
                         locked: kept as it was"
                    ));
                }
            }
            Edit::Permission { id, name, on } => {
                if !on {
                    services.title_menu_revoked(&id, &name);
                }
                if let Some(save) =
                    services.perms.get_mut().switch(&id, &name, on, self.row(&id).is_some_and(|i| self.rows[i].system))
                {
                    let extras = services.perms.borrow().extras_json(&id);
                    self.grants_save(&id, &save, extras);
                }
            }
            Edit::Accept { id } => self.accept(services, &id),
            Edit::Answer { serial, allow } => services.perms.borrow().answer(serial, allow),
            Edit::Command { id, command, args } => match services.command_run(&id, &command, &args) {
                Ok(()) => log(&format!("mods: {id}: the player ran its command {command}")),
                Err(why) => log(&format!("mods: {id}: the command {command} was not run: {why}")),
            },
            Edit::Hud { id, key, place } => {
                if !services.hud_place_set(&id, &key, place) {
                    log(&format!("mods: {id}: its HUD root {key} was not moved"));
                }
            }
            Edit::ProfileChanged => {
                self.profile_changed();
                self.sync_mods(services);
            }
            Edit::Restart { id } => {
                if let Some(i) = self.row(&id)
                    && self.rows[i].chosen.is_some()
                    && matches!(self.rows[i].state, State::Failed | State::Stopped)
                {
                    self.rows[i].auto_restart_at = None;
                    self.rows[i].restart_asked = true;
                    self.switch_dirty = true;
                }
            }
        }
    }

    /// The menu's change of row `i`: op 0 off, 1 on, 2 up a place, 3 down a place; kept in `profile.json` at once. A
    /// script mod turned on that lacks a grant waits for the player's answer to the prompt.
    /// Row `i` moved to row `j`'s place, the rows between moved one toward where it was. A system mod stays first and
    /// in its place: neither it nor a row past it moves.
    fn move_to(&mut self, i: usize, j: usize) {
        let between = &self.rows[i.min(j)..=i.max(j)];
        // (nor does a mod pass between the ones that load last and the others: the next start would put it back)
        let last = self.rows[i].loads_last;
        if i == j || self.rows[i].gone || between.iter().any(|r| r.system || r.loads_last != last) {
            return;
        }
        let row = self.rows.remove(i);
        log(&format!("mods: {} moved {} (at the next start)", row.id, if j < i { "up" } else { "down" }));
        self.rows.insert(j, row);
        self.write_state();
    }

    fn edit_one(&mut self, _main: &MainThread, services: &mut Services, i: usize, op: u8) {
        let r = &self.rows[i];
        if r.gone {
            return; // (removed, and on its way out)
        }
        if (op == 2 || op == 3)
            && (r.system
                || (if op == 2 {
                    i > 0 && self.rows[i - 1].system
                } else {
                    i + 1 < self.rows.len() && self.rows[i + 1].system
                }))
        {
            return; // (a system mod stays first and in its place)
        }
        if op == 0 && r.required {
            log(&format!("mods: {} is required: it stays on", r.id));
            return;
        }
        // (a mod of low-risk permissions with no way off the PC: granted as it is turned on, with no prompt)
        if op == 1
            && !r.enabled
            && r.is_manifest()
            && !r.system
            && let Some(m) = self.manifest(&r.id)
            && let Some(json) = services.perms.get_mut().grant_quiet(&m)
        {
            let id = r.id.clone();
            let extras = services.perms.borrow().extras_json(&id);
            self.grants_save(&id, &json, extras);
        }
        let r = &self.rows[i];
        if op == 1
            && !r.enabled
            && r.is_manifest()
            && !r.system
            && let Some(m) = self.manifest(&r.id)
            && m.runtime.is_some()
            && services.perms.get_mut().prompt_enable(&m)
        {
            log(&format!("mods: {}: the game asks for its permissions before it is switched on", r.id));
            return;
        }
        match op {
            0 | 1 => {
                let on = op == 1;
                if self.rows[i].enabled == on {
                    return;
                }
                self.rows[i].enabled = on;
                if !on {
                    self.rows[i].auto_restart_at = None;
                    self.rows[i].restart_deferred = false;
                }
                let live = self.rows[i].live;
                log(&format!(
                    "mods: {} switched {} ({})",
                    self.rows[i].id,
                    if on { "on" } else { "off" },
                    if live { "at once" } else { "at the next start" }
                ));
                self.write_state();
                if live {
                    self.rows[i].switch_on = on;
                    self.switch_dirty = true;
                }
            }
            _ => {
                let j = if op == 2 { i.checked_sub(1) } else { Some(i + 1) };
                let Some(j) = j.filter(|&j| j < self.rows.len() && self.rows[j].loads_last == self.rows[i].loads_last)
                else {
                    return;
                };
                self.rows.swap(i, j);
                log(&format!(
                    "mods: {} moved {} (at the next start)",
                    self.rows[j].id,
                    if op == 2 { "up" } else { "down" }
                ));
                self.write_state();
            }
        }
    }

    // ---- what the API and the menu read of the rows ----

    /// `longshot/mods` `setEnabled` (a system mod's `mods.control`), as the Mods tab switches it: `true` when it was
    /// switched (or the prompt asks first).
    pub fn control_set(&mut self, main: &MainThread, services: &mut Services, id: &str, on: bool) -> bool {
        let Some(i) = self.row(id) else { return false };
        if !on && self.rows[i].required {
            return false;
        }
        self.edit_one(main, services, i, u8::from(on));
        true
    }

    /// `longshot/mods` `restart` (a system mod's `mods.control`), as the mod's page's Start again: `true` when a mod
    /// stopped by its faults, or whose start failed, is asked to start again at the next frame.
    pub fn restart(&mut self, id: &str) -> bool {
        let Some(i) = self.row(id) else { return false };
        if self.rows[i].chosen.is_none() || !matches!(self.rows[i].state, State::Failed | State::Stopped) {
            return false;
        }
        self.rows[i].auto_restart_at = None;
        self.rows[i].restart_asked = true;
        self.switch_dirty = true;
        true
    }

    /// A row as `longshot/mods` sees it (the control bridge's and the inspector's).
    #[must_use]
    pub fn control_row(&self, id: &str) -> Option<ControlRow> {
        let r = &self.rows[self.row(id)?];
        let chosen = r.chosen.map(|c| &self.found[c]);
        Some(ControlRow {
            id: r.id.clone(),
            root: r.root.clone().or_else(|| chosen.map(|f| f.path.clone())).unwrap_or_default(),
            chosen: chosen.is_some(),
            folder: chosen.is_some_and(|f| !f.package && !f.system),
            system: r.system || r.required || id.starts_with("system/"),
            live: r.live,
            running: r.state == State::Running && r.running,
            stopped: matches!(r.state, State::Stopped | State::Failed),
            waiting: r.state == State::Waits,
            off: matches!(r.state, State::Off | State::NotLoaded | State::Broken | State::Cannot),
            switch_on: r.switch_on,
            granted: r.start_grants.clone(),
        })
    }

    /// The running mods that need `id` (through others too), by name, for the Mods tab's confirmation.
    #[must_use]
    pub fn dependents(&self, id: &str) -> Vec<String> {
        let Some(me) = self.row(id).filter(|&i| self.rows[i].live) else { return Vec::new() };
        let mut mark = vec![false; self.rows.len()];
        mark[me] = true;
        loop {
            let mut changed = false;
            for i in 0..self.rows.len() {
                let r = &self.rows[i];
                if mark[i] || !r.live || !matches!(r.state, State::Running | State::Pending | State::Waits) {
                    continue;
                }
                let Some(m) = r.chosen.and_then(|c| self.found[c].manifest.as_ref()) else { continue };
                if m.dependencies
                    .iter()
                    .any(|d| d.kind.needs() && !d.is_longshot() && self.row(&d.id).is_some_and(|j| mark[j]))
                {
                    mark[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        (0..self.rows.len())
            .filter(|&i| mark[i] && i != me)
            .map(|i| self.manifest(&self.rows[i].id).map_or_else(|| self.rows[i].id.clone(), |m| m.name.clone()))
            .collect()
    }

    /// What a manifest mod has, for the Mods tab's "Has" row (never its description): its script, its own code (hook
    /// sites, ExeFS patches, code modules), its served files (`romfs/`, `patches/`), its content module, its textures.
    fn has_parts(&self, i: usize, m: &ModManifest, package: bool) -> Vec<String> {
        let r = &self.rows[i];
        let mut has = Vec::new();
        if m.runtime.is_some() {
            has.push(format!("a script ({})", m.entry.as_deref().unwrap_or("?")));
        }
        let files: Vec<String> = self.code_files(i).into_iter().map(|(n, _)| n).collect();
        let code = code_parts(&files, !r.modules.is_empty());
        if !code.is_empty() {
            has.push(code);
        }
        if !package {
            let dir = |d: &str| self.cfg.disk.kind(&r.path.join(d)) == Some(EntryKind::Dir);
            for (d, what) in [
                ("romfs", "RomFS files"),
                ("romfslite", "RomFS files (romfslite/)"),
                ("romfs_ext", "RomFS patches and stubs (romfs_ext/)"),
                ("patches", "file patches (patches/)"),
                ("textures", "textures"),
            ] {
                if dir(d) {
                    has.push(what.to_owned());
                }
            }
        }
        if m.content.is_some() {
            has.push("a content module".to_owned());
        }
        if r.reshade {
            has.push("ReShade presets".to_owned());
        }
        if !m.themes.is_empty() {
            has.push("Menu themes".to_owned());
        }
        has
    }

    /// The Mods tab's two lines of a row: what it is, and what keeps it off or what it does.
    #[must_use]
    pub fn texts(&self, i: usize, services: Option<&Services>) -> (String, String) {
        let r = &self.rows[i];
        let removed = self.removed_later.contains(&r.id);
        const REMOVED: &str = "Removed while the game runs: it stays until the next start.";
        let mut all = String::new();
        if let Some(e) = &r.exefs {
            for note in &e.built_notes {
                all.push_str(note);
                if !note.ends_with('.') {
                    all.push('.');
                }
                all.push(' ');
            }
        }
        all.push_str(&self.list_note());
        if let RowKind::Files { romfs, exefs, cheats } = r.kind {
            let mut has: Vec<String> = Vec::new();
            if romfs {
                has.push("RomFS files".into());
            }
            match &r.exefs {
                Some(e) if e.files > 0 => has.push(format!(
                    "ExeFS: {} patch file{}{}",
                    e.files,
                    if e.files == 1 { "" } else { "s" },
                    if e.built == e.files {
                        ", built into the game"
                    } else if e.built > 0 {
                        ", some built into the game"
                    } else {
                        ""
                    }
                )),
                Some(_) => has.push("ExeFS: no patch files (.ips, .pchtxt)".into()),
                None if exefs => has.push("ExeFS patches".into()),
                None => {}
            }
            if !r.modules.is_empty() {
                let n = r.modules.len();
                has.push(format!("{n} code module{}", if n == 1 { "" } else { "s" }));
            }
            if cheats {
                has.push("cheats (on its page)".into());
            }
            if let Some(why) = r.held.as_ref().filter(|_| r.enabled) {
                // (its patch files' notes say the same)
                all.push_str(&format!("Not loaded: {why}. "));
            } else if let Some(e) = &r.exefs {
                all.push_str(&exefs_note(e, r.enabled));
            } else if exefs && unconverted_patch_set(&r.path) {
                // (no exefs/ of its own: the build does not read the folder; import copies the files into a mod's)
                all.push_str(if r.copied {
                    "Imported: another mod has these patch files (its converted copy). Check that mod's row for acceptance and build status. This folder can be removed."
                } else {
                    "Import this folder once with `Longshot.exe mod import <folder>`: its code patches are not built in until then."
                });
            }
            // (its code modules' states are a line of their own on its page: TabRow::modules)
            if removed {
                all.push_str(REMOVED);
            } else if self.stale_files.contains(&r.id) {
                all.push_str(STILL_SERVED);
            } else if let Some(why) = r.deferred {
                all.push_str(why.note());
            } else if r.live {
                if r.enabled {
                    all.push_str("On: its files are served from their next load.");
                }
            } else if r.late {
                all.push_str("Added while the game runs: applies at the next start.");
            } else if r.enabled != r.start_enabled {
                all.push_str("Applies at the next start.");
            }
            self.push_archive(&mut all, &r.id);
            return (format!("A mod of the emulators' layout: {}.", has.join(", ")), all.trim_end().to_owned());
        }
        let f = r.chosen.map(|c| &self.found[c]).or_else(|| self.found.iter().find(|f| f.id == r.id));
        let mut detail = String::new();
        if let Some(f) = f {
            match &f.manifest {
                None if f.misplaced => detail.push_str("A folder: not where its id goes."),
                None => detail.push_str(if f.package {
                    "A package: mod.toml cannot be read."
                } else {
                    "A folder: mod.toml cannot be read."
                }),
                Some(m) => {
                    let has = if f.native.is_some() {
                        vec!["built into Longshot".to_owned()]
                    } else {
                        self.has_parts(i, m, f.package)
                    };
                    detail.push_str(&format!(
                        "Has: {}{}. ",
                        if has.is_empty() { "nothing that loads".to_owned() } else { has.join(", ") },
                        if f.package { " (a package)" } else { "" }
                    ));
                    if !m.permissions.is_empty() {
                        detail.push_str(&format!(
                            "Permissions: {}.",
                            m.permissions.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
            }
        }
        let mut note = match r.state {
            State::Broken | State::NotLoaded | State::Held => format!("Not loaded: {}.", r.why),
            State::Waits | State::Cannot => format!("Not started: {}.", r.why),
            State::Pending => "Starts at the first frame.".into(),
            State::Off if r.live && r.switch_on => self.on_soon(r).into(),
            State::Off => String::new(),
            State::Content if r.content_note.is_empty() => self.files_note(r).into(),
            State::Content => "On.".into(),
            State::Running => {
                let mut n = String::from("Running.");
                if !r.why.is_empty() {
                    // (a reload whose new code did not compile)
                    n.push(' ');
                    n.push_str(&fit(&r.why, stage::WHY_BYTES));
                    n.push('.');
                }
                let notes = services.map(|s| [s.claims.borrow().note(&r.id), s.sites_note(&r.id).unwrap_or_default()]);
                for more in notes.into_iter().flatten() {
                    if !more.is_empty() {
                        n.push(' ');
                        n.push_str(&more);
                    }
                }
                n
            }
            State::Failed => format!("Did not start: {}.", fit(&r.why, stage::WHY_BYTES)),
            State::Stopped => format!("Stopped for this session: {}.", r.why),
        };
        if matches!(r.state, State::Content | State::Running | State::Failed | State::Stopped)
            && !r.content_note.is_empty()
        {
            note.push(' ');
            note.push_str(&r.content_note);
        }
        all.push_str(if removed {
            REMOVED
        } else if self.stale_files.contains(&r.id) {
            STILL_SERVED
        } else if let Some(why) = r.deferred {
            why.note()
        } else {
            &note
        });
        self.push_archive(&mut all, &r.id);
        (detail.trim_end().to_owned(), all.trim_end().to_owned())
    }

    /// The Mods tab's sentences for archives the mod `id` shares with another, as the layers serve them now: how many
    /// are served as one, and how many files inside them a mod lower in the list took. A space before them when the
    /// note so far does not end on one.
    fn push_archive(&self, note: &mut String, id: &str) {
        let (mut merged, mut lost) = (0usize, 0usize);
        for (_, n) in self.archives.values().flatten().filter(|(of, _)| of == id) {
            merged += 1;
            lost += n;
        }
        let mut more = String::new();
        if merged > 0 {
            let verb = if merged == 1 { "is" } else { "are" };
            more.push_str(&format!("{merged} of its archives {verb} served as one with other mods' copies. "));
        }
        if lost > 0 {
            let (noun, verb) = if lost == 1 { ("file", "is") } else { ("files", "are") };
            more.push_str(&format!("{lost} {noun} inside them {verb} taken by a mod lower in the list. "));
        }
        if more.is_empty() {
            return;
        }
        if !note.is_empty() && !note.ends_with(' ') {
            note.push(' ');
        }
        note.push_str(&more);
    }

    pub(super) fn list_note(&self) -> String {
        let mut n = String::new();
        if self.list_bad {
            n.push_str(
                "The profile's profile.json is not a list of mods, so your switches are not read (the log says why). ",
            );
        }
        if self.unsaved {
            n.push_str("The last change is not saved yet: the profile's profile.json could not be written. ");
        }
        if !self.trust_failed.is_empty() {
            n.push_str(
                "The last change of a mod's unsafe permissions is not saved: the profile's trust.json could not be \
                 written (another program kept it busy, or the log says why). It holds until the game closes. ",
            );
        }
        n
    }

    fn on_soon(&self, r: &Row) -> &'static str {
        if self.manifest(&r.id).is_some_and(|m| m.has_script()) {
            "Starts at the next frame."
        } else {
            "Loads at the next frame."
        }
    }

    fn files_note(&self, r: &Row) -> &'static str {
        let manifest = self.manifest(&r.id);
        if let Some(m) = manifest.as_deref().filter(|m| r.live && !self.has_files(r) && self.data_only(r, m)) {
            match (m.lists(Permission::GfxTextures), r.reshade, !m.themes.is_empty()) {
                (true, true, _) => {
                    "On: its textures replace the game's, and its presets are in the ReShade preset row (Graphics, \
                     Post-processing)."
                }
                (true, false, true) => {
                    "On: its textures replace the game's, and its themes are in the Menu theme row (Gameplay, Interface)."
                }
                (true, false, false) => "On: its textures replace the game's.",
                (false, true, true) => {
                    "On: its presets are in the ReShade preset row (Graphics, Post-processing), its themes in the Menu \
                     theme row (Gameplay, Interface)."
                }
                (false, false, true) => "On: its themes are in the Menu theme row (Gameplay, Interface).",
                _ => "On: its presets are in the ReShade preset row (Graphics, Post-processing).",
            }
        } else if manifest.is_some_and(|m| m.content.is_some()) {
            "On: its content module's files are served from their next load."
        } else {
            "On: its files are served from their next load."
        }
    }

    /// The Mods tab's snapshot built and published for the menu's thread.
    fn publish(&mut self, services: &Services) {
        self.publish_rows(Some(services));
    }

    /// The snapshot, with the services' parts (a page's settings and permissions, the prompt) when they are made: the
    /// scan publishes one without them.
    fn publish_rows(&mut self, services: Option<&Services>) {
        let rows = (0..self.rows.len()).map(|i| tab::row_of(self, i, services)).collect();
        let prompt = services.and_then(|s| s.perms.borrow().prompt_view(|id| self.manifest(id)));
        let shared = services.map(Services::shared_view).unwrap_or_default();
        self.tab.publish(TabSnapshot {
            shared,
            rows,
            edits: self.edits_done,
            prompt,
            changed: self.changed(),
            rebuild: self.rebuild_needed(),
            list_bad: self.list_bad,
            unsaved: self.unsaved,
            restart_later: self.restart_note.due(),
            safe_start: self.cfg.safe_start,
            startup_failed: self.startup_failed,
        });
        self.tab_dirty = false;
    }

    /// A row's switch as the restart question sees it. A live row's takes effect at once, so it counts as neither on
    /// nor off. A row whose code waits for a build ([`waits_for_build`]) counts apart, so accepting a mod's code asks
    /// for the restart too (the one that builds it in).
    fn row_key(&self, r: &Row) -> u16 {
        let switch = if r.live {
            0x102
        } else if r.enabled {
            0x101
        } else {
            0x100
        };
        switch | if waits_for_build(r) { 0x10 } else { 0 }
    }

    /// The order and the switches that take effect at the next start as one number (FNV-1a over each row's id and
    /// switch, `game/mods.c`'s `state_key`), after the pins moved and the mods removed that wait for it.
    fn key_of<'a>(waiting: impl Iterator<Item = &'a String>, rows: impl Iterator<Item = (&'a str, u16)>) -> u64 {
        let mut h = KEY_NONE;
        for b in waiting.flat_map(|id| id.bytes().chain([0])) {
            h = (h ^ u64::from(b)).wrapping_mul(KEY_PRIME);
        }
        for (id, key) in rows {
            for b in id.bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(KEY_PRIME);
            }
            h = (h ^ u64::from(key)).wrapping_mul(KEY_PRIME);
        }
        h
    }

    fn start_key(&self) -> u64 {
        Self::key_of([].iter(), self.start_rows.iter().map(|(id, k)| (id.as_str(), *k)))
    }

    /// Whether the file layers' mods changed in order or switch since the start: a mod added late that waits for the
    /// next start is in no layer, and does not hold a rebuild of the others'.
    fn layers_changed(&self) -> bool {
        let rows = self.rows.iter().filter(|r| !r.late || self.start_rows.iter().any(|s| s.0 == r.id));
        Self::key_of(self.profile_moved.iter(), rows.map(|r| (r.id.as_str(), self.row_key(r)))) != self.start_key()
    }

    /// The mods that are on and whose code waits for a build, by id in the list's order: a restart that applies the
    /// Mods tab's changes needs the builder to update the game first. Empty when only switches, mods' own sites, files
    /// or scripts changed (those need no build).
    #[must_use]
    pub fn rebuild_needed(&self) -> Vec<String> {
        self.rows.iter().filter(|r| waits_for_build(r)).map(|r| r.id.clone()).collect()
    }

    /// 0 while the order and the switches are the start's, else a number for them (the menu's restart question).
    #[must_use]
    pub fn changed(&self) -> u64 {
        let waiting = self.profile_moved.iter().chain(&self.removed_later).chain(&self.pins_missing);
        // (a mod on whose files wait for the next start offers it)
        let key = |r: &Row| if r.deferred.is_some() { 0x103 } else { self.row_key(r) };
        // (and what the layers serve that they should not, or no longer can)
        let waiting = waiting.chain(&self.stale_files).chain(&self.reverted).chain(&self.content_waits);
        let k = Self::key_of(waiting, self.rows.iter().map(|r| (r.id.as_str(), key(r))));
        if k == self.start_key() { 0 } else { k | 1 }
    }

    pub(crate) fn found_of(&self, i: usize) -> Option<(&ModManifest, bool)> {
        let r = &self.rows[i];
        let f = r.chosen.map(|c| &self.found[c]).or_else(|| self.found.iter().find(|f| f.ok() && f.id == r.id))?;
        Some((f.manifest.as_deref()?, f.package))
    }
}

/// A loading mod's files, as [`build_layers`] reads them.
#[derive(Debug, Clone)]
struct LayerSource {
    id: String,
    /// A mod switched while the game runs that has files: a rebuild takes it only once it is among the served.
    switched: bool,
    /// Its content stage's outputs.
    content: Option<PathBuf>,
    /// Where its own files are.
    base: Option<PathBuf>,
    /// The game language it adds that the run is played in.
    language: Option<crate::game_languages::Added>,
}

/// The archives served as one of several mods' copies, by their key in the layers: each copy's mod, and its changes of
/// files inside that a mod lower in the list took. Kept path by path, so a path that hot reload holds back keeps its
/// own (`content::merge::Merged::archives`, by the mods' ids).
type SharedArchives = std::collections::BTreeMap<String, Vec<(String, usize)>>;

/// Whether a file of a package (its path in it) is one the layers serve, or a texts or theme file read from its
/// unpacked folder: a package with one is unpacked for them.
fn package_file_served(n: &str) -> bool {
    ROMFS_PARTS.iter().any(|d| n.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
        || n.starts_with("patches/")
        || n.starts_with(language::DIR)
        || n.ends_with(manifest::THEME_SUFFIX)
}

/// A mod's folders of RomFS files the layers serve: `romfs/`, and the emulators' `romfslite/` and `romfs_ext/`.
pub(crate) const ROMFS_PARTS: [&str; 3] = ["romfs", "romfslite", "romfs_ext"];

/// Each source's layer added to `b` (see [`Loader::publish_layers`]), and with `rom` the merged-file step run over them:
/// the files added, the layers, what the step did, and the archives it serves as one. `served`: a rebuild while the
/// game runs, with the switched mods it serves (the layers' lines are not said again). Any thread.
fn build_layers(
    disk: &dyn Disk,
    cache_dir: &Path,
    sources: &[LayerSource],
    served: Option<&[String]>,
    b: &mut content::layers::Builder<'_>,
    rom: Option<&dyn content::merge::Rom>,
) -> (usize, usize, Option<content::merge::Merged>, SharedArchives) {
    let again = served.is_some();
    let mut parts = content::merge::Parts::default();
    // (each layer's mod, by its number: 0 is the game)
    let mut names: Vec<String> = vec!["the game".to_owned()];
    let (mut files, mut layer) = (0, 0);
    for source in sources {
        // (a rebuild serves a switched mod's files only once it was checked whole: Loader::hot_files)
        if let Some(from) = served
            && source.switched
            && !from.contains(&source.id)
        {
            continue;
        }
        let LayerSource { id, content: out, base, .. } = source;
        let romfs = base.as_ref().map(|b| b.join("romfs")).filter(|d| disk.kind(d) == Some(EntryKind::Dir));
        // (the emulators' other RomFS folders: `romfslite/`, layered under the mod's `romfs/`, and `romfs_ext/`'s IPS
        // patches and stubs, docs/modding/files.md)
        let romfslite = base.as_ref().map(|b| b.join("romfslite")).filter(|d| disk.kind(d) == Some(EntryKind::Dir));
        let romfs_ext = base.as_ref().map(|b| b.join("romfs_ext")).filter(|d| disk.kind(d) == Some(EntryKind::Dir));
        let patches = base.as_ref().map(|b| b.join("patches")).filter(|d| disk.kind(d) == Some(EntryKind::Dir));
        // (the game language the run is played in, when this mod adds it: its texts' folder)
        let language = source
            .language
            .as_ref()
            .and_then(|a| base.clone().map(|b| (a, b)))
            .filter(|(a, b)| disk.kind(&b.join(language::rel(&a.lang.id))) == Some(EntryKind::Dir));
        if out.is_none()
            && romfs.is_none()
            && romfslite.is_none()
            && romfs_ext.is_none()
            && patches.is_none()
            && language.is_none()
        {
            continue;
        }
        layer += 1;
        names.push(id.clone());
        let mut n = 0;
        let had = (parts.patches.len(), parts.members.len(), parts.assets.len());
        if let Some(out) = &out {
            // (its content stage's outputs, as its own files: its own romfs folder's after them win a path)
            let r = out.join("romfs");
            if disk.kind(&r) == Some(EntryKind::Dir) {
                n += add_tree(disk, b, &r, "", layer, 0, &mut parts);
            }
            let p = out.join("patches");
            if disk.kind(&p) == Some(EntryKind::Dir) {
                add_patches(disk, &p, "content/patches", layer, 0, &mut parts.patches);
            }
            let mut specs: Vec<String> = disk
                .list(&out.join("packs"))
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.kind == EntryKind::File)
                .filter_map(|e| e.name)
                .filter(|n| n.ends_with(".txt"))
                .collect();
            specs.sort();
            for spec in specs {
                parts.packs.push(content::merge::NewPack {
                    layer,
                    spec: out.join("packs").join(spec),
                    dir: out.clone(),
                });
            }
        }
        // (as the emulators layer them: the mod's romfs/ over its romfslite/, a later copy of the layer's taking a path)
        if let Some(root) = &romfslite {
            n += add_tree(disk, b, root, "", layer, 0, &mut parts);
        }
        if let Some(root) = &romfs {
            n += add_tree(disk, b, root, "", layer, 0, &mut parts);
        }
        if let Some(out) = &out {
            // (an asset patch of a path its content stage made a file at, such as an alias's copy of a game file under
            // a new name, applies onto that file: the game has none there. The file is the stage walk's copy of the
            // patch's RomFS key, any case, with its own host path and spelling, as the content view finds it; a copy
            // the mod's own folders put there after it took its place, and is served whole)
            let stage = disk.host_path(&out.join("romfs"));
            for a in parts.assets[had.2..].iter_mut() {
                let Some(e) = b.find(&content::layers::key(&a.rel)) else { continue };
                if let Some(c) = e.copies().iter().find(|c| c.layer == layer && !c.made && c.host.starts_with(&stage)) {
                    a.onto = Some(c.host.clone());
                    a.rel = e.rel().to_owned();
                }
            }
        }
        if let Some(root) = &romfs_ext {
            add_ext(disk, root, "", layer, 0, &mut parts.ext);
        }
        if let Some(p) = &patches {
            add_patches(disk, p, "patches", layer, 0, &mut parts.patches);
        }
        if let Some((a, root)) = &language {
            match rom.and_then(|r| language::target(r, &a.lang.base)) {
                Some(target) => {
                    let bad = language::patches(disk, root, &a.lang.id, &target, layer, &mut parts.patches);
                    if !again {
                        for why in bad {
                            warn(&format!("mods: {}: game language {}: {why}", id, a.lang.id));
                        }
                    }
                }
                None if !again && rom.is_some() => warn(&format!(
                    "mods: {}: game language {}: the game has no text archive of {}: its texts are not applied",
                    id, a.lang.id, a.lang.base
                )),
                None => {}
            }
        }
        let (np, nm, na) = (parts.patches.len() - had.0, parts.members.len() - had.1, parts.assets.len() - had.2);
        if !again {
            log(&format!(
                "mods: {}: {n} RomFS files{}{}{}",
                id,
                if na > 0 { format!(" ({na} of them asset patches)") } else { String::new() },
                if nm > 0 { format!(", {nm} member files") } else { String::new() },
                if np > 0 { format!(", {np} typed patches") } else { String::new() }
            ));
        }
        files += n;
    }
    let mut merged = None;
    if layer > 0 {
        match rom {
            Some(rom) => {
                let name = |l: usize| names.get(l).cloned().unwrap_or_default();
                merged = Some(content::merge::merge(b, &parts, rom, cache_dir, &name));
            }
            None if !parts.is_empty() => {
                warn(
                    "mods: the mods' asset patches, member files and typed patches are not applied: this run reads no \
                     game files",
                );
            }
            None => {}
        }
    }
    let archives: SharedArchives = merged
        .iter()
        .flat_map(|m| &m.archives)
        .map(|(key, copies)| {
            let of = copies.iter().filter_map(|(l, lost)| Some((names.get(*l)?.clone(), *lost)));
            (key.clone(), of.collect())
        })
        .collect();
    (files, layer, merged, archives)
}

/// Every file and folder under `dir` added to the table being built as layer `layer`'s (`rel`: `dir`'s RomFS path,
/// `""` for the `romfs` folder itself), by name order, links left out: how many files. A folder named as an archive
/// (its name ends in `.zs`, any case) is not a folder of the RomFS: its files are members of that archive, by their
/// path inside it ([`content::merge::MemberFile`], into `parts.members`). A file whose name ends in `.lspatch` (any
/// case) is an asset patch of the game's file of its name without it ([`content::merge::AssetPatch`], into
/// `parts.assets`), not a file of the RomFS.
fn add_tree(
    disk: &dyn Disk,
    b: &mut content::layers::Builder<'_>,
    dir: &Path,
    rel: &str,
    layer: usize,
    depth: usize,
    parts: &mut content::merge::Parts,
) -> usize {
    if depth > ROMFS_DEPTH {
        return 0;
    }
    let Some(mut entries) = disk.list(dir) else { return 0 };
    entries.sort_by(|x, y| x.name.cmp(&y.name));
    let mut n = 0;
    for e in entries {
        let Some(name) = e.name else { continue };
        let host = dir.join(&name);
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let key = content::layers::key(&path);
        match e.kind {
            EntryKind::Dir if name.len() > 3 && name.as_bytes()[name.len() - 3..].eq_ignore_ascii_case(b".zs") => {
                add_members(disk, &host, &path, "", layer, 0, &mut parts.members);
            }
            EntryKind::Dir => {
                b.add(&key, &host, &path, 0, 0, true, layer);
                n += add_tree(disk, b, &host, &path, layer, depth + 1, parts);
            }
            EntryKind::File => {
                if let Some(target) = content::binpatch::target_of(&path) {
                    // (the layer's later patch of a path takes the earlier's place, as its later copy does: romfs/'s
                    // over romfslite/'s)
                    let k = content::layers::key(target);
                    parts.assets.retain(|a| a.layer != layer || content::layers::key(&a.rel) != k);
                    parts.assets.push(content::merge::AssetPatch {
                        layer,
                        rel: target.to_owned(),
                        host: disk.host_path(&host),
                        onto: None,
                    });
                } else {
                    let (size, mtime) = disk.meta(&host).unwrap_or((0, 0));
                    b.add(&key, &disk.host_path(&host), &path, size, mtime, false, layer);
                }
                n += 1;
            }
            EntryKind::Other => {}
        }
    }
    n
}

/// The IPS patches (`<path>.ips`) and stubs (`<path>.stub`) under `dir`, an emulator mod's `romfs_ext/` folder (`rel`:
/// `dir`'s path in it), any case, links and other files left out.
fn add_ext(disk: &dyn Disk, dir: &Path, rel: &str, layer: usize, depth: usize, out: &mut Vec<content::merge::ExtFile>) {
    if depth > ROMFS_DEPTH {
        return;
    }
    let Some(mut entries) = disk.list(dir) else { return };
    entries.sort_by(|x, y| x.name.cmp(&y.name));
    for e in entries {
        let Some(name) = e.name else { continue };
        let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        match e.kind {
            EntryKind::Dir => add_ext(disk, &dir.join(&name), &path, layer, depth + 1, out),
            EntryKind::File => {
                let lower = name.to_ascii_lowercase();
                let kind = if lower.ends_with(".ips") && lower.len() > 4 {
                    content::merge::ExtKind::Ips
                } else if lower.ends_with(".stub") && lower.len() > 5 {
                    content::merge::ExtKind::Stub
                } else {
                    continue;
                };
                let cut = if kind == content::merge::ExtKind::Ips { 4 } else { 5 };
                out.push(content::merge::ExtFile {
                    layer,
                    rel: path[..path.len() - cut].to_owned(),
                    kind,
                    host: disk.host_path(&dir.join(&name)),
                });
            }
            EntryKind::Other => {}
        }
    }
}

/// The member files under `dir`, a mod's folder named as the archive `archive` (`member`: `dir`'s path inside it),
/// links left out.
fn add_members(
    disk: &dyn Disk,
    dir: &Path,
    archive: &str,
    member: &str,
    layer: usize,
    depth: usize,
    out: &mut Vec<content::merge::MemberFile>,
) {
    if depth > ROMFS_DEPTH {
        return;
    }
    let Some(mut entries) = disk.list(dir) else { return };
    entries.sort_by(|x, y| x.name.cmp(&y.name));
    for e in entries {
        let Some(name) = e.name else { continue };
        let sub = if member.is_empty() { name.clone() } else { format!("{member}/{name}") };
        match e.kind {
            EntryKind::Dir => add_members(disk, &dir.join(&name), archive, &sub, layer, depth + 1, out),
            EntryKind::File => out.push(content::merge::MemberFile {
                layer,
                archive: archive.to_owned(),
                member: sub,
                host: disk.host_path(&dir.join(&name)),
            }),
            EntryKind::Other => {}
        }
    }
}

/// The typed patch files under `dir` (`*.json`, at any depth, links and `.` names left out) as layer `layer`'s, each
/// named by its path in the mod's folder (`rel`: `dir`'s).
fn add_patches(
    disk: &dyn Disk,
    dir: &Path,
    rel: &str,
    layer: usize,
    depth: usize,
    out: &mut Vec<content::merge::PatchFile>,
) {
    if depth > 16 {
        return;
    }
    let Some(mut entries) = disk.list(dir) else { return };
    entries.sort_by(|x, y| x.name.cmp(&y.name));
    for e in entries {
        let Some(name) = e.name.filter(|n| !n.starts_with('.')) else { continue };
        let sub = format!("{rel}/{name}");
        match e.kind {
            EntryKind::Dir => add_patches(disk, &dir.join(&name), &sub, layer, depth + 1, out),
            EntryKind::File if name.to_ascii_lowercase().ends_with(".json") => {
                out.push(content::merge::PatchFile {
                    layer,
                    name: sub,
                    host: disk.host_path(&dir.join(&name)),
                    text: None,
                });
            }
            _ => {}
        }
    }
}

/// Why a manifest is refused, as its row says: `mod.toml, <field>: <why>` (`mod.toml: <why>` for the file; a TOML
/// syntax error's own `mod.toml:<line>: <why>`).
fn manifest_why(e: &manifest::ManifestError) -> String {
    let name = manifest::file::NAME;
    if !e.field.is_empty() {
        format!("{name}, {e}")
    } else if e.message.starts_with(name) {
        e.message.clone()
    } else {
        format!("{name}: {}", e.message)
    }
}

/// Why a mod does not load, as its row says: the reason's words and its code.
fn off_why(reason: OffReason, other: Option<&str>) -> String {
    match other {
        Some(o) if !o.is_empty() => format!("{} ({}: {o})", reason.text(), reason.code()),
        _ => format!("{} ({})", reason.text(), reason.code()),
    }
}

/// Whether a row's switch takes effect while the game runs: a script mod with no files the start serves. Never a
/// texture pack (the renderer's replacements are chosen at the start), nor one with code or cheats.
/// A mod off whose files nothing could be built without.
const STILL_SERVED: &str = "Still served until the next start.";

/// A mod on whose files the running game has no room for.
const NO_ROOM: &str = "Applies at the next start: a file of it is larger than what the running game made room for.";

fn row_live(r: &Row, m: &ModManifest) -> bool {
    !m.lists(Permission::GfxTextures) && m.has_script() && !r.files && !r.fixed
}

/// A native system mod's manifest as the loader and the resolver see it: its id, name, version and permissions,
/// checked as a `mod.toml`'s would be.
fn native_manifest(m: &crate::mods::Manifest) -> Result<ModManifest, String> {
    let mut perms: Vec<String> = m.permissions.iter().map(|p| (*p).to_owned()).collect();
    perms.dedup();
    let text = serde_json::json!({
        "id": m.id,
        "name": m.name,
        "version": m.version,
        "permissions": perms,
        "multiplayer": "all",
    });
    let mut parsed = manifest::parse(text.to_string().as_bytes(), Reader::System).map_err(|e| e.to_string())?;
    parsed.system =
        Some(manifest::SystemBlock { always: m.enabled == Enabled::Always, required: m.required, title_skip: None });
    Ok(parsed)
}

#[cfg(test)]
mod tests;

/// A package as the files `code_mods` reads of a mod.
struct PackageRead<'a>(&'a dyn package::Package);

impl code_mods::ModRead for PackageRead<'_> {
    fn kind(&self, rel: &str) -> Option<code_mods::Kind> {
        let names = self.0.names();
        if names.iter().any(|n| n == rel) {
            return Some(code_mods::Kind::File);
        }
        let dir = format!("{rel}/");
        names.iter().any(|n| n.starts_with(&dir)).then_some(code_mods::Kind::Dir)
    }

    fn list(&self, rel: &str) -> Vec<(String, code_mods::Kind)> {
        let dir = format!("{rel}/");
        let mut out: Vec<(String, code_mods::Kind)> = Vec::new();
        for n in self.0.names() {
            let Some(rest) = n.strip_prefix(&dir) else { continue };
            let e = match rest.split_once('/') {
                Some((d, _)) => (d.to_owned(), code_mods::Kind::Dir),
                None => (rest.to_owned(), code_mods::Kind::File),
            };
            if !out.contains(&e) {
                out.push(e);
            }
        }
        out
    }

    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>> {
        self.0.read(rel, usize::try_from(max).unwrap_or(usize::MAX)).ok()
    }
}

/// A mod whose `reshade/` folder cannot be read now: its presets as they were, so the effect in use goes on.
fn keep_presets(out: &mut Vec<crate::reshade::Pack>, before: &[crate::reshade::Pack], id: &str, why: &str) {
    let was = before.iter().find(|p| p.mod_id == id);
    let what = if was.is_some() { "kept as they were" } else { "not used" };
    warn(&format!("mods: {id}: its ReShade presets are {what}: {why}"));
    out.extend(was.cloned());
}

/// The files of `root`'s `reshade/` folder (links never followed), within [`crate::reshade`]'s limits.
fn reshade_files(disk: &dyn Disk, root: &Path) -> Result<Vec<crate::reshade::File>, String> {
    use crate::reshade::{FILE_BYTES_MAX, FILES_MAX, MOD_BYTES_MAX};
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut folders = vec![String::from("reshade")];
    let mut seen = 0usize;
    while let Some(folder) = folders.pop() {
        let dir = root.join(&folder);
        let Some(entries) = disk.list(&dir) else {
            // (a folder that is there and cannot be listed is not an empty one; one that is not there holds nothing)
            if disk.kind(&dir) == Some(EntryKind::Dir) {
                return Err(format!("{folder}/ cannot be read"));
            }
            continue;
        };
        for e in entries {
            let Some(name) = e.name.filter(|n| crate::disk::part_ok(n)) else { continue };
            seen += 1;
            if seen > FILES_MAX * 2 {
                return Err(format!("more than {FILES_MAX} files under reshade/"));
            }
            let rel = format!("{folder}/{name}");
            match e.kind {
                EntryKind::Dir if rel.split('/').count() < 8 => folders.push(rel),
                EntryKind::File => {
                    let bytes = disk.read_inside(root, &rel, FILE_BYTES_MAX).map_err(|e| format!("{rel}: {e}"))?;
                    total += bytes.len();
                    if total > MOD_BYTES_MAX || out.len() >= FILES_MAX {
                        return Err(format!("reshade/ holds more than {FILES_MAX} files or {MOD_BYTES_MAX} bytes"));
                    }
                    out.push((rel["reshade/".len()..].to_owned(), std::borrow::Cow::Owned(bytes)));
                }
                _ => {}
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
