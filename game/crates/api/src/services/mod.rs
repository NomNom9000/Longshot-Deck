//! The services, and the set of them, [`Services`]: one value owned by the runtime on the main thread, holding every
//! service typed (no global tables), and what each mod that runs is ([`Services::mod_starting`],
//! [`Services::mod_stopped`]).
//!
//! The generated `<Namespace>Api` traits take `&self` (a script's callback may call the API while a call is made), so
//! each service keeps its state in a `RefCell` of its own. Everything here runs on the main thread; a service never
//! holds a borrow across a call back into a script (`CallHost::call_now`) or across another service's call.
//!
//! `Services` implements the generated `ApiServices` and every namespace and handle trait (one file each here), and
//! [`Services::frame`] steps them all once a phase, firing the events in their order. Every write to the game's state
//! goes through the undo journal: a flag, an item, memory, a placement as a [`Write`], and whatever lives while the mod
//! runs (a rule, an effect, a shape, a sound, a hook) as a [`Live`] effect undone at its stop. What the services need
//! of the host and of `longshot-game` (the renderer's post-process passes and world layer, the game's memory, the
//! audio output and decoder, the reader of the game's data) are the traits of [`host`], given by
//! [`Services::set_hosts`]; with one missing, its feature is off.
//!
//! [`ModApi`] is what a native mod's [`ModCx`] lends: its id, its grants, its journal, and typed accessors to the
//! services, each checked against the permissions its manifest declares exactly as the script bindings check them.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use game_sites::MainThread;

use crate::bindings::Permission;
use crate::call::ModId;
use crate::claims::Claims;
use crate::disk::Disk;
use crate::error::{ApiError, ApiResult};
use crate::journal::{Journal, Live, LiveKey, Write};
use crate::manifest::ModManifest;
use crate::mods::ModCx;
use crate::perms::{Grants, Perms};
use crate::settings::options::{MemOptions, OptionsFile};
use crate::settings::{Publish, Published, SettingSwitch, SettingValue, Settings};
use crate::storage::{Scope, Storage, StorageConfig};
use crate::value::Value;

pub mod actors;
pub mod animations;
pub mod audio;
pub mod audio_mix;
mod benchmark;
pub mod calls;
pub mod camera;
pub mod coat;
pub mod content;
pub mod curve;
mod dev;
pub mod devices;
pub mod features;
pub mod files;
mod flag_exps;
mod frame;
pub mod game;
pub mod gfx;
pub mod gfx_output;
pub mod gfx_programs;
pub mod hooks;
pub mod host;
pub mod i18n;
pub mod images;
pub mod input;
pub mod inspect;
pub mod items;
mod lock_on;
pub mod longshot;
pub mod map;
pub mod materials;
pub mod memory;
pub mod menu_flow;
pub mod menu_input;
pub mod models;
pub mod mods_host;
pub mod native;
pub mod nav;
pub mod net;
mod nfd_fold;
pub mod notices;
pub mod ogg;
pub mod output;
pub mod pad_routes;
mod particles;
mod pause_menu;
pub mod poses;
mod progress;
mod progress_host;
pub mod recordings;
pub mod renderer_reasons;
pub mod restart_note;
pub mod rules;
pub mod served;
pub mod settings_host;
mod settings_push;
pub mod shared;
mod slots;
mod stats;
mod store;
pub mod time;
mod title_menu;
pub mod together;
pub mod ui;
pub mod ui_map;
pub mod world;
pub mod writes;

pub use longshot::LogLevel;

/// What the services are made with.
pub struct ServicesConfig {
    /// The files.
    pub disk: Arc<dyn Disk>,
    /// `<user>/modstore`.
    pub storage_root: PathBuf,
    /// `<profile>/saves/modstore` when the run keeps its saves in a launcher profile: the per-save stores' root (`StorageConfig`'s
    /// `save_root`) and of the mods' grant queue ([`items::journal_path`]); `None` under `storage_root`.
    pub save_storage_root: Option<PathBuf>,
    /// The save profile the run plays in when it is a mod's own (`StorageConfig::save_profile`; its grant queue a file
    /// of its own too).
    pub save_profile: Option<String>,
    /// The run plays a launcher profile (`LONGSHOT_PROFILE`, as the builder gave it): its mods' grant queue is its saves'
    /// own ([`items::journal_path`]) even when its saves folder is the user folder (no `save_storage_root` then).
    pub launcher_profile: bool,
    /// The profile's `profile.json`'s path (the storage profile's), when the run has a profile.
    pub mods_list: Option<String>,
    /// The save folder's last part, `None` before the game mounted its saves.
    pub save_user: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// `longshot_options.ini`'s lines.
    pub options: Arc<dyn OptionsFile>,
    /// A mod's setting set for this run (a mod test's, `LONGSHOT_SET`'s).
    pub setting_switch: SettingSwitch,
}

/// An event a service has for the mods, at its point of the phase: its schema path, the one mod it is for (`None`:
/// every mod subscribed), its payload.
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    /// The event's path (`"settings.changed"`).
    pub path: &'static str,
    /// The mod it is for.
    pub to: Option<ModId>,
    /// Its payload.
    pub payload: Value,
}

/// An event's number in the generated table (`bindings::EVENTS`), by its path.
#[must_use]
pub fn event_number(path: &str) -> Option<u16> {
    crate::bindings::EVENTS.iter().position(|e| e.path == path).and_then(|i| u16::try_from(i).ok())
}

