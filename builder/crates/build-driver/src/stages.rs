//! The stages the driver calls, each behind one seam, so a stage still being written is one change to bring in.
//!
//! - [`GameFiles`]: the read stage: the dump's checks, the exefs, the mods' ExeFS patches, the image, the romfs placed
//!   for the game, the disk ([`crate::read::ReadStage`], over the game-files and image crates).
//! - [`Assets`]: the finish's game-derived files (the texts, the button prompts, the shader list, the pipeline lists,
//!   the window's icon: [`crate::assets::FinishAssets`], over the build-assets crate). Each is optional in the game
//!   (it shows its own without), so a failure is a warning.
//! - [`lift`] and [`compile`]: the lift (`lift::whole::run`) and the compile (`build_compile::run`), each called from
//!   one function, as the [`Lift`] and [`Compile`] the driver is given ([`Stages::real`]; a test gives its own).

use crate::options::GameSource;
use build_core::report::Reporter;
use build_core::{Error, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A game check's answer (`longshot-builder check`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// It is the build Longshot supports.
    pub ok: bool,
    /// main's build id, short.
    pub build: String,
    /// The sentence for the player.
    pub text: String,
}

/// What the read stage found of the game's code.
#[derive(Clone, Debug, Default)]
pub struct GameRead {
    /// main's build id.
    pub build_id: String,
    /// The game's own name, from its .nup (kept in the game folder for the window and the exe's name).
    pub title: Option<String>,
}

/// The mods' ExeFS patches this build takes, in order.
#[derive(Clone, Debug, Default)]
pub struct Patches {
    /// Every classified patch file, in profile order. The image takes those applied by the current plan.
    pub files: Vec<game_files::patches::PatchFile>,
    /// The list the game folder keeps (`exefs_patches.txt`: the game's loader, api::loader::exefs, says which mods wait for a build).
    pub list: String,
    /// How many files apply (code or data); 0: the image is the game's own.
    pub applied: usize,
    /// The switch table the game folder keeps (`exefs_switch.txt`, `game_files::switches`); empty: no switch.
    pub switches: String,
    /// The mods' code module files (`game_files::modules`), each built in or left out.
    pub modules: Vec<game_files::modules::ModuleFile>,
}

/// How the romfs was placed for the game.
#[derive(Clone, Debug, Default)]
pub struct RomfsPlaced {
    /// Its files.
    pub files: usize,
    /// Their bytes.
    pub bytes: u64,
    /// Damaged files replaced by stand-ins (an incomplete dump): their names.
    pub stood_in: Vec<String>,
    /// What the swap does with a `romfs` folder in the game folder.
    pub romfs_dir: RomfsDir,
    /// The builder's own files of the game folder (by name) this build has none of: removed at the swap (a damaged
    /// list, a dump's build's index).
    pub remove: Vec<String>,
}

/// A `romfs` folder in the game folder of a build from a .nup, which the game would read before the .nup's index
/// (host/hos_main.c: a stale dump's folder wins).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RomfsDir {
    /// None there.
    #[default]
    None,
    /// The builder's (a build from a dump linked or copied it in): removed at the swap.
    Remove,
    /// Not the builder's: the player's own, left as it is and said.
    Theirs,
    /// A dump's, made beside it as [`crate::folder::ROMFS_NEW`]: it takes its place at the swap
    /// ([`crate::folder::RomfsSwap`]).
    Replace,
}

/// What the disk under a folder can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disk {
    /// The bytes free for this user.
    pub free: Option<u64>,
    /// On a hard drive (`None`: cannot be told).
    pub spinning: Option<bool>,
}

/// The read stage.
pub trait GameFiles: Sync {
    /// Whether the game is the supported build, from its main module's header alone (nothing unpacked).
    fn check(&self, game: &GameSource) -> Result<Check>;
    /// The disk under `folder` (or the nearest folder above it that exists).
    fn disk(&self, folder: &Path) -> Disk;
    /// The game folder `out` takes new files (made if missing), said in the player's words where it does not: a folder
    /// under Program Files does only for administrators, and the build would otherwise stop minutes later.
    fn check_writable(&self, out: &Path) -> Result<()>;
    /// The game's code modules into `exefs` (made again from nothing), checked: every module one, the supported build.
    /// The game's own name and icon kept in `staging` (the finish's folder, laid out as the game folder).
    fn read_exefs(&self, game: &GameSource, exefs: &Path, staging: &Path, r: &Reporter) -> Result<GameRead>;
    /// The mods' ExeFS patches for this build: `profile`'s code mods' (the Mod API's layer gives them), each file's
    /// kind, those that would stop a hook site (`tables`) refused; and their code modules, of the mods whose modules can
    /// be had together (`hle`, the symbols the host implements: a module that can't be placed takes no other's room).
    fn patches(
        &self,
        exefs: &Path,
        profile: Option<&Path>,
        tables: &Path,
        hle: &BTreeSet<String>,
        r: &Reporter,
    ) -> Result<Patches>;
    /// The image written into `image` (`image.bin`, `image.json`, each only when it changed): the modules laid out,
    /// patched, relocated and bound; `hle`, the symbols the host implements. A mod module that cannot be placed at the
    /// base it would get, or that imports a symbol nothing placed before it exports, is marked left out on `patches`
    /// and the build goes on.
    fn image(
        &self,
        exefs: &Path,
        patches: &mut Patches,
        hle: &BTreeSet<String>,
        image: &Path,
        r: &Reporter,
    ) -> Result<()>;
    /// The romfs placed for the game in game folder `out`: the .nup's index, its note and the damaged files' list
    /// written in `staging` (the finish's folder: they go in at the swap), or an unpacked dump's folder linked into
    /// `out` (26 GB is not staged). What the swap removes is said in the answer. Runs beside the lift: it logs, and
    /// sends no progress.
    fn romfs(&self, game: &GameSource, out: &Path, staging: &Path, r: &Reporter) -> Result<RomfsPlaced>;
}

/// Where the finish's assets go, and what they may use.
#[derive(Clone, Copy, Debug)]
pub struct AssetPlaces<'a> {
    /// The game folder: its romfs folder (a dump's, linked) and, before the first build that stages it, its title.
    pub out: &'a Path,
    /// Where the assets are written (the work folder's `finish/`), laid out as the game folder: the finish puts them
    /// in with the build's other files, all at once, so a build that fails before leaves the old build's whole.
    pub into: &'a Path,
    /// The work folder: the assets' cache (`assets/`).
    pub work: &'a Path,
    /// The tools' root: Kenney's fonts, `assets/`, the seed pipeline list.
    pub root: &'a Path,
    /// Workers a step may run.
    pub jobs: usize,
}

