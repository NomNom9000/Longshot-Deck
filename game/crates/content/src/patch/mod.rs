//! Typed patches: what a mod's `patches/` folder (and the content stage) says to change in the game's BYML files, read
//! strictly and applied. Ported from `host/mod_patch.c/h`; docs/modding/files.md is the mod author's guide.
//!
//! A patch file is one JSON object (UTF-8, under [`MAX`] bytes):
//!
//! ```json
//! { "target": "Component/EnemyParam/Octorok.game__component__EnemyParam.bgyml",
//!   "ops": [ { "op": "set", "path": "Life", "value": 12 },
//!            { "op": "set", "path": "Speed", "value": 1.5, "type": "float" },
//!            { "op": "add", "path": "Drops/-", "value": { "Name": "Rupee", "Count": 1 } },
//!            { "op": "remove", "path": "Unused" } ] }
//! ```
//!
//! `"target"` is a BYML file: a RomFS path, or a path inside the packs. `"ops"` apply in their order. A path names a
//! node from the document's root, its parts between `/` (a leading `/` allowed; `~1` is a `/` and `~0` a `~` inside a
//! part, as in a JSON pointer): a dictionary's key, an array's index, a hash map's key as a number (`0x...` or decimal).
//!
//! - `set`: the node at the path takes the value. A scalar keeps its type unless `"type"` names one; a container, or a
//!   value that is an object or an array, is replaced by the value's own type (an object a dictionary, even over a hash
//!   map).
//! - `add`: the value is put in at the path: under a new key of a dictionary or hash map, or into an array before the
//!   index (`-`: at its end). With `"from"` in place of the value, a copy of the node at that path of the file is put
//!   in, and `"set"` (an object of paths inside the copy and their values) sets each path in the copy where it has it
//!   and adds it where not, as a rows add that copies does; a set there that fails fails the op.
//! - `remove`: the node at the path is taken out.
//!
//! `"type"` names a value's type where it is not the node's or not plain from the JSON: bool, int (32-bit), uint,
//! float, int64, uint64, double, string, null. Without it a new value is: a JSON whole number an int (an int64 past 32
//! bits, a uint64 past that), another number a float, a string a string, true/false a bool, null a null, an array an
//! array, an object a dictionary. Other keys of the file or of an op are an error, except `"description"` and keys
//! starting with `$`.
//!
//! Five more kinds, each a file with its own key in place of `"ops"` (one kind a file):
//!
//! - `"rows"`: rows of a data table by its key column (`"column"`, `"__RowId"` when left out): `add` (from `"value"`, the
//!   whole row, or `"from"`, a copy of another row, then `"set"`: an object of path: value inside the row), `set`
//!   (`"path"` inside the row of `"key"`), `remove`.
//! - `"placements"`: actors placed in a map's file, by their 64-bit `"hash"` written `"0x..."`: `add` appends `"value"`
//!   with its Hash and Phive/Placement/ID set to the hash; `set` changes `"path"` inside the placement; `remove`. A
//!   `set` with `"rail"` (a rail's hash) in place of a path and value makes the placement follow that rail of the file:
//!   its `Rails` names the rail (in place of one of the same kind it named) and its `MoveRadius` reaches it. A `set`
//!   with `"link"` (a placement's hash) links it to that placement of the file the same way: its `Links` leads there
//!   (in place of its link to a placement of the same actor), and its `MoveRadius` reaches it.
//! - `"rails"`: a map's rails (the paths its actors follow), by their 64-bit `"hash"`: `add` appends `"value"` with its
//!   Hash set and every number of the game's type (a point's `Hash` a uint64, written `"0x..."` or as a number; its
//!   `Translate`, `Control0`, `Control1`, `Rotate` and distances floats); `set` changes `"path"` inside the rail;
//!   `remove`.
//! - `"texts"`: entries of a message file inside a text archive, by `"label"`: `"file"` names the member; `set` gives the
//!   label `"text"`, `remove` takes it out; `"create": true` makes the file when the archive lacks it. Applied by
//!   [`crate::text`], not here.
//! - `"flags"`: new flags in the game's flag list (only `add`): `"name"`, `"kind"` (bool, int, float, uint, enum, string,
//!   bool64), `"default"`, `"values"` (an enum's names), `"reset"`; a bool64 is a saved flag (`"saved": true`) named by
//!   its 64-bit key. See [`FlagKind`] and the C header's long comment, kept in docs/modding/files.md.
//!
//! - `"flow"`: new events in an event flow (`Event/EventFlow/<name>.bfevfl.zs`), by the flow's own event names:
//!   `action` (`"id"`, `"actor"`, `"action"`, `"params"`, `"next"`), `branch` (`"id"`, `"before"`, `"flag"`,
//!   `"then"`), `switch`, `subflow` (`"id"`, `"flowchart"`, `"entry"`, `"params"`, `"next"`), `entry` and `actor`.
//!   Applied by [`crate::evfl`], not here; flow patches never conflict.
//!
//! - `"links"`: sound sets of the sound links (`SLink2/slink2.Product.<n>.bslnk.zs`), by name: `fallback` (`"user"`, the
//!   set changed; `"use"`, the set whose sounds it plays, its own where that set has none; `"own"`, `"voices"`,
//!   `"keep"`, `"drop"`, `"skip"` and `"map"`, which of its own, and which play as that set's: [`OwnSounds`]). Applied
//!   to the sound links by [`crate::xlink`]; to the sound lists
//!   (`Sound/ResourceListPack/BarslistPack.Product.<n>.byml.zs`) here, `user`'s lists given `use`'s names. Links
//!   patches never conflict: two mods' fallbacks for one set chain, the later's set first.
//!
//! Each op of the keyed kinds has a path for conflicts and the log: the key (escaped as a JSON pointer's part), then the
//! op's own path inside the row or placement. So two mods setting one row's field to different values conflict as two
//! keys do.
//!
//! **Deferred ops.** A `set` or `remove` of `"rows"`, `"placements"` or `"rails"` may name `"where"` (a [`Select`]) in
//! place of its key or hash: the rows, placements or rails it matches, found as the op is applied, on the file as the
//! ops before it (this patch's, and the patches of the mods above) left it. Each match is an op of its own, keyed as if
//! written out (the one a keyed op reaches: the first of its key or hash), and counts toward [`OPS`] (its value,
//! once a match, toward [`WRITES`]);
//! [`Applied::resolved`] gives the patch so, with the matches that applied, which is what [`conflicts`] compares. A map
//! without `Actors` or `Rails` has none to match. A number of a `"where"` equals an integer by the whole number its
//! text is exactly (`value::Num::whole`).
//! A `set`'s value `{"$add": x}`, `{"$mul": x}` or `{"$atLeast": x}` (a [`Relative`]) changes the number there, in every
//! kind but texts, flags and flows: the number keeps its type (an integer rounded, as [`Relative::change`] says; changed
//! by a whole `x` exactly as written, [`Operand`]).
//!
//! **JSON.** The file is read by [`strict_json`] (the C's rules, limits and wording, by
//! [`strict_json::Rules::CONTENT`]), each number keeping how it was written (the `value` module).
//! The C's reader refused a number written with 512 characters or more (taken here); a whole number past 64 bits, or `-0`, reads as
//! a float here where the C took it for a whole number (and then refused it as not fitting).

mod apply;
mod parse;
pub(crate) mod value;

pub(crate) use apply::glob;
pub use apply::{apply, apply_sound_list_op, sound_list_holds, sound_list_needs};

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::byml::Node;
/// A patch path's parts as a patch file's op reads them (a JSON pointer's: a leading `/` allowed, `~1` and `~0`
/// unescaped); `None` when it is no path an op takes.
#[must_use]
pub fn path_parts(path: &str) -> Option<Vec<String>> {
    parse::split_path(path).ok()
}

use crate::json::Json;
use value::Value;

