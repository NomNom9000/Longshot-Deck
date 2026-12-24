//! The content stage (Modding API spec 6.2; the C's `host/modapi/content.c` and its caller in `host/mods.c`): each
//! loading mod's content module (mod.toml's `"content"`) run once while the game starts, before the game opens its
//! first file, in the list's order. `game_init` runs it ([`Loader::content_stage`]) between the loader's scan and the
//! layers' publish, on services of its own: the stage's runtimes are in the content context (no game, no frames, no
//! events), and the declarations it kept are given to the runtime's services at the first acquire phase
//! ([`Loader::start`], [`Services::content_added`]), so `owner/name:id` names resolve for the whole session.
//!
//! A mod's stage, in order: its grants checked as its script's start checks them (every permission it requires
//! granted: `content.add` or `content.patch` among them), [`Services::content_begin`], the module run
//! ([`ContentRunner`]), [`Services::content_end`]; then the outputs made ([`content::plan::Content::outputs`]) and
//! written. A module that fails adds nothing. Cached by content in the game folder's `modcache/content/`:
//!
//! - `plans/<key>.json`: the declarations (`plan.json`), by the content of the mod's script files and mod.toml, the
//!   other files' paths, sizes and times of writing (its data, which a JSON module or `longshot/files` reads), and the
//!   values of its settings marked `restart`: a start with the same ones runs no script, and its plan goes through
//!   [`Services::content_added`] as the module's own declarations would. Its first line says which Longshot and game
//!   build made it (`plan_stamp`): on another, what the module is told may differ (`has()`, the version, a read), so
//!   the module runs again and its plan takes the old one's place. A plan with saved flags is not taken while the
//!   mod lacks `save.flags` (the module runs again, and says why). A module that read the game's data at the call
//!   (`read.placementsSync`, `rowSync`, `mapParamSync`, `mapPagesSync`: the ordered view of the game with the changes
//!   of the mods above it, `super::view`) keeps what it read in its plan, each file with the hash of its inputs: the plan is taken only
//!   while each hashes the same, so a mod above that changed a file it read runs it again.
//! - `<key>/`: the outputs, by the plan, the game files they name and the mod's files they copy (each one's `Stamp`):
//!   a start with the same ones writes only its stamp (`used`). [`Loader::publish_layers`] serves them as the mod's own files: its
//!   `romfs/` as its romfs folder, its `patches/` as its patches, its `packs/<name>.txt` as new packs
//!   (`content::merge`).
//! - `locks/<the key's last three digits>`: empty files, never removed. A run holds its folders' locks, shared with the
//!   other runs, from before it looks at their plans until it ends; a sweep removes a folder only with its lock held alone,
//!   and never one a run was refused the lock of (`<key>/unlocked`).
//!
//! A mod whose tree adds nodes has the game's tree schema made first (`modcache/ainb-schema.txt`,
//! [`content::merge::ainb_schema`]), once a run: its new packs' trees are checked by it.
//!
//! Hot reload runs one mod's stage again when its folder changes while the game runs ([`Loader::content_stage_one`]).
//!
//! With no mod that has a content module, nothing here runs (and `game_init` makes no services for it).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

pub(super) use content::fnv::{SEED, mix, mix_str};
use content::merge::{Rom, put};
use content::plan::{Content, Game, GameFiles, GameModel, GameSchedule, Output, OutputFile};

use super::view::StageView;
use super::{Loader, RowKind, log, warn};
use crate::bindings::Permission;
use crate::call::ModId;
use crate::disk::{EntryKind, FileLock, Locking};
use crate::manifest::ModManifest;
use crate::perms::Grants;
use crate::script::{ContentModule, ContentRunner};
use crate::services::Services;
use crate::services::host::AudioDecode;
use crate::services::mods_host::fit;

/// The stage's folder in `modcache/`.
pub const CONTENT_DIR: &str = "content";
/// The files made by recipes, each once, in the stage's folder: an output of the same recipe is this file under its name.
const MADE_DIR: &str = "made";
/// The made files a stage's outputs use, one a line, beside their `plan.json`.
const MADE_FILE: &str = "made.txt";
/// Outputs of earlier versions, or of mods that are off, that are kept: the newest.
const KEPT: usize = 4;
/// Images made at once, at most.
const WORKERS: usize = 8;
/// Bytes of finished images that wait to be written past which a worker starts no other image, unless the next to be
/// written is its own. Each worker may finish the one it is at, so at most this and an image a worker wait (a 4096 x
/// 4096 one is about 22 MiB made in BC7, 85 MiB in RGBA8: under 1 GiB when every image is of the largest kind).
const HELD_MAX: usize = 256 << 20;
/// How deep a folder of the stage's outputs is removed (an alias may go 24 folders below its `romfs`).
const TREE_DEPTH: usize = 40;
/// A file in a stage's folder that is written at every start that serves it, and at every sweep while it is served: its
/// time says the folder was in use then.
const USED_FILE: &str = "used";
/// A file in a stage's folder that a run served with no lock to hold (its disk refused one): nothing says when that run
/// ends, so no sweep removes the folder. Its own file, as another run that has the lock writes [`USED_FILE`] again.
const UNLOCKED_FILE: &str = "unlocked";
/// How long ago (100 ns ticks: two days) a folder was made or served, at most, for the sweep to leave it.
const RECENT: u64 = 2 * 24 * 3600 * 10_000_000;
/// The locks of the stage's folders, in the stage's folder: outside them, so a folder is removed with its lock held.
const LOCKS_DIR: &str = "locks";
/// How long a start waits, at most, for a sweep of another run's to remove a folder before it takes it.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The lock of a stage's folder: a file for the last three digits of its key, so there are never more than 4,096 of them
/// and none is removed (one removed while another run opens it would be two locks). Two folders of the same digits share
/// one: while a run uses the first, no sweep removes the second.
pub(super) fn lock_path(dir: &Path) -> PathBuf {
    let key = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let digits = key.get(key.len().saturating_sub(3)..).unwrap_or_default();
    dir.with_file_name(LOCKS_DIR).join(digits)
}

/// A folder's lock shared with the other runs that use it, waited for while a sweep holds it. `None` on a disk with no
/// locks (the folder is marked [`UNLOCKED_FILE`] then). `Err`: a sweep held it the whole time, so the folder may be half
/// removed.
fn share_lock(disk: &dyn crate::disk::Disk, lock: &Path) -> Result<Option<FileLock>, String> {
    let from = std::time::Instant::now();
    loop {
        match disk.file_lock(lock, false) {
            Locking::Held(l) => return Ok(Some(l)),
            Locking::Unavailable => return Ok(None),
            Locking::Busy if from.elapsed() < LOCK_WAIT => std::thread::sleep(std::time::Duration::from_millis(10)),
            Locking::Busy => return Err(format!("another run of the game holds {}", lock.display())),
        }
    }
}
/// Why an output is not made when its file could not be written: its folder is not whole then.
const NOT_WRITTEN: &str = "it cannot be written";
/// How often the making says how far it is, in ns.
const SAY_NS: i64 = 5_000_000_000;
/// What to say of a stage's outputs at each start, one line each, beside their `plan.json` (none: no file).
const NOTES_FILE: &str = "notes.txt";
/// Script files a plan's key reads, at most.
const PLAN_FILES: usize = 512;
/// The bytes of a failed module's error on its mod's row, at most, and of its entry's before it (the log has them
/// whole): a Text of the Mods tab's page takes 4096 and a line's help 1024, with whom to tell and what the switch does
/// in them.
pub(super) const WHY_BYTES: usize = 400;
/// A script file's most bytes read for the key (`MODRT_MODULE_MAX`).
const SCRIPT_MAX: usize = 8 << 20;
/// A file of the mod's the outputs copy (a model, a texture, an animation), at most.
const ASSET_MAX: usize = 64 << 20;
/// A `bwav:` sound's samples, decoded, at most (128 MiB: about 11 minutes of 48 kHz stereo).
const SOUND_MAX: usize = 128 << 20;
/// A kept plan's most bytes.
const PLAN_MAX: usize = 16 << 20;
/// How deep the mod's folder is walked for the key.
const WALK_DEPTH: usize = 8;
/// The pause menu's table (an item's slot).
const POUCH_TABLE: &str = "UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml";

/// A script module's name (what the plan's key reads by content): JavaScript, or the TypeScript the game compiles; and
/// the manifest (`mod.toml`).
fn script_name(name: &str) -> bool {
    name.ends_with(".js")
        || name.ends_with(".mjs")
        || (name.ends_with(".ts") && !name.ends_with(".d.ts"))
        || name.ends_with(".tsx")
        || (name.ends_with(".mts") && !name.ends_with(".d.mts"))
        || crate::manifest::file::is_name(name)
}

/// What the outputs read of the player's game: its text archives, tables, flag list, pause-menu table and sound
/// links and lists.
#[derive(Debug, Default)]
struct Facts {
    mals: Vec<String>,
    tables: [Option<String>; 3],
    flags: Option<String>,
    pouch: Option<String>,
    sound_links: Option<String>,
    sound_lists: Option<String>,
}