/// Every service, with its per-mod state. Owned by the runtime, on the main thread.
pub struct Services {
    /// The undo journal.
    pub journal: RefCell<Journal>,
    /// Permissions and the prompt.
    pub perms: RefCell<Perms>,
    /// Claims.
    pub claims: RefCell<Claims>,
    /// The mods' stores.
    pub storage: RefCell<Storage>,
    /// Settings.
    pub settings: RefCell<Settings>,
    manifests: RefCell<BTreeMap<ModId, Arc<ModManifest>>>,
    running: RefCell<BTreeMap<ModId, bool>>,
    /// The mods loaded in this run with no code (no entry: the loader's `Content` rows, their content and data alone).
    loaded_no_code: RefCell<BTreeSet<ModId>>,
    log: RefCell<longshot::LogState>,
    /// The running mods in the order they started (the load order): timers and events go in it. Shared, so that a
    /// step that walks it while it calls the mods (who may start or stop one) takes it for one count, not a copy.
    load_order: RefCell<Rc<Vec<ModId>>>,
    /// The handles of `storage.save.flags.of`: each the id of the mod whose flags it reaches.
    save_flags_of: RefCell<slots::Slots<String>>,
    frame_no: Cell<u64>,
    game_events: RefCell<game::GameEvents>,
    writes: RefCell<writes::Writes>,
    timers: RefCell<time::Timers>,
    i18n: RefCell<i18n::I18n>,
    notices: RefCell<notices::Board>,
    notice_owners: RefCell<notices::Owners>,
    dev: RefCell<dev::Dev>,
    camera: RefCell<camera::CameraService>,
    input: RefCell<input::InputService>,
    items: RefCell<items::ItemsService>,
    rules: RefCell<rules::RulesService>,
    actors: RefCell<actors::ActorsService>,
    world: RefCell<world::WorldService>,
    nav: RefCell<nav::NavService>,
    pause_menu: RefCell<pause_menu::PauseMenuService>,
    map: RefCell<map::MapService>,
    title_menu: RefCell<title_menu::TitleMenuService>,
    progress: RefCell<progress::ProgressService>,
    settings_host: RefCell<settings_host::SettingsHostService>,
    mods_host: RefCell<mods_host::ModsHostService>,
    progress_host: RefCell<progress_host::ProgressHostService>,
    memory: RefCell<memory::MemoryService>,
    hooks: RefCell<hooks::HooksService>,
    /// The host's parts, given once at start ([`Services::set_hosts`]): shared, so a service takes one for a count.
    hosts: RefCell<Rc<host::Hosts>>,
    gfx: RefCell<gfx::GfxService>,
    programs: RefCell<gfx_programs::ProgramsService>,
    coat: RefCell<coat::CoatService>,
    particles: RefCell<particles::ParticlesService>,
    pad: RefCell<pad_routes::PadRoutesService>,
    models: RefCell<models::ModelsService>,
    files: RefCell<files::FilesService>,
    /// The numbers the mods give (`player.provideStat`) and the placements' flags read (`game.flags.placement`).
    provided: RefCell<game::Provided>,
    romfs_loads: RefCell<memory::RomfsLoads>,
    content: RefCell<content::ContentService>,
    audio: RefCell<audio::AudioService>,
    together: RefCell<together::TogetherService>,
    shared: RefCell<shared::SharedService>,
    net: RefCell<net::NetService>,
    /// UI (`longshot/ui`'s channel).
    pub(crate) ui: RefCell<ui::UiService>,
    /// The inspector's view and asks.
    pub(crate) inspect: RefCell<inspect::InspectState>,
    /// The mods' last lines (shared with the workers' services and the engine).
    pub(crate) log_rings: inspect::LogRings,
    pub(crate) start: RefCell<Option<native::StartInfo>>,
    /// Each native mod's manifest (its sites the only ones its handlers may use), set at its start.
    pub(crate) natives: RefCell<BTreeMap<ModId, &'static crate::mods::Manifest>>,
    /// The save profile the run plays in (`storage.saves`), as `game_init` chose it ([`Services::set_saves`]).
    pub(crate) saves: RefCell<crate::profiles::Run>,
    /// What `storage.saves.slots()` read of the saves' play times, kept for its next call.
    pub(crate) play_times: RefCell<crate::save_start::PlayTimes>,
    /// Features a fake game took away ([`Services::set_removed_features`]).
    removed_features: RefCell<Vec<String>>,
    /// Preview features a fake game has ([`Services::set_previews_on`]).
    previews_on: RefCell<Vec<String>>,
    /// [`Services::feature`]'s answers, kept until one of their inputs changes.
    features_here: RefCell<Option<features::FeatureBits>>,
    disk: Arc<dyn Disk>,
}

impl Services {
    /// Whether a running mod holds `p` (a system module's step reads nothing while none does): one bit test while none
    /// does (the frame's usual case), with no parse or lookup.
    pub(crate) fn held_by_any_p(&self, p: Permission) -> bool {
        let perms = self.perms.borrow();
        perms.running_bits() & p.bit() != 0 && self.running.borrow().keys().any(|id| perms.holds_p(id.as_str(), p))
    }
}