/// The finish's game-derived files. Each writes into the game folder, reading the game's files through the romfs as
/// the game reads them (its index, or its linked folder), and keeps what it made while its inputs stay the same.
pub trait Assets: Sync {
    /// The texts that name the console, reworded for a PC in every language (`out/texts`, served by content::texts).
    fn texts(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
    /// The button prompts of other controllers, the game's icon font redrawn (`out/prompts`, host/prompts.c).
    fn prompts(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
    /// Every shader of the game, for the shader preparation (`out/longshot_shaders.bin`, gpu/vk/vk_shader.cpp).
    fn shader_list(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
    /// The pipeline lists shipped with the tools (`out/cache/longshot_pipelines.bin`,
    /// `out/longshot_pipeline_states_shipped.bin`): hashes and states, no game code.
    fn pipelines(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
    /// The SDL window's icon (`out/longshot.png`): Longshot's compact mark, with a legacy fallback.
    fn window_icon(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
    /// The game's own banner for the launcher's Steam tile (`out/longshot_hero.png`): one pinned frame of the
    /// player's own movie with Longshot's mark drawn on it, made when this PC has a decoder for it.
    fn game_banner(&self, at: &AssetPlaces<'_>, r: &Reporter) -> Result<()>;
}

/// What a lift is asked: the driver's view of `lift::whole::LiftOptions`.
#[derive(Clone, Debug)]
pub struct LiftAsk {
    /// The image's folder.
    pub image: PathBuf,
    /// gen/.
    pub gen_dir: PathBuf,
    /// The tree.
    pub root: PathBuf,
    /// `main.npdm` (the boot constants).
    pub npdm: PathBuf,
    /// What the lift does with the guest profile.
    pub profiling: lift::whole::Profiling,
    /// Workers.
    pub jobs: usize,
    /// The lifts' store.
    pub store: Option<PathBuf>,
    /// The mods' own hook sites the build took ([`crate::modsites`]): placed after the game's, listed in gen/.
    pub mod_sites: Vec<sites::modsites::ModTable>,
    /// The mods' switches (the read stage's `exefs_switch.txt`): the functions their code changes lifted for each state
    /// of them.
    pub switches: lift::whole::switches::Switches,
}

/// What a lift did, as the driver needs it.
#[derive(Clone, Debug, Default)]
pub struct Lifted {
    /// Functions built with their edits (hook sites, entry hooks, text patches).
    pub edited: usize,
    /// The lift's key.
    pub key: String,
    /// Units in all, and lifted now.
    pub units: (usize, usize),
    /// The lift was skipped or taken from the store.
    pub reused: bool,
    /// Where the compile gets the units' texts the lift did not write (none: it wrote them all).
    pub texts: Option<Arc<LiftTexts>>,
}

impl Lifted {
    /// The compile's source of the units' texts.
    pub fn ir_source(&self) -> Option<build_compile::IrSource> {
        self.texts.clone().map(|t| build_compile::IrSource(t as Arc<dyn build_compile::IrText>))
    }

    /// Note the units in gen/ after any compile, in the lifts' store only after a successful one.
    pub fn note_texts(&self, r: &Reporter, built: bool) {
        if let Some(t) = &self.texts {
            t.note(r, built);
        }
    }
}

/// The lift's units' texts, made for the compile ([`lift::whole::Texts`]).
pub struct LiftTexts(pub lift::whole::Texts);

impl LiftTexts {
    /// Report what the lift's options did in the texts made and record the units' content keys.
    pub fn note(&self, r: &Reporter, built: bool) {
        if let Some(note) = self.0.fp_native_note() {
            r.log(note);
        }
        if let Err(e) = self.0.finish(built) {
            r.log(format!("lift: could not record all the unit keys ({e}): a later build may make the texts again"));
        }
    }
}

impl std::fmt::Debug for LiftTexts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiftTexts")
    }
}

impl build_compile::IrText for LiftTexts {
    fn text(&self, name: &str) -> Result<String> {
        self.0.text(name)
    }
}

/// The lift stage.
pub trait Lift: Sync {
    /// The lift of `ask`.
    fn lift(&self, ask: &LiftAsk, r: &Reporter) -> Result<Lifted>;
}

/// The compile stage.
pub trait Compile: Sync {
    /// The compile of `o`.
    fn compile(&self, o: &build_compile::Options, r: &Reporter) -> Result<build_compile::Outcome>;
}

/// The guest profile the tree ships, if it does (assets/profiles/; addresses and counts, no game code).
pub const GUEST_PROFILE: &str = "assets/profiles/guest.profile.xz";

/// What the lift does with the guest profile `g` asks for: the tree's (when it ships one) or a file's counts used (its
/// hottest functions, 95 % of the counted runs and at most 4,000, in hot units), or counters written in.
pub fn profiling(root: &Path, g: &crate::GuestProfile) -> lift::whole::Profiling {
    let used = |path: PathBuf| lift::whole::Profiling::Use { path, share: 0.95, max: 4000 };
    match g {
        crate::GuestProfile::Shipped => {
            Some(root.join(GUEST_PROFILE)).filter(|f| f.is_file()).map_or(lift::whole::Profiling::Off, used)
        }
        crate::GuestProfile::File(f) => used(f.clone()),
        crate::GuestProfile::Generate => lift::whole::Profiling::Generate,
    }
}

/// The lift's options for `ask`, from the environment's switches: the one place both the lift ([`lift`]) and a
/// compile alone ([`lift_texts`], `longshot-builder compile`) take them from, so that both refuse what one refuses.
pub fn lift_options(ask: &LiftAsk) -> Result<lift::whole::LiftOptions> {
    lift_options_from(ask, &crate::env)
}

/// [`lift_options`] with the switches read from `env`.
fn lift_options_from(ask: &LiftAsk, env: &dyn Fn(&str) -> Option<String>) -> Result<lift::whole::LiftOptions> {
    let mut o = lift::whole::LiftOptions::new(&ask.image, &ask.gen_dir);
    o.host = Some(ask.root.join("host"));
    o.tables = Some(ask.root.join("game"));
    o.npdm = Some(ask.npdm.clone());
    o.jobs = ask.jobs.max(1);
    o.store = ask.store.clone();
    o.profiling = ask.profiling.clone();
    o.mod_sites = ask.mod_sites.clone();
    o.switches = ask.switches.clone();
    // (the units' texts, 5.7 GB on the game, are made as the compile needs them and not kept; LONGSHOT_KEEP_IR=1 keeps
    // them in gen/ to read or compare)
    o.keep_text = env("LONGSHOT_KEEP_IR").is_some_and(|v| v == "1");
    // (a development build's write-watch, LONGSHOT_WATCH_STORES=1: every guest store tests the watched range
    // (docs/dev/reference/reverse-engineering.md). Off, the IR and every key as without it)
    o.codegen.watch_stores = env("LONGSHOT_WATCH_STORES").is_some_and(|v| v == "1");
    // (the float fast paths without their check, MXCSR following FPCR.FZ: on unless LONGSHOT_FP_NATIVE is an off word)
    o.fp_native = fp_native_on(env("LONGSHOT_FP_NATIVE").as_deref());
    // (the marks, the slow calls and the sync written smaller, LONGSHOT_SLIM: on unless an off word)
    o.codegen.slim = slim(env("LONGSHOT_SLIM").as_deref())?;
    // (a bad skip list stops the lift first: lift())
    o.hot_split =
        hot_split(env("LONGSHOT_HOT_SPLIT").as_deref(), env("LONGSHOT_HOT_SPLIT_SKIP").as_deref()).ok().flatten();
    Ok(o)
}

/// Whether `LONGSHOT_FP_NATIVE`'s value `v` leaves FPAdd, FPSub, FPMul, FPDiv, FPMulAdd and FPSqrt without their
/// check (`lift::whole::LiftOptions::fp_native`): on unless it is an off word ([`build_core::switch`]: empty, `0`, `off`,
/// `no`, `false`), unset included. Measured on main (3900X, RTX 3080): the game's loop ~10 % shorter at Lake Hylia, the
/// Market level; the Steam Deck spent 12-20 % less CPU a frame with its first form (#2235).
pub fn fp_native_on(v: Option<&str>) -> bool {
    v.is_none_or(|v| build_core::switch(v) != Some(false))
}

/// The parts of the lifted code `LONGSHOT_SLIM`'s value `v` has written smaller ([`lift::whole::Slim`]):
/// [`lift::whole::Slim::ON`] when unset or an on word, none for an off word ([`build_core::switch`]: empty, `0`, `off`,
/// `no`, `false`), else the parts it names (`marks,sync`).
pub fn slim(v: Option<&str>) -> Result<lift::whole::Slim> {
    let Some(v) = v else { return Ok(lift::whole::Slim::ON) };
    match build_core::switch(v) {
        Some(true) => Ok(lift::whole::Slim::ON),
        Some(false) => Ok(lift::whole::Slim::default()),
        None => lift::whole::Slim::parse(v).map_err(|e| Error::format("LONGSHOT_SLIM", e)),
    }
}

/// The hot units made for LLVM's hot-cold splitting (lift::whole::LiftOptions::hot_split) as `LONGSHOT_HOT_SPLIT` (`on`)
/// and `LONGSHOT_HOT_SPLIT_SKIP` (`skip`) say: on by default, off when the switch is `0` (or another off word:
/// build_compile::hotsplit::on, which the compile's half, `-hot-cold-split` for the hot units, reads it with too); the
/// skip list, the entries of functions left out (hex, `f_` or `0x` allowed, separated by commas or spaces). Err: the
/// word of the list that is no entry.
pub fn hot_split(on: Option<&str>, skip: Option<&str>) -> std::result::Result<Option<BTreeSet<u64>>, String> {
    if !build_compile::hotsplit::on(on) {
        return Ok(None);
    }
    let mut out = BTreeSet::new();
    for word in skip.unwrap_or("").split([',', ' ']).map(str::trim).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("f_").or_else(|| word.strip_prefix("0x")).unwrap_or(word);
        out.insert(u64::from_str_radix(hex, 16).map_err(|_| word.to_string())?);
    }
    Ok(Some(out))
}

/// A compile on its own (`longshot-builder compile`) of the lift in `gen_dir`: refused when `LONGSHOT_HOT_SPLIT` and
/// `LONGSHOT_HOT_SPLIT_SKIP` are not what that lift was made with, or the list is bad. Its units' texts on disk
/// (`LONGSHOT_KEEP_IR=1`) are not made again, so without this an off lift would compile with the hot flags (or the
/// other way round), and a setjmp owner the lift did not write noinline could have a region outlined.
pub fn check_hot_split(gen_dir: &Path) -> Result<()> {
    check_hot_split_as(
        gen_dir,
        crate::env("LONGSHOT_HOT_SPLIT").as_deref(),
        crate::env("LONGSHOT_HOT_SPLIT_SKIP").as_deref(),
    )
}

/// [`check_hot_split`] with the switch `on` and the list `skip` as given (unset: None).
pub fn check_hot_split_as(gen_dir: &Path, on: Option<&str>, skip: Option<&str>) -> Result<()> {
    let now = hot_split(on, skip)
        .map_err(|w| Error::format("LONGSHOT_HOT_SPLIT_SKIP", format!("{w:?} is not a function's entry (hex)")))?;
    match lift::whole::hot_split_of(gen_dir) {
        // (no complete lift: a lift that stopped, or failed at the link, deletes its key file and can leave its texts)
        None if now.is_some() => Err(Error::format(
            "LONGSHOT_HOT_SPLIT",
            "gen/ holds no complete lift (no lift.key) to compile with the switch on: lift again",
        )),
        Some(made) if made != now => {
            let say = |s: &Option<BTreeSet<u64>>| match s {
                None => "off".to_string(),
                Some(k) => format!("on, {} functions left out", k.len()),
            };
            Err(Error::format(
                "LONGSHOT_HOT_SPLIT",
                format!("the lift in gen/ was made with it {}, the compile asks {}: lift again", say(&made), say(&now)),
            ))
        }
        _ => Ok(()),
    }
}

/// A compile alone of a lift made before (`compile --only`, mise's build-dev): refused, with the reason, where that lift's
/// runtime header speaks another game module ABI than the tree at `root` (the one compiled: [`tree_module_abi`]), whose
/// host is compiled against the lift's header and reads the tables it lays out; it would otherwise fail in the compile on
/// a name the old header lacks, or build a game that refuses its own module. No lift there: left to the compile's own
/// errors.
pub fn check_module_abi(gen_dir: &Path, root: &Path) -> Result<()> {
    check_module_abi_as(gen_dir, tree_module_abi(root)?)
}

/// A build (lift, then compile): refused beside check_places (before its lock and anything the build makes; the log the
/// command opened before has the refusal) where the tree at `root` speaks another game module ABI
/// ([`tree_module_abi`]) than this builder's lift writes (its own rt/a64.h, [`lift::whole::module_abi_here`]), since the
/// tree's host is compiled against the lift's header and would build a module whose tables it does not keep as the runtime
/// reads them (a tree before the marks' summary would mark pages and not their groups).
pub fn check_tree_module_abi(root: &Path) -> Result<()> {
    check_tree_module_abi_of(root, crate::sources::carried_for(root).as_deref())
}

/// [`check_tree_module_abi`], the program carrying the tree `carried` ([`tree_module_abi_of`]).
fn check_tree_module_abi_of(root: &Path, carried: Option<&Path>) -> Result<()> {
    let (tree, here) = (tree_module_abi_of(root, carried)?, lift::whole::module_abi_here());
    if tree == here {
        return Ok(());
    }
    Err(Error::format(
        "the tree to build",
        format!(
            "{} speaks the game module's ABI {tree} (builder/rt/a64.h A64_MODULE_ABI), this builder's lift writes {here}: \
             build it with its own builder",
            root.display()
        ),
    ))
}

/// The game module's ABI the tree at `root` speaks: its runtime header's (builder/rt/a64.h A64_MODULE_ABI), which its host
/// is written against. A tree without one speaks this builder's own (the lift's, [`lift::whole::module_abi_here`]) only
/// where it is the source pack this builder carries and builds from ([`crate::sources::carried_tree`]): that pack has the
/// host and no builder/ (sources.rs TREE), its runtime being the builder's own. Any other tree without one (an unpacked
/// pack named by `--root` or LONGSHOT_ROOT, maybe an older release's, whose host may be written against an older table)
/// is refused, as its ABI cannot be known. A header there without an ABI the builder can read: refused too.
pub fn tree_module_abi(root: &Path) -> Result<u32> {
    tree_module_abi_of(root, crate::sources::carried_for(root).as_deref())
}

/// [`tree_module_abi`], the program carrying the tree `carried`.
fn tree_module_abi_of(root: &Path, carried: Option<&Path>) -> Result<u32> {
    let h = root.join("builder").join("rt").join("a64.h");
    match header_module_abi(&h, "the tree to build")? {
        Some(abi) => Ok(abi),
        None if carried == Some(root) => Ok(lift::whole::module_abi_here()),
        None => Err(Error::format(
            "the tree to build",
            format!(
                "{} has no builder/rt/a64.h, so the game module's ABI its host is written against is not known (only the \
                 source pack this builder carries is taken as its own): name a checkout of Longshot, or build the pack with \
                 the builder that carries it",
                root.display()
            ),
        )),
    }
}

/// The game module's ABI the runtime header at `path` speaks: None, no such file; refused (`what`, with the path), a file
/// that cannot be read or has no A64_MODULE_ABI the builder can read, as a check would otherwise pass on it.
fn header_module_abi(path: &Path, what: &str) -> Result<Option<u32>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::format(what, format!("{} could not be read: {e}", path.display()))),
    };
    lift::whole::module_abi(&text).map(Some).ok_or_else(|| {
        Error::format(
            what,
            format!(
                "{} has no A64_MODULE_ABI the builder can read (#define A64_MODULE_ABI <n>, the name's one use in its code)",
                path.display()
            ),
        )
    })
}

