//! One fake game: the mod under test in the real script engine over the real services, the game under them faked
//! ([`World`], the stand-in host, UI's headless core), and the game's own test runner (`longshot/testing`, runner.js in
//! its fake mode) running one of the mod's tests in it. A game is made for each test and let go after it.
//!
//! A frame here is the game's: the world's frame (the clock, Link's update), the permissions' switches, the services'
//! acquire phase with every event, the mods that stopped reaped; then the runner is told, and the test's code goes on
//! until it waits again. The mod starts when the test asks (`game.start()`, or its first `frames()`), after the
//! test's setup; the runner reports once its test ended.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use api::ModId;
use api::disk::Disk;
use api::manifest::ModManifest;
use api::perms::Grants;
use api::script::{ScriptHost, ScriptMod};
use api::services::inspect::LogRings;
use api::services::{LogLevel, Services, ServicesConfig};
use game_sites::{MainThread, Phase};
use script::{QuickJsHost, ReportPoll};

use super::beside::Side;
use super::disk::TestDisk;
use super::hooks::FakeHooks;
use super::world::{FRAME_NS, World};

/// The pid longshot/ipc gives the mods (`ipc.pid`) until a test sets `game.ipc.pid`.
pub const FAKE_PID: u32 = 4242;

/// [`Session::start_mod`]'s answer for a mod whose switch is off: not started, not a failure.
const SWITCHED_OFF: &str = "switched off";

/// A test's code between two of the game's steps runs this long at most (its own budget: a mod's 5 ms would fail a
/// slow PC's test, which the game's own watchdog never sees).
const STEP_NS: i64 = 10_000_000_000;
/// Frames past a test's own timeout the game steps before it gives up on the runner (which times the test out).
const FRAMES_AFTER: u64 = 600;

/// The workers' log rings, by number less one.
pub type WorkerRings = Arc<std::sync::Mutex<Vec<LogRings>>>;

/// What a test sets before the game starts, and what the game holds of its mod: shared by the test's calls
/// ([`FakeHooks`]) and the game's steps.
pub struct Game {
    /// The world.
    pub world: World,
    /// The mod's id.
    pub id: String,
    /// Its folder.
    pub root: PathBuf,
    /// Its manifest.
    pub manifest: Arc<ModManifest>,
    /// The permissions it starts with: its manifest's, less what the test took back, plus what it granted.
    pub grants: BTreeSet<String>,
    /// The start was made: `Some(Ok)` it runs, `Some(Err(why))` it did not start.
    pub started: Option<Result<(), String>>,
    /// The test asked for the mod's stop.
    pub stop_wanted: bool,
    /// Its switch is off (`game.switches`, `turnOff()`): the game does not start it.
    pub off: bool,
    /// It was off when the game started: the mods beside it started, it did not.
    pub off_began: bool,
    /// The mod stopped (its faults, or the test's stop), and why.
    pub stopped: Option<String>,
    /// The settings the test set before the start, applied once it starts (id, JSON).
    pub settings_waiting: Vec<(String, String)>,
    /// Dev mode (`dev.enabled()`).
    pub dev: bool,
    /// The controller, the keyboard and the mouse.
    pub input: super::input::Input,
    /// The camera.
    pub camera: super::camera::Camera,
    /// The mods' last lines (the mod's whole log in a test).
    pub rings: LogRings,
    /// Each worker's lines, by its number less one.
    pub worker_rings: WorkerRings,
    /// The features the test took away (`removeFeature`).
    pub removed: Vec<String>,
    /// The Preview features the test gave the build (`allowTextShown`).
    pub previews: Vec<String>,
    /// The seconds of each frame from now on (`frames(n, { dt })`), `None` the game's 1/60.
    pub dt: Option<f64>,
    /// UI, headless (`game.ui`).
    pub ui: Arc<super::ui::FakeUi>,
    /// The content stage's result (`game.content`), `None` before it ran or with no content module.
    pub content: Option<serde_json::Value>,
    /// What the content stage's result was made with: the mod's grants, the Longshot and the values of its settings
    /// marked `restart`. A start with others runs the module again, as the game's kept plan is made again.
    pub content_key: Option<String>,
    /// The game's data `content.read` reads (`game.contentData`), the content stage's texts over it.
    pub reader: Arc<super::reader::FakeReader>,
    /// The map screens (`game.map`): the pause map and the minimap, the layers drawn on them, the cursor.
    pub map: Arc<super::map::FakeMap>,
    /// The actors with a pack in the fake RomFS (`game.romfs.actors`), `None`: every one.
    pub romfs_actors: Option<Vec<String>>,
    /// The mod's own sites as the fake build placed them (`game.sites`).
    pub sites: super::own_sites::Sites,
    /// A site the build did not take, and why (`game.sites.notBuilt`): the mod's sites are left out.
    pub sites_not_built: Option<(String, String)>,
    /// The network's servers (`game.net`).
    pub net: super::net::Net,
    /// What the fake renderer was given of the world layer.
    pub drawn: Arc<super::gfx::FakeWorld>,
    /// The fake renderer's passes.
    pub post: Arc<super::gfx::FakePost>,
    /// The fake renderer's program hooks (`game.gfx.constants`).
    pub programs: Arc<super::gfx::FakePrograms>,
    /// The fake renderer's coat (`game.gfx.coat`).
    pub coat: Arc<super::gfx::FakeCoat>,
    /// The game's memory as the host maps it (`game.memory`).
    pub memory: Arc<super::memory::FakeMemory>,
    /// Every voice the mod started (`game.audio.plays`), and the voices seen so far.
    pub plays: Vec<serde_json::Value>,
    pub voices_seen: BTreeSet<u64>,
    /// The tested mod's script time in each frame since it started, ns (`game.scriptTime`): the runtime's own count of
    /// its callbacks', its UI flushes' and its collector's CPU time, on the OS's thread CPU clock (the fake host's clocks are
    /// the test's).
    pub script_ns: Vec<i64>,
    /// The game's disk (the mods' stores in memory).
    pub disk: Arc<TestDisk>,
    /// The game restarted (`game.fresh()`): the mod's runtime is stopped and its start made anew before the next step.
    pub restart_wanted: bool,
    /// This session's new game has begun (its save closed, the stores shown the title and, after a test's first steps in
    /// play, the title left, its run's settings ended): at the first start of any mod in it, the tested mod's even when
    /// its switch is off then, so a later turnOn() does not begin it again.
    pub new_game_begun: bool,
    /// A hot reload the test asked for (`game.hotReload`), at the next step.
    pub reload_wanted: Option<api::watch::Reason>,
    /// The hot reloads made (`game.reloads`).
    pub reloads: u32,
    /// The mod's log lines before the last restart (a restarted game's log starts empty).
    pub log_from: usize,
    /// The save notes of saves and loads a test made before the mod started, told the stores once it has.
    pub notes_waiting: Vec<api::storage::Note>,
    /// The system mods the mod depends on, run beside it as the game runs the ones its build ships.
    pub systems: Vec<SystemMod>,
    /// The mod is one of Longshot's system mods (`system/...`, from this checkout's folder): it runs as the game runs
    /// its own, with every permission it lists and `longshot/mods`' inspect and control.
    pub system: bool,
    /// The mods the test added from their folders (`game.addMod`), in the order added.
    pub added: Vec<super::beside::AddedMod>,
    /// The mods the test stood in by functions (`game.fakeMod`), in the order made.
    pub stand_ins: Vec<super::beside::StandIn>,
    /// The numbers the test gave for mods (`game.modStats`).
    pub stats: Vec<super::beside::GivenStats>,
    /// What a system mod's `longshot/mods` control calls asked, in order (`game.controls`).
    pub controls: Vec<serde_json::Value>,
    /// The stand-ins' answers to calls of their exports, not yet handed over: (the call's key, the stand-in, the
    /// export, its value or what it threw).
    pub answers: Vec<(u64, String, String, Result<serde_json::Value, String>)>,
}