impl Services {
    /// The services, over these places.
    #[must_use]
    pub fn new(cfg: ServicesConfig) -> Self {
        // (the mods' grants with the saves they are for: a launcher profile's, a mod's save profile's, else the user
        // folder's, items::journal_path)
        let items_file = items::journal_path(
            &cfg.storage_root,
            cfg.save_storage_root.as_deref(),
            cfg.save_profile.as_deref(),
            cfg.launcher_profile,
        );
        // Screenshots belong to the player even when a pack supplies its own mod store.
        let shots_dir = host_sys::paths::dir(host_sys::paths::Dir::User)
            .as_deref()
            .or_else(|| cfg.storage_root.parent())
            .map(|user| user.join("screenshots"));
        let storage = Storage::new(StorageConfig {
            disk: Arc::clone(&cfg.disk),
            root: cfg.storage_root,
            save_root: cfg.save_storage_root,
            save_profile: cfg.save_profile,
            mods_list: cfg.mods_list,
            save_user: cfg.save_user,
        });
        Services {
            journal: RefCell::new(Journal::new()),
            perms: RefCell::new(Perms::new()),
            claims: RefCell::new(Claims::new()),
            storage: RefCell::new(storage),
            settings: RefCell::new(Settings::new(cfg.options, cfg.setting_switch)),
            manifests: RefCell::new(BTreeMap::new()),
            running: RefCell::new(BTreeMap::new()),
            loaded_no_code: RefCell::default(),
            log: RefCell::default(),
            load_order: RefCell::default(),
            save_flags_of: RefCell::new(slots::Slots::new(crate::bindings::HandleType::SaveFlagsOf, store::FLAGS_OF)),
            frame_no: Cell::new(0),
            game_events: RefCell::default(),
            writes: RefCell::default(),
            timers: RefCell::default(),
            i18n: RefCell::default(),
            notices: RefCell::default(),
            notice_owners: RefCell::default(),
            dev: RefCell::default(),
            camera: RefCell::default(),
            input: RefCell::default(),
            items: RefCell::new(items::ItemsService::with_path(items_file)),
            rules: RefCell::default(),
            actors: RefCell::default(),
            world: RefCell::default(),
            nav: RefCell::default(),
            pause_menu: RefCell::default(),
            map: RefCell::default(),
            title_menu: RefCell::default(),
            progress: RefCell::default(),
            settings_host: RefCell::default(),
            mods_host: RefCell::default(),
            progress_host: RefCell::default(),
            memory: RefCell::default(),
            hooks: RefCell::default(),
            hosts: RefCell::default(),
            gfx: RefCell::new(gfx::GfxService::with_shots_dir(shots_dir)),
            programs: RefCell::default(),
            coat: RefCell::default(),
            particles: RefCell::default(),
            pad: RefCell::default(),
            models: RefCell::default(),
            files: RefCell::default(),
            provided: RefCell::default(),
            romfs_loads: RefCell::default(),
            content: RefCell::default(),
            audio: RefCell::default(),
            together: RefCell::default(),
            shared: RefCell::default(),
            net: RefCell::default(),
            ui: RefCell::default(),
            inspect: RefCell::default(),
            log_rings: inspect::LogRings::default(),
            start: RefCell::default(),
            natives: RefCell::default(),
            saves: RefCell::default(),
            play_times: RefCell::default(),
            removed_features: RefCell::default(),
            previews_on: RefCell::default(),
            features_here: RefCell::default(),
            disk: Arc::clone(&cfg.disk),
        }
    }

    /// The save profile the run plays in, as `game_init` chose it (`api::profiles`): the player's own saves until set.
    pub fn set_saves(&self, run: crate::profiles::Run) {
        *self.saves.borrow_mut() = run;
    }

    /// Services for a test: the stores under `/u/modstore` of `disk`, an options file in memory.
    #[must_use]
    pub fn for_tests(disk: Arc<dyn Disk>) -> Self {
        Self::new(Self::config_for_tests(disk))
    }

    /// Their configuration, for a test that changes a part of it.
    pub fn config_for_tests(disk: Arc<dyn Disk>) -> ServicesConfig {
        ServicesConfig {
            disk,
            storage_root: "/u/modstore".into(),
            save_storage_root: None,
            save_profile: None,
            launcher_profile: false,
            mods_list: None,
            save_user: Box::new(|| None),
            options: Arc::new(MemOptions::default()),
            setting_switch: Box::new(|_, _| None),
        }
    }

    /// A mod's manifest, as the loader chose it (the services read its settings, save flags and permissions).
    pub fn set_manifest(&mut self, id: &ModId, m: Option<Arc<ModManifest>>) {
        match m {
            Some(m) => {
                self.manifests.get_mut().insert(id.clone(), m);
            }
            None => {
                self.manifests.get_mut().remove(id);
            }
        }
    }

    /// A mod's manifest.
    #[must_use]
    pub fn manifest(&self, id: &str) -> Option<Arc<ModManifest>> {
        self.manifests.borrow().get(&ModId::new(id)).cloned()
    }

    /// The mods that run now, with their manifests.
    #[must_use]
    pub fn running(&self) -> Vec<(String, Arc<ModManifest>)> {
        let manifests = self.manifests.borrow();
        self.running
            .borrow()
            .keys()
            .filter_map(|id| manifests.get(id).map(|m| (id.to_string(), Arc::clone(m))))
            .collect()
    }

    /// Whether a mod runs now (started, not stopped).
    #[must_use]
    pub fn runs(&self, id: &ModId) -> bool {
        self.running.borrow().contains_key(id)
    }

