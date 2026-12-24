//! The files the content stage makes of a mod's declarations ([`Content::outputs`]), byte for byte the C's
//! (`mod_content_outputs` and its writers in `host/mod_content.c`): the fake game and the vectors expect them so.

use std::f64::consts::PI;

use super::curve;
use super::declare::{
    Action, RANGE_KEYS, State, TABLES, anim_file, anim_from, anim_game, anim_last, holds_hands, icon_file,
    model_texture_file, names_a_word, own_actor, own_place, path_closed, path_files, path_knots, path_stops,
    place_file, range_of, ref_stem, routine_actions, routine_door, routine_spot, routine_states, schedule_file,
    skin_file, skin_format, texture_name_of,
};
use super::raw::Src;
use super::{Content, Decl, Kind, WAIT_FRAMES, anchor_hash, count, path_hash, path_point_hash, place_hash, str_field};
use crate::byml::{Document, Node};
use crate::json::{self, Escapes, Json, fmt_g};

/// What the outputs read of the player's game: the files their patches target, as this game has them, and a reader
/// of its files.
#[derive(Clone, Copy, Default)]
pub struct Game<'a> {
    /// The text archives ("Mals/USen.Product.110.sarc.zs"), in the order the texts patches are made.
    pub mals: &'a [&'a str],
    /// The actor tables' paths (`None`: the game has none, and no rows patch is made for it).
    pub actor_info: Option<&'a str>,
    /// See `actor_info`.
    pub game_actor_info: Option<&'a str>,
    /// See `actor_info`.
    pub pouch_actor_info: Option<&'a str>,
    /// The flag list ("GameData/GameDataList.Product.110.byml.zs"); `None`: no flags patch is made.
    pub game_data_list: Option<&'a str>,
    /// The pause menu's table ("UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml"); `None` none.
    pub pouch_table: Option<&'a str>,
    /// The sound links ("SLink2/slink2.Product.111.bslnk.zs") and the sound lists
    /// ("Sound/ResourceListPack/BarslistPack.Product.111.byml.zs"); `None`: a changed actor's `sounds` is the outputs'
    /// error.
    pub sound_links: Option<&'a str>,
    /// See `sound_links`.
    pub sound_lists: Option<&'a str>,
    /// The player's game files, `None` when there is no game to read: a modelOf declared is then the outputs' error,
    /// and so are an item's slot and a patrol.
    pub files: Option<&'a dyn GameFiles>,
}

/// The player's game, as the outputs read it.
pub trait GameFiles {
    /// A game model by the name content.modelOf was given (an actor's: its ModelInfo component's ModelProjectName and
    /// FmdbName; a model's: `"<project>.<fmdb>"`, or `"<project>"` for `<project>.<project>`), read from the player's
    /// copy; or why not (no such actor or model, an actor with no model).
    fn model_of(&self, name: &str) -> Result<GameModel, String>;
    /// A game file, decompressed, by its RomFS path; `None` when the game has none.
    fn file(&self, path: &str) -> Option<Vec<u8>>;
    /// Whether [`GameFiles::file`] reads a game's files. A stand-in without the game (the test vectors', `mod test`'s
    /// fake game) has none: a routine's placement is then taken as given, where the player's game checks it against
    /// the map's file and stops the content when the map is not there.
    fn reads_files(&self) -> bool {
        true
    }
    /// The schedule of one of the game's actors (its AISchedule component's file, found through its ActorParam's
    /// parents) as the player's copy has it; or why not (no such actor, an actor with no schedule).
    fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String>;
    /// Whether the game has a file ([`GameFiles::file`], without reading it where that can be told).
    fn has(&self, path: &str) -> bool {
        self.file(path).is_some()
    }
    /// The animation files of one of the game's actors, by name (its Animation component's `AnimationResources`, each
    /// `Model/<name>.anim.bfres.zs`), in its order; or why not (no such actor, or one with no Animation component: it has
    /// no list to add to). A component with no list has none.
    fn animations_of(&self, actor: &str) -> Result<Vec<String>, String>;
    /// The retargeted ones of one of the game's actors' animation files (`IsRetarget` in its entry of the Animation
    /// component's `AnimationResources`): each file's name and the `RetargetModel` its entry names ("" when none).
    fn retargets(&self, _actor: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Whether one of these animation files of the game has a clip of one of these names.
    fn plays(&self, animations: &[String], clips: &[&str]) -> bool;
    /// The sound set of one of the game's actors (its SLink component's `UserName`), or why not (no such actor, one
    /// with no sound set). A stand-in without the game takes the actor's name for it.
    fn sound_set(&self, actor: &str) -> Result<String, String> {
        Ok(actor.to_owned())
    }
}

/// The path of a game animation file, by its name.
#[must_use]
pub fn animation_path(name: &str) -> String {
    format!("Model/{name}.anim.bfres.zs")
}

/// The clip a run plays: every one of the game's actors whose schedule asks for `MovingAS: "Run"` has one of these in
/// its animation files (its people `Def_Move_Run`, its animals `Move_Run`), and most of its people have neither.
pub const RUN_CLIPS: [&str; 2] = ["Def_Move_Run", "Move_Run"];

/// The clip a walk plays (people's and animals'): of the game's 75 actors whose schedules walk a rail or go home, one, a
/// poe that floats along, has neither. A copy given a path without one was seen to stay where it was placed.
pub const WALK_CLIPS: [&str; 2] = ["Def_Move_Walk", "Move_Walk"];

/// The clip a character stands with where nothing gives it an animation (people's and animals'): 18 of the game's 342
/// actors with a schedule have neither, their schedules and talks giving them one wherever they are.
pub const WAIT_CLIPS: [&str; 2] = ["Def_Wait", "Wait"];

/// A game actor's schedule: its file, and what of a schedule the file has (a patch sets what is there and adds what
/// is not).
#[derive(Debug, Clone, PartialEq)]
pub struct GameSchedule {
    /// The file a patch targets: its RomFS path, or its path inside the actors' packs.
    pub file: String,
    /// Its `ConditionalSchedule`: the schedules the story's flags turn on, in the file's order, each by whether it
    /// has an `ActionSchedule`. Each has its own `EventEntry` too: what the character says in that state.
    pub conditional: Vec<bool>,
    /// It has a `ConditionalSchedule` list, an empty one too (a state of the mod's goes at its end, where a file with
    /// none is given the list).
    pub story_list: bool,
    /// It has a `DefaultSchedule`.
    pub default: bool,
    /// Its `DefaultSchedule` has an `ActionSchedule`.
    pub actions: bool,
    /// The game's actions of each schedule, the default's (empty when it has none) and then the story's in their
    /// order: what a routine's actions start their `Setting` from ([`Content::schedule_ops`]). Empty when no file was
    /// read.
    pub game_actions: Vec<Vec<GameAction>>,
    /// Its `DefaultSchedule` has an `EventEntry`: what the character says.
    pub events: bool,
}

impl GameSchedule {
    /// The schedule file an actor has when it has one of its own name, with a default schedule and none of the
    /// story's: what a game with no file to read (the fake game) takes an actor's for.
    #[must_use]
    pub fn named(actor: &str) -> GameSchedule {
        GameSchedule {
            file: format!("Component/AIScheduleParam/{actor}.game__component__AIScheduleParam.bgyml"),
            conditional: Vec::new(),
            story_list: false,
            default: true,
            actions: true,
            game_actions: Vec::new(),
            events: false,
        }
    }

    /// A schedule as the game's file `file` has it (`root`: its document's root).
    #[must_use]
    pub fn read(file: String, root: Option<&Node>) -> GameSchedule {
        let default = root.and_then(|r| r.get("DefaultSchedule"));
        let story: &[Node] =
            root.and_then(|r| r.get("ConditionalSchedule")).and_then(Node::as_array).map_or(&[][..], Vec::as_slice);
        let actions_of = |s: Option<&Node>| -> Vec<GameAction> {
            let list = s.and_then(|s| s.get("ActionSchedule")).and_then(Node::as_array).map_or(&[][..], Vec::as_slice);
            list.iter().map(GameAction::read).collect()
        };
        let mut game_actions = vec![actions_of(default)];
        game_actions.extend(story.iter().map(|c| actions_of(Some(c))));
        GameSchedule {
            conditional: story.iter().map(|c| c.get("ActionSchedule").is_some()).collect(),
            story_list: root.and_then(|r| r.get("ConditionalSchedule")).is_some(),
            default: default.is_some(),
            actions: default.is_some_and(|d| d.get("ActionSchedule").is_some()),
            game_actions,
            events: default.is_some_and(|d| d.get("EventEntry").is_some()),
            file,
        }
    }
}

/// One of the game's schedule's actions: its kind, and its `Setting` (the character's equipment, talk turns, emotion,
/// balloons, ... while it does this).
#[derive(Debug, Clone, PartialEq)]
pub struct GameAction {
    /// Its `ActionType`, the hash of its name (`Wander1`, `Action1`, ...); 0 when it has none.
    pub kind: u32,
    /// Its `Setting`'s values that are not containers, by key, in the file's order and of the file's types.
    pub setting: Vec<(String, Node)>,
}

impl GameAction {
    fn read(action: &Node) -> GameAction {
        let kind = match action.get("ActionType") {
            Some(&Node::UInt(k)) => k,
            Some(&Node::Int(k)) => k.cast_unsigned(),
            _ => 0,
        };
        let setting = action
            .get("Setting")
            .and_then(Node::as_dict)
            .map(|d| {
                // (a key that is not UTF-8 cannot be a patch's path: it stays out, never rewritten as another)
                d.iter()
                    .filter(|(_, v)| !v.is_container())
                    .filter_map(|(k, v)| Some((std::str::from_utf8(k).ok()?.to_owned(), v.clone())))
                    .collect()
            })
            .unwrap_or_default();
        GameAction { kind, setting }
    }
}

/// A game model's names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameModel {
    /// Its ModelProjectName.
    pub project: String,
    /// Its FmdbName.
    pub fmdb: String,
}

/// One output file's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputFile {
    /// Its bytes.
    Bytes(Vec<u8>),
    /// A file to copy or make: a path in the mod's folder, or a recipe the writer makes it by (`bntx:<format>:<png>`,
    /// `bwav:<loop>:<file>`, `zs:<file>`: host/modapi/content.c's).
    Copy {
        /// The path or recipe.
        from: String,
    },
}

/// One output: its path in the stage's folder and its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The path ("patches/rows-ActorInfo.json").
    pub path: String,
    /// What it holds.
    pub file: OutputFile,
}

/// Why the outputs could not be made (nothing is made then).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutputError {
    /// An item has a slot, and the game has no pause-menu table this reads.
    #[error("the slot of {item}: this game has no pause-menu table this reads ({table})")]
    NoPouchTable {
        /// The item's game name.
        item: String,
        /// The table's path (or "UI/Pouch/PouchTable" when the game names none).
        table: String,
    },
    /// No slot of the pause menu holds the actor an item's slot names.
    #[error("the slot of {item}: no slot of the pause menu holds {with}")]
    NoSlot {
        /// The item's game name.
        item: String,
        /// The actor its slot names.
        with: String,
    },
    /// A modelOf names nothing the game has.
    #[error("content.modelOf(\"{of}\"): {why}")]
    ModelOf {
        /// The name it was given.
        of: String,
        /// Why (the reader's, or "this build reads no game models").
        why: String,
    },
    /// An actor's animations name an animation file or an actor the game does not have.
    #[error("the animations of {actor}: {why}")]
    Animations {
        /// The actor's game name.
        actor: String,
        /// Why (no such actor, no such file, "this build reads no game files").
        why: String,
    },
    /// A patch the outputs would write is over what the patch reader takes, in ops or in bytes.
    #[error(
        "{file} would be {ops} ops, {bytes} bytes: a patch holds {max_ops} ops, under {max_bytes} bytes (fewer actors, rows or animations)"
    )]
    TooLarge {
        /// The patch's path among the outputs ("patches/rows-ActorInfo.json").
        file: String,
        /// Its ops.
        ops: usize,
        /// Its bytes.
        bytes: usize,
        /// The ops a patch holds ([`crate::patch::OPS`]).
        max_ops: usize,
        /// A patch's bytes are under this ([`crate::patch::MAX`]).
        max_bytes: usize,
    },
    /// What an actor holds is not there to hold.
    #[error("what {actor} holds: {why}")]
    Holds {
        /// The actor's game name.
        actor: String,
        /// Why (the game has no such actor).
        why: String,
    },
    /// An actor's distances, once the game's row and the mod's own are put together, read its files after it is
    /// drawn or active.
    #[error("the range of {actor}: {why}")]
    Range {
        /// The actor's game name (a new actor's, or the game actor a change names).
        actor: String,
        /// Why (the effective distances).
        why: String,
    },
    /// A changed actor's `sounds` names an actor with no sound set, or the game has no sound links this reads.
    #[error("the sounds of {actor}: {why}")]
    Sounds {
        /// The changed actor's game name.
        actor: String,
        /// Why (no such actor, an actor with no sound set, no sound links).
        why: String,
    },
    /// A patrol or a schedule names a placement or an actor the game does not have so.
    #[error("content.{kind} of the placement {placement}: {why}")]
    Patrol {
        /// The declaration's kind: "patrol" or "schedule".
        kind: &'static str,
        /// The placement's id.
        placement: String,
        /// Why (the map's file has no such placement, the placement is another actor's, the actor has no schedule).
        why: String,
    },
}

// ---- text out

/// A file being written.
#[derive(Default)]
pub(super) struct Buf(pub(super) Vec<u8>);

impl Buf {
    pub(super) fn s(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
    }
    /// A JSON string, escaped as the C wrote them: `"` and `\` with a backslash, a line break `\n`, another control
    /// character `\u00XX`, every other byte as it is.
    pub(super) fn jstr(&mut self, s: &[u8]) {
        json::put_string(&mut self.0, s, Escapes::LineBreak);
    }
    fn js(&mut self, s: &str) {
        self.jstr(s.as_bytes());
    }
    /// The entries' separator: `"\n  "` before the first, `",\n  "` before the others.
    fn sep(&mut self, any: &mut usize, comma: &str) {
        self.s(if *any > 0 { comma } else { "" });
        *any += 1;
    }
}

/// A string as the C's JSON writer wrote it.
pub(super) fn json_str(s: &[u8]) -> String {
    json::string(s, Escapes::LineBreak)
}

/// The model's name field a patch path changes, `ModelProjectName` or `FmdbName`, read as the patch reads the path (a
/// leading `/`, `~` escapes, a part inside the field): `None` for any other path.
fn model_field(path: &str) -> Option<&'static str> {
    let parts = crate::patch::path_parts(path)?;
    ["ModelProjectName", "FmdbName"].into_iter().find(|f| parts.first().is_some_and(|p| p == f))
}

/// A flag's op of the flags patch: its name, kind and the declaration's default, values and reset as written.
pub(super) fn flag_op(b: &mut Buf, src: Src<'_>, name: &str) {
    let d = src.json;
    b.s("{\"op\": \"add\", \"name\": ");
    b.js(name);
    b.s(", \"kind\": ");
    b.s(d.get("kind").map_or("null", |k| src.raw(k)));
    for more in ["default", "values", "reset"] {
        if let Some(v) = d.get(more) {
            b.s(&format!(", \"{more}\": "));
            b.s(src.raw(v));
        }
    }
    // ("saved": false is the session's: left out)
    if d.get("saved") == Some(&Json::Bool(true)) {
        b.s(", \"saved\": true");
    }
    b.s("}");
}

/// A language code's language: "USen" en, "CNzh" zh-Hans, "TWzh" zh-Hant, another as it is ("" past 23 bytes).
fn lang_of(code: &str) -> String {
    match code {
        "CNzh" => "zh-Hans".to_owned(),
        "TWzh" => "zh-Hant".to_owned(),
        _ if code.len() == 4 && code.is_char_boundary(2) => code[2..].to_owned(),
        _ if code.len() < 24 => code.to_owned(),
        _ => String::new(),
    }
}

/// The keys a localized text may have for an archive ("Mals/USen.Product.110.sarc.zs"), best first: its code, its
/// language, the manifest's defaultLanguage ("USen") and its language, English.
fn lang_keys(archive: &str, dflt: &str) -> [String; 5] {
    let l = super::declare::leaf(archive);
    let code = super::cut(&l[..l.find('.').unwrap_or(l.len())], 23).to_owned();
    let dflt = if dflt.len() < 24 { dflt.to_owned() } else { String::new() };
    let (code_lang, dflt_lang) = (lang_of(&code), lang_of(&dflt));
    [code, code_lang, dflt, dflt_lang, "en".to_owned()]
}

/// The text of a localized value for an archive, `None` when it has none (an object without any of its keys: its
/// first text).
fn text_for<'a>(v: Option<&'a Json>, archive: &str, dflt: &str) -> Option<&'a str> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return Some(s);
    }
    let keys = lang_keys(archive, dflt);
    keys.iter().filter(|k| !k.is_empty()).find_map(|k| str_field(v, k)).or_else(|| v.as_object()?.first()?.1.as_str())
}

/// An animation file an actor gets: its name (its `ModelProjectName`), whether it goes after the actor's own, the file
/// of the mod's it is (`None`: the game's), and the `RetargetModel` of a game file another actor plays retargeted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AnimOf<'c> {
    project: String,
    last: bool,
    file: Option<&'c str>,
    retarget: Option<String>,
}

/// Each actor's animation files the mod gives it, by the actor's game name, in the declarations' order.
type Anims<'c> = Vec<(&'c str, Vec<AnimOf<'c>>)>;

/// The outputs being made, and the game's models and animation files the declarations name (read before any output is
/// made): the animations by their actor's game name.
struct Out<'c> {
    models: Vec<(&'c str, GameModel)>,
    anims: Anims<'c>,
    files: Vec<Output>,
}

impl Out<'_> {
    fn emit(&mut self, path: impl Into<String>, b: Buf) {
        self.files.push(Output { path: path.into(), file: OutputFile::Bytes(b.0) });
    }
    fn copy(&mut self, path: impl Into<String>, from: impl Into<String>) {
        self.files.push(Output { path: path.into(), file: OutputFile::Copy { from: from.into() } });
    }
}

/// The patches of one file, written op by op: a patch has a largest size and count of ops, so many ops, or large ones, are
/// several patches. One is `<stem>.json`, several `<stem>-0000.json` and on.
struct Parts {
    stem: String,
    /// Each patch's text before its first op.
    head: Buf,
    /// The ops of one patch, at most.
    most: usize,
    patch: Buf,
    ops: usize,
    part: usize,
}

impl Parts {
    fn new(stem: String, head: Buf, most: usize) -> Parts {
        Parts { stem, head, most, patch: Buf::default(), ops: 0, part: 0 }
    }
    /// One op more, in the order they are to apply.
    fn op(&mut self, o: &mut Out<'_>, one: &Buf) {
        if self.ops == self.most
            || (self.ops > 0 && self.patch.0.len() + 1 + one.0.len() + PATCH_END.len() > PATCH_BYTES)
        {
            self.patch.s(PATCH_END);
            // (the part's number padded: patches apply in their paths' order, and part 10 is not to come before part 2)
            o.emit(format!("{}-{:04}.json", self.stem, self.part), std::mem::take(&mut self.patch));
            (self.part, self.ops) = (self.part + 1, 0);
        }
        if self.ops == 0 {
            self.patch.0.extend_from_slice(&self.head.0);
        }
        self.patch.sep(&mut self.ops, ",");
        self.patch.0.extend_from_slice(&one.0);
    }
    /// The last patch (none when there was no op).
    fn end(mut self, o: &mut Out<'_>) {
        if self.ops > 0 {
            self.patch.s(PATCH_END);
            let part = if self.part > 0 { format!("-{:04}", self.part) } else { String::new() };
            o.emit(format!("{}{part}.json", self.stem), self.patch);
        }
    }
}