/// A system mod a tested mod names in its dependencies (`"system/discord"`): this build's own, run beside it.
#[derive(Debug)]
pub struct SystemMod {
    /// Its short name ("discord").
    pub name: String,
    /// Its id ("system/discord").
    pub id: String,
    /// Its folder.
    pub root: PathBuf,
    /// Its manifest.
    pub manifest: Arc<ModManifest>,
    /// Switched off by the player (`game.systemMod(name, { off: true })`): not started.
    pub off: bool,
    /// Its settings set before it started.
    pub settings_waiting: Vec<(String, String)>,
}

/// A system mod's folder: beside the game (`system_mods/<name>`), else this checkout's `game/mods/<name>`.
fn system_dir(name: &str) -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("system_mods").join(name)));
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods").join(name);
    [beside, Some(checkout)].into_iter().flatten().find(|d| api::manifest::file::has(d))
}

/// The system mods `manifest` depends on, or reads a setting of (`"reads"`), that this build has.
fn systems_of(manifest: &ModManifest) -> Vec<SystemMod> {
    let mut out: Vec<SystemMod> = Vec::new();
    let deps = manifest.dependencies.iter().map(|d| d.id.as_str());
    let reads = manifest.reads.iter().filter_map(|r| r.split_once(':').map(|(m, _)| m));
    for id in deps.chain(reads) {
        if out.iter().any(|m| m.id == id) {
            continue;
        }
        let Some(name) = id.strip_prefix("system/") else { continue };
        let Some(root) = system_dir(name) else { continue };
        let Ok(Some(file)) = api::manifest::file::read(&root, 1 << 20) else { continue };
        let Ok(m) = api::manifest::parse_toml(&file.text, api::manifest::Reader::System) else { continue };
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        out.push(SystemMod {
            name: name.to_owned(),
            id: id.to_owned(),
            root,
            manifest: Arc::new(m),
            off: false,
            settings_waiting: Vec::new(),
        });
    }
    out
}

impl Game {
    /// The game started again for the same mod (`game.fresh()`), as a player's next session: a new world on the
    /// title screen, every permission granted again, the mod to start again. What the game keeps between sessions
    /// stays: its disk (the mods' stores).
    pub fn restart(&mut self) {
        // (the clock goes on from now: the game's next session, not a day later)
        let now = host_sys::time::now_ns();
        game_core::menus::pause_pages::testing::close();
        self.world = World::new();
        host_sys::fake::set_now(now);
        self.notes_waiting.clear();
        self.grants = default_grants(&self.manifest);
        self.settings_waiting.clear();
        self.dev = false;
        self.dt = None;
        self.removed.clear();
        self.previews.clear();
        self.input = super::input::Input::default();
        self.camera = super::camera::Camera::default();
        self.net = super::net::Net::default();
        self.restart_wanted = true;
        self.new_game_begun = false;
        self.log_from = self.rings.lines(&api::ModId::new(self.id.as_str()), 0).len();
    }
}

/// The runner's report of one test: its JSON (runner.js's result, with `total`, the tests the filter keeps).
pub type RunnerReport = serde_json::Value;

/// One fake game.
pub struct Session {
    main: MainThread,
    // (the engine first: its runtimes go before the services they were lent)
    scripts: QuickJsHost,
    services: Services,
    game: Rc<RefCell<Game>>,
    rings: LogRings,
    /// The mod's log lines told so far (`--echo`), and its test files' own (`tests:<id>`: what a test logs, a cost
    /// test's numbers).
    echoed: u64,
    echoed_tests: u64,
}

impl Session {
    /// The game's services, for a check to read.
    #[cfg(test)]
    pub(super) fn services(&self) -> &Services {
        &self.services
    }

    /// The game's services, for a check to set up.
    #[cfg(test)]
    pub(super) fn services_mut(&mut self) -> &mut Services {
        &mut self.services
    }