/// The last file by name of a folder of the game's whose name starts with `prefix` and ends with `suffix`.
fn last_of(rom: &dyn Rom, dir: &str, prefix: &str, suffix: &str) -> Option<String> {
    rom.game_list(dir)?
        .into_iter()
        .filter(|(n, is_dir)| !is_dir && n.starts_with(prefix) && n.ends_with(suffix) && n.len() < 100)
        .map(|(n, _)| n)
        .max()
        .map(|n| format!("{dir}/{n}"))
}

fn facts(rom: &dyn Rom) -> Facts {
    let mut mals: Vec<String> = rom
        .game_list("Mals")
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, is_dir)| !is_dir && n.ends_with(".sarc.zs") && n.len() < 80)
        .map(|(n, _)| format!("Mals/{n}"))
        .collect();
    mals.sort();
    mals.truncate(32);
    let prefix = ["ActorInfo.Product.", "GameActorInfo.Product.", "PouchActorInfo.Product."];
    Facts {
        mals,
        tables: prefix.map(|p| last_of(rom, "RSDB", p, ".rstbl.byml.zs")),
        flags: last_of(rom, "GameData", "GameDataList.Product.", ".byml.zs"),
        pouch: [POUCH_TABLE.to_owned(), format!("{POUCH_TABLE}.zs")].into_iter().find(|p| rom.game_size(p).is_some()),
        sound_links: last_of(rom, "SLink2", "slink2.Product.", ".bslnk.zs"),
        sound_lists: last_of(rom, "Sound/ResourceListPack", "BarslistPack.Product.", ".byml.zs"),
    }
}

/// The player's game as the outputs read it.
struct GameRom<'a>(&'a dyn Rom);

impl GameRom<'_> {
    fn model_file(&self, project: &str, fmdb: &str) -> bool {
        ["zs", "mc"].iter().any(|e| self.0.game_size(&format!("Model/{project}.{fmdb}.bfres.{e}")).is_some())
    }
}

impl GameFiles for GameRom<'_> {
    fn model_of(&self, name: &str) -> Result<GameModel, String> {
        if !name.contains('.')
            && let Some(pack) = self.0.game(&format!("Pack/Actor/{name}.pack.zs"))
        {
            // (an actor's: its ModelInfo, through its ActorParam's $parent chain)
            let (doc, _) = content::pack::component(&pack, name, "ModelInfo")
                .map_err(|e| format!("the game's {name} has no model ({e})"))?;
            let get = |k: &str| {
                doc.root.as_ref().and_then(|r| r.get(k)).and_then(content::byml::Node::text).filter(|s| !s.is_empty())
            };
            let (Some(project), Some(fmdb)) = (get("ModelProjectName"), get("FmdbName")) else {
                return Err(format!("the game's {name} has no model (its ModelInfo names none)"));
            };
            if !self.model_file(project, fmdb) {
                return Err(format!(
                    "the game's {name} names the model {project}.{fmdb}, which is no file of the game's"
                ));
            }
            return Ok(GameModel { project: project.to_owned(), fmdb: fmdb.to_owned() });
        }
        let (project, fmdb) = name.split_once('.').unwrap_or((name, name));
        if self.model_file(project, fmdb) {
            return Ok(GameModel { project: project.to_owned(), fmdb: fmdb.to_owned() });
        }
        Err(format!("the game has no actor {name} and no model Model/{project}.{fmdb}.bfres.zs"))
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.game(path)
    }

    fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
        let Some(pack) = self.0.game(&format!("Pack/Actor/{actor}.pack.zs")) else {
            return Err(format!("the game has no actor {actor}"));
        };
        let Some(file) = content::pack::reference(&pack, actor, "AISchedule") else {
            return Err(format!("the game's {actor} has no schedule (no AISchedule component)"));
        };
        // (its pack's member, or a file of the RomFS: the game keeps its NPCs' schedules there)
        let bytes = content::pack::member_bytes(&pack, &file).map(<[u8]>::to_vec).or_else(|| self.0.game(&file));
        let Some(bytes) = bytes else {
            return Err(format!("the game's {actor} names the schedule {file}, which is no file of the game's"));
        };
        let doc = content::byml::Document::read(&bytes)
            .map_err(|e| format!("the game's schedule {file} cannot be read ({e})"))?;
        Ok(GameSchedule::read(file, doc.root.as_ref()))
    }

    fn has(&self, path: &str) -> bool {
        self.0.game_size(path).is_some()
    }

    fn sound_set(&self, actor: &str) -> Result<String, String> {
        let Some(pack) = self.0.game(&format!("Pack/Actor/{actor}.pack.zs")) else {
            return Err(format!("the game has no actor {actor}"));
        };
        let none = || format!("the game's {actor} has no sound set (its SLink names none)");
        let (doc, _) = content::pack::component(&pack, actor, "SLink").map_err(|e| match e {
            content::pack::PackError::NoSuchComponent { .. } | content::pack::PackError::TakenAway { .. } => none(),
            e => format!("the game's {actor}: its SLink is not read: {e}"),
        })?;
        let user = doc.root.as_ref().and_then(|r| r.get("UserName")).and_then(content::byml::Node::text);
        user.filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(none)
    }

    fn animations_of(&self, actor: &str) -> Result<Vec<String>, String> {
        Ok(self.animation_entries(actor)?.into_iter().map(|(project, _)| project).collect())
    }

    fn retargets(&self, actor: &str) -> Vec<(String, String)> {
        let entries = self.animation_entries(actor).unwrap_or_default();
        entries.into_iter().filter_map(|(project, retarget)| Some((project, retarget?))).collect()
    }

    fn plays(&self, animations: &[String], clips: &[&str]) -> bool {
        animations.iter().any(|project| {
            self.0.game(&content::plan::animation_path(project)).is_some_and(|b| content::assets::anim_named(&b, clips))
        })
    }
}

impl GameRom<'_> {
    /// A game actor's animation files, in its Animation component's order: each one's name, and a retargeted one's
    /// `RetargetModel` ("" when its entry names none).
    fn animation_entries(&self, actor: &str) -> Result<Vec<(String, Option<String>)>, String> {
        use content::byml::Node;
        let Some(pack) = self.0.game(&format!("Pack/Actor/{actor}.pack.zs")) else {
            return Err(format!("the game has no actor {actor}"));
        };
        // (an actor with no Animation component has no clips at all, and no list to add one to)
        let Ok((doc, _)) = content::pack::component(&pack, actor, "Animation") else {
            return Err(format!("the game's {actor} has no Animation component: it plays no animation files"));
        };
        let list = doc.root.as_ref().and_then(|r| r.get("AnimationResources")).and_then(Node::as_array);
        Ok(list
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let project = r.get("ModelProjectName").and_then(Node::text).filter(|p| !p.is_empty())?;
                let retarget = matches!(r.get("IsRetarget"), Some(Node::Bool(true)))
                    .then(|| r.get("RetargetModel").and_then(Node::text).unwrap_or_default().to_owned());
                Some((project.to_owned(), retarget))
            })
            .collect())
    }
}

/// The file of the mod's a recipe or a copy names (`zs:<file>`, `bntx:<format>:<file>`, `bwav:<loop>:<file>`, or
/// the path itself).
fn recipe_file(from: &str) -> &str {
    if let Some(f) = from.strip_prefix("zs:") {
        return f;
    }
    if let Some(f) = from.strip_prefix("game:") {
        return f;
    }
    for r in ["bntx:", "bwav:"] {
        if let Some(rest) = from.strip_prefix(r) {
            return rest.split_once(':').map_or("", |(_, f)| f);
        }
    }
    from
}

/// The `from` of an alias's output: the game's RomFS path after it, read from the player's own game.
const GAME_COPY: &str = "game:";

/// The last writes that say nothing of a file: before 1981, in 100 ns ticks (none known, and the 1980-01-01 a package's
/// entries all have, which some programs that unpack one give its files).
const UNTIMED: u64 = 347_155_200 * 10_000_000;

/// What tells a mod's file from the same one changed: its size and last write, and its bytes' hash where the last write
/// says nothing ([`UNTIMED`]).
#[derive(PartialEq, Eq)]
struct Stamp {
    size: u64,
    at: u64,
    bytes: Option<u64>,
}

impl Stamp {
    /// The stamp of `file` in the mod's folder `root`, `None` when it is not there.
    fn of(disk: &dyn crate::disk::Disk, root: &Path, file: &str) -> Option<Stamp> {
        let (size, at) = disk.meta(&root.join(file))?;
        let bytes = (at < UNTIMED).then(|| disk.read_inside(root, file, ASSET_MAX).map_or(0, |d| mix(SEED, &d)));
        Some(Stamp { size, at, bytes })
    }

    /// `key` with it.
    fn mix(&self, key: u64) -> u64 {
        let key = mix(mix(key, &self.size.to_le_bytes()), &self.at.to_le_bytes());
        self.bytes.map_or(key, |h| mix(key, &h.to_le_bytes()))
    }
}