/// Bytes of a patch file: it must be shorter than this.
pub const MAX: usize = 1 << 20;
/// Ops in one file, at most.
pub const OPS: usize = 10000;
/// Bytes the `"where"` ops of one file may write in all, at most: each `set`'s value (`value::Value::size`) times the
/// matches it is written to. The ops written out are bounded by the file's own size ([`MAX`]); a `"where"` repeats its
/// value for each match, so without this a large value set on thousands of matches would grow the document without
/// bound.
pub const WRITES: usize = 16 << 20;
/// Arrays and objects inside each other, at most.
pub const DEPTH: usize = 64;
/// Parts of one path, at most.
pub const PARTS: usize = 64;
/// A row's key, a label or a flag's name: shorter than this many bytes.
pub const KEY_MAX: usize = 256;

/// Sound names a links op's `keep`, `drop`, `skip` and `map` hold at most, each ([`OwnSounds`]).
pub const SOUND_NAMES_MAX: usize = 256;

/// A sound name of a links op's `"keep"`, `"drop"`, `"skip"` or `"map"`: 1 to [`KEY_MAX`] bytes, no control character
/// (`*` stands for any run of characters; not in a `map` target).
#[must_use]
pub fn sound_name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= KEY_MAX && !s.chars().any(char::is_control)
}

/// An enum flag's names, at most.
pub const FLAG_VALUES: usize = 512;
/// A string flag's bytes, its NUL included: its text is shorter.
pub const FLAG_TEXT: usize = 64;

/// What an op does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    /// The node at the path takes the value.
    Set,
    /// The value is put in at the path.
    Add,
    /// The node at the path is taken out.
    Remove,
}

/// Which kind of patch a file is: the key its ops are under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchKind {
    /// `"ops"`: parameter keys by path.
    Keys,
    /// `"rows"`: a table's rows by key.
    Rows,
    /// `"placements"`: a map's placements by hash.
    Placements,
    /// `"texts"`: a message file's labels.
    Texts,
    /// `"flags"`: new entries of the game's flag list.
    Flags,
    /// `"rails"`: a map's rails by hash.
    Rails,
    /// `"flow"`: new events in an event flow, by its events' names ([`crate::evfl`]).
    Flow,
    /// `"links"`: sound sets given another's sounds in the sound links, their own as the fallback ([`crate::xlink`]).
    Links,
}

impl PatchKind {
    /// The file's key of the kind ("ops", "rows" ...).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            PatchKind::Keys => "ops",
            PatchKind::Rows => "rows",
            PatchKind::Placements => "placements",
            PatchKind::Texts => "texts",
            PatchKind::Flags => "flags",
            PatchKind::Rails => "rails",
            PatchKind::Flow => "flow",
            PatchKind::Links => "links",
        }
    }
}

/// A flag's kind, each the list of the game's flag list it goes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagKind {
    /// `Bool`.
    Bool,
    /// `Int`.
    Int,
    /// `Float`.
    Float,
    /// `UInt`.
    UInt,
    /// `Enum`.
    Enum,
    /// `String64`.
    String,
    /// `Bool64bitKey`: a saved flag, named by its 64-bit key.
    Bool64,
}

impl FlagKind {
    const ALL: [FlagKind; 7] = [
        FlagKind::Bool,
        FlagKind::Int,
        FlagKind::Float,
        FlagKind::UInt,
        FlagKind::Enum,
        FlagKind::String,
        FlagKind::Bool64,
    ];

    /// The list of the flag list it goes into ("Bool", "String64", "Bool64bitKey" ...).
    #[must_use]
    pub fn list(self) -> &'static str {
        match self {
            FlagKind::Bool => "Bool",
            FlagKind::Int => "Int",
            FlagKind::Float => "Float",
            FlagKind::UInt => "UInt",
            FlagKind::Enum => "Enum",
            FlagKind::String => "String64",
            FlagKind::Bool64 => "Bool64bitKey",
        }
    }
    /// Its name as a patch writes it ("bool", "string", "bool64" ...).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            FlagKind::Bool => "bool",
            FlagKind::Int => "int",
            FlagKind::Float => "float",
            FlagKind::UInt => "uint",
            FlagKind::Enum => "enum",
            FlagKind::String => "string",
            FlagKind::Bool64 => "bool64",
        }
    }
    /// The kind of a name as a patch writes it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<FlagKind> {
        FlagKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// Which of a set's own sounds a links op keeps beside the sounds of the set it uses ([`crate::xlink`]): `own`, the
/// rule, then the author's say by sound name (a name, `*` standing for any run of characters): `keep`, own sounds
/// played wherever their trigger is, `drop`, own sounds never played (`drop` wins), and `map`, own sounds played as a
/// sound of the used set; `skip`, the used set's sounds no trigger plays; and `voices`, whether its own voice lines
/// play at all (`theirs`: only the used set's, but those `keep` or `map` names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnSounds {
    /// The rule for the set's own sounds.
    pub own: Own,
    /// Whether its own voice lines (the sounds of a voice group) play where the rule plays its own.
    pub voices: Voices,
    /// Own sounds played wherever their trigger is, beside the used set's for the same moment.
    pub keep: Vec<String>,
    /// Own sounds never played.
    pub drop: Vec<String>,
    /// The used set's sounds no trigger plays (its own triggers, nor one of this set's that would play it): sounds of
    /// that set that would sound a moment wrongly for this actor. The game's code asking for one by name still plays
    /// it.
    pub skip: Vec<String>,
    /// Own sounds played as a sound of the used set: each a name of its own (`*` any run of characters) and the used
    /// set's sound it plays in its place, the first that takes a name its own (not a dropped one, nor one the used set
    /// has itself).
    pub map: Vec<(String, String)>,
}

/// The rule for a set's own sounds beside the set it uses (`"own"` of a links op).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Own {
    /// `"moves"`: its own sounds only for the moments (an action, by its name in any slot; a property) the used set
    /// has none for; in a moment of its own where one of its sounds is one the used set has, only that one.
    #[default]
    Moves,
    /// `"all"`: its own sounds for every trigger the used set lacks (by slot and action, property, always), even where
    /// the used set sounds the same moment under another trigger: both may play at once.
    All,
    /// `"none"`: none of its own, but those `keep` names.
    None,
}

/// Whose voice lines a set plays beside the set it uses (`"voices"` of a links op). A voice line is a sound whose every
/// sound file is in a sound group of voices (a group whose name ends in `Voice`, as the game's `PlayerVoice` and
/// `ActorVoice`), the rest its effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Voices {
    /// `"own"`: its own voice lines as the rule plays its own sounds.
    #[default]
    Own,
    /// `"theirs"`: none of its own voice lines (the used set's play where it has them), but those `keep` or `map`
    /// names; its effects as the rule plays them.
    Theirs,
}

impl Voices {
    /// The choice `"voices"` names.
    #[must_use]
    pub fn of(name: &str) -> Option<Voices> {
        match name {
            "own" => Some(Voices::Own),
            "theirs" => Some(Voices::Theirs),
            _ => None,
        }
    }
}

impl Own {
    /// The rule `"own"` names.
    #[must_use]
    pub fn of(name: &str) -> Option<Own> {
        match name {
            "moves" => Some(Own::Moves),
            "all" => Some(Own::All),
            "none" => Some(Own::None),
            _ => None,
        }
    }
}