    /// A new game for the mod at `root` (its manifest read), nothing started.
    pub fn new(root: &Path, manifest: Arc<ModManifest>) -> Self {
        let world = World::new();
        super::menu::reset();
        // (the mods' images decoded in the frame each is made: ready or failed at its end)
        api::services::images::set_inline(true);
        // (the mods' sites' slots are the process's: a game before this one's let go)
        game_sites::modsite::fake_reset();
        let disk = Arc::new(TestDisk::new());
        let main = MainThread::for_tests();
        // (longshot_options.ini, as a test sets and reads its lines: game.setOptionsLine, game.optionsLine)
        let options = Arc::new(api::settings::options::MemOptions::default());
        super::hooks::OPTIONS.with(|o| *o.borrow_mut() = Arc::clone(&options));
        let config = |disk: &Arc<TestDisk>, options: Arc<dyn api::settings::OptionsFile>| ServicesConfig {
            disk: Arc::clone(disk) as Arc<dyn api::disk::Disk>,
            storage_root: TestDisk::user().join("modstore"),
            save_storage_root: None,
            save_profile: None,
            launcher_profile: false,
            mods_list: None,
            save_user: Box::new(|| None),
            options,
            setting_switch: Box::new(|_, _| None),
        };
        let mut services = Services::new(config(&disk, Arc::clone(&options) as Arc<dyn api::settings::OptionsFile>));
        // (the game's pid, as longshot/ipc gives it: the fake game's, until a test sets game.ipc.pid)
        Services::set_fake_ipc_pid(std::num::NonZeroU32::new(FAKE_PID));
        let rings = LogRings::new(true);
        services.set_log_rings(rings.clone());
        let ui = super::ui::new();
        super::ui::themes(root, &manifest.themes);
        let drawn = Arc::new(super::gfx::FakeWorld::default());
        let post = Arc::new(super::gfx::FakePost::default());
        let programs = Arc::new(super::gfx::FakePrograms::default());
        let coat = Arc::new(super::gfx::FakeCoat::default());
        let memory = Arc::new(super::memory::FakeMemory::default());
        let reader = Arc::new(super::reader::FakeReader::default());
        // (the pouch's add takes none of a name the test's PouchActorInfo has no row of, as the game's)
        World::set_pouch_rows(Some(Arc::clone(&reader) as Arc<dyn api::services::host::ContentReader>));
        let map = Arc::new(super::map::FakeMap::default());
        services.set_hosts(api::services::host::Hosts {
            ui: Some(Arc::clone(&ui) as Arc<dyn api::services::ui::UiSink>),
            world: Some(Arc::clone(&drawn) as Arc<dyn api::services::host::WorldSink>),
            post: Some(Arc::clone(&post) as Arc<dyn api::services::host::PostSink>),
            // (the renderer's side of gfx.programs: the hooks kept, nothing drawn)
            programs: Some(Arc::clone(&programs) as Arc<dyn api::services::host::ProgramSink>),
            coat: Some(Arc::clone(&coat) as Arc<dyn api::services::host::CoatSink>),
            memory: Some(Arc::clone(&memory) as Arc<dyn api::services::host::GameMemory>),
            decode: Some(Arc::new(api::services::ogg::Ogg)),
            streams: Some(Arc::new(api::services::ogg::Ogg)),
            reader: Some(Arc::clone(&reader) as Arc<dyn api::services::host::ContentReader>),
            // (the game's own pictures as the test's data names them: map pictures and map icons, made up)
            icons: Some(Arc::clone(&reader) as Arc<dyn api::services::host::ItemIcons>),
            // (the menu's Mods tab, for longshot/mods-host: a test gives it, game.modsTab)
            mods_tab: Some(Arc::new(super::menu::FakeModsTab) as Arc<dyn api::services::host::ModsTabHost>),
            // (the settings a restart applies, as a test gives them: game.menu.status({ restart }))
            at_start: Some(Arc::new(super::menu::FakeAtStart) as Arc<dyn api::services::host::SettingsAtStart>),
            // (a mod's screen effects compiled from its .glsl, as the game compiles them)
            shaders: Some(Arc::new(effect_compiler::Plain) as Arc<dyn api::services::host::ShaderCompiler>),
            // (the map screens a test opens, game.map)
            map: Some(Arc::clone(&map) as Arc<dyn api::services::map::MapGame>),
            // (the Mods tab draws the permission prompts: a test is the player who answers them, `game.answer`)
            drawn: api::services::host::Drawn {
                prompts: true,
                effects: true,
                world: true,
                models: true,
                programs: true,
                coat: true,
                map: true,
            },
            ..Default::default()
        });
        let worker_disk = Arc::clone(&disk);
        // (each worker's lines in rings of its own, by its number (the order the workers were made in): they are its
        // mod's, and a test tells them by `worker`)
        let worker_rings: WorkerRings = Arc::default();
        let made = Arc::clone(&worker_rings);
        let beside = rings.clone();
        // (a worker's content.read: the test's data, the same reader as its mod's)
        let worker_reader: Arc<dyn api::services::host::ContentReader> = Arc::clone(&reader) as _;
        let worker_share = services.worker_share();
        // (the game's build and Longshot's version as the game's host gives every thread: the fake host's are a
        // thread's, and a worker's turns run on the pool's threads, so a worker's services are given the session's)
        let build = (host_sys::info::version(), host_sys::info::build_id());
        let workers: script::worker::WorkerServices = Arc::new(move |id, root, grants| {
            let mut s = Services::new(config(&worker_disk, Arc::new(api::settings::options::MemOptions::default())));
            s.set_mod_root(id, Some(root.to_path_buf()));
            s.for_worker(id, Some(Arc::clone(&worker_reader)), worker_share.clone(), grants);
            s.set_read_build(build.0.clone(), build.1.clone());
            let r = beside.beside();
            made.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(r.clone());
            s.set_log_rings(r);
            Box::new(s) as Box<dyn api::bindings::ApiServices>
        });
        let scripts = QuickJsHost::new(script::NATIVES, workers);
        // (its workers' turns run between the frames only, in the frame's wait: an answer lands at the same frame every run)
        scripts.workers_hold();
        let fault_rings = rings.clone();
        scripts.set_inspect_log(Box::new(move |id, level, line| {
            let level = match level {
                host_sys::log::Level::Error => LogLevel::Error,
                host_sys::log::Level::Warn => LogLevel::Warn,
                host_sys::log::Level::Debug | host_sys::log::Level::Trace => LogLevel::Debug,
                host_sys::log::Level::Info => LogLevel::Info,
            };
            fault_rings.push(id, level, line);
        }));
        game_core::pause::fake_reset(&main);
        game_core::menus::pause_pages::testing::reset();
        game_core::attach::fake_reset(&main);
        game_core::pose::fake_reset(&main);
        game_core::materials::fake_reset(&main);
        game_core::anim::fake_reset(&main);
        let grants = default_grants(&manifest);
        let manifest_for_systems = Arc::clone(&manifest);
        let game = Game {
            world,
            id: manifest.id.clone(),
            root: root.to_path_buf(),
            manifest,
            grants,
            started: None,
            stop_wanted: false,
            off: false,
            off_began: false,
            stopped: None,
            settings_waiting: Vec::new(),
            dev: false,
            dt: None,
            removed: Vec::new(),
            previews: Vec::new(),
            input: super::input::Input::default(),
            camera: super::camera::Camera::default(),
            rings: rings.clone(),
            worker_rings: Arc::clone(&worker_rings),
            ui,
            content: None,
            content_key: None,
            reader,
            map,
            romfs_actors: None,
            sites: super::own_sites::Sites::default(),
            sites_not_built: None,
            net: super::net::Net::default(),
            drawn,
            post,
            programs,
            coat,
            memory,
            plays: Vec::new(),
            voices_seen: BTreeSet::new(),
            script_ns: Vec::new(),
            disk: Arc::clone(&disk),
            restart_wanted: false,
            new_game_begun: false,
            reload_wanted: None,
            reloads: 0,
            log_from: 0,
            notes_waiting: Vec::new(),
            systems: systems_of(&manifest_for_systems),
            system: manifest_for_systems.id.starts_with("system/"),
            added: Vec::new(),
            stand_ins: Vec::new(),
            stats: Vec::new(),
            controls: Vec::new(),
            answers: Vec::new(),
        };
        Self { main, services, scripts, game: Rc::new(RefCell::new(game)), rings, echoed: 0, echoed_tests: 0 }
    }