/// What a file made by a recipe is known by: its recipe, what it is made as (its name goes into it), and the file it is made
/// of, by its [`Stamp`] in `stamps`, the outputs' key's own (a game file by its bytes' hash, `games`, which the outputs' key took as it read them); a
/// sound by the game's stream it replaces too, whose channels and loop it takes. Asked before any of them is read.
/// `None` for a file of the mod's as it is, which needs no making, and for one that is not there.
fn made_key(
    rom: &dyn Rom,
    games: &BTreeMap<String, u64>,
    stamps: &BTreeMap<&str, Option<Stamp>>,
    root: &Path,
    rel: &str,
    from: &str,
) -> Option<String> {
    let of = recipe_file(from);
    if of == from {
        return None;
    }
    let key = mix(mix_str(SEED, "longshot content made"), &content::plan::VERSION.to_le_bytes());
    let mut key = mix_str(mix_str(mix_str(key, rel), from), &root.to_string_lossy());
    // (a game file by its bytes, as the stage's key has it: a game update that changes it, at any size, makes it again)
    if let Some(file) = from.strip_prefix(GAME_COPY) {
        return Some(format!("{:016x}", mix(key, &games.get(file)?.to_le_bytes())));
    }
    if from.starts_with("bwav:") {
        key = mix(key, &mix(SEED, &rom.game(game_stream(rel))?).to_le_bytes());
    }
    Some(format!("{:016x}", stamps.get(of)?.as_ref()?.mix(key)))
}

/// The game's stream a sound's output replaces, by the output's path.
fn game_stream(rel: &str) -> &str {
    rel.strip_prefix("romfs/").unwrap_or(rel)
}

/// A folder and all in it removed, no link followed: `true` when it is gone.
fn remove_tree(disk: &dyn crate::disk::Disk, dir: &Path, depth: usize) -> bool {
    if depth > TREE_DEPTH {
        return false;
    }
    for e in disk.list(dir).unwrap_or_default() {
        let Some(name) = e.name else { return false };
        let path = dir.join(name);
        let gone = match e.kind {
            EntryKind::Dir => remove_tree(disk, &path, depth + 1),
            EntryKind::File => disk.remove_file(&path),
            EntryKind::Other => false,
        };
        if !gone {
            return false;
        }
    }
    disk.remove_dir(dir)
}

/// Whether a folder's last use (its time, 100 ns ticks since 1970; 0 when not known) is within [`RECENT`] of `now`.
pub(super) fn recently(stamp: u64, now: u64) -> bool {
    stamp != 0 && now.saturating_sub(stamp) < RECENT
}

/// Now, in 100 ns ticks since 1970 (what [`crate::disk::Disk::meta`] gives for a file's last write).
fn now_ticks() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos() / 100).unwrap_or(u64::MAX))
}

/// One image of the outputs to make: the output's number, its path, its recipe's colour format, and the mod's file.
struct Job<'a> {
    n: usize,
    rel: &'a str,
    bc7: bool,
    srgb: bool,
    file: &'a str,
}

/// The images of these outputs that are not made yet: each a recipe for a BNTX whose made file (`keys`, an output's at its
/// place) is not there.
fn image_jobs<'a>(
    disk: &dyn crate::disk::Disk,
    outputs: &'a [content::plan::Output],
    keys: &[Option<String>],
    made_dir: &Path,
) -> Vec<Job<'a>> {
    use content::assets::recipe::Recipe;
    let mut jobs = Vec::new();
    for (n, (o, key)) in outputs.iter().zip(keys).enumerate() {
        let OutputFile::Copy { from } = &o.file else { continue };
        let Some(Recipe::Bntx { bc7, srgb, file }) = Recipe::parse(from) else { continue };
        let made = key.as_ref().map(|k| made_dir.join(k));
        if out_ok(&o.path) && made.is_none_or(|m| disk.kind(&m) != Some(EntryKind::File)) {
            jobs.push(Job { n, rel: &o.path, bc7, srgb, file });
        }
    }
    jobs
}

/// What the workers share with the one that writes the outputs.
#[derive(Default)]
struct PoolState {
    /// The images made, by their outputs' numbers, not written yet.
    done: BTreeMap<usize, Result<Vec<u8>, String>>,
    /// Bytes of the images in `done`.
    held: usize,
    /// The number of the output whose image is written next: its worker never waits for room.
    needed: usize,
    /// The writing is over: the workers stop.
    stop: bool,
}

/// The images of a stage's outputs made on worker threads while the main one writes the outputs in their order: a model's
/// textures are most of a mod's first preparation, and each is its own. The finished ones waiting to be written are
/// bounded by [`HELD_MAX`].
struct Pool<'a> {
    disk: &'a dyn crate::disk::Disk,
    root: &'a Path,
    jobs: Vec<Job<'a>>,
    next: AtomicUsize,
    live: AtomicUsize,
    state: Mutex<PoolState>,
    room: Condvar,
}

impl<'a> Pool<'a> {
    fn new(disk: &'a dyn crate::disk::Disk, root: &'a Path, jobs: Vec<Job<'a>>) -> Self {
        let needed = jobs.first().map_or(usize::MAX, |j| j.n);
        Pool {
            disk,
            root,
            jobs,
            next: AtomicUsize::new(0),
            live: AtomicUsize::new(0),
            state: Mutex::new(PoolState { needed, ..PoolState::default() }),
            room: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One worker thread's start (a thread that cannot start leaves its work to the others, and in the end to the one
    /// that writes). It is counted until it ends ([`Live`]): with none left, the writer makes what is left itself.
    fn start<'scope>(&'scope self, s: &'scope std::thread::Scope<'scope, '_>) {
        self.live.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new().name("lsmod-prepare".into()).spawn_scoped(s, move || {
            let _live = Live(self);
            self.work();
        });
        if spawned.is_err() {
            self.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Images made, one after another, until there are none left or the writing is over.
    fn work(&self) {
        while self.work_one(true) {}
    }

    /// The next image made: `false` when there is none left or the writing is over. A worker (`wait`) waits for room
    /// while the images held are over [`HELD_MAX`] and its own is not the next written; the one that writes, making
    /// them when no worker could start, never does (it is the one that would make the room).
    fn work_one(&self, wait: bool) -> bool {
        use content::assets::recipe::make_bntx;
        let Some(job) = self.jobs.get(self.next.fetch_add(1, Ordering::SeqCst)) else { return false };
        {
            let mut st = self.lock();
            while wait && !st.stop && st.held >= HELD_MAX && job.n > st.needed {
                st = self.room.wait(st).unwrap_or_else(PoisonError::into_inner);
            }
            if st.stop {
                return false;
            }
        }
        {
            let make = || {
                let image = self.disk.read_inside(self.root, job.file, ASSET_MAX);
                let image = image.map_err(|e| format!("{} cannot be read: {e}", job.file))?;
                make_bntx(job.rel, job.bc7, job.srgb, job.file, &image).map_err(|e| e.to_string())
            };
            // (a panic is this image's error, in a build that unwinds: the tests, modtool. The game's aborts)
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make))
                .unwrap_or_else(|_| Err(format!("{}: making it panicked", job.file)));
            let mut st = self.lock();
            st.held += made.as_ref().map_or(0, Vec::len);
            st.done.insert(job.n, made);
            self.room.notify_all();
        }
        true
    }

    /// The image of output `n`, waited for (`None`: it has none to make); `say` is called about once a second while it
    /// is waited for.
    fn take(&self, n: usize, say: &mut dyn FnMut()) -> Option<Result<Vec<u8>, String>> {
        let at = self.jobs.binary_search_by_key(&n, |j| j.n).ok()?;
        let after = self.jobs.get(at + 1).map_or(usize::MAX, |j| j.n);
        let mut st = self.lock();
        loop {
            if let Some(made) = st.done.remove(&n) {
                st.held -= made.as_ref().map_or(0, Vec::len);
                st.needed = after;
                self.room.notify_all();
                return Some(made);
            }
            st.needed = n;
            self.room.notify_all();
            if self.live.load(Ordering::SeqCst) == 0 {
                // (no worker could start, or none is left: the images are made here, one at a time up to this one,
                // never waiting for room; one no worker left made is an error, not a wait with nobody to end it)
                drop(st);
                if !self.work_one(false) {
                    st = self.lock();
                    if let Some(made) = st.done.remove(&n) {
                        st.held -= made.as_ref().map_or(0, Vec::len);
                        st.needed = after;
                        return Some(made);
                    }
                    return Some(Err("its image was not made: the threads that make them stopped".to_owned()));
                }
                st = self.lock();
                continue;
            }
            st =
                self.room.wait_timeout(st, std::time::Duration::from_secs(1)).unwrap_or_else(PoisonError::into_inner).0;
            drop(st);
            say();
            st = self.lock();
        }
    }

    /// The writing is over: workers that wait stop.
    fn stop(&self) {
        self.lock().stop = true;
        self.room.notify_all();
    }
}

/// A worker counted in [`Pool::live`] while it runs: dropped as it ends, by a panic too (a build that unwinds: the
/// tests, modtool), so the writer waiting for an image never waits on a worker that is gone.
struct Live<'p, 'a>(&'p Pool<'a>);

impl Drop for Live<'_, '_> {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
        let _st = self.0.lock();
        self.0.room.notify_all();
    }
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    /// A worker whose image panics gives that image an error and goes on to the next: the writer waits for neither, and
    /// the worker is counted no longer once it ends.
    #[test]
    fn an_image_that_panics_is_an_error_and_its_worker_goes_on() {
        let disk = crate::disk::FaultDisk { read_panics: true, ..Default::default() };
        let job = |n| Job { n, rel: "romfs/Tex/A.bntx.zs", bc7: false, srgb: true, file: "a.png" };
        let pool = Pool::new(&disk, Path::new("/m"), vec![job(0), job(3)]);
        std::thread::scope(|s| {
            pool.start(s);
            let made = [0, 3].map(|n| pool.take(n, &mut || {}));
            pool.stop();
            for m in made {
                assert_eq!(m, Some(Err("a.png: making it panicked".to_owned())));
            }
        });
        assert_eq!(pool.live.load(Ordering::SeqCst), 0);
    }
}