impl Content {
    /// The files made of the declarations, in the order the C made them, `plan.json` last (its presence says the
    /// outputs are whole); or why none can be made (an item's slot, a modelOf or a patrol the game lacks).
    pub fn outputs(&self, g: &Game<'_>) -> Result<Vec<Output>, OutputError> {
        // (the pause menu's slots, the modelOfs and the patrols, read from the player's game first: one the game
        // lacks makes nothing)
        let pouch = self.pouch_patch(g)?;
        // (the animations first: a run patrol's check reads them)
        let anims = self.all_animations(g, true)?;
        let routines = self.routines();
        let schedules = self.routine_schedules(g, &routines, &anims)?;
        let mut models = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::ModelOf) {
            let m = match g.files {
                Some(f) => f.model_of(&e.name),
                None => Err("this build reads no game models".to_owned()),
            };
            let m = m.map_err(|why| OutputError::ModelOf { of: e.name.clone(), why })?;
            models.push((e.name.as_str(), m));
        }
        for e in self.decls.iter().filter(|e| e.kind.packed()) {
            let Some(h) = e.json.get("holds") else { continue };
            for of in [str_field(h, "from").unwrap_or_default()].into_iter().chain(holds_hands(h)) {
                let Some(f) = g.files.filter(|f| f.reads_files()) else { continue };
                if !of.is_empty() && own_actor(self, of).is_none() && !f.has(&format!("Pack/Actor/{of}.pack.zs")) {
                    let why = format!("the game has no actor {of}");
                    return Err(OutputError::Holds { actor: e.name.clone(), why });
                }
            }
        }
        self.ranges_ok(g)?;
        let sounds = self.sounds_patches(g)?;
        let mut o = Out { models, anims, files: Vec::new() };
        for (path, table) in [g.actor_info, g.game_actor_info, g.pouch_actor_info].into_iter().zip(TABLES) {
            if let Some(path) = path {
                self.rows_patch(&mut o, path, table)?;
            }
        }
        self.texts_patches(&mut o, g);
        for (k, e) in self.decls.iter().filter(|e| e.kind == Kind::Patch).enumerate() {
            o.files.push(Output {
                path: format!("patches/patch-{k}.json"),
                file: OutputFile::Bytes(e.def.clone().into()),
            });
        }
        self.place_patches(&mut o);
        self.change_patches(&mut o);
        self.rails_patches(&mut o);
        self.anchor_patches(&mut o, &routines);
        self.walk_patches(&mut o, &routines);
        self.schedule_patches(&mut o, &routines, &schedules);
        self.flags_patch(&mut o, g);
        self.pack_specs(&mut o, &routines, &schedules);
        self.tree_specs(&mut o);
        self.assets(&mut o);
        self.aliases(&mut o);
        if let Some(p) = pouch {
            o.emit("patches/pouch.json", p);
        }
        for (path, p) in sounds {
            o.emit(path, p);
        }
        let mut files = o.files;
        files.push(Output { path: "plan.json".to_owned(), file: OutputFile::Bytes(self.plan().into_bytes()) });
        Ok(files)
    }

    /// The mod's actors an actor is a copy of, one after another (none when it is the game's). An actor copies only one
    /// declared before it (`declare`), so the chain ends; it is cut at the declarations' count all the same.
    fn copied<'c>(&'c self, actor: &'c str) -> impl Iterator<Item = &'c Decl> + 'c {
        let mut at = actor;
        std::iter::from_fn(move || {
            let own = own_actor(self, at)?;
            at = str_field(&own.json, "from").unwrap_or_default();
            Some(own)
        })
        .take(self.decls.len())
    }

    /// The game actor an actor of the mod's is a copy of, in the end (the actor itself when it is the game's).
    fn base_of<'c>(&'c self, actor: &'c str) -> &'c str {
        self.copied(actor).last().map_or(actor, |own| str_field(&own.json, "from").unwrap_or_default())
    }

    /// Each actor's and changed game actor's animation files, in the declarations' order; the first actor whose
    /// animations cannot be made is the error (`strict`), or has none.
    fn all_animations<'c>(&'c self, g: &Game<'_>, strict: bool) -> Result<Anims<'c>, OutputError> {
        let mut anims: Anims<'c> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind.packed() && e.json.get("animations").is_some()) {
            let list = match self.animations(g, e, &anims) {
                Ok(list) => list,
                Err(why) if strict => return Err(OutputError::Animations { actor: e.name.clone(), why }),
                Err(_) => Vec::new(),
            };
            anims.push((e.name.as_str(), list));
        }
        Ok(anims)
    }

    /// The animation files an actor's "animations" give it, in their order: the mod's own by their place in the list,
    /// the game's by name, another actor's each one the actor does not have already (its game actor's, and those the
    /// mod gave the actors of its own it copies, in `prior`).
    fn animations<'c>(&self, g: &Game<'_>, e: &'c Decl, prior: &Anims<'_>) -> Result<Vec<AnimOf<'c>>, String> {
        let game = || g.files.ok_or_else(|| "this build reads no game files".to_owned());
        // (what it has: an actor with no Animation component has no list for them, its copies none either)
        let mut has = match g.files {
            Some(files) => files.animations_of(self.base_of(&e.name))?,
            None => Vec::new(),
        };
        for own in self.copied(&e.name).skip(1) {
            let given = prior.iter().filter(|(of, _)| *of == own.name).flat_map(|(_, a)| a);
            has.extend(given.map(|a| a.project.clone()));
        }
        let mut out: Vec<AnimOf<'c>> = Vec::new();
        for (k, m) in e.json.get("animations").and_then(Json::as_array).unwrap_or_default().iter().enumerate() {
            let last = anim_last(m);
            if let Some(name) = anim_game(m) {
                let files = game()?;
                if files.reads_files() && !files.has(&animation_path(name)) {
                    return Err(format!("the game has no animation file {}", animation_path(name)));
                }
                out.push(AnimOf { project: name.to_owned(), last, file: None, retarget: None });
            } else if let Some(from) = anim_from(m) {
                let files = game()?;
                let theirs = files.animations_of(from)?;
                if theirs.is_empty() {
                    return Err(format!("the game's {from} has no animation files"));
                }
                let retargets = files.retargets(from);
                for project in theirs {
                    if has.contains(&project) || out.iter().any(|a| a.project == project) {
                        continue;
                    }
                    // (a file the player's copy lacks would be named and never there)
                    if files.reads_files() && !files.has(&animation_path(&project)) {
                        return Err(format!(
                            "the game's {from} names the animation file {}, which the game has not",
                            animation_path(&project)
                        ));
                    }
                    // (a file it plays retargeted is retargeted in the copy too, from the same model)
                    let retarget = retargets.iter().find(|(p, _)| *p == project).map(|(_, m)| m.clone());
                    out.push(AnimOf { project, last, file: None, retarget });
                }
            } else {
                let project = format!("{}_{}_A{k}", self.word, e.id);
                out.push(AnimOf { project, last, file: anim_file(m), retarget: None });
            }
        }
        Ok(out)
    }

    /// The animation files the mod gives an actor: its own "animations", those of the actors of the mod's it copies
    /// (their lists are copied with them), and a game actor's change's; and whether one of them is a file of the mod's.
    fn given(&self, anims: &Anims<'_>, actor: &str) -> (Vec<String>, bool) {
        let mut names: Vec<&str> = self.copied(actor).map(|e| e.name.as_str()).collect();
        if names.is_empty() {
            names.push(actor);
        }
        let mut out = Vec::new();
        let mut brings = false;
        for (_, list) in anims.iter().filter(|(of, _)| names.contains(of)) {
            for a in list {
                brings |= a.file.is_some();
                out.push(a.project.clone());
            }
        }
        (out, brings)
    }

    /// Where each of an actor's animations goes in its list (`AnimationResources/<n>` before the game's, `/-` after),
    /// and the animation.
    fn animation_places<'a, 'c>(anims: &'a [AnimOf<'c>]) -> Vec<(String, &'a AnimOf<'c>)> {
        let mut first = 0;
        anims
            .iter()
            .map(|a| {
                let at = if a.last {
                    "-".to_owned()
                } else {
                    first += 1;
                    (first - 1).to_string()
                };
                (format!("AnimationResources/{at}"), a)
            })
            .collect()
    }

    /// An animation's entry in an `AnimationResources` list: its name, and a retargeted file's retargeting (the
    /// component's entry names its model; the row's says only that it is one, as the game's rows do).
    fn animation_entry(b: &mut Buf, a: &AnimOf<'_>, row: bool) {
        b.s("{\"ModelProjectName\": ");
        b.js(&a.project);
        if let Some(model) = &a.retarget {
            b.s(", \"IsRetarget\": true");
            if !row && !model.is_empty() {
                b.s(", \"RetargetModel\": ");
                b.js(model);
            }
        }
        b.s("}");
    }

    /// What to say of a character that would look wrong without it: one that walks with no clip of a walk, or stands
    /// with none of standing. Read from the player's game, so made when the outputs are.
    #[must_use]
    pub fn notes(&self, g: &Game<'_>) -> Vec<String> {
        const HOW: &str = "a copy takes those of a game actor with the same skeleton: \"animations: [{ from: ... }]\"";
        let mut out = Vec::new();
        let Some(files) = g.files.filter(|f| f.reads_files()) else { return out };
        let anims = self.all_animations(g, false).unwrap_or_default();
        let routines = self.routines();
        // (each character once: the walkers of the routines, and the new actors with a schedule)
        let mut seen: Vec<&str> = Vec::new();
        let walkers = routines.iter().map(|r| r.actor);
        let new = self.decls.iter().filter(|e| e.kind.is_actor()).map(|e| e.name.as_str());
        for actor in walkers.chain(new) {
            if seen.contains(&actor) {
                continue;
            }
            seen.push(actor);
            let base = self.base_of(actor);
            // (a copy of an actor with no schedule is not a character)
            if base != actor && files.schedule_of(base).is_err() {
                continue;
            }
            let Ok(mut projects) = files.animations_of(base) else { continue };
            let (given, brings) = self.given(&anims, actor);
            // (a mod's animation files are not read here: they may hold the clip)
            if brings {
                continue;
            }
            projects.extend(given);
            let walks = routines.iter().any(|r| r.actor == actor && r.all_actions().any(|a| !a.run && !a.warp));
            if walks && !files.plays(&projects, &WALK_CLIPS) {
                out.push(format!(
                    "{actor} has no walk (its animations have no {} or {} clip): it may stay where it is placed, as a \
                     copy with none was seen to; {HOW}",
                    WALK_CLIPS[0], WALK_CLIPS[1]
                ));
            }
            if !files.plays(&projects, &WAIT_CLIPS) {
                out.push(format!(
                    "{actor} has no way of standing (its animations have no {} or {} clip): its arms are held out \
                     wherever nothing gives it an animation; {HOW}",
                    WAIT_CLIPS[0], WAIT_CLIPS[1]
                ));
            }
        }
        out
    }

    /// The game model a declaration's "model" names, if any: `(project, fmdb, a game model's)`.
    fn model_of_decl(&self, o: &Out<'_>, d: &Json) -> Option<(String, String, bool)> {
        let m = str_field(d, "model")?;
        Some(match o.models.iter().find(|(of, _)| *of == m) {
            Some((_, g)) => (g.project.clone(), g.fmdb.clone(), true),
            None => (m.to_owned(), m.to_owned(), false),
        })
    }

    /// The actor table's rows patch: each actor and item copying its row (and its overrides of it), each changed game
    /// actor's row's paths set.
    fn rows_patch(&self, o: &mut Out<'_>, target: &str, table: &str) -> Result<(), OutputError> {
        let mut b = Buf::default();
        let mut any = 0;
        b.s("{\"description\": \"the content stage: new actors' rows\", \"target\": ");
        b.js(target);
        b.s(", \"rows\": [");
        let actor_info = table == "ActorInfo";
        for e in &self.decls {
            let project = format!("{}_{}", self.word, e.id);
            let skin = e.json.get("skin").is_some() || e.json.get("mesh").is_some();
            let model = self.model_of_decl(o, &e.json);
            if e.kind == Kind::ChangeActor {
                // (a changed game actor: its own row's paths set, its model's names first; a skin's or a mesh's model
                // is made under the actor's own FmdbName, which the row has already)
                let set = e.json.get("rows").and_then(|r| r.get(table));
                let model = model.filter(|_| actor_info);
                let skin = actor_info && skin;
                let project_name = match &model {
                    Some((p, _, _)) => Some(p.as_str()),
                    None if skin => Some(project.as_str()),
                    None => None,
                };
                let fixed = [("ModelProjectName", project_name), ("FmdbName", model.as_ref().map(|m| m.1.as_str()))];
                for (field, value) in fixed {
                    let Some(value) = value else { continue };
                    b.sep(&mut any, ",");
                    b.s("\n  {\"op\": \"set\", \"key\": ");
                    b.js(&e.name);
                    b.s(&format!(", \"path\": \"{field}\", \"value\": "));
                    b.js(value);
                    b.s("}");
                }
                for (field, value) in kit_rows(e, table) {
                    b.sep(&mut any, ",");
                    b.s("\n  {\"op\": \"set\", \"key\": ");
                    b.js(&e.name);
                    b.s(&format!(", \"path\": \"{field}\", \"value\": {value}}}"));
                }
                for (k, v) in set.and_then(Json::as_object).unwrap_or_default() {
                    // (the model's names win)
                    let field = model_field(k);
                    if (model.is_some() || skin) && field.is_some() {
                        continue;
                    }
                    b.sep(&mut any, ",");
                    b.s("\n  {\"op\": \"set\", \"key\": ");
                    b.js(&e.name);
                    b.s(", \"path\": ");
                    b.js(k);
                    b.s(", \"value\": ");
                    b.s(e.raw(v));
                    b.s("}");
                }
                self.animation_rows(o, e, &mut b, &mut any, actor_info);
                continue;
            }
            if !e.kind.is_actor() {
                continue;
            }
            let pouch = table == "PouchActorInfo";
            if pouch && e.kind != Kind::Item {
                continue;
            }
            let rows = e.json.get("rows");
            let set = match e.json.get("pouch") {
                Some(p) if pouch => Some(p),
                _ => rows.and_then(|r| r.get(table)),
            };
            b.sep(&mut any, ",");
            b.s("\n  {\"op\": \"add\", \"key\": ");
            b.js(&e.name);
            b.s(", \"from\": ");
            b.js(str_field(&e.json, "from").unwrap_or_default());
            let kit = kit_rows(e, table);
            if set.is_some() || !kit.is_empty() || ((model.is_some() || skin) && actor_info) {
                b.s(", \"set\": {");
                let mut n = 0;
                if let (Some((p, f, _)), true) = (&model, actor_info) {
                    // (the row says the model too: its project and file)
                    b.s("\"ModelProjectName\": ");
                    b.js(p);
                    b.s(", \"FmdbName\": ");
                    b.js(f);
                    n = 2;
                } else if skin && actor_info {
                    b.s("\"ModelProjectName\": ");
                    b.js(&project);
                    n = 1;
                }
                for (field, value) in &kit {
                    b.s(if n > 0 { ", " } else { "" });
                    b.s(&format!("\"{field}\": {value}"));
                    n += 1;
                }
                for (k, v) in set.and_then(Json::as_object).unwrap_or_default() {
                    let field = model_field(k);
                    // (the model's names win; a skin's or a mesh's is made under the copied actor's FmdbName)
                    if (model.is_some() || skin) && actor_info && field.is_some() {
                        continue;
                    }
                    if n > 0 {
                        b.s(", ");
                    }
                    n += 1;
                    b.js(k);
                    b.s(": ");
                    b.s(e.raw(v));
                }
                b.s("}");
            }
            b.s("}");
            self.animation_rows(o, e, &mut b, &mut any, actor_info);
        }
        b.s("\n]}\n");
        // (one patch the reader takes, or nothing made: a row's add and the adds inside it go in their order)
        let file = format!("patches/rows-{table}.json");
        if any > crate::patch::OPS || b.0.len() >= crate::patch::MAX {
            let (max_ops, max_bytes) = (crate::patch::OPS, crate::patch::MAX);
            return Err(OutputError::TooLarge { file, ops: any, bytes: b.0.len(), max_ops, max_bytes });
        }
        if any > 0 {
            o.emit(file, b);
        }
        Ok(())
    }

    /// An actor's animations in its ActorInfo row: the game's rows name the same files as their Animation components.
    fn animation_rows(&self, o: &Out<'_>, e: &Decl, b: &mut Buf, any: &mut usize, actor_info: bool) {
        let Some((_, anims)) = o.anims.iter().find(|(of, _)| actor_info && *of == e.name) else { return };
        for (path, a) in Self::animation_places(anims) {
            b.sep(any, ",");
            b.s("\n  {\"op\": \"add\", \"key\": ");
            b.js(&e.name);
            b.s(&format!(", \"path\": \"{path}\", \"value\": "));
            Self::animation_entry(b, a, true);
            b.s("}");
        }
    }

    /// The texts patches of each archive and message file the texts name ([`Parts`]).
    fn texts_patches(&self, o: &mut Out<'_>, g: &Game<'_>) {
        const POUCH: &str = "ActorMsg/PouchContent.msbt";
        // (the names of those who speak, an enemy's among them)
        const PEOPLE: &str = "ActorMsg/Npc.msbt";
        let named = |e: &Decl| e.kind == Kind::Actor && e.json.get("name").is_some_and(|n| *n != Json::Bool(false));
        // (the message files the texts name, the items' first, each once)
        let mut files: Vec<&str> = Vec::new();
        for e in &self.decls {
            let f = match e.kind {
                Kind::Item => Some(POUCH),
                Kind::Actor if named(e) => Some(PEOPLE),
                Kind::Text => str_field(&e.json, "file"),
                Kind::Messages => Some(e.name.as_str()),
                _ => None,
            };
            if let Some(f) = f
                && !files.contains(&f)
            {
                files.push(f);
            }
        }
        for archive in g.mals {
            for (fi, file) in files.iter().enumerate() {
                let mut b = Buf::default();
                b.s("{\"description\": \"the content stage: texts\", \"target\": ");
                b.js(archive);
                b.s(", \"file\": ");
                b.js(file);
                // (one of the mod's own message files: made in the archive)
                if self.decls.iter().any(|e| e.kind == Kind::Messages && e.name == *file) {
                    b.s(", \"create\": true");
                }
                b.s(", \"texts\": [");
                let mut parts = Parts::new(format!("patches/texts-{}-{fi}", lang_keys(archive, "")[0]), b, PATCH_OPS);
                let mut op = |label: &str, v: Option<&Json>| {
                    if let Some(t) = text_for(v, archive, &self.lang) {
                        let mut one = Buf::default();
                        one.s("\n  {\"op\": \"set\", \"label\": ");
                        one.js(label);
                        one.s(", \"text\": ");
                        one.js(t);
                        one.s("}");
                        parts.op(o, &one);
                    }
                };
                for e in &self.decls {
                    if e.kind == Kind::Item && *file == POUCH {
                        // (the get box shows the description after the get message: an item without one
                        // would leave it waiting for a text no file has, so its name, else its get message, stands in)
                        let name = e.json.get("name");
                        let get = e.json.get("getMessage").or(name);
                        let desc = e.json.get("description").or(name).or(get);
                        op(&format!("{}_Name", e.name), name);
                        op(&format!("{}_Caption", e.name), desc);
                        op(&format!("{}_GetCaption", e.name), desc);
                        op(&format!("{}_GetMessage", e.name), get);
                    } else if named(e) && *file == PEOPLE {
                        op(&format!("{}_Name", e.name), e.json.get("name"));
                    } else if e.kind == Kind::Text && str_field(&e.json, "file") == Some(*file) {
                        op(str_field(&e.json, "label").unwrap_or_default(), e.json.get("text"));
                    } else if e.kind == Kind::Messages && e.name == *file {
                        for (k, m) in e.json.get("labels").and_then(Json::as_object).unwrap_or_default() {
                            op(k, Some(m));
                        }
                    }
                }
                parts.end(o);
            }
        }
    }

    /// The new placements: patches of add ops for each map file they go into, in their order ([`Parts`]).
    fn place_patches(&self, o: &mut Out<'_>) {
        // (each map file the placements go into, once, in their order: a child's, then an adult's)
        let files_of = |e: &Decl| -> Vec<String> {
            let (age, layer) = (str_field(&e.json, "age"), str_field(&e.json, "layer"));
            let map = str_field(&e.json, "map").unwrap_or_default();
            let mut v = Vec::new();
            if age != Some("adult") {
                v.push(place_file(map, false, layer));
            }
            if age != Some("child") {
                v.push(place_file(map, true, layer));
            }
            v
        };
        let mut files: Vec<String> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Place) {
            for f in files_of(e) {
                if !files.contains(&f) {
                    files.push(f);
                }
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            b.s("{\"description\": \"the content stage: placements\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            let mut parts = Parts::new(format!("patches/place-{fi}"), b, PLACEMENTS);
            for e in self.decls.iter().filter(|e| e.kind == Kind::Place && files_of(e).contains(file)) {
                let t = numbers(e.json.get("position"), 1.0, 0.0);
                let r = numbers(e.json.get("rotation"), PI / 180.0, 0.0);
                let s = numbers(e.json.get("scale"), 1.0, 1.0);
                let srt = [s[0], s[1], s[2], r[0], r[1], r[2], t[0], t[1], t[2]];
                let mut one = Buf::default();
                one.s(&format!(
                    "\n  {{\"op\": \"add\", \"hash\": \"0x{:016x}\", \"value\": {{\"Gyaml\": ",
                    place_hash(&self.mod_id, file, &e.id)
                ));
                one.js(str_field(&e.json, "actor").unwrap_or_default());
                one.s(&format!(", \"SRTHash\": {}, \"Translate\": {}", srt_hash(&srt), triple(&t)));
                if e.json.get("rotation").is_some() {
                    one.s(&format!(", \"Rotate\": {}", triple(&r)));
                }
                if e.json.get("scale").is_some() {
                    one.s(&format!(", \"Scale\": {}", triple(&s)));
                }
                if let Some(n) = e.json.get("createRange").and_then(Json::as_f64) {
                    one.s(&format!(", \"ExtraCreateRadius\": {n:?}"));
                }
                if let Some(p) = e.json.get("params").filter(|p| count(p) > 0) {
                    one.s(", \"Dynamic\": ");
                    one.s(e.raw(p));
                }
                // (the map's baked light is looked up only for a placement that says so, as the game's `Land_` pieces do)
                if e.json.get("bakeable").and_then(Json::as_bool) == Some(true) {
                    one.s(", \"Bakeable\": true");
                }
                one.s("}}");
                parts.op(o, &one);
            }
            parts.end(o);
        }
    }

    /// The changed actors' `sounds`: one links patch of the sound links and one of the sound lists, a fallback op for
    /// each, in the declarations' order (none when no changed actor has `sounds`). Each actor's sound set is read from
    /// the player's game: one the game lacks makes nothing.
    fn sounds_patches(&self, g: &Game<'_>) -> Result<Vec<(&'static str, Buf)>, OutputError> {
        let mut ops = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::ChangeActor) {
            let Some(of) = super::declare::sounds_use(&e.json) else { continue };
            let fail = |why: String| OutputError::Sounds { actor: e.name.clone(), why };
            let set = |actor: &str| match g.files {
                Some(f) => f.sound_set(actor),
                None => Ok(actor.to_owned()),
            };
            let user = set(&e.name).map_err(fail)?;
            let uses = set(of).map_err(fail)?;
            if user == uses {
                return Err(fail(format!("{of} plays the sound set {user} already")));
            }
            ops.push((user, uses, e.json.get("sounds").filter(|v| v.as_object().is_some())));
        }
        if ops.is_empty() {
            return Ok(Vec::new());
        }
        let (Some(links), Some(lists)) = (g.sound_links, g.sound_lists) else {
            let e = self.decls.iter().find(|e| e.kind == Kind::ChangeActor && e.json.get("sounds").is_some());
            let actor = e.map(|e| e.name.clone()).unwrap_or_default();
            return Err(OutputError::Sounds { actor, why: "this game has no sound links or sound lists".to_owned() });
        };
        let mut out = Vec::new();
        for (path, target, what) in
            [("patches/sounds-links.json", links, "sound links"), ("patches/sounds-lists.json", lists, "sound lists")]
        {
            let mut b = Buf::default();
            b.s(&format!("{{\"description\": \"the content stage: changed actors' sounds, the {what}\", \"target\": "));
            b.js(target);
            b.s(", \"links\": [");
            let mut any = 0;
            for (user, uses, how) in &ops {
                b.sep(&mut any, ",");
                b.s("\n  {\"op\": \"fallback\", \"user\": ");
                b.js(user);
                b.s(", \"use\": ");
                b.js(uses);
                // (its choice of its own sounds, as the mod wrote it)
                if let Some(own) = how.and_then(|h| str_field(h, "own")) {
                    b.s(", \"own\": ");
                    b.js(own);
                }
                if let Some(voices) = how.and_then(|h| str_field(h, "voices")) {
                    b.s(", \"voices\": ");
                    b.js(voices);
                }
                for k in ["keep", "drop", "skip"] {
                    let Some(names) = how.and_then(|h| h.get(k)).and_then(Json::as_array) else { continue };
                    b.s(&format!(", \"{k}\": ["));
                    for (i, n) in names.iter().filter_map(Json::as_str).enumerate() {
                        if i > 0 {
                            b.s(", ");
                        }
                        b.js(n);
                    }
                    b.s("]");
                }
                if let Some(map) = how.and_then(|h| h.get("map")).and_then(Json::as_object) {
                    b.s(", \"map\": {");
                    for (i, (k, t)) in map.iter().enumerate() {
                        if i > 0 {
                            b.s(", ");
                        }
                        b.js(k);
                        b.s(": ");
                        b.js(t.as_str().unwrap_or_default());
                    }
                    b.s("}");
                }
                b.s("}");
            }
            b.s("\n]}\n");
            out.push((path, b));
        }
        Ok(out)
    }

    /// The changes of the game's placements: patches of set ops for each map file they change, in their order
    /// ([`Parts`]).
    fn change_patches(&self, o: &mut Out<'_>) {
        let mut files: Vec<&str> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Change) {
            let f = str_field(&e.json, "file").unwrap_or_default();
            if !files.contains(&f) {
                files.push(f);
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            b.s("{\"description\": \"the content stage: changed placements\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            let mut parts = Parts::new(format!("patches/change-{fi}"), b, PATCH_OPS);
            for e in self.decls.iter().filter(|e| e.kind == Kind::Change && str_field(&e.json, "file") == Some(*file)) {
                let mut set = |path: &str, v: &Json| {
                    let mut one = Buf::default();
                    one.s(&format!(
                        "\n  {{\"op\": \"set\", \"hash\": \"{}\", \"path\": \"{path}\", \"value\": ",
                        e.name
                    ));
                    one.s(e.raw(v));
                    one.s("}");
                    parts.op(o, &one);
                };
                if let Some(actor) = e.json.get("actor") {
                    set("Gyaml", actor);
                }
                for (k, v) in e.json.get("params").and_then(Json::as_object).unwrap_or_default() {
                    set(&format!("Dynamic/{k}"), v);
                }
            }
            parts.end(o);
        }
    }

    /// The mod's routines, in their order: each patrol and each schedule, with who walks it and what it does.
    fn routines(&self) -> Vec<Routine<'_>> {
        let mut out = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind.is_routine()) {
            let mut actions = routine_actions(e.kind, &e.json);
            let mut states = routine_states(&e.json);
            let rail = actions.iter().chain(states.iter().flat_map(|s| &s.actions)).find_map(|a| a.walk);
            let file = if e.kind == Kind::Schedule {
                schedule_file(&e.json)
            } else {
                // (a patrol's: its path's, a path of one age)
                let path = rail.and_then(|r| self.decls.iter().find(|p| p.kind == Kind::Path && p.name == r));
                path.and_then(|p| path_files(&p.json).into_iter().next()).unwrap_or_default()
            };
            let placement = u64::from_str_radix(e.name.trim_start_matches("0x"), 16).unwrap_or(0);
            let actor = str_field(&e.json, "actor").unwrap_or_default();
            // (what an actor of the mod's was given to hold is in its hands, where its action does not say)
            if own_actor(self, actor).is_some_and(|a| a.json.get("holds").is_some()) {
                for a in actions.iter_mut().chain(states.iter_mut().flat_map(|s| &mut s.actions)) {
                    a.holds.get_or_insert(true);
                }
            }
            out.push(Routine { decl: e, actor, placement, file, rail, actions, states });
        }
        out
    }

    /// Each routine's actor's schedule as the player's game has it, once an actor (`(the routine's index, the
    /// schedule)`: a mod's own actor's is the game actor's it copies); and each routine's placement checked against
    /// the map's file where the game has it to read (a game's placement is there, and it is the actor's).
    fn routine_schedules(
        &self,
        g: &Game<'_>,
        routines: &[Routine<'_>],
        anims: &Anims<'_>,
    ) -> Result<Vec<(usize, GameSchedule)>, OutputError> {
        let mut out: Vec<(usize, GameSchedule)> = Vec::new();
        let mut maps: Vec<(&str, Result<Document, String>)> = Vec::new();
        for (i, r) in routines.iter().enumerate() {
            let fail =
                |why: String| OutputError::Patrol { kind: r.decl.kind.name(), placement: r.decl.name.clone(), why };
            let Some(files) = g.files else { return Err(fail("this build reads no game files".to_owned())) };
            let own = own_actor(self, r.actor);
            let place = own_place(self, &r.decl.name);
            // (the anchors the game's placement is linked to already, whether it follows a rail, and whether it is linked
            // to another door of the kind its home's is: what its own day goes by, which a schedule with states alone
            // must leave as it is)
            let mut linked: Option<(Vec<String>, bool, Option<String>)> = None;
            let original = if let Some(place) = place {
                str_field(&place.json, "actor")
            } else if files.reads_files() {
                let at = maps.iter().position(|(f, _)| *f == r.file).unwrap_or_else(|| {
                    let read = match files.file(&r.file) {
                        None => Err(format!("the game has no map file {}", r.file)),
                        Some(b) => Document::read(&b).map_err(|e| format!("{} cannot be read: {e}", r.file)),
                    };
                    maps.push((&r.file, read));
                    maps.len() - 1
                });
                let map = maps[at].1.as_ref().map_err(|why| fail(why.clone()))?;
                let Some(actors) = map.root.as_ref().and_then(|r| r.get("Actors")).and_then(Node::as_array) else {
                    return Err(fail(format!("{} has no placements (no Actors list)", r.file)));
                };
                let placed = actors.iter().find(|a| match a.get("Hash") {
                    Some(&Node::UInt64(h)) => h == r.placement,
                    Some(&Node::Int64(h)) => h as u64 == r.placement,
                    _ => false,
                });
                let Some(placed) = placed else {
                    return Err(fail(format!("{} has no placement of that id", r.file)));
                };
                let kind_at = |h: u64| {
                    let found = actors.iter().find(|a| match a.get("Hash") {
                        Some(&Node::UInt64(x)) => x == h,
                        Some(&Node::Int64(x)) => x as u64 == h,
                        _ => false,
                    });
                    found.and_then(|a| a.get("Gyaml").and_then(Node::text)).map(str::to_owned)
                };
                let to = |l: &Node| match l.get("Dst") {
                    Some(&Node::UInt64(h)) => Some(h),
                    Some(&Node::Int64(h)) => Some(h as u64),
                    _ => None,
                };
                let none = Vec::new();
                let links: Vec<u64> =
                    placed.get("Links").and_then(Node::as_array).unwrap_or(&none).iter().filter_map(to).collect();
                let on_rail = placed.get("Rails").and_then(Node::as_array).is_some_and(|v| !v.is_empty());
                // (a door's link takes the place of the placement's link to another of its kind, as an anchor's does)
                let door = routine_door(&r.decl.json).and_then(|d| {
                    let kind = kind_at(d)?;
                    links.iter().any(|&l| l != d && kind_at(l).as_deref() == Some(kind.as_str())).then_some(kind)
                });
                linked = Some((links.iter().filter_map(|&l| kind_at(l)).collect(), on_rail, door));
                Some(placed.get("Gyaml").and_then(Node::text).unwrap_or_default())
            } else {
                None
            };
            // (a schedule of states alone leaves the actor's own day: what its day goes to or walks, a state does not
            // take over, since the actor then goes there while no state holds)
            if let (true, Some((kinds, on_rail, door))) = (r.actions.is_empty(), &linked) {
                let shared = r.anchors().into_iter().map(|(name, ..)| name).find(|name| kinds.contains(name));
                let why = match (shared, door) {
                    (Some(name), _) => Some(format!(
                        "the placement is linked to its {name} already, which its own day goes to: a state would send it there while no state holds; give \"actions\" too (they replace its day), or a placement with no such link"
                    )),
                    (None, Some(kind)) => Some(format!(
                        "the placement is linked to another {kind} already, the door its own day goes home by: its home's door would take that link's place while no state holds; give \"actions\" too, or the door it is linked to"
                    )),
                    (None, None) if r.rail.is_some() && *on_rail => Some(
                        "the placement follows a rail already, which its own day walks: a state's walk would take it over while no state holds; give \"actions\" too, or a placement with no rail"
                            .to_owned(),
                    ),
                    (None, None) => None,
                };
                if let Some(why) = why {
                    return Err(fail(why));
                }
            }
            if let Some(original) = original {
                // Changes apply after placements, in declaration order; parameter-only changes leave the actor alone.
                let is = self
                    .decls
                    .iter()
                    .rev()
                    .find_map(|e| {
                        (e.kind == Kind::Change
                            && str_field(&e.json, "file") == Some(r.file.as_str())
                            && e.name == r.decl.name)
                            .then(|| str_field(&e.json, "actor"))
                            .flatten()
                    })
                    .unwrap_or(original);
                if is != r.actor {
                    let how = if own.is_some() {
                        format!(": place {} with place(), or change this placement's actor to it", r.actor)
                    } else {
                        String::new()
                    };
                    return Err(fail(format!("the placement is {is}, not {}{how}", r.actor)));
                }
            }
            let game_actor = own.and_then(|a| str_field(&a.json, "from")).unwrap_or(r.actor);
            // (a run: the actor's own clip of it, or one of a game file's its "animations" or its change's give it. A
            // mod's actor with animation files of the mod's may bring one)
            if r.all_actions().any(|a| a.run) {
                let (given, brings) = self.given(anims, r.actor);
                let mut animations = files.animations_of(game_actor).map_err(fail)?;
                animations.extend(given);
                if !brings && !files.plays(&animations, &RUN_CLIPS) {
                    return Err(fail(format!(
                        "{game_actor} has no run (its animations have no {} clip): leave gait out for its walk",
                        RUN_CLIPS[0]
                    )));
                }
            }
            if !out.iter().any(|(k, _)| routines[*k].actor == r.actor) {
                let schedule = files.schedule_of(game_actor).map_err(fail)?;
                // (the patch file the stage writes for it must be one the patch reader takes, its ops and its bytes:
                // a schedule of many states and settings can pass either)
                let (file, ops) = schedule_patch_file(self, own.is_some(), r, &schedule);
                if ops > crate::patch::OPS || file.0.len() >= crate::patch::MAX {
                    return Err(fail(format!(
                        "the schedule of {game_actor} has too many states and settings for one patch ({ops} ops, {} \
                         bytes; a patch holds {} ops, under {} bytes): fewer actions",
                        file.0.len(),
                        crate::patch::OPS,
                        crate::patch::MAX
                    )));
                }
                out.push((i, schedule));
            }
        }
        Ok(out)
    }

    /// The new rails: patches ([`Parts`]) of add ops for each map file the paths go into, each path the game's Guide rail through
    /// its points ([`curve::rail`]), a point's stop written as the game's rails have one (its wait in frames, its
    /// animation, and the way it faces as the point's rotation).
    fn rails_patches(&self, o: &mut Out<'_>) {
        let mut files: Vec<String> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Path) {
            for f in path_files(&e.json) {
                if !files.contains(&f) {
                    files.push(f);
                }
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            b.s("{\"description\": \"the content stage: paths\", \"target\": ");
            b.js(file);
            b.s(", \"rails\": [");
            let mut parts = Parts::new(format!("patches/rails-{fi}"), b, PATCH_OPS);
            for e in self.decls.iter().filter(|e| e.kind == Kind::Path && path_files(&e.json).contains(file)) {
                let rail = path_hash(&self.mod_id, file, &e.id);
                let closed = path_closed(&e.json);
                let smooth = str_field(&e.json, "curve") != Some("straight");
                let stops = path_stops(&e.json);
                let mut b = Buf::default();
                b.s(&format!(
                    "\n  {{\"op\": \"add\", \"hash\": \"0x{rail:016x}\", \"value\": {{\"Gyaml\": \"Guide\", \"Name\": \
                     \"Guide\", \"IsClosed\": {closed}, \"Points\": ["
                ));
                for (i, p) in curve::rail(&path_knots(&e.json), closed, smooth).iter().enumerate() {
                    b.s(if i > 0 { "," } else { "" });
                    b.s(&format!(
                        "\n    {{\"Gyaml\": \"Guide\", \"Hash\": \"0x{:016x}\", \"Translate\": {}",
                        path_point_hash(rail, i),
                        triple(&p.at)
                    ));
                    for (key, c) in [("Control0", p.control0), ("Control1", p.control1)] {
                        if let Some(c) = c {
                            b.s(&format!(", \"{key}\": {}", triple(&c)));
                        }
                    }
                    for (key, d) in [("PrevDistance", p.prev), ("NextDistance", p.next)] {
                        if let Some(d) = d {
                            b.s(&format!(", \"{key}\": {}", fmt_g(d, 9)));
                        }
                    }
                    if let Some(stop) = stops.get(i).copied().flatten() {
                        if let Some(face) = stop.face {
                            b.s(&format!(", \"Rotate\": {}", triple(&[0.0, face * PI / 180.0, 0.0])));
                        }
                        b.s(", \"Dynamic\": {");
                        if stop.face.is_some() {
                            b.s("\"IsAdjustPosAndDirToPoint\": true, ");
                        }
                        if let Some(animation) = stop.animation {
                            b.s("\"WaitASKeyName\": ");
                            b.js(animation);
                            b.s(", ");
                        }
                        b.s(&format!("\"WaitFrame\": {}}}", fmt_g(stop.wait * WAIT_FRAMES, 9)));
                    }
                    b.s("}");
                }
                b.s("]}}");
                parts.op(o, &b);
            }
            parts.end(o);
        }
    }

    /// The map files the routines are in, each once, in the routines' order.
    fn routine_files<'r>(routines: &'r [Routine<'_>]) -> Vec<&'r str> {
        let mut files: Vec<&str> = Vec::new();
        for r in routines {
            if !files.contains(&r.file.as_str()) {
                files.push(&r.file);
            }
        }
        files
    }

    /// The places the schedules go to: a patch for each map file that adds each as a placement of the game's own kind
    /// for it (`AnchorAction<n>`, the place the schedule's `Action<n>` goes to), turned the way the walker stands.
    fn anchor_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>]) {
        for (fi, file) in Self::routine_files(routines).iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: the places schedules go to\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for r in routines.iter().filter(|r| r.file == *file) {
                for (name, n, at, face) in r.anchors() {
                    let turn = [0.0, face.unwrap_or(0.0) * PI / 180.0, 0.0];
                    let srt = [1.0, 1.0, 1.0, turn[0], turn[1], turn[2], at[0], at[1], at[2]];
                    b.sep(&mut any, ",");
                    b.s(&format!(
                        "\n  {{\"op\": \"add\", \"hash\": \"0x{:016x}\", \"value\": {{\"Gyaml\": \"{name}\", \
                         \"SRTHash\": {}, \"Translate\": {}",
                        anchor_hash(&self.mod_id, file, r.placement, n),
                        srt_hash(&srt),
                        triple(&at)
                    ));
                    if face.is_some() {
                        b.s(&format!(", \"Rotate\": {}", triple(&turn)));
                    }
                    b.s("}}");
                }
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/anchors-{fi}.json"), b);
            }
        }
    }

    /// The routines' placements: a patch for each map file, each placement made to follow its path's rail and linked
    /// to each place it goes to (the patch applier writes its Rails, Links and MoveRadius from the file as it is).
    fn walk_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>]) {
        for (fi, file) in Self::routine_files(routines).iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: patrols and schedules\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for r in routines.iter().filter(|r| r.file == *file) {
                if let Some(rail) = r.rail {
                    b.sep(&mut any, ",");
                    b.s(&format!("\n  {{\"op\": \"set\", \"hash\": \"{}\", \"rail\": \"{rail}\"}}", r.decl.name));
                }
                // (to its places, and to the door it goes home by)
                let anchors =
                    r.anchors().into_iter().map(|(_, n, _, _)| anchor_hash(&self.mod_id, file, r.placement, n));
                for to in anchors.chain(routine_door(&r.decl.json)) {
                    b.sep(&mut any, ",");
                    b.s(&format!("\n  {{\"op\": \"set\", \"hash\": \"{}\", \"link\": \"0x{to:016x}\"}}", r.decl.name));
                }
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/walk-{fi}.json"), b);
            }
        }
    }

    /// A routine as the ops of its actor's schedule file: its actions in place of the file's, each the game's own
    /// action of its kind (a walk along the rail the placement names: `Wander1`; a place gone to: `Action<n>`, to the
    /// anchor of that number the placement is linked to). One action holds at every hour (`Always`); several each
    /// start at their hour (`Free`, the game's own for a day of many). The names are written as the game's files
    /// have them: the 32-bit hash of each, a uint.
    ///
    /// The same actions go into the default schedule and into each schedule the story's flags turn on, and nothing
    /// else of them is touched: a schedule's `EventEntry` is what the character says when talked to in that state
    /// of the story, and the default's is often not one the player's save can play (a talk of a group that gathers
    /// only by the game's own actions), so a routine that left only the default made a character nobody can talk
    /// to.
    ///
    /// Each action's `Setting` starts from the game's own in that schedule ([`game_setting`]): a soldier keeps his
    /// spear in hand (`EquipmentStateWhenWalk`), a character its talk turns, emotion and balloons. The routine's own
    /// keys go over it ([`action_keys`]): its gait (`MovingAS`), a place's `ArrivalAS` and `IsAlignmentWaitPosition`,
    /// a home's and a bed's.
    ///
    /// A **state** of the mod's is a schedule of its own under its flag, after the story's: of the schedules whose flag
    /// holds, the game takes the last (its own lists go on with the story, and name the more special case later). Its
    /// actions start from the default schedule's, and its `EventEntry` is the default's, copied, so the character
    /// talks as it does.
    fn schedule_ops(&self, r: &Routine<'_>, s: &GameSchedule) -> Vec<String> {
        let mut place = 0;
        let mut ops: Vec<String> = Vec::new();
        let game_of = |k: usize| s.game_actions.get(k).map_or(&[][..], Vec::as_slice);
        if !r.actions.is_empty() {
            let (own, typed) = action_keys(r, &r.actions, &mut place);
            // (each schedule of the file: the default, then the story's in their order; `Some(has actions)`, or `None`
            // for a default the file lacks)
            let mut each: Vec<(String, Option<bool>)> =
                vec![("DefaultSchedule".to_owned(), s.default.then_some(s.actions))];
            each.extend(
                s.conditional.iter().enumerate().map(|(n, has)| (format!("ConditionalSchedule/{n}"), Some(*has))),
            );
            for (k, (at, has)) in each.into_iter().enumerate() {
                let (slots, mut later) = action_slots(&own, game_of(k), &at);
                let (op, path, value) = match has {
                    None => ("add", at.clone(), format!("{{\"ActionSchedule\": [{slots}]}}")),
                    Some(false) => ("add", format!("{at}/ActionSchedule"), format!("[{slots}]")),
                    Some(true) => ("set", format!("{at}/ActionSchedule"), format!("[{slots}]")),
                };
                ops.push(format!("{{\"op\": \"{op}\", \"path\": \"{path}\", \"value\": {value}}}"));
                ops.append(&mut later);
                typed_ops(&mut ops, &at, &typed);
            }
        }
        for (k, state) in r.states.iter().enumerate() {
            let (own, typed) = action_keys(r, &state.actions, &mut place);
            let n = s.conditional.len() + k;
            // (the state goes at the list's end, and the keys after it name it as its last item: whatever other
            // patches did to the list before this one, longer or shorter, they land in this state)
            let at = "ConditionalSchedule/-".to_owned();
            let (slots, mut later) = action_slots(&own, game_of(0), &at);
            let flag = crate::evfl::flag_name(&self.mod_id, state.flag).unwrap_or_default();
            let not = if state.not { ", \"IsReverseCondition\": true" } else { "" };
            let value =
                format!("{{\"ActionSchedule\": [{slots}], \"ConditionFlag\": {}{not}}}", json_str(flag.as_bytes()));
            // (the list made where the file has none; else the state added at its end)
            ops.push(if n == 0 && !s.story_list {
                format!("{{\"op\": \"add\", \"path\": \"ConditionalSchedule\", \"value\": [{value}]}}")
            } else {
                format!("{{\"op\": \"add\", \"path\": \"ConditionalSchedule/-\", \"value\": {value}}}")
            });
            ops.append(&mut later);
            typed_ops(&mut ops, &at, &typed);
            if s.events {
                ops.push(format!(
                    "{{\"op\": \"add\", \"path\": \"{at}/EventEntry\", \"from\": \"DefaultSchedule/EventEntry\"}}"
                ));
            }
        }
        ops
    }

    /// Each of the game's actors with a routine: a keys patch of its schedule file ([`Content::schedule_ops`]). A
    /// mod's own actor's schedule is a component of its pack ([`Content::pack_specs`]).
    fn schedule_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        let mut k = 0;
        for (i, s) in schedules {
            let r = &routines[*i];
            if own_actor(self, r.actor).is_some() {
                continue;
            }
            o.emit(format!("patches/schedule-{k}.json"), schedule_patch_file(self, false, r, s).0);
            k += 1;
        }
    }

    /// The flag list's patch: each flag added.
    fn flags_patch(&self, o: &mut Out<'_>, g: &Game<'_>) {
        let Some(list) = g.game_data_list else { return };
        let mut b = Buf::default();
        let mut any = 0;
        b.s("{\"description\": \"the content stage: new flags\", \"target\": ");
        b.js(list);
        b.s(", \"flags\": [");
        for e in self.decls.iter().filter(|e| e.kind == Kind::Flag) {
            if str_field(&e.json, "kind") == Some("bool64") {
                // (a placement's done flag: a key for each map file it is placed in, as place_patches places it, a
                // child's and an adult's of age "both")
                let Some(pl) = self.decls.iter().find(|p| p.kind == Kind::Place && p.id == e.id) else { continue };
                let (age, layer) = (str_field(&pl.json, "age"), str_field(&pl.json, "layer"));
                let map = str_field(&pl.json, "map").unwrap_or_default();
                for adult in [false, true] {
                    if (adult && age == Some("child")) || (!adult && age == Some("adult")) {
                        continue;
                    }
                    let key = format!("0x{:016x}", place_hash(&self.mod_id, &place_file(map, adult, layer), &pl.id));
                    b.s(if any > 0 { ",\n  " } else { "\n  " });
                    any += 1;
                    flag_op(&mut b, e.src(), &key);
                }
                continue;
            }
            b.s(if any > 0 { ",\n  " } else { "\n  " });
            any += 1;
            flag_op(&mut b, e.src(), &e.name);
        }
        b.s("\n]}\n");
        if any > 0 {
            o.emit("patches/flags.json", b);
        }
    }

    /// A tree of the mod's whose name the value is (a component's value that names a tree: content.tree's result).
    fn tree_named(&self, v: &Json) -> Option<&Decl> {
        let s = v.as_str()?;
        self.decls.iter().find(|e| e.kind == Kind::Tree && e.name == s)
    }

    /// A component change's value: as written, a tree's name made the reference the game reads
    /// (`"Work/AI/Root/<name>.ain"`).
    fn put_value(&self, b: &mut Buf, e: &Decl, v: &Json) {
        match self.tree_named(v) {
            Some(t) => b.s(&format!("\"Work/AI/Root/{}.ain\"", t.name)),
            None => b.s(e.raw(v)),
        }
    }

    /// Each new or changed actor's pack spec (`packs/<name>.txt`) and its component patches.
    fn pack_specs(&self, o: &mut Out<'_>, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        // (a changed actor given only another's sounds changes its sound set, not its pack)
        let sounds_only =
            |e: &Decl| e.kind == Kind::ChangeActor && e.json.get("sounds").is_some() && count(&e.json) == 2;
        for e in self.decls.iter().filter(|e| e.kind.packed() && !sounds_only(e)) {
            self.pack_spec(o, e, routines, schedules);
        }
    }

    /// One new or changed actor's pack spec and its component patches, emitted in the spec's order.
    fn pack_spec(&self, o: &mut Out<'_>, e: &Decl, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        // (a changed game actor: its name and from the same, the pack builder's sign to change it in place)
        let from =
            if e.kind == Kind::ChangeActor { e.name.as_str() } else { str_field(&e.json, "from").unwrap_or_default() };
        let mut spec = format!("longshot content pack 1\nname {}\nfrom {from}\n", e.name);
        let model = self.model_of_decl(o, &e.json);
        let skin = e.json.get("skin").and_then(Json::as_object);
        let mesh = e.json.get("mesh").is_some();
        let (mi, mut trees) = self.component_patches(o, e, &mut spec, model.is_some() || skin.is_some() || mesh);
        // (a prop's physics: its boxes fitted to its mesh when the pack is made)
        if let Some(material) = str_field(&e.json, super::prop::BOX) {
            spec.push_str(&super::prop::box_line(material, &format!("meshes/{}.lsmesh", e.name)));
        }
        // (a routine of this actor's: its schedule a component of its own, a copy of the file the actor it
        // copies names, changed; the pack builder takes that file from the RomFS where the pack has none)
        let routine = schedules.iter().map(|(i, s)| (&routines[*i], s)).find(|(r, _)| r.actor == e.name);
        if let Some((routine, schedule)) = routine.filter(|_| e.kind.is_actor()) {
            schedule_patch(self, o, e, &mut spec, routine, schedule);
        }
        for a in e.json.get("add").and_then(Json::as_array).unwrap_or_default() {
            let r = str_field(a, "ref").unwrap_or_default();
            match str_field(a, "file") {
                Some(file) => spec.push_str(&format!("add-file {r} {file}\n")),
                None => {
                    let from = str_field(a, "from").unwrap_or_default();
                    match a.get("set").filter(|s| count(s) > 0) {
                        None => spec.push_str(&format!("add-from {r} {from}\n")),
                        Some(set) => {
                            spec.push_str(&format!("component-from {r} {from} packs/{}/{r}.json\n", e.name));
                            self.ops_patch(o, e, r, set, &mut trees);
                        }
                    }
                }
            }
        }
        if let Some(h) = e.json.get("holds") {
            holds_spec(o, e, &mut spec, h);
        }
        for r in e.json.get("remove").and_then(Json::as_array).unwrap_or_default() {
            spec.push_str(&format!("remove {}\n", r.as_str().unwrap_or_default()));
        }
        // (each tree a component names, made into the pack: its changes, its member)
        for t in &trees {
            spec.push_str(&format!("tree {} trees/{}.json AI/{}.ainb\n", t.id, t.name, t.name));
        }
        if let Some((mp, mf, game)) = &model {
            self.model_patch(o, e, &mut spec, (mp.as_str(), mf.as_str(), *game), mi);
        }
        Self::animation_patch(o, e, &mut spec);
        if skin.is_some() || mesh {
            self.skin_patch(o, e, &mut spec, skin.unwrap_or_default(), mi);
        }
        o.emit(format!("packs/{}.txt", e.name), Buf(spec.into_bytes()));
    }

    /// The patches of an actor's "params" and "components" (each one's spec line, then its patch), but for the
    /// ModelInfo component when the actor has a model, a skin or a mesh (`model_info_later`): that one's changes,
    /// and the trees the values name (at most 64).
    fn component_patches<'d>(
        &'d self,
        o: &mut Out<'_>,
        e: &'d Decl,
        spec: &mut String,
        model_info_later: bool,
    ) -> (Option<&'d Json>, Vec<&'d Decl>) {
        // (the ModelInfo component's changes, written with the model's names)
        let mut mi: Option<&Json> = None;
        let mut trees: Vec<&Decl> = Vec::new();
        for (l, list) in ["params", "components"].into_iter().enumerate() {
            for (key, m) in e.json.get(list).and_then(Json::as_object).unwrap_or_default() {
                // (params name the reference with "Ref" added when it is left out; components as written, the
                // pack builder trying it then with "Ref")
                let r = if l == 0 && !key.ends_with("Ref") { format!("{key}Ref") } else { key.clone() };
                if model_info_later && ref_stem(key) == "ModelInfo" {
                    mi = Some(m);
                    continue;
                }
                spec.push_str(&format!("component {r} packs/{}/{r}.json\n", e.name));
                self.ops_patch(o, e, &r, m, &mut trees);
            }
        }
        (mi, trees)
    }

    /// The patch of an actor's component `r` (`packs/<name>/<r>.json`): each path of `m` set to its value, and the
    /// trees the values name added to `trees` (at most 64).
    fn ops_patch<'d>(&'d self, o: &mut Out<'_>, e: &Decl, r: &str, m: &Json, trees: &mut Vec<&'d Decl>) {
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [");
        let mut n = 0;
        for (k, v) in m.as_object().unwrap_or_default() {
            p.sep(&mut n, ",");
            p.s("\n  {\"op\": \"set\", \"path\": ");
            p.js(k);
            p.s(", \"value\": ");
            self.put_value(&mut p, e, v);
            p.s("}");
            if let Some(t) = self.tree_named(v)
                && !trees.iter().any(|x| std::ptr::eq(*x, t))
                && trees.len() < 64
            {
                trees.push(t);
            }
        }
        p.s("\n]}\n");
        if n > 0 {
            o.emit(format!("packs/{}/{r}.json", e.name), p);
        }
    }

    /// The ModelInfo component of an actor's model: its model names, and the params' changes of it.
    fn model_patch(
        &self,
        o: &mut Out<'_>,
        e: &Decl,
        spec: &mut String,
        (mp, mf, game): (&str, &str, bool),
        mi: Option<&Json>,
    ) {
        let how = if game { "game-model" } else { "model" };
        spec.push_str(&format!("component ModelInfoRef packs/{}/ModelInfoRef.json\n{how} {mp} {mf}\n", e.name));
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [\n  {\"op\": \"set\", \"path\": \"ModelProjectName\", \"value\": ");
        p.js(mp);
        p.s("},\n  {\"op\": \"set\", \"path\": \"FmdbName\", \"value\": ");
        p.js(mf);
        p.s("}");
        self.model_info_ops(&mut p, e, mi);
        o.emit(format!("packs/{}/ModelInfoRef.json", e.name), p);
    }

    /// The Animation component's AnimationResources: each file's project, the first ones in their order.
    fn animation_patch(o: &mut Out<'_>, e: &Decl, spec: &mut String) {
        let Some((_, anims)) = o.anims.iter().find(|(of, a)| *of == e.name && !a.is_empty()) else { return };
        spec.push_str(&format!("component AnimationRef packs/{}/AnimationRef.json\n", e.name));
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [");
        for (k, (path, a)) in Self::animation_places(anims).into_iter().enumerate() {
            p.s(if k > 0 { "," } else { "" });
            p.s(&format!("\n  {{\"op\": \"add\", \"path\": \"{path}\", \"value\": "));
            Self::animation_entry(&mut p, a, false);
            p.s("}");
            spec.push_str(&format!("anim {}\n", animation_path(&a.project)));
        }
        p.s("\n]}\n");
        o.emit(format!("packs/{}/AnimationRef.json", e.name), p);
    }

    /// A skin's or a mesh's ModelInfo component: its project, the params' changes of it, the mesh's shape and each
    /// texture's image.
    fn skin_patch(&self, o: &mut Out<'_>, e: &Decl, spec: &mut String, skin: &[(String, Json)], mi: Option<&Json>) {
        let project = format!("{}_{}", self.word, e.id);
        spec.push_str(&format!("component ModelInfoRef packs/{}/ModelInfoRef.json\nskin-model {project}\n", e.name));
        if let Some(shape) = e.json.get("mesh").and_then(|m| str_field(m, "shape")) {
            spec.push_str(&format!("mesh {shape} meshes/{}.lsmesh\n", e.name));
        }
        for (k, (texture, m)) in skin.iter().enumerate() {
            spec.push_str(&format!("skin {texture} {} skins/{}/{k}.png\n", skin_format(m), e.name));
        }
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [\n  {\"op\": \"set\", \"path\": \"ModelProjectName\", \"value\": ");
        p.js(&project);
        p.s("}");
        self.model_info_ops(&mut p, e, mi);
        o.emit(format!("packs/{}/ModelInfoRef.json", e.name), p);
    }

    /// The params' changes of the ModelInfo component, after its model's names, and the patch's end. The model's names
    /// win: a change of ModelProjectName or FmdbName is left out, as the pack serves the model under the names the
    /// model, skin or mesh gave it (a skin's and a mesh's model is made under the copied actor's FmdbName).
    fn model_info_ops(&self, p: &mut Buf, e: &Decl, mi: Option<&Json>) {
        for (k, v) in mi.and_then(Json::as_object).unwrap_or_default() {
            if model_field(k).is_some() {
                continue;
            }
            p.s(",\n  {\"op\": \"set\", \"path\": ");
            p.js(k);
            p.s(", \"value\": ");
            self.put_value(p, e, v);
            p.s("}");
        }
        p.s("\n]}\n");
    }

    /// Each tree's changes (`trees/<name>.json`), for the packs of the actors that name it.
    fn tree_specs(&self, o: &mut Out<'_>) {
        for e in self.decls.iter().filter(|e| e.kind == Kind::Tree) {
            let mut b = Buf::default();
            b.s("{\"tree\": 1, \"name\": ");
            b.js(&e.name);
            b.s(", \"from\": ");
            b.js(str_field(&e.json, "from").unwrap_or_default());
            if let Some(add) = e.json.get("add").filter(|a| count(a) > 0) {
                b.s(", \"add\": ");
                b.s(e.raw(add));
            }
            b.s(", \"patch\": ");
            b.s(e.json.get("patch").map_or("[]", |p| e.raw(p)));
            b.s("}\n");
            o.emit(format!("trees/{}.json", e.name), b);
        }
    }

    /// Each alias, the player's own game file the stage copies (`game:<from>`) to `romfs/<to>`. Made after the mod's
    /// other files: a path one of them makes already (a sound's stream, an item's icon, an animation) is that file's,
    /// and the alias is left out.
    fn aliases(&self, o: &mut Out<'_>) {
        for e in self.decls.iter().filter(|e| e.kind == Kind::Alias) {
            let path = format!("romfs/{}", e.name);
            if o.files.iter().any(|f| f.path.eq_ignore_ascii_case(&path)) {
                continue;
            }
            o.copy(path, format!("game:{}", str_field(&e.json, "from").unwrap_or_default()));
        }
    }

    /// The mod's own files the outputs copy (or make by a recipe).
    fn assets(&self, o: &mut Out<'_>) {
        for e in &self.decls {
            if e.kind.packed() {
                if let Some(file) = e.json.get("mesh").and_then(|m| str_field(m, "file")) {
                    o.copy(format!("meshes/{}.lsmesh", e.name), file);
                }
                // (a skin's images, for the pack's step)
                for (k, (_, m)) in e.json.get("skin").and_then(Json::as_object).unwrap_or_default().iter().enumerate() {
                    let file = skin_file(m).unwrap_or_default();
                    match super::prop::flat_png(file) {
                        // (a prop's texture it left out: a flat image)
                        Some(png) => o.emit(format!("skins/{}/{k}.png", e.name), Buf(png)),
                        None => o.copy(format!("skins/{}/{k}.png", e.name), file),
                    }
                }
                // (a plain .anim.bfres made a frame: "zs:<file>")
                let anims = o.anims.iter().find(|(of, _)| *of == e.name).map(|(_, a)| a.clone()).unwrap_or_default();
                for a in anims {
                    let Some(f) = a.file else { continue };
                    let from = if f.ends_with(".zs") { f.to_owned() } else { format!("zs:{f}") };
                    o.copy(format!("romfs/{}", animation_path(&a.project)), from);
                }
            }
            match e.kind {
                Kind::Sound => {
                    // (the mod's sound made the game's stream: "bwav:<loop>:<file>")
                    o.copy(format!("romfs/Sound/Resource/Stream/{}.bwav", e.name), sound_from(e));
                }
                Kind::Item => {
                    if let Some(icon) = e.json.get("icon") {
                        // (the icon and its shadow, each a PNG made a BNTX named as its file)
                        let (main, shadow) = (icon_file(icon, false), icon_file(icon, true));
                        o.copy(
                            format!("romfs/UI/Tex/Icon/{}.bntx.zs", e.name),
                            format!("bntx:bc7-srgb:{}", main.unwrap_or_default()),
                        );
                        o.copy(
                            format!("romfs/UI/Tex/IconSh/{}_Sh.bntx.zs", e.name),
                            format!("bntx:bc7-srgb:{}", shadow.unwrap_or_default()),
                        );
                    }
                }
                Kind::Model => {
                    o.copy(
                        format!("romfs/Model/{0}.{0}.bfres.zs", e.name),
                        str_field(&e.json, "file").unwrap_or_default(),
                    );
                    for t in e.json.get("textures").and_then(Json::as_array).unwrap_or_default() {
                        // (a PNG made a BNTX: "bntx:<format>:<file>")
                        let f = model_texture_file(t).unwrap_or_default();
                        let name = super::cut(texture_name_of(f), 250);
                        let from = if f.ends_with(".png") { model_png_from(t, f) } else { f.to_owned() };
                        o.copy(format!("romfs/Tex/{name}.bntx.zs"), from);
                    }
                }
                _ => {}
            }
        }
    }

    /// The pause menu's slots: each item's "slot" as an add to the actors of the slot that has its "with" (the table's
    /// lists of dictionaries, each with an "Actor" list of alternatives, the first holding an ActorShort of that name),
    /// a copy of that alternative with the item's name for its ActorShort (its strings and switches). `None` when no
    /// item has a slot.
    fn pouch_patch(&self, g: &Game<'_>) -> Result<Option<Buf>, OutputError> {
        let mut out = Buf::default();
        let mut table: Option<Node> = None;
        let mut any = 0;
        for e in self.decls.iter().filter(|e| e.kind == Kind::Item) {
            let Some(slot) = e.json.get("slot") else { continue };
            let independent = str_field(slot, "id");
            let with = str_field(slot, "with").or_else(|| str_field(&e.json, "from")).unwrap_or_default();
            if table.is_none() {
                let bytes = g.pouch_table.zip(g.files).and_then(|(t, f)| f.file(t));
                let root =
                    bytes.and_then(|b| Document::read(&b).ok()).and_then(|d| d.root).filter(|r| r.as_dict().is_some());
                let Some(root) = root else {
                    return Err(OutputError::NoPouchTable {
                        item: e.name.clone(),
                        table: g.pouch_table.unwrap_or("UI/Pouch/PouchTable").to_owned(),
                    });
                };
                table = Some(root);
                out.s("{\"description\": \"the content stage: pause-menu slots\", \"target\": ");
                out.js(g.pouch_table.unwrap_or_default());
                out.s(", \"ops\": [");
            }
            let root = table
                .as_ref()
                .and_then(Node::as_dict)
                .ok_or_else(|| OutputError::NoSlot { item: e.name.clone(), with: with.to_owned() })?;
            // (the table's lists in their keys' order, each slot, each alternative)
            let found = root.iter().find_map(|(list, arr)| {
                if independent.is_some() && list != b"ItemArray" {
                    return None;
                }
                arr.as_array()?.iter().enumerate().find_map(|(s, sl)| {
                    let alts = sl.get("Actor")?.as_array()?;
                    alts.iter()
                        .find(|a| a.get("ActorShort").and_then(Node::as_bytes) == Some(with.as_bytes()))
                        .map(|a| (list, s, a))
                })
            });
            let Some((list, at, alt)) = found else {
                return Err(OutputError::NoSlot { item: e.name.clone(), with: with.to_owned() });
            };
            out.s(if any > 0 { ",\n  " } else { "\n  " });
            any += 1;
            out.s("{\"op\": \"add\", \"path\": \"");
            // (the list's key as a JSON pointer's part: ~0 a '~', ~1 a '/')
            for &ch in list {
                match ch {
                    b'~' => out.s("~0"),
                    b'/' => out.s("~1"),
                    c => out.0.push(c),
                }
            }
            if let Some(id) = independent {
                // Keep the native row indices and upgrade alternatives intact.
                // The shortcut can list the item before its pause pane exists.
                out.s("/-\", \"value\": {\"BtnName\": ");
                out.js(&format!("Pa_{}_{id}", self.word));
                out.s(", \"Actor\": [{\"ActorShort\": ");
                out.js(&e.name);
                if let Some(model) = alt.get("PouchActorShort").and_then(Node::as_bytes) {
                    out.s(", \"PouchActorShort\": ");
                    out.jstr(model);
                }
                out.s(", \"IsUsableAdult\": true, \"IsUsableChild\": true}]}}");
                continue;
            }
            out.s(&format!("/{at}/Actor/-\", \"value\": {{"));
            let mut f = 0;
            for (k, v) in alt.as_dict().map(|d| d.iter().collect::<Vec<_>>()).unwrap_or_default() {
                let name = k == b"ActorShort";
                if !name && !matches!(v, Node::String(_) | Node::Bool(_)) {
                    continue;
                }
                if f > 0 {
                    out.s(", ");
                }
                f += 1;
                out.jstr(k);
                out.s(": ");
                match v {
                    _ if name => out.js(&e.name),
                    Node::String(s) => out.jstr(s),
                    Node::Bool(b) => out.s(if *b { "true" } else { "false" }),
                    _ => {}
                }
            }
            out.s("}}");
        }
        if any == 0 {
            return Ok(None);
        }
        out.s("\n]}\n");
        Ok(Some(out))
    }
}

/// How a patch of [`Parts`] ends, after its last op.
const PATCH_END: &str = "\n]}\n";
/// Placements of one patch, at most (under [`crate::patch::OPS`]).
const PLACEMENTS: usize = 1500;
/// Changes, texts or paths of one patch, at most.
const PATCH_OPS: usize = 5000;
/// Bytes of one patch of [`Parts`], at most: a part ends before the op that would pass it, so only one op alone, of a
/// declaration of at most [`super::DEF_MAX`], can make a longer one.
const PATCH_BYTES: usize = 900 << 10;
// (either way a patch the loader reads: a value is written at most three times as long as declared, an op's own keys and
// the patch's around it are well under 4 KiB, and a path's op is under 512 bytes for each of its points)
const _: () = assert!(PATCH_OPS < crate::patch::OPS && PLACEMENTS < crate::patch::OPS);
const _: () = assert!(PATCH_BYTES < crate::patch::MAX && 3 * super::DEF_MAX + 4096 < crate::patch::MAX);
const _: () = assert!(super::PATH_POINTS * 512 + 4096 < crate::patch::MAX);

/// The actors' "range", read against the game's own row: the distances a row ends up with are the game's (or the
/// copied actor's), the actor's own `rows` over them, and its range over those, and its files are read (`LoadRadius`)
/// no sooner than it is active and drawn (`CalcRadius`, `DisplayRadius`). A declaration alone cannot see what the row
/// has already. Rows the game's table lacks, or a game with no table to read, are not checked.
impl Content {
    fn ranges_ok(&self, g: &Game<'_>) -> Result<(), OutputError> {
        let (Some(files), Some(path)) = (g.files.filter(|f| f.reads_files()), g.actor_info) else { return Ok(()) };
        let mut table = None;
        for e in self
            .decls
            .iter()
            .filter(|e| (e.kind.is_actor() || e.kind == Kind::ChangeActor) && e.json.get("range").is_some())
        {
            let base = if e.kind == Kind::ChangeActor { Some(e.name.as_str()) } else { str_field(&e.json, "from") };
            let Some(base) = base.filter(|b| !names_a_word(b)) else { continue };
            let doc = table.get_or_insert_with(|| files.file(path).and_then(|b| Document::read(&b).ok()));
            let Some(row) = doc.as_ref().and_then(|d| d.root.as_ref()).and_then(Node::as_array).and_then(|rows| {
                rows.iter().find(|r| r.get("__RowId").and_then(Node::as_bytes) == Some(base.as_bytes()))
            }) else {
                continue;
            };
            let mut now: Vec<Option<f64>> = RANGE_KEYS.iter().map(|k| row.get(k).and_then(Node::as_f64)).collect();
            // (the actor's own rows over the game's: a leading slash is the same path, and a relative value, `$add`,
            // `$mul` or `$atLeast`, changes the row's)
            let own = e.json.get("rows").and_then(|r| r.get("ActorInfo")).and_then(Json::as_object);
            for (k, v) in own.unwrap_or_default() {
                if let Some(i) = RANGE_KEYS.iter().position(|r| *r == k.trim_start_matches('/')) {
                    let rel = |op: &str| v.get(op).and_then(Json::as_f64);
                    now[i] = match (rel("$add"), rel("$mul"), rel("$atLeast")) {
                        (Some(a), ..) => now[i].map(|n| n + a),
                        (_, Some(m), _) => now[i].map(|n| n * m),
                        (.., Some(l)) => now[i].map(|n| n.max(l)),
                        _ => v.as_f64().or(now[i]),
                    };
                }
            }
            for (slot, n) in now.iter_mut().zip(range_of(&e.json)) {
                *slot = n.or(*slot);
            }
            if let [Some(active), Some(drawn), Some(loaded)] = now[..]
                && active.max(drawn) > loaded
            {
                let why = format!(
                    "its row ends with CalcRadius {active}, DisplayRadius {drawn} and LoadRadius {loaded}: its files are read (LoadRadius) before it is active and drawn; give \"range\" all of active, drawn and loaded"
                );
                return Err(OutputError::Range { actor: e.name.clone(), why });
            }
        }
        Ok(())
    }
}

/// One of a routine's actions as its item writes it, the game's `Setting` aside ([`action_slots`]): whether it is a walk
/// (which of the game's actions its `Setting` starts from, [`game_setting`]), its own `Setting` keys, and the item's
/// keys beside its `Setting` (JSON, each after a comma).
type OwnAction = (bool, Vec<OwnKey>, String);

/// A list of a routine's actions as their own parts of an `ActionSchedule`'s items ([`OwnAction`]), and the typed keys
/// of each item (its number, the key, the value): a uint cannot be told from an int in an item's own JSON. `place`
/// counts the places gone to, over every list of the routine.
fn action_keys(
    r: &Routine<'_>,
    actions: &[Action<'_>],
    place: &mut usize,
) -> (Vec<OwnAction>, Vec<(usize, &'static str, u32)>) {
    let many = actions.len() > 1;
    let mut own = Vec::new();
    let mut typed: Vec<(usize, &'static str, u32)> = Vec::new();
    for (i, a) in actions.iter().enumerate() {
        let run = a.run.then(|| ("MovingAS", json_str(b"Run"), "string", false));
        // (the game's own walk waits at a talk; a place's turns from close by: when the game's has none)
        let close = ("IsTurnToTargetFromVeryClose", "false".to_owned(), "bool", true);
        let align = ("IsAlignmentWaitPosition", "true".to_owned(), "bool", false);
        let arrival = a.animation.map(|n| ("ArrivalAS", json_str(n.as_bytes()), "string", false));
        let mut keys = Vec::new();
        let mut item = if a.warp { ", \"IsWarpToActionPos\": true".to_owned() } else { String::new() };
        let walk = a.go.is_none() && !a.home && !a.sleep;
        let kind = if a.go.is_some() {
            *place += 1;
            keys.extend(arrival);
            if a.face.is_some() {
                keys.push(align);
            }
            keys.extend(run);
            keys.push(close);
            format!("Action{place}")
        } else if a.home {
            keys.push(align);
            keys.extend(run);
            keys.push(close);
            SCHEDULE_HOME.to_owned()
        } else if a.sleep {
            // (as the game's sleepers: nobody wakes them, and a talk leaves them asleep)
            let in_bed = r.decl.json.get("bed").and_then(|b| b.get("inBed")).and_then(Json::as_bool) == Some(true);
            keys.extend(arrival);
            keys.push(("CanAwake", "false".to_owned(), "bool", false));
            keys.push(("EventContinueArrivalAS", "true".to_owned(), "bool", false));
            keys.push(align);
            keys.push(("IsSleepInBed", in_bed.to_string(), "bool", false));
            keys.extend(run);
            keys.push(("IsTurnToTargetFromVeryClose", "false".to_owned(), "bool", false));
            keys.push(("IsTurnToTerror", "false".to_owned(), "bool", false));
            item.insert_str(0, ", \"UnableReachWhenNearPlayer\": false");
            SCHEDULE_SLEEP.to_owned()
        } else {
            keys.push(close);
            keys.extend(run);
            keys.push(("WaitMovePostTalkTime", "0".to_owned(), "int", true));
            SCHEDULE_WANDER.to_owned()
        };
        // (what it holds: both states are the action's own keys, so they replace the game's own of the schedule it
        // starts from: a soldier's walk that already says `Hold` is not given the key twice)
        if let Some(holds) = a.holds {
            let state = crate::patch::flag_hash(if holds { HELD } else { PUT_AWAY }).to_string();
            keys.push(("EquipmentStateWhenWait", state.clone(), "uint", false));
            keys.push(("EquipmentStateWhenWalk", state, "uint", false));
        }
        own.push((walk, keys, item));
        let division = if many { SCHEDULE_FREE } else { SCHEDULE_ALWAYS };
        typed.push((i, "ActionTimeDivision", crate::patch::flag_hash(division.as_bytes())));
        typed.push((i, "ActionType", crate::patch::flag_hash(kind.as_bytes())));
        if let Some((hour, minute)) = a.at.filter(|_| many) {
            typed.push((i, "StartTime", hour));
            typed.push((i, "StartTime_Minutes", minute));
        }
    }
    (own, typed)
}

/// A routine's actions ([`action_keys`]) as the items of the `ActionSchedule` at `at`: each `Setting` the game's
/// (`game`: that schedule's actions, [`game_setting`]) with the action's own keys over it. A value whose type the JSON
/// tells (a bool, a string, an int, a null) is written in the list; the others (most of the game's, U32 hashes) come
/// back as ops that add them after it, with their type.
fn action_slots(own: &[OwnAction], game: &[GameAction], at: &str) -> (String, Vec<String>) {
    let mut slots = Vec::new();
    let mut later = Vec::new();
    for (i, (walk, keys, item)) in own.iter().enumerate() {
        let mut setting = game_setting(game, *walk);
        setting.retain(|(key, _, _)| !keys.iter().any(|(k, _, _, weak)| !weak && k == key));
        for (key, v, t, weak) in keys {
            if !(*weak && setting.iter().any(|(k, _, _)| k == key)) {
                setting.push(((*key).to_owned(), v.clone(), *t));
            }
        }
        let mut b = Buf::default();
        b.s("{\"Setting\": {");
        let mut any = 0;
        for (key, v, t) in setting {
            if matches!(t, "bool" | "string" | "int" | "null") {
                b.sep(&mut any, ", ");
                b.js(&key);
                b.s(&format!(": {v}"));
            } else if !key.is_empty() {
                // (an empty key has no path: a typed value under one stays out)
                let key = key.replace('~', "~0").replace('/', "~1");
                let path = json_str(format!("{at}/ActionSchedule/{i}/Setting/{key}").as_bytes());
                later.push(format!("{{\"op\": \"add\", \"path\": {path}, \"value\": {v}, \"type\": \"{t}\"}}"));
            }
        }
        b.s("}");
        b.s(item);
        b.s("}");
        slots.push(String::from_utf8_lossy(&b.0).into_owned());
    }
    (slots.join(", "), later)
}

/// The typed keys of a schedule's actions ([`action_list`]) as ops, `at` the schedule's path.
fn typed_ops(ops: &mut Vec<String>, at: &str, typed: &[(usize, &'static str, u32)]) {
    for (i, key, value) in typed {
        ops.push(format!(
            "{{\"op\": \"add\", \"path\": \"{at}/ActionSchedule/{i}/{key}\", \"value\": {value}, \"type\": \"uint\"}}"
        ));
    }
}

/// The fields of an actor's row that its own fields give (`name`, `range`), and their values as JSON.
fn kit_rows(e: &Decl, table: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let name = e.json.get("name").filter(|_| e.kind == Kind::Actor);
    if table == "ActorInfo" {
        // (whose `<actor>_Name` text is shown: many of the game's say another's)
        if name.is_some_and(|n| *n != Json::Bool(false)) {
            out.push(("ActorName", json_str(e.name.as_bytes())));
        }
        let range = RANGE_KEYS.into_iter().zip(range_of(&e.json));
        out.extend(range.filter_map(|(k, n)| Some((k, format!("{:?}", n?)))));
    } else if table == "GameActorInfo"
        && let Some(n) = name
    {
        out.push(("HasSpeakerName", (*n != Json::Bool(false)).to_string()));
    }
    out
}

/// What an actor holds: another actor's EquipmentUser component, or the plainest one's with an actor for each hand.
fn holds_spec(o: &mut Out<'_>, e: &Decl, spec: &mut String, h: &Json) {
    const REF: &str = "EquipmentUserRef";
    if let Some(from) = str_field(h, "from") {
        spec.push_str(&format!("add-from {REF} {from}\n"));
        return;
    }
    spec.push_str(&format!("component-from {REF} {HOLDER} packs/{}/{REF}.json\n", e.name));
    let mut p = Buf::default();
    p.s("{\"target\": \"component\", \"ops\": [");
    for (k, (path, actor)) in HANDS.into_iter().zip(holds_hands(h)).enumerate() {
        p.s(if k > 0 { "," } else { "" });
        p.s(&format!("\n  {{\"op\": \"set\", \"path\": \"{path}\", \"value\": \"{actor}\"}}"));
    }
    p.s("\n]}\n");
    o.emit(format!("packs/{}/{REF}.json", e.name), p);
}

/// A routine's schedule as an actor's own AIScheduleRef component: its spec line and its patch.
fn schedule_patch(
    c: &Content,
    o: &mut Out<'_>,
    e: &Decl,
    spec: &mut String,
    routine: &Routine<'_>,
    schedule: &GameSchedule,
) {
    spec.push_str(&format!("component AIScheduleRef packs/{}/AIScheduleRef.json\n", e.name));
    o.emit(format!("packs/{}/AIScheduleRef.json", e.name), schedule_patch_file(c, true, routine, schedule).0);
}

/// A routine's schedule as the patch file the stage writes, and its ops' count: a keys patch of the game actor's
/// schedule file, or (`own`: a mod's own actor) the ops of its pack's AIScheduleRef component
/// ([`Content::schedule_ops`]).
fn schedule_patch_file(c: &Content, own: bool, r: &Routine<'_>, s: &GameSchedule) -> (Buf, usize) {
    let mut b = Buf::default();
    if own {
        b.s("{\"target\": \"component\", \"ops\": [");
    } else {
        b.s(&format!(
            "{{\"description\": \"the content stage: the {} of {}\", \"target\": ",
            r.decl.kind.name(),
            r.actor
        ));
        b.js(&s.file);
        b.s(", \"ops\": [");
    }
    let ops = c.schedule_ops(r, s);
    for (n, op) in ops.iter().enumerate() {
        b.s(if n > 0 { ",\n  " } else { "\n  " });
        b.s(op);
    }
    b.s("\n]}\n");
    (b, ops.len())
}

/// A patrol or a schedule: who walks, in which map file, and what it does through the day.
struct Routine<'a> {
    /// Its declaration, named by the placement's id.
    decl: &'a Decl,
    /// The actor placed there: the game's, or the mod's own (its game name).
    actor: &'a str,
    /// The placement's id.
    placement: u64,
    /// The map file of the placement, the rail and the places gone to.
    file: String,
    /// The path walked (its id, its rail's), if any action walks.
    rail: Option<&'a str>,
    /// Its actions, in their order (none: the actor's own day stays, but for its states).
    actions: Vec<Action<'a>>,
    /// Its states, in their order.
    states: Vec<State<'a>>,
}

impl<'a> Routine<'a> {
    /// The actions that go to a place, each with its number among them from 1: the number of its anchor
    /// (`AnchorAction<n>`) and of the schedule's action that goes there (`Action<n>`).
    fn places(&self) -> impl Iterator<Item = (usize, &Action<'a>)> {
        self.all_actions().filter(|a| a.go.is_some()).enumerate().map(|(k, a)| (k + 1, a))
    }

    /// Its actions, then its states'.
    fn all_actions(&self) -> impl Iterator<Item = &Action<'a>> {
        self.actions.iter().chain(self.states.iter().flat_map(|s| &s.actions))
    }

    /// The placements of the stage's own it is linked to: each place's anchor (the game's name for it, the number its
    /// id is made of, where, and the way it faces), its home's and its bed's.
    fn anchors(&self) -> Vec<(String, usize, [f64; 3], Option<f64>)> {
        let mut out: Vec<_> =
            self.places().filter_map(|(n, a)| Some((format!("AnchorAction{n}"), n, a.go?, a.face))).collect();
        for (key, name, n) in [("home", "AnchorGoBackHome", 90), ("bed", "AnchorSleep", 91)] {
            if let Some((at, face)) = routine_spot(&self.decl.json, key) {
                out.push((name.to_owned(), n, at, face));
            }
        }
        out
    }
}

/// The schedule's time division that holds at every hour, as the game's schedules name it (its hash is what the
/// file has: 3710534274).
const SCHEDULE_ALWAYS: &str = "Always";
/// The time division of a day of several actions, each from its start time (2456755292).
const SCHEDULE_FREE: &str = "Free";
/// The schedule's action of walking the Guide rail the placement names (1644798398).
const SCHEDULE_WANDER: &str = "Wander1";
/// The schedule's action of going home, to the `AnchorGoBackHome` the placement is linked to (1492167251).
const SCHEDULE_HOME: &str = "GoBackHome";
/// The schedule's action of sleeping, at the `AnchorSleep` the placement is linked to (3228979970).
const SCHEDULE_SLEEP: &str = "Sleep1";
/// The state of what a character holds, as the game's schedules name it: in its hands (1627154745)...
const HELD: &[u8] = b"Hold";
/// ... and out of sight (337902969).
const PUT_AWAY: &[u8] = b"Invisible";
/// The actor whose EquipmentUser is copied for `holds: { right, left }`: the game's plainest, a hand of each side
/// (`Weapon_R`, `Weapon_L`) and no offsets.
const HOLDER: &str = "Npc_Hylia_Dampe_001";
/// Where the blackboard table of every one of the game's 130 people with an EquipmentUser has the actors of the right
/// and the left hand (`EquipmentUser_Accessory1` and `2`, of ten strings always in one order).
const HANDS: [&str; 2] = [
    "BlackboardTableRef/BlackboardParamStringArray/6/InitValConverted",
    "BlackboardTableRef/BlackboardParamStringArray/7/InitValConverted",
];

/// The `Setting` keys of the game's action that are that action's, not the character's: how it moves there and
/// whether it runs (a routine's gait is its own), what it does at the game's place, its sleep, its gathering, its
/// rain. They stay out of a routine's action.
const ACTION_KEYS: [&str; 12] = [
    "ArrivalAS",
    "CanAwake",
    "ChaseAS",
    "EventContinueArrivalAS",
    "IsAlignmentWaitPosition",
    "IsChase",
    "IsFlyMove",
    "IsForceArrived",
    "IsSleepInBed",
    "MovingAS",
    "MovingUpperAS",
    "WaitArrivalAS",
];
/// Prefixes of more such keys (`GatheringStateType`, `RainyMovingAS`, ...).
const ACTION_KEY_PREFIXES: [&str; 2] = ["Gathering", "Rainy"];
/// Keys of the posture an action holds (seated, asleep): kept only from the game's action of the same kind.
const POSTURE_KEYS: [&str; 2] = ["PostureTypeWhenWait", "PostureTypeWhenWalk"];

/// One of a routine's action's own `Setting` keys: its name, its value as JSON, its type as a patch names it, and
/// whether it is only for when the game's action has none.
type OwnKey = (&'static str, String, &'static str, bool);

/// Whether an action's kind (the hash of its `ActionType`) is `<stem><n>`, the game's `Wander1`... or `Action1`...
fn kind_is(kind: u32, stem: &str) -> bool {
    (1..=32).any(|n| crate::patch::flag_hash(format!("{stem}{n}").as_bytes()) == kind)
}

/// A routine's action's `Setting` as the game's schedule (its `actions`) has the character's: from the game's first
/// action of the same kind (a walk's from a `Wander<n>`, a place's from an `Action<n>`), else from its first, without
/// the keys that are that action's ([`ACTION_KEYS`]; a posture too from an action of another kind). Each key's value
/// as JSON, with its type as a patch names it.
fn game_setting(actions: &[GameAction], walk: bool) -> Vec<(String, String, &'static str)> {
    let stem = if walk { "Wander" } else { "Action" };
    let same = actions.iter().find(|a| kind_is(a.kind, stem));
    let Some(base) = same.or(actions.first()) else { return Vec::new() };
    base.setting
        .iter()
        .filter(|(k, _)| {
            !ACTION_KEYS.contains(&k.as_str())
                && !ACTION_KEY_PREFIXES.iter().any(|p| k.starts_with(p))
                && (same.is_some() || !POSTURE_KEYS.contains(&k.as_str()))
        })
        .filter_map(|(k, v)| {
            let (json, ty) = match v {
                Node::Bool(b) => (b.to_string(), "bool"),
                Node::Int(n) => (n.to_string(), "int"),
                Node::UInt(n) => (n.to_string(), "uint"),
                Node::Int64(n) => (n.to_string(), "int64"),
                Node::UInt64(n) => (n.to_string(), "uint64"),
                // (a float's exact value as a double, which reads back to the same float: 9 digits can round
                // f32::MAX past a float's range)
                Node::Float(x) if x.is_finite() => (format!("{:?}", f64::from(*x)), "float"),
                Node::Double(x) if x.is_finite() => (format!("{x:?}"), "double"),
                // (a string that is not UTF-8 cannot be a patch's: it stays out, never rewritten)
                Node::String(t) => (json_str(std::str::from_utf8(t).ok()?.as_bytes()), "string"),
                Node::Null => ("null".to_owned(), "null"),
                _ => return None,
            };
            Some((k.clone(), json, ty))
        })
        .collect()
}

/// How a model's PNG texture is made (the output's recipe `bntx:<format>:<file>`): bc7 or rgba8, sRGB (colour, the
/// default) or unorm.
fn model_png_from(t: &Json, file: &str) -> String {
    let obj = t.as_object().is_some();
    let format = if obj { str_field(t, "format") } else { None }.unwrap_or("bc7");
    let space = if obj && t.get("srgb") == Some(&Json::Bool(false)) { "unorm" } else { "srgb" };
    format!("bntx:{format}-{space}:{file}")
}

/// A sound's recipe: `bwav:<loop>:<file>`, the loop "game" (as the stream it replaces), "none", or the sample (at
/// 48 kHz) it starts at.
fn sound_from(e: &Decl) -> String {
    let how = match (e.json.get("loop"), e.json.get("loopStart").and_then(Json::as_f64)) {
        (_, Some(start)) => format!("{}", (start * 48000.0 + 0.5) as i64),
        (Some(l), None) => (if l == &Json::Bool(true) { "0" } else { "none" }).to_owned(),
        (None, None) => "game".to_owned(),
    };
    format!("bwav:{how}:{}", str_field(&e.json, "file").unwrap_or_default())
}

/// The game's SRTHash of a placement is not known (docs/dev/reference/content.md): this is the FNV-1a 32 of its scale,
/// rotation and position as floats' bytes.
fn srt_hash(v: &[f64; 9]) -> u32 {
    v.iter().fold(crate::fnv::SEED32, |h, x| crate::fnv::mix32(h, &(*x as f32).to_le_bytes()))
}

/// Three numbers of a list (scaled), the missing ones `dflt`.
fn numbers(v: Option<&Json>, scale: f64, dflt: f64) -> [f64; 3] {
    let mut out = [dflt; 3];
    for (o, m) in out.iter_mut().zip(v.and_then(Json::as_array).unwrap_or_default()) {
        *o = m.as_f64().unwrap_or(0.0) * scale;
    }
    out
}

fn triple(v: &[f64; 3]) -> String {
    format!("[{}, {}, {}]", fmt_g(v[0], 9), fmt_g(v[1], 9), fmt_g(v[2], 9))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_srt_hash_stays_fnv_1a() {
        assert_eq!(srt_hash(&[1.0, 1.0, 1.0, 0.0, 90.0, 0.0, 10.0, -5.5, 3.25]), 0xdb57_5295);
    }

    #[test]
    fn numbers_as_printf_writes_them() {
        assert_eq!(fmt_g(1.0, 9), "1");
        assert_eq!(fmt_g(-2.5, 9), "-2.5");
        assert_eq!(fmt_g(0.1, 9), "0.1");
        assert_eq!(fmt_g(1.0 / 3.0, 9), "0.333333333");
        assert_eq!(fmt_g(123_456_789.0, 9), "123456789");
        assert_eq!(fmt_g(1_234_567_890.0, 9), "1.23456789e+09");
        assert_eq!(fmt_g(0.000_012_5, 9), "1.25e-05");
        assert_eq!(fmt_g(0.0001, 9), "0.0001");
        assert_eq!(fmt_g(-0.0, 9), "-0");
        assert_eq!(fmt_g(90.0 * PI / 180.0, 9), "1.57079633");
    }

    #[test]
    fn strings_as_the_c_escaped_them() {
        assert_eq!(json_str(b"a\"b\\c\nd\te\x01"), "\"a\\\"b\\\\c\\nd\\u0009e\\u0001\"");
        assert_eq!(json_str("é".as_bytes()), "\"é\"");
    }

    #[test]
    fn language_keys() {
        assert_eq!(lang_keys("Mals/USen.Product.1.sarc.zs", "EUfr"), ["USen", "en", "EUfr", "fr", "en"]);
        assert_eq!(lang_keys("Mals/CNzh.Product.1.sarc.zs", ""), ["CNzh", "zh-Hans", "", "", "en"]);
        let v = crate::json::parse(br#"{"fr": "Bonjour", "en": "Hello"}"#).unwrap();
        assert_eq!(text_for(Some(&v), "Mals/USen.Product.1.sarc.zs", ""), Some("Hello"));
        assert_eq!(text_for(Some(&v), "Mals/EUfr.Product.1.sarc.zs", ""), Some("Bonjour"));
        assert_eq!(text_for(Some(&v), "Mals/JPja.Product.1.sarc.zs", ""), Some("Hello"));
        let only_de = crate::json::parse(br#"{"de": "Hallo"}"#).unwrap();
        assert_eq!(text_for(Some(&only_de), "Mals/USen.Product.1.sarc.zs", ""), Some("Hallo"), "its first");
    }

    #[test]
    fn a_placement_and_its_patch() {
        let mut c = Content::new("local/seven-rupee", "USen");
        let id = c.declare("place", br#"{"id": "Pot", "map": "Field", "actor": "Obj_Jar", "position": [1, 2, 3]}"#);
        let id = id.unwrap();
        let out = c.outputs(&Game::default()).unwrap();
        let place = out.iter().find(|o| o.path == "patches/place-0.json").unwrap();
        let OutputFile::Bytes(b) = &place.file else { panic!("a file") };
        let text = String::from_utf8(b.clone()).unwrap();
        assert!(text.contains(&format!("\"hash\": \"{id}\"")), "the child's file's hash is the declaration's: {text}");
        assert!(text.contains("\"Translate\": [1, 2, 3]"), "{text}");
        assert!(!text.contains("Bakeable"), "{text}");
        assert_eq!(out.last().unwrap().path, "plan.json");
    }

    #[test]
    fn late_item_names_keep_existing_pouch_rows_in_place() {
        // Keep the last two existing rows at indices 254 and 255 when a new pickup joins the table.
        let mut c = Content::new("local/fruit", "USen");
        // Exercise the original sorting path on versions that predate the option.
        let name = match c.declare("item", br#"{"id":"Gem","from":"Obj_Fruit","lateName":true,"name":"Gem"}"#) {
            Ok(name) => name,
            Err(crate::plan::DeclareError::Invalid { why })
                if why == "an item has the field \"lateName\", which it does not take" =>
            {
                c.declare("item", br#"{"id":"Gem","from":"Obj_Fruit","name":"Gem"}"#).unwrap()
            }
            Err(err) => panic!("{err:?}"),
        };
        let place = format!(r#"{{"id":"Drop","map":"Field","actor":"{name}","position":[0,0,0]}}"#);
        c.declare("place", place.as_bytes()).unwrap();
        let saved = Content::from_plan("local/fruit", "USen", c.plan().as_bytes()).unwrap();
        assert_eq!(saved.entry(0).unwrap().name, name);

        let game = Game {
            actor_info: Some("RSDB/ActorInfo.Product.1.rstbl.byml.zs"),
            game_actor_info: Some("RSDB/GameActorInfo.Product.1.rstbl.byml.zs"),
            pouch_actor_info: Some("RSDB/PouchActorInfo.Product.1.rstbl.byml.zs"),
            mals: &["Mals/USen.Product.1.sarc.zs"],
            ..Game::default()
        };
        let out = saved.outputs(&game).unwrap();
        let spec = output(&out, &format!("packs/{name}.txt"));
        assert_eq!(crate::pack::names(spec), Some((name.clone(), "Obj_Fruit".to_owned())));
        let text = String::from_utf8_lossy(output(&out, "patches/texts-USen-0.json"));
        for suffix in ["Name", "Caption", "GetCaption", "GetMessage"] {
            assert!(text.contains(&format!("\"{name}_{suffix}\"")), "{text}");
        }
        assert!(String::from_utf8_lossy(output(&out, "patches/place-0.json")).contains(&name));

        let row = |id: &str| dict(vec![("__RowId", Node::string(id)), ("ActorName", Node::string(id))]);
        let mut rows: Vec<_> = (0..253).map(|i| row(&format!("A{i:03}"))).collect();
        rows.extend([row("Obj_Fruit"), row("Pouch_A"), row("Pouch_B")]);
        let mut legacy = Content::new("local/fruit", "USen");
        legacy.declare("item", br#"{"id":"Gem","from":"Obj_Fruit"}"#).unwrap();
        let mut shifted = byml(Node::Array(rows.clone()));
        applied(&mut shifted, output(&legacy.outputs(&game).unwrap(), "patches/rows-PouchActorInfo.json"));
        let root = shifted.root.unwrap();
        assert_eq!(&root.as_array().unwrap()[255..], &rows[254..]);

        for table in ["PouchActorInfo", "GameActorInfo", "ActorInfo"] {
            let mut doc = byml(Node::Array(rows.clone()));
            applied(&mut doc, output(&out, &format!("patches/rows-{table}.json")));
            let added = doc.root.unwrap();
            let after = added.as_array().unwrap();
            assert_eq!(after.len(), 257);
            let index = |id: &str| after.iter().position(|r| r == &row(id)).unwrap();
            assert_eq!((index("Pouch_A"), index("Pouch_B")), (254, 255), "{table}: existing rows moved");
            assert_eq!(&after[..256], rows.as_slice());
            assert_eq!(after[256], row(&name));
        }
        assert_eq!(name, format!("Zed_{}_Gem", c.word()));
    }

    #[test]
    fn late_item_names_are_opt_in_and_keep_the_shared_id_checks() {
        let mut c = Content::new("local/fruit", "");
        for def in [
            br#"{"id":"Gem","from":"Item_Fruit","lateName":true}"#.as_slice(),
            br#"{"id":"Gem","from":"Object_Fruit","lateName":true}"#,
            br#"{"id":"Gem","from":"Obj_Fruit","lateName":"Zed"}"#,
            br#"{"id":"Gem","from":"Obj_Fruit","lateName":null}"#,
        ] {
            assert!(c.declare("item", def).is_err());
        }
        let late = br#"{"id":"Gem","from":"Obj_Fruit","lateName":true}"#;
        assert!(c.declare("actor", late).is_err());
        let normal = br#"{"id":"Gem","from":"Obj_Fruit"}"#;
        assert_eq!(c.declare("item", normal).unwrap(), format!("Obj_{}_Gem", c.word()));
        assert!(matches!(c.declare("item", late), Err(crate::plan::DeclareError::IdTaken { .. })));
        let off = br#"{"id":"Pear","from":"Obj_Fruit","lateName":false}"#;
        assert_eq!(c.declare("item", off).unwrap(), format!("Obj_{}_Pear", c.word()));
    }

    /// The get box shows an item's description (`_GetCaption`) after its get message, and waits for it: an item with a
    /// get message and neither a name nor a description still gets one, its get message (review F12 on PR 3645).
    #[test]
    fn an_item_with_only_a_get_message_has_a_get_caption() {
        let mut c = Content::new("local/seven-rupee", "USen");
        let name = c.declare("item", br#"{"id": "Gem", "from": "Obj_Rupee_Blue", "getMessage": "You got a gem!"}"#);
        let name = name.unwrap();
        let mals = ["Mals/USen.Product.1.sarc.zs"];
        let out = c.outputs(&Game { mals: &mals, ..Game::default() }).unwrap();
        let text = String::from_utf8(output(&out, "patches/texts-USen-0.json").to_vec()).unwrap();
        for label in ["_Caption", "_GetCaption", "_GetMessage"] {
            let set = format!("\"label\": \"{name}{label}\", \"text\": \"You got a gem!\"");
            assert!(text.contains(&set), "{name}{label}: {text}");
        }
    }

    #[test]
    fn a_bakeable_placement_says_so_in_its_patch() {
        let mut c = Content::new("a/b", "");
        let def = br#"{"id": "Wall", "map": "M", "actor": "Land_Wall", "position": [0, 0, 0], "bakeable": true}"#;
        c.declare("place", def).unwrap();
        let out = c.outputs(&Game::default()).unwrap();
        let place = out.iter().find(|o| o.path == "patches/place-0.json").unwrap();
        let OutputFile::Bytes(b) = &place.file else { panic!("a file") };
        let text = String::from_utf8(b.clone()).unwrap();
        assert!(text.contains(", \"Bakeable\": true}"), "{text}");
    }

    /// `bakeable: false` and no `bakeable` leave the key out of the patch, as the game's own placements have it.
    #[test]
    fn a_placement_that_is_not_bakeable_leaves_the_key_out() {
        for def in [
            &br#"{"id": "Wall", "map": "M", "actor": "Land_Wall", "position": [0, 0, 0], "bakeable": false}"#[..],
            &br#"{"id": "Wall", "map": "M", "actor": "Land_Wall", "position": [0, 0, 0]}"#[..],
        ] {
            let mut c = Content::new("a/b", "");
            c.declare("place", def).unwrap();
            let out = c.outputs(&Game::default()).unwrap();
            let place = out.iter().find(|o| o.path == "patches/place-0.json").unwrap();
            let OutputFile::Bytes(b) = &place.file else { panic!("a file") };
            assert!(!String::from_utf8_lossy(b).contains("Bakeable"));
        }
    }

    /// A game of one map file with a villager placed in it, and the villager's schedule file.
    struct Village {
        map: Vec<u8>,
        schedule: GameSchedule,
        /// The villager has a run clip.
        runs: bool,
        /// The clips the villager's own animation file lacks.
        lacks: Vec<&'static str>,
        /// The game's actor table (`RSDB/ActorInfo.byml.zs`), none when empty.
        table: Vec<u8>,
    }

    const VILLAGE_MAP: &str = "Banc/Village/Village_Adult_Static.bcett.byml.zs";

    fn dict(fields: Vec<(&str, Node)>) -> Node {
        let mut d = crate::byml::Dict::new();
        for (k, v) in fields {
            d.insert(k.as_bytes(), v);
        }
        Node::Dict(d)
    }

    fn byml(root: Node) -> Document {
        Document { big_endian: false, version: 7, root: Some(root) }
    }

    fn village_map() -> Document {
        let at = Node::Array(vec![Node::Float(1.0), Node::Float(0.0), Node::Float(2.0)]);
        let villager = dict(vec![
            ("Gyaml", Node::string("Npc_Villager")),
            ("Hash", Node::UInt64(0x00a1_b2c3_d4e5_f607)),
            ("Translate", at),
        ]);
        byml(dict(vec![("Actors", Node::Array(vec![villager]))]))
    }

    fn village_schedule() -> Document {
        let slot = dict(vec![("ActionType", Node::UInt(4_013_411_249)), ("StartTime", Node::UInt(6))]);
        let story = dict(vec![
            ("ConditionFlag", Node::string("Story_IsAfter")),
            ("EventEntry", Node::Array(vec![Node::string("its talk after")])),
        ]);
        byml(dict(vec![
            ("ConditionalSchedule", Node::Array(vec![story])),
            (
                "DefaultSchedule",
                dict(vec![
                    ("ActionSchedule", Node::Array(vec![slot.clone(), slot])),
                    ("EventEntry", Node::Array(vec![Node::string("its talk")])),
                ]),
            ),
        ]))
    }

    impl GameFiles for Village {
        fn model_of(&self, name: &str) -> Result<GameModel, String> {
            Err(format!("no model {name}"))
        }
        fn file(&self, path: &str) -> Option<Vec<u8>> {
            match path {
                VILLAGE_MAP => Some(self.map.clone()),
                "RSDB/ActorInfo.byml.zs" if !self.table.is_empty() => Some(self.table.clone()),
                _ => None,
            }
        }
        fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
            if actor == "Npc_Villager" {
                Ok(self.schedule.clone())
            } else {
                Err(format!("the game has no actor {actor}"))
            }
        }
        fn has(&self, path: &str) -> bool {
            ["Villagers_Animation", "Villager", "Elder", "Horse_Animation"].iter().any(|a| path == animation_path(a))
                || ["Pack/Actor/Npc_Villager.pack.zs", "Pack/Actor/Npc_Elder.pack.zs"].contains(&path)
        }
        fn animations_of(&self, actor: &str) -> Result<Vec<String>, String> {
            let names = |n: &[&str]| Ok(n.iter().map(|a| (*a).to_owned()).collect());
            match actor {
                "Npc_Villager" => names(&["Villager"]),
                "Npc_Elder" => names(&["Villagers_Animation", "Villager", "Elder"]),
                // (one file the game lacks; one it plays retargeted)
                "Npc_Ghost" => names(&["Elder", "Gone"]),
                "Npc_Rider" => names(&["Villager", "Horse_Animation"]),
                "Obj_Pot" => Ok(Vec::new()),
                "Obj_Rock" => Err("the game's Obj_Rock has no Animation component: it plays no animation files".into()),
                _ => Err(format!("the game has no actor {actor}")),
            }
        }
        fn retargets(&self, actor: &str) -> Vec<(String, String)> {
            if actor == "Npc_Rider" { vec![("Horse_Animation".to_owned(), "Skeleton".to_owned())] } else { Vec::new() }
        }
        fn plays(&self, animations: &[String], clips: &[&str]) -> bool {
            // (the villagers' shared file has every clip)
            animations.iter().any(|a| a == "Villagers_Animation")
                || animations.iter().any(|a| a == "Villager")
                    && clips.iter().any(|c| (self.runs || *c != "Def_Move_Run") && c.starts_with("Def_"))
                    && !clips.iter().any(|c| self.lacks.contains(c))
        }
    }

    fn village() -> Village {
        // (its schedule file, [`village_schedule`]: one schedule of the story's, with a talk and no actions yet)
        let schedule = GameSchedule { conditional: vec![false], ..GameSchedule::named("Npc_Villager") };
        Village { map: village_map().write().unwrap(), schedule, runs: true, lacks: Vec::new(), table: Vec::new() }
    }

    fn patrol_content(actor: &str, placement: &str, gait: &str) -> Content {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare(
                "path",
                br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
                    "points": [[0, 0, 0], {"at": [8, 0, 0], "corner": true}, [8, 2, 6], [0, 0, 6]]}"#,
            )
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "{placement}"{gait}}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        c
    }

    fn output<'o>(out: &'o [Output], path: &str) -> &'o [u8] {
        match &out.iter().find(|o| o.path == path).unwrap_or_else(|| panic!("no {path}")).file {
            OutputFile::Bytes(b) => b,
            OutputFile::Copy { .. } => panic!("{path} is a copy"),
        }
    }

    fn applied(doc: &mut Document, text: &[u8]) {
        let p = crate::patch::Patch::parse(text).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(text)));
        let a = crate::patch::apply(doc, &[crate::patch::PatchUse { patch: &p, layer: 1 }]);
        assert!(a.failures.is_empty(), "{:?} of {}", a.failures, String::from_utf8_lossy(text));
    }

    #[test]
    fn the_schedules_names_are_the_games_hashes() {
        assert_eq!(crate::patch::flag_hash(SCHEDULE_ALWAYS.as_bytes()), 3_710_534_274);
        assert_eq!(crate::patch::flag_hash(SCHEDULE_WANDER.as_bytes()), 1_644_798_398);
        assert_eq!(crate::patch::flag_hash(SCHEDULE_FREE.as_bytes()), 2_456_755_292);
        // (the actions that go to a place, as the game's schedules have them)
        assert_eq!(crate::patch::flag_hash(b"Action1"), 4_013_411_249);
        assert_eq!(crate::patch::flag_hash(b"Action2"), 3_610_578_669);
        assert_eq!(crate::patch::flag_hash(b"Action9"), 4_233_844_540);
    }

    #[test]
    fn a_patrol_makes_the_rail_the_follower_and_the_schedule() {
        let c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let file = "Banc/Village/Village_Adult_Static.bcett.byml.zs";
        let rail = path_hash("a/b", file, "Loop");

        // the rail and the placement, onto the map as the game has it, in their files' order
        let mut order = ["patches/walk-0.json", "patches/rails-0.json", "patches/place-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"), "the follower's patch applies after the rail's");
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let rails = root.get("Rails").unwrap().as_array().unwrap();
        assert_eq!(rails.len(), 1);
        let r = &rails[0];
        assert_eq!(r.get("Hash"), Some(&Node::UInt64(rail)));
        assert_eq!(r.get("Gyaml"), Some(&Node::string("Guide")));
        assert_eq!(r.get("Name"), Some(&Node::string("Guide")));
        assert_eq!(r.get("IsClosed"), Some(&Node::Bool(true)));
        let points = r.get("Points").unwrap().as_array().unwrap();
        assert_eq!(points.len(), 4);
        for (i, p) in points.iter().enumerate() {
            assert_eq!(p.get("Hash"), Some(&Node::UInt64(path_point_hash(rail, i))));
            assert_eq!(p.get("Gyaml"), Some(&Node::string("Guide")));
            for key in ["Translate", "NextDistance", "PrevDistance"] {
                let v = p.get(key).unwrap_or_else(|| panic!("point {i} has no {key}"));
                let floats = match v {
                    Node::Array(a) => a.iter().all(|x| matches!(x, Node::Float(_))),
                    other => matches!(other, Node::Float(_)),
                };
                assert!(floats, "point {i}'s {key} is the game's float: {v:?}");
            }
            // (the second is a corner, as the game's own corners are: no handles)
            assert_eq!(p.get("Control0").is_some(), i != 1, "point {i}");
            assert_eq!(p.get("Control1").is_some(), i != 1, "point {i}");
        }
        assert_eq!(points[1].get("PrevDistance"), points[0].get("NextDistance"), "one length a way, on both its ends");
        assert_eq!(points[0].get("PrevDistance"), points[3].get("NextDistance"), "the way that closes the circuit");
        let villager = &root.get("Actors").unwrap().as_array().unwrap()[0];
        let refs = villager.get("Rails").unwrap().as_array().unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].get("Dst"), Some(&Node::UInt64(rail)));
        let Some(&Node::Float(radius)) = villager.get("MoveRadius") else { panic!("a float MoveRadius") };
        // (placed at (1, 0, 2): the far corner (8, 2, 6) is 8.3 away, and the curve goes a little past it)
        assert!((8.3..9.5).contains(&radius), "{radius}");

        // the schedule: one action, the walk, at every hour; the talk kept
        let mut schedule = village_schedule();
        let patch = output(&out, "patches/schedule-0.json");
        assert!(String::from_utf8_lossy(patch).contains(&game.schedule.file));
        applied(&mut schedule, patch);
        let root = schedule.root.unwrap();
        let default = root.get("DefaultSchedule").unwrap();
        assert_eq!(default.get("EventEntry").unwrap().len(), 1);
        let actions = default.get("ActionSchedule").unwrap().as_array().unwrap();
        // (the story's schedule: still there under its flag with its own talk, and the same walk)
        let story = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(story.get("ConditionFlag"), Some(&Node::string("Story_IsAfter")));
        assert_eq!(story.get("EventEntry").unwrap().as_array().unwrap()[0], Node::string("its talk after"));
        assert_eq!(story.get("ActionSchedule"), default.get("ActionSchedule"));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        assert_eq!(actions[0].get("ActionTimeDivision"), Some(&Node::UInt(3_710_534_274)));
        let setting = actions[0].get("Setting").unwrap();
        assert_eq!(setting.get("WaitMovePostTalkTime"), Some(&Node::Int(0)));
        assert_eq!(setting.get("IsTurnToTargetFromVeryClose"), Some(&Node::Bool(false)));
        assert_eq!(setting.get("MovingAS"), None, "a walk is the game's own gait: nothing names it");
    }

    /// A game whose actor tables are named, over [`Village`].
    fn tables(game: &Village) -> Game<'_> {
        Game { files: Some(game), actor_info: Some("RSDB/ActorInfo.byml.zs"), ..Game::default() }
    }

    fn text_of(out: &[Output], path: &str) -> String {
        let Some(Output { file: OutputFile::Bytes(b), .. }) = out.iter().find(|o| o.path == path) else {
            panic!("no {path}")
        };
        String::from_utf8(b.clone()).unwrap()
    }

    #[test]
    fn an_actors_animations_are_the_games_too_in_its_component_and_its_row() {
        let mut c = Content::new("a/b", "");
        let name = c
            .declare(
                "actor",
                br#"{"id": "Guard", "from": "Npc_Villager", "animations": [
                    {"from": "Npc_Elder"}, "anims/wave.anim.bfres", {"game": "Villagers_Animation", "order": "last"}]}"#,
            )
            .unwrap();
        c.declare("changeActor", br#"{"actor": "Npc_Elder", "animations": [{"game": "Villagers_Animation"}]}"#)
            .unwrap();
        let game = village();
        let out = c.outputs(&tables(&game)).unwrap();
        let word = name.split('_').nth(1).unwrap().to_owned();
        // (what the elder has and the villager lacks, in its order; the villager's own file is not given again)
        let ops = |path: &str, project: &str| {
            format!("{{\"op\": \"add\", \"path\": \"{path}\", \"value\": {{\"ModelProjectName\": \"{project}\"}}}}")
        };
        let row = |key: &str, path: &str, project: &str| {
            ops(path, project).replace("\"path\"", &format!("\"key\": \"{key}\", \"path\""))
        };
        let mine = format!("{word}_Guard_A1");
        let places = [
            ("AnimationResources/0", "Villagers_Animation"),
            ("AnimationResources/1", "Elder"),
            ("AnimationResources/2", mine.as_str()),
            ("AnimationResources/-", "Villagers_Animation"),
        ];
        let component = text_of(&out, &format!("packs/{name}/AnimationRef.json"));
        let rows = text_of(&out, "patches/rows-ActorInfo.json");
        let mut at = 0;
        for (path, project) in places {
            assert!(component.contains(&ops(path, project)), "{component}");
            let want = row(&name, path, project);
            let found = rows.find(&want).unwrap_or_else(|| panic!("{want} in {rows}"));
            assert!(found > at, "the row's adds are in their order, after the row: {rows}");
            at = found;
        }
        assert!(rows.contains(&row("Npc_Elder", "AnimationResources/0", "Villagers_Animation")), "{rows}");
        assert_eq!(rows.matches("\"path\"").count(), 5, "{rows}");
        // (applied: the component's list and the row's are the same, the actor's own files kept in their place)
        let entries = |names: &[&str]| {
            Node::Array(names.iter().map(|n| dict(vec![("ModelProjectName", Node::string(n))])).collect())
        };
        let names_of = |list: Option<&Node>| -> Vec<String> {
            let list = list.and_then(Node::as_array).unwrap_or_else(|| panic!("a list: {list:?}"));
            list.iter().map(|e| e.get("ModelProjectName").and_then(Node::text).unwrap().to_owned()).collect()
        };
        let mut animation = byml(dict(vec![("AnimationResources", entries(&["Villager"]))]));
        let p = crate::patch::Patch::parse(component.as_bytes()).expect("the component's changes are a patch");
        let a = crate::patch::apply(&mut animation, &[crate::patch::PatchUse { patch: &p, layer: 1 }]);
        assert!(a.failures.is_empty(), "{a:?}");
        let row_of = |id: &str, names: &[&str]| {
            dict(vec![("AnimationResources", entries(names)), ("__RowId", Node::string(id))])
        };
        let mut table = byml(Node::Array(vec![
            row_of("Npc_Elder", &["Villagers_Animation", "Villager", "Elder"]),
            row_of("Npc_Villager", &["Villager"]),
        ]));
        let p = crate::patch::Patch::parse(rows.as_bytes()).expect("the rows are a patch");
        let a = crate::patch::apply(&mut table, &[crate::patch::PatchUse { patch: &p, layer: 1 }]);
        assert!(a.failures.is_empty(), "{a:?}");
        let rows_of = |id: &str| {
            let rows = table.root.as_ref().and_then(Node::as_array).unwrap();
            let r = rows.iter().find(|r| r.get("__RowId").and_then(Node::text) == Some(id)).unwrap();
            names_of(r.get("AnimationResources"))
        };
        let want = ["Villagers_Animation", "Elder", mine.as_str(), "Villager", "Villagers_Animation"];
        assert_eq!(names_of(animation.root.as_ref().and_then(|r| r.get("AnimationResources"))), want);
        assert_eq!(rows_of(&name), want);
        assert_eq!(rows_of("Npc_Elder"), ["Villagers_Animation", "Villagers_Animation", "Villager", "Elder"]);
        assert_eq!(rows_of("Npc_Villager"), ["Villager"], "the copied row is the game's still");
        let spec = text_of(&out, &format!("packs/{name}.txt"));
        assert!(spec.contains("anim Model/Elder.anim.bfres.zs\n"), "{spec}");
        // (only the mod's own file is made)
        let made: Vec<&str> = out.iter().filter(|o| o.path.starts_with("romfs/")).map(|o| o.path.as_str()).collect();
        assert_eq!(made, [format!("romfs/Model/{mine}.anim.bfres.zs")]);
    }

    #[test]
    fn a_characters_name_what_it_holds_and_its_distances() {
        let mut c = Content::new("a/b", "USen");
        let lamp = c.declare("actor", br#"{"id": "Lamp", "from": "Obj_Lamp", "name": false}"#).unwrap();
        let def = format!(
            r#"{{"id": "Guard", "from": "Npc_Villager", "name": {{"en": "The Guard", "fr": "Le garde"}}, "range": 200,
                "holds": {{"right": "{lamp}"}}, "rows": {{"ActorInfo": {{"CalcPriority": 2}}}},
                "add": [{{"ref": "Talker", "from": "Npc_Elder", "set": {{"A/B": 3}}}}]}}"#
        );
        let name = c.declare("actor", def.as_bytes()).unwrap();
        c.declare(
            "changeActor",
            br#"{"actor": "Npc_Elder", "range": {"active": 90}, "holds": {"from": "Npc_Villager"}}"#,
        )
        .unwrap();
        c.declare(
            "place",
            br#"{"id": "P", "map": "M", "age": "child", "actor": "Obj_A", "position": [0, 0, 0], "createRange": 150}"#,
        )
        .unwrap();
        let game = village();
        let g = Game {
            game_actor_info: Some("RSDB/GameActorInfo.byml.zs"),
            mals: &["Mals/USen.Product.1.sarc.zs", "Mals/EUfr.Product.1.sarc.zs"],
            ..tables(&game)
        };
        let out = c.outputs(&g).unwrap();
        let rows = text_of(&out, "patches/rows-ActorInfo.json");
        let set = format!(
            "\"set\": {{\"ActorName\": \"{name}\", \"CalcRadius\": 200.0, \"DisplayRadius\": 200.0, \"LoadRadius\": \
             300.0, \"CalcPriority\": 2}}"
        );
        assert!(rows.contains(&set), "{rows}");
        assert!(
            rows.contains("{\"op\": \"set\", \"key\": \"Npc_Elder\", \"path\": \"CalcRadius\", \"value\": 90.0}"),
            "{rows}"
        );
        let rows = text_of(&out, "patches/rows-GameActorInfo.json");
        assert!(rows.contains("\"from\": \"Obj_Lamp\", \"set\": {\"HasSpeakerName\": false}"), "{rows}");
        assert!(rows.contains("\"from\": \"Npc_Villager\", \"set\": {\"HasSpeakerName\": true}"), "{rows}");
        for (texts, said) in [("patches/texts-USen-0.json", "The Guard"), ("patches/texts-EUfr-0.json", "Le garde")] {
            let texts = text_of(&out, texts);
            assert!(texts.contains("\"file\": \"ActorMsg/Npc.msbt\""), "{texts}");
            assert!(texts.contains(&format!("\"label\": \"{name}_Name\", \"text\": \"{said}\"")), "{texts}");
            assert!(!texts.contains(&lamp), "no name, no text: {texts}");
        }
        let spec = text_of(&out, &format!("packs/{name}.txt"));
        let parts = format!(
            "component-from Talker Npc_Elder packs/{name}/Talker.json\n\
             component-from EquipmentUserRef Npc_Hylia_Dampe_001 packs/{name}/EquipmentUserRef.json\n"
        );
        assert!(spec.contains(&parts), "{spec}");
        let held = text_of(&out, &format!("packs/{name}/EquipmentUserRef.json"));
        assert!(
            held.contains(&format!(
                "\"path\": \"BlackboardTableRef/BlackboardParamStringArray/6/InitValConverted\", \"value\": \"{lamp}\""
            )),
            "{held}"
        );
        assert!(held.contains("BlackboardParamStringArray/7/InitValConverted\", \"value\": \"\""), "{held}");
        crate::patch::Patch::parse(held.as_bytes()).expect("what it holds is a patch");
        assert!(text_of(&out, "packs/Npc_Elder.txt").contains("add-from EquipmentUserRef Npc_Villager\n"));
        let mut map = byml(dict(vec![("Actors", Node::Array(Vec::new()))]));
        applied(&mut map, output(&out, "patches/place-0.json"));
        let placed = map.root.unwrap();
        let placed = &placed.get("Actors").unwrap().as_array().unwrap()[0];
        assert_eq!(placed.get("ExtraCreateRadius"), Some(&Node::Float(150.0)));
    }

    #[test]
    fn what_the_game_has_not_is_not_held() {
        let mut c = Content::new("a/b", "");
        c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager", "holds": {"left": "Obj_Nothing"}}"#).unwrap();
        let game = village();
        let e = c.outputs(&tables(&game)).unwrap_err();
        assert!(matches!(e, OutputError::Holds { .. }));
        assert!(e.to_string().ends_with("the game has no actor Obj_Nothing"), "{e}");
    }

    #[test]
    fn a_schedule_has_states_a_home_and_a_bed() {
        let mut c = Content::new("a/b", "");
        c.declare("flag", br#"{"id": "Busy", "kind": "bool"}"#).unwrap();
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "home": {"at": [9, 0, 9], "face": 90, "door": "0x0000000000000077"}, "bed": {"at": [2, 0, 2], "inBed": true},
            "actions": [{"at": 6, "go": [4, 0, 2], "warp": true}, {"at": 20, "home": true}],
            "states": [{"flag": ":Busy", "actions": [{"sleep": true, "animation": "Rest_Sleep"}]},
                       {"flag": "Game_Flag", "not": true, "actions": [{"go": [5, 0, 5]}]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        let mut game = village();
        game.schedule.events = true;
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = village_schedule();
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let own = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(own[0].get("IsWarpToActionPos"), Some(&Node::Bool(true)));
        assert_eq!(own[1].get("ActionType"), Some(&Node::UInt(1_492_167_251)));
        let states = root.get("ConditionalSchedule").unwrap().as_array().unwrap();
        assert_eq!(states.len(), 3, "the story's own, then the mod's");
        let busy = &states[1];
        let word = crate::plan::word("a/b");
        assert_eq!(busy.get("ConditionFlag"), Some(&Node::string(&format!("{word}.Busy"))));
        assert!(busy.get("IsReverseCondition").is_none());
        let asleep = &busy.get("ActionSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(asleep.get("ActionType"), Some(&Node::UInt(3_228_979_970)));
        assert_eq!(asleep.get("Setting").unwrap().get("IsSleepInBed"), Some(&Node::Bool(true)));
        assert_eq!(busy.get("EventEntry"), root.get("DefaultSchedule").unwrap().get("EventEntry"), "its talk");
        assert_eq!(states[2].get("IsReverseCondition"), Some(&Node::Bool(true)));
        let gone = &states[2].get("ActionSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(gone.get("ActionType"), Some(&Node::UInt(crate::patch::flag_hash(b"Action2"))), "the second place");
        let anchors = text_of(&out, "patches/anchors-0.json");
        for name in ["AnchorAction1", "AnchorAction2", "AnchorGoBackHome", "AnchorSleep"] {
            assert!(anchors.contains(&format!("\"Gyaml\": \"{name}\"")), "{anchors}");
        }
        let walk = text_of(&out, "patches/walk-0.json");
        assert_eq!(walk.matches("\"link\"").count(), 5, "{walk}");
        assert!(walk.contains("\"link\": \"0x0000000000000077\""), "the door: {walk}");
    }

    #[test]
    fn a_state_alone_leaves_the_actors_own_days() {
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "states": [{"flag": "Game_Flag", "actions": [{"go": [5, 0, 5]}]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        let mut game = village();
        game.schedule.conditional = Vec::new();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let ops = text_of(&out, "patches/schedule-0.json");
        assert!(!ops.contains("\"path\": \"DefaultSchedule"), "{ops}");
        assert!(ops.contains("{\"op\": \"add\", \"path\": \"ConditionalSchedule\", \"value\": [{"), "{ops}");
        // a file whose list is there but empty: the state goes in at its end, and the list stays the file's
        game.schedule.story_list = true;
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let ops = text_of(&out, "patches/schedule-0.json");
        assert!(ops.contains("{\"op\": \"add\", \"path\": \"ConditionalSchedule/-\", \"value\": {"), "{ops}");
        let mut schedule =
            byml(dict(vec![("ConditionalSchedule", Node::Array(Vec::new())), ("DefaultSchedule", dict(vec![]))]));
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        assert_eq!(root.get("ConditionalSchedule").unwrap().as_array().unwrap().len(), 1);
    }

    fn state_alone() -> (Content, Village) {
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "states": [{"flag": "Game_Flag", "actions": [{"go": [5, 0, 5], "holds": false}]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        (c, village())
    }

    /// The state's follow-up keys name its own entry, whatever patches before it did to the list: one that grew it
    /// (at its end or its start) keeps its entry as it was, and one that took the story's entry out leaves the state
    /// whole, at the end of a shorter list.
    #[test]
    fn a_states_keys_land_in_its_own_entry_when_another_patch_changed_the_list() {
        let (c, game) = state_alone();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let other = || dict(vec![("ConditionFlag", Node::string("Other_Flag"))]);
        // (a patch of another mod that came first: an entry more at the end, one more at the start, the story's out)
        type Change = fn(&mut Vec<Node>, Node);
        let changes: [(&str, Change, usize); 3] = [
            ("at the end", |l, o| l.push(o), 3),
            ("at the start", |l, o| l.insert(0, o), 3),
            ("the story's taken out", |l, _| l.clear(), 1),
        ];
        for (what, change, len) in changes {
            let mut schedule = village_schedule();
            let list = schedule.root.as_mut().unwrap().get_mut("ConditionalSchedule").unwrap().as_array_mut().unwrap();
            change(list, other());
            applied(&mut schedule, output(&out, "patches/schedule-0.json"));
            let root = schedule.root.unwrap();
            let list = root.get("ConditionalSchedule").unwrap().as_array().unwrap();
            assert_eq!(list.len(), len, "{what}");
            let state = list.last().unwrap();
            assert_eq!(state.get("ConditionFlag"), Some(&Node::string("Game_Flag")), "{what}: the state is last");
            let action = &state.get("ActionSchedule").unwrap().as_array().unwrap()[0];
            assert!(action.get("ActionType").is_some() && action.get("ActionTimeDivision").is_some(), "{what}");
            if let Some(o) = list.iter().find(|e| e.get("ConditionFlag") == Some(&Node::string("Other_Flag"))) {
                assert!(o.get("ActionSchedule").is_none(), "{what}: the other patch's entry is as it was: {o:?}");
            }
        }
    }

    /// An explicit `holds` replaces what the game's own action it starts from already says (a soldier's spear).
    #[test]
    fn a_states_holds_replaces_what_the_games_action_already_says() {
        let (c, mut game) = state_alone();
        let hold = crate::patch::flag_hash(HELD);
        game.schedule.game_actions =
            vec![vec![GameAction { kind: 0, setting: vec![("EquipmentStateWhenWalk".to_owned(), Node::UInt(hold))] }]];
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = village_schedule();
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let state = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[1];
        let setting = state.get("ActionSchedule").unwrap().as_array().unwrap()[0].get("Setting").unwrap();
        let away = Node::UInt(crate::patch::flag_hash(PUT_AWAY));
        assert_eq!(setting.get("EquipmentStateWhenWalk"), Some(&away));
        assert_eq!(setting.get("EquipmentStateWhenWait"), Some(&away));
    }

    /// A schedule of states alone leaves the placement's own day: a placement the game already links to an anchor of
    /// the kind a state goes to, or that follows a rail a state walks, is refused rather than sent there always.
    #[test]
    fn a_state_alone_does_not_take_over_what_the_placements_own_day_goes_to() {
        let (c, mut game) = state_alone();
        let with = |links: Vec<Node>, rails: Vec<Node>| {
            let mut villager = village_map().root.unwrap().get("Actors").unwrap().as_array().unwrap()[0].clone();
            let d = villager.as_dict_mut().unwrap();
            d.insert("Links", Node::Array(links));
            d.insert("Rails", Node::Array(rails));
            let anchor = dict(vec![
                ("Gyaml", Node::string("AnchorAction1")),
                ("Hash", Node::UInt64(0x55)),
                ("Translate", Node::Array(vec![Node::Float(0.0); 3])),
            ]);
            byml(dict(vec![("Actors", Node::Array(vec![villager, anchor]))])).write().unwrap()
        };
        let link = dict(vec![("Dst", Node::UInt64(0x55)), ("Gyaml", Node::string("Reference"))]);
        game.map = with(vec![link], vec![]);
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert!(matches!(e, OutputError::Patrol { .. }));
        assert!(e.to_string().contains("linked to its AnchorAction1 already"), "{e}");
        // (a link to nothing the state uses, and no rail: fine)
        game.map = with(vec![], vec![]);
        c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        // (with actions of its own, the day is replaced, and the links are the routine's to take)
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "actions": [{"go": [1, 0, 1]}], "states": [{"flag": "Game_Flag", "actions": [{"go": [5, 0, 5]}]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        game.map = with(vec![dict(vec![("Dst", Node::UInt64(0x55)), ("Gyaml", Node::string("Reference"))])], vec![]);
        c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        // (a home's door: the placement linked to another door of its kind is refused, to that door it is fine)
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "home": {"at": [9, 0, 9], "door": "0x0000000000000077"},
            "states": [{"flag": "Game_Flag", "actions": [{"home": true}]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        let doors = |linked_to: u64| {
            let mut villager = village_map().root.unwrap().get("Actors").unwrap().as_array().unwrap()[0].clone();
            let link = dict(vec![("Dst", Node::UInt64(linked_to)), ("Gyaml", Node::string("Reference"))]);
            villager.as_dict_mut().unwrap().insert("Links", Node::Array(vec![link]));
            let door = |h: u64| {
                dict(vec![
                    ("Gyaml", Node::string("DgnObj_Door_A")),
                    ("Hash", Node::UInt64(h)),
                    ("Translate", Node::Array(vec![Node::Float(9.0); 3])),
                ])
            };
            byml(dict(vec![("Actors", Node::Array(vec![villager, door(0x77), door(0x78)]))])).write().unwrap()
        };
        game.map = doors(0x78);
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert!(e.to_string().contains("linked to another DgnObj_Door_A already"), "{e}");
        game.map = doors(0x77);
        c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
    }

    #[test]
    fn a_routine_says_what_is_in_its_walkers_hands() {
        let mut c = Content::new("a/b", "");
        let name =
            c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager", "holds": {"from": "Npc_Elder"}}"#).unwrap();
        let def = format!(
            r#"{{"id": "Post", "map": "Village", "age": "adult", "layer": "static", "actor": "{name}", "position": [0, 0, 0]}}"#
        );
        let post = c.declare("place", def.as_bytes()).unwrap();
        let def = format!(
            r#"{{"actor": "{name}", "placement": "{post}", "map": "Village", "age": "adult", "actions": [
                {{"at": 6, "go": [4, 0, 2]}}, {{"at": 12, "go": [9, 0, 2], "holds": false}}]}}"#
        );
        c.declare("schedule", def.as_bytes()).unwrap();
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let ops = text_of(&out, &format!("packs/{name}/AIScheduleRef.json"));
        for (n, state) in [(0, 1_627_154_745u32), (1, 337_902_969)] {
            for when in ["Wait", "Walk"] {
                let op = format!(
                    "\"path\": \"DefaultSchedule/ActionSchedule/{n}/Setting/EquipmentStateWhen{when}\", \"value\": \
                     {state}, \"type\": \"uint\""
                );
                assert!(ops.contains(&op), "{ops}");
            }
        }
    }

    #[test]
    fn an_animation_the_game_has_not_is_the_contents_error() {
        let game = village();
        let of = |anims: &str| {
            let mut c = Content::new("a/b", "");
            c.declare(
                "actor",
                format!(r#"{{"id": "Guard", "from": "Npc_Villager", "animations": [{anims}]}}"#).as_bytes(),
            )?;
            Ok::<_, super::super::DeclareError>(c)
        };
        let why = |anims: &str| of(anims).unwrap().outputs(&tables(&game)).unwrap_err();
        let e = why(r#"{"game": "Nobody"}"#);
        assert!(matches!(e, OutputError::Animations { .. }));
        assert!(e.to_string().ends_with("the game has no animation file Model/Nobody.anim.bfres.zs"), "{e}");
        assert!(why(r#"{"from": "Npc_Nobody"}"#).to_string().ends_with("the game has no actor Npc_Nobody"));
        assert!(why(r#"{"from": "Obj_Pot"}"#).to_string().ends_with("the game's Obj_Pot has no animation files"));
        // (a donor's file the player's game lacks)
        let e = why(r#"{"from": "Npc_Ghost"}"#);
        assert!(
            e.to_string().ends_with("names the animation file Model/Gone.anim.bfres.zs, which the game has not"),
            "{e}"
        );
        // (an actor with no Animation component has no list for them, whatever they are)
        let rock = |anims: &str| {
            let mut c = Content::new("a/b", "");
            c.declare("actor", format!(r#"{{"id": "Rock", "from": "Obj_Rock", "animations": [{anims}]}}"#).as_bytes())
                .unwrap();
            c.outputs(&tables(&game)).unwrap_err()
        };
        for anims in [r#"{"game": "Villagers_Animation"}"#, r#""a.anim.bfres""#] {
            let e = rock(anims);
            assert!(matches!(e, OutputError::Animations { .. }));
            assert!(e.to_string().contains("Obj_Rock has no Animation component"), "{e}");
        }
        let c = of(r#"{"from": "Npc_Elder"}"#).unwrap();
        let e = c.outputs(&Game::default()).unwrap_err();
        assert!(e.to_string().ends_with("this build reads no game files"), "{e}");
        let refused = |anims: &str| of(anims).map(|_| ()).unwrap_err().to_string();
        assert!(refused(r#"{"game": "A", "from": "Npc_Elder"}"#).contains("one of \"file\", \"game\" and \"from\""));
        assert!(refused(r#"{"game": "a/b"}"#).contains("the name of one of the game's animation files"));
        assert!(refused(r#"{"from": "Npc_M14cee539_Dancer"}"#).contains("a game actor whose animation files it takes"));
        // (none new: the actor is as it was)
        let c = of(r#"{"from": "Npc_Villager"}"#).unwrap();
        let out = c.outputs(&tables(&game)).unwrap();
        assert!(!out.iter().any(|o| o.path.ends_with("AnimationRef.json")));
        assert!(!text_of(&out, "patches/rows-ActorInfo.json").contains("AnimationResources"));
    }

    #[test]
    fn a_copy_of_a_copy_is_given_what_it_lacks_and_a_retargeted_file_stays_so() {
        let game = village();
        let mut c = Content::new("a/b", "");
        let first =
            c.declare("actor", br#"{"id": "A", "from": "Npc_Villager", "animations": [{"from": "Npc_Elder"}]}"#);
        let first = first.unwrap();
        let second = format!(r#"{{"id": "B", "from": "{first}", "animations": [{{"from": "Npc_Elder"}}]}}"#);
        let second = c.declare("actor", second.as_bytes()).unwrap();
        let rider =
            c.declare("actor", br#"{"id": "R", "from": "Npc_Villager", "animations": [{"from": "Npc_Rider"}]}"#);
        let rider = rider.unwrap();
        let out = c.outputs(&tables(&game)).unwrap();
        // (B copies A's lists, which have the elder's files already: nothing is added again)
        assert!(!out.iter().any(|o| o.path == format!("packs/{second}/AnimationRef.json")));
        let rows = text_of(&out, "patches/rows-ActorInfo.json");
        assert!(!rows.contains(&format!("\"key\": \"{second}\", \"path\"")), "{rows}");
        // (the rider's horse file is played retargeted: so it is in the copy, the row saying only that it is)
        let component = text_of(&out, &format!("packs/{rider}/AnimationRef.json"));
        assert!(
            component.contains(
                r#""value": {"ModelProjectName": "Horse_Animation", "IsRetarget": true, "RetargetModel": "Skeleton"}}"#
            ),
            "{component}"
        );
        assert!(rows.contains(r#""value": {"ModelProjectName": "Horse_Animation", "IsRetarget": true}}"#), "{rows}");
    }

    #[test]
    fn a_rows_patch_over_what_a_patch_holds_is_the_contents_error() {
        let game = village();
        let mut c = Content::new("a/b", "");
        let note = "x".repeat(12_000);
        for k in 0..100 {
            let def =
                format!(r#"{{"id": "A{k}", "from": "Npc_Villager", "rows": {{"ActorInfo": {{"Note": "{note}"}}}}}}"#);
            c.declare("actor", def.as_bytes()).unwrap();
        }
        let e = c.outputs(&tables(&game)).unwrap_err();
        assert!(matches!(e, OutputError::TooLarge { .. }));
        assert!(e.to_string().starts_with("patches/rows-ActorInfo.json would be 100 ops"), "{e}");
    }

    #[test]
    fn a_character_with_no_walk_or_no_way_of_standing_is_said() {
        let walker = |anims: &str| {
            let mut c = Content::new("a/b", "");
            let rail = c
                .declare(
                    "path",
                    br#"{"id": "Beat", "map": "Village", "age": "adult", "points": [[0, 0, 0], [6, 0, 0]]}"#,
                )
                .unwrap();
            let guard =
                c.declare("actor", format!(r#"{{"id": "Guard", "from": "Npc_Villager"{anims}}}"#).as_bytes()).unwrap();
            let post = c
                .declare(
                    "place",
                    format!(
                        r#"{{"id": "Post", "map": "Village", "age": "adult", "layer": "static", "actor": "{guard}",
                            "position": [0, 0, 0]}}"#
                    )
                    .as_bytes(),
                )
                .unwrap();
            c.declare(
                "patrol",
                format!(r#"{{"path": "{rail}", "actor": "{guard}", "placement": "{post}"}}"#).as_bytes(),
            )
            .unwrap();
            c
        };
        let mut game = village();
        assert_eq!(walker("").notes(&tables(&game)), [""; 0]);
        game.lacks = vec!["Def_Move_Walk", "Def_Wait"];
        let notes = walker("").notes(&tables(&game));
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            notes[0].contains("Guard has no walk (its animations have no Def_Move_Walk or Move_Walk clip)"),
            "{notes:?}"
        );
        assert!(notes[0].contains("it may stay where it is placed"), "{notes:?}");
        assert!(
            notes[1].contains("Guard has no way of standing (its animations have no Def_Wait or Wait clip)"),
            "{notes:?}"
        );
        // (another actor's files have them; the mod's own may)
        assert_eq!(walker(r#", "animations": [{"from": "Npc_Elder"}]"#).notes(&tables(&game)), [""; 0]);
        assert_eq!(walker(r#", "animations": ["a.anim.bfres"]"#).notes(&tables(&game)), [""; 0]);
        // (a copy of an actor with no schedule is no character, and with no game there is nothing to read)
        let mut pot = Content::new("a/b", "");
        pot.declare("actor", br#"{"id": "Pot", "from": "Obj_Pot"}"#).unwrap();
        assert_eq!(pot.notes(&tables(&game)), [""; 0]);
        assert_eq!(walker("").notes(&Game::default()), [""; 0]);
    }

    #[test]
    fn a_run_may_be_of_an_animation_file_given() {
        let mut game = village();
        game.runs = false;
        let of = |anims: &str| {
            let mut c = Content::new("a/b", "");
            let rail = c
                .declare(
                    "path",
                    br#"{"id": "Beat", "map": "Village", "age": "adult", "points": [[0, 0, 0], [6, 0, 0]]}"#,
                )
                .unwrap();
            let guard =
                c.declare("actor", format!(r#"{{"id": "Guard", "from": "Npc_Villager"{anims}}}"#).as_bytes()).unwrap();
            let post = c
                .declare(
                    "place",
                    format!(
                        r#"{{"id": "Post", "map": "Village", "age": "adult", "layer": "static", "actor": "{guard}",
                            "position": [0, 0, 0]}}"#
                    )
                    .as_bytes(),
                )
                .unwrap();
            c.declare(
                "patrol",
                format!(r#"{{"path": "{rail}", "actor": "{guard}", "placement": "{post}", "gait": "run"}}"#).as_bytes(),
            )
            .unwrap();
            c.outputs(&tables(&game)).map(|_| ())
        };
        assert!(of("").unwrap_err().to_string().contains("has no run"));
        assert!(of(r#", "animations": [{"from": "Npc_Elder"}]"#).is_ok());
        // (an animation the game has not is the animations' error, not the patrol's)
        assert!(matches!(of(r#", "animations": [{"game": "Nobody"}]"#).unwrap_err(), OutputError::Animations { .. }));
        // (a game actor's run may be given by its change)
        let changed = |anims: &str| {
            let mut c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", r#", "gait": "run""#);
            if !anims.is_empty() {
                let def = format!(r#"{{"actor": "Npc_Villager", "animations": [{anims}]}}"#);
                c.declare("changeActor", def.as_bytes()).unwrap();
            }
            c.outputs(&tables(&game)).map(|_| ())
        };
        assert!(changed("").unwrap_err().to_string().contains("has no run"));
        changed(r#"{"game": "Villagers_Animation"}"#).unwrap();
    }

    #[test]
    fn many_placements_are_several_patches() {
        let mut c = Content::new("a/b", "");
        for n in 0..3100 {
            let def = format!(
                r#"{{"id": "P{n}", "map": "M", "age": "child", "actor": "Obj_A", "position": [{n}, 0, 0], "rotation": [0, 45, 0]}}"#
            );
            c.declare("place", def.as_bytes()).unwrap();
        }
        let out = c.outputs(&Game::default()).unwrap();
        let mut count = 0;
        for path in ["patches/place-0-0000.json", "patches/place-0-0001.json", "patches/place-0-0002.json"] {
            let Some(Output { file: OutputFile::Bytes(text), .. }) = out.iter().find(|o| o.path == path) else {
                panic!("no {path}")
            };
            assert!(text.len() < crate::patch::MAX, "{path} is {} bytes", text.len());
            count += crate::patch::Patch::parse(text).unwrap().ops.len();
        }
        assert_eq!(count, 3100);
    }

    #[test]
    fn a_placements_create_range_is_its_own_in_a_second_part() {
        // (the last of one part and the first of the next: each key in its own placement's value)
        let mut c = Content::new("a/b", "");
        for n in 0..=PLACEMENTS {
            let def = format!(
                r#"{{"id": "P{n}", "map": "M", "age": "child", "actor": "Obj_A", "position": [{n}, 0, 0], "createRange": {}}}"#,
                n + 1
            );
            c.declare("place", def.as_bytes()).unwrap();
        }
        let out = c.outputs(&Game::default()).unwrap();
        for (path, first) in [("patches/place-0-0000.json", 0), ("patches/place-0-0001.json", PLACEMENTS)] {
            let Some(Output { file: OutputFile::Bytes(text), .. }) = out.iter().find(|o| o.path == path) else {
                panic!("no {path}")
            };
            let root = json::parse_plan(text, PLACEMENTS + 8).unwrap();
            let placed = root.get("placements").and_then(Json::as_array).unwrap();
            for (i, p) in placed.iter().enumerate() {
                let range = p.get("value").and_then(|v| v.get("ExtraCreateRadius")).and_then(Json::as_f64);
                assert_eq!(range, Some((first + i + 1) as f64), "{path}: {i}");
            }
        }
    }

    #[test]
    fn large_placements_are_split_by_their_bytes() {
        // (each about 60 KB of params: 1,500 of them would be a patch of 90 MB, which the loader refuses)
        let mut c = Content::new("a/b", "");
        let text = "x".repeat(60_000);
        for n in 0..40 {
            let def = format!(
                r#"{{"id": "P{n}", "map": "M", "age": "child", "actor": "Obj_A", "position": [{n}, 0, 0], "params": {{"Text": "{text}"}}}}"#
            );
            c.declare("place", def.as_bytes()).unwrap();
        }
        let out = c.outputs(&Game::default()).unwrap();
        let parts: Vec<&Output> = out.iter().filter(|o| o.path.starts_with("patches/place-0")).collect();
        assert!(parts.len() >= 3, "{} parts", parts.len());
        let mut count = 0;
        for p in parts {
            let OutputFile::Bytes(text) = &p.file else { panic!("{} is no patch", p.path) };
            assert!(text.len() < crate::patch::MAX, "{} is {} bytes", p.path, text.len());
            count += crate::patch::Patch::parse(text).unwrap().ops.len();
        }
        assert_eq!(count, 40);
    }

    /// The patches whose paths start with `stem`, in the order they apply, each one the loader reads.
    fn parts_of(out: &[Output], stem: &str) -> Vec<crate::patch::Patch> {
        let mut parts: Vec<&Output> = out.iter().filter(|o| o.path.starts_with(stem)).collect();
        parts.sort_by(|a, b| a.path.cmp(&b.path));
        let read = |o: &&Output| {
            let OutputFile::Bytes(text) = &o.file else { panic!("{} is no patch", o.path) };
            assert!(text.len() < crate::patch::MAX, "{} is {} bytes", o.path, text.len());
            crate::patch::Patch::parse(text).unwrap_or_else(|e| panic!("{}: {e}", o.path))
        };
        parts.iter().map(read).collect()
    }

    #[test]
    fn many_changes_of_one_map_are_several_patches() {
        // (as many as a mod may declare, 12,288 ops: over what one patch holds, and the merge refuses such a one whole)
        let mut c = Content::new("a/b", "");
        for n in 0..super::super::DECLS {
            let def = format!(
                r#"{{"file": "Banc/M/M_Static.bcett.byml.zs", "placement": "{:016x}", "params": {{"A": {n}, "B": 1, "C": 2}}}}"#,
                n + 1
            );
            c.declare("change", def.as_bytes()).unwrap();
        }
        let parts = parts_of(&c.outputs(&Game::default()).unwrap(), "patches/change-0-");
        assert_eq!(parts.len(), 3);
        let hashes: Vec<u64> = parts.iter().flat_map(|p| &p.ops).step_by(3).map(|o| o.hash).collect();
        assert_eq!(hashes, (1..=super::super::DECLS as u64).collect::<Vec<_>>());
    }

    #[test]
    fn many_texts_of_one_file_are_several_patches() {
        // (2,000 of about 1 KB in a message file of the mod's own: each part makes the file, as another may be refused)
        let mut c = Content::new("a/b", "");
        let labels: Vec<String> = (0..50).map(|k| format!(r#""L{k}": "{}""#, "x".repeat(1000))).collect();
        let labels = labels.join(", ");
        c.declare("messages", format!(r#"{{"file": "EventFlowMsg/Talk.msbt", "labels": {{{labels}}}}}"#).as_bytes())
            .unwrap();
        let file = c.decls[0].name.clone();
        for n in 0..2000 {
            let def = format!(r#"{{"file": "{file}", "label": "T{n}", "text": "{}"}}"#, "y".repeat(1000));
            c.declare("text", def.as_bytes()).unwrap();
        }
        let mals = ["Mals/USen.Product.100.sarc.zs"];
        let out = c.outputs(&Game { mals: &mals, ..Game::default() }).unwrap();
        let parts = parts_of(&out, "patches/texts-USen-0-");
        assert!(parts.len() >= 3, "{} parts", parts.len());
        assert!(parts.iter().all(|p| p.create));
        assert_eq!(parts.iter().map(|p| p.ops.len()).sum::<usize>(), 2050);
    }

    #[test]
    fn many_paths_of_one_map_are_several_patches() {
        // (150 smooth ones of the most points: over the bytes one patch holds)
        let mut c = Content::new("a/b", "");
        for n in 0..150 {
            let points: Vec<String> =
                (0..64).map(|k| format!("[{k}.123, {n}.456, {}.789]", (k * 7 + n) % 50)).collect();
            let def = format!(r#"{{"id": "P{n}", "map": "M", "age": "child", "points": [{}]}}"#, points.join(", "));
            c.declare("path", def.as_bytes()).unwrap();
        }
        let file = path_files(&c.decls[0].json).remove(0);
        let parts = parts_of(&c.outputs(&Game::default()).unwrap(), "patches/rails-0-");
        assert!(parts.len() >= 2, "{} parts", parts.len());
        let hashes: Vec<u64> = parts.iter().flat_map(|p| &p.ops).map(|o| o.hash).collect();
        let declared: Vec<u64> = (0..150).map(|n| path_hash("a/b", &file, &format!("P{n}"))).collect();
        assert_eq!(hashes, declared);
    }

    /// The patches apply in their paths' order: with a part 10 and more, the placements still come in declaration order.
    #[test]
    fn placement_parts_apply_in_declaration_order_past_part_nine() {
        let mut c = Content::new("a/b", "");
        let text = "x".repeat(60_000);
        for n in 0..200 {
            let def = format!(
                r#"{{"id": "P{n}", "map": "M", "age": "child", "actor": "Obj_A", "position": [{n}, 0, 0], "params": {{"Text": "{text}"}}}}"#
            );
            c.declare("place", def.as_bytes()).unwrap();
        }
        let out = c.outputs(&Game::default()).unwrap();
        let mut parts: Vec<&Output> = out.iter().filter(|o| o.path.starts_with("patches/place-0")).collect();
        assert!(parts.len() > 10, "{} parts", parts.len());
        parts.sort_by(|a, b| a.path.cmp(&b.path));
        let mut seen = Vec::new();
        for p in parts {
            let OutputFile::Bytes(bytes) = &p.file else { panic!("{} is no patch", p.path) };
            let text = String::from_utf8_lossy(bytes);
            for chunk in text.split("\"Translate\": [").skip(1) {
                seen.push(chunk.split(',').next().unwrap().trim().parse::<f64>().unwrap() as usize);
            }
        }
        assert_eq!(seen, (0..200).collect::<Vec<_>>());
    }

    #[test]
    fn a_patrols_schedule_adds_what_the_file_lacks_and_runs() {
        let c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", r#", "gait": "run""#);
        let mut game = village();
        game.schedule = GameSchedule {
            file: "Component/AIScheduleParam/Shared.bgyml".to_owned(),
            conditional: Vec::new(),
            story_list: false,
            default: true,
            actions: false,
            game_actions: Vec::new(),
            events: false,
        };
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = byml(dict(vec![("DefaultSchedule", dict(vec![]))]));
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        assert!(root.get("ConditionalSchedule").is_none());
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions[0].get("Setting").unwrap().get("MovingAS"), Some(&Node::string("Run")));
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        game.schedule.default = false;
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = byml(dict(vec![]));
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        assert!(schedule.root.unwrap().get("DefaultSchedule").unwrap().get("ActionSchedule").is_some());
        // (a villager with no run clip: refused, with what to do)
        game.runs = false;
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert!(matches!(e, OutputError::Patrol { .. }), "{e:?}");
        assert!(
            e.to_string().ends_with(
                "Npc_Villager has no run (its animations have no Def_Move_Run clip): leave gait out for its walk"
            ),
            "{e}"
        );
        let walk = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        assert!(walk.outputs(&Game { files: Some(&game), ..Game::default() }).is_ok());
    }

    /// A game actor whose schedule already says what it holds (a soldier's spear in hand): the routine's `holds`
    /// replaces those keys, and the patch applies to the file as the game has it.
    #[test]
    fn a_holds_over_a_schedule_that_already_says_it_replaces_the_games_keys() {
        let hold = 1_627_154_745u32;
        let c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", r#", "holds": false"#);
        let mut game = village();
        game.schedule = GameSchedule {
            file: "Component/AIScheduleParam/Soldier.bgyml".to_owned(),
            conditional: Vec::new(),
            default: true,
            actions: true,
            story_list: false,
            events: false,
            game_actions: vec![vec![GameAction {
                kind: crate::patch::flag_hash(SCHEDULE_WANDER.as_bytes()),
                setting: vec![
                    ("EquipmentStateWhenWait".to_owned(), Node::UInt(hold)),
                    ("EquipmentStateWhenWalk".to_owned(), Node::UInt(hold)),
                ],
            }]],
        };
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let slot = dict(vec![
            ("ActionType", Node::UInt(crate::patch::flag_hash(SCHEDULE_WANDER.as_bytes()))),
            (
                "Setting",
                dict(vec![("EquipmentStateWhenWait", Node::UInt(hold)), ("EquipmentStateWhenWalk", Node::UInt(hold))]),
            ),
        ]);
        let mut schedule =
            byml(dict(vec![("DefaultSchedule", dict(vec![("ActionSchedule", Node::Array(vec![slot]))]))]));
        // (`applied` fails on any op the patch reader refuses, a key added twice among them)
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        let put_away = Node::UInt(crate::patch::flag_hash(PUT_AWAY));
        for key in ["EquipmentStateWhenWait", "EquipmentStateWhenWalk"] {
            assert_eq!(actions[0].get("Setting").unwrap().get(key), Some(&put_away), "{key}");
        }
    }

    /// A character's `range` is read against the game's row it copies: a `loaded` the row's own, longer `active` and
    /// `drawn` outlast is refused, and one the declaration gives all of (or the row's own `rows`) is not.
    #[test]
    fn a_range_is_checked_against_the_distances_the_row_ends_with() {
        let row = |id: &str, r: [f32; 3]| {
            dict(vec![
                ("__RowId", Node::string(id)),
                ("CalcRadius", Node::Float(r[0])),
                ("DisplayRadius", Node::Float(r[1])),
                ("LoadRadius", Node::Float(r[2])),
            ])
        };
        let table = byml(Node::Array(vec![row("Npc_Villager", [80.0, 80.0, 180.0])]));
        let mut game = village();
        game.table = table.write().unwrap();
        let of = |def: &str| {
            let mut c = Content::new("a/b", "");
            c.declare("actor", def.as_bytes()).unwrap();
            c.outputs(&tables(&game)).map(|_| ())
        };
        // (active and drawn of the row stay 80 under a loaded of 50)
        let e = of(r#"{"id": "Near", "from": "Npc_Villager", "range": {"loaded": 50}}"#).unwrap_err();
        assert!(matches!(e, OutputError::Range { .. }));
        assert!(e.to_string().contains("CalcRadius 80, DisplayRadius 80 and LoadRadius 50"), "{e}");
        // (with all three given, or with a loaded that holds what the row has)
        of(r#"{"id": "Near", "from": "Npc_Villager", "range": {"active": 20, "drawn": 30, "loaded": 50}}"#).unwrap();
        of(r#"{"id": "Far", "from": "Npc_Villager", "range": {"loaded": 90}}"#).unwrap();
        // (the actor's own rows count: its CalcRadius written with a slash too)
        let e = of(r#"{"id": "Own", "from": "Npc_Villager", "range": {"loaded": 90}, "rows": {"ActorInfo": {"CalcRadius": 95}}}"#)
            .unwrap_err();
        assert!(matches!(e, OutputError::Range { .. }));
        // (a relative row changes the row's distance: 80 doubled outlasts a loaded of 90, 80 less 30 does not)
        let e = of(r#"{"id": "Mul", "from": "Npc_Villager", "range": {"loaded": 90}, "rows": {"ActorInfo": {"DisplayRadius": {"$mul": 2}}}}"#)
            .unwrap_err();
        assert!(e.to_string().contains("DisplayRadius 160"), "{e}");
        let e = of(r#"{"id": "Add", "from": "Npc_Villager", "range": {"loaded": 60}, "rows": {"ActorInfo": {"/CalcRadius": {"$add": -30}}}}"#)
            .unwrap_err();
        assert!(e.to_string().contains("CalcRadius 50, DisplayRadius 80"), "the row's drawn 80 still outlasts 60: {e}");
        of(r#"{"id": "Add2", "from": "Npc_Villager", "range": {"loaded": 60}, "rows": {"ActorInfo": {"CalcRadius": {"$add": -30}, "DisplayRadius": {"$mul": 0.5}}}}"#)
            .unwrap();
        // (a game actor's change is read the same way)
        let mut c = Content::new("a/b", "");
        c.declare("changeActor", br#"{"actor": "Npc_Villager", "range": {"loaded": 50}}"#).unwrap();
        assert!(matches!(c.outputs(&tables(&game)).unwrap_err(), OutputError::Range { .. }));
    }

    #[test]
    fn a_patrol_the_game_lacks_makes_nothing() {
        let game = village();
        let g = Game { files: Some(&game), ..Game::default() };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f608", "").outputs(&g).unwrap_err();
        assert!(matches!(e, OutputError::Patrol { .. }), "{e:?}");
        assert_eq!(
            e.to_string(),
            "content.patrol of the placement 0x00a1b2c3d4e5f608: Banc/Village/Village_Adult_Static.bcett.byml.zs has \
             no placement of that id"
        );
        let e = patrol_content("Npc_Other", "00a1b2c3d4e5f607", "").outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the placement is Npc_Villager, not Npc_Other"), "{e}");
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "").outputs(&Game::default()).unwrap_err();
        assert!(e.to_string().ends_with("this build reads no game files"), "{e}");
        // (a map the game cannot read, or does not have: nothing is made, where a schedule alone would leave the
        // character with a walk and no rail)
        let unread = Village {
            map: Vec::new(),
            schedule: GameSchedule::named("Npc_Villager"),
            runs: true,
            lacks: Vec::new(),
            table: Vec::new(),
        };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "")
            .outputs(&Game { files: Some(&unread), ..Game::default() })
            .unwrap_err();
        assert!(matches!(e, OutputError::Patrol { .. }), "{e:?}");
        assert!(e.to_string().contains("Village_Adult_Static.bcett.byml.zs cannot be read: "), "{e}");
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Far", "map": "Field", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607"}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        let e = c.outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the game has no map file Banc/Field/Field_Adult_Static.bcett.byml.zs"), "{e}");
        let empty = Village { map: byml(dict(vec![])).write().unwrap(), ..village() };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "")
            .outputs(&Game { files: Some(&empty), ..Game::default() })
            .unwrap_err();
        assert!(e.to_string().ends_with("has no placements (no Actors list)"), "{e}");
        // (a stand-in with no game files, the fake game's: the placement is taken as given)
        struct NoFiles(Village);
        impl GameFiles for NoFiles {
            fn model_of(&self, name: &str) -> Result<GameModel, String> {
                self.0.model_of(name)
            }
            fn file(&self, _path: &str) -> Option<Vec<u8>> {
                None
            }
            fn reads_files(&self) -> bool {
                false
            }
            fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
                self.0.schedule_of(actor)
            }
            fn animations_of(&self, actor: &str) -> Result<Vec<String>, String> {
                self.0.animations_of(actor)
            }
            fn plays(&self, animations: &[String], clips: &[&str]) -> bool {
                self.0.plays(animations, clips)
            }
        }
        let stand_in = NoFiles(village());
        assert!(
            patrol_content("Npc_Villager", "00a1b2c3d4e5f608", "")
                .outputs(&Game { files: Some(&stand_in), ..Game::default() })
                .is_ok()
        );
    }

    #[test]
    fn a_mods_own_actor_at_a_game_placement_needs_its_change_of_it() {
        // (the game's placement is the villager's: the mod's actor is there only once the mod changes the placement
        // to it. Without the change the rail would go to the villager and the routine to the mod's actor's pack)
        let walker = |change: bool| {
            let mut c = Content::new("a/b", "");
            let rail = c
                .declare(
                    "path",
                    br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#,
                )
                .unwrap();
            let actor = c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager"}"#).unwrap();
            if change {
                let def =
                    format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "actor": "{actor}"}}"#);
                c.declare("change", def.as_bytes()).unwrap();
            }
            let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "00a1b2c3d4e5f607"}}"#);
            c.declare("patrol", def.as_bytes()).unwrap();
            (c, actor)
        };
        let game = village();
        let g = Game { files: Some(&game), ..Game::default() };
        let (c, actor) = walker(false);
        let e = c.outputs(&g).unwrap_err();
        assert!(matches!(e, OutputError::Patrol { .. }), "{e:?}");
        let how = format!("not {actor}: place {actor} with place(), or change this placement's actor to it");
        assert!(e.to_string().ends_with(&format!("the placement is Npc_Villager, {how}")), "{e}");
        let (mut c, actor) = walker(true);
        let out = c.outputs(&g).unwrap();
        assert!(out.iter().any(|o| o.path == format!("packs/{actor}/AIScheduleRef.json")));
        assert!(!out.iter().any(|o| o.path.starts_with("patches/schedule")), "the game's actor's schedule is left");
        // Later changes apply even when declared after the patrol. Only actor changes of this placement and file count.
        let other = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "actor": "Npc_Other"}}"#);
        c.declare("change", other.as_bytes()).unwrap();
        let params = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "params": {{"X": 1}}}}"#);
        c.declare("change", params.as_bytes()).unwrap();
        let e = c.outputs(&g).unwrap_err();
        assert!(e.to_string().contains(&format!("the placement is Npc_Other, not {actor}")), "{e}");
        let restore = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "0x00A1B2C3D4E5F607", "actor": "{actor}"}}"#);
        c.declare("change", restore.as_bytes()).unwrap();
        let unrelated =
            format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f608", "actor": "Npc_Other"}}"#);
        c.declare("change", unrelated.as_bytes()).unwrap();
        assert!(c.outputs(&g).is_ok());

        let mut game_walker = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        game_walker.declare("change", other.as_bytes()).unwrap();
        let e = game_walker.outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the placement is Npc_Other, not Npc_Villager"), "{e}");
    }

    #[test]
    fn a_points_stop_is_the_rails_own() {
        let mut c = Content::new("a/b", "");
        c.declare(
            "path",
            br#"{"id": "Beat", "map": "Village", "age": "adult", "curve": "straight", "points": [
                {"at": [0, 0, 0], "wait": 4, "animation": "Act_LookAround", "face": 90}, [6, 0, 0],
                {"at": [6, 0, 8], "wait": 1.5}]}"#,
        )
        .unwrap();
        let out = c.outputs(&Game::default()).unwrap();
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/rails-0.json"));
        let root = map.root.unwrap();
        let points = root.get("Rails").unwrap().as_array().unwrap()[0].get("Points").unwrap().as_array().unwrap();
        let stop = points[0].get("Dynamic").unwrap();
        assert_eq!(stop.get("WaitFrame"), Some(&Node::Float(120.0)), "four seconds of thirty frames");
        assert_eq!(stop.get("WaitASKeyName"), Some(&Node::string("Act_LookAround")));
        assert_eq!(stop.get("IsAdjustPosAndDirToPoint"), Some(&Node::Bool(true)));
        let turn = points[0].get("Rotate").unwrap().as_array().unwrap();
        assert_eq!(turn[0], Node::Float(0.0));
        assert!(matches!(turn[1], Node::Float(y) if (y - std::f32::consts::FRAC_PI_2).abs() < 1e-6), "{turn:?}");
        assert!(points[1].get("Dynamic").is_none() && points[1].get("Rotate").is_none());
        let stop = points[2].get("Dynamic").unwrap();
        assert_eq!(stop.get("WaitFrame"), Some(&Node::Float(45.0)));
        assert!(stop.get("WaitASKeyName").is_none() && stop.get("IsAdjustPosAndDirToPoint").is_none());
        assert!(points[2].get("Rotate").is_none());
    }

    #[test]
    fn a_schedule_makes_its_places_its_links_and_its_day() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare(
                "path",
                br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
                    "points": [[0, 0, 0], [8, 0, 0], [8, 0, 6]]}"#,
            )
            .unwrap();
        let def = format!(
            r#"{{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult", "actions": [
                {{"at": "6:00", "walk": "{rail}"}},
                {{"at": "12:30", "go": [4, 0, 2], "face": 180, "animation": "Act_Think_Wait"}},
                {{"at": "20:00", "go": [1, 0, 30], "gait": "run"}}]}}"#
        );
        c.declare("schedule", def.as_bytes()).unwrap();
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let file = "Banc/Village/Village_Adult_Static.bcett.byml.zs";
        let anchor = |n| anchor_hash("a/b", file, 0x00a1_b2c3_d4e5_f607, n);

        // the places, then the walker's rail and links, in their files' order
        let mut order = ["patches/walk-0.json", "patches/rails-0.json", "patches/anchors-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"));
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/anchors-0.json"));
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let actors = root.get("Actors").unwrap().as_array().unwrap();
        assert_eq!(actors.len(), 3);
        assert_eq!(actors[1].get("Gyaml"), Some(&Node::string("AnchorAction1")));
        assert_eq!(actors[1].get("Hash"), Some(&Node::UInt64(anchor(1))));
        assert_eq!(actors[1].get("Phive").unwrap().get("Placement").unwrap().get("ID"), Some(&Node::UInt64(anchor(1))));
        assert!(matches!(actors[1].get("SRTHash"), Some(Node::UInt(_))));
        let turn = actors[1].get("Rotate").unwrap().as_array().unwrap();
        assert!(matches!(turn[1], Node::Float(y) if (y - std::f32::consts::PI).abs() < 1e-6), "{turn:?}");
        assert_eq!(actors[2].get("Gyaml"), Some(&Node::string("AnchorAction2")));
        assert!(actors[2].get("Rotate").is_none(), "no way to face: as it arrives");
        let villager = &actors[0];
        assert_eq!(villager.get("Rails").unwrap().len(), 1);
        let links = villager.get("Links").unwrap().as_array().unwrap();
        assert_eq!(
            links.iter().map(|l| l.get("Dst").cloned()).collect::<Vec<_>>(),
            [Some(Node::UInt64(anchor(1))), Some(Node::UInt64(anchor(2)))]
        );
        assert_eq!(links[0].get("Src"), Some(&Node::UInt64(0x00a1_b2c3_d4e5_f607)));
        // (placed at (1, 0, 2): the far place (1, 0, 30) is 28 away, further than the loop)
        assert_eq!(villager.get("MoveRadius"), Some(&Node::Float(28.0)));

        let mut schedule = village_schedule();
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let story = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(story.get("ActionSchedule"), root.get("DefaultSchedule").unwrap().get("ActionSchedule"));
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions.len(), 3);
        let field = |i: usize, key: &str| actions[i].get(key).cloned();
        for i in 0..3 {
            assert_eq!(field(i, "ActionTimeDivision"), Some(Node::UInt(2_456_755_292)), "Free");
        }
        assert_eq!(field(0, "ActionType"), Some(Node::UInt(1_644_798_398)), "Wander1");
        assert_eq!(field(1, "ActionType"), Some(Node::UInt(4_013_411_249)), "Action1");
        assert_eq!(field(2, "ActionType"), Some(Node::UInt(3_610_578_669)), "Action2");
        assert_eq!((field(0, "StartTime"), field(0, "StartTime_Minutes")), (Some(Node::UInt(6)), Some(Node::UInt(0))));
        assert_eq!(
            (field(1, "StartTime"), field(1, "StartTime_Minutes")),
            (Some(Node::UInt(12)), Some(Node::UInt(30)))
        );
        assert_eq!(field(2, "StartTime"), Some(Node::UInt(20)));
        let there = actions[1].get("Setting").unwrap();
        assert_eq!(there.get("ArrivalAS"), Some(&Node::string("Act_Think_Wait")));
        assert_eq!(there.get("IsAlignmentWaitPosition"), Some(&Node::Bool(true)));
        assert_eq!(there.get("MovingAS"), None);
        let far = actions[2].get("Setting").unwrap();
        assert_eq!(far.get("MovingAS"), Some(&Node::string("Run")));
        assert!(far.get("ArrivalAS").is_none() && far.get("IsAlignmentWaitPosition").is_none());

        // a schedule that only goes to places names no rail
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "actions": [{"go": [4, 0, 2]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        assert!(!out.iter().any(|o| o.path.starts_with("patches/rails")));
        let walk = String::from_utf8_lossy(output(&out, "patches/walk-0.json")).into_owned();
        assert!(walk.contains("\"link\"") && !walk.contains("\"rail\""), "{walk}");
        let day = String::from_utf8_lossy(output(&out, "patches/schedule-0.json")).into_owned();
        assert!(day.contains("3710534274") && !day.contains("StartTime"), "one action holds at every hour: {day}");
    }

    #[test]
    fn a_mods_own_actor_patrols_by_a_schedule_of_its_pack() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let actor = c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager"}"#).unwrap();
        let placed = c
            .declare(
                "place",
                format!(
                    r#"{{"id": "Post", "map": "Village", "age": "adult", "layer": "static", "actor": "{actor}",
                        "position": [2, 0, 0]}}"#
                )
                .as_bytes(),
            )
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "{placed}", "gait": "run"}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        assert!(!out.iter().any(|o| o.path.starts_with("patches/schedule")), "the game's actor's schedule is left");
        let change = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "{placed}", "actor": "Npc_Other"}}"#);
        c.declare("change", change.as_bytes()).unwrap();
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert!(e.to_string().contains(&format!("the placement is Npc_Other, not {actor}")), "{e}");
        let spec = String::from_utf8_lossy(output(&out, &format!("packs/{actor}.txt"))).into_owned();
        assert_eq!(
            spec,
            format!(
                "longshot content pack 1\nname {actor}\nfrom Npc_Villager\ncomponent AIScheduleRef \
                 packs/{actor}/AIScheduleRef.json\n"
            )
        );
        // (the copied actor's schedule file, changed by the pack builder as a component of the new actor's)
        let mut schedule = village_schedule();
        let patch = output(&out, &format!("packs/{actor}/AIScheduleRef.json"));
        assert!(String::from_utf8_lossy(patch).starts_with("{\"target\": \"component\""));
        applied(&mut schedule, patch);
        let root = schedule.root.unwrap();
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        assert_eq!(actions[0].get("Setting").unwrap().get("MovingAS"), Some(&Node::string("Run")));
        // the mod's placement, then its rail's reference: the walk's patch applies after the placement's
        let mut order = ["patches/walk-0.json", "patches/place-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"));
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/place-0.json"));
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let guard = &root.get("Actors").unwrap().as_array().unwrap()[1];
        assert_eq!(guard.get("Gyaml"), Some(&Node::string(&actor)));
        assert_eq!(guard.get("Rails").unwrap().len(), 1);
        assert_eq!(guard.get("MoveRadius"), Some(&Node::Float(6.0)));
    }

    #[test]
    fn a_schedules_actions_start_from_the_games_own_of_their_kind() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let def = format!(
            r#"{{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult", "actions": [
                {{"at": "6:00", "walk": "{rail}"}},
                {{"at": "12:30", "go": [4, 0, 2], "animation": "Act_Think_Wait"}},
                {{"at": "20:00", "go": [1, 0, 30], "gait": "run"}}]}}"#
        );
        c.declare("schedule", def.as_bytes()).unwrap();
        // (the game's day: a seat at a place first, then a run along its rail; each with its own keys and the
        // character's, its emotion a U32 and a float of its own)
        let action = |kind: &str, setting: Vec<(&str, Node)>| {
            dict(vec![("ActionType", Node::UInt(crate::patch::flag_hash(kind.as_bytes()))), ("Setting", dict(setting))])
        };
        let seat = action(
            "Action1",
            vec![
                ("ArrivalAS", Node::string("Sit")),
                // (an empty key: a uint under it would need a path, so it stays out)
                ("", Node::UInt(4)),
                ("Emotion", Node::UInt(7)),
                ("GatheringStateType", Node::UInt(3)),
                ("IsAlignmentWaitPosition", Node::Bool(true)),
                ("PostureTypeWhenWait", Node::UInt(9)),
                ("RainyArrivalAS", Node::string("Shelter")),
                ("WaitArrivalAS", Node::string("Sit_Wait")),
            ],
        );
        let mut run = action(
            "Wander1",
            vec![
                ("Emotion", Node::UInt(5)),
                ("FloatMax", Node::Float(f32::MAX)),
                ("FloatMin", Node::Float(f32::MIN)),
                ("IntervalNearBalloonRegularly", Node::Float(2.5)),
                ("MovingAS", Node::string("Run")),
                ("Nested", dict(vec![])),
                ("Nothing", Node::Null),
                ("NotText", Node::String(vec![b'A', 0xFF])),
                // (an empty key: a null under it is written in the list, which needs no path)
                ("", Node::Null),
            ],
        );
        // (a key that is not UTF-8: no patch can name it)
        if let Some(Node::Dict(s)) = run.as_dict_mut().and_then(|d| d.get_mut("Setting")) {
            s.insert(vec![b'K', 0xFE], Node::Bool(true));
        }
        let file = byml(dict(vec![
            ("ConditionalSchedule", Node::Array(vec![dict(vec![("ConditionFlag", Node::string("Story_IsAfter"))])])),
            ("DefaultSchedule", dict(vec![("ActionSchedule", Node::Array(vec![seat, run]))])),
        ]));
        let mut game = village();
        game.schedule = GameSchedule::read(game.schedule.file.clone(), file.root.as_ref());
        assert_eq!((game.schedule.conditional.as_slice(), game.schedule.actions), (&[false][..], true));
        assert_eq!(game.schedule.game_actions.len(), 2, "the default's and the story's one");
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = file.clone();
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        let setting = |i: usize| actions[i].get("Setting").unwrap();
        // (the walk: from the game's walk, though its first action is a seat; its run left out)
        let walk = setting(0);
        assert_eq!(walk.get("Emotion"), Some(&Node::UInt(5)));
        assert_eq!(walk.get("IntervalNearBalloonRegularly"), Some(&Node::Float(2.5)));
        assert_eq!(walk.get("MovingAS"), None);
        assert_eq!(walk.get("Nested"), None, "only values, no containers");
        // (the float's ends read back as the same floats; a null kept a null; what is not UTF-8 left out)
        assert_eq!(walk.get("FloatMax"), Some(&Node::Float(f32::MAX)));
        assert_eq!(walk.get("FloatMin"), Some(&Node::Float(f32::MIN)));
        assert_eq!(walk.get("Nothing"), Some(&Node::Null));
        assert_eq!(walk.get("NotText"), None);
        assert_eq!(walk.get([b'K', 0xFE]), None);
        assert_eq!(walk.get(""), Some(&Node::Null), "a null under an empty key, in the list");
        assert_eq!(walk.get("WaitMovePostTalkTime"), Some(&Node::Int(0)), "the walk's own when the game's has none");
        // (the places: from the game's place, its arrival, gathering and rain left out, the schedule's own over it)
        let there = setting(1);
        assert_eq!(there.get("ArrivalAS"), Some(&Node::string("Act_Think_Wait")));
        assert_eq!(there.get("Emotion"), Some(&Node::UInt(7)));
        assert_eq!(there.get("PostureTypeWhenWait"), Some(&Node::UInt(9)), "the posture of the game's place");
        assert_eq!(there.get(""), None, "a uint under an empty key has no path");
        for key in ["GatheringStateType", "IsAlignmentWaitPosition", "RainyArrivalAS", "WaitArrivalAS"] {
            assert_eq!(there.get(key), None, "{key}");
        }
        let far = setting(2);
        assert_eq!(far.get("ArrivalAS"), None, "the game place's arrival is not this place's");
        assert_eq!(far.get("MovingAS"), Some(&Node::string("Run")));
        assert_eq!(far.get("Emotion"), Some(&Node::UInt(7)));
        // (the story's schedule had no actions: nothing of the game's to start from)
        let story = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[0];
        let story = story.get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(story[0].get("Setting").unwrap().get("Emotion"), None);
        assert_eq!(story[0].get("Setting").unwrap().get("WaitMovePostTalkTime"), Some(&Node::Int(0)));
        // (a walk of a schedule with no walk of the game's, only its seat: the seat's own keys, no posture)
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607"}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        game.schedule.game_actions[0].retain(|a| a.kind == crate::patch::flag_hash(b"Action1"));
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = file;
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let walk = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap()[0]
            .get("Setting")
            .unwrap()
            .clone();
        assert_eq!(walk.get("Emotion"), Some(&Node::UInt(7)));
        assert_eq!(walk.get("PostureTypeWhenWait"), None, "a seat's posture is not a walk's");
        assert_eq!(walk.get("ArrivalAS"), None);
    }

    #[test]
    fn a_schedule_too_big_for_one_patch_is_refused() {
        // (the game's schedule: one default schedule, its walk with these settings)
        let game_with = |setting: Vec<(String, Node)>| {
            let walk = GameAction { kind: crate::patch::flag_hash(SCHEDULE_WANDER.as_bytes()), setting };
            let mut game = village();
            game.schedule = GameSchedule { game_actions: vec![vec![walk]], ..GameSchedule::named("Npc_Villager") };
            game
        };
        let made = |game: &Village| {
            patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "")
                .outputs(&Game { files: Some(game), ..Game::default() })
        };
        let refused = |game: &Village, why: &str| {
            let e = made(game).unwrap_err();
            assert!(matches!(e, OutputError::Patrol { .. }), "{e:?}");
            assert!(e.to_string().contains("too many states and settings for one patch"), "{e}");
            assert!(e.to_string().contains(why), "{e}");
        };
        // (the patch it writes, read back by the patch reader: it takes it)
        let taken = |game: &Village| {
            let out = made(game).unwrap();
            let text = output(&out, "patches/schedule-0.json").to_vec();
            let p = crate::patch::Patch::parse(&text).unwrap_or_else(|e| panic!("{e}"));
            (text.len(), p)
        };

        // the ops: one uint a setting is one op, beside the list's and the two names' (3); about 103 bytes each, so
        // 10,000 ops are under the bytes
        let uints = |n: u32| (0..n).map(|k| (format!("K{k}"), Node::UInt(1))).collect::<Vec<_>>();
        let (bytes, p) = taken(&game_with(uints(9997)));
        assert_eq!(p.ops.len(), crate::patch::OPS);
        assert!(bytes < crate::patch::MAX, "{bytes}");
        refused(&game_with(uints(9998)), "10001 ops");

        // the bytes: a string is written in the list, no op of its own; the file one byte under the reader's limit
        // is taken, at its limit refused
        let text = |n: usize| vec![("Long".to_owned(), Node::String(vec![b'a'; n]))];
        let (base, _) = taken(&game_with(text(0)));
        let fits = crate::patch::MAX - 1 - base;
        let (bytes, _) = taken(&game_with(text(fits)));
        assert_eq!(bytes, crate::patch::MAX - 1);
        refused(&game_with(text(fits + 1)), &format!("{} bytes", crate::patch::MAX));
    }

    #[test]
    fn a_slot_without_a_table_makes_nothing() {
        let mut c = Content::new("a/b", "");
        c.declare("item", br#"{"id": "I", "from": "Item_A", "slot": {"with": "Item_B"}}"#).unwrap();
        let e = c.outputs(&Game::default()).unwrap_err();
        assert!(matches!(e, OutputError::NoPouchTable { .. }), "{e:?}");
        assert!(e.to_string().contains("UI/Pouch/PouchTable"), "{e}");
    }

    #[test]
    fn independent_slots_leave_the_donors_button_and_upgrades_in_place() {
        use crate::byml::Dict;
        struct Pouch(Vec<u8>);
        impl GameFiles for Pouch {
            fn model_of(&self, _: &str) -> Result<GameModel, String> {
                unreachable!()
            }
            fn file(&self, _: &str) -> Option<Vec<u8>> {
                Some(self.0.clone())
            }
            fn schedule_of(&self, _: &str) -> Result<GameSchedule, String> {
                unreachable!()
            }
            fn animations_of(&self, _: &str) -> Result<Vec<String>, String> {
                unreachable!()
            }
            fn plays(&self, _: &[String], _: &[&str]) -> bool {
                unreachable!()
            }
        }
        let mut alt = Dict::new();
        alt.insert("ActorShort", Node::String(b"Item_Tool".to_vec()));
        alt.insert("PouchActorShort", Node::String(b"Pouch_Tool".to_vec()));
        let mut row = Dict::new();
        row.insert("BtnName", Node::String(b"Pa_Original".to_vec()));
        row.insert("Actor", Node::Array(vec![Node::Dict(alt)]));
        let mut table = Dict::new();
        table.insert("ItemArray", Node::Array(vec![Node::Dict(row)]));
        let rom = Pouch(Document { big_endian: false, version: 7, root: Some(Node::Dict(table)) }.write().unwrap());
        let mut c = Content::new("test/tools", "");
        let actor = c.declare("item", br#"{"id":"Tool","from":"Item_Tool","slot":{"id":"Primary"}}"#).unwrap();
        assert!(c.declare("item", br#"{"id":"Other","from":"Item_Tool","slot":{"id":"Primary"}}"#).is_err());
        assert!(
            c.declare("item", br#"{"id":"Other","from":"Item_Tool","slot":{"with":"Item_Tool","id":"X"}}"#).is_err()
        );
        c.declare("item", br#"{"id":"Upgrade","from":"Item_Tool","slot":{"with":"Item_Tool"}}"#).unwrap();
        let game = Game { files: Some(&rom), pouch_table: Some("table"), ..Game::default() };
        let patch = c.pouch_patch(&game).unwrap().unwrap();
        let json = crate::json::parse(&patch.0).unwrap();
        let ops = json.get("ops").unwrap().as_array().unwrap();
        assert_eq!(ops.len(), 2);
        assert_eq!(str_field(&ops[0], "path"), Some("ItemArray/-"));
        let row = ops[0].get("value").unwrap();
        assert_eq!(str_field(row, "BtnName").unwrap(), format!("Pa_{}_Primary", c.word));
        let alt = &row.get("Actor").unwrap().as_array().unwrap()[0];
        assert_eq!(str_field(alt, "ActorShort"), Some(actor.as_str()));
        assert_eq!(str_field(alt, "PouchActorShort"), Some("Pouch_Tool"));
        assert_eq!(str_field(&ops[1], "path"), Some("ItemArray/0/Actor/-"));
    }
}