    /// Runs the test numbered `k` of `files` (the filter's): its report, or why the runner gave none. `echo` gets the
    /// mod's log lines as they are written.
    pub fn run(
        &mut self,
        files: Vec<String>,
        filter: Option<&str>,
        k: usize,
        echo: &mut dyn FnMut(&str),
    ) -> Result<RunnerReport, String> {
        let (id, root) = {
            let g = self.game.borrow();
            (ModId::new(g.id.as_str()), g.root.clone())
        };
        let hooks = Rc::new(FakeHooks::new(Rc::clone(&self.game), k));
        self.scripts.start_fake_tests(&self.main, &mut self.services, &id, &root, files, filter, hooks)?;
        let mut frames: u64 = 0;
        let cap = 216_000 + FRAMES_AFTER;
        loop {
            self.scripts.tests_frame();
            match self.scripts.poll_report() {
                ReportPoll::Running => {}
                ReportPoll::Done(r) => {
                    self.echo(&id, echo);
                    return serde_json::from_str(&r.json).map_err(|e| format!("the runner's report: {e}"));
                }
                ReportPoll::Failed(why) => return Err(why),
                ReportPoll::None => return Err("the test runner went before its test ended".into()),
            }
            let start = {
                let g = self.game.borrow();
                g.started.is_none() && g.stopped.is_none() && !(g.off && g.off_began)
            };
            if start {
                let outcome = self.start_mod();
                if outcome.as_ref().is_err_and(|e| e == SWITCHED_OFF) {
                    // (switched off: the mods beside it start, those that need it are not loaded, as the resolver has it)
                    self.start_added(true, false);
                    self.game.borrow_mut().off_began = true;
                    self.step("start", &serde_json::json!({ "ok": true }).to_string());
                    continue;
                }
                // (the added mods that depend on it start after it, as the loader orders them)
                self.start_added(true, outcome.is_ok());
                let info = match &outcome {
                    Ok(()) => serde_json::json!({ "ok": true }),
                    Err(why) => serde_json::json!({ "ok": false, "error": why }),
                };
                if outcome.is_ok() {
                    let notes = self.services.storage.borrow().notes();
                    for n in std::mem::take(&mut self.game.borrow_mut().notes_waiting) {
                        notes.note(n);
                    }
                }
                self.game.borrow_mut().started = Some(outcome);
                self.echo(&id, echo);
                self.step("start", &info.to_string());
                continue;
            }
            let reload = self.game.borrow_mut().reload_wanted.take();
            if let Some(reason) = reload {
                self.hot_reload(reason);
                continue;
            }
            if std::mem::take(&mut self.game.borrow_mut().restart_wanted) {
                let running = {
                    let g = self.game.borrow();
                    matches!(g.started, Some(Ok(()))) && g.stopped.is_none()
                };
                if running {
                    // (the old session's mod let go now: its stop is not the new one's)
                    self.stop_mod("the game restarted");
                    // (its stores on the disk, as a game that closed has them: the writer done)
                    self.services.storage.borrow().wait_written(5_000_000_000);
                }
                let mut g = self.game.borrow_mut();
                g.started = None;
                g.stopped = None;
                g.stop_wanted = false;
                g.log_from = self.rings.lines(&ModId::new(g.id.as_str()), 0).len();
                continue;
            }
            let (stop, off) = {
                let mut g = self.game.borrow_mut();
                (std::mem::take(&mut g.stop_wanted), g.off)
            };
            if stop && off {
                self.turn_off();
            } else if stop {
                self.stop_mod("the test stopped it");
            }
            self.frame();
            self.echo(&id, echo);
            frames += 1;
            if frames > cap {
                return Err(format!("the test did not end within {cap} frames"));
            }
        }
    }

    fn step(&mut self, kind: &str, info: &str) {
        self.scripts.tests_step(&self.main, &mut self.services, kind, info, STEP_NS);
    }

    /// What the content stage's result is kept by, besides the mod's files (which a test does not change): its grants,
    /// the Longshot and the game build, and its settings marked `restart`, each id with its value now (the game's plan
    /// key and the plan's stamp, `api::loader::stage`).
    fn content_key(&self, id: &ModId, manifest: &ModManifest, grants: &Grants) -> String {
        use api::bindings::Permission;
        let s = &self.services;
        // (the grants the declarations need, as the game's key holds them: content.add, content.patch and save.flags;
        // the game's also asks that the run plays in the mod's flags profile, which the fake game's stage does not)
        let held = [Permission::ContentAdd, Permission::ContentPatch, Permission::SaveFlags].map(|p| grants.holds(p));
        // (a test's other Longshot is `setVersion`'s, or one with other features: `removeFeature`, `allowTextShown`)
        let (version, build) = (host_sys::info::version(), host_sys::info::build_id());
        // (in one order, whichever the test named them in: has() answers the same)
        let sorted = |names: &[String]| {
            let mut names = names.to_vec();
            names.sort_unstable();
            names
        };
        let g = self.game.borrow();
        let mut key = format!("{held:?} {version} {build} {:?} {:?}", sorted(&g.removed), sorted(&g.previews));
        for r in manifest.settings.iter().filter(|r| r.restart) {
            let v = s.settings.borrow().value(&s.storage.borrow(), id.as_str(), manifest, &r.id);
            key.push_str(&format!("\n{}={}", r.id, v.as_deref().unwrap_or("(none)")));
        }
        key
    }