    /// Whether a mod is loaded in this run: running (its code started, not stopped), or loaded with no code (a mod with
    /// no entry: its content and data, [`Self::set_loaded_without_code`]). The one rule for what reaches a mod that need not
    /// run (its save flags: `storage.save.flags.of`, `save.flagChanged`, the inspector's): a mod with an entry is
    /// loaded only while it runs, so a stopped one is not.
    #[must_use]
    pub fn loaded_in_run(&self, id: &ModId) -> bool {
        self.runs(id) || self.loaded_no_code.borrow().contains(id)
    }

    /// The loader's mods with no code loaded in this run, given whole (the loader's `Content` rows: a switch, a removal
    /// or a new start gives the set again), after their manifests ([`Self::set_manifest`]). Each one's storage is opened
    /// before its flags are reached ([`Self::flags_store_without_code`]).
    pub fn set_loaded_without_code(&mut self, main: &MainThread, ids: BTreeSet<ModId>) {
        for id in &ids {
            self.flags_store_without_code(main, id);
        }
        *self.loaded_no_code.get_mut() = ids;
    }

    /// A mod with no code loaded in this run (`true`) or not any more (the testing game's start and stop of one), its
    /// storage opened first as [`Self::set_loaded_without_code`] opens it.
    pub fn loaded_without_code_one(&mut self, main: &MainThread, id: &ModId, on: bool) {
        if on {
            self.flags_store_without_code(main, id);
        }
        let set = self.loaded_no_code.get_mut();
        if on {
            set.insert(id.clone());
        } else {
            set.remove(id);
        }
    }

    /// A mod with no code never starts, so no start opens its storage ([`Self::mod_starting`]), yet its save flags are
    /// reached once it is counted loaded (by the mods joined to it, by the inspector). So the store of one that declares
    /// save flags is opened here first, as a start opens a running mod's: at its manifest's version, the save's moments
    /// followed. A slot's data that a newer version of the mod wrote is then refused and kept as it is
    /// (`NewerDataError`), and what is written is stamped with this version, where a store first made by a flag's read
    /// would take any version's data and write it again as version 0.0.0. Given again (the loader's set, a mod updated
    /// in the session): what it wrote stays, the version is the manifest's now. One that declares no flag has nothing
    /// reached: no store.
    fn flags_store_without_code(&mut self, main: &MainThread, id: &ModId) {
        let Some(ver) = self.manifests.get_mut().get(id).filter(|m| !m.save_flags.is_empty()).map(|m| m.version) else {
            return;
        };
        let storage = self.storage.get_mut();
        storage.watch(main);
        storage.attach(main, id.as_str(), ver);
    }

    /// [`Self::runs`] by the id's text, with no id made.
    #[must_use]
    pub fn runs_id(&self, id: &str) -> bool {
        self.running.borrow().contains_key(id)
    }

    /// Whether a write to the game queued by `id` is made: it runs, or it is the live test runner of a mod that runs
    /// (`tests:<id>`, which holds its mod's grants). A runner is live from its start to its stop, to a start that
    /// failed, or to the next runner made ([`crate::perms::Perms::runner_parent`]).
    #[must_use]
    pub fn writes_from(&self, id: &ModId) -> bool {
        self.runs(id) || self.perms.borrow().runner_parent(id.as_str()).is_some_and(|of| self.runs_id(of))
    }

    /// The ids of the mods that run now, in id order.
    #[must_use]
    pub fn running_ids(&self) -> Vec<ModId> {
        self.running.borrow().keys().cloned().collect()
    }

    /// Whether a running mod is one of Longshot's system mods.
    #[must_use]
    pub fn is_system(&self, id: &ModId) -> bool {
        self.running.borrow().get(id).copied().unwrap_or(false)
    }

    /// Whether a mod holds a permission now (by its schema name).
    #[must_use]
    pub fn holds(&self, id: &ModId, permission: &str) -> bool {
        self.perms.borrow().has(id.as_str(), permission)
    }

    /// [`Services::holds`] of a schema permission: a lookup and a bit test, no parse.
    #[must_use]
    pub fn holds_p(&self, id: &ModId, p: Permission) -> bool {
        self.perms.borrow().holds_p(id.as_str(), p)
    }

    /// Whether an event or a filter of `p` reaches what the mod subscribed to ([`crate::perms::Perms::delivers`]).
    #[must_use]
    pub fn delivers(&self, id: &ModId, p: Permission) -> bool {
        self.perms.borrow().delivers(id.as_str(), p)
    }

    /// A mod starts with these grants: its storage opened (granted `storage`), its settings' store, a system mod's
    /// settings that were the engine's taken once.
    pub fn mod_starting(&mut self, main: &MainThread, id: &ModId, m: &Arc<ModManifest>, grants: &Grants, system: bool) {
        self.manifests.get_mut().insert(id.clone(), Arc::clone(m));
        self.perms.get_mut().started(id.as_str(), grants.clone());
        self.pause_menu_followers(id);
        let storage = self.storage.get_mut();
        // (any mod may write the game's state, so the journal follows the saves whatever it holds)
        storage.watch(main);
        if grants.holds(Permission::Storage) {
            storage.attach(main, id.as_str(), m.version);
        }
        let settings = self.settings.get_mut();
        settings.attach(main, storage, id.as_str(), m);
        self.running.get_mut().insert(id.clone(), system);
        self.hooks_starting(id, m);
        let order = Rc::make_mut(self.load_order.get_mut());
        order.retain(|o| o != id);
        order.push(id.clone());
    }