/// [`check_module_abi`] against the ABI `here`.
pub fn check_module_abi_as(gen_dir: &Path, here: u32) -> Result<()> {
    match header_module_abi(&gen_dir.join("rt").join("a64.h"), "the lift in gen/")? {
        // (units there without the header: a lift or a restore that stopped, which writes the header after the units)
        None if gen_dir.join(lift::whole::UNITS_FILE).exists() => Err(Error::format(
            "the lift in gen/",
            "it has its units but no gen/rt/a64.h, which a lift writes after them (one stopped before the end): lift again"
                .to_string(),
        )),
        Some(made) if made != here => Err(Error::format(
            "the lift in gen/",
            format!(
                "it was made for the game module's ABI {made} (gen/rt/a64.h A64_MODULE_ABI), this tree's runtime speaks {here}: \
                 lift again"
            ),
        )),
        _ => Ok(()),
    }
}

/// The texts of the lift `ask` asks for, made when the compile needs one (`session`: the lift's, when it ran now).
pub fn lift_texts(ask: &LiftAsk, session: Option<Arc<lift::whole::Session>>) -> Result<Option<Arc<LiftTexts>>> {
    let o = lift_options(ask)?;
    Ok((!o.keeps_text()).then(|| Arc::new(LiftTexts(lift::whole::Texts::new(o, session)))))
}