    /// The mod's start, as the loader makes it: its grants, its services' state, its entry run.
    fn start_mod(&mut self) -> Result<(), String> {
        let (id, root, manifest, grants, entry, settings, system) = {
            let mut g = self.game.borrow_mut();
            let entry = g.manifest.entry.clone().unwrap_or_default();
            let settings = std::mem::take(&mut g.settings_waiting);
            let system = g.system;
            (
                ModId::new(g.id.as_str()),
                g.root.clone(),
                Arc::clone(&g.manifest),
                g.grants.clone(),
                entry,
                settings,
                system,
            )
        };
        // (a mod it needs that the player switched off keeps it off, as the resolver does)
        let off = {
            let g = self.game.borrow();
            manifest
                .dependencies
                .iter()
                .filter(|d| matches!(d.kind, api::manifest::DepKind::Required | api::manifest::DepKind::Unordered))
                .find_map(|d| g.added.iter().find(|a| a.id == d.id && a.side == Side::Off).map(|a| a.id.clone()))
        };
        if let Some(dep) = off {
            return Err(format!("a mod it needs is off ({dep})"));
        }
        let names: Vec<&str> = grants.iter().map(String::as_str).collect();
        let list = serde_json::to_string(&names).unwrap_or_else(|_| "[]".into());
        let grants = Grants::from_names(names.iter().copied());
        self.services.set_dev_mode(self.game.borrow().dev);
        // (what the test gave or took of the build before the mod's start: its first has() answers by them)
        self.services.set_previews_on(self.game.borrow().previews.clone());
        self.services.set_removed_features(self.game.borrow().removed.clone());
        self.services.set_start(&root, true, Vec::new());
        // (the system mods it depends on start first, as the game starts its own before the player's; one switched off
        // is linked still, as the build's are: its exports are known, its calls refused while it does not run)
        // (and the mods beside it the resolver chose: the stand-ins, the added mods not switched off)
        let mut resolved: Vec<(ModId, Arc<ModManifest>)> = {
            let g = self.game.borrow();
            let systems = g.systems.iter().map(|m| (m.id.as_str(), &m.manifest));
            let stand_ins = g.stand_ins.iter().map(|m| (m.id.as_str(), &m.manifest));
            let added = g.added.iter().filter(|a| a.side != Side::Off).map(|m| (m.id.as_str(), &m.manifest));
            systems.chain(stand_ins).chain(added).map(|(i, m)| (ModId::new(i), Arc::clone(m))).collect()
        };
        resolved.push((id.clone(), Arc::clone(&manifest)));
        self.services.set_resolved(resolved);
        let new_game = !std::mem::replace(&mut self.game.borrow_mut().new_game_begun, true);
        if new_game {
            // (a new game's start, as the game's: on the title, no save open (a save's settings at their defaults), a
            // new run (a run's settings at theirs), before any mod starts: the system and added mods' settings the test
            // gave are set at their starts below, the mod's own before its content stage)
            // (the game starts on the title screen, where its mods start: the stores see it there before any mod's
            // entry runs. When the test's first steps (enterMap) came before this start, that new game has begun: the
            // stores see the title left at once, still before any entry, so what every mod's start writes, the mods
            // that start before the tested one too, is the new game's and stays)
            let s = &self.services;
            let in_play = game_core::state::read().is_some_and(|state| state.mode != game_core::state::Mode::Title);
            let mut storage = s.storage.borrow_mut();
            storage.watch(&self.main);
            storage.frame(&self.main, host_sys::time::now_ns(), Some(true), &mut s.journal.borrow_mut());
            if in_play {
                storage.frame(&self.main, host_sys::time::now_ns(), Some(false), &mut s.journal.borrow_mut());
            }
            drop(storage);
            s.settings.borrow_mut().run_end();
        }
        self.start_systems();
        super::beside::start_stand_ins(&self.main, &mut self.services, &self.game);
        self.start_added(false, true);
        if self.game.borrow().off {
            return Err(SWITCHED_OFF.into());
        }
        // (refused as the game's loader refuses it: a permission only Longshot's own mods may hold, a setting under a
        // line of the options file that is not its own. One it requires and lacks keeps its content stage waiting, as
        // the game's start checks it before a kept plan is taken; its entry runs here all the same, where the game's
        // would wait for the player, so a test sees what the mod does without it)
        let waits = match api::loader::start_grants(&manifest, system, &grants) {
            Ok(_) => None,
            Err(no @ api::loader::NoStart::Waits(_)) => Some(no.to_string()),
            Err(no) => return Err(no.to_string()),
        };
        if let Some(why) = self.services.settings.borrow().refused(id.as_str(), &manifest, system) {
            return Err(why);
        }
        self.services.perms.get_mut().listed(id.as_str(), Some(list.as_str()), system);
        self.services.set_mod_root(&id, Some(root.clone()));
        // (the content stage: before the entry, as the loader runs it at the game's start; its module runs with the
        // mod's grants, every permission it requires among them, and its manifest known, so its settings.get reads the
        // mod's settings as in the game. Once a game: a later game's start (game.fresh()) keeps what it made while the
        // grants, the Longshot and the settings marked restart are the same, as the game keeps its plan, and runs it
        // again when one changed; a start in the same game (turnOn) keeps it, as the game makes its content at its own
        // start only)
        self.services.set_manifest(&id, Some(Arc::clone(&manifest)));
        // (the settings the test gave before this start are the player's, stored before the game starts: the content
        // stage and its key read them, as the game's do; one not to be set yet (a save's, with no save open) is set
        // once the mod has started)
        let settings: Vec<(String, String)> = settings
            .into_iter()
            .filter(|(key, json)| !self.services.start_setting(&self.main, id.as_str(), key, Some(json.as_str())))
            .collect();
        // (a start that waits for a grant keeps no plan)
        let key =
            manifest.content.as_ref().filter(|_| waits.is_none()).map(|_| self.content_key(&id, &manifest, &grants));
        let stage = {
            let g = self.game.borrow();
            g.content.is_none() || (new_game && (key.is_none() || g.content_key != key))
        };
        if let Some(module) = manifest.content.clone()
            && stage
        {
            // (what an earlier stage declared is let go first: a stage that fails or is refused leaves none of it)
            self.services.content_forget(&id);
            let report = if waits.is_none() {
                self.services.perms.get_mut().started(id.as_str(), grants.clone());
                let lang = manifest.default_language.clone().unwrap_or_default();
                let saved = grants.holds(api::bindings::Permission::SaveFlags);
                let actors = self.game.borrow().romfs_actors.clone();
                let reader = Arc::clone(&self.game.borrow().reader) as Arc<dyn api::services::host::ContentReader>;
                let r =
                    super::content::stage(&self.services, reader, &id, &root, &module, &lang, saved, actors.as_deref());
                self.services.perms.get_mut().gone(id.as_str());
                r
            } else {
                serde_json::json!({ "names": {}, "results": [], "plan": null, "outputs": {}, "problems": [],
                    "error": waits })
            };
            // (a stage that failed keeps no plan, as the loader saves none: the next game's start runs the module again;
            // its declarations are let go, as the loader lets them go)
            let failed = !report["error"].is_null();
            if failed {
                self.services.content_forget(&id);
            }
            self.game.borrow().reader.staged(&report["outputs"]);
            let mut g = self.game.borrow_mut();
            g.content = Some(report);
            g.content_key = if failed { None } else { key };
        }
        // (the build's list of the mod's own sites, read as the game reads it at start: once a game)
        let not_built = self.game.borrow().sites_not_built.clone();
        if let Some((list, sites)) = super::own_sites::build(&root, id.as_str(), not_built.as_ref()) {
            let path = TestDisk::user().join("game").join(sites::modsites::LIST_NAME);
            let disk = Arc::clone(&self.game.borrow().disk);
            disk.make_dirs(&TestDisk::user().join("game"));
            if disk.write_atomic(&path, list.as_bytes()) {
                self.services.sites_read(&path);
            }
            self.game.borrow_mut().sites = sites;
        }
        // (a mod with no entry is loaded with no code, as the loader's: its content and data, nothing started, not
        // running: `Services::loaded_in_run` says it is loaded)
        if loads_without_code(&id, &manifest) {
            self.services.loaded_without_code_one(&self.main, &id, true);
            // (its test is the only code that acts as it: the test's calls hold its grants, as a mod's own would)
            self.services.perms.get_mut().started(id.as_str(), grants.clone());
            self.started_without_code(&id, &manifest, &grants);
        } else {
            self.services.mod_starting(&self.main, &id, &manifest, &grants, system);
        }
        // (the stores see the game's phase as it is: the session's new game set it before any mod started, and a
        // later start in the session (turnOn) is a restart in the same playthrough, so a restart in play does not end
        // the playthrough)
        {
            let s = &self.services;
            let on_title = game_core::state::read().map(|state| state.mode == game_core::state::Mode::Title);
            s.storage.borrow_mut().frame(&self.main, host_sys::time::now_ns(), on_title, &mut s.journal.borrow_mut());
        }
        for (key, json) in settings {
            self.services.start_setting(&self.main, id.as_str(), &key, Some(json.as_str()));
        }
        // (the title skip, as game_init arms it: the mod's system.titleSkip toggle as the game starts)
        // (the built-in mods' loading set, `api::system::set_loading`, is the game's alone and one for the process: a
        // mod test's skip reads the save slots' folders as off. Setting it here would leak into the next test of the
        // process, so a test of the title skip with save slots' folders stays for the game.)
        if let Some(key) = manifest.system.as_ref().and_then(|b| b.title_skip.as_deref()) {
            let s = &self.services;
            let on = s.settings.borrow().native_get(&self.main, &s.storage.borrow(), id.as_str(), key).ok();
            api::title_skip::reset();
            api::title_skip::arm(
                on.is_some_and(|v| api::settings::service::to_json(&v) == serde_json::Value::Bool(true)),
            );
        }
        if entry.is_empty() {
            return Ok(());
        }
        // (a mod that reads the actors has the list watched from its start, as the game's has it once the loader
        // starts it: the first frame's poll then sees the actors already there)
        if self.services.holds(&id, "actors.read") {
            game_core::actors::watch(&self.main, true);
        }
        let sm = ScriptMod { id: id.clone(), root, entry, system };
        // (its rules and handlers first, as the loader puts them in place before the entry runs)
        if let Err(e) =
            self.services.rules_start(&id).and_then(|()| self.services.handlers_start(&id, &mut self.scripts))
        {
            self.services.mod_stopped(&self.main, &id);
            return Err(e);
        }
        match self.scripts.start(&self.main, &mut self.services, &sm) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.services.mod_stopped(&self.main, &id);
                Err(e.0)
            }
        }
    }

    /// The system mods it depends on started (each not switched off): every permission they list held, their
    /// settings set, their entries run.
    fn start_systems(&mut self) {
        type Start = (ModId, PathBuf, Arc<ModManifest>, Vec<(String, String)>);
        let starts: Vec<Start> = {
            let mut g = self.game.borrow_mut();
            g.systems
                .iter_mut()
                .filter(|m| !m.off)
                .map(|m| {
                    let settings = std::mem::take(&mut m.settings_waiting);
                    (ModId::new(m.id.as_str()), m.root.clone(), Arc::clone(&m.manifest), settings)
                })
                .collect()
        };
        for (id, root, m, settings) in starts {
            let names: Vec<String> = m.all_permissions().map(|(p, _)| p.to_string()).collect();
            let list = serde_json::to_string(&names).unwrap_or_else(|_| "[]".into());
            let grants: Grants = m.all_permissions().map(|(p, _)| p.clone()).collect();
            self.services.perms.get_mut().listed(id.as_str(), Some(list.as_str()), true);
            self.services.set_mod_root(&id, Some(root.clone()));
            self.services.mod_starting(&self.main, &id, &m, &grants, true);
            for (key, json) in settings {
                self.services.start_setting(&self.main, id.as_str(), &key, Some(json.as_str()));
            }
            if let Err(e) =
                self.services.rules_start(&id).and_then(|()| self.services.handlers_start(&id, &mut self.scripts))
            {
                self.services.mod_stopped(&self.main, &id);
                host_sys::log::warn(&format!("mods: {id}: it did not start: {e}"));
                continue;
            }
            let Some(entry) = m.entry.clone() else { continue };
            let sm = ScriptMod { id: id.clone(), root, entry, system: true };
            if let Err(e) = self.scripts.start(&self.main, &mut self.services, &sm) {
                self.services.mod_stopped(&self.main, &id);
                host_sys::log::warn(&format!("mods: {id}: it did not start: {}", e.0));
            }
        }
    }

    /// The added mods that wait, those that depend on the tested mod (`after`) or the others, started as the loader
    /// starts a player's mod: their grants, their settings, their entries run. `deps_ok`: the tested mod started (a mod
    /// that needs one that did not, does not start).
    fn start_added(&mut self, after: bool, deps_ok: bool) {
        type Start = (ModId, PathBuf, Arc<ModManifest>, BTreeSet<String>, Vec<(String, String)>);
        let starts: Vec<Start> = {
            let mut g = self.game.borrow_mut();
            let tested = g.id.clone();
            g.added
                .iter_mut()
                .filter(|a| a.side == Side::Waiting && a.after(&tested) == after)
                .map(|a| {
                    let settings = std::mem::take(&mut a.settings_waiting);
                    (ModId::new(a.id.as_str()), a.root.clone(), Arc::clone(&a.manifest), a.grants.clone(), settings)
                })
                .collect()
        };
        for (id, root, m, grants, settings) in starts {
            let (tested, off) = {
                let g = self.game.borrow();
                (g.id.clone(), g.off)
            };
            // (one that names it optional loads whatever it is)
            let optional = m.dependencies.iter().filter(|d| d.id == tested).all(|d| !d.kind.needs());
            let side = if deps_ok || optional {
                self.start_one(&id, root, &m, &grants, settings)
            } else if off {
                Side::NotLoaded(format!("dependency-disabled: {tested}"))
            } else {
                Side::Failed(format!("a mod it needs did not start ({tested})"))
            };
            if let Some(a) = self.game.borrow_mut().added.iter_mut().find(|a| a.id == id.as_str()) {
                a.side = side;
            }
        }
    }

    /// A player's mod beside the tested one started: where it is after.
    fn start_one(
        &mut self,
        id: &ModId,
        root: PathBuf,
        m: &Arc<ModManifest>,
        grants: &BTreeSet<String>,
        settings: Vec<(String, String)>,
    ) -> Side {
        let names: Vec<&str> = grants.iter().map(String::as_str).collect();
        let list = serde_json::to_string(&names).unwrap_or_else(|_| "[]".into());
        // (a system mod added beside a system mod: with every permission it lists, as the game runs its own)
        let system = id.as_str().starts_with("system/");
        self.services.perms.get_mut().listed(id.as_str(), Some(list.as_str()), system);
        self.services.set_mod_root(id, Some(root.clone()));
        // (its manifest before its content stage, as the loader has it)
        self.services.set_manifest(id, Some(Arc::clone(m)));
        // (one with no code: loaded, as the loader's, not running)
        if loads_without_code(id, m) {
            self.services.loaded_without_code_one(&self.main, id, true);
            return Side::Running;
        }
        self.services.mod_starting(&self.main, id, m, &Grants::from_names(names.iter().copied()), system);
        for (key, json) in settings {
            self.services.start_setting(&self.main, id.as_str(), &key, Some(json.as_str()));
        }
        if let Err(e) = self.services.rules_start(id).and_then(|()| self.services.handlers_start(id, &mut self.scripts))
        {
            self.services.mod_stopped(&self.main, id);
            return Side::Failed(e);
        }
        let Some(entry) = m.entry.clone() else { return Side::Running };
        let sm = ScriptMod { id: id.clone(), root, entry, system };
        match self.scripts.start(&self.main, &mut self.services, &sm) {
            Ok(()) => Side::Running,
            Err(e) => {
                self.services.mod_stopped(&self.main, id);
                Side::Failed(e.0)
            }
        }
    }

    /// What the test asked of the mods beside its own since the last frame, done before it: the added mods it
    /// stopped, the stand-ins' asks, their answers that came later (an export's promise), their log lines; and the
    /// view `inspect()` reads, while a mod that may read it runs.
    fn beside_frame(&mut self) {
        let mut stops: Vec<ModId> = Vec::new();
        for a in &mut self.game.borrow_mut().added {
            if std::mem::take(&mut a.stop_wanted) && a.side == Side::Running {
                stops.push(ModId::new(a.id.as_str()));
            }
        }
        // (stopped and let go between the frames, as the loader stops a mod)
        for id in &stops {
            self.scripts.stop(&self.main, id, "the test stopped it");
        }
        if !stops.is_empty() {
            self.reap();
        }
        // (one with no code has no script to stop: it is not loaded any more)
        for id in &stops {
            if let Some(a) = self.game.borrow_mut().added.iter_mut().find(|a| a.id == id.as_str())
                && loads_without_code(id, &a.manifest)
            {
                self.services.loaded_without_code_one(&self.main, id, false);
                a.side = Side::Stopped("the test stopped it".into());
            }
        }
        super::beside::stand_in_asks(&self.main, &mut self.services, &self.game);
        let answers = std::mem::take(&mut self.game.borrow_mut().answers);
        for (key, callee, name, answer) in answers {
            self.services.together_answer(key, super::beside::answer_of(&callee, &name, answer), None);
        }
        super::beside::stand_in_logs(&self.game);
        if self.services.inspect_wanted() {
            let view = super::beside::view(&self.game.borrow(), &self.services, &self.scripts);
            self.services.inspect_set_view(view);
        }
    }

    /// The mod stopped and let go at once, as the loader stops one between frames: what it set up is taken down
    /// (its rules are taken back at the next frame's end).
    /// A hot reload of the mod, as the loader makes it (`Loader::reload`): its `dev.reloading`, what that listener
    /// asked to write dropped, its `dev.keep` values taken, its stop and everything it made undone, its claims declared
    /// again, and its start from its files at the next step. One that does not run starts again.
    fn hot_reload(&mut self, reason: api::watch::Reason) {
        let (id, running, claims) = {
            let g = self.game.borrow();
            (
                ModId::new(g.id.as_str()),
                matches!(g.started, Some(Ok(()))) && g.stopped.is_none(),
                g.manifest.claims.clone(),
            )
        };
        if running {
            if let Some(n) = api::services::event_number("dev.reloading") {
                let payload =
                    api::value::Value::Record(vec![("reason".into(), api::value::Value::String(reason.name().into()))]);
                self.scripts.fire(&self.main, &mut self.services, n, &payload, Some(&id));
            }
            self.services.writes_drop(&id);
            if !self.scripts.stopped(&id) {
                let mut kept = Vec::new();
                for (key, value) in self.scripts.take_kept(&id) {
                    match value {
                        Ok(j) => kept.push((key, j)),
                        Err(e) => host_sys::log::warn(&format!(
                            "script runtime: {id}: dev.keep(\"{key}\") is not kept across the reload ({e}): the next instance gets its last copy, or init's"
                        )),
                    }
                }
                self.services.dev_kept_at_stop(&id, kept);
                let why = format!("reloading ({})", reason.why());
                host_sys::log::info(&format!("script runtime: {id}: {why}"));
                self.stop_mod(&why);
                self.services.claims.get_mut().declare(id.as_str(), &claims);
            }
        }
        let mut g = self.game.borrow_mut();
        g.started = None;
        g.stopped = None;
        g.stop_wanted = false;
        g.reloads += 1;
    }

    /// The tested mod with no code, whose test acts as it: what a mod's start gives its storage
    /// (`Services::mod_starting`), which it never has. The save's moments are followed (a save keeps what its test
    /// wrote, a load reads it again), and granted `storage` its store is opened at its manifest's version (a newer
    /// version's data refused), whether or not it declares save flags.
    fn started_without_code(&mut self, id: &ModId, manifest: &ModManifest, grants: &Grants) {
        let storage = self.services.storage.get_mut();
        storage.watch(&self.main);
        if grants.holds(api::bindings::Permission::Storage) {
            storage.attach(&self.main, id.as_str(), manifest.version);
        }
    }

    fn stop_mod(&mut self, why: &str) {
        let id = ModId::new(self.game.borrow().id.as_str());
        self.scripts.stop(&self.main, &id, why);
        self.reap();
        // (one with no code: not loaded any more, its test's grants gone)
        if self.services.loaded_in_run(&id) && !self.services.runs(&id) {
            self.services.loaded_without_code_one(&self.main, &id, false);
            self.services.perms.get_mut().gone(id.as_str());
        }
    }

    /// The player's switch off (`turnOff()`), as the loader makes it: `stopping` to each running mod beside it that
    /// needs it (`dependency`) and to the mod itself (`disabled`), then their stops, the dependents first.
    fn turn_off(&mut self) {
        let own = self.game.borrow().id.clone();
        let dependents: Vec<ModId> = self
            .game
            .borrow()
            .added
            .iter()
            .filter(|a| a.side == Side::Running)
            .filter(|a| a.manifest.dependencies.iter().any(|d| d.id == own && d.kind.needs()))
            .map(|a| ModId::new(a.id.as_str()))
            .collect();
        let stopping = api::services::event_number("stopping");
        let payload = |reason: &str| {
            api::Value::Record(vec![
                ("reason".into(), api::Value::String(reason.into())),
                ("mod".into(), api::Value::String(own.clone())),
            ])
        };
        for id in &dependents {
            if let Some(n) = stopping {
                self.scripts.fire(&self.main, &mut self.services, n, &payload("dependency"), Some(id));
            }
            self.scripts.stop(&self.main, id, &format!("turned off: {own}, which it needs, was turned off"));
        }
        if let Some(n) = stopping {
            let id = ModId::new(own.as_str());
            self.scripts.fire(&self.main, &mut self.services, n, &payload("disabled"), Some(&id));
        }
        self.stop_mod("turned off in the Mods tab");
    }

    /// The mods that stopped let go (what they set up taken down), each one's stop noted: the tested mod's, an added
    /// one's.
    fn reap(&mut self) {
        let own = self.game.borrow().id.clone();
        for (gone, stop) in self.scripts.reap(&self.main) {
            let why = stop.why;
            self.services.mod_stopped(&self.main, &gone);
            let mut g = self.game.borrow_mut();
            if gone.as_str() == own {
                g.stopped = Some(why);
            } else if let Some(a) = g.added.iter_mut().find(|a| a.id == gone.as_str()) {
                a.side = Side::Stopped(why);
            }
        }
    }

    /// One frame of the game.
    fn frame(&mut self) {
        let (n, dt) = {
            let mut g = self.game.borrow_mut();
            let dt = g.dt.unwrap_or(FRAME_NS as f64 / 1e9);
            g.world.frame(dt);
            g.input.before_frame();
            (g.world.frame, dt)
        };
        let _ = self.services.perms.get_mut().frame(&self.main);
        // (the workers' turns run here, between the frames, and only here (the pool is held): what they answer is there
        //  at this frame's together step. A worker is idle only with no turn running or due and no promise of its
        //  outstanding (a read on the reader's thread), one condition under the pool's lock, so its reads, the turns
        //  their answers give it and what those read in turn are all done here, however the threads are scheduled)
        let wait = std::time::Duration::from_secs(5);
        self.scripts.workers_settle(wait);
        // (and the mod's own content reads: what the reader's thread answered is there at this frame; the fake reader
        // answers whole, so no read waits on a settle for its parts)
        let _ = self.services.content_reads_settle(wait);
        self.beside_frame();
        {
            let mut host = super::beside::Beside::new(&mut self.scripts, &self.game);
            self.services.frame(&self.main, Phase::Acquire, n, dt, &mut host);
        }
        super::beside::take_controls(&self.services, &self.game);
        {
            // (the game builds its view after the mods' phase: a rig set this frame is drawn this frame)
            let mut g = self.game.borrow_mut();
            g.world.after_phase();
            g.input.after_frame(n);
            g.camera.build();
        }
        self.audio_frame(n);
        {
            // (the tested mod's time this frame on the OS's thread CPU clock, as its runtime counted it: the fake host's
            // CPU clocks are the test's, so its budgets' count would say nothing of what the mod costs; CPU, not the
            // wall's, so a busy PC (a CI runner, a build beside) does not fail a cost check)
            let id = ModId::new(self.game.borrow().id.as_str());
            if let Some(st) = self.scripts.stats(&id) {
                self.game.borrow_mut().script_ns.push(st.frame_os_cpu_ns);
            }
        }
        self.reap();
        self.step("frame", &serde_json::json!({ "frame": n }).to_string());
    }

    /// The frame's sound, as the host's mixer thread makes it: the files loaded decoded (the decoding thread waited
    /// for, so a file is ready at the end of the frame it was loaded in), a frame's samples mixed (voices play on and
    /// end), and the voices the mod started noted (`game.audio.plays`).
    fn audio_frame(&mut self, n: u64) {
        let mixer = self.services.audio_mixer();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !mixer.idle() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut pcm = vec![0i16; 800 * 2];
        mixer.mix(&mut pcm, 2);
        let id = ModId::new(self.game.borrow().id.as_str());
        let now = self.services.audio_of(&self.main, &id);
        let mut g = self.game.borrow_mut();
        for v in now["voices"].as_array().into_iter().flatten() {
            let vid = v["id"].as_u64().unwrap_or(0);
            if !g.voices_seen.insert(vid) {
                continue;
            }
            let actor = v["actor"].as_u64().and_then(|a| g.world.actor_key(a));
            let play = serde_json::json!({
                "frame": n, "sound": v["sound"], "volume": v["volume"], "pan": v["pan"], "pitch": v["pitch"],
                "loop": v["loop"], "at": v["at"], "actor": actor,
            });
            g.plays.push(play);
        }
    }

    /// The mod's log lines written since the last call, and its test files' (`tests:<id>`, marked "test"), to `echo`.
    fn echo(&mut self, id: &ModId, echo: &mut dyn FnMut(&str)) {
        let lines = self.rings.lines_since(id, self.echoed);
        self.echoed += lines.len() as u64;
        for l in lines {
            echo(&format!("    [{}] {}", level_name(l.level), l.text));
        }
        let tests = ModId::new(format!("tests:{}", id.as_str()));
        let lines = self.rings.lines_since(&tests, self.echoed_tests);
        self.echoed_tests += lines.len() as u64;
        for l in lines {
            echo(&format!("    [test {}] {}", level_name(l.level), l.text));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // (every mod and the runner stopped, and one more frame: the services let go of what they watch in the game,
        // which game-core keeps across games in this process)
        let id = ModId::new(self.game.borrow().id.as_str());
        self.scripts.cancel_tests();
        self.scripts.stop(&self.main, &id, "the test ended");
        let (added, stand_ins): (Vec<ModId>, Vec<ModId>) = {
            let g = self.game.borrow();
            let running = |s: &Side| *s == Side::Running;
            (
                g.added.iter().filter(|a| running(&a.side)).map(|a| ModId::new(a.id.as_str())).collect(),
                g.stand_ins.iter().filter(|a| running(&a.side)).map(|a| ModId::new(a.id.as_str())).collect(),
            )
        };
        for a in &added {
            self.scripts.stop(&self.main, a, "the test ended");
        }
        for s in &stand_ins {
            self.services.mod_stopped(&self.main, s);
        }
        for (gone, _) in self.scripts.reap(&self.main) {
            self.services.mod_stopped(&self.main, &gone);
        }
        self.game.borrow_mut().world.frame(0.0);
        self.services.frame(&self.main, Phase::Acquire, u64::MAX / 2, 0.0, &mut self.scripts);
    }
}

/// What a mod is granted when a test takes nothing back: its manifest's required permissions, and the network's for
/// each origin of its `net` that is not optional (what the player grants at its first start).
pub fn default_grants(m: &ModManifest) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = m.permissions.iter().map(ToString::to_string).collect();
    for o in &m.net {
        let Some(p) = api::manifest::ManifestPermission::parse(&format!("net:{o}")) else { continue };
        if !m.optional_permissions.contains(&p) {
            out.insert(p.to_string());
        }
    }
    out
}

fn level_name(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
    }
}

/// Whether the loader loads this mod with no code (its `Content` row): no entry, and not one of the built-in Rust mods
/// (those run with no entry). Such a mod never runs; `Services::loaded_in_run` counts it loaded.
fn loads_without_code(id: &ModId, m: &ModManifest) -> bool {
    m.entry.is_none() && !crate::native::registry().iter().any(|n| n.manifest().id == id.as_str())
}