/// One op of a patch.
#[derive(Debug, Clone)]
pub struct PatchOp {
    /// What it does.
    pub op: OpKind,
    /// Its path as written (for a keyed kind: the key escaped, then its path inside), for the log and conflicts.
    pub path: String,
    /// The path's parts, unescaped (a keyed kind's first part is its key).
    pub parts: Vec<String>,
    /// Its value: a set's or add's; a row add's or a keys add's `"set"` object when it copies; a texts set's text; a
    /// flag op's whole object. `None` for a remove.
    pub value: Option<Json>,
    /// The BYML type ([`crate::byml::kind`]) its `"type"` names.
    pub value_type: Option<u8>,
    /// A flag op's kind.
    pub flag: Option<FlagKind>,
    /// A row's key, the placement's or rail's hash as `"0x"` and 16 hex digits, a text's label, a flag's name; `None`
    /// for keys.
    pub key: Option<String>,
    /// A placement's or rail's hash; a flag's: its name's hash, or a bool64's key.
    pub hash: u64,
    /// A placements set's `"rail"`: the rail of the file the placement follows from now on.
    pub rail: Option<u64>,
    /// A placements set's `"link"`: the placement of the file this one is linked to from now on.
    pub link: Option<u64>,
    /// A row add's row copied; a keys add's path copied.
    pub from: Option<String>,
    /// A keyed set's or remove's `"where"`: the rows, placements or rails it changes, found as it is applied. Its key
    /// is then `None`, its path's first part `*`.
    pub select: Option<Select>,
    /// A set's value as a relative change of the number there (`{"$add": x}`, `{"$mul": x}`, `{"$atLeast": x}`).
    pub relative: Option<Relative>,
    /// The value with its numbers as written, what applying reads.
    pub(crate) raw: Option<Arc<value::Value>>,
    /// A links op's choice of the set's own sounds (`None`: the default, [`Own::Moves`]).
    pub sounds: Option<Box<OwnSounds>>,
}

/// A `"where"`: which rows, placements or rails of the file a set or remove changes. Each one given must match.
#[derive(Debug, Clone, PartialEq)]
pub struct Select {
    /// A name, `*` standing for any run of characters: a placement's actor (`"actor"`, its `Gyaml`), a row's key
    /// (`"key"`), a rail's `Gyaml` (`"gyaml"`).
    pub name: Option<String>,
    /// A path each one has (`"has"`): inside a placement's `Dynamic`, inside a row or a rail.
    pub has: Option<Vec<String>>,
    /// Paths (inside a placement's `Dynamic`, a row or a rail) and the value each one has there (`"params"` of a
    /// placement, `"fields"` of a row or rail): a number by its value, text, a bool, a null, an array item for item,
    /// an object by the keys it gives.
    pub(crate) fields: Vec<(Vec<String>, value::Value)>,
}

impl PatchOp {
    /// A texts op made directly, as [`Patch::parse`] makes one from `{"op": "set", "label": .., "text": ..}` (a set)
    /// or `{"op": "remove", "label": ..}`: for code that applies a text without a patch file, and for tests. The label
    /// is not checked here; [`crate::text::apply`] checks the text as it applies.
    #[must_use]
    pub fn text(op: OpKind, label: &str, text: Option<&str>) -> PatchOp {
        PatchOp {
            op,
            path: label.replace('~', "~0").replace('/', "~1"),
            parts: vec![label.to_owned()],
            value: text.map(|t| Json::String(t.to_owned())),
            value_type: None,
            flag: None,
            key: Some(label.to_owned()),
            hash: 0,
            rail: None,
            link: None,
            from: None,
            select: None,
            relative: None,
            raw: None,
            sounds: None,
        }
    }
}

/// A patch file read.
#[derive(Debug, Clone)]
pub struct Patch {
    /// The file it changes.
    pub target: String,
    /// `"from"`: the file the target is made from when neither the game nor a mod has the target (a new file: a flow of
    /// the mod's own made from one of the game's), the ops then applied to it.
    pub from: Option<String>,
    /// Its ops, in order.
    pub ops: Vec<PatchOp>,
    /// Its kind.
    pub kind: PatchKind,
    /// A rows patch's key column.
    pub column: Option<String>,
    /// A texts patch's message file inside the archive.
    pub file: Option<String>,
    /// A texts patch's `"create"`: the message file made when the archive lacks it.
    pub create: bool,
    /// A texts patch's `"replace"`: its sets change only labels the file has (a label it lacks is an op that does not
    /// apply, not a label added). A mod's game language's texts are these (docs/modding/i18n.md#game-languages).
    pub replace: bool,
}

/// Why a patch file is refused. Each message is the C's: where (a line of the file, or the op's number), then what.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    /// The file is [`MAX`] bytes or more.
    #[error("line 1: the file is over {max} bytes")]
    TooLarge {
        /// The limit.
        max: usize,
    },
    /// The text is not JSON by [`strict_json::Rules::CONTENT`].
    #[error("line {line}: {message}")]
    Json {
        /// Where.
        line: usize,
        /// What is wrong.
        message: String,
    },
    /// The file's object is not a patch (a key, the target, the ops' array...).
    #[error("line {line}: {why}")]
    File {
        /// The file's last line, where the C's reader stood.
        line: usize,
        /// What is wrong.
        why: String,
    },
    /// One op is wrong.
    #[error("op {op}: {why}")]
    Op {
        /// Its number, from 1.
        op: usize,
        /// What is wrong.
        why: String,
    },
}

impl Patch {
    /// A patch file read: its target, kind and ops, every rule checked.
    pub fn parse(text: &[u8]) -> Result<Patch, PatchError> {
        parse::parse(text)
    }

    /// The last op whose path is `path`, or one inside it, or one it is inside (by their text, `/` between parts):
    /// its index. What a conflict's path is, for which patch's value is used in the end.
    #[must_use]
    pub fn touches(&self, path: &str) -> Option<usize> {
        self.ops.iter().rposition(|o| path_over(&o.path, path) || path_over(path, &o.path))
    }
}

/// `a` is `b`, or one of `b`'s parents (by text).
fn path_over(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_start_matches('/'), b.trim_start_matches('/'));
    b.strip_prefix(a).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// How many new files may be made one from another (`from`) at most: one past them, or made from itself, is not made.
pub const FROM_MAX: usize = 16;