/// The lift (`lift::whole::run`): the one place the driver calls it.
pub fn lift(ask: &LiftAsk, r: &Reporter) -> Result<Lifted> {
    match hot_split(crate::env("LONGSHOT_HOT_SPLIT").as_deref(), crate::env("LONGSHOT_HOT_SPLIT_SKIP").as_deref()) {
        Err(word) => {
            return Err(Error::format("LONGSHOT_HOT_SPLIT_SKIP", format!("{word:?} is not a function's entry (hex)")));
        }
        Ok(Some(skip)) => r.log(format!(
            "LONGSHOT_HOT_SPLIT: the hot units are made for LLVM's hot-cold splitting ({} functions left out by \
             LONGSHOT_HOT_SPLIT_SKIP, and those the edits change)",
            skip.len()
        )),
        Ok(None) => {}
    }
    let (out, session) = lift::whole::run_with(&lift_options(ask)?, r)?;
    let reused = !matches!(out.how, lift::whole::How::Lifted);
    Ok(Lifted {
        units: (out.units.len(), out.units_lifted),
        key: out.key,
        reused,
        edited: out.edited,
        texts: lift_texts(ask, session)?,
    })
}

/// The compile (`build_compile::run`): the one place the driver calls it.
pub fn compile(o: &build_compile::Options, r: &Reporter) -> Result<build_compile::Outcome> {
    build_compile::run(o, r)
}