    /// A mod stopped (its faults, a switch, its start failed): every live effect it made undone, newest first, its
    /// unsaved writes to the game's state put back at the next frame's writes (each only where the game still holds
    /// what the mod wrote: game/DESIGN.md, "The undo journal"), its claims free, its grants and requests gone.
    pub fn mod_stopped(&mut self, main: &MainThread, id: &ModId) {
        game_core::equipment::drop_owner(id.as_str());
        game_core::quick_select::drop_owner(id.as_str());
        game_core::magic::highlight(id.as_str(), false);
        let live = self.journal.get_mut().take_live(id);
        for l in live {
            (l.undo)(self, main);
        }
        self.journal.get_mut().undo(id);
        self.claims.get_mut().gone(id.as_str());
        self.perms.get_mut().gone(id.as_str());
        self.pause_menu_followers(id);
        self.settings.get_mut().detach(id.as_str());
        self.running.get_mut().remove(id);
        Rc::make_mut(self.load_order.get_mut()).retain(|o| o != id);
        self.log.get_mut().gone(id);
        self.writes.get_mut().gone(id);
        self.timers.get_mut().gone(id);
        self.i18n.get_mut().gone(id);
        self.settings_host.get_mut().gone(id);
        self.input_gone(id);
        self.items_gone(id);
        self.actors_gone(id);
        self.map_gone(id);
        self.world_gone(main, id);
        self.world_images_gone(id);
        self.nav_gone(main, id);
        self.reshade_split_drop(id);
        self.memory_gone(id);
        self.hooks_gone(id);
        self.audio_gone(main, id);
        self.together_gone(id);
        self.net_gone(id);
        self.progress_host_gone(id);
        self.save_flags_of.get_mut().remove_owner(id);
    }

    /// At the acquire phase, before the mods' frame event: the save's moments (the journal follows them), and the
    /// stores' writes handed over. `on_title`: the game's state says the title screen (`None`: it cannot tell).
    pub fn save_frame(&mut self, main: &MainThread, now_ns: i64, on_title: Option<bool>) {
        game_core::quick_select::invalidate_candidates();
        self.storage.get_mut().frame(main, now_ns, on_title, self.journal.get_mut());
        self.sync_grant_slots(main);
    }

    /// `storage.save.loaded` (order 1, after `frame`, before `update`), when the save's data changed.
    pub fn loaded_events(&mut self, main: &MainThread) -> Vec<Outgoing> {
        let storage = self.storage.get_mut();
        storage
            .take_loaded(main)
            .map(|slot| Outgoing {
                path: "storage.save.loaded",
                to: None,
                payload: Value::Record(vec![
                    ("slot".into(), slot.map_or(Value::Null, |s| Value::Int(i64::from(s)))),
                    ("playthroughId".into(), Value::String(storage.playthrough_id().to_string())),
                ]),
            })
            .into_iter()
            .collect()
    }

    /// `settings.changed` and `settings.readChanged` (orders 12 and 13, each change's together) then
    /// `permissions.changed` (order 14), after `update`.
    pub fn changed_events(&mut self, main: &MainThread) -> Vec<Outgoing> {
        let (manifests, running) = (&self.manifests, &self.running);
        let running = || {
            let manifests = manifests.borrow();
            running
                .borrow()
                .keys()
                .filter_map(|id| manifests.get(id).map(|m| (id.to_string(), Arc::clone(m))))
                .collect()
        };
        let mut out: Vec<Outgoing> = self
            .settings
            .get_mut()
            .fire_with(main, self.storage.get_mut(), running)
            .into_iter()
            .map(|(id, path, payload)| Outgoing { path, to: Some(ModId::new(id)), payload })
            .collect();
        // (a keybind changed: the mod's actions on it rebound now, not at its next start)
        for o in &out {
            if let (Some(id), "settings.changed", Some(Value::String(key))) = (&o.to, o.path, o.payload.field("id")) {
                self.actions_rebind(id, key);
            }
        }
        let changed = self.perms.get_mut().fire(main);
        // (a mod whose grants changed has its network grant sent again)
        let mut regrant: Vec<ModId> = changed.iter().map(|(id, _)| ModId::new(id.as_str())).collect();
        regrant.dedup();
        for id in &regrant {
            if !self.holds_p(id, Permission::InputWrite) {
                game_core::equipment::drop_owner(id.as_str());
                game_core::quick_select::drop_owner(id.as_str());
                self.transforms_withdrawn(id);
            }
            if !self.holds_p(id, Permission::StateWrite) {
                game_core::magic::highlight(id.as_str(), false);
            }
            self.net_regrant(id);
        }
        out.extend(changed.into_iter().map(|(id, payload)| Outgoing {
            path: "permissions.changed",
            to: Some(ModId::new(id)),
            payload,
        }));
        out
    }

    /// Publish the menu's values again when the game selected a different area's fog profile.
    pub fn refresh_menu_settings(&self) {
        self.settings.borrow().publish_menu(&self.storage.borrow());
    }