/// The first line of a kept plan: the Longshot and the game build that made it. (The schema's hash is for a developer's
/// builds: the version's fingerprint leaves `game/` out.) A Longshot from before the stamps reads no JSON in it, and
/// runs the module.
fn plan_stamp() -> String {
    let h = mix_str(mix_str(SEED, &host_sys::info::version()), &host_sys::info::build_id());
    format!("{:016x}\n", mix_str(h, crate::bindings::SCHEMA_SHA256))
}

/// The folders the outputs are in, by their paths in the stage's folder, with those above them (`""`: the stage's own).
fn folders_of(outputs: &[Output]) -> BTreeSet<&Path> {
    outputs.iter().filter(|o| out_ok(&o.path)).flat_map(|o| Path::new(&o.path).ancestors().skip(1)).collect()
}

/// A path the outputs name, kept inside the stage's folder: none of its names is a link's while it is made
/// ([`content::plan::LINK_TMP`], which an alias is refused for as it is declared).
fn out_ok(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains(['\\', ':'])
        && rel.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !content::plan::link_tmp(p))
}

impl Loader {
    /// Whether a loading mod has a content module: the stage has something to run.
    #[must_use]
    pub fn has_content_modules(&self) -> bool {
        self.rows
            .iter()
            .any(|r| r.is_manifest() && self.loads(&r.id) && self.manifest(&r.id).is_some_and(|m| m.content.is_some()))
    }