/// The builder's lift ([`lift`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct LiftStage;
impl Lift for LiftStage {
    fn lift(&self, ask: &LiftAsk, r: &Reporter) -> Result<Lifted> {
        lift(ask, r)
    }
}

/// The builder's compile ([`compile`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct CompileStage;
impl Compile for CompileStage {
    fn compile(&self, o: &build_compile::Options, r: &Reporter) -> Result<build_compile::Outcome> {
        compile(o, r)
    }
}

/// The stages a build runs.
pub struct Stages<'a> {
    /// The read stage.
    pub game: &'a dyn GameFiles,
    /// The lift.
    pub lift: &'a dyn Lift,
    /// The compile.
    pub compile: &'a dyn Compile,
    /// The finish's assets.
    pub assets: &'a dyn Assets,
}

impl Stages<'static> {
    /// The builder's own stages.
    pub fn real() -> Stages<'static> {
        Stages {
            game: &crate::read::ReadStage,
            lift: &LiftStage,
            compile: &CompileStage,
            assets: &crate::assets::FinishAssets,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LiftAsk, fp_native_on, lift_options_from, slim};

    /// Rust code without its `//` and `/* */` comments (block comments nest, as Rust's do), each string left as `""` (a
    /// `"..."` with its escapes, a raw `r#"..."#` with any number of `#`, either with a `b` before it) and each character
    /// literal as `'_'` (a lifetime's `'` kept).
    fn code_of(src: &str) -> String {
        let (b, mut out, mut i) = (src.as_bytes(), Vec::new(), 0);
        let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        while i < b.len() {
            // (a raw string: r, then #s, then a quote, the r not part of a name (a b or c before it is the string's))
            let raw_at = if b[i] == b'r'
                && (i == 0 || !ident(b[i - 1]) || (matches!(b[i - 1], b'b' | b'c') && (i < 2 || !ident(b[i - 2]))))
            {
                let hashes = b[i + 1..].iter().take_while(|&&c| c == b'#').count();
                (b.get(i + 1 + hashes) == Some(&b'"')).then_some(hashes)
            } else {
                None
            };
            if let Some(hashes) = raw_at {
                let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
                let body = i + 2 + hashes;
                i = b[body..]
                    .windows(close.len())
                    .position(|w| w == close.as_slice())
                    .map_or(b.len(), |e| body + e + close.len());
                out.extend_from_slice(b"\"\"");
            } else if b[i] == b'\'' {
                // (a character literal: an escape, or one character, then its closing quote; else a lifetime's quote)
                let len = if b.get(i + 1) == Some(&b'\\') {
                    // (the escaped character, then the closing quote: '\'' too)
                    b.get(i + 3..).and_then(|r| r.iter().position(|&c| c == b'\'')).map(|e| e + 4)
                } else {
                    src[i + 1..]
                        .chars()
                        .next()
                        .map(char::len_utf8)
                        .filter(|&n| b.get(i + 1 + n) == Some(&b'\''))
                        .map(|n| n + 2)
                };
                match len {
                    Some(n) => {
                        out.extend_from_slice(b"'_'");
                        i += n;
                    }
                    None => {
                        out.push(b'\'');
                        i += 1;
                    }
                }
            } else if b[i] == b'"' {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                out.extend_from_slice(b"\"\""); // (its text out: code quoted in a message is not code)
            } else if b[i..].starts_with(b"//") {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            } else if b[i..].starts_with(b"/*") {
                let mut depth = 0;
                while i < b.len() {
                    if b[i..].starts_with(b"/*") {
                        depth += 1;
                        i += 2;
                    } else if b[i..].starts_with(b"*/") {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                out.push(b' ');
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// The function that `head` begins, found in `src` read as code (code_of: a comment or a string naming it is not it),
    /// its spaces out (a call wrapped over lines, as rustfmt does, without the comma before its `)`), to its body's closing
    /// brace.
    fn fn_code(src: &str, head: &str) -> String {
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        let code = squash(&code_of(src)).replace(",)", ")");
        let head = squash(head);
        assert_eq!(code.matches(&head).count(), 1, "{head} not once in the code");
        let f = &code[code.find(&head).unwrap()..];
        let open = f.find('{').expect("a body");
        f[..block_end(f, open)].to_string()
    }

    #[test]
    fn code_of_reads_rust_as_code() {
        // (comments out, nested ones too; strings' text out, raw ones too; character literals as '_', an escaped quote
        // too; a lifetime kept)
        for (src, code) in [
            ("a /* b /* c */ d */ e // f\ng", "a   e \ng"),
            (r#"x("y{"); z"#, r#"x(""); z"#),
            (r###"x(r#"y "{" z"#); w"###, r#"x(""); w"#),
            (r"let q = '\''; let b = '{'; f(q)", "let q = '_'; let b = '_'; f(q)"),
            ("fn f<'a>(s: &'a str) {}", "fn f<'a>(s: &'a str) {}"),
            (r###"let m = cr#"x "}" y"#; let n = br"}"; z"###, r#"let m = c""; let n = b""; z"#),
        ] {
            assert_eq!(code_of(src), code, "{src:?}");
        }
    }

    /// In `f` (code, its spaces out), the assignments to `lhs`: `lhs=`, not `lhs==`, and `lhs` not the end of a longer
    /// name or path.
    fn assignments(f: &str, lhs: &str) -> usize {
        let before = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
        let set = format!("{lhs}=");
        f.match_indices(&set)
            .filter(|&(at, _)| {
                !f[..at].chars().next_back().is_some_and(before) && !f[at + set.len()..].starts_with('=')
            })
            .count()
    }

    #[test]
    fn fn_code_and_assignments_read_the_code() {
        // (a doc comment and a string naming the function are not it, nor a brace in a comment or a string its end)
        let src = "/// `pub fn g() { x }`\nfn h() { let s = \"pub fn g() {\"; }\npub fn g(a: u8) {\n    // }\n    \
                   let b = \"}\";\n    c.mode = 1;\n}\n";
        assert_eq!(fn_code(src, "pub fn g("), "pubfng(a:u8){letb=\"\";c.mode=1;}");
        // (an assignment counted; a comparison, another value's field, a longer path, not)
        assert_eq!(assignments("c.mode=m;letg=c.mode==h;ifc.mode==g{}probe_c.mode=d;x.c.mode=e;", "c.mode"), 1);
    }

    /// In `code`, the index just past the `}` that closes the `{` at `open`, braces in strings skipped.
    fn block_end(code: &str, open: usize) -> usize {
        let (b, mut depth, mut i, mut in_str) = (code.as_bytes(), 0i32, open, false);
        while i < b.len() {
            match (in_str, b[i]) {
                (true, b'\\') => i += 1,
                (_, b'"') => in_str = !in_str,
                (false, b'{') => depth += 1,
                (false, b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        panic!("no end to the block at {open}: {code}")
    }

    /// `code` (as code_of gives it, its spaces out) has `call` once, as a statement of the block opened at `open` itself:
    /// at its start or after another statement, with every block between them closed (not under a condition of its own),
    /// and not inside a string.
    /// Returns where it is.
    fn statement_of(code: &str, open: usize, call: &str) -> usize {
        let at = code.find(call).unwrap_or_else(|| panic!("no {call} in {code}"));
        assert_eq!(code.matches(call).count(), 1, "{call} once: {code}");
        assert!(open < at && at < block_end(code, open), "{call} not in the block: {code}");
        let (b, mut depth, mut in_str) = (code.as_bytes(), 0i32, false);
        let mut i = open + 1;
        while i < at {
            match (in_str, b[i]) {
                (true, b'\\') => i += 1,
                (_, b'"') => in_str = !in_str,
                (false, b'{') => depth += 1,
                (false, b'}') => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        assert!(!in_str, "{call} inside a string, not code: {code}");
        assert!(depth == 0 && matches!(b[at - 1], b';' | b'{' | b'}'), "{call} under a condition of its own: {code}");
        at
    }

    #[test]
    fn a_build_checks_the_tree_s_module_abi_before_its_work_folder() {
        // (build.rs build_locked, build's work, read as code, its comments, strings' text and spaces out: the check a statement of the function
        // itself, right after check_places, before the work folder is made, locked or written)
        let src = include_str!("build.rs");
        let f = fn_code(src, "fn build_locked(");
        let open = f.find('{').unwrap();
        let check = statement_of(&f, open, "stages::check_tree_module_abi(&p.root)?;");
        let places = "folder::check_places(&p.out,&p.work.dir,&apart,&o.game)?;";
        assert!(f[..check].ends_with(places), "the tree's ABI not checked right after check_places: {f}");
        for made in ["std::fs::create_dir_all(&p.work.dir)", "WorkLock::take(", "GameLock::take(", "write_if_changed("]
        {
            let at = f.find(made).unwrap_or_else(|| panic!("build no longer has {made}: {f}"));
            assert!(check < at, "{made} before the tree's ABI is checked: {f}");
        }
    }

    #[test]
    fn a_build_refuses_a_tree_of_another_module_abi() {
        // (a tree of the older table, ABI 2, refused, naming both; one without a runtime header (a host and no header, as
        // the source pack a player's builder carries: sources.rs TREE) built where it is the tree the builder carries and
        // refused where it is not (an unpacked pack named by --root); one of this ABI, built)
        let root = std::env::temp_dir().join(format!("build-driver-build-abi-{}", std::process::id()));
        let rt = root.join("builder").join("rt");
        std::fs::create_dir_all(&rt).unwrap();
        std::fs::create_dir_all(root.join("host")).unwrap();
        let here = lift::whole::module_abi_here();
        let none = super::check_tree_module_abi_of(&root, Some(&root));
        let named = super::check_tree_module_abi_of(&root, None);
        let other = super::check_tree_module_abi_of(&root, Some(&root.join("carried")));
        std::fs::write(rt.join("a64.h"), format!("#define A64_MODULE_ABI {}\n", here - 1)).unwrap();
        let older = super::check_tree_module_abi(&root);
        std::fs::write(rt.join("a64.h"), format!("#define A64_MODULE_ABI {here}\n")).unwrap();
        let same = super::check_tree_module_abi(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(none.is_ok() && same.is_ok(), "{none:?} {same:?}");
        for (refused, what) in [(named, "no tree carried"), (other, "another tree carried")] {
            let e = refused.unwrap_err().to_string();
            assert!(e.contains("has no builder/rt/a64.h") && e.contains("not known"), "a headerless tree, {what}: {e}");
        }
        let e = older.unwrap_err().to_string();
        assert!(e.contains(&format!("ABI {}", here - 1)) && e.contains(&format!("writes {here}")), "{e}");
    }

    #[test]
    fn a_header_s_module_abi_is_read_in_any_spelling_and_one_not_read_is_refused() {
        // (the preprocessor's spellings of the line, each read; a header with no such line, in the tree or in gen/, refused
        // with its path, not taken as this builder's ABI or as no lift)
        for (h, n) in [
            ("#define A64_MODULE_ABI 2\n", Some(2)),
            ("  #  define\tA64_MODULE_ABI\t3   /* (the summary) */\n", Some(3)),
            ("# define A64_MODULE_ABI 2\n", Some(2)),
            ("#define A64_MODULE_ABIX 2\n#define A64_MODULE_ABI_OLD 4\n", None),
            ("#definedA64_MODULE_ABI 2\n", None),
            ("// #define A64_MODULE_ABI 2 is not a definition\n", None),
            ("#define A64_MODULE_ABI 3 - 1\n", None),
            ("#define A64_MODULE_ABI 3 /* (then) */ - 1\n", None),
            ("#define A64_MODULE_ABI (3)\n", None),
            ("#define A64_MODULE_ABI 3u\n", None),
            ("#define A64_MODULE_ABI 3 - 1\n#define A64_MODULE_ABI 3\n", None),
            ("#define A64_MODULE_ABI 2\n#define A64_MODULE_ABI 2\n", None),
            ("/*\n#define A64_MODULE_ABI 3\n*/\n#define A64_MODULE_ABI 2\n", Some(2)),
            ("#define A64_MODULE_ABI 3 /* (the marks'\n   summary) */\n", Some(3)),
            ("#define A64_MODULE_ABI \\\n3\n", Some(3)),
            ("static const char* s = \"/*\";\n#define A64_MODULE_ABI 3\n", Some(3)),
            ("#define A64_MODULE_ABI 3\n// (a note) \\\\\r\n\n#define A64_MODULE_ABI 2\n", None),
            ("// (a note) \\\\\r\n\n#define A64_MODULE_ABI 2\n", Some(2)),
            ("%:define A64_MODULE_ABI 2\n", Some(2)),
            ("#if 0\n#define A64_MODULE_ABI 3\n#endif\n%:define A64_MODULE_ABI 2\n", None),
            ("#define A64_MODULE_ABI\n#define A64_MODULE_ABI 3\n", None),
            ("#define A64_MODULE_ABI(x) 2\n#define A64_MODULE_ABI 3\n", None),
            ("#define\x0bA64_MODULE_ABI\x0c3\r\n", Some(3)),
            ("#define A64_MODULE_ABI 3 /* (a) */ /* (b) */ // (the summary)\n", Some(3)),
            ("#define \\ \nA64_MODULE_ABI 2\n", Some(2)),
            ("#if 0\n#define A64_MODULE_ABI 3\n#endif\n#define \\\t\nA64_MODULE_ABI 2\n", None),
            ("\u{feff}#define A64_MODULE_ABI 2\n", Some(2)),
            ("\u{feff}#define A64_MODULE_ABI 2\n#if 0\n#define A64_MODULE_ABI 3\n#endif\n", None),
            ("#define A64_MODULE_ABI 010\n", None),
            ("#define A64_MODULE_ABI 0\n", None),
            ("#define A64_MODULE_ABI 3\n#if A64_MODULE_ABI != 3\n#error\n#endif\n", None),
            ("#define A64_MODULE_ABI 3\n#undef A64_MODULE_ABI\n", None),
            ("#define A64_MODULE_ABI_OLD 2\n#define A64_MODULE_ABI 3\n", Some(3)),
            ("#define A64_MODULE_ABI 3\n// note\r#undef A64_MODULE_ABI\r#define A64_MODULE_ABI 2\n", None),
            ("// note\r#define A64_MODULE_ABI 2\r", Some(2)),
            ("#define \\\n\rA64_MODULE_ABI 2\n\r", Some(2)),
            ("#define \\\r\nA64_MODULE_ABI 2\r\n", Some(2)),
            ("// a \\\r\n\r#define A64_MODULE_ABI 2\n", Some(2)),
            (
                "#define A64_MODULE_ABI 3\n// a \\\r\n\r#undef A64_MODULE_ABI\n// b \\\r\n\r#define A64_MODULE_ABI 2\n",
                None,
            ),
            (
                "/* ls_game_module(A64_MODULE_ABI) */\n#define A64_MODULE_ABI 3   /* (A64_MODULE_ABI, the table's) */\n",
                Some(3),
            ),
        ] {
            assert_eq!(lift::whole::module_abi(h), n, "{h:?}");
        }
        let d = std::env::temp_dir().join(format!("build-driver-abi-unread-{}", std::process::id()));
        let (root, gen_dir) = (d.join("tree"), d.join("gen"));
        std::fs::create_dir_all(root.join("builder").join("rt")).unwrap();
        std::fs::create_dir_all(gen_dir.join("rt")).unwrap();
        std::fs::write(root.join("builder").join("rt").join("a64.h"), "#pragma once\n").unwrap();
        std::fs::write(gen_dir.join("rt").join("a64.h"), "#pragma once\n").unwrap();
        let tree = super::check_tree_module_abi(&root);
        let lift = super::check_module_abi_as(&gen_dir, lift::whole::module_abi_here());
        let _ = std::fs::remove_dir_all(&d);
        let (tree, lift) = (tree.unwrap_err().to_string(), lift.unwrap_err().to_string());
        assert!(tree.contains("has no A64_MODULE_ABI") && tree.contains("a64.h"), "{tree}");
        assert!(lift.contains("has no A64_MODULE_ABI") && lift.contains("a64.h"), "{lift}");
    }

    #[test]
    fn a_compile_alone_checks_its_lift_s_module_abi_before_it_compiles() {
        // (build.rs compile_only, read as code, its comments, strings' text and spaces out: the check inside the block for
        // the game's compiles itself, beside the hot split's, that block a statement of the function itself, before the
        // compile; commented out, past the block (which would refuse a renderer alone an older lift it never reads), or
        // either under a condition of its own, fails)
        let src = include_str!("build.rs");
        let f = fn_code(src, "pub fn compile_only(");
        let at = |s: &str| f.find(s).unwrap_or_else(|| panic!("compile_only no longer has {s}: {f}"));
        let gate_head = "ifmatches!(c.mode,build_compile::Mode::Game|build_compile::Mode::GameOnly){";
        // (the game's block a statement of compile_only itself: not under a condition of its own, a mode given say; the
        // mode it reads set once, before it, from the one asked, the game's by default)
        let gate = statement_of(&f, f.find('{').unwrap(), gate_head);
        let mode = statement_of(&f, f.find('{').unwrap(), "c.mode=mode.unwrap_or(build_compile::Mode::Game);");
        assert!(mode < gate && assignments(&f, "c.mode") == 1, "the mode not set once before the game's block: {f}");
        let gate_end = block_end(&f, gate + gate_head.len() - 1);
        let check = statement_of(&f, gate + gate_head.len() - 1, "stages::check_module_abi(&p.work.gen_dir,&p.root)?;");
        let compile = at("st.compile.compile(&c,r)");
        assert!(
            gate < check && check < gate_end && gate_end <= compile,
            "the module ABI's check is not inside the game's compiles' block, before the compile: {f}"
        );
    }

    #[test]
    fn a_compile_alone_refuses_a_lift_of_another_module_abi() {
        // (a work folder lifted on a tree of the older table, ABI 2, then compiled alone by this tree's host: refused,
        // naming both ABIs; the same ABI, or no lift there, passes)
        let gen_dir = std::env::temp_dir().join(format!("build-driver-module-abi-{}", std::process::id()));
        let rt = gen_dir.join("rt");
        std::fs::create_dir_all(&rt).unwrap();
        let here = lift::whole::module_abi_here();
        assert!(super::check_module_abi_as(&gen_dir, here).is_ok(), "no lift: left to the compile");
        // (units and no header: a lift or restore that stopped: refused, lift again)
        std::fs::write(gen_dir.join(lift::whole::UNITS_FILE), "").unwrap();
        let stopped = super::check_module_abi_as(&gen_dir, here).unwrap_err().to_string();
        assert!(stopped.contains("no gen/rt/a64.h") && stopped.contains("lift again"), "{stopped}");
        std::fs::write(
            rt.join("a64.h"),
            format!("/* ... */\n#define A64_MODULE_ABI {}   /* (the older table) */\n", here - 1),
        )
        .unwrap();
        let e = super::check_module_abi_as(&gen_dir, here).unwrap_err().to_string();
        assert!(
            e.contains(&format!("ABI {}", here - 1))
                && e.contains(&format!("speaks {here}"))
                && e.contains("lift again"),
            "{e}"
        );
        std::fs::write(rt.join("a64.h"), format!("#define A64_MODULE_ABI {here}\n")).unwrap();
        let same = super::check_module_abi_as(&gen_dir, here);
        let _ = std::fs::remove_dir_all(&gen_dir);
        assert!(same.is_ok(), "the same ABI: compiled");
    }

    #[test]
    fn a_compile_alone_checks_the_lift_against_the_tree_it_compiles() {
        // (`--root` another checkout, of the older table: its lift of the same ABI passes, as its host is written against
        // it, and one of this builder's ABI is refused; a tree without a runtime header: this builder's own where it is the
        // tree the builder carries, else refused)
        let d = std::env::temp_dir().join(format!("build-driver-tree-abi-{}", std::process::id()));
        let (root, gen_dir) = (d.join("tree"), d.join("work").join("gen"));
        std::fs::create_dir_all(root.join("builder").join("rt")).unwrap();
        std::fs::create_dir_all(gen_dir.join("rt")).unwrap();
        let here = lift::whole::module_abi_here();
        let older = format!("#define A64_MODULE_ABI {}\n", here - 1);
        assert_eq!(
            super::tree_module_abi_of(&root, Some(&root)).unwrap(),
            here,
            "no header, the carried tree: the builder's"
        );
        let e = super::tree_module_abi_of(&root, None).unwrap_err().to_string();
        assert!(
            e.contains("has no builder/rt/a64.h") && e.contains("not known"),
            "no header, a tree named: refused, {e}"
        );
        assert!(super::tree_module_abi_of(&root, Some(&d.join("carried"))).is_err(), "no header, not the carried tree");
        std::fs::write(root.join("builder").join("rt").join("a64.h"), &older).unwrap();
        assert_eq!(
            super::tree_module_abi_of(&root, Some(&root)).unwrap(),
            here - 1,
            "the tree's header, carried or not"
        );
        assert_eq!(super::tree_module_abi(&root).unwrap(), here - 1, "the tree's own header");
        std::fs::write(gen_dir.join("rt").join("a64.h"), &older).unwrap();
        let same = super::check_module_abi(&gen_dir, &root);
        std::fs::write(gen_dir.join("rt").join("a64.h"), format!("#define A64_MODULE_ABI {here}\n")).unwrap();
        let other = super::check_module_abi(&gen_dir, &root);
        let _ = std::fs::remove_dir_all(&d);
        assert!(same.is_ok(), "the older tree's own lift: compiled, {same:?}");
        let e = other.unwrap_err().to_string();
        assert!(e.contains(&format!("ABI {here}")) && e.contains(&format!("speaks {}", here - 1)), "{e}");
    }

    #[test]
    fn the_float_fast_paths_go_without_their_check_unless_the_switch_is_an_off_word() {
        assert!(fp_native_on(None), "on by default");
        for on in ["1", "on", "yes", "true", " ON ", "2"] {
            assert!(fp_native_on(Some(on)), "{on:?}");
        }
        for off in ["0", "", "off", "no", "false", " Off "] {
            assert!(!fp_native_on(Some(off)), "{off:?}");
        }
        let ask = LiftAsk {
            image: "image".into(),
            gen_dir: "gen".into(),
            root: "root".into(),
            npdm: "main.npdm".into(),
            profiling: lift::whole::Profiling::Off,
            jobs: 1,
            store: None,
            mod_sites: Vec::new(),
            switches: lift::whole::switches::Switches::default(),
        };
        let unset = lift_options_from(&ask, &|_: &str| None).unwrap();
        assert!(unset.fp_native, "a build with no switch set");
        assert!(!unset.codegen.watch_stores, "the write-watch is off unless asked for");
        let watch = |name: &str| (name == "LONGSHOT_WATCH_STORES").then(|| "1".to_string());
        assert!(lift_options_from(&ask, &watch).unwrap().codegen.watch_stores, "LONGSHOT_WATCH_STORES=1: on");
        let off = |name: &str| (name == "LONGSHOT_FP_NATIVE").then(|| "0".to_string());
        assert!(!lift_options_from(&ask, &off).unwrap().fp_native);
    }

    #[test]
    fn the_smaller_code_is_on_unless_the_switch_turns_it_off_whole_or_by_part() {
        for off in ["0", "", "off", "no", "false"] {
            assert_eq!(slim(Some(off)).unwrap(), lift::whole::Slim::default(), "{off:?}");
        }
        for on in [None, Some("1"), Some("on"), Some("yes"), Some("true"), Some(" ON ")] {
            assert_eq!(slim(on).unwrap(), lift::whole::Slim::ON, "{on:?}");
        }
        let marks = lift::whole::Slim { marks: true, ..lift::whole::Slim::default() };
        assert_eq!(slim(Some("marks")).unwrap(), marks);
        assert_eq!(
            slim(Some(
                "marks,mark_widths,slow,sync,summaries,loop_polls,cold_sites,sparse_registers,table_indices,compact_hot"
            ))
            .unwrap(),
            lift::whole::Slim::ON
        );
        assert_eq!(
            slim(Some("marks,slow,sync,summaries")).unwrap(),
            lift::whole::Slim {
                mark_widths: false,
                loop_polls: false,
                cold_sites: false,
                sparse_registers: false,
                table_indices: false,
                compact_hot: false,
                ..lift::whole::Slim::ON
            }
        );
        let e = slim(Some("marks,snyc")).unwrap_err().to_string();
        assert!(e.contains("\"snyc\""), "{e}");
    }
}