/// A patch file's `"target"` and `"from"` alone, read without the rest of [`Patch::parse`]'s work (its ops are skipped
/// as JSON, not read nor checked): which file it changes, and whether it may make it, for an index of patches by target
/// that parses only those a read needs. `None` when the text is no JSON object with a string `"target"`; a file with one
/// may still be no patch.
#[must_use]
pub fn head_of(text: &[u8]) -> Option<(String, Option<String>)> {
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    struct Head;
    impl<'de> Visitor<'de> for Head {
        type Value = (Option<String>, Option<String>);
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a patch file's object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let (mut target, mut from) = (None, None);
            while let Some(k) = map.next_key::<String>()? {
                if k == "target" && target.is_none() {
                    target = Some(map.next_value::<String>()?);
                } else if k == "from" && from.is_none() {
                    from = Some(map.next_value::<String>()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok((target, from))
        }
    }
    // (after the byte order mark a file may start with, as the patch itself is read: parse::without_bom)
    let mut d = serde_json::Deserializer::from_slice(parse::without_bom(text));
    let (target, from) = d.deserialize_map(Head).ok()?;
    Some((target?, from))
}

/// A patch file read and let go: `Ok` when it is one.
pub fn check(text: &[u8]) -> Result<(), PatchError> {
    Patch::parse(text).map(|_| ())
}

/// The saved flags (kind bool64) of a patch file: how many, 0 when it is not one.
#[must_use]
pub fn saved_flags(text: &[u8]) -> usize {
    match Patch::parse(text) {
        Ok(p) if p.kind == PatchKind::Flags => p.ops.iter().filter(|o| o.flag == Some(FlagKind::Bool64)).count(),
        _ => 0,
    }
}

/// A target's patch in the layers' order (the mod lowest in the list last: its ops win).
#[derive(Debug, Clone, Copy)]
pub struct PatchUse<'a> {
    /// The patch.
    pub patch: &'a Patch,
    /// Its mod's layer.
    pub layer: i32,
}

/// An op that did not apply.
#[derive(Debug, Clone, PartialEq)]
pub struct OpFailure {
    /// Its patch: the index into the uses given.
    pub patch: usize,
    /// Its index among the patch's ops.
    pub op: usize,
    /// Why, in the C's words.
    pub why: String,
}

/// What applying the uses did.
#[derive(Debug, Default)]
pub struct Applied {
    /// The ops applied (a `"where"`'s: each match applied).
    pub applied: usize,
    /// The ops that did not apply, in order.
    pub failures: Vec<OpFailure>,
    /// The `"where"` ops that matched nothing, as (use, op): no failure, said in the log.
    pub unmatched: Vec<(usize, usize)>,
    /// Each use's patch with its `"where"` ops made the ops of their matches that applied (`None`: it has none, it is
    /// as given); its ops keep no plain-JSON `value`, only what applying and [`conflicts`] read. What [`conflicts`]
    /// compares, by [`Applied::checked`]. Empty from an applier that takes no `"where"`.
    pub resolved: Vec<Option<Patch>>,
}

impl Applied {
    /// `uses` (those applied) with each patch that had a `"where"` resolved: what [`conflicts`] compares.
    #[must_use]
    pub fn checked<'a>(&'a self, uses: &[PatchUse<'a>]) -> Vec<PatchUse<'a>> {
        let mut out = uses.to_vec();
        for (u, p) in out.iter_mut().zip(&self.resolved) {
            if let Some(p) = p {
                u.patch = p;
            }
        }
        out
    }
}

/// A conflict between two uses: an op of a later use that writes where an op of an earlier use of another layer
/// wrote (the same path, or one inside the other) to another effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The shorter of the two ops' paths.
    pub path: String,
    /// The earlier use (whose write is lost).
    pub loser: usize,
    /// The later use (whose write wins).
    pub winner: usize,
}

/// Ops compared at most, over all pairs: patches larger than that are not compared further.
const CONFLICT_CHECKS: u64 = 4_000_000;

/// The conflicts among `uses`, once a path and pair. Two adds at an array's end (`-`) both apply and are no conflict;
/// the same set twice is none. A relative change (`$add`, `$mul`, `$atLeast`) below another write applies on top of it
/// and is no conflict; a set below a relative change wins and is one. Read from the ops alone, so it needs no document
/// ([`conflicts_in`] reads one): a `"where"` op is left out, and is compared once applied, by its matches
/// ([`Applied::checked`]). Each layer counts as a mod of its own name here ([`conflicts_in`] is given the mods' ids).
#[must_use]
pub fn conflicts(uses: &[PatchUse<'_>]) -> Vec<Conflict> {
    conflicts_in(uses, None, &|layer| layer.to_string())
}

/// [`conflicts`], with the document the uses apply to when there is one: two adds at one path then go by the place's
/// kind there (a keys or rows patch's). Into a list (at its end or at an index, or a list a row lacks, which the add
/// makes) both apply and are no conflict; into a map the first is kept and the second refused, so the first is used.
/// `mod_id` gives a layer's mod's id, the owner of a flag a flow patch names `":id"`.
#[must_use]
pub fn conflicts_in(
    uses: &[PatchUse<'_>],
    doc: Option<&crate::byml::Document>,
    mod_id: &dyn Fn(i32) -> String,
) -> Vec<Conflict> {
    conflicts_in_up_to(uses, doc, mod_id, CONFLICT_CHECKS)
}

/// [`conflicts`], comparing at most `max` ops (a test's own bound).
#[cfg(test)]
#[must_use]
pub(crate) fn conflicts_up_to(uses: &[PatchUse<'_>], max: u64) -> Vec<Conflict> {
    conflicts_in_up_to(uses, None, &|layer| layer.to_string(), max)
}

fn conflicts_in_up_to(
    uses: &[PatchUse<'_>],
    doc: Option<&crate::byml::Document>,
    mod_id: &dyn Fn(i32) -> String,
    max: u64,
) -> Vec<Conflict> {
    let mut out: Vec<Conflict> = Vec::new();
    let mut checks = 0u64;
    // (flow patches' new events never conflict: each mod's are its own, named after it; two mods' params ops that
    // set one param of one event to different values do)
    flow_conflicts(uses, mod_id, max, &mut checks, &mut out);
    // (flow patches left out before the pairs: many mods' flow patches would be pairs visited outside the bound)
    // (links patches chain, so none of them conflicts: crate::xlink::apply)
    let others: Vec<usize> =
        (0..uses.len()).filter(|&k| !matches!(uses[k].patch.kind, PatchKind::Flow | PatchKind::Links)).collect();
    for (n, &j) in others.iter().enumerate() {
        for &i in &others[..n] {
            if uses[i].layer == uses[j].layer {
                continue;
            }
            let (a, b) = (uses[i].patch, uses[j].patch);
            if a.kind != b.kind || matches!((&a.file, &b.file), (Some(x), Some(y)) if x != y) {
                continue;
            }
            for oa in a.ops.iter().filter(|o| o.select.is_none()) {
                for ob in b.ops.iter().filter(|o| o.select.is_none()) {
                    checks += 1;
                    if checks > max {
                        return out;
                    }
                    if !prefix_of(oa, ob) && !prefix_of(ob, oa) {
                        continue;
                    }
                    // (a relative change below changes what the write above made: both count)
                    if ob.relative.is_some() {
                        continue;
                    }
                    // (two adds at one path: into one list both apply; into a map the first stays)
                    let both_add = oa.op == OpKind::Add && ob.op == OpKind::Add && oa.parts.len() == ob.parts.len();
                    let read = doc.filter(|_| matches!(a.kind, PatchKind::Keys | PatchKind::Rows));
                    let list = both_add && read.map_or_else(|| appends(oa), |d| apply::into_list(d, a, oa));
                    // (into a map, two adds have one effect only of one value: "-" is a key there)
                    let same = if both_add && read.is_some() { same_value(oa, ob) } else { same_effect(oa, ob) };
                    if list || same {
                        continue;
                    }
                    let (loser, winner) = if both_add && read.is_some() { (j, i) } else { (i, j) };
                    let path = if oa.parts.len() <= ob.parts.len() { &oa.path } else { &ob.path };
                    if out.iter().any(|c| c.loser == loser && c.winner == winner && &c.path == path) {
                        continue;
                    }
                    out.push(Conflict { path: path.clone(), loser, winner });
                }
            }
        }
    }
    out
}

/// `a`'s path is `b`'s or one of its parents.
fn prefix_of(a: &PatchOp, b: &PatchOp) -> bool {
    a.parts.len() <= b.parts.len() && a.parts.iter().zip(&b.parts).all(|(x, y)| x == y)
}

/// Two mods' params ops that set one param of one event (by its name in the flow) to different values: each a
/// conflict, its path `<event>/<param>`, between the patches that wrote each mod's last value (a mod's later patch
/// file, or later op, sets over its earlier one, as the patches apply). Each mod's values are folded once; a compare
/// counts toward `max` with the other patches'. Only mods that set a param are paired, so each pair visited is a
/// compare counted. Two flags are compared by the game names the mods' ids give them (`mod_id`, by the layer).
fn flow_conflicts(
    uses: &[PatchUse<'_>],
    mod_id: &dyn Fn(i32) -> String,
    max: u64,
    checks: &mut u64,
    out: &mut Vec<Conflict>,
) {
    type Last<'a> = BTreeMap<(&'a str, &'a str), (&'a Value, usize)>;
    let mut by_layer: BTreeMap<i32, Last<'_>> = BTreeMap::new();
    for (u, used) in uses.iter().enumerate().filter(|(_, x)| x.patch.kind == PatchKind::Flow) {
        for o in &used.patch.ops {
            let Some(raw) = o.raw.as_deref().filter(|r| r.get("op").and_then(Value::as_str) == Some("params")) else {
                continue;
            };
            let (Some(event), Some(Value::Obj(set))) = (o.key.as_deref(), raw.get("set")) else { continue };
            let last = by_layer.entry(used.layer).or_default();
            for (param, v) in set {
                last.insert((event, param.as_str()), (v, u));
            }
        }
    }
    // (a pair's loser and winner are told apart by the uses' order, not the layers')
    let layers: Vec<(String, Last<'_>)> =
        by_layer.into_iter().filter(|(_, m)| !m.is_empty()).map(|(layer, m)| (mod_id(layer), m)).collect();
    // (two whole numbers as they are, an int param's; else a number by the f32 it is written as: 2 and 2.0 set a
    // float param alike)
    #[allow(clippy::cast_possible_truncation)]
    let same = |a: &Value, b: &Value| match (a, b) {
        (Value::Num(x), Value::Num(y)) if x.int.is_some() && y.int.is_some() => {
            let v = |(neg, mag): (bool, u64)| if neg { -i128::from(mag) } else { i128::from(mag) };
            x.int.map(v) == y.int.map(v)
        }
        (Value::Num(x), Value::Num(y)) => (x.value as f32).to_bits() == (y.value as f32).to_bits(),
        _ => a == b,
    };
    for j in 1..layers.len() {
        for i in 0..j {
            let ((mod_i, set_i), (mod_j, set_j)) = (&layers[i], &layers[j]);
            for (key, &(v, u)) in set_i {
                *checks += 1;
                if *checks > max {
                    return;
                }
                let Some(&(w, t)) = set_j.get(key) else { continue };
                // (a flag by its game name: `":id"` of two mods is two flags, and one's `":id"` is the other's
                // `"<mod>:id"`)
                let alike = match (v.as_str(), w.as_str()) {
                    (Some(x), Some(y)) if crate::evfl::is_flag_param(key.1) => {
                        crate::evfl::flag_name(mod_i, x) == crate::evfl::flag_name(mod_j, y)
                    }
                    _ => same(v, w),
                };
                if !alike {
                    // (one pair of mods names a param once: their maps hold each once)
                    let (loser, winner) = if u < t { (u, t) } else { (t, u) };
                    out.push(Conflict { path: format!("{}/{}", key.0, key.1), loser, winner });
                }
            }
        }
    }
}

/// An add at an array's end (a keys op whose last part is `-`, or a row's whose path inside the row ends so).
fn appends(o: &PatchOp) -> bool {
    o.op == OpKind::Add && (o.key.is_none() || o.parts.len() > 1) && o.parts.last().is_some_and(|p| p == "-")
}

fn same_effect(a: &PatchOp, b: &PatchOp) -> bool {
    if a.parts.len() != b.parts.len() || !prefix_of(a, b) || a.op != b.op {
        return false;
    }
    if a.op == OpKind::Remove || appends(a) {
        return true;
    }
    same_value(a, b)
}

/// Two ops write the same value (or copy the same thing).
fn same_value(a: &PatchOp, b: &PatchOp) -> bool {
    a.from == b.from && a.value_type == b.value_type && a.flag == b.flag && a.raw == b.raw
}

/// A relative change of a number, as the content stage's components give one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relative {
    /// `{"$add": x}`: the value plus x.
    Add(Operand),
    /// `{"$mul": x}`: the value times x.
    Mul(Operand),
    /// `{"$atLeast": x}`: the value, or x when it is less (so of several mods' the greatest holds, in any order). Where
    /// the value's type cannot hold x itself, the next one it holds above; past its range an integer is its greatest, and
    /// a float is refused.
    AtLeast(Operand),
}

/// A relative change's number as the patch wrote it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Operand {
    /// Its value, as a double holds it.
    pub value: f64,
    /// The whole number it is exactly, however it is written (`9007199254740993`, `1e3`), when it is one and fits an
    /// `i128`: what an integer is changed by, as `value` can round it.
    pub whole: Option<i128>,
}

impl Operand {
    /// The least double that is no less than the number written ([`Self::value`] may have rounded a whole one down).
    fn least(self) -> f64 {
        if self.whole.is_some_and(|w| (self.value as i128) < w) { self.value.next_up() } else { self.value }
    }
}

impl From<f64> for Operand {
    /// The double `x`: whole when it has no fraction (a double's whole value is exact).
    fn from(x: f64) -> Operand {
        Operand { value: x, whole: (x.fract() == 0.0 && x.abs() < 1e38).then_some(x as i128) }
    }
}

impl From<i128> for Operand {
    fn from(x: i128) -> Operand {
        Operand { value: x as f64, whole: Some(x) }
    }
}

/// Why [`Relative::change`] leaves a value as it was.
const NOT_A_NUMBER: &str = "the value there is not a number ($add, $mul and $atLeast change numbers)";

impl Relative {
    /// The number `n` changed. It keeps its type: an integer is rounded to the nearest (half away from zero) and kept
    /// inside its type's range (clamped to its least or greatest), exactly in integer arithmetic when `x` is a whole
    /// number (so an int64 past 2^53 keeps its low bits, and a whole `x` past 2^53 is the one written). `Err` with the
    /// reason when `n` is not a number, or the result would not be one: not a number, or past a float's range
    /// (`$mul: 1e300` of a float).
    pub fn change(self, n: &mut Node) -> Result<(), &'static str> {
        const NO_NUMBER: &str = "the change would not make a number";
        if matches!(n, Node::Bool(_)) {
            return Err(NOT_A_NUMBER);
        }
        let x = match self {
            Relative::Add(x) | Relative::Mul(x) | Relative::AtLeast(x) => x,
        };
        // (an integer: its value and its type's least and greatest)
        let int: Option<(i128, i128, i128)> = match *n {
            Node::Int(v) => Some((v.into(), i32::MIN.into(), i32::MAX.into())),
            Node::UInt(v) => Some((v.into(), 0, u32::MAX.into())),
            Node::Int64(v) => Some((v.into(), i64::MIN.into(), i64::MAX.into())),
            Node::UInt64(v) => Some((v.into(), 0, u64::MAX.into())),
            Node::Float(_) | Node::Double(_) => None,
            _ => return Err(NOT_A_NUMBER),
        };
        // (an integer changed by a whole number: exact. Past an i128 is past every type's range, on the side of the
        // result's sign)
        if let Some((v, lo, hi)) = int
            && let Some(w) = x.whole
        {
            let (r, neg) = match self {
                Relative::Add(_) => (v.checked_add(w), w < 0),
                Relative::Mul(_) => (v.checked_mul(w), (v < 0) != (w < 0)),
                Relative::AtLeast(_) => (Some(v.max(w)), false),
            };
            set_int(n, r.unwrap_or(if neg { i128::MIN } else { i128::MAX }).clamp(lo, hi));
            return Ok(());
        }
        let v = n.as_f64().ok_or(NOT_A_NUMBER)?;
        let r = match self {
            Relative::Add(_) => v + x.value,
            Relative::Mul(_) => v * x.value,
            // (enough already: left as it is, not through a double)
            Relative::AtLeast(_) if v >= x.least() => return Ok(()),
            // (an int: the least one that is at least x)
            Relative::AtLeast(_) if int.is_some() => x.value.ceil(),
            Relative::AtLeast(_) => x.least(),
        };
        if !r.is_finite() {
            return Err(NO_NUMBER);
        }
        match n {
            Node::Float(f) => {
                let mut near = r as f32;
                // (rounded to below what was asked: the next one up)
                if matches!(self, Relative::AtLeast(_)) && f64::from(near) < r {
                    near = near.next_up();
                }
                let r = near;
                if !r.is_finite() {
                    return Err(NO_NUMBER);
                }
                *f = r;
            }
            Node::Double(d) => *d = r,
            // (`round` is half away from zero, in one step; `as` saturates: past an i128 is past every type's range)
            _ => {
                let (_, lo, hi) = int.unwrap_or_default();
                set_int(n, (r.round() as i128).clamp(lo, hi));
            }
        }
        Ok(())
    }
}

/// An integer node set to `v`, which its type holds.
fn set_int(n: &mut Node, v: i128) {
    match n {
        Node::Int(i) => *i = i32::try_from(v).unwrap_or_default(),
        Node::UInt(u) => *u = u32::try_from(v).unwrap_or_default(),
        Node::Int64(i) => *i = i64::try_from(v).unwrap_or_default(),
        Node::UInt64(u) => *u = u64::try_from(v).unwrap_or_default(),
        _ => {}
    }
}

/// `v` as a relative change (`{"$add": x}`, `{"$mul": x}` or `{"$atLeast": x}`, a number, kept as written), `None` when
/// it is not one.
pub(crate) fn relative(v: &Value) -> Option<Relative> {
    let Value::Obj(m) = v else { return None };
    let [(key, Value::Num(x))] = m.as_slice() else { return None };
    let x = Operand { value: x.value, whole: x.whole };
    match key.as_str() {
        "$add" => Some(Relative::Add(x)),
        "$mul" => Some(Relative::Mul(x)),
        "$atLeast" => Some(Relative::AtLeast(x)),
        _ => None,
    }
}

/// The hash the game names a flag by: MurmurHash3 x86 32, seed 0, of the name's bytes.
#[must_use]
pub fn flag_hash(name: &[u8]) -> u32 {
    const C1: u32 = 0xcc9e_2d51;
    const C2: u32 = 0x1b87_3593;
    let mix = |k: u32| k.wrapping_mul(C1).rotate_left(15).wrapping_mul(C2);
    let mut h = 0u32;
    let (chunks, tail) = name.as_chunks::<4>();
    for &c in chunks {
        h ^= mix(u32::from_le_bytes(c));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !tail.is_empty() {
        let k = tail.iter().rev().fold(0u32, |k, &b| k << 8 | u32::from(b));
        h ^= mix(k);
    }
    h ^= name.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// A row's key, a label or a name checked: no control character, 1 to `cap - 1` bytes.
#[must_use]
pub fn name_ok(s: &str, cap: usize) -> bool {
    !s.is_empty() && s.len() < cap && !s.bytes().any(|c| c < 0x20 || c == 0x7F)
}

/// A short name for a target in the log and the Mods tab: its file name up to its first `.` ("Octorok").
#[must_use]
pub fn short_name(target: &str) -> String {
    let leaf = target.rsplit('/').next().unwrap_or(target);
    match leaf.find('.') {
        Some(0) | None => leaf.to_owned(),
        Some(n) => leaf[..n].to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_files_target_is_read_alone() {
        let text = br#"{"description": "x", "ops": [{"op": "set", "path": "A", "value": [1, {"target": "no"}]}],
            "target": "A\/b.bgyml"}"#;
        let target_of = |text: &[u8]| head_of(text).map(|(target, _)| target);
        assert_eq!(target_of(text).as_deref(), Some("A/b.bgyml"));
        assert_eq!(target_of(br#"{"target": "a", "ops": "not ops"}"#).as_deref(), Some("a"), "the rest is not checked");
        assert_eq!(target_of(br#"{"target": 1, "ops": []}"#), None);
        assert_eq!(head_of(br#"{"from": "b", "target": "a"}"#), Some(("a".to_owned(), Some("b".to_owned()))));
        assert_eq!(target_of(br#"{"ops": []}"#), None);
        assert_eq!(target_of(b"[1]"), None);
        assert_eq!(target_of(br#"{"target": "a", "ops": [}"#), None, "no JSON");
        let bom =
            b"\xEF\xBB\xBF{\"target\": \"A/b.bgyml\", \"ops\": [{\"op\": \"set\", \"path\": \"A\", \"value\": 1}]}";
        assert_eq!(target_of(bom).as_deref(), Some("A/b.bgyml"), "after a byte order mark, as the patch is read");
        assert!(check(bom).is_ok(), "the same file is a patch");
    }

    #[test]
    fn hashes_flags_as_the_game() {
        assert_eq!(flag_hash(b"PlayerStatus.Life"), 0x31ab_5580);
        assert_eq!(flag_hash(b""), 0);
    }

    #[test]
    fn names_and_short_names() {
        assert!(name_ok("Obj_New", KEY_MAX));
        assert!(!name_ok("", KEY_MAX));
        assert!(!name_ok("a\tb", KEY_MAX));
        assert!(!name_ok(&"x".repeat(KEY_MAX), KEY_MAX));
        assert_eq!(short_name("Component/EnemyParam/Octorok.game__component__EnemyParam.bgyml"), "Octorok");
        assert_eq!(short_name("a/.hidden"), ".hidden");
        assert_eq!(FlagKind::from_name("string").map(FlagKind::list), Some("String64"));
        assert_eq!(FlagKind::from_name("bool64").map(FlagKind::list), Some("Bool64bitKey"));
        assert_eq!(FlagKind::from_name("Bool"), None);
    }

    #[test]
    fn relative_changes() {
        let j = |s: &str| value::read(s.as_bytes()).unwrap();
        assert_eq!(relative(&j(r#"{"$add": 2}"#)), Some(Relative::Add(Operand::from(2.0))));
        assert_eq!(relative(&j(r#"{"$mul": 0.5}"#)), Some(Relative::Mul(Operand::from(0.5))));
        assert_eq!(relative(&j(r#"{"$mul": "x"}"#)), None);
        assert_eq!(relative(&j(r#"{"$add": 1, "$mul": 2}"#)), None);
        assert_eq!(relative(&j("3")), None);
        // (a whole operand past 2^53 kept as written, not as the double it rounds to)
        let whole = |s: &str| match relative(&j(s)) {
            Some(Relative::Add(x)) => x.whole,
            _ => None,
        };
        assert_eq!(whole(r#"{"$add": -9007199254740993}"#), Some(-9_007_199_254_740_993));
        assert_eq!(whole(r#"{"$add": -9007199254740993.0}"#), Some(-9_007_199_254_740_993));
        assert_eq!(whole(r#"{"$add": 0.5}"#), None);
    }

    #[test]
    fn a_relative_change_by_a_large_whole_number_is_exact() {
        let changed = |mut n: Node, r: Relative| r.change(&mut n).map(|()| n);
        let big: i64 = 9_007_199_254_740_993;
        let by = |x: i128| Relative::Add(Operand::from(x));
        assert_eq!(changed(Node::Int64(big), by(-i128::from(big))), Ok(Node::Int64(0)));
        assert_eq!(changed(Node::UInt64(0), by(u64::MAX.into())), Ok(Node::UInt64(u64::MAX)));
        assert_eq!(changed(Node::Int64(-1), by(u64::MAX.into())), Ok(Node::Int64(i64::MAX)), "the true bound");
        // (past an i128: clamped on the result's side)
        let huge = Relative::Mul(Operand::from(1e37));
        assert_eq!(changed(Node::UInt64(1 << 62), huge), Ok(Node::UInt64(u64::MAX)));
        assert_eq!(changed(Node::Int64(-5), huge), Ok(Node::Int64(i64::MIN)));
        assert_eq!(changed(Node::Int(-1 << 30), Relative::Mul(Operand::from(-1e37))), Ok(Node::Int(i32::MAX)));
    }

    #[test]
    fn at_least_raises_a_number_and_never_lowers_one() {
        let to = |mut n: Node, x: f64| Relative::AtLeast(Operand::from(x)).change(&mut n).map(|()| n);
        assert_eq!(relative(&value::read(br#"{"$atLeast": 7}"#).unwrap()), Some(Relative::AtLeast(Operand::from(7.0))));
        assert_eq!(to(Node::Int(512), 2048.0), Ok(Node::Int(2048)));
        assert_eq!(to(Node::Int(4096), 2048.0), Ok(Node::Int(4096)), "enough already");
        assert_eq!(to(Node::Int(-3), -8.0), Ok(Node::Int(-3)));
        assert_eq!(to(Node::Int(2), 2.4), Ok(Node::Int(3)), "an int stays one, no less than asked");
        assert_eq!(to(Node::UInt(1), 1e20), Ok(Node::UInt(u32::MAX)), "inside its type");
        // (past 2^53: the number there kept to the unit)
        let big = (1_i64 << 60) + 1;
        assert_eq!(to(Node::Int64(big), 0.5), Ok(Node::Int64(big)));
        assert_eq!(to(Node::Float(1.5), 2.25), Ok(Node::Float(2.25)));
        assert_eq!(to(Node::Float(1.5), 1.0), Ok(Node::Float(1.5)));
        assert!(to(Node::Float(1.5), 1e300).is_err(), "past a float's range");
        // (a number the type cannot hold: the next one it holds above, never the nearest below)
        assert_eq!(to(Node::Float(16_777_216.0), 16_777_217.0), Ok(Node::Float(16_777_218.0)));
        assert_eq!(to(Node::Float(16_777_218.0), 16_777_217.0), Ok(Node::Float(16_777_218.0)), "enough already");
        assert_eq!(to(Node::Float(-16_777_220.0), -16_777_217.0), Ok(Node::Float(-16_777_216.0)));
        assert_eq!(to(Node::Float(0.0), 0.7), Ok(Node::Float(0.7_f32.next_up())), "0.7 as a float is a little less");
        assert!(to(Node::Float(1.5), f64::from(f32::MAX).next_up()).is_err(), "none it holds above");
        let whole = |mut n: Node, x: i128| Relative::AtLeast(Operand::from(x)).change(&mut n).map(|()| n);
        let odd = (1_i128 << 53) + 1;
        let above = Node::Double(9_007_199_254_740_994.0);
        assert_eq!(whole(Node::Double(9_007_199_254_740_992.0), odd), Ok(above.clone()));
        assert_eq!(whole(above.clone(), odd), Ok(above), "enough already");
        assert_eq!(whole(Node::Float(0.0), odd), Ok(Node::Float(9_007_200_328_482_816.0)), "a float past 2^53");
        assert_eq!(whole(Node::Int64(1), odd), Ok(Node::Int64(9_007_199_254_740_993)), "an integer: exact");
        assert_eq!(whole(Node::UInt64(1), odd), Ok(Node::UInt64(9_007_199_254_740_993)));
        assert_eq!(whole(Node::UInt64(u64::MAX), odd), Ok(Node::UInt64(u64::MAX)), "enough already");
        assert_eq!(to(Node::UInt(7), 7.5), Ok(Node::UInt(8)));
        assert_eq!(to(Node::Double(0.0), 0.7), Ok(Node::Double(0.7)));
        assert_eq!(to(Node::Double(0.7), 0.7), Ok(Node::Double(0.7)));
        assert!(to(Node::Bool(true), 2.0).is_err());
        assert!(to(Node::string("x"), 2.0).is_err());
    }

    #[test]
    fn a_relative_change_rounds_once() {
        let changed = |mut n: Node, r: Relative| r.change(&mut n).map(|()| n);
        // (0.49999999999999994 + 0.5 is 1.0 in a double: rounding by adding a half made it 1)
        assert_eq!(changed(Node::Int(0), Relative::Add(Operand::from(0.5_f64.next_down()))), Ok(Node::Int(0)));
        assert_eq!(changed(Node::Int(0), Relative::Add(Operand::from(-0.5))), Ok(Node::Int(-1)));
        assert_eq!(changed(Node::Int(1), Relative::Add(Operand::from(1.5))), Ok(Node::Int(3)));
    }

    #[test]
    fn a_relative_change_keeps_the_type_and_its_range() {
        let changed = |mut n: Node, r: Relative| r.change(&mut n).map(|()| n);
        // (an int rounded half away from zero, clamped to its type)
        assert_eq!(changed(Node::Int(5), Relative::Mul(Operand::from(0.5))), Ok(Node::Int(3)));
        assert_eq!(changed(Node::Int(-5), Relative::Mul(Operand::from(0.5))), Ok(Node::Int(-3)));
        assert_eq!(changed(Node::Int(i32::MAX), Relative::Add(Operand::from(1.0))), Ok(Node::Int(i32::MAX)));
        assert_eq!(changed(Node::UInt(3), Relative::Add(Operand::from(-5.0))), Ok(Node::UInt(0)));
        // (64 bits past 2^53: exact by a whole number, the true bounds)
        let big = (1i64 << 60) + 1;
        assert_eq!(changed(Node::Int64(big), Relative::Add(Operand::from(2.0))), Ok(Node::Int64(big + 2)));
        assert_eq!(changed(Node::Int64(big), Relative::Mul(Operand::from(-1.0))), Ok(Node::Int64(-big)));
        assert_eq!(changed(Node::Int64(i64::MAX - 1), Relative::Add(Operand::from(5.0))), Ok(Node::Int64(i64::MAX)));
        assert_eq!(changed(Node::Int64(i64::MIN + 1), Relative::Mul(Operand::from(4.0))), Ok(Node::Int64(i64::MIN)));
        assert_eq!(
            changed(Node::UInt64(u64::MAX - 3), Relative::Add(Operand::from(1.0))),
            Ok(Node::UInt64(u64::MAX - 2))
        );
        assert_eq!(changed(Node::UInt64(u64::MAX - 3), Relative::Mul(Operand::from(2.0))), Ok(Node::UInt64(u64::MAX)));
        assert_eq!(changed(Node::UInt64(1 << 62), Relative::Mul(Operand::from(1e200))), Ok(Node::UInt64(u64::MAX)));
        assert_eq!(changed(Node::UInt64(7), Relative::Add(Operand::from(-1e19))), Ok(Node::UInt64(0)));
        // (a float: past its range is no number, refused)
        assert_eq!(changed(Node::Float(2.0), Relative::Mul(Operand::from(1.5))), Ok(Node::Float(3.0)));
        assert!(changed(Node::Float(2.0), Relative::Mul(Operand::from(1e300))).is_err());
        assert!(changed(Node::Double(1e300), Relative::Mul(Operand::from(1e300))).is_err());
        assert!(changed(Node::Bool(true), Relative::Add(Operand::from(1.0))).is_err());
    }

    fn patch(text: &str) -> Patch {
        Patch::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn a_links_op_reads_its_choice_of_its_own_sounds() {
        let links = |op: &str| format!(r#"{{"target": "a.bslnk.zs", "links": [{op}]}}"#);
        let p = patch(&links(r#"{"op": "fallback", "user": "A", "use": "B"}"#));
        assert_eq!(p.ops[0].sounds, None, "none given: the default");
        let p = patch(&links(
            r#"{"op": "fallback", "user": "A", "use": "B", "own": "none", "voices": "theirs",
                "keep": ["Swim*", "宝箱_Voice"], "drop": ["X"], "skip": ["Death_*"],
                "map": {"Damage_*": "Vo_Damage", "Grunt": "Vo_Grunt"}}"#,
        ));
        let want = OwnSounds {
            own: Own::None,
            voices: Voices::Theirs,
            keep: vec!["Swim*".into(), "宝箱_Voice".into()],
            drop: vec!["X".into()],
            skip: vec!["Death_*".into()],
            map: vec![("Damage_*".into(), "Vo_Damage".into()), ("Grunt".into(), "Vo_Grunt".into())],
        };
        assert_eq!(p.ops[0].sounds.as_deref(), Some(&want));
        let p = patch(&links(r#"{"op": "fallback", "user": "A", "use": "B", "drop": ["X"]}"#));
        assert_eq!(p.ops[0].sounds.as_ref().map(|s| s.own), Some(Own::Moves), "own left out: moves");
        assert_eq!(p.ops[0].sounds.as_ref().map(|s| s.voices), Some(Voices::Own), "voices left out: its own");
        let p = patch(&links(r#"{"op": "fallback", "user": "A", "use": "B", "voices": "own"}"#));
        assert_eq!(p.ops[0].sounds.as_ref().map(|s| s.voices), Some(Voices::Own), "voices alone: an op of its own");
        for (op, why) in [
            (r#""own": "some""#, "\"own\" is \"moves\""),
            (r#""own": 1"#, "\"own\" is \"moves\""),
            (r#""voices": "none""#, "\"voices\" is \"own\""),
            (r#""voices": true"#, "\"voices\" is \"own\""),
            (r#""keep": "X""#, "\"keep\" is a list"),
            (r#""drop": [""]"#, "\"drop\" is a list"),
            (r#""skip": "X""#, "\"skip\" is a list"),
            (r#""keep": ["a\nb"]"#, "\"keep\" is a list"),
            (r#""map": ["X"]"#, "\"map\" is an object"),
            (r#""map": {"X": "Vo_*"}"#, "\"map\" is an object"),
            (r#""map": {"": "Vo_X"}"#, "\"map\" is an object"),
            (r#""map": {"X": 1}"#, "\"map\" is an object"),
            (r#""loud": true"#, "op, user, use, own, voices, keep, drop, skip, map"),
        ] {
            let text = links(&format!(r#"{{"op": "fallback", "user": "A", "use": "B", {op}}}"#));
            let e = Patch::parse(text.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(why), "{op}: {e}");
        }
        let many: Vec<String> = (0..=SOUND_NAMES_MAX).map(|i| format!("\"S{i}\"")).collect();
        let text = links(&format!(r#"{{"op": "fallback", "user": "A", "use": "B", "keep": [{}]}}"#, many.join(",")));
        assert!(Patch::parse(text.as_bytes()).is_err(), "more names than a list holds");
    }

    #[test]
    fn touches_finds_the_last_op_over_a_path() {
        let p = patch(
            r#"{"target": "a.byml", "ops": [{"op": "set", "path": "A/B", "value": 1}, {"op": "set", "path": "/C", "value": 2}]}"#,
        );
        assert_eq!(p.touches("A"), Some(0));
        assert_eq!(p.touches("A/B/C"), Some(0));
        assert_eq!(p.touches("C"), Some(1));
        assert_eq!(p.touches("AB"), None);
    }

    #[test]
    fn conflicts_between_layers() {
        let a = patch(
            r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Life", "value": 1},
            {"op": "add", "path": "Drops/-", "value": 1}, {"op": "set", "path": "Same", "value": 3}]}"#,
        );
        let b = patch(
            r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Life", "value": 2},
            {"op": "add", "path": "Drops/-", "value": 2}, {"op": "set", "path": "Same", "value": 3},
            {"op": "set", "path": "Life/X", "value": 4}]}"#,
        );
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        assert_eq!(conflicts(&uses), [Conflict { path: "Life".to_owned(), loser: 0, winner: 1 }]);
        let one_layer = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 1 }];
        assert!(conflicts(&one_layer).is_empty());
        // (1 and 1.0 are not the same value: one makes an int, the other a float)
        let c = patch(r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Same", "value": 3.0}]}"#);
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &c, layer: 2 }];
        assert_eq!(conflicts(&uses).len(), 1);
    }

    #[test]
    fn relative_changes_and_sets_in_the_lists_order() {
        let add = patch(r#"{"target": "t", "ops": [{"op": "set", "path": "Life", "value": {"$add": 2}}]}"#);
        let add2 = patch(r#"{"target": "t", "ops": [{"op": "set", "path": "Life", "value": {"$add": 5}}]}"#);
        let mul = patch(r#"{"target": "t", "ops": [{"op": "set", "path": "Life", "value": {"$mul": 2}}]}"#);
        let set = patch(r#"{"target": "t", "ops": [{"op": "set", "path": "Life", "value": 9}]}"#);
        let pair = |a, b| conflicts(&[PatchUse { patch: a, layer: 1 }, PatchUse { patch: b, layer: 2 }]);
        assert!(pair(&add, &add2).is_empty(), "two relatives both apply");
        assert!(pair(&add, &mul).is_empty());
        assert!(pair(&set, &add).is_empty(), "a relative below a set applies on top");
        assert_eq!(pair(&add, &set), [Conflict { path: "Life".to_owned(), loser: 0, winner: 1 }], "a set below wins");
    }

    #[test]
    fn where_ops_conflict_by_their_matches() {
        use crate::byml::{Dict, Document};
        let pot = |h: u64| {
            let mut d = Dict::new();
            d.insert("Gyaml", Node::string("Obj_Pot"));
            d.insert("Hash", Node::UInt64(h));
            d.insert("Translate", Node::Array(vec![Node::Float(0.0); 3]));
            Node::Dict(d)
        };
        let mut actors = Dict::new();
        actors.insert("Actors", Node::Array(vec![pot(0x1), pot(0x2)]));
        let mut doc = Document { big_endian: false, version: 7, root: Some(Node::Dict(actors)) };
        let all = patch(
            r#"{"target": "m", "placements": [{"op": "set", "where": {"actor": "Obj_Pot"}, "path": "Translate/1", "value": 5}]}"#,
        );
        let one = patch(
            r#"{"target": "m", "placements": [{"op": "set", "hash": "0x2", "path": "Translate/1", "value": 7}]}"#,
        );
        let uses = [PatchUse { patch: &all, layer: 1 }, PatchUse { patch: &one, layer: 2 }];
        assert!(conflicts(&uses).is_empty(), "before it is applied, a where is not compared");
        let out = apply(&mut doc, &uses);
        assert_eq!(
            conflicts(&out.checked(&uses)),
            [Conflict { path: "0x0000000000000002/Translate/1".to_owned(), loser: 0, winner: 1 }]
        );
    }

    #[test]
    fn two_adds_at_one_place_go_by_the_documents_kind_of_place() {
        use crate::byml::{Dict, Document, Node};
        let mut root = Dict::new();
        root.insert("List", Node::Array(vec![Node::Int(0)]));
        root.insert("Map", Node::Dict(Dict::new()));
        let doc = Document { big_endian: false, version: 7, root: Some(Node::Dict(root)) };
        let ops = |v: i32| {
            patch(&format!(
                r#"{{"target": "t.byml", "ops": [{{"op": "add", "path": "List/0", "value": {v}}},
                {{"op": "add", "path": "Map/-", "value": {v}}}]}}"#
            ))
        };
        let (a, b) = (ops(1), ops(2));
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        // (from the ops alone an insert at an index is taken for a write over another, and "-" for an append)
        assert_eq!(conflicts(&uses), [Conflict { path: "List/0".to_owned(), loser: 0, winner: 1 }]);
        // (with the document: both inserts apply; the map keeps the first add and refuses the second)
        assert_eq!(
            conflicts_in(&uses, Some(&doc), &|_| String::new()),
            [Conflict { path: "Map/-".to_owned(), loser: 1, winner: 0 }]
        );
        // (two mods' adds inside one row: into its list, or a list it lacks, both apply; a key, the first)
        let row = |id: &str, list: bool| {
            let mut d = Dict::new();
            d.insert("__RowId", Node::string(id));
            if list {
                d.insert("List", Node::Array(vec![Node::Int(0)]));
            }
            Node::Dict(d)
        };
        let mut table =
            Document { big_endian: false, version: 7, root: Some(Node::Array(vec![row("A", true), row("B", false)])) };
        let rows = |v: i32| {
            patch(&format!(
                r#"{{"target": "t.byml", "rows": [{{"op": "add", "key": "A", "path": "List/0", "value": {v}}},
                {{"op": "add", "key": "B", "path": "List/-", "value": {v}}},
                {{"op": "add", "key": "B", "path": "Size", "value": {v}}}]}}"#
            ))
        };
        let (a, b) = (rows(1), rows(2));
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        assert_eq!(
            conflicts_in(&uses, Some(&table), &|_| String::new()),
            [Conflict { path: "B/Size".to_owned(), loser: 1, winner: 0 }]
        );
        let applied = apply(&mut table, &uses);
        assert_eq!((applied.applied, applied.failures.len()), (5, 1), "{applied:?}");
        let list = |i: usize| table.root.as_ref().unwrap().child(i).unwrap().get("List").cloned();
        assert_eq!(list(0), Some(Node::Array(vec![Node::Int(2), Node::Int(1), Node::Int(0)])));
        assert_eq!(list(1), Some(Node::Array(vec![Node::Int(1), Node::Int(2)])));
        let size = table.root.as_ref().unwrap().child(1).unwrap().get("Size").cloned();
        assert_eq!(size, Some(Node::Int(1)), "the first add's");
    }

    #[test]
    fn saved_flags_counts_bool64s() {
        let t = br#"{"target": "GameData/GameDataList.Product.1.byml.zs", "flags": [
            {"op": "add", "name": "0x1a2b3c4d5e6f7081", "kind": "bool64", "saved": true},
            {"op": "add", "name": "M1.X", "kind": "bool"}]}"#;
        assert_eq!(saved_flags(t), 1);
        assert_eq!(saved_flags(b"{"), 0);
        assert!(check(t).is_ok());
    }
}