    /// What mod `id`'s row of its setting `key` says beside its help now, for its `<SettingRow>`
    /// (`native.settings.state`): `{hint, locked, shown}` as JSON text ([`crate::settings::RowState`]; `shown` null
    /// unless a lock shows a value of its own). `None` while the settings or the storage are in use (a call from
    /// inside theirs).
    #[must_use]
    pub fn setting_state_json(&self, id: &str, key: &str) -> Option<String> {
        let settings = self.settings.try_borrow().ok()?;
        let storage = self.storage.try_borrow().ok()?;
        let s = settings.row_state(&storage, id, key);
        Some(serde_json::json!({ "hint": s.hint, "locked": s.locked, "shown": s.shown }).to_string())
    }

    /// The Mods tab's value of a setting of a mod's page, made on the main thread: `false` when it is not one of its
    /// values or not editable now (a save's only while a playthrough is open and its mod runs; none while its row is
    /// locked).
    pub fn menu_setting(&mut self, _main: &MainThread, id: &str, key: &str, json: Option<&str>) -> bool {
        let Some(m) = self.manifest(id) else { return false };
        let save = m.setting(key).is_some_and(|(_, s)| s.scope == Scope::Save);
        let editable = !save || (self.runs(&ModId::new(id)) && self.storage.get_mut().save_open());
        self.settings.get_mut().player_set(self.storage.get_mut(), id, &m, key, json, editable)
    }

    /// As [`Services::menu_setting`], for a value the player stored before the game started (a test's start
    /// settings): kept whatever locks its row as the game starts.
    pub fn start_setting(&mut self, _main: &MainThread, id: &str, key: &str, json: Option<&str>) -> bool {
        let Some(m) = self.manifest(id) else { return false };
        let save = m.setting(key).is_some_and(|(_, s)| s.scope == Scope::Save);
        let editable = !save || (self.runs(&ModId::new(id)) && self.storage.get_mut().save_open());
        self.settings.get_mut().player_kept(self.storage.get_mut(), id, &m, key, json, editable)
    }

    /// A live effect a service set up for a mod: its undo runs when the mod stops (newest first), unless the mod takes
    /// it down itself first ([`Services::live_end`]).
    pub(crate) fn live_add(
        &self,
        main: &MainThread,
        id: &ModId,
        what: String,
        undo: impl FnOnce(&Services, &MainThread) + Send + 'static,
    ) -> LiveKey {
        let key = self.live_key();
        self.live_hold(main, id, key, what, undo);
        key
    }

    /// The key of the live effect a service sets up next: kept with its handle from the start, and held with
    /// [`Services::live_hold`] once the handle is there.
    pub(crate) fn live_key(&self) -> LiveKey {
        self.journal.borrow_mut().live_key()
    }

    /// [`Services::live_add`] under a key of [`Services::live_key`].
    pub(crate) fn live_hold(
        &self,
        main: &MainThread,
        id: &ModId,
        key: LiveKey,
        what: String,
        undo: impl FnOnce(&Services, &MainThread) + Send + 'static,
    ) {
        self.journal.borrow_mut().live_at(main, id, key, Live { what, undo: Box::new(undo) });
    }

    /// A live effect the mod took down itself: its entry ends, its undo dropped unrun. Takes what a service's give
    /// handed back (`None`: nothing was held), and says whether there was one.
    pub(crate) fn live_end(&self, key: impl Into<Option<LiveKey>>) -> bool {
        let Some(key) = key.into() else { return false };
        drop(self.journal.borrow_mut().live_done(key));
        true
    }

    /// A service's live handle taken down each way, for its tests: given back, its mod stopped, and given back then its
    /// mod stopped. `make` sets one up for the mod, `give` gives it back, `held` counts the mod's in the service's
    /// table. Once given back, nothing of it is left for the stop to undo.
    #[cfg(test)]
    pub(crate) fn live_handle_ends(
        &mut self,
        make: impl Fn(&Services, &mut crate::call::CallCx<'_>) -> crate::value::Handle,
        give: impl Fn(&Services, &mut crate::call::CallCx<'_>, crate::value::Handle),
        held: impl Fn(&Services, &ModId) -> usize,
    ) {
        use crate::call::CallCx;
        let main = MainThread::for_tests();
        let id = ModId::new("test/live");
        let mut host = together::tests::Host::new();
        let mut cx = CallCx::on_main(&main, &id, &mut host);
        let h = make(&*self, &mut cx);
        assert_eq!(held(&*self, &id), 1, "made");
        give(&*self, &mut cx, h);
        assert_eq!(held(&*self, &id), 0, "given back");
        assert!(self.journal.get_mut().take_live(&id).is_empty(), "given back: nothing left to undo");
        give(&*self, &mut cx, h);
        assert_eq!(held(&*self, &id), 0, "given back twice");

        make(&*self, &mut cx);
        self.mod_stopped(&main, &id);
        assert_eq!(held(&*self, &id), 0, "its mod stopped");

        let h = make(&*self, &mut cx);
        give(&*self, &mut cx, h);
        self.mod_stopped(&main, &id);
        assert_eq!(held(&*self, &id), 0, "given back, then its mod stopped");
        assert!(self.journal.get_mut().take_live(&id).is_empty());
    }

    /// What a native mod is given each time it is called.
    pub fn cx<'a>(&'a mut self, main: &'a MainThread, id: &'a ModId, grants: Grants) -> ModCx<'a> {
        ModCx { main, id, api: ModApi { services: self, main, id, grants } }
    }
}