    /// The content stage (see the module's doc): each loading mod's content module run (or its plan taken from the
    /// cache) in the list's order, its outputs made in `modcache/content/`, for [`Loader::publish_layers`] to serve
    /// and [`Loader::start`] to give the runtime's services. `services` are the stage's (a test's may be the
    /// runtime's); `rom` reads the player's game. After [`Loader::scan`] (run first when it has not). How many mods'
    /// content was added.
    pub fn content_stage(
        &mut self,
        services: &mut Services,
        runner: &mut dyn ContentRunner,
        rom: Arc<dyn Rom>,
    ) -> usize {
        self.scan();
        let mut added = 0;
        // (one pass: each module's view reads the patch folders the views above it read from the pass)
        self.view_pass = Some(Arc::default());
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            if !r.is_manifest()
                || r.chosen.is_none()
                || !self.loads(&r.id)
                || matches!(r.kind, RowKind::NativeSystem(_))
            {
                continue;
            }
            let Some(m) = self.manifest(&r.id) else { continue };
            let Some(module) = m.content.clone() else { continue };
            if self.stage_one(services, runner, &rom, i, &m, &module) {
                added += 1;
            }
        }
        self.view_pass = None;
        added
    }

    /// The content stage of the loading mod `id` alone (hot reload's, when its folder changed while the game runs:
    /// [`Loader::hot_layers`]): its plan taken from the cache when its scripts are the same, else its module run again,
    /// and its outputs found made or made now. `services` and `runner` are the stage's own, as at the start. Whether
    /// its content was added (its row's outputs kept for the layers' rebuild).
    pub fn content_stage_one(
        &mut self,
        services: &mut Services,
        runner: &mut dyn ContentRunner,
        rom: Arc<dyn Rom>,
        id: &str,
    ) -> bool {
        let Some(i) = self.row(id) else { return false };
        let r = &self.rows[i];
        if !r.is_manifest() || r.chosen.is_none() || !self.loads(id) || matches!(r.kind, RowKind::NativeSystem(_)) {
            return false;
        }
        let Some(m) = self.manifest(id) else { return false };
        let Some(module) = m.content.clone() else { return false };
        self.stage_one(services, runner, &rom, i, &m, &module)
    }

    /// What a content module may use: its mod's [`super::start_grants`].
    fn stage_grants(&self, services: &Services, i: usize, m: &ModManifest) -> Result<Grants, String> {
        let perms = services.perms.borrow();
        // (a mod of low-risk permissions with no way off the PC is never asked: what it requires is its own here, and
        // the start's grant keeps it in profile.json, crate::perms::Perms::grant_quiet; but one the player took back,
        // which it waits for as for any)
        let mut have = perms.granted_for(m);
        for p in m.permissions.iter().filter(|p| perms.gives_unasked(m, p)) {
            have.insert(p.clone());
        }
        super::start_grants(m, self.rows[i].system, &have).map_err(|e| e.to_string())
    }

    /// The folder a loading mod's content module runs in (a package unpacked into the cache first).
    fn stage_root(&mut self, i: usize) -> Result<PathBuf, String> {
        let c = self.rows[i].chosen.ok_or("not chosen")?;
        if !self.found[c].package {
            return Ok(self.found[c].path.clone());
        }
        if let Some(root) = self.rows[i].root.clone() {
            return Ok(root);
        }
        let root = self.unpack(c)?;
        self.rows[i].root = Some(root.clone());
        Ok(root)
    }

    /// The plan's key: the mod's script files and mod.toml by content, its other files by path, size and last write,
    /// and by value its settings marked `restart` and the other mods' settings its `reads` lists.
    fn plan_key(&self, services: &Services, id: &ModId, root: &Path, m: &ModManifest, grants: &[bool]) -> u64 {
        let mut h = mix_str(SEED, "longshot content plan 1");
        // (the grants the module's run depends on: a plan made with one is not kept once it is taken back, nor one made
        // without it once it is granted: an optional `content.read` gives a module its reads, a fallback without them)
        h = mix(h, &grants.iter().map(|g| u8::from(*g)).collect::<Vec<u8>>());
        h = mix_str(mix_str(h, crate::bindings::API_VERSION), "content 1");
        for s in m.settings.iter().filter(|s| s.restart) {
            h = mix_str(h, &s.id);
            let v = services.settings.borrow().value(&services.storage.borrow(), id.as_str(), m, &s.id);
            h = mix_str(h, v.as_deref().unwrap_or("(none)"));
        }
        // (and the other mods' settings it may read: `reads`)
        for read in &m.reads {
            h = mix_str(h, read);
            let v = read.split_once(':').and_then(|(other, key)| {
                let om = services.manifest(other);
                services.settings.borrow().other_value(&services.storage.borrow(), other, om.as_deref(), key)
            });
            h = mix_str(h, v.as_deref().unwrap_or("(none)"));
        }
        let (mut names, mut others) = (Vec::new(), 0u64);
        self.key_walk(root, "", 0, &mut names, &mut others);
        h = mix(h, &others.to_le_bytes());
        names.sort();
        for n in names {
            h = mix_str(h, &n);
            h = match self.cfg.disk.read_inside(root, &n, SCRIPT_MAX) {
                Ok(b) => mix(h, &b),
                Err(_) => mix_str(h, "(unreadable)"),
            };
        }
        h
    }

    fn key_walk(&self, root: &Path, rel: &str, depth: usize, names: &mut Vec<String>, others: &mut u64) {
        if depth >= WALK_DEPTH {
            return;
        }
        let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
        let Some(mut entries) = self.cfg.disk.list(&dir) else { return };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            let Some(name) = e.name else { continue };
            if name.starts_with('.')
                || names.len() >= PLAN_FILES
                || (depth == 0 && matches!(name.as_str(), "node_modules" | "romfs" | "patches"))
            {
                continue;
            }
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            match e.kind {
                EntryKind::Dir => self.key_walk(root, &sub, depth + 1, names, others),
                EntryKind::File if script_name(&sub) => names.push(sub),
                EntryKind::File => {
                    let (size, at) = self.cfg.disk.meta(&root.join(&sub)).unwrap_or((0, 0));
                    *others =
                        others.wrapping_add(mix(mix(mix_str(SEED, &sub), &size.to_le_bytes()), &at.to_le_bytes()));
                }
                EntryKind::Other => {}
            }
        }
    }

    /// One mod's stage: `true` with its outputs' folder kept in its row and its declarations for the runtime.
    fn stage_one(
        &mut self,
        services: &mut Services,
        runner: &mut dyn ContentRunner,
        rom: &Arc<dyn Rom>,
        i: usize,
        m: &Arc<ModManifest>,
        module: &str,
    ) -> bool {
        let t0 = host_sys::time::now_ns();
        let id = ModId::new(self.rows[i].id.as_str());
        let system = self.rows[i].system;
        self.rows[i].content_note.clear();
        self.list_grants(services, i, system);
        let grants = match self.stage_grants(services, i, m) {
            Ok(g) => g,
            Err(why) => {
                warn(&format!("mods: {id}: its content module is not run: {why}"));
                return false;
            }
        };
        let root = match self.stage_root(i) {
            Ok(r) => r,
            Err(why) => {
                warn(&format!("mods: {id}: its content module is not run: {why}"));
                return false;
            }
        };
        services.set_manifest(&id, Some(Arc::clone(m)));
        // (the mods its `reads` names that load in this run: their settings are read by their manifests, whether or not
        // they have a content module of their own; a mod that does not load reads as null, as it does in play)
        for other in m.reads.iter().filter_map(|r| r.split_once(':')).map(|(other, _)| other) {
            if services.manifest(other).is_none()
                && self.loads(other)
                && let Some(om) = self.manifest(other)
            {
                services.set_manifest(&ModId::new(other), Some(om));
            }
        }
        services.set_mod_root(&id, Some(root.clone()));
        // (granted, and the run plays in the mod's own profile that is not vanilla-compatible: the player's saves never
        // get a mod's flags)
        let allow_saved = grants.holds(Permission::SaveFlags) && services.plays_in_flags_profile(id.as_str());
        let lang = m.default_language.as_deref().unwrap_or("").to_owned();
        let base = self.cfg.cache_dir.join(CONTENT_DIR);
        let plan_path = base.join("plans").join(format!(
            "{:016x}.json",
            self.plan_key(
                services,
                &id,
                &root,
                m,
                &[
                    grants.holds(Permission::ContentAdd),
                    grants.holds(Permission::ContentPatch),
                    grants.holds(Permission::ContentRead),
                    allow_saved
                ]
            )
        ));
        // (what its sync reads read: the game with the layers of the rows above it, made at the first need)
        let mut view: Option<Rc<StageView>> = None;
        let mut view_of = |l: &mut Loader| -> Rc<StageView> {
            Rc::clone(view.get_or_insert_with(|| {
                let sources: Vec<_> = (0..i).filter_map(|j| l.layer_source(j)).collect();
                let pass = l.view_pass.clone().unwrap_or_default();
                Rc::new(StageView::in_pass(Arc::clone(rom), Arc::clone(&l.cfg.disk), &sources, pass))
            }))
        };
        // (the declarations: the plan this Longshot made before of the same files, else the content module run now)
        let stamp = plan_stamp();
        let kept = match self.cfg.disk.read(&plan_path, PLAN_MAX) {
            Ok(text) if !text.starts_with(stamp.as_bytes()) => {
                log(&format!(
                    "mods: {id}: content: another Longshot or game build made the kept plan: its module runs again"
                ));
                None
            }
            Ok(text) => match Content::from_plan(id.as_str(), &lang, &text[stamp.len()..]) {
                Ok(c) if !allow_saved && c.saved_flags() > 0 => {
                    log(&format!(
                        "mods: {id}: content: the kept plan declares saved flags, and save.flags is not granted: its module runs again"
                    ));
                    None
                }
                Ok(c) if !c.reads().is_empty() => match view_of(self).changed(c.reads()) {
                    Some(target) => {
                        log(&format!(
                            "mods: {id}: content: {target}, which its module read, reads otherwise now: its module runs again"
                        ));
                        None
                    }
                    None => Some(c),
                },
                Ok(c) => Some(c),
                Err(e) => {
                    log(&format!("mods: {id}: content: the kept plan is not used ({e}): its module runs again"));
                    None
                }
            },
            Err(_) => None,
        };
        let ran = kept.is_none();
        let c = if let Some(c) = kept {
            services.content_added(&id, c.clone());
            c
        } else {
            services.perms.get_mut().started(id.as_str(), grants);
            services.content_begin(&id, &lang, allow_saved);
            let view = view_of(self);
            services.content_reads(Some(Rc::clone(&view) as Rc<dyn crate::services::host::StageReader>));
            let run = runner.run(services, &ContentModule { id: &id, root: &root, module, system });
            services.perms.get_mut().gone(id.as_str());
            if let Err(why) = run {
                services.content_abort();
                warn(&format!(
                    "mods: {id}: its content module ({module}) failed: {why}: nothing of its content is added"
                ));
                self.rows[i].content_note = format!(
                    "Its content was not added: its content module failed ({}). Please tell the mod's author.",
                    fit(&why, WHY_BYTES)
                );
                return false;
            }
            let Some(mut c) = services.content_end() else { return false };
            let reads = view.take_reads();
            let n = reads.len();
            if !c.set_reads(reads) {
                // (a plan whose reads are not all kept could be taken when one changed: none is kept)
                warn(&format!(
                    "mods: {id}: content: its module read {n} files, more than a plan keeps ({}): it runs again at every start",
                    content::plan::READS
                ));
            } else if !(self.cfg.disk.make_dirs(&base.join("plans"))
                && put(rom.as_ref(), &plan_path, (stamp + &c.plan()).as_bytes(), false))
            {
                warn(&format!(
                    "mods: {id}: content: its plan cannot be kept ({}): its module runs again at the next start",
                    plan_path.display()
                ));
            }
            c
        };
        // (a tree that adds nodes: the game's tree schema, which the new packs' trees are checked by, made once a run)
        if c.adds_nodes() && !self.schema_checked {
            self.schema_checked = true;
            content::merge::ainb_schema(rom.as_ref(), &self.cfg.cache_dir);
        }
        let decoder = services.hosts().decode.clone();
        let Some((dir, made)) = self.stage_outputs(&id, &root, &c, rom.as_ref(), decoder.as_deref()) else {
            services.content_forget(&id);
            self.rows[i].content_note = "Its content was not added: it could not be made (the log says why).".into();
            return false;
        };
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for e in c.entries() {
            *counts.entry(e.kind.name()).or_default() += 1;
        }
        let said: Vec<String> = counts.iter().map(|(k, n)| format!("{n} {k}")).collect();
        log(&format!(
            "mods: {id}: content: {} ({}, {}), {} ms",
            if said.is_empty() { "nothing declared".to_owned() } else { said.join(", ") },
            if ran { "its module run" } else { "the plan kept" },
            match made {
                Some(0) => "nothing to make",
                Some(_) => "made now",
                None => "made before",
            },
            (host_sys::time::now_ns() - t0) / 1_000_000
        ));
        self.rows[i].content_out = Some(dir);
        self.content_kept.retain(|(k, _)| k != &id);
        self.content_kept.push((id, c));
        true
    }

    /// A stage's outputs made in `modcache/content/<key>/` (found made before, or written now, `plan.json` last): the
    /// folder, and how many files were written now (`None`: made before). `None` when they cannot be made.
    fn stage_outputs(
        &mut self,
        id: &ModId,
        root: &Path,
        c: &Content,
        rom: &dyn Rom,
        decoder: Option<&dyn AudioDecode>,
    ) -> Option<(PathBuf, Option<usize>)> {
        if c.has_independent_item_slots() && !game_core::equipment::independent_slots_available() {
            warn(&format!("mods: {id}: this game build does not support independent item slots"));
            return None;
        }
        let disk = self.cfg.disk.as_ref();
        let f = facts(rom);
        let mals: Vec<&str> = f.mals.iter().map(String::as_str).collect();
        let game_rom = GameRom(rom);
        let game = Game {
            mals: &mals,
            actor_info: f.tables[0].as_deref(),
            game_actor_info: f.tables[1].as_deref(),
            pouch_actor_info: f.tables[2].as_deref(),
            game_data_list: f.flags.as_deref(),
            pouch_table: f.pouch.as_deref(),
            sound_links: f.sound_links.as_deref(),
            sound_lists: f.sound_lists.as_deref(),
            files: Some(&game_rom),
        };
        if c.entries().any(|e| e.kind == content::plan::Kind::Flag) && f.flags.is_none() {
            warn(&format!("mods: {id}: content: the game has no GameData/GameDataList file: its flags are not added"));
        }
        let outputs = match c.outputs(&game) {
            Ok(o) => o,
            Err(e) => {
                warn(&format!("mods: {id}: its content cannot be made: {e}"));
                return None;
            }
        };
        // (the key: the plan's outputs, the mod's files they copy by their stamps)
        let mut key = mix(mix_str(SEED, "longshot content outputs"), &content::plan::VERSION.to_le_bytes());
        // (each alias's game file read once, here: the made files' keys take its hash)
        let mut games: BTreeMap<String, u64> = BTreeMap::new();
        // (each file of the mod's looked at once: the made files' keys take the same stamps, so what a folder and a made
        // file say they are made of is one thing, and it is looked at again when they are made)
        let mut stamps: BTreeMap<&str, Option<Stamp>> = BTreeMap::new();
        for o in &outputs {
            key = mix_str(key, &o.path);
            match &o.file {
                OutputFile::Bytes(b) => key = mix(key, b),
                OutputFile::Copy { from } => {
                    key = mix_str(key, from);
                    if let Some(game) = from.strip_prefix(GAME_COPY) {
                        // (an alias's game file by its bytes: a game update that changes it makes the copy again, and
                        // a file the game lacks, or cannot be read, is not one that is empty)
                        key = match rom.game(game) {
                            Some(d) => {
                                let h = mix(SEED, &d);
                                games.insert(game.to_owned(), h);
                                mix(mix_str(key, "game file"), &h.to_le_bytes())
                            }
                            None if rom.game_size(game).is_some() => mix_str(key, "game file unreadable"),
                            None => mix_str(key, "no game file"),
                        };
                        continue;
                    }
                    // (a sound takes the channels and loop of the game's stream it replaces: a game update looks at it
                    // again, the made file's key by the stream's own bytes)
                    if from.starts_with("bwav:") {
                        key = mix_str(key, &rom.game_build());
                    }
                    let file = recipe_file(from);
                    let stamp = stamps.entry(file).or_insert_with(|| Stamp::of(disk, root, file));
                    key = stamp.as_ref().map_or_else(|| mix_str(key, "no file"), |s| s.mix(key));
                }
            }
        }
        let dir = self.cfg.cache_dir.join(CONTENT_DIR).join(format!("{key:016x}"));
        // (what to say of it: written as it is made, and said again at each start. A folder made before the notes were
        // has another key: `content::plan::VERSION` is in it, so no plan.json is found with notes never made)
        let notes_path = dir.join(NOTES_FILE);
        let say = |line: &str| warn(&format!("mods: {id}: content: {line}"));
        // (its lock shared before its plan is looked at, and held until the game ends: a run sweeping beside this one
        //  removes it before, and it is made anew here, or not at all: [`Loader::sweep_content`])
        let lock = lock_path(&dir);
        if let std::collections::btree_map::Entry::Vacant(free) = self.content_locks.entry(lock) {
            match share_lock(disk, free.key()) {
                Ok(Some(l)) => {
                    free.insert(l);
                }
                // (a later sweep may get the lock this start was refused: the mark keeps the folder from it)
                Ok(None) => {
                    if !(disk.make_dirs(&dir) && disk.write_atomic(&dir.join(UNLOCKED_FILE), b"")) {
                        warn(&format!(
                            "mods: {id}: {} can be neither locked nor marked: another run of the game may remove it two \
                             days from now",
                            dir.display()
                        ));
                    }
                }
                Err(why) => {
                    warn(&format!("mods: {id}: its content cannot be made: {why}"));
                    return None;
                }
            }
        }
        // (stamped in use as it is chosen, made before or not: it is used lately for the sweeps after this run)
        let _ = disk.make_dirs(&dir) && disk.write_atomic(&dir.join(USED_FILE), b"");
        if disk.kind(&dir.join("plan.json")) == Some(EntryKind::File) {
            let notes = disk.read(&notes_path, PLAN_MAX).unwrap_or_default();
            String::from_utf8_lossy(&notes).lines().for_each(say);
            return Some((dir, None));
        }
        let notes = c.notes(&game);
        notes.iter().for_each(|line| say(line));
        if !notes.is_empty() && !(disk.make_dirs(&dir) && disk.write_atomic(&notes_path, notes.join("\n").as_bytes())) {
            warn(&format!("mods: {id}: content: {} cannot be written", notes_path.display()));
        }
        let mut written = 0;
        // (a file not written, or an alias, a mesh or a skin's image not made: its folder is left without its plan, made
        // again at the next start, as a full disk or a locked file may have stopped it; the folder's key is the files'
        // size and last write, which a file unlocked does not change)
        let mut again = false;
        let made_dir = self.cfg.cache_dir.join(CONTENT_DIR).join(MADE_DIR);
        let mut used: Vec<&str> = Vec::new();
        // (a file of the mod's is still the one the keys name: not saved since)
        let stands = |file: &str| stamps.get(file).is_none_or(|was| Stamp::of(disk, root, file) == *was);
        let keys: Vec<Option<String>> = outputs
            .iter()
            .map(|o| match &o.file {
                OutputFile::Copy { from } => made_key(rom, &games, &stamps, root, &o.path, from),
                OutputFile::Bytes(_) => None,
            })
            .collect();
        // (named before the first is linked: a run that sweeps beside this one keeps the made files a folder names)
        let named = |mut names: Vec<&str>| {
            names.sort_unstable();
            names.dedup();
            let _ = disk.make_dirs(&dir) && disk.write_atomic(&dir.join(MADE_FILE), names.join("\n").as_bytes());
        };
        let any = keys.iter().any(Option::is_some);
        if any {
            named(keys.iter().flatten().map(String::as_str).collect());
        }
        let jobs = image_jobs(disk, &outputs, &keys, &made_dir);
        let pool = Pool::new(disk, root, jobs);
        let started = host_sys::time::now_ns();
        let mut said = started;
        let mut say = |n: usize| {
            let now = host_sys::time::now_ns();
            if now - said > SAY_NS {
                said = now;
                log(&format!(
                    "mods: {id}: content: preparing, {n} of {} files ({} s); kept for the next start",
                    outputs.len(),
                    (now - started) / 1_000_000_000
                ));
            }
        };
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let finished = std::thread::scope(|scope| {
            for _ in 0..cores.min(WORKERS).min(pool.jobs.len()) {
                pool.start(scope);
            }
            let r = (|| {
                for (n, o) in outputs.iter().enumerate() {
                    say(n);
                    // (its image, made on a worker: waited for, the progress said meanwhile)
                    let image = pool.take(n, &mut || say(n));
                    if !out_ok(&o.path) {
                        continue;
                    }
                    // (a folder made in part of another file than its key names is never taken as made)
                    if o.path == "plan.json"
                        && let Some(file) = stamps.keys().find(|f| !stands(f))
                    {
                        warn(&format!(
                            "mods: {id}: content: {file} was changed while its outputs were made: they are made again at \
                             the next start"
                        ));
                        // (nor by the plan of a run that made it beside this one, before the file was saved)
                        disk.remove_file(&dir.join("plan.json"));
                        disk.sync_dir(&dir);
                        continue;
                    }
                    if again && o.path == "plan.json" {
                        warn(&format!(
                            "mods: {id}: content: a file was not written, or an alias, a mesh or a skin's image not \
                             made: its outputs are made again at the next start"
                        ));
                        continue;
                    }
                    // (every name the plan speaks for on the disk before the plan: a power cut must not leave it alone)
                    if o.path == "plan.json" {
                        for folder in folders_of(&outputs) {
                            disk.sync_dir(&dir.join(folder));
                        }
                    }
                    let path = dir.join(&o.path);
                    // (a file of a recipe, made before: the same file under this name)
                    let key = keys.get(n).and_then(Option::as_ref);
                    let made_file = key.map(|k| made_dir.join(k));
                    if let (Some(k), Some(file)) = (key, &made_file)
                        && disk.kind(file) == Some(EntryKind::File)
                        && path.parent().is_some_and(|p| disk.make_dirs(p))
                        && disk.link(file, &path)
                    {
                        used.push(k);
                        written += 1;
                        continue;
                    }
                    let made = match &o.file {
                        OutputFile::Bytes(b) => {
                            path.parent().is_some_and(|p| disk.make_dirs(p)) && put(rom, &path, b, false)
                        }
                        OutputFile::Copy { from } => match match image {
                            Some(image) => image.and_then(|b| {
                                let dirs = path.parent().is_some_and(|p| disk.make_dirs(p));
                                if dirs && put(rom, &path, &b, true) { Ok(()) } else { Err(NOT_WRITTEN.into()) }
                            }),
                            None => self.make_copy(root, &o.path, from, &path, rom, decoder),
                        } {
                            Ok(()) => {
                                // (kept under its recipe for the next version, where the disk can, and unless the
                                // file it was made of was saved since)
                                if let (Some(k), Some(file)) = (key, &made_file)
                                    && stands(recipe_file(from))
                                    && disk.make_dirs(&made_dir)
                                    && disk.link(&path, file)
                                {
                                    used.push(k);
                                }
                                true
                            }
                            Err(why) => {
                                // (the rest is still made: a missing model leaves the actor with its own)
                                warn(&format!("mods: {id}: content: {} is not made: {why}", o.path));
                                again |= why == NOT_WRITTEN
                                    || from.starts_with(GAME_COPY)
                                    || o.path.starts_with("meshes/")
                                    || o.path.starts_with("skins/");
                                continue;
                            }
                        },
                    };
                    if !made {
                        warn(&format!("mods: {id}: its content cannot be made: {} cannot be written", path.display()));
                        return None;
                    }
                    written += 1;
                }
                Some(())
            })();
            pool.stop();
            r
        });
        finished?;
        if any {
            named(used);
        }
        Some((dir, Some(written)))
    }

    /// The outputs of earlier versions, and of mods that are off, but for the newest few: their folders removed, and the made
    /// files nothing that is left uses. A folder served since the game started is never removed: this start's, and an
    /// earlier one a rebuild while the game runs moved off (the game may still read its files). The cache is shared by every
    /// run of the game on the PC (another profile, another version of a mod): a folder goes only with its lock held alone
    /// ([`lock_path`]), so never one another run has chosen, however long ago (on a disk with no locks, none goes; nor
    /// one a run was refused the lock of, [`UNLOCKED_FILE`]). Nor
    /// does one made or served in the last two days: each run stamps the folders it serves ([`USED_FILE`]). How many
    /// folders went.
    pub(super) fn sweep_content(&mut self) -> usize {
        self.content_served.extend(self.rows.iter().filter_map(|r| r.content_out.clone()));
        let disk = self.cfg.disk.as_ref();
        // (what this run serves is stamped as in use now, for the runs that sweep beside it)
        for dir in &self.content_served {
            if disk.kind(dir) == Some(EntryKind::Dir) {
                let _ = disk.write_atomic(&dir.join(USED_FILE), b"");
            }
        }
        let now = now_ticks();
        let stamp = |p: &Path| {
            [USED_FILE, "plan.json"].iter().filter_map(|f| disk.meta(&p.join(f))).map(|(_, at)| at).max().unwrap_or(0)
        };
        let base = self.cfg.cache_dir.join(CONTENT_DIR);
        let is_key = |n: &str| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit());
        let used: BTreeSet<&Path> = self.content_served.iter().map(PathBuf::as_path).collect();
        let mut old: Vec<(u64, PathBuf)> = disk
            .list(&base)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.kind == EntryKind::Dir)
            .filter_map(|e| e.name.filter(|n| is_key(n)).map(|n| base.join(n)))
            .filter(|p| !used.contains(p.as_path()))
            .map(|p| (stamp(&p), p))
            .collect();
        if old.len() <= KEPT {
            return 0;
        }
        old.sort();
        let gone = old.len() - KEPT;
        let mut removed = 0;
        // (one in the making: stamped, its plan not written yet, by a run beside this one; its time not known, or
        //  lately, it is that run's still)
        let making = |p: &Path, at: u64| {
            disk.kind(&p.join("plan.json")).is_none()
                && disk.kind(&p.join(USED_FILE)) == Some(EntryKind::File)
                && (at == 0 || recently(at, now))
        };
        // (its plan first, and nothing else when that cannot go: a folder with a plan is taken as made whole, so one
        //  whose removal stopped part way must have none)
        let unlocked = |p: &Path| disk.kind(&p.join(UNLOCKED_FILE)).is_some();
        let remove = |p: &Path| {
            let plan = p.join("plan.json");
            let no_plan = || {
                let gone = disk.kind(&plan).is_none() || disk.remove_file(&plan);
                // (on the disk before the rest goes: a power cut must not bring the plan back over a part of its files)
                if gone {
                    disk.sync_dir(p);
                }
                gone
            };
            // (looked at again once the plan is gone: a run that got no lock may have chosen the folder just before. One
            //  that chooses it while its files go, in the same moment, is not seen: only a lock could tell)
            no_plan() && !unlocked(p) && remove_tree(disk, p, 0)
        };
        // (one used lately, one in the making, or one that could not be removed whole, stays among those the made files
        //  are kept for. So does one a run uses now, this one or another: the lock is held alone until the folder is gone,
        //  and a start that chooses it meanwhile waits. Its stamp is read again under the lock: a run may have chosen it
        //  since the list was made, and ended)
        for (_, p) in old.drain(..gone).collect::<Vec<_>>() {
            let lock = disk.file_lock(&lock_path(&p), true);
            let at = stamp(&p);
            let free = matches!(lock, Locking::Held(_)) && !unlocked(&p) && !recently(at, now) && !making(&p, at);
            if free && remove(&p) {
                removed += 1;
            } else {
                old.push((at, p));
            }
        }
        // (the made files: those a folder that is left names)
        let left = used.into_iter().map(Path::to_path_buf).chain(old.into_iter().map(|(_, p)| p));
        let mut named: BTreeSet<String> = BTreeSet::new();
        for dir in left {
            let text = disk.read(&dir.join(MADE_FILE), PLAN_MAX).unwrap_or_default();
            named.extend(String::from_utf8_lossy(&text).lines().map(str::to_owned));
        }
        let made = base.join(MADE_DIR);
        for e in disk.list(&made).unwrap_or_default() {
            // (and a link's passing name a run that was stopped left: one being made now fails, and its file is made)
            let gone = |n: &str| n.starts_with(content::plan::LINK_TMP) || (is_key(n) && !named.contains(n));
            if let Some(n) = e.name.filter(|n| e.kind == EntryKind::File && gone(n)) {
                disk.remove_file(&made.join(n));
            }
        }
        if removed > 0 {
            log(&format!(
                "mods: modcache: {removed} prepared versions of content no mod that is on uses now removed (the newest \
                 {KEPT} are kept)"
            ));
        }
        removed
    }

    /// One copied or made output: one of the player's own game files (`game:<RomFS path>`, an alias), a file of the
    /// mod's as it is (`<file>`), as a zstd frame (`zs:<file>`), a PNG or KTX2
    /// made a BNTX texture (`bntx:<bc7|rgba8>-<srgb|unorm>:<file>`), or a WAV or Ogg Vorbis sound made the game's
    /// stream at `rel` (`bwav:<game|none|sample>:<file>`: its channels, and its loop as asked).
    fn make_copy(
        &self,
        root: &Path,
        rel: &str,
        from: &str,
        path: &Path,
        rom: &dyn Rom,
        decoder: Option<&dyn AudioDecode>,
    ) -> Result<(), String> {
        let disk = self.cfg.disk.as_ref();
        let read =
            |file: &str| disk.read_inside(root, file, ASSET_MAX).map_err(|e| format!("{file} cannot be read: {e}"));
        if !path.parent().is_some_and(|p| disk.make_dirs(p)) {
            return Err(NOT_WRITTEN.into());
        }
        if let Some(game) = from.strip_prefix(GAME_COPY) {
            // (an alias: the player's own game file, decoded and written again as it was, a zstd frame for a .zs)
            let data = rom.game(game).ok_or_else(|| match rom.game_size(game) {
                Some(n) => format!("the game's {game} ({n} bytes) cannot be read or decoded"),
                None => format!("the game has no {game} to serve at {rel}"),
            })?;
            return if put(rom, path, &data, content::plan::is_zs(game)) { Ok(()) } else { Err(NOT_WRITTEN.into()) };
        }
        if let Some(file) = from.strip_prefix("zs:") {
            let data = read(file)?;
            return if put(rom, path, &data, true) { Ok(()) } else { Err(NOT_WRITTEN.into()) };
        }
        match content::assets::recipe::Recipe::parse(from) {
            Some(content::assets::recipe::Recipe::Bntx { bc7, srgb, file }) => {
                let bntx = content::assets::recipe::make_bntx(rel, bc7, srgb, file, &read(file)?)?;
                return if put(rom, path, &bntx, true) { Ok(()) } else { Err(NOT_WRITTEN.into()) };
            }
            Some(content::assets::recipe::Recipe::Bwav { how, file }) => {
                // (the game's stream it replaces says the channels and whether it loops)
                let game = game_stream(rel);
                let head = rom.game(game).ok_or_else(|| format!("the game has no {game} for {file} to replace"))?;
                let stream = content::assets::bwav::stream(game, &head)?;
                let pcm = crate::services::audio_mix::decode_whole(&read(file)?, SOUND_MAX, decoder)
                    .map_err(|e| format!("{file}: {e}"))?;
                let bwav =
                    content::assets::bwav::from_sound(&pcm.samples, usize::from(pcm.channels), pcm.rate, stream, how)
                        .map_err(|e| format!("{file}: {e}"))?;
                return if put(rom, path, &bwav, false) { Ok(()) } else { Err(NOT_WRITTEN.into()) };
            }
            _ => {}
        }
        let data = read(from)?;
        if put(rom, path, &data, false) { Ok(()) } else { Err(NOT_WRITTEN.into()) }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use content::byml::{Dict, Document, Node};
    use content::patch::flag_hash;
    use content::plan::{Content, Game, GameFiles, GameModel, GameSchedule, OutputFile};

    use super::GameRom;

    #[test]
    fn the_stages_key_stays_fnv_1a() {
        assert_eq!(super::mix_str(super::mix(super::SEED, b"longshot"), "stage"), 0xe4ad_6f78_de0f_c9cd);
    }

    /// The game's files in memory.
    struct Files(BTreeMap<String, Vec<u8>>);

    impl content::merge::Rom for Files {
        fn game(&self, rel: &str) -> Option<Vec<u8>> {
            self.0.get(rel).cloned()
        }
        fn game_list(&self, _rel: &str) -> Option<Vec<(String, bool)>> {
            None
        }
        fn game_size(&self, rel: &str) -> Option<u64> {
            self.0.get(rel).map(|d| d.len() as u64)
        }
        fn host(&self, _path: &Path, _zs: bool) -> Option<Vec<u8>> {
            None
        }
        fn exists(&self, _path: &Path) -> bool {
            false
        }
        fn write(&self, _path: &Path, _data: &[u8], _zs: bool) -> bool {
            false
        }
    }

    const SOLDIER: &str = "Npc_Hylia_Soldier_Test";
    const SCHEDULE: &str = "Component/AIScheduleParam/Npc_Hylia_Soldier_Test.game__component__AIScheduleParam.bgyml";
    /// The equipment states as the game's schedules name them (mmh3 of "Hold"; of another state, a stand-in).
    const HOLD: u32 = 1_627_154_745;
    const PUT_AWAY: u32 = 7;
    /// A talk turn type, a sleeping posture: stand-ins for the game's U32 hashes, not its values.
    const TURN: u32 = 3_000_000_011;
    const ASLEEP: u32 = 9;

    fn dict(fields: Vec<(&str, Node)>) -> Node {
        let mut d = Dict::new();
        for (k, v) in fields {
            d.insert(k.as_bytes(), v);
        }
        Node::Dict(d)
    }

    fn byml(root: Node) -> Vec<u8> {
        Document { big_endian: false, version: 7, root: Some(root) }.write().unwrap()
    }

    fn action(kind: &str, setting: Vec<(&str, Node)>) -> Node {
        dict(vec![
            ("ActionTimeDivision", Node::UInt(flag_hash(b"Free"))),
            ("ActionType", Node::UInt(flag_hash(kind.as_bytes()))),
            ("Setting", dict(setting)),
            ("StartTime", Node::UInt(6)),
        ])
    }

    /// A soldier's schedule as the game's are made: the default's day starts asleep in bed, then a run along his
    /// rail (holding his spear), then a seat at a place; the story's one schedule is a night asleep, the spear held
    /// too.
    fn soldier_schedule() -> Document {
        let asleep = |equipment: u32| {
            action(
                "Sleep",
                vec![
                    ("CanAwake", Node::Bool(false)),
                    ("EquipmentStateWhenWalk", Node::UInt(equipment)),
                    ("IsSleepInBed", Node::Bool(true)),
                    ("PostureTypeWhenWait", Node::UInt(ASLEEP)),
                ],
            )
        };
        let walk = action(
            "Wander1",
            vec![
                ("EquipmentStateWhenWait", Node::UInt(HOLD)),
                ("EquipmentStateWhenWalk", Node::UInt(HOLD)),
                ("EventTurnTypeWhenWait", Node::UInt(TURN)),
                ("IsTurnToTargetFromVeryClose", Node::Bool(true)),
                ("IsTurnToTerror", Node::Bool(false)),
                ("MovingAS", Node::string("Run")),
                ("WaitBehaviorPostTalkTime", Node::Int(2)),
                ("WaitMovePostTalkTime", Node::Int(3)),
            ],
        );
        let seat = action(
            "Action1",
            vec![
                ("ArrivalAS", Node::string("Sit")),
                ("EquipmentStateWhenWalk", Node::UInt(HOLD)),
                ("IsAlignmentWaitPosition", Node::Bool(true)),
            ],
        );
        let story = dict(vec![
            ("ActionSchedule", Node::Array(vec![asleep(HOLD)])),
            ("ConditionFlag", Node::string("Story_IsNight")),
        ]);
        Document {
            big_endian: false,
            version: 7,
            root: Some(dict(vec![
                ("ConditionalSchedule", Node::Array(vec![story])),
                ("DefaultSchedule", dict(vec![("ActionSchedule", Node::Array(vec![asleep(PUT_AWAY), walk, seat]))])),
            ])),
        }
    }

    /// A game with the soldier: his pack (an ActorParam naming his schedule) and his schedule, a file of the RomFS.
    fn soldier_game() -> Files {
        let param =
            byml(dict(vec![("Components", dict(vec![("AIScheduleRef", Node::string(&format!("?{SCHEDULE}")))]))]));
        let pack =
            content::sarc::build(&[(&format!("Actor/{SOLDIER}.engine__actor__ActorParam.bgyml"), &param)]).unwrap();
        let mut files = BTreeMap::new();
        files.insert(format!("Pack/Actor/{SOLDIER}.pack.zs"), pack);
        files.insert(SCHEDULE.to_owned(), soldier_schedule().write().unwrap());
        Files(files)
    }

    /// The player's game as the stage reads it, its soldier's run taken as there (his animation files are not made
    /// here).
    struct Running<'a>(GameRom<'a>);

    impl GameFiles for Running<'_> {
        fn model_of(&self, name: &str) -> Result<GameModel, String> {
            self.0.model_of(name)
        }
        fn file(&self, path: &str) -> Option<Vec<u8>> {
            self.0.file(path)
        }
        fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
            self.0.schedule_of(actor)
        }
        fn animations_of(&self, _actor: &str) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        fn plays(&self, _animations: &[String], _clips: &[&str]) -> bool {
            true
        }
    }

    /// A mod's copy of the soldier placed in the field with a patrol along its path, `gait` its patrol's own; the
    /// copy's schedule as its pack's patch makes it from the game's.
    fn patrolled(gait: &str) -> Node {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Round", "map": "Field", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let guard = c.declare("actor", format!(r#"{{"id": "Guard", "from": "{SOLDIER}"}}"#).as_bytes()).unwrap();
        let placed = c
            .declare(
                "place",
                format!(
                    r#"{{"id": "Post", "map": "Field", "age": "adult", "layer": "static", "actor": "{guard}",
                        "position": [2, 0, 0]}}"#
                )
                .as_bytes(),
            )
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "{guard}", "placement": "{placed}"{gait}}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        let rom = soldier_game();
        let out = c.outputs(&Game { files: Some(&Running(GameRom(&rom))), ..Game::default() }).unwrap();
        let path = format!("packs/{guard}/AIScheduleRef.json");
        let Some(OutputFile::Bytes(patch)) = out.iter().find(|o| o.path == path).map(|o| &o.file) else {
            panic!("no {path}")
        };
        let patch = content::patch::Patch::parse(patch).unwrap();
        let mut schedule = soldier_schedule();
        let a = content::patch::apply(&mut schedule, &[content::patch::PatchUse { patch: &patch, layer: 1 }]);
        assert!(a.failures.is_empty(), "{:?}", a.failures);
        schedule.root.unwrap()
    }

    /// The Setting of the first action of the default schedule (`None`) or of the story's schedule of that index.
    fn setting(root: &Node, story: Option<usize>) -> Dict {
        let at = match story {
            None => root.get("DefaultSchedule").unwrap(),
            Some(n) => &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[n],
        };
        let actions = at.get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions.len(), 1, "the patrol's one walk in place of the game's day");
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(flag_hash(b"Wander1"))));
        match actions[0].get("Setting") {
            Some(Node::Dict(d)) => d.clone(),
            other => panic!("a Setting dictionary: {other:?}"),
        }
    }

    /// A Setting's keys and values, for a failure's message.
    fn shown(d: &Dict) -> Vec<String> {
        d.iter().map(|(k, v)| format!("{}: {v:?}", String::from_utf8_lossy(k))).collect()
    }

    #[test]
    fn a_patrol_keeps_the_characters_own_settings_of_the_games_walk() {
        let root = patrolled("");
        let walk = setting(&root, None);
        // (the soldier's own: his spear held walking and waiting, how he turns to a talk, after a talk, at a fright;
        // each of the type the game's file has, a U32 kept a U32)
        assert_eq!(
            walk.get("EquipmentStateWhenWalk"),
            Some(&Node::UInt(HOLD)),
            "his spear held as he walks: {:?}",
            shown(&walk)
        );
        assert_eq!(walk.get("EquipmentStateWhenWait"), Some(&Node::UInt(HOLD)));
        assert_eq!(walk.get("EventTurnTypeWhenWait"), Some(&Node::UInt(TURN)));
        assert_eq!(walk.get("WaitBehaviorPostTalkTime"), Some(&Node::Int(2)));
        assert_eq!(walk.get("IsTurnToTerror"), Some(&Node::Bool(false)));
        // (the walk's defaults yield to the game's own values where it has them)
        assert_eq!(walk.get("IsTurnToTargetFromVeryClose"), Some(&Node::Bool(true)));
        assert_eq!(walk.get("WaitMovePostTalkTime"), Some(&Node::Int(3)));
        // (from the game's walk, not the day's first action, his sleep: nothing of a bed, and not put away)
        for key in ["CanAwake", "IsSleepInBed", "PostureTypeWhenWait"] {
            assert_eq!(walk.get(key), None, "{key} is the game's sleep's: {:?}", shown(&walk));
        }
        // (the game's walk runs, the patrol's walks: the gait is the patrol's alone)
        assert_eq!(walk.get("MovingAS"), None, "a walk is the game's own gait: {:?}", shown(&walk));
        // (a place's keys are the game's place's)
        assert_eq!(walk.get("ArrivalAS"), None);
        assert_eq!(walk.get("IsAlignmentWaitPosition"), None);
        // (the story's schedule has no walk of the game's: its first action, a sleep, with only the character's own)
        let night = setting(&root, Some(0));
        assert_eq!(night.get("EquipmentStateWhenWalk"), Some(&Node::UInt(HOLD)), "{:?}", shown(&night));
        for key in ["CanAwake", "IsSleepInBed", "PostureTypeWhenWait"] {
            assert_eq!(night.get(key), None, "{key} is the game's sleep's: {:?}", shown(&night));
        }
        // (and where the game's has none, the walk's own)
        assert_eq!(night.get("IsTurnToTargetFromVeryClose"), Some(&Node::Bool(false)));
        assert_eq!(night.get("WaitMovePostTalkTime"), Some(&Node::Int(0)));
    }

    #[test]
    fn a_patrols_run_is_its_own() {
        let root = patrolled(r#", "gait": "run""#);
        let walk = setting(&root, None);
        assert_eq!(walk.get("MovingAS"), Some(&Node::string("Run")));
        assert_eq!(walk.get("EquipmentStateWhenWalk"), Some(&Node::UInt(HOLD)), "{:?}", shown(&walk));
    }
}