/// The API as one native mod sees it: its id, its grants, its journal, and the services, each checked against its
/// declared permissions.
pub struct ModApi<'a> {
    services: &'a mut Services,
    main: &'a MainThread,
    id: &'a ModId,
    grants: Grants,
}

impl ModApi<'_> {
    /// The mod's id.
    #[must_use]
    pub fn id(&self) -> &ModId {
        self.id
    }

    /// What it was granted (every permission its manifest lists, for a system mod).
    #[must_use]
    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// `PermissionError` unless it holds `permission`.
    pub fn require(&self, permission: Permission) -> ApiResult<()> {
        if self.grants.holds(permission) { Ok(()) } else { Err(ApiError::permission(permission.name())) }
    }

    /// A short message on screen (`ui.hud`): [`notices`]' bounds, `key` replacing the mod's notice of that key.
    pub fn notify(&mut self, text: &str, key: Option<&str>, seconds: Option<f64>) -> ApiResult<()> {
        self.require(Permission::UiHud)?;
        self.services.notify(self.main, self.id, text, key, seconds)
    }

    /// Its settings (no permission: they are its own).
    pub fn settings(&mut self) -> ModSettings<'_> {
        ModSettings { services: self.services, main: self.main, id: self.id }
    }

    /// Its own data in a scope (`storage`).
    pub fn storage(&mut self, scope: Scope) -> ApiResult<ModStorage<'_>> {
        self.require(Permission::Storage)?;
        Ok(ModStorage { storage: self.services.storage.get_mut(), main: self.main, id: self.id, scope })
    }

    /// The claims it takes and gives back.
    pub fn claims(&mut self) -> ModClaims<'_> {
        ModClaims { claims: self.services.claims.get_mut(), main: self.main, id: self.id }
    }

    /// Its entries in the undo journal: what a service records of its effects, so turning it off undoes them.
    pub fn journal(&mut self) -> ModJournal<'_> {
        ModJournal { journal: self.services.journal.get_mut(), main: self.main, id: self.id }
    }
}

/// A native mod's settings.
pub struct ModSettings<'a> {
    services: &'a mut Services,
    main: &'a MainThread,
    id: &'a ModId,
}

impl ModSettings<'_> {
    /// A setting's value now.
    pub fn get(&self, key: &str) -> ApiResult<SettingValue> {
        self.services.settings.borrow().native_get(self.main, &self.services.storage.borrow(), self.id.as_str(), key)
    }

    /// A toggle's value now (any other's as a switch: not 0).
    pub fn get_bool(&self, key: &str) -> ApiResult<bool> {
        self.get(key).map(|v| bool::of_value(&v))
    }

    /// A setting changed by the mod itself (told back through `setting_changed` at its next frame).
    pub fn set(&mut self, key: &str, value: &SettingValue) -> ApiResult<()> {
        let s = &mut *self.services;
        s.settings.get_mut().native_set(self.main, s.storage.get_mut(), self.id.as_str(), key, value)
    }

    /// A choice row's hints set in place of its declaration's (`None`: the declaration's again), for its next
    /// drawing: a line that says what the renderer does with the choice now (the CRT filter's while the game presents
    /// its own HDR).
    pub fn set_hints(&mut self, key: &str, hints: Option<&'static [&'static str]>) -> ApiResult<()> {
        self.services.settings.get_mut().native_set_hints(self.id.as_str(), key, hints)
    }

    /// The setting's row locked (shown, the player's changes refused), `why` shown under its help; `None` unlocks it.
    /// As `settings.setLocked`.
    pub fn set_locked(&mut self, key: &str, why: Option<&str>) -> ApiResult<()> {
        self.services.settings.get_mut().native_set_locked(self.id.as_str(), key, why)
    }

    /// A setting published for its site handlers on game threads.
    pub fn published<T: Publish + Send + Sync + 'static>(&mut self, key: &str) -> ApiResult<Arc<Published<T>>> {
        let s = &mut *self.services;
        s.settings.get_mut().published(s.storage.get_mut(), self.id.as_str(), key)
    }

    /// Another native system mod's setting published for its site handlers on game threads.
    ///
    /// Rejects script-owned settings; dropped handles are pruned automatically.
    pub fn published_of<T: Publish + Send + Sync + 'static>(
        &mut self,
        mod_id: &str,
        key: &str,
    ) -> ApiResult<Arc<Published<T>>> {
        self.check_other(mod_id)?;
        let s = &mut *self.services;
        s.settings.get_mut().published(s.storage.get_mut(), mod_id, key)
    }
    /// Another system mod's setting set, for a system mod (the cheats' Debug tools turn the developer area's Autosave
    /// off), as that mod's own change.
    pub fn set_of(&mut self, mod_id: &str, key: &str, value: &SettingValue) -> ApiResult<()> {
        self.check_other(mod_id)?;
        let s = &mut *self.services;
        s.settings.get_mut().native_set(self.main, s.storage.get_mut(), mod_id, key, value)
    }

    fn check_other(&self, mod_id: &str) -> ApiResult<()> {
        if self.services.is_system(self.id) && mod_id.starts_with("system/") {
            Ok(())
        } else {
            Err(ApiError::permission("another mod's settings (a system mod's, of a system mod)"))
        }
    }
}

/// A native mod's data in one scope.
pub struct ModStorage<'a> {
    storage: &'a mut Storage,
    main: &'a MainThread,
    id: &'a ModId,
    scope: Scope,
}

impl ModStorage<'_> {
    /// A key's value's JSON text.
    pub fn get(&self, key: &str) -> ApiResult<Option<Arc<str>>> {
        self.storage.get(self.main, self.id.as_str(), self.scope, key)
    }

    /// A key's value set (checked JSON text, at most a value's bytes and depth; `null` takes it out).
    pub fn set(&mut self, key: &str, json: &str) -> ApiResult<()> {
        let v = crate::value::Json::parse(json)?;
        self.storage.set(self.main, self.id.as_str(), self.scope, key, v.as_str())
    }

    /// The scope's keys.
    pub fn keys(&self) -> ApiResult<Vec<String>> {
        self.storage.keys(self.main, self.id.as_str(), self.scope)
    }
}

/// A native mod's claims.
pub struct ModClaims<'a> {
    claims: &'a mut Claims,
    main: &'a MainThread,
    id: &'a ModId,
}

impl ModClaims<'_> {
    /// A claim taken (`ClaimError` naming its holder).
    pub fn take(&mut self, claim: &str) -> ApiResult<()> {
        self.claims.take(self.main, self.id.as_str(), claim)
    }

    /// A claim given back once.
    pub fn release(&mut self, claim: &str) {
        self.claims.release(self.main, self.id.as_str(), claim);
    }
}

/// A native mod's entries in the undo journal.
pub struct ModJournal<'a> {
    journal: &'a mut Journal,
    main: &'a MainThread,
    id: &'a ModId,
}

impl ModJournal<'_> {
    /// A write to the game's saved state, as it was made.
    pub fn write(&mut self, w: Write) {
        self.journal.write(self.main, self.id, w);
    }

    /// A live effect set up: its key, for [`ModJournal::done`].
    pub fn live(&mut self, live: Live) -> LiveKey {
        self.journal.live(self.main, self.id, live)
    }

    /// The mod took a live effect down itself: its undo handed back.
    pub fn done(&mut self, key: LiveKey) -> Option<Live> {
        self.journal.live_done(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemDisk;
    use crate::manifest::{Reader, parse};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_live_effect_ends_once_given_back_or_undone() {
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new("test/live");
        let undone = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let undo = |n: &Arc<std::sync::atomic::AtomicUsize>| {
            let n = Arc::clone(n);
            move |_: &Services, _: &MainThread| {
                n.fetch_add(1, Ordering::Relaxed);
            }
        };
        assert!(!s.live_end(None::<LiveKey>), "nothing held");
        let first = s.live_key();
        let given = s.live_add(&main, &id, "given back".into(), undo(&undone));
        s.live_hold(&main, &id, first, "held".into(), undo(&undone));
        assert!(first < given, "a key is the effect's from before it is held");
        assert!(s.live_end(Some(given)));
        // (again: its entry is gone already)
        s.live_end(given);
        s.mod_stopped(&main, &id);
        assert_eq!(undone.load(Ordering::Relaxed), 1, "only the one still held is undone");
        s.mod_stopped(&main, &id);
        assert_eq!(undone.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_flags_only_mods_write_is_kept_once_a_save_takes_it() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new("app/flags");
        let m =
            Arc::new(parse(b"{\"id\":\"app/flags\",\"name\":\"F\",\"version\":\"1.0.0\"}", Reader::Player).unwrap());
        s.mod_starting(&main, &id, &m, &Grants::default(), false);
        let w = crate::journal::Write::Flag {
            hash: 7,
            kind: crate::journal::FlagKind::Bool,
            name: "f".into(),
            before: 0,
            after: 1,
        };
        s.journal.get_mut().write(&main, &id, w);
        let notes = s.storage.get_mut().notes();
        notes.note(crate::storage::Note::Request);
        notes.note(crate::storage::Note::Written(0));
        s.storage.get_mut().frame(&main, 0, None, s.journal.get_mut());
        assert_eq!(s.journal.get_mut().count(&id).saved, 1, "the save took it: not undone when the mod stops");
    }

    #[test]
    fn a_stopped_mods_live_effects_are_undone_and_its_claims_freed() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new("system/x");
        let m = Arc::new(
            parse(
                b"{\"id\":\"system/x\",\"name\":\"X\",\"version\":\"1.0.0\",\"permissions\":[\"storage\"]}",
                Reader::System,
            )
            .unwrap(),
        );
        let grants = Grants::from_names(["storage"]);
        s.mod_starting(&main, &id, &m, &grants, true);
        let undone = Arc::new(AtomicBool::new(false));
        {
            let mut cx = s.cx(&main, &id, grants.clone());
            let u = Arc::clone(&undone);
            cx.api
                .journal()
                .live(Live { what: "a rule".into(), undo: Box::new(move |_, _| u.store(true, Ordering::Relaxed)) });
            cx.api.claims().take("camera").unwrap();
            cx.api.storage(Scope::Global).unwrap().set("k", "{\"a\":1}").unwrap();
            assert_eq!(cx.api.storage(Scope::Global).unwrap().get("k").unwrap().as_deref(), Some("{\"a\":1}"));
        }
        s.mod_stopped(&main, &id);
        assert!(undone.load(Ordering::Relaxed));
        assert_eq!(s.claims.borrow().holder("camera"), None);
        let mut cx = s.cx(&main, &id, Grants::default());
        assert_eq!(cx.api.storage(Scope::Global).err().map(|e| e.class), Some(crate::error::ErrorClass::Permission));
    }
}
