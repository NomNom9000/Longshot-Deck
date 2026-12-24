//! A new actor's pack, made from a copy of the pack of the actor it copies: the content stage's pack specs
//! (`packs/<name>.txt`, written by [`crate::plan`]) turned into the pack the game loads. Ported from
//! `host/mod_content_pack.c` (and the declarations of `host/mod_content.h` it implements).
//!
//! What the game's packs say, read on the player's PC (docs/dev/reference/actor-components.md):
//!
//! - An actor's entry point is `Actor/<name>.engine__actor__ActorParam.bgyml`: `"$parent"`
//!   (`Work/Actor/<parent>...gyml`) and `"Components"`, each reference's value `"?<member path>"` (the `?` on almost
//!   every one) or `""` (the game's own way to take a parent's component away: some 1,900 of the game's ActorParams do
//!   it).
//! - A component file has a `"$parent"` of its own, and values that name other files as `"Work/<path>.gyml"`: the
//!   member `<path>.bgyml` of the same pack (LifeParam's `"LifeParameters"`, where an enemy's MaxLife is).
//!
//! A component change's path may go through such a reference (`"LifeParameters/MaxLife"`): the file it names is copied
//! under the new actor's name, the change made there, and the copy's reference names the copy. Each file has a copy of
//! its own: where two files of one folder and type would get one name (an AttentionSender's ClientList entries), or the
//! pack has another member of that name (a changed game actor's own file), the copy's name adds the file's own
//! (`<name>_<file's name>`, else `<name>_<its hash>`).
//!
//! **A spec.** Text, a line a fact: `longshot content pack 1` first, then `name <name>`, `from <actor>`, and lines
//! `component <ref> <patch file>`, `add-file <ref> <member>`, `add-from <ref> <actor>`, `component-from <ref> <actor>
//! <patch file>`, `remove <ref>`,
//! `tree <id> <spec file> <member>`, plus `model ...`, `game-model ...`, `skin-model <project>` and
//! `skin <texture> <format> <file>` lines that other steps read. A line is at most 699 bytes (the rest is cut, as the
//! C cut it: the stage writes none so long).
//!
//! **Reading the stage's files.** The builder reads what a spec names through a reader the caller gives (`rel` to
//! bytes, `None` when there is none): a patch file by its path in the stage's folder, `"pack:<actor>"` that actor's
//! pack (decompressed) for an `add-from` or a `component-from`, and `"schema:ainb"` the player's game's tree schema for a tree that adds
//! nodes ([`crate::ainb`]).
//!
//! The behaviour-tree lines (`tree`) are Phase 5's behaviour-tree calls: ported from C that never ran in the game.

use crate::ainb::{self, Ainb};
use crate::assets::{self, SkinFormat, SkinTexture};
use crate::bin::lossy;
use crate::byml::{Dict, Document, Node};
use crate::patch::{self, OpKind, Patch, PatchOp, PatchUse, Relative};
use crate::sarc::{self, Put, PutStatus};
use std::collections::HashMap;

/// A reader of the stage's files (see the module's doc): a file's bytes by its name, `None` when there is none.
pub type Read<'r> = dyn FnMut(&str) -> Option<Vec<u8>> + 'r;

/// Bytes of a game name's buffer in the C, its NUL included: a name is at most 63 bytes.
const NAME: usize = 64;
/// Component lines of one spec, at most (twice this many lines of every kind together).
const COMPONENTS: usize = 64;
/// Parents followed up a file's `$parent` chain, at most.
const CHAIN: usize = 16;
/// Files one pack changes or adds, at most.
const PUTS: usize = 512;
/// Files a change's path may go through, at most.
const FOLLOW_DEPTH: usize = 4;
/// Bytes of a spec's line kept (the rest is cut).
const LINE: usize = 700;
/// The pack's largest size.
const PACK_MAX: usize = 256 << 20;

/// Why a pack (or one of the spec's facts) could not be made. Each message is the C's.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PackError {
    /// The spec is not one.
    #[error("not a pack spec")]
    NotSpec,
    /// The copied pack lacks the copied actor's ActorParam.
    #[error("the pack of the actor it copies has no {param} to copy")]
    NoActorParam {
        /// The member looked for.
        param: String,
    },
    /// A changed game actor's ActorParam holds a Components that is no dictionary.
    #[error("{actor}'s ActorParam has Components that are no dictionary")]
    ComponentsNotDict {
        /// The actor.
        actor: String,
    },
    /// A changed game actor's ActorParam is no dictionary (the C wrote its Components into such a file wrongly).
    #[error("{actor}'s ActorParam is no dictionary")]
    ActorParamNotDict {
        /// The actor.
        actor: String,
    },
    /// The copied actor has no such component.
    #[error("{actor} has no component {reference} (in its parameters or its parents')")]
    NoComponent {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
    },
    /// A removal of a component the actor's own behaviour trees use.
    #[error(
        "{actor}'s component {reference} cannot be taken away: its behaviour ({file}) has the node {node}, which uses it"
    )]
    RemoveUsed {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
        /// The tree's member.
        file: String,
        /// The node's name.
        node: String,
    },
    /// An `add-file` of a member the pack lacks.
    #[error("{actor}'s pack has no {member} for {reference} (copy one from another actor: \"from\")")]
    NoAddFile {
        /// The actor copied.
        actor: String,
        /// The member.
        member: String,
        /// The reference.
        reference: String,
    },
    /// An `add-from` of an actor whose pack cannot be read.
    #[error("{donor} (whose {reference} is copied) has no pack this can read")]
    NoDonorPack {
        /// The actor copied from.
        donor: String,
        /// The reference.
        reference: String,
    },
    /// An `add-from` of a component the donor lacks.
    #[error("{donor} has no component {reference} to copy")]
    NoDonorComponent {
        /// The actor copied from.
        donor: String,
        /// The reference.
        reference: String,
    },
    /// An add's donor read again to copy its files is not the pack the add was planned on: its component needs other
    /// files, or one of another size.
    #[error("{donor} (whose {reference} is copied) changed while the pack was made")]
    DonorChanged {
        /// The actor copied from.
        donor: String,
        /// The reference.
        reference: String,
    },
    /// A file a copied component needs is not in the donor's pack.
    #[error("{member} is not in the pack it is copied from")]
    NotInDonor {
        /// The member.
        member: String,
    },
    /// The component a reference names is not in the pack.
    #[error("{actor}'s component {reference} ({member}) cannot be read from its pack or RomFS")]
    ComponentNotInPack {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
        /// The member it names.
        member: String,
    },
    /// A component's changes are not a patch file (`why`: the patch's reason, or "cannot be read").
    #[error("the changes of {reference}: {why}")]
    Changes {
        /// The reference.
        reference: String,
        /// Why.
        why: String,
    },
    /// A component's member has no type after its name.
    #[error("{actor}'s component {member} has no type in its name")]
    NoType {
        /// The actor copied.
        actor: String,
        /// The member.
        member: String,
    },
    /// A changed component's new name is too long for its reference.
    #[error("{name}'s name is too long")]
    NameTooLong {
        /// The name.
        name: String,
    },
    /// Two lines set one reference.
    #[error("the component {reference} is changed twice, or out of memory")]
    ChangedTwice {
        /// The reference.
        reference: String,
    },
    /// A tree's spec file cannot be read.
    #[error("the tree {tree}'s changes cannot be read")]
    TreeUnreadable {
        /// The tree's id.
        tree: String,
    },
    /// A tree could not be made ([`crate::ainb::tree`]'s reason).
    #[error("the tree {tree}: {why}")]
    Tree {
        /// The tree's id.
        tree: String,
        /// Why.
        why: String,
    },
    /// Two changes would make one file.
    #[error("{name} would be made twice (two changes name one file)")]
    MadeTwice {
        /// The member.
        name: String,
    },
    /// More files than [`PUTS`].
    #[error("more than 512 files changed")]
    TooManyFiles,
    /// A changed file would be over BYML's size.
    #[error("{name} would be too large")]
    FileTooLarge {
        /// The member.
        name: String,
    },
    /// One change did not apply (`why`: the patch's or the relative change's reason).
    #[error("{what}'s change {path}: {why}")]
    Change {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// Why.
        why: String,
    },
    /// A change's path goes through more than [`FOLLOW_DEPTH`] files.
    #[error("{what}'s change {path} goes through more than 4 files")]
    TooDeep {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
    },
    /// A change goes through a reference whose file name this does not copy.
    #[error("{what}'s change {path}: {target} is no file name this copies")]
    NotCopyable {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The reference's text (its first 200 bytes).
        target: String,
    },
    /// A change goes through a reference to a file the pack lacks.
    #[error("{what}'s change {path}: {member} (which {via} names) is not in the pack")]
    ThroughNotInPack {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The member named.
        member: String,
        /// The key naming it.
        via: String,
    },
    /// A parent's reference could not be set in the copy.
    #[error("{what}'s change {path}: its reference {reference} cannot be set in the copy")]
    RefNotSet {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The key of the reference.
        reference: String,
    },
    /// The copied pack is not an archive [`crate::sarc::put`] takes.
    #[error("the copied pack is not an archive this reads")]
    PackUnreadable,
    /// The pack would be over 256 MiB, or larger than what it is made of.
    #[error("the pack would be too large")]
    PackTooLarge,
    /// Nothing went into the pack.
    #[error("nothing was put in")]
    NothingPut,
    /// A file could not go into the pack by its name.
    #[error("{name} could not go into the pack (its name)")]
    NotPut {
        /// The member.
        name: String,
    },
    /// A spec's skin lines are not ones this reads.
    #[error("the skin is not a pack spec's")]
    BadSkin,
    /// [`component`]: the actor has no such component.
    #[error("{actor} has no component {reference}")]
    NoSuchComponent {
        /// The actor.
        actor: String,
        /// The reference.
        reference: String,
    },
    /// [`component`]: the actor takes its parent's component away.
    #[error("{actor} takes its parent's {reference} away")]
    TakenAway {
        /// The actor.
        actor: String,
        /// The reference, as the actor names it.
        reference: String,
    },
    /// [`component`]: the component's file is not in the pack.
    #[error("{actor}'s {reference} ({member}) is not in its pack")]
    NotInItsPack {
        /// The actor.
        actor: String,
        /// The reference, as the actor names it.
        reference: String,
        /// The member.
        member: String,
    },
}

// ---- the spec

/// What a spec line asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    /// `component <ref> <patch file>`: the copied actor's component, changed.
    Component,
    /// `add-file <ref> <member>`: a reference to a component file of the pack.
    AddFile,
    /// `add-from <ref> <actor>`: that actor's component, copied from its pack.
    AddFrom,
    /// `component-from <ref> <actor> <patch file>`: that actor's component, copied from its pack and changed.
    ComponentFrom,
    /// `remove <ref>`: the reference set to "".
    Remove,
    /// `tree <id> <spec file> <member>`: a behaviour tree copied and changed.
    Tree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    kind: LineKind,
    /// The reference (a tree's id); under 80 bytes.
    reference: String,
    /// The patch file, the member, the donor actor, the tree's spec file.
    arg: String,
    /// A tree's member, the rest of its line.
    arg2: String,
}

/// A pack spec read: the actor's name, the actor it copies, and its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// The new actor's game name (the changed actor's, for a game actor changed in place).
    pub name: String,
    /// The actor it copies.
    pub from: String,
    lines: Vec<Line>,
}

/// The spec's lines, each cut to [`LINE`] - 1 bytes as the C cut them; `None` for one that is not UTF-8 then.
fn spec_lines(text: &[u8]) -> impl Iterator<Item = Option<&str>> {
    // (split as the C split it: a last line with no '\n' after it counts, an empty text has none)
    let mut rest = Some(text).filter(|t| !t.is_empty());
    std::iter::from_fn(move || {
        let t = rest?;
        let (line, after) = match t.iter().position(|&c| c == b'\n') {
            Some(e) => (&t[..e], Some(&t[e + 1..]).filter(|a| !a.is_empty())),
            None => (t, None),
        };
        rest = after;
        Some(std::str::from_utf8(&line[..line.len().min(LINE - 1)]).ok())
    })
}

impl Spec {
    /// A spec's text read, `None` when it is not one: a first line other than `longshot content pack 1`, a name or
    /// from of 64 bytes or more (or none), more than 128 lines of the kinds above, a line missing its parts, a part
    /// of 300 bytes or more, a reference of 80 or more. Other lines (`model ...`, `skin ...`) are passed over.
    #[must_use]
    pub fn parse(text: &[u8]) -> Option<Spec> {
        const KINDS: [(&str, LineKind, usize); 6] = [
            ("component ", LineKind::Component, 2),
            ("add-file ", LineKind::AddFile, 2),
            ("add-from ", LineKind::AddFrom, 2),
            ("component-from ", LineKind::ComponentFrom, 3),
            ("remove ", LineKind::Remove, 1),
            ("tree ", LineKind::Tree, 3),
        ];
        let mut lines = spec_lines(text);
        if lines.next()?? != "longshot content pack 1" {
            return None;
        }
        let mut s = Spec { name: String::new(), from: String::new(), lines: Vec::new() };
        for line in lines {
            let line = line?;
            if let Some(v) = line.strip_prefix("name ") {
                if v.len() >= NAME {
                    return None;
                }
                s.name = v.to_owned();
                continue;
            }
            if let Some(v) = line.strip_prefix("from ") {
                if v.len() >= NAME {
                    return None;
                }
                s.from = v.to_owned();
                continue;
            }
            let Some(&(word, kind, nargs)) = KINDS.iter().find(|(w, _, _)| line.starts_with(w)) else { continue };
            if s.lines.len() == COMPONENTS * 2 {
                return None;
            }
            let mut p = &line[word.len()..];
            let mut a: [String; 3] = Default::default();
            for (i, slot) in a.iter_mut().enumerate().take(nargs) {
                // (each part up to the next space; the last one is the rest of the line)
                let end = if i + 1 < nargs { p.find(' ')? } else { p.len() };
                if end == 0 || end >= 300 {
                    return None;
                }
                *slot = p[..end].to_owned();
                p = p.get(end + 1..).unwrap_or("");
            }
            let [reference, arg, arg2] = a;
            if reference.len() >= 80 {
                return None;
            }
            s.lines.push(Line { kind, reference, arg, arg2 });
        }
        (!s.name.is_empty() && !s.from.is_empty()).then_some(s)
    }

    /// The actors whose packs the spec copies components from (its `add-from` and `component-from` lines), each once,
    /// in order (each name cut to 63 bytes).
    #[must_use]
    pub fn donors(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in self.lines.iter().filter(|l| matches!(l.kind, LineKind::AddFrom | LineKind::ComponentFrom)) {
            let name = cut(&l.arg, NAME - 1);
            if !out.iter().any(|o| o == name) {
                out.push(name.to_owned());
            }
        }
        out
    }
}

/// A spec's name and from, `None` when it is not a pack spec.
#[must_use]
pub fn names(spec: &[u8]) -> Option<(String, String)> {
    Spec::parse(spec).map(|s| (s.name, s.from))
}

/// The actors whose packs the spec copies components from (see [`Spec::donors`]); none when it is not a spec.
#[must_use]
pub fn donors(spec: &[u8]) -> Vec<String> {
    Spec::parse(spec).map(|s| s.donors()).unwrap_or_default()
}

/// A spec's skin: the skinned model's project (`skin-model`) and the textures it replaces (`skin` lines).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Skin {
    /// The model's project name, `<word>_<id>` ("" when the spec has no skin).
    pub project: String,
    /// The textures, in the spec's order (none: no skin).
    pub textures: Vec<SkinTexture>,
    /// Selected template shape and staged LSMESH1 path.
    pub mesh: Option<(String, String)>,
}

/// A path inside a stage's folder that stays inside it: parts between `/`, none empty, `.` or `..`, no `\` or `:`.
pub(crate) fn rel_ok(rel: &str) -> bool {
    !rel.is_empty() && !rel.contains(['\\', ':']) && rel.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// A spec's skin lines read (any text: they need no `longshot content pack 1` line). [`PackError::BadSkin`] when a
/// line is not one: a `skin` line without its three parts, more than [`assets::SKINS`] of them, a texture of 128
/// bytes or more, a file of 300 or more, a project of 64 or more, an unknown format, or textures with no project.
/// (Lines are cut to 599 bytes, as the C cut them.)
pub fn skin(spec: &[u8]) -> Result<Skin, PackError> {
    let mut out = Skin::default();
    let mut rest = Some(spec).filter(|t| !t.is_empty());
    while let Some(t) = rest {
        let (raw, after) = match t.iter().position(|&c| c == b'\n') {
            Some(e) => (&t[..e], Some(&t[e + 1..]).filter(|a| !a.is_empty())),
            None => (t, None),
        };
        rest = after;
        let raw = &raw[..raw.len().min(599)];
        if let Some(p) = raw.strip_prefix(b"skin-model ") {
            let p = std::str::from_utf8(p).map_err(|_| PackError::BadSkin)?;
            if p.len() >= NAME {
                return Err(PackError::BadSkin);
            }
            p.clone_into(&mut out.project);
        } else if let Some(p) = raw.strip_prefix(b"mesh ") {
            let (shape, file) =
                std::str::from_utf8(p).ok().and_then(|p| p.split_once(' ')).ok_or(PackError::BadSkin)?;
            if shape.is_empty()
                || shape.len() > 127
                || !file.starts_with("meshes/")
                || !file.ends_with(".lsmesh")
                || !rel_ok(file)
                || out.mesh.is_some()
            {
                return Err(PackError::BadSkin);
            }
            out.mesh = Some((shape.to_owned(), file.to_owned()));
        } else if let Some(p) = raw.strip_prefix(b"skin ") {
            let p = std::str::from_utf8(p).map_err(|_| PackError::BadSkin)?;
            let (texture, more) = p.split_once(' ').ok_or(PackError::BadSkin)?;
            let (format, file) = more.split_once(' ').ok_or(PackError::BadSkin)?;
            if out.textures.len() >= assets::SKINS || texture.len() >= 128 || format.len() >= 8 || file.len() >= 300 {
                return Err(PackError::BadSkin);
            }
            let format = SkinFormat::parse(format).ok_or(PackError::BadSkin)?;
            out.textures.push(SkinTexture { texture: texture.to_owned(), format, file: file.to_owned() });
        }
    }
    if (!out.textures.is_empty() || out.mesh.is_some()) && out.project.is_empty() {
        return Err(PackError::BadSkin);
    }
    Ok(out)
}

// ---- two mods' changes of one game actor

/// One place a spec changes: the component's word, and the change's path inside it ("" for the reference itself).
struct Touch {
    stem: String,
    path: String,
    /// The reference itself (an add or a remove).
    whole: bool,
}

fn touches(spec: &[u8], read: &mut Read<'_>) -> Vec<Touch> {
    let Some(s) = Spec::parse(spec) else { return Vec::new() };
    let mut out = Vec::new();
    for l in s.lines.iter().filter(|l| l.kind != LineKind::Tree) {
        let stem = l.reference.strip_suffix("Ref").filter(|_| l.reference.len() > 3).unwrap_or(&l.reference);
        if l.kind != LineKind::Component {
            out.push(Touch { stem: stem.to_owned(), path: String::new(), whole: true });
            continue;
        }
        let Some(p) = read(&l.arg).and_then(|text| Patch::parse(&text).ok()) else { continue };
        // (an add into a list is not a clash: both apply)
        for op in p.ops.iter().filter(|o| matches!(o.op, OpKind::Set)) {
            out.push(Touch { stem: stem.to_owned(), path: op.path.clone(), whole: false });
        }
    }
    out
}

/// Two mods' specs of one game actor changed in place (`content.changeActor`: a spec whose name is its from), `a`
/// lower in the list (applied first) and `b`, each read with its own reader: each place both change, once, in `a`'s
/// order: `"Life/LifeParameters/MaxLife"` (the component's reference without `Ref`, then the path a component change
/// sets), or the reference alone for one both add or remove, or one takes away that the other changes. Adds into a
/// list (an animation's) are not one: both apply.
pub fn clashes(a: &[u8], read_a: &mut Read<'_>, b: &[u8], read_b: &mut Read<'_>) -> Vec<String> {
    let (ta, tb) = (touches(a, read_a), touches(b, read_b));
    let mut out = Vec::new();
    for (i, x) in ta.iter().enumerate() {
        let hit = tb.iter().any(|y| x.stem == y.stem && (x.whole || y.whole || x.path == y.path));
        let first = !ta[..i].iter().any(|q| q.stem == x.stem && q.path == x.path);
        if hit && first {
            out.push(if x.path.is_empty() { x.stem.clone() } else { format!("{}/{}", x.stem, x.path) });
        }
    }
    out
}

// ---- a pack's members

/// The member of `name`, when the pack has it exactly once.
fn raw_member<'p>(pack: &'p [u8], name: &str) -> Option<&'p [u8]> {
    let found = sarc::find(pack, name.as_bytes()).ok()?;
    if let [one] = found[..] { Some(one) } else { None }
}

/// The member of `name` of an [`Index`] read as a BYML document.
fn member_in(pack: &Index<'_>, name: &str) -> Option<Document> {
    Document::read(pack.get(name)?).ok()
}

/// The member of `name` read as a BYML document.
fn member(pack: &[u8], name: &str) -> Option<Document> {
    Document::read(raw_member(pack, name)?).ok()
}

/// A document's root's child of `key`.
fn root_child<'d>(doc: &'d Document, key: &str) -> Option<&'d Node> {
    doc.root.as_ref()?.get(key)
}

/// A string node's text (bytes that are not UTF-8 as U+FFFD).
fn str_of(n: Option<&Node>) -> Option<String> {
    n?.as_bytes().map(lossy)
}

/// A reference's member: `"Work/Actor/X.engine__actor__ActorParam.gyml"` to
/// `"Actor/X.engine__actor__ActorParam.bgyml"`.
fn work_member(work: &str) -> Option<String> {
    let mid = work.strip_prefix("Work/")?.strip_suffix(".gyml").filter(|_| work.len() >= 10)?;
    let out = format!("{mid}.bgyml");
    (out.len() < 300).then_some(out)
}

/// The reverse: a member's reference.
fn member_work(m: &str) -> Option<String> {
    let stem = m.strip_suffix(".bgyml").filter(|_| m.len() >= 7)?;
    let out = format!("Work/{stem}.gyml");
    (out.len() < 420).then_some(out)
}

/// Whether a node is a string naming a file of the pack (`"Work/...gyml"`).
fn is_work_gyml(n: Option<&Node>) -> Option<String> {
    let s = str_of(n)?;
    (s.starts_with("Work/") && s.len() > 10 && s.ends_with(".gyml")).then_some(s)
}

/// The reference `reference` (`Components/<ref>`) of the actor `from` in the pack, following its `$parent`: its
/// member path ("" when the actor takes it away) and the name it has (`reference`, or `reference` + `"Ref"`, which a
/// component's change may leave out). `None` when neither is found.
fn resolve_ref(pack: &[u8], from: &str, reference: &str) -> Option<(String, String)> {
    resolve_ref_in(&Index::of(pack), from, reference)
}

/// [`resolve_ref`] in a pack's [`Index`] (its table read once for the whole chain, both names).
fn resolve_ref_in(pack: &Index<'_>, from: &str, reference: &str) -> Option<(String, String)> {
    for pass in 0..2 {
        if pass == 1 && reference.len() >= 3 && reference.ends_with("Ref") {
            break;
        }
        let r = if pass == 1 { format!("{reference}Ref") } else { reference.to_owned() };
        let mut m = format!("Actor/{from}.engine__actor__ActorParam.bgyml");
        for _ in 0..CHAIN {
            let Some(doc) = pack.get(&m).and_then(|d| Document::read(d).ok()) else { break };
            let v = root_child(&doc, "Components").and_then(|c| c.get(&r));
            if let Some(Node::String(s)) = v {
                let s = lossy(s);
                let s = s.strip_prefix('?').unwrap_or(&s);
                if s.len() >= 300 {
                    break;
                }
                return Some((s.to_owned(), r));
            }
            match str_of(root_child(&doc, "$parent")).as_deref().and_then(work_member) {
                Some(parent) => m = parent,
                None => break,
            }
        }
    }
    None
}

/// The first `max` bytes of `s`, cut back to a character's start.
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ---- the files put into the new pack

struct Build<'a> {
    /// The base pack's members, read once.
    base: &'a Index<'a>,
    /// `base`'s names and hashes, read once.
    names: sarc::Names<'a>,
    /// What the copied files are named: the new actor's name (a `component-from`'s while it is changed).
    name: String,
    puts: Vec<(String, Vec<u8>)>,
    /// The files a change went through, each copied once: `(copy, source)`, named before the copy is made.
    copies: Vec<(String, String)>,
    /// Where in `copies` a source file's copy may be reused from: a `component-from` changes its donor's component in
    /// copies of its own (the first of its lines' copies), never one an ordinary change made of the same source file.
    scope: usize,
    /// The names the spec's lines put later (each component's file under the new name, the files each add copies from
    /// its donor, each tree's member, the ActorParam): never a copy's.
    reserved: Vec<String>,
}

impl Build<'_> {
    fn put_index(&self, name: &str) -> Option<usize> {
        self.puts.iter().position(|(n, _)| n == name)
    }
    /// A member of the copied pack, else one put into the new pack (a donor's file an add copied), read.
    fn doc(&self, name: &str) -> Option<Document> {
        member_in(self.base, name).or_else(|| Document::read(&self.puts[self.put_index(name)?].1).ok())
    }
    fn put_file(&mut self, name: &str, data: Vec<u8>) -> Result<(), PackError> {
        if self.put_index(name).is_some() {
            return Err(PackError::MadeTwice { name: name.to_owned() });
        }
        if self.puts.len() == PUTS {
            return Err(PackError::TooManyFiles);
        }
        self.puts.push((name.to_owned(), data));
        Ok(())
    }
    fn put_doc(&mut self, name: &str, doc: &Document) -> Result<(), PackError> {
        let bytes = doc.write().map_err(|_| PackError::FileTooLarge { name: name.to_owned() })?;
        self.put_file(name, bytes)
    }
    /// The name of `m`'s copy: the one it was given already (`m` itself when it is a copy, reached through a
    /// reference an earlier change set), else the first free of `m` under the new actor's name, with `m`'s own name
    /// added, with its hash added. A name is free when no other file is copied, made or to be made under it, and the
    /// pack can take it: `m` itself where the pack has it once (replaced), else a new member's name by SARC's rules
    /// whose hash no member of the pack and no other file put has (so never a changed game actor's own file, which
    /// other files may name). `None` when `m` has no type or none is free.
    fn copy_name(&self, m: &str) -> Option<String> {
        let reuse = self.copies.iter().find(|(copy, _)| copy == m);
        if let Some((copy, _)) = reuse.or_else(|| self.copies[self.scope..].iter().find(|(_, source)| source == m)) {
            return Some(copy.clone());
        }
        let folder = m.rfind('/').map_or(0, |s| s + 1);
        let stem = &m[folder..folder + m[folder..].find('.')?];
        let others = || {
            let copies = self.copies.iter().map(|(c, _)| c.as_str());
            copies.chain(self.puts.iter().map(|(n, _)| n.as_str())).chain(self.reserved.iter().map(String::as_str))
        };
        let free = |c: &String| {
            if others().any(|o| o == c) {
                return false;
            }
            if c == m { self.names.count(c) == 1 } else { self.names.new_ok(c, others()) }
        };
        [
            renamed(m, &self.name),
            renamed(m, &format!("{}_{stem}", self.name)),
            renamed(m, &format!("{}_{:08x}", self.name, crate::crc::crc32(m.as_bytes()))),
        ]
        .into_iter()
        .flatten()
        .find(free)
    }
}

/// `m`'s copy under the new actor's name: its folder, the new name, its type
/// (`"Life/LifeParameters/X.game__life__LifeParameters.bgyml"` to `"Life/LifeParameters/<name>.game__life__...bgyml"`).
/// A file a change goes through is named by [`Build::copy_name`], which adds the file's own name where two would meet.
fn renamed(m: &str, name: &str) -> Option<String> {
    let folder = m.rfind('/').map_or(0, |s| s + 1);
    let dot = folder + m[folder..].find('.')?;
    let out = format!("{}{name}{}", &m[..folder], &m[dot..]);
    (out.len() < 400).then_some(out)
}

/// An array index as the C's `strtol` read it: white space, a sign, decimal digits and nothing after.
fn index_of(s: &str) -> Option<i64> {
    s.trim_start_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']).parse().ok()
}

/// The node at `parts` (dictionaries' keys, arrays' indexes) from `n`.
fn walk<'n>(n: Option<&'n Node>, parts: &[String]) -> Option<&'n Node> {
    let mut n = n?;
    for p in parts {
        n = match n {
            Node::Dict(d) => d.get(p)?,
            Node::Array(v) => v.get(usize::try_from(index_of(p)?).ok()?)?,
            _ => return None,
        };
    }
    Some(n)
}

/// [`walk`], to change.
fn walk_mut<'n>(n: Option<&'n mut Node>, parts: &[String]) -> Option<&'n mut Node> {
    let mut n = n?;
    for p in parts {
        n = match n {
            Node::Dict(d) => d.get_mut(p)?,
            Node::Array(v) => v.get_mut(usize::try_from(index_of(p)?).ok()?)?,
            _ => return None,
        };
    }
    Some(n)
}

/// The parents' chain of a file in the pack, nearest first.
fn chain_of(pack: &[u8], doc: &Document) -> Vec<Document> {
    // (a file with no parent: no index of the pack made for it)
    if str_of(root_child(doc, "$parent")).as_deref().and_then(work_member).is_none() {
        return Vec::new();
    }
    chain_of_in(&Index::of(pack), doc)
}

/// [`chain_of`] in a pack's [`Index`].
fn chain_of_in(pack: &Index<'_>, doc: &Document) -> Vec<Document> {
    chain_of_with(&|m| member_in(pack, m), doc)
}

/// The parents' chain of a file, nearest first, each found by its member's name with `find`.
fn chain_of_with(find: &dyn Fn(&str) -> Option<Document>, doc: &Document) -> Vec<Document> {
    let mut out: Vec<Document> = Vec::new();
    let mut parent = str_of(root_child(doc, "$parent"));
    while out.len() < CHAIN {
        let Some(d) = parent.as_deref().and_then(work_member).and_then(|m| find(&m)) else { break };
        parent = str_of(root_child(&d, "$parent"));
        out.push(d);
    }
    out
}

/// The node at `parts` in `doc`, else in its parents' (the nearest that has it).
fn walk_inherited<'n>(doc: &'n Document, parents: &'n [Document], parts: &[String]) -> Option<&'n Node> {
    walk(doc.root.as_ref(), parts).or_else(|| parents.iter().find_map(|p| walk(p.root.as_ref(), parts)))
}

/// One op on `doc`: a set where the file has its path, else an add (a key its parent gives). The op's failure's
/// reason when neither applies.
fn apply_one(doc: &mut Document, p: &Patch, op: &PatchOp) -> Result<(), String> {
    // (the patch's fields with this op alone: never a copy of its other ops, which are up to 10k)
    let mut single = Patch {
        target: p.target.clone(),
        from: None,
        ops: vec![op.clone()],
        kind: p.kind,
        column: p.column.clone(),
        file: p.file.clone(),
        create: p.create,
        replace: p.replace,
    };
    if matches!(op.op, OpKind::Set) {
        if patch::apply(doc, &[PatchUse { patch: &single, layer: 0 }]).applied == 1 {
            return Ok(());
        }
        single.ops[0].op = OpKind::Add;
    }
    let done = patch::apply(doc, &[PatchUse { patch: &single, layer: 0 }]);
    if done.applied == 1 { Ok(()) } else { Err(done.failures.into_iter().next().map(|f| f.why).unwrap_or_default()) }
}

/// A relative change (`{"$add": x}`, `{"$mul": x}`, `{"$atLeast": x}`) made to the number at the op's path: the
/// file's, or its parent's copied into the file first. The node keeps its type ([`Relative::change`]).
fn apply_relative(doc: &mut Document, parents: &[Document], op: &PatchOp, rel: &Relative) -> Result<(), String> {
    let word = match rel {
        Relative::Add(_) => "$add",
        Relative::Mul(_) => "$mul",
        Relative::AtLeast(_) => "$atLeast",
    };
    let parts = &op.parts;
    if walk(doc.root.as_ref(), parts).is_none() {
        let Some(inherited) = walk_inherited(doc, parents, parts).cloned() else {
            return Err(format!("nothing at {} to change by {word}", op.path));
        };
        let nothing = || format!("nothing at {} to change by {word}", op.path);
        let (last, holder_parts) = parts.split_last().ok_or_else(nothing)?;
        match walk_mut(doc.root.as_mut(), holder_parts) {
            Some(Node::Dict(d)) => {
                d.insert(last.as_str(), inherited);
            }
            _ => return Err(format!("{} is its parent's and cannot be copied here", op.path)),
        }
    }
    let n = walk_mut(doc.root.as_mut(), parts).ok_or_else(|| format!("nothing at {} to change by {word}", op.path))?;
    rel.change(n).map_err(|why| format!("{}: {why}", op.path))
}

/// `p`'s ops applied to `doc` (the file or reference `what`): an op whose path goes through a Work reference (of the
/// file or of its parents) is applied to that file's copy, made under the new actor's name, and `doc`'s reference
/// names the copy.
fn patch_doc(b: &mut Build<'_>, doc: &mut Document, p: &Patch, what: &str, depth: usize) -> Result<(), PackError> {
    let nops = p.ops.len();
    // 0 to do, 1 done, 2 applied in a copy and its reference still to set
    let mut done = vec![0u8; nops];
    let parents = chain_of_with(&|m| b.doc(m), doc);
    let change = |op: &PatchOp, why: String| PackError::Change { what: what.to_owned(), path: op.path.clone(), why };
    for k in 0..nops {
        if done[k] != 0 {
            continue;
        }
        let op = &p.ops[k];
        // the first part where the file (or a parent) holds a Work reference, the op's path going on past it
        let mut through: Option<(usize, String)> = None;
        for i in 1..op.parts.len() {
            let n = walk_inherited(doc, &parents, &op.parts[..i]);
            if let Some(target) = is_work_gyml(n) {
                through = Some((i, target));
                break;
            }
            if !n.is_some_and(|n| matches!(n, Node::Dict(_) | Node::Array(_))) {
                break;
            }
        }
        let Some((at, target)) = through else {
            let rel = op.relative;
            // an add into a list of the file's root that only a parent has (an AnimationParam's AnimationResources):
            // the parent's list copied into the file first, so the add goes into the whole list; and one at the start
            // or end of a list neither has makes it
            if matches!(op.op, OpKind::Add)
                && op.parts.len() == 2
                && matches!(doc.root, Some(Node::Dict(_)))
                && walk(doc.root.as_ref(), &op.parts[..1]).is_none()
            {
                let list = match walk_inherited(doc, &parents, &op.parts[..1]) {
                    Some(list @ Node::Array(_)) => Some(list.clone()),
                    None if matches!(op.parts[1].as_str(), "0" | "-") => Some(Node::Array(Vec::new())),
                    _ => None,
                };
                if let (Some(list), Some(Node::Dict(root))) = (list, doc.root.as_mut()) {
                    root.insert(op.parts[0].as_str(), list);
                }
            }
            let applied = match &rel {
                Some(rel) => apply_relative(doc, &parents, op, rel),
                None => apply_one(doc, p, op),
            };
            applied.map_err(|why| change(op, why))?;
            done[k] = 1;
            continue;
        };
        if depth >= FOLLOW_DEPTH {
            return Err(PackError::TooDeep { what: what.to_owned(), path: op.path.clone() });
        }
        // every op through the same file, made one patch of that file
        let Some(m) = work_member(&target).filter(|m| renamed(m, &b.name).is_some()) else {
            return Err(PackError::NotCopyable {
                what: what.to_owned(),
                path: op.path.clone(),
                target: cut(&target, 200).to_owned(),
            });
        };
        // (each file its own copy: two files of one folder and type never one copy with both's changes)
        let Some((copy, work)) = b.copy_name(&m).and_then(|c| member_work(&c).map(|w| (c, w))) else {
            return Err(PackError::MadeTwice { name: renamed(&m, &b.name).unwrap_or_default() });
        };
        // (its name kept from here: a file it names, copied while it is changed, never takes it too)
        if !b.copies.iter().any(|(c, _)| *c == copy) {
            b.copies.push((copy.clone(), m.clone()));
        }
        // (this same file changed already, through another path)
        let prior = b.put_index(&copy);
        let sub = match prior {
            Some(i) => Document::read(&b.puts[i].1).ok(),
            None => b.doc(&m),
        };
        let Some(mut sub) = sub else {
            return Err(PackError::ThroughNotInPack {
                what: what.to_owned(),
                path: op.path.clone(),
                member: m,
                via: op.parts[at - 1].clone(),
            });
        };
        let mut inner = p.clone();
        inner.ops.clear();
        for (o, d) in p.ops[k..].iter().zip(&mut done[k..]) {
            if *d != 0 || o.parts.len() <= at {
                continue;
            }
            if is_work_gyml(walk_inherited(doc, &parents, &o.parts[..at])).as_deref() != Some(target.as_str()) {
                continue;
            }
            let mut o = o.clone();
            o.parts.drain(..at);
            inner.ops.push(o);
            *d = 2;
        }
        patch_doc(b, &mut sub, &inner, &m, depth + 1)?;
        match prior {
            // (the earlier copy replaced)
            Some(i) => b.puts[i].1 = sub.write().map_err(|_| PackError::FileTooLarge { name: copy.clone() })?,
            None => b.put_doc(&copy, &sub)?,
        }
        // doc's references (each op's path up to the reference) name the copy
        for (op, d) in p.ops[k..].iter().zip(&mut done[k..]) {
            if *d != 2 {
                continue;
            }
            *d = 1;
            let parts = &op.parts;
            if let Some(Node::String(s)) = walk_mut(doc.root.as_mut(), &parts[..at]) {
                if s.as_slice() != work.as_bytes() {
                    *s = work.as_bytes().to_vec();
                }
                continue;
            }
            // the reference is a parent's: added to the copy, in the dictionary that holds it
            let set = match walk_mut(doc.root.as_mut(), &parts[..at - 1]) {
                Some(Node::Dict(holder)) => holder.insert(parts[at - 1].as_str(), Node::string(&work)),
                _ => false,
            };
            if !set {
                return Err(PackError::RefNotSet {
                    what: what.to_owned(),
                    path: op.path.clone(),
                    reference: parts[at - 1].clone(),
                });
            }
        }
    }
    Ok(())
}

// ---- removals: what the actor's own behaviour trees name

/// Whether `word` stands in `s` as CamelCase words do ("Liftable" in "QueryLiftableIsBindState"). Words under three
/// letters say too little and are never found. A word starts the name, or follows a `_` or a digit, or (a capital
/// first) a lower-case letter: one in lower case after a lower-case letter is the middle of another word ("liftable"
/// in "QueryUnliftableState"), which the C took.
fn word_in(s: &str, word: &str) -> bool {
    let (s, w) = (s.as_bytes(), word.as_bytes());
    if w.len() < 3 {
        return false;
    }
    (0..s.len()).filter(|&i| s[i..].starts_with(w)).any(|i| {
        let start = i == 0
            || (s[i - 1].is_ascii_lowercase() && !w[0].is_ascii_lowercase())
            || s[i - 1] == b'_'
            || s[i - 1].is_ascii_digit();
        let end = s.get(i + w.len()).is_none_or(|&e| e.is_ascii_uppercase() || e == b'_');
        start && end
    })
}

/// What a `component-from`'s copies are named: the new actor's name and the component's word (the actor's own files
/// of those types may have the actor's name).
fn component_from_name(name: &str, used: &str) -> String {
    format!("{name}_{}", word_of(used))
}

/// A `component-from` line's donor component, its files put already (by the add's steps), copied and changed under
/// its own name: the reference and the value it is set to.
fn component_from(
    b: &mut Build<'_>,
    read: &mut Read<'_>,
    l: &Line,
    plan: &AddPlan,
    actor: &str,
) -> Result<(String, String), PackError> {
    let mut comp = b.doc(&plan.member).ok_or_else(|| PackError::NotInDonor { member: plan.member.clone() })?;
    let p = match read(&l.arg2) {
        None => Err("cannot be read".to_owned()),
        Some(text) => Patch::parse(&text).map_err(|e| e.to_string()),
    };
    let p = p.map_err(|why| PackError::Changes { reference: plan.used.clone(), why })?;
    let own = component_from_name(actor, &plan.used);
    own.clone_into(&mut b.name);
    // (its donor's files are changed in copies of its own: an ordinary change's copy of the same source is another's)
    let scope = std::mem::replace(&mut b.scope, b.copies.len());
    let changed = patch_doc(b, &mut comp, &p, &plan.used, 0);
    b.scope = scope;
    actor.clone_into(&mut b.name);
    changed?;
    let name =
        plan.root.clone().ok_or_else(|| PackError::NoType { actor: l.arg.clone(), member: plan.member.clone() })?;
    b.put_doc(&name, &comp)?;
    let value = format!("?{name}");
    if value.len() >= 420 {
        return Err(PackError::NameTooLong { name });
    }
    Ok((plan.used.clone(), value))
}

/// The component word of a reference: "LiftableRef" Liftable, "ModelInfoRef" ModelInfo, "CppExecutorParam"
/// CppExecutor.
fn word_of(reference: &str) -> &str {
    let r = if reference.len() > 3 { reference.strip_suffix("Ref").unwrap_or(reference) } else { reference };
    if r.len() > 5 { r.strip_suffix("Param").unwrap_or(r) } else { r }
}

/// The behaviour trees (`.ainb` members) of a pack's members, read; a member that is not one is passed over.
fn trees<'m>(members: &'m [sarc::Member<'_>]) -> impl Iterator<Item = (String, Ainb)> + 'm {
    members.iter().filter_map(|m| {
        let name = m.name_str()?;
        if !name.ends_with(".ainb") {
            return None;
        }
        Some((name.to_owned(), Ainb::read(m.data).ok()?))
    })
}

/// A node of the pack's behaviour trees whose name holds the component's word as a CamelCase word
/// ("LiftableRef": QueryLiftableIsBindState): the node's name (its first 119 bytes) and its tree's member (199). What
/// a removal is refused by.
#[must_use]
pub fn tree_uses(pack: &[u8], reference: &str) -> Option<(String, String)> {
    tree_uses_in(&sarc::members(pack).unwrap_or_default(), reference)
}

/// [`tree_uses`] of a pack's members read before.
fn tree_uses_in(members: &[sarc::Member<'_>], reference: &str) -> Option<(String, String)> {
    let word = word_of(reference);
    for (file, tree) in trees(members) {
        for i in 0..tree.node_count() {
            if let Some(node) = tree.node_name(i).filter(|n| word_in(n, word)) {
                return Some((cut(node, 119).to_owned(), cut(&file, 199).to_owned()));
            }
        }
    }
    None
}

/// The bones the pack's behaviour trees name ([`Ainb::bones`] of every `.ainb` member), a bone more than once as it
/// is. What the skeleton check holds a model given to the actor to, with its animations' and components'.
#[must_use]
pub fn tree_bones(pack: &[u8]) -> Vec<String> {
    let members = sarc::members(pack).unwrap_or_default();
    trees(&members).flat_map(|(_, t)| t.bones()).collect()
}

// ---- the files a component copied from another actor's pack needs

/// A pack's members by name, its table read once (a name the pack holds twice: none, as [`raw_member`] has it; an
/// unreadable pack: no member).
struct Index<'p>(HashMap<&'p [u8], Option<&'p [u8]>>);

impl<'p> Index<'p> {
    fn of(pack: &'p [u8]) -> Self {
        Index::of_members(&sarc::members(pack).unwrap_or_default())
    }

    /// The index of a pack's members read before (its table not read again).
    fn of_members(members: &[sarc::Member<'p>]) -> Self {
        let mut by_name: HashMap<&[u8], Option<&[u8]>> = HashMap::with_capacity(members.len());
        for m in members {
            by_name.entry(m.name).and_modify(|d| *d = None).or_insert(Some(m.data));
        }
        Index(by_name)
    }

    /// The member of `name`, as [`raw_member`] reads it.
    fn get(&self, name: &str) -> Option<&'p [u8]> {
        self.0.get(name.as_bytes()).copied().flatten()
    }
}

/// The members an add copies from the donor's pack: `m` with its parents and the files it names, each one `base` lacks
/// and an earlier line does not put (`staged`, a file the pack gets already: not gone into either), in `out` (once
/// each).
fn needs_of(
    base: &Index<'_>,
    donor: &Index<'_>,
    m: &str,
    depth: usize,
    staged: &[String],
    out: &mut Vec<String>,
) -> Result<(), PackError> {
    if out.iter().chain(staged).any(|o| o == m) || base.get(m).is_some() {
        return Ok(());
    }
    let d = donor.get(m).ok_or_else(|| PackError::NotInDonor { member: m.to_owned() })?;
    out.push(m.to_owned());
    if depth >= 8 || d.len() < 2 || !(d.starts_with(b"YB") || d.starts_with(b"BY")) {
        return Ok(());
    }
    let Ok(doc) = Document::read(d) else { return Ok(()) };
    // every Work .gyml string of it (its parent among them) that the donor has, by a stack of at most 512 nodes as the
    // C walked it (children past that are not looked at)
    let mut stack: Vec<&Node> = doc.root.iter().collect();
    while let Some(n) = stack.pop() {
        if n.is_container() {
            for i in 0..n.len() {
                if stack.len() >= 512 {
                    break;
                }
                stack.extend(n.child(i));
            }
        } else if let Some(sub) = is_work_gyml(Some(n)).as_deref().and_then(work_member)
            && donor.get(&sub).is_some()
        {
            needs_of(base, donor, &sub, depth + 1, staged, out)?;
        }
    }
    Ok(())
}

/// What an add (`add-from`) takes from its donor, planned before any line is made: the component's member, the
/// reference it is under and the files it copies ([`needs_of`]), each by its name and size, and how many of the
/// staged names the walk stopped at (`staged`). No bytes are kept: the donor's pack is let go, and read again for the
/// files when the add is put ([`take_add`]), after every other line.
#[derive(PartialEq)]
struct AddPlan {
    member: String,
    used: String,
    files: Vec<(String, usize)>,
    staged: usize,
    /// A `component-from`'s changed component's own member name, chosen at planning: free in the pack (no member of
    /// the copied pack, no other file the lines put, no copy) so that putting it never replaces another's.
    root: Option<String>,
}

/// The add's walk of one read of its donor (`index`, its members): what [`AddPlan`] holds, stopping at `staged`.
/// `base`: the base pack's members.
fn walk_add(base: &Index<'_>, index: &Index<'_>, l: &Line, staged: &[String]) -> Result<AddPlan, PackError> {
    let (member, used) = resolve_ref_in(index, &l.arg, &l.reference)
        .filter(|(m, _)| !m.is_empty())
        .ok_or_else(|| PackError::NoDonorComponent { donor: l.arg.clone(), reference: l.reference.clone() })?;
    let mut needs = Vec::new();
    needs_of(base, index, &member, 0, staged, &mut needs)?;
    let files: Vec<(String, usize)> = needs.into_iter().filter_map(|n| index.get(&n).map(|d| (n, d.len()))).collect();
    Ok(AddPlan { member, used, files, staged: staged.len(), root: None })
}

/// `staged`: the files lines before it put (where the donor walk stops); `bytes`: what the adds planned so far copy,
/// this one's added (past `PACK_MAX`, refused here).
fn plan_add(
    base: &Index<'_>,
    read: &mut Read<'_>,
    l: &Line,
    staged: &[String],
    bytes: &mut usize,
) -> Result<AddPlan, PackError> {
    let donor = read(&format!("pack:{}", l.arg))
        .ok_or_else(|| PackError::NoDonorPack { donor: l.arg.clone(), reference: l.reference.clone() })?;
    let plan = walk_add(base, &Index::of(&donor), l, staged)?;
    *bytes = plan.files.iter().fold(*bytes, |b, (_, n)| b.saturating_add(*n));
    if *bytes > PACK_MAX {
        return Err(PackError::PackTooLarge);
    }
    Ok(plan)
}

/// An add's files, read out of its donor's pack again, once the pack is known to take them. `staged`: every name
/// staged, of which the plan's walk stopped at the first `plan.staged`.
fn take_add(
    base: &Index<'_>,
    read: &mut Read<'_>,
    l: &Line,
    plan: &AddPlan,
    staged: &[String],
) -> Result<Vec<(String, Vec<u8>)>, PackError> {
    let donor = read(&format!("pack:{}", l.arg))
        .ok_or_else(|| PackError::NoDonorPack { donor: l.arg.clone(), reference: l.reference.clone() })?;
    let index = Index::of(&donor);
    // (every planned file, or none: a donor that lost one since the plan read it, a mod's layer serving another pack
    // now, is refused as at the plan, never made with a component naming a file the pack lacks)
    if let Some((n, _)) = plan.files.iter().find(|(n, _)| index.get(n).is_none()) {
        return Err(PackError::NotInDonor { member: n.clone() });
    }
    // (and the same walk: a donor replaced with the same names can name other files, or give one another size, which
    // the counts before were not of; both checked before any of its bytes are copied)
    // (the member name a `component-from` chose at the plan is not the walk's)
    let again = AddPlan { root: plan.root.clone(), ..walk_add(base, &index, l, &staged[..plan.staged])? };
    if again != *plan {
        return Err(PackError::DonorChanged { donor: l.arg.clone(), reference: l.reference.clone() });
    }
    let files: Vec<(String, Vec<u8>)> =
        plan.files.iter().filter_map(|(n, _)| index.get(n).map(|d| (n.clone(), d.to_vec()))).collect();
    #[cfg(test)]
    tests::COPIED.with(|c| c.set(c.get() + files.len()));
    Ok(files)
}

/// A new actor's pack: `base` (the decompressed pack of the actor it copies, as the layers serve it), `spec` (its
/// `packs/<name>.txt`) and the files the spec names, read with `read` (see the module's doc). The pack gets the new
/// ActorParam (`Actor/<name>.engine__actor__ActorParam.bgyml`: `$parent` the copied actor's, `Components` its
/// changed, added and removed references) and the changed components (each the copied actor's file of that
/// reference, patched, under the new name, with the files a change goes through), the components copied from other
/// actors and the trees added to the copy. A changed game actor (its name and from the same: `content.changeActor`)
/// keeps its own ActorParam, its Components' references changed there.
pub fn make(base: &[u8], spec: &[u8], read: &mut Read<'_>) -> Result<Vec<u8>, PackError> {
    let s = Spec::parse(spec).ok_or(PackError::NotSpec)?;
    let from_param = format!("Actor/{}.engine__actor__ActorParam.bgyml", s.from);
    let new_param = format!("Actor/{}.engine__actor__ActorParam.bgyml", s.name);
    // (the base's table read once, as the writer reads it: every lookup in it below, and the writing, from this)
    let arc = sarc::Archive::read(base).ok_or(PackError::PackUnreadable)?;
    let base_members = arc.members();
    let base_ix = Index::of_members(&base_members);
    let src = member_in(&base_ix, &from_param).ok_or_else(|| PackError::NoActorParam { param: from_param.clone() })?;
    let in_place = s.name == s.from;
    let mut doc = Document {
        big_endian: src.big_endian,
        version: src.version,
        root: Some(if in_place { src.root.unwrap_or(Node::Null) } else { Node::Dict(Dict::new()) }),
    };
    let names = arc.names();
    // the names the lines put, kept from the copies a change makes (`staged`: those put before the next add, in the
    // lines' order); each add planned, its error kept for its line
    let mut reserved = vec![new_param.clone()];
    let mut staged: Vec<String> = Vec::new();
    let mut add_bytes = 0usize;
    let mut adds: Vec<Option<Result<AddPlan, PackError>>> = Vec::with_capacity(s.lines.len());
    for l in &s.lines {
        let mut add = None;
        match l.kind {
            LineKind::Component => {
                if let Some((m, _)) = resolve_ref_in(&base_ix, &s.from, &l.reference)
                    && let Some(n) = renamed(&m, &s.name)
                {
                    reserved.push(n.clone());
                    staged.push(n);
                }
            }
            LineKind::AddFrom | LineKind::ComponentFrom => {
                let plan = plan_add(&base_ix, &mut *read, l, &staged, &mut add_bytes);
                if let Ok(p) = &plan {
                    reserved.extend(p.files.iter().map(|(n, _)| n.clone()));
                    staged.extend(p.files.iter().map(|(n, _)| n.clone()));
                }
                add = Some(plan);
            }
            LineKind::Tree => reserved.push(l.arg2.clone()),
            LineKind::AddFile | LineKind::Remove => {}
        }
        adds.push(add);
    }
    // each `component-from`'s own member, chosen once every line is planned: the name by the actor and the component,
    // else with the donor file's hash added; free by the pack's names and every name a line puts (a later add's donor
    // files among them), so no member is replaced and no donor's file is taken for it. It is no staged name: a donor
    // walk that meets a file of that name copies the donor's, its own data
    for (l, add) in s.lines.iter().zip(adds.iter_mut()) {
        let Some(Ok(p)) = add.as_mut().filter(|_| l.kind == LineKind::ComponentFrom) else { continue };
        let own = component_from_name(&s.name, &p.used);
        let hashed = format!("{own}_{:08x}", crate::crc::crc32(p.member.as_bytes()));
        let free = |c: &String| !reserved.contains(c) && names.new_ok(c, reserved.iter().map(String::as_str));
        let root = [renamed(&p.member, &own), renamed(&p.member, &hashed)].into_iter().flatten().find(free);
        let name = renamed(&p.member, &own).unwrap_or_default();
        p.root.clone_from(&root);
        match root {
            Some(n) => reserved.push(n),
            None => *add = Some(Err(PackError::MadeTwice { name })),
        }
    }
    let mut b =
        Build { base: &base_ix, names, name: s.name.clone(), puts: Vec::new(), copies: Vec::new(), scope: 0, reserved };
    // the Components dictionary, taken out of the document while the lines change it and put back after
    let mut had_components = false;
    let mut comps = Dict::new();
    match doc.root.as_mut() {
        Some(Node::Dict(root)) if in_place => match root.remove("Components") {
            Some(Node::Dict(c)) => {
                comps = c;
                had_components = true;
            }
            Some(_) => return Err(PackError::ComponentsNotDict { actor: s.from.clone() }),
            None => {}
        },
        Some(Node::Dict(root)) => {
            root.insert("$parent", Node::string(&format!("Work/Actor/{}.engine__actor__ActorParam.gyml", s.from)));
        }
        _ => return Err(PackError::ActorParamNotDict { actor: s.from.clone() }),
    }
    // every other line's files first, then the adds': what the others put (the copies their changes make too) is
    // known before an add's files are copied out of its donor, and counted with the adds after it, the trees and the
    // ActorParam. The references the lines set are set in the spec's order after (`sets`): a later line's wins.
    let trees = s.lines.iter().filter(|l| l.kind == LineKind::Tree).count();
    let mut adds_left: usize = adds.iter().flatten().flatten().map(|p| p.files.len()).sum();
    let mut add_bytes_left: usize = adds.iter().flatten().flatten().flat_map(|p| &p.files).map(|(_, n)| n).sum();
    let (add_lines, others): (Vec<_>, Vec<_>) = s
        .lines
        .iter()
        .zip(adds)
        .enumerate()
        .filter(|(_, (l, _))| l.kind != LineKind::Tree)
        .partition(|(_, (l, _))| matches!(l.kind, LineKind::AddFrom | LineKind::ComponentFrom));
    let mut sets: Vec<(usize, String, String)> = Vec::with_capacity(s.lines.len());
    for (i, (l, add)) in others.into_iter().chain(add_lines) {
        let no_component = || PackError::NoComponent { actor: s.from.clone(), reference: l.reference.clone() };
        let (reference, value) = match l.kind {
            LineKind::Remove => {
                let (_, used) = resolve_ref_in(&base_ix, &s.from, &l.reference)
                    .filter(|(m, _)| !m.is_empty())
                    .ok_or_else(no_component)?;
                if let Some((node, file)) = tree_uses_in(&base_members, &used) {
                    return Err(PackError::RemoveUsed { actor: s.from.clone(), reference: used, file, node });
                }
                // (the game's own way: "" takes a parent's component away)
                (used, String::new())
            }
            LineKind::AddFile => {
                if base_ix.get(&l.arg).is_none() {
                    return Err(PackError::NoAddFile {
                        actor: s.from.clone(),
                        member: l.arg.clone(),
                        reference: l.reference.clone(),
                    });
                }
                (l.reference.clone(), format!("?{}", l.arg))
            }
            LineKind::AddFrom | LineKind::ComponentFrom => {
                let plan = add.ok_or(PackError::NotSpec)??; // (planned for every add line)
                adds_left -= plan.files.len();
                add_bytes_left -= plan.files.iter().map(|(_, n)| n).sum::<usize>();
                let new = plan.files.iter().filter(|(n, _)| b.put_index(n).is_none()).count();
                if b.puts.len() + new + adds_left + trees + 1 > PUTS {
                    return Err(PackError::TooManyFiles);
                }
                let put: usize = b.puts.iter().map(|(_, d)| d.len()).sum();
                let mine: usize = plan.files.iter().map(|(_, n)| n).sum();
                if put.saturating_add(mine).saturating_add(add_bytes_left) > PACK_MAX {
                    return Err(PackError::PackTooLarge);
                }
                for (name, data) in take_add(&base_ix, &mut *read, l, &plan, &staged)? {
                    if b.put_index(&name).is_none() {
                        b.put_file(&name, data)?;
                    }
                }
                if l.kind == LineKind::AddFrom {
                    (plan.used, format!("?{}", plan.member))
                } else {
                    component_from(&mut b, &mut *read, l, &plan, &s.name)?
                }
            }
            // the copied file, changed, under the new name
            LineKind::Component | LineKind::Tree => {
                let (from_member, used) = resolve_ref_in(&base_ix, &s.from, &l.reference)
                    .filter(|(m, _)| !m.is_empty())
                    .ok_or_else(no_component)?;
                let source = match base_ix.get(&from_member) {
                    Some(bytes) => Document::read(bytes).ok(),
                    None => read(&format!("romfs:{from_member}")).and_then(|bytes| Document::read(&bytes).ok()),
                };
                let Some(mut comp) = source else {
                    return Err(PackError::ComponentNotInPack {
                        actor: s.from.clone(),
                        reference: used,
                        member: from_member,
                    });
                };
                let p = match read(&l.arg) {
                    None => Err("cannot be read".to_owned()),
                    Some(text) => Patch::parse(&text).map_err(|e| e.to_string()),
                };
                let p = p.map_err(|why| PackError::Changes { reference: used.clone(), why })?;
                patch_doc(&mut b, &mut comp, &p, &used, 0)?;
                let name = renamed(&from_member, &s.name)
                    .ok_or_else(|| PackError::NoType { actor: s.from.clone(), member: from_member.clone() })?;
                b.put_doc(&name, &comp)?;
                let value = format!("?{name}");
                if value.len() >= 420 {
                    return Err(PackError::NameTooLong { name });
                }
                (used, value)
            }
        };
        sets.push((i, reference, value));
    }
    sets.sort_by_key(|(i, ..)| *i);
    for (_, reference, value) in sets {
        // a changed game actor's own reference takes its new value; a new actor's is added once
        if in_place && let Some(v) = comps.get_mut(&reference) {
            *v = Node::string(&value);
            continue;
        }
        if !comps.insert(reference.as_str(), Node::string(&value)) {
            return Err(PackError::ChangedTwice { reference });
        }
    }
    // trees: each a copy of a behaviour tree of the pack, changed, as a member of its own
    for l in s.lines.iter().filter(|l| l.kind == LineKind::Tree) {
        let text = read(&l.arg).ok_or_else(|| PackError::TreeUnreadable { tree: l.reference.clone() })?;
        // (a tree that adds nodes: the player's game's schema, what its new nodes are checked by)
        let adds = text.windows(5).any(|w| w == b"\"add\"");
        let schema = if adds { read("schema:ainb") } else { None };
        let made = ainb::tree_in(|m| base_ix.get(m), &text, schema.as_deref())
            .map_err(|e| PackError::Tree { tree: l.reference.clone(), why: e.to_string() })?;
        b.put_file(&l.arg2, made)?;
    }
    if (had_components || !comps.is_empty())
        && let Some(Node::Dict(root)) = doc.root.as_mut()
    {
        root.insert("Components", Node::Dict(comps));
    }
    b.put_doc(&new_param, &doc)?;
    let puts: Vec<Put<'_>> = b
        .puts
        .iter()
        .map(|(name, data)| Put { name: name.as_str(), data: data.as_slice(), only_replace: false })
        .collect();
    let out = match sarc::put_read(arc, &puts, PACK_MAX) {
        Ok(out) => out,
        Err(sarc::SarcError::TooLarge) => return Err(PackError::PackTooLarge),
        Err(_) => return Err(PackError::PackUnreadable),
    };
    let archive = out.archive.ok_or(PackError::NothingPut)?;
    // (a member the pack has with these bytes already is put: a changed game actor's ActorParam whose references all
    // stay the same, its own file changed in place under its own name)
    if let Some(i) = out.status.iter().position(|s| *s == PutStatus::Not) {
        return Err(PackError::NotPut { name: b.puts[i].0.clone() });
    }
    Ok(archive)
}

// ---- an actor's component as the actor sees it (content.read.component)

/// `src`'s keys put into `dst` where `dst` lacks them (dictionaries, all the way down): a file over its parent.
fn merge_under(dst: &mut Node, src: &Node) {
    let (Node::Dict(dst), Node::Dict(src)) = (dst, src) else { return };
    for (key, value) in src.iter() {
        match dst.get_mut(key) {
            Some(d) => merge_under(d, value),
            None => {
                dst.insert(key.to_vec(), value.clone());
            }
        }
    }
}

/// A document merged over its parents' chain in the pack, its `"$parent"` left out.
fn merge_chain(pack: &[u8], doc: &mut Document) {
    let parents = chain_of(pack, doc);
    if let Some(root) = doc.root.as_mut() {
        for p in &parents {
            if let Some(pr) = &p.root {
                merge_under(root, pr);
            }
        }
        if let Node::Dict(d) = root {
            d.remove("$parent");
        }
    }
}

/// A file of the pack as its actor sees it: merged over its parents, `"$parent"` left out.
fn merged_member(pack: &[u8], m: &str) -> Option<Node> {
    let mut doc = member(pack, m)?;
    merge_chain(pack, &mut doc);
    doc.root
}

/// Every value of `node` that names a file of the pack (`"Work/...gyml"`) replaced by that file's values, `depth`
/// files down (a file the pack does not have keeps its name).
fn inline_refs(pack: &[u8], node: &mut Node, depth: usize) {
    let children: Vec<&mut Node> = match node {
        Node::Dict(d) => d.iter_mut().map(|(_, c)| c).collect(),
        Node::Array(v) => v.iter_mut().collect(),
        _ => return,
    };
    for c in children {
        let sub = if depth > 0 {
            is_work_gyml(Some(c)).as_deref().and_then(work_member).and_then(|m| merged_member(pack, &m))
        } else {
            None
        };
        match sub {
            Some(mut sub) => {
                inline_refs(pack, &mut sub, depth - 1);
                *c = sub;
            }
            None => inline_refs(pack, c, depth),
        }
    }
}

/// The file an actor's component reference names (through the actor's `$parent` chain; `reference` with or without
/// `"Ref"`): its path as the reference has it, a member of the pack or a file of the RomFS the packs share (an NPC's
/// schedule). `None` when the actor has no such component, or takes it away.
#[must_use]
pub fn reference(pack: &[u8], actor: &str, reference: &str) -> Option<String> {
    resolve_ref(pack, actor, reference).map(|(member, _)| member).filter(|m| !m.is_empty())
}

/// A member of a pack by its path, when the pack has it exactly once.
#[must_use]
pub fn member_bytes<'p>(pack: &'p [u8], name: &str) -> Option<&'p [u8]> {
    raw_member(pack, name)
}

/// An actor's component as the actor sees it: the file its reference names (through the actor's `$parent` chain;
/// `reference` with or without `"Ref"`), merged over that file's own parents, `"$parent"` left out, and the files it
/// names put in its values, four files down. The document, and the component's member.
pub fn component(pack: &[u8], actor: &str, reference: &str) -> Result<(Document, String), PackError> {
    component_with(pack, actor, reference, true)
}

/// [`component`], with the files it names put in its values only when `inline` (a caller that reads a
/// reference as a name, like [`bundle_actors`], keeps them as references).
fn component_with(pack: &[u8], actor: &str, reference: &str, inline: bool) -> Result<(Document, String), PackError> {
    let (m, used) = resolve_ref(pack, actor, reference)
        .ok_or_else(|| PackError::NoSuchComponent { actor: actor.to_owned(), reference: reference.to_owned() })?;
    if m.is_empty() {
        return Err(PackError::TakenAway { actor: actor.to_owned(), reference: used });
    }
    let mut doc = member(pack, &m).ok_or_else(|| PackError::NotInItsPack {
        actor: actor.to_owned(),
        reference: used.clone(),
        member: m.clone(),
    })?;
    merge_chain(pack, &mut doc);
    if inline && let Some(root) = doc.root.as_mut() {
        inline_refs(pack, root, 4);
    }
    Ok((doc, m))
}

/// The actor a reference names, as `<name>`: `"Work/Actor/<name>.engine__actor__ActorParam.gyml"` and
/// `"?ActorSystem/ActorName/<name>.engine__actor__ActorName.bgyml"` both read as `<name>` (what `read.item`
/// looks its `_Name` label and icon up under); a plain name reads as itself.
fn actor_name_of_ref(v: &str) -> &str {
    let v = v.strip_prefix('?').unwrap_or(v);
    for (dir, end) in [
        ("Work/Actor/", ".engine__actor__ActorParam.gyml"),
        ("ActorSystem/ActorName/", ".engine__actor__ActorName.bgyml"),
    ] {
        if let Some(name) = v.strip_prefix(dir).and_then(|r| r.strip_suffix(end)) {
            return name;
        }
    }
    v
}

/// A string of an actor's ActorParam (`key`, as `ActorNameRef`: the game's files keep it inside `Components`;
/// one at the file's root is read too), its own or the nearest parent's along its `$parent` chain. An actor
/// named through a reference (see [`actor_name_of_ref`], with or without its `?`) reads as that actor's name.
/// `None` when no file of the chain has it, or it is empty.
#[must_use]
pub fn actor_param_string(pack: &[u8], actor: &str, key: &str) -> Option<String> {
    let ix = Index::of(pack);
    let mut m = format!("Actor/{actor}.engine__actor__ActorParam.bgyml");
    for _ in 0..CHAIN {
        let doc = ix.get(&m).and_then(|d| Document::read(d).ok())?;
        let at = root_child(&doc, key).or_else(|| root_child(&doc, "Components").and_then(|c| c.get(key)));
        if let Some(v) = str_of(at) {
            let named = actor_name_of_ref(&v);
            return (!named.is_empty() && named.len() < 300).then(|| named.to_owned());
        }
        m = str_of(root_child(&doc, "$parent")).as_deref().and_then(work_member)?;
    }
    None
}

/// The actors an item's pack says it gives with it: its PouchContent component's `BundleActor` (a string, or a list
/// of them; a reference to an actor reads as that actor's name, as [`actor_param_string`] reads one), empty
/// strings left out. Empty when it has no such component or names none.
#[must_use]
pub fn bundle_actors(pack: &[u8], actor: &str) -> Vec<String> {
    // Without inlining: a `BundleActor` file in the pack would become its contents, not the name it refs.
    let Ok((doc, _)) = component_with(pack, actor, "PouchContent", false) else { return Vec::new() };
    let names = |n: &Node| -> Vec<String> {
        match n {
            Node::Array(a) => a.iter().filter_map(|x| x.as_bytes().map(lossy)).collect(),
            other => other.as_bytes().map(lossy).into_iter().collect(),
        }
    };
    root_child(&doc, "BundleActor")
        .map(names)
        .unwrap_or_default()
        .into_iter()
        .map(|n| actor_name_of_ref(&n).to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dict(entries: &[(&str, Node)]) -> Node {
        let mut d = Dict::new();
        for (k, v) in entries {
            d.insert(*k, v.clone());
        }
        Node::Dict(d)
    }

    fn file(root: Node) -> Vec<u8> {
        Document { big_endian: false, version: 7, root: Some(root) }.write().unwrap()
    }

    const PARAM_A: &str = "Actor/Obj_A.engine__actor__ActorParam.bgyml";
    const LIFE_A: &str = "Component/Life/Obj_A.game__component__Life.bgyml";
    const SUB_A: &str = "Component/LifeParam/Obj_A.game__life__P.bgyml";

    /// A made-up pack: Obj_A's ActorParam (parent Obj_Base's) with a Life component naming a parameter file.
    fn base_pack() -> Vec<u8> {
        base_pack_with(&[])
    }

    /// [`base_pack`] with the members `extra` too.
    fn base_pack_with(extra: &[(&str, &[u8])]) -> Vec<u8> {
        let param = file(dict(&[
            ("$parent", Node::string("Work/Actor/Obj_Base.engine__actor__ActorParam.gyml")),
            ("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))])),
        ]));
        let base_param = file(dict(&[(
            "Components",
            dict(&[("ModelInfoRef", Node::string("?Component/ModelInfo/Obj_Base.game__component__ModelInfo.bgyml"))]),
        )]));
        let life = file(dict(&[
            ("Life", Node::Int(10)),
            ("Params", Node::string("Work/Component/LifeParam/Obj_A.game__life__P.gyml")),
        ]));
        let sub = file(dict(&[("MaxLife", Node::Int(5))]));
        let model = file(dict(&[("Name", Node::string("m"))]));
        let mut members: Vec<(&str, &[u8])> = vec![
            (PARAM_A, &param),
            ("Actor/Obj_Base.engine__actor__ActorParam.bgyml", &base_param),
            (LIFE_A, &life),
            (SUB_A, &sub),
            ("Component/ModelInfo/Obj_Base.game__component__ModelInfo.bgyml", &model),
        ];
        members.extend_from_slice(extra);
        sarc::build(&members).unwrap()
    }

    fn reader(files: HashMap<String, Vec<u8>>) -> impl FnMut(&str) -> Option<Vec<u8>> {
        move |rel| files.get(rel).cloned()
    }

    fn read_member(pack: &[u8], name: &str) -> Node {
        member(pack, name).unwrap().root.unwrap()
    }

    #[test]
    fn reads_a_spec() {
        let s = Spec::parse(
            b"longshot content pack 1\nname Obj_M1a2b3c4d_X\nfrom Obj_A\nmodel p f\ncomponent LifeRef packs/x/Life.json\n\
              add-from Foo Obj_B\nadd-from Bar Obj_B\nremove Gone\ntree t trees/x.json AI/a b.ainb",
        )
        .unwrap();
        assert_eq!((s.name.as_str(), s.from.as_str()), ("Obj_M1a2b3c4d_X", "Obj_A"));
        assert_eq!(s.lines.len(), 5);
        assert_eq!(s.lines[4].arg2, "AI/a b.ainb", "a tree's member is the rest of its line");
        assert_eq!(s.donors(), ["Obj_B"]);
        assert!(Spec::parse(b"longshot content pack 2\nname a\nfrom b").is_none());
        assert!(Spec::parse(b"longshot content pack 1\nname a").is_none(), "no from");
        let long = format!("longshot content pack 1\nname {}\nfrom b", "n".repeat(64));
        assert!(Spec::parse(long.as_bytes()).is_none());
        assert!(Spec::parse(b"longshot content pack 1\nname a\nfrom b\ncomponent OnlyRef").is_none(), "a part missing");
        assert_eq!(names(b"longshot content pack 1\nname a\nfrom b\n"), Some(("a".into(), "b".into())));
    }

    #[test]
    fn reads_a_skin() {
        let s =
            skin(b"x\nskin-model M1a2b3c4d_X\nskin Tex_A bc7 skins/X/0.png\nskin Tex_B auto skins/X/1.png").unwrap();
        assert_eq!(s.project, "M1a2b3c4d_X");
        assert_eq!(s.textures.len(), 2);
        assert_eq!(s.textures[0].format, SkinFormat::Bc7);
        assert_eq!(s.textures[1].file, "skins/X/1.png");
        assert_eq!(skin(b"nothing").unwrap(), Skin::default());
        assert_eq!(skin(b"skin Tex_A bc7 a.png"), Err(PackError::BadSkin), "no project");
        assert_eq!(skin(b"skin-model p\nskin Tex_A"), Err(PackError::BadSkin));
    }

    #[test]
    fn words_in_node_names() {
        assert_eq!(word_of("LiftableRef"), "Liftable");
        assert_eq!(word_of("CppExecutorParam"), "CppExecutor");
        assert_eq!(word_of("Ref"), "Ref");
        assert!(word_in("QueryLiftableIsBindState", "Liftable"));
        assert!(!word_in("QueryUnliftableState", "liftable"));
        assert!(!word_in("LiftableX", "Lift"), "a word goes on in lower case");
        assert!(!word_in("AS", "AS"), "too short");
    }

    #[test]
    fn names_of_copies() {
        assert_eq!(renamed(LIFE_A, "Obj_N").unwrap(), "Component/Life/Obj_N.game__component__Life.bgyml");
        assert_eq!(renamed("NoType", "x"), None);
        assert_eq!(work_member("Work/A/B.x.gyml").unwrap(), "A/B.x.bgyml");
        assert_eq!(member_work("A/B.x.bgyml").unwrap(), "Work/A/B.x.gyml");
        assert_eq!(work_member("Work/x.byml"), None);
        assert_eq!(index_of(" +2"), Some(2));
        assert_eq!(index_of("2x"), None);
    }

    #[test]
    fn makes_a_pack_with_changed_components() {
        let base = base_pack();
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life packs/N/Life.json\n\
                     remove ModelInfo\n";
        let mut files = HashMap::new();
        files.insert(
            "packs/N/Life.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 12},
                {"op": "set", "path": "Params/MaxLife", "value": {"$mul": 2}}]}"#
                .to_vec(),
        );
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let param = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        assert_eq!(param.get("$parent").and_then(Node::text), Some("Work/Actor/Obj_A.engine__actor__ActorParam.gyml"));
        let comps = param.get("Components").unwrap();
        assert_eq!(
            comps.get("LifeRef").and_then(Node::text),
            Some("?Component/Life/Obj_N.game__component__Life.bgyml"),
            "the reference found with Ref after it"
        );
        assert_eq!(comps.get("ModelInfoRef").and_then(Node::text), Some(""), "a parent's component taken away");
        let life = read_member(&made, "Component/Life/Obj_N.game__component__Life.bgyml");
        assert_eq!(life.get("Life"), Some(&Node::Int(12)));
        assert_eq!(life.get("Params").and_then(Node::text), Some("Work/Component/LifeParam/Obj_N.game__life__P.gyml"));
        let sub = read_member(&made, "Component/LifeParam/Obj_N.game__life__P.bgyml");
        assert_eq!(sub.get("MaxLife"), Some(&Node::Int(10)), "a relative change through the reference");
        assert_eq!(read_member(&made, LIFE_A).get("Life"), Some(&Node::Int(10)), "the copied actor's own is kept");
    }

    #[test]
    fn patches_a_loose_component_into_the_new_actor_pack() {
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let base = sarc::build(&[(PARAM_A, &param)]).unwrap();
        let mut files = HashMap::new();
        files.insert(format!("romfs:{LIFE_A}"), file(dict(&[("Life", Node::Int(3))])));
        files.insert(
            "p.json".into(),
            br#"{"target":"component","ops":[{"op":"set","path":"Life","value":7}]}"#.to_vec(),
        );
        let made =
            make(&base, b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life p.json", &mut reader(files))
                .unwrap();
        assert_eq!(component(&made, "Obj_N", "Life").unwrap().0.root.unwrap().get("Life"), Some(&Node::Int(7)));
    }

    #[test]
    fn an_add_at_a_lists_start_or_end_makes_the_list_neither_the_file_nor_a_parent_has() {
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let base = sarc::build(&[(PARAM_A, &param)]).unwrap();
        let mut files = HashMap::new();
        files.insert(format!("romfs:{LIFE_A}"), file(dict(&[("Life", Node::Int(3))])));
        files.insert(
            "p.json".into(),
            br#"{"target":"component","ops":[{"op":"add","path":"List/-","value":2},
                {"op":"add","path":"List/0","value":1}]}"#
                .to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life p.json";
        let made = make(&base, spec, &mut reader(files.clone())).unwrap();
        let root = component(&made, "Obj_N", "Life").unwrap().0.root.unwrap();
        assert_eq!(root.get("List"), Some(&Node::Array(vec![Node::Int(1), Node::Int(2)])));
        // (at another place of a list it has not: no list is made, and the change is refused)
        files.insert(
            "p.json".into(),
            br#"{"target":"component","ops":[{"op":"add","path":"List/1","value":2}]}"#.to_vec(),
        );
        assert!(make(&base, spec, &mut reader(files)).is_err());
    }

    #[test]
    fn a_component_of_another_actors_is_copied_and_changed() {
        // (the donor's: a file with a parent that names the file a change goes through, as the game's are)
        let hold = "Component/Hold/Obj_B.game__component__Hold.bgyml";
        let parent = "Component/Hold/Default.game__component__Hold.bgyml";
        let table = "Component/Table/Hold.engine__component__Table.bgyml";
        let donor = sarc::build(&[
            (
                "Actor/Obj_B.engine__actor__ActorParam.bgyml",
                &file(dict(&[("Components", dict(&[("HoldRef", Node::string(&format!("?{hold}")))]))])),
            ),
            (
                hold,
                &file(dict(&[("$parent", Node::string(&member_work(parent).unwrap())), ("Bone", Node::string("R"))])),
            ),
            (parent, &file(dict(&[("TableRef", Node::string(&member_work(table).unwrap()))]))),
            (
                table,
                &file(dict(&[(
                    "List",
                    Node::Array(vec![dict(&[("Key", Node::string("k")), ("Init", Node::string(""))])]),
                )])),
            ),
        ])
        .unwrap();
        // (the copied actor has a table of its own name's, which is not to be taken for the donor's)
        let base = sarc::put(
            &base_pack(),
            &[Put {
                name: "Component/Table/Obj_N.engine__component__Table.bgyml",
                data: &file(dict(&[("Own", Node::Int(1))])),
                only_replace: false,
            }],
            PACK_MAX,
        )
        .unwrap()
        .archive
        .unwrap();
        let mut files = HashMap::new();
        files.insert("pack:Obj_B".to_owned(), donor);
        files.insert(
            "p.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "TableRef/List/0/Init", "value": "Obj_Lamp"}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent-from Hold Obj_B p.json\n";
        assert_eq!(donors(spec), ["Obj_B"]);
        let made = make(&base, spec, &mut reader(files.clone())).unwrap();
        let comps = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        let copy = "Component/Hold/Obj_N_Hold.game__component__Hold.bgyml";
        assert_eq!(
            comps.get("Components").and_then(|c| c.get("HoldRef")).and_then(Node::text),
            Some(&*format!("?{copy}"))
        );
        assert_eq!(
            read_member(&made, copy).get("TableRef").and_then(Node::text),
            Some("Work/Component/Table/Obj_N_Hold.engine__component__Table.gyml")
        );
        let init = |m: &str| {
            let list = read_member(&made, m);
            list.get("List").and_then(Node::as_array).unwrap()[0].get("Init").and_then(Node::text).map(str::to_owned)
        };
        assert_eq!(init("Component/Table/Obj_N_Hold.engine__component__Table.bgyml").as_deref(), Some("Obj_Lamp"));
        assert_eq!(init(table).as_deref(), Some(""), "the donor's own file as it is");
        assert_eq!(
            read_member(&made, "Component/Table/Obj_N.engine__component__Table.bgyml").get("Own"),
            Some(&Node::Int(1))
        );
        let nothing = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent-from Nope Obj_B p.json\n";
        assert!(matches!(make(&base, nothing, &mut reader(files)).unwrap_err(), PackError::NoDonorComponent { .. }));
    }

    /// The donor Obj_B's pack of the two tests below: a Hold component whose `Params` is the file the copied actor's
    /// Life names too (`SUB_A`), so a change through it and one through Life's meet at the same source file.
    fn hold_donor() -> Vec<u8> {
        let hold = "Component/Hold/Obj_B.game__component__Hold.bgyml";
        sarc::build(&[
            (
                "Actor/Obj_B.engine__actor__ActorParam.bgyml",
                &file(dict(&[("Components", dict(&[("HoldRef", Node::string(&format!("?{hold}")))]))])),
            ),
            (
                hold,
                &file(dict(&[
                    ("Bone", Node::string("R")),
                    ("Params", Node::string("Work/Component/LifeParam/Obj_A.game__life__P.gyml")),
                ])),
            ),
            (SUB_A, &file(dict(&[("MaxLife", Node::Int(5))]))),
        ])
        .unwrap()
    }

    #[test]
    fn a_component_from_changes_its_own_copy_of_a_file_an_ordinary_change_copied() {
        let mut files = HashMap::new();
        files.insert("pack:Obj_B".to_owned(), hold_donor());
        files.insert(
            "life.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 7}]}"#.to_vec(),
        );
        files.insert(
            "hold.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 9}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1
name Obj_N
from Obj_A
component Life life.json
component-from Hold Obj_B hold.json
";
        let made = make(&base_pack(), spec, &mut reader(files)).unwrap();
        let comps = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        let comp = |r: &str| {
            let path =
                comps.get("Components").and_then(|c| c.get(r)).and_then(Node::text).unwrap().trim_start_matches('?');
            read_member(&made, path)
        };
        let max_life = |component: &Node| {
            let file = work_member(component.get("Params").and_then(Node::text).unwrap()).unwrap();
            (file.clone(), read_member(&made, &file).get("MaxLife").cloned())
        };
        let (life_file, life) = max_life(&comp("LifeRef"));
        let (hold_file, hold) = max_life(&comp("HoldRef"));
        assert_eq!(life, Some(Node::Int(7)), "the ordinary change's copy keeps its value");
        assert_eq!(hold, Some(Node::Int(9)), "the donor's change is made in a copy of its own");
        assert_ne!(life_file, hold_file, "two copies, not one both components name");
        assert_eq!(read_member(&made, SUB_A).get("MaxLife"), Some(&Node::Int(5)), "the source as it is");
    }

    #[test]
    fn a_component_froms_member_never_takes_the_name_of_one_the_pack_has() {
        // (the pack already has a member by the name the changed component would take)
        let taken = "Component/Hold/Obj_N_Hold.game__component__Hold.bgyml";
        let base = base_pack_with(&[(taken, &file(dict(&[("Mine", Node::Int(1))])))]);
        let mut files = HashMap::new();
        files.insert("pack:Obj_B".to_owned(), hold_donor());
        files.insert(
            "hold.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Bone", "value": "L"}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1
name Obj_N
from Obj_A
component-from Hold Obj_B hold.json
";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        assert_eq!(read_member(&made, taken).get("Mine"), Some(&Node::Int(1)), "the pack's own member is as it was");
        let comps = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        let at = comps
            .get("Components")
            .and_then(|c| c.get("HoldRef"))
            .and_then(Node::text)
            .unwrap()
            .trim_start_matches('?');
        assert_ne!(at, taken, "the changed component has a member of its own");
        assert_eq!(read_member(&made, at).get("Bone"), Some(&Node::string("L")));
    }

    /// A `component-from`'s own member is chosen after every line is planned: a later add whose donor has a file by the
    /// name the changed component would take copies that file, and the changed component takes another name; each
    /// reference reads its own data.
    #[test]
    fn a_component_froms_member_is_never_a_later_adds_donor_file() {
        let clash = "Component/Hold/Obj_N_Hold.game__component__Hold.bgyml";
        let param = file(dict(&[("Components", dict(&[("GripRef", Node::string(&format!("?{clash}")))]))]));
        let grip_donor = sarc::build(&[
            ("Actor/Obj_C.engine__actor__ActorParam.bgyml", &param),
            (clash, &file(dict(&[("Grip", Node::Int(3))]))),
        ])
        .unwrap();
        let mut files = HashMap::new();
        files.insert("pack:Obj_B".to_owned(), hold_donor());
        files.insert("pack:Obj_C".to_owned(), grip_donor);
        files.insert(
            "hold.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Bone", "value": "L"}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1
name Obj_N
from Obj_A
component-from Hold Obj_B hold.json
add-from Grip Obj_C
";
        let made = make(&base_pack(), spec, &mut reader(files)).unwrap();
        let comps = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        let at = |r: &str| {
            let t = comps.get("Components").and_then(|c| c.get(r)).and_then(Node::text).unwrap();
            t.trim_start_matches('?').to_owned()
        };
        let (hold, grip) = (at("HoldRef"), at("GripRef"));
        assert_eq!(grip, clash, "the add's donor file keeps its name");
        assert_ne!(hold, grip, "the changed component has a member of its own");
        assert_eq!(read_member(&made, &grip).get("Grip"), Some(&Node::Int(3)), "the donor's data");
        assert_eq!(read_member(&made, &hold).get("Bone"), Some(&Node::string("L")), "the changed component's");
    }

    #[test]
    fn refuses_what_the_pack_lacks() {
        let base = base_pack();
        let mut none = reader(HashMap::new());
        let e = make(&base, b"longshot content pack 1\nname N\nfrom Obj_A\ncomponent Nothing p.json", &mut none);
        assert_eq!(e.unwrap_err().to_string(), "Obj_A has no component Nothing (in its parameters or its parents')");
        let e = make(&base, b"longshot content pack 1\nname N\nfrom Obj_A\ncomponent Life p.json", &mut none);
        assert_eq!(e.unwrap_err().to_string(), "the changes of LifeRef: cannot be read");
        let e = make(&base, b"longshot content pack 1\nname N\nfrom Obj_A\nadd-file X Missing.bgyml", &mut none);
        assert!(matches!(e, Err(PackError::NoAddFile { .. })), "{e:?}");
        let e = make(&base, b"longshot content pack 1\nname N\nfrom Obj_Z\n", &mut none);
        assert!(matches!(e, Err(PackError::NoActorParam { .. })), "{e:?}");
        assert_eq!(make(&base, b"nope", &mut none), Err(PackError::NotSpec));
    }

    #[test]
    fn changes_a_game_actor_in_place() {
        let base = base_pack();
        let spec = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\n\
                     add-file Extra Component/Life/Obj_A.game__component__Life.bgyml";
        let made = make(&base, spec, &mut reader(HashMap::new())).unwrap();
        let param = read_member(&made, PARAM_A);
        assert!(param.get("$parent").is_some(), "its own ActorParam kept");
        let comps = param.get("Components").unwrap();
        assert_eq!(comps.get("Extra").and_then(Node::text), Some(&*format!("?{LIFE_A}")));
        assert!(comps.get("LifeRef").is_some());
    }

    /// A game actor whose component file already has the actor's name (a song's ModelInfo,
    /// `Component/ModelInfo/Item_Melody_SariaSong...`), changed in place and nothing else: the copy is that file, its
    /// reference stays the same, and the ActorParam is written back as it was. `changeActor({ model: modelOf(...) })`
    /// on `Item_Melody_SariaSong` was refused so (`pack.not_put`, the ActorParam named).
    #[test]
    fn changes_a_game_actors_own_file_with_its_actor_param_as_it_was() {
        const MI_A: &str = "Component/ModelInfo/Obj_A.game__component__ModelInfo.bgyml";
        let param = file(dict(&[("Components", dict(&[("ModelInfoRef", Node::string(&format!("?{MI_A}")))]))]));
        let model = file(dict(&[("ModelProjectName", Node::string("Obj_Rupee"))]));
        let base = sarc::build(&[(PARAM_A, &param), (MI_A, &model)]).unwrap();
        let mut files = HashMap::new();
        files.insert(
            "mi.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "ModelProjectName", "value": "Ocarina"}]}"#
                .to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent ModelInfoRef mi.json\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        assert_eq!(read_member(&made, MI_A).get("ModelProjectName").and_then(Node::text), Some("Ocarina"));
        let comps = read_member(&made, PARAM_A);
        let comps = comps.get("Components").unwrap();
        assert_eq!(comps.get("ModelInfoRef").and_then(Node::text), Some(format!("?{MI_A}").as_str()));
    }

    #[test]
    fn reads_a_component_as_the_actor_sees_it() {
        let base = base_pack();
        let (doc, m) = component(&base, "Obj_A", "Life").unwrap();
        assert_eq!(m, LIFE_A);
        let root = doc.root.unwrap();
        assert_eq!(root.get("Params").and_then(|p| p.get("MaxLife")), Some(&Node::Int(5)), "its file put in");
        let (model, _) = component(&base, "Obj_A", "ModelInfoRef").unwrap();
        assert!(model.root.unwrap().get("Name").is_some(), "through the actor's parent");
        assert!(matches!(component(&base, "Obj_A", "Nope"), Err(PackError::NoSuchComponent { .. })));
    }

    #[test]
    fn finds_clashes_between_two_changes() {
        let a = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent LifeRef a.json\nremove Gone\n";
        let b = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent Life b.json\nadd-file Gone x.bgyml\n";
        let mut fa = HashMap::new();
        let a_ops = br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 1}]}"#;
        fa.insert("a.json".to_owned(), a_ops.to_vec());
        let mut fb = HashMap::new();
        fb.insert(
            "b.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 2},
                {"op": "set", "path": "Other", "value": 2}]}"#
                .to_vec(),
        );
        let found = clashes(a, &mut reader(fa), b, &mut reader(fb));
        assert_eq!(found, ["Life/Life", "Gone"]);
    }

    #[test]
    fn a_pack_without_trees_names_nothing() {
        let base = base_pack();
        assert_eq!(tree_uses(&base, "LifeRef"), None);
        assert!(tree_bones(&base).is_empty());
    }

    /// The modder's report (nightly-1227): an AttentionSender whose ClientList names three different
    /// Attention/ClientParam files, each changed through its own path. Each must get its own copy.
    #[test]
    fn paths_through_several_files_of_one_type_make_a_copy_each() {
        const SENDER: &str = "Component/AttentionSender/Npc_Donor.game__component__AttentionSender.bgyml";
        let client = |n: &str| format!("Attention/ClientParam/{n}.game__attention__ClientParam.bgyml");
        let work = |n: &str| format!("Work/Attention/ClientParam/{n}.game__attention__ClientParam.gyml");
        let fan = |r: i32| dict(&[("CheckTypeAreaFan", dict(&[("AttentionFanRadius", Node::Int(r))]))]);
        let other = |k: &str| dict(&[(k, dict(&[("X", Node::Int(1))]))]);
        let param = file(dict(&[("Components", dict(&[("AttentionSenderRef", Node::string(&format!("?{SENDER}")))]))]));
        let sender = file(dict(&[(
            "ClientList",
            Node::Array(vec![Node::string(&work("Talk")), Node::string(&work("Look")), Node::string(&work("Lock"))]),
        )]));
        let talk = file(dict(&[
            ("ActionType", Node::string("Talk")),
            ("AttentionType", Node::string("A")),
            ("CheckList", Node::Array(vec![fan(1), other("CheckTypeLos"), fan(1)])),
        ]));
        let look = file(dict(&[
            ("ActionType", Node::string("Look")),
            ("AttentionType", Node::string("B")),
            ("CheckList", Node::Array(vec![fan(2)])),
        ]));
        let lock = file(dict(&[
            ("ActionType", Node::string("Lock")),
            ("AttentionType", Node::string("C")),
            ("CheckList", Node::Array(vec![other("CheckTypeDist"), other("CheckTypeAngle"), fan(3)])),
        ]));
        let (ct, cl, ck) = (client("Talk"), client("Look"), client("Lock"));
        let base = sarc::build(&[
            ("Actor/Npc_A.engine__actor__ActorParam.bgyml", &param),
            (SENDER, &sender),
            (ct.as_str(), &talk),
            (cl.as_str(), &look),
            (ck.as_str(), &lock),
        ])
        .unwrap();
        let mut files = HashMap::new();
        files.insert(
            "p.json".to_owned(),
            br#"{"target": "component", "ops": [
                {"op": "set", "path": "ClientList/0/CheckList/2/CheckTypeAreaFan/AttentionFanRadius", "value": 20},
                {"op": "set", "path": "ClientList/1/CheckList/0/CheckTypeAreaFan/AttentionFanRadius", "value": 20},
                {"op": "set", "path": "ClientList/2/CheckList/2/CheckTypeAreaFan/AttentionFanRadius", "value": 20}]}"#
                .to_vec(),
        );
        let spec = b"longshot content pack 1\nname Npc_A\nfrom Npc_A\ncomponent AttentionSender p.json\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let sent = read_member(&made, "Component/AttentionSender/Npc_A.game__component__AttentionSender.bgyml");
        let Some(Node::Array(list)) = sent.get("ClientList") else { panic!("no ClientList") };
        let names: Vec<&str> = list.iter().filter_map(Node::text).collect();
        assert_eq!(names.len(), 3);
        assert!(names[0] != names[1] && names[1] != names[2] && names[0] != names[2], "one copy each: {names:?}");
        for (name, (action, fan_at)) in names.iter().zip([("Talk", 2), ("Look", 0), ("Lock", 2)]) {
            let copy = read_member(&made, &work_member(name).unwrap());
            assert_eq!(copy.get("ActionType").and_then(Node::text), Some(action), "{name} is {action}'s copy");
            let Some(Node::Array(checks)) = copy.get("CheckList") else { panic!("{name} has no CheckList") };
            let r = checks[fan_at].get("CheckTypeAreaFan").and_then(|f| f.get("AttentionFanRadius"));
            assert_eq!(r, Some(&Node::Int(20)), "{name}'s own fan changed");
        }
    }

    /// A prop's box patch (`crate::plan::prop`), on a made-up pack laid out as the game's fixed objects are: through
    /// the physics component's controller set to both its shapes, each a copy of its own, the floats left floats.
    #[test]
    fn a_props_box_goes_through_the_controller_set_to_both_shapes() {
        const PHYSICS: &str = "Component/Physics/Obj_P.engine__component__PhysicsParam.bgyml";
        const SET: &str = "Phive/ControllerSetParam/Obj_P.phive__ControllerSetParam.bgyml";
        let shape = |n: &str| format!("Phive/ShapeParam/Obj_P__{n}.phive__ShapeParam.bgyml");
        let work = |n: &str| format!("Work/Phive/ShapeParam/Obj_P__{n}.phive__ShapeParam.gyml");
        let v3 = |x: f32, y: f32, z: f32| dict(&[("X", Node::Float(x)), ("Y", Node::Float(y)), ("Z", Node::Float(z))]);
        let box_file = |presets: &[&str]| {
            file(dict(&[
                (
                    "AutoCalc",
                    dict(&[
                        ("Center", v3(0.0, 1.4, 0.0)),
                        ("Max", v3(1.4, 2.8, 0.7)),
                        ("Min", v3(-1.4, 0.0, -0.7)),
                        ("Tensor", v3(0.8, 0.8, 1.3)),
                        ("Volume", Node::Float(10.976)),
                    ]),
                ),
                (
                    "Box",
                    Node::Array(vec![dict(&[
                        ("Center", v3(0.0, 1.4, 0.0)),
                        ("HalfExtents", v3(1.4, 1.4, 0.7)),
                        ("MaterialPresets", Node::Array(presets.iter().map(|p| Node::string(p)).collect())),
                    ])]),
                ),
            ]))
        };
        let param = file(dict(&[("Components", dict(&[("PhysicsRef", Node::string(&format!("?{PHYSICS}")))]))]));
        let physics = file(dict(&[(
            "ControllerSetPath",
            Node::string("Work/Phive/ControllerSetParam/Obj_P.phive__ControllerSetParam.gyml"),
        )]));
        let entry = |n: &str| dict(&[("FilePath", Node::string(&work(n))), ("Name", Node::string(n))]);
        let set = file(dict(&[("ShapeNamePathAry", Node::Array(vec![entry("NavMeshCut"), entry("Physical")]))]));
        let (cut, physical) = (box_file(&["Material_Wood", "IgnoredByNavMesh"]), box_file(&["Material_Wood"]));
        let (cut_name, physical_name) = (shape("NavMeshCut"), shape("Physical"));
        let base = sarc::build(&[
            ("Actor/Obj_P.engine__actor__ActorParam.bgyml", &param),
            (PHYSICS, &physics),
            (SET, &set),
            (cut_name.as_str(), &cut),
            (physical_name.as_str(), &physical),
        ])
        .unwrap();
        // (a 2 m by 0.8 m by 1 m mesh standing on its origin)
        let mut mesh = b"LSMESH1\0".to_vec();
        mesh.extend_from_slice(&3u32.to_le_bytes());
        mesh.extend_from_slice(&3u32.to_le_bytes());
        for p in [[-1.0f32, 0.0, -0.5], [1.0, 0.8, 0.5], [0.0, 0.4, 0.0]] {
            for v in p.iter().chain([0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0].iter()) {
                mesh.extend_from_slice(&v.to_le_bytes());
            }
        }
        for i in 0..3u32 {
            mesh.extend_from_slice(&i.to_le_bytes());
        }
        let mut files = HashMap::new();
        files.insert("box".to_owned(), crate::plan::prop::box_patch("Stone", &mesh).unwrap());
        let spec = b"longshot content pack 1\nname Obj_M1a2b3c4d_P\nfrom Obj_P\ncomponent PhysicsRef box\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let physics = read_member(&made, "Component/Physics/Obj_M1a2b3c4d_P.engine__component__PhysicsParam.bgyml");
        let set =
            read_member(&made, &work_member(physics.get("ControllerSetPath").and_then(Node::text).unwrap()).unwrap());
        let Some(Node::Array(shapes)) = set.get("ShapeNamePathAry") else { panic!("no shapes") };
        let copies: Vec<Node> = shapes
            .iter()
            .map(|s| read_member(&made, &work_member(s.get("FilePath").and_then(Node::text).unwrap()).unwrap()))
            .collect();
        for (copy, presets) in copies.iter().zip([2, 1]) {
            let Some(Node::Array(boxes)) = copy.get("Box") else { panic!("no box") };
            let half = boxes[0].get("HalfExtents").unwrap();
            assert_eq!(half.get("X"), Some(&Node::Float(1.0)));
            assert_eq!(half.get("Y"), Some(&Node::Float(0.4)));
            assert_eq!(boxes[0].get("Center").and_then(|c| c.get("Y")), Some(&Node::Float(0.4)));
            let Some(Node::Array(p)) = boxes[0].get("MaterialPresets") else { panic!("no presets") };
            assert_eq!(p.len(), presets);
            assert_eq!(p[0].text(), Some("Material_Stone"));
            let auto = copy.get("AutoCalc").unwrap();
            assert_eq!(auto.get("Max").and_then(|m| m.get("Y")), Some(&Node::Float(0.8)));
            assert!(matches!(auto.get("Volume"), Some(Node::Float(v)) if (v - 1.6).abs() < 1e-5));
        }
        // (the game's own shapes left as they were)
        let own = read_member(&made, &physical_name);
        let Some(Node::Array(boxes)) = own.get("Box") else { panic!("no box") };
        assert_eq!(boxes[0].get("HalfExtents").and_then(|h| h.get("X")), Some(&Node::Float(1.4)));
    }

    /// A changed game actor (`changeActor`) that has a file of its own name where a copy would go, which other files
    /// may still name: the copy takes another name and the actor's own file is left as it was.
    #[test]
    fn a_copy_never_takes_the_place_of_the_actors_own_file() {
        const OWN: &str = "Component/LifeParam/Obj_A.game__life__P.bgyml";
        const SHARED: &str = "Component/LifeParam/Shared.game__life__P.bgyml";
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let life = file(dict(&[
            ("Mine", Node::string("Work/Component/LifeParam/Obj_A.game__life__P.gyml")),
            ("Params", Node::string("Work/Component/LifeParam/Shared.game__life__P.gyml")),
        ]));
        let own = file(dict(&[("MaxLife", Node::Int(5))]));
        let shared = file(dict(&[("MaxLife", Node::Int(7))]));
        let base = sarc::build(&[(PARAM_A, &param), (LIFE_A, &life), (OWN, &own), (SHARED, &shared)]).unwrap();
        let mut files = HashMap::new();
        files.insert(
            "p.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 9}]}"#.to_vec(),
        );
        // (an add too: the ActorParam changed, as a written game file is, never put back the same)
        let spec = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent Life p.json\nadd-file Extra Component/LifeParam/Obj_A.game__life__P.bgyml\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let life = read_member(&made, LIFE_A);
        assert_eq!(life.get("Mine").and_then(Node::text), Some("Work/Component/LifeParam/Obj_A.game__life__P.gyml"));
        assert_eq!(
            life.get("Params").and_then(Node::text),
            Some("Work/Component/LifeParam/Obj_A_Shared.game__life__P.gyml"),
            "the copy is named for its source too"
        );
        assert_eq!(read_member(&made, OWN).get("MaxLife"), Some(&Node::Int(5)), "the actor's own file kept");
        assert_eq!(read_member(&made, SHARED).get("MaxLife"), Some(&Node::Int(7)), "the source kept");
        let copy = read_member(&made, "Component/LifeParam/Obj_A_Shared.game__life__P.bgyml");
        assert_eq!(copy.get("MaxLife"), Some(&Node::Int(9)));
    }

    /// Two components whose paths go through files of one folder and type, and one file reached by both: each file
    /// one copy, the shared one changed by both.
    #[test]
    fn two_components_through_files_of_one_type() {
        const LIFE_B: &str = "Component/Life/Obj_A.game__component__LifeB.bgyml";
        let work = |n: &str| Node::string(&format!("Work/Component/LifeParam/{n}.game__life__P.gyml"));
        let member = |n: &str| format!("Component/LifeParam/{n}.game__life__P.bgyml");
        let param = file(dict(&[(
            "Components",
            dict(&[
                ("LifeRef", Node::string(&format!("?{LIFE_A}"))),
                ("LifeBRef", Node::string(&format!("?{LIFE_B}"))),
            ]),
        )]));
        let a = file(dict(&[("P", work("X")), ("Both", work("Z"))]));
        let b = file(dict(&[("P", work("Y")), ("Both", work("Z"))]));
        let p = |v: i32| file(dict(&[("MaxLife", Node::Int(v)), ("Other", Node::Int(v))]));
        let (x, y, z) = (member("X"), member("Y"), member("Z"));
        let base = sarc::build(&[
            (PARAM_A, &param),
            (LIFE_A, &a),
            (LIFE_B, &b),
            (x.as_str(), &p(1)),
            (y.as_str(), &p(2)),
            (z.as_str(), &p(3)),
        ])
        .unwrap();
        let mut files = HashMap::new();
        files.insert(
            "a.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "P/MaxLife", "value": 10},
                {"op": "set", "path": "Both/MaxLife", "value": 30}]}"#
                .to_vec(),
        );
        files.insert(
            "b.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "P/MaxLife", "value": 20},
                {"op": "set", "path": "Both/Other", "value": 33}]}"#
                .to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life a.json\ncomponent LifeB b.json\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let named = |comp: &str, key: &str| {
            let n = read_member(&made, comp).get(key).and_then(Node::text).unwrap().to_owned();
            read_member(&made, &work_member(&n).unwrap())
        };
        let (ca, cb) =
            ("Component/Life/Obj_N.game__component__Life.bgyml", "Component/Life/Obj_N.game__component__LifeB.bgyml");
        assert_eq!(named(ca, "P").get("MaxLife"), Some(&Node::Int(10)));
        assert_eq!(named(cb, "P").get("MaxLife"), Some(&Node::Int(20)), "LifeB's own file, not Life's");
        assert_eq!(named(cb, "P").get("Other"), Some(&Node::Int(2)));
        let both = named(ca, "Both");
        assert_eq!((both.get("MaxLife"), both.get("Other")), (Some(&Node::Int(30)), Some(&Node::Int(33))));
        assert_eq!(read_member(&made, ca).get("Both"), read_member(&made, cb).get("Both"), "one copy of one file");
    }

    /// Two components through one file X that names Y: the second reaches Y through X's copy, whose reference the
    /// first change set to Y's copy. Both changes go into Y's one copy.
    #[test]
    fn a_second_change_follows_a_reference_an_earlier_one_set() {
        const LIFE_B: &str = "Component/Life/Obj_A.game__component__LifeB.bgyml";
        let param = file(dict(&[(
            "Components",
            dict(&[
                ("LifeRef", Node::string(&format!("?{LIFE_A}"))),
                ("LifeBRef", Node::string(&format!("?{LIFE_B}"))),
            ]),
        )]));
        let to_x = file(dict(&[("P", Node::string("Work/Component/LifeParam/X.game__life__P.gyml"))]));
        let x = file(dict(&[("Deep", Node::string("Work/Component/Deep/Y.game__deep__D.gyml"))]));
        let y = file(dict(&[("A", Node::Int(0)), ("B", Node::Int(0))]));
        let base = sarc::build(&[
            (PARAM_A, &param),
            (LIFE_A, &to_x),
            (LIFE_B, &to_x),
            ("Component/LifeParam/X.game__life__P.bgyml", &x),
            ("Component/Deep/Y.game__deep__D.bgyml", &y),
        ])
        .unwrap();
        let mut files = HashMap::new();
        files.insert(
            "a.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "P/Deep/A", "value": 1}]}"#.to_vec(),
        );
        files.insert(
            "b.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "P/Deep/B", "value": 2}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life a.json\ncomponent LifeB b.json\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let follow = |m: &str, key: &str| {
            let n = read_member(&made, m).get(key).and_then(Node::text).unwrap().to_owned();
            work_member(&n).unwrap()
        };
        let (xa, xb) = (
            follow("Component/Life/Obj_N.game__component__Life.bgyml", "P"),
            follow("Component/Life/Obj_N.game__component__LifeB.bgyml", "P"),
        );
        assert_eq!(xa, xb, "one copy of X");
        let y = read_member(&made, &follow(&xa, "Deep"));
        assert_eq!((y.get("A"), y.get("B")), (Some(&Node::Int(1)), Some(&Node::Int(2))), "both changes in Y's copy");
    }

    /// One path through X and the Y it names, both of one folder and type: each its own copy, X's naming Y's. And a
    /// copy made by an earlier line never takes the name a later component's file is put under.
    #[test]
    fn a_copy_never_takes_a_name_another_file_is_given() {
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let life = file(dict(&[("P", Node::string("Work/Component/LifeParam/X.game__life__P.gyml"))]));
        let x = file(dict(&[
            ("MaxLife", Node::Int(1)),
            ("Next", Node::string("Work/Component/LifeParam/Y.game__life__P.gyml")),
        ]));
        let y = file(dict(&[("MaxLife", Node::Int(2))]));
        let base = sarc::build(&[
            (PARAM_A, &param),
            (LIFE_A, &life),
            ("Component/LifeParam/X.game__life__P.bgyml", &x),
            ("Component/LifeParam/Y.game__life__P.bgyml", &y),
        ])
        .unwrap();
        let mut files = HashMap::new();
        files.insert(
            "p.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "P/MaxLife", "value": 4},
                {"op": "set", "path": "P/Next/MaxLife", "value": 9}]}"#
                .to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life p.json\n";
        let made = make(&base, spec, &mut reader(files.clone())).unwrap();
        let life = read_member(&made, "Component/Life/Obj_N.game__component__Life.bgyml");
        let xc = work_member(life.get("P").and_then(Node::text).unwrap()).unwrap();
        let x = read_member(&made, &xc);
        let yc = work_member(x.get("Next").and_then(Node::text).unwrap()).unwrap();
        assert_ne!(xc, yc, "X and Y each their own copy");
        assert_eq!(x.get("MaxLife"), Some(&Node::Int(4)));
        assert_eq!(read_member(&made, &yc).get("MaxLife"), Some(&Node::Int(9)));

        // (LifeB's path goes through a file of Life's folder and type, and comes first: its copy is not Life's name)
        const LIFE_B: &str = "Component/Life/Obj_A.game__component__LifeB.bgyml";
        const OTHER: &str = "Component/Life/Other.game__component__Life.bgyml";
        let param = file(dict(&[(
            "Components",
            dict(&[
                ("LifeRef", Node::string(&format!("?{LIFE_A}"))),
                ("LifeBRef", Node::string(&format!("?{LIFE_B}"))),
            ]),
        )]));
        let b = file(dict(&[("Via", Node::string("Work/Component/Life/Other.game__component__Life.gyml"))]));
        let other = file(dict(&[("Life", Node::Int(3))]));
        let a = file(dict(&[("Life", Node::Int(5))]));
        let base = sarc::build(&[(PARAM_A, &param), (LIFE_A, &a), (LIFE_B, &b), (OTHER, &other)]).unwrap();
        files.insert(
            "b.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "Via/Life", "value": 30}]}"#.to_vec(),
        );
        files.insert(
            "a.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "Life", "value": 50}]}"#.to_vec(),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\ncomponent LifeB b.json\ncomponent Life a.json\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let mine = "Component/Life/Obj_N.game__component__Life.bgyml";
        assert_eq!(read_member(&made, mine).get("Life"), Some(&Node::Int(50)), "Life's own file under its name");
        let via = read_member(&made, "Component/Life/Obj_N.game__component__LifeB.bgyml");
        let vc = work_member(via.get("Via").and_then(Node::text).unwrap()).unwrap();
        assert_ne!(vc, mine);
        assert_eq!(read_member(&made, &vc).get("Life"), Some(&Node::Int(30)));
    }

    /// Three adds from three donors. The first brings X. The second's X names Y, but its X is not copied (the first
    /// brought one), so its Y is not either. The third names Y itself: its own Y is the one copied.
    #[test]
    fn an_add_goes_no_further_than_a_file_an_earlier_add_brought() {
        const X: &str = "Component/Shared/X.game__shared__S.bgyml";
        const Y: &str = "Component/Shared/Y.game__shared__S.bgyml";
        let work = |m: &str| Node::string(&member_work(m).unwrap());
        let donor = |n: u8, refs: Node, extra: &[(&str, Vec<u8>)]| {
            let comp = format!("Component/C{n}/Obj_D{n}.game__component__C{n}.bgyml");
            let param =
                file(dict(&[("Components", dict(&[(&format!("C{n}Ref"), Node::string(&format!("?{comp}")))]))]));
            let actor = format!("Actor/Obj_D{n}.engine__actor__ActorParam.bgyml");
            let comp_file = file(refs);
            let mut members: Vec<(&str, &[u8])> = vec![(actor.as_str(), &param), (comp.as_str(), &comp_file)];
            members.extend(extra.iter().map(|(m, d)| (*m, d.as_slice())));
            sarc::build(&members).unwrap()
        };
        let mut files = HashMap::new();
        files.insert(
            "pack:Obj_D1".to_owned(),
            donor(1, dict(&[("X", work(X))]), &[(X, file(dict(&[("V", Node::Int(1))])))]),
        );
        files.insert(
            "pack:Obj_D2".to_owned(),
            donor(
                2,
                dict(&[("X", work(X))]),
                &[(X, file(dict(&[("Next", work(Y))]))), (Y, file(dict(&[("V", Node::Int(2))])))],
            ),
        );
        files.insert(
            "pack:Obj_D3".to_owned(),
            donor(3, dict(&[("Y", work(Y))]), &[(Y, file(dict(&[("V", Node::Int(3))])))]),
        );
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\nadd-from C1 Obj_D1\nadd-from C2 Obj_D2\nadd-from C3 Obj_D3\n";
        let made = make(&base_pack(), spec, &mut reader(files)).unwrap();
        assert_eq!(read_member(&made, X).get("V"), Some(&Node::Int(1)), "the first add's X");
        assert_eq!(read_member(&made, Y).get("V"), Some(&Node::Int(3)), "the third add's own Y");
    }

    thread_local! {
        /// The donor files the adds planned on this thread have copied out of their donors (`plan_add`).
        pub(super) static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// `make` of a new actor (Obj_N, from Obj_A) with one add (`ManyRef` from Obj_D) whose donor component names `n`
    /// files: its result, and how many donor files it copied.
    fn make_add_of(n: usize) -> (Result<Vec<u8>, PackError>, usize) {
        make_add_then(n, "", &[])
    }

    /// As [`make_add_of`], with the spec's `later` lines after the add and the `patches` they read.
    fn make_add_then(n: usize, later: &str, patches: &[(&str, &str)]) -> (Result<Vec<u8>, PackError>, usize) {
        const COMP: &str = "Component/Many/Obj_D.game__component__Many.bgyml";
        let names: Vec<String> = (0..n).map(|i| format!("Component/Many/F{i}.game__many__M.bgyml")).collect();
        let list = Node::Array(names.iter().map(|m| Node::string(&member_work(m).unwrap())).collect());
        let param = file(dict(&[("Components", dict(&[("ManyRef", Node::string(&format!("?{COMP}")))]))]));
        let comp = file(dict(&[("Files", list)]));
        let mut members: Vec<(&str, &[u8])> =
            vec![("Actor/Obj_D.engine__actor__ActorParam.bgyml", &param), (COMP, &comp)];
        members.extend(names.iter().map(|m| (m.as_str(), &b"x"[..])));
        let mut files = HashMap::new();
        files.insert("pack:Obj_D".to_owned(), sarc::build(&members).unwrap());
        files.extend(patches.iter().map(|(f, p)| ((*f).to_owned(), p.as_bytes().to_vec())));
        let spec = format!("longshot content pack 1\nname Obj_N\nfrom Obj_A\nadd-from Many Obj_D\n{later}");
        COPIED.with(|c| c.set(0));
        let made = make(&base_pack(), spec.as_bytes(), &mut reader(files));
        (made, COPIED.with(std::cell::Cell::get))
    }

    /// An add whose donor pack loses a file between the add's planning and its copy (a mod's layer serving another
    /// pack at the second read): refused as the file not in the donor, never made with the component naming a file
    /// the pack lacks.
    #[test]
    fn an_add_whose_donor_loses_a_planned_file_before_its_copy_is_refused() {
        const COMP: &str = "Component/Many/Obj_D.game__component__Many.bgyml";
        let names: Vec<String> = (0..2).map(|i| format!("Component/Many/F{i}.game__many__M.bgyml")).collect();
        let list = Node::Array(names.iter().map(|m| Node::string(&member_work(m).unwrap())).collect());
        let param = file(dict(&[("Components", dict(&[("ManyRef", Node::string(&format!("?{COMP}")))]))]));
        let comp = file(dict(&[("Files", list)]));
        let whole = sarc::build(&[
            ("Actor/Obj_D.engine__actor__ActorParam.bgyml", &param),
            (COMP, &comp),
            (&names[0], b"x"),
            (&names[1], b"y"),
        ])
        .unwrap();
        let lost =
            sarc::build(&[("Actor/Obj_D.engine__actor__ActorParam.bgyml", &param), (COMP, &comp), (&names[0], b"x")])
                .unwrap();
        let mut reads = 0;
        let mut read = |rel: &str| {
            (rel == "pack:Obj_D").then(|| {
                reads += 1;
                if reads == 1 { whole.clone() } else { lost.clone() }
            })
        };
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\nadd-from Many Obj_D\n";
        let made = make(&base_pack(), spec, &mut read);
        assert_eq!(made.map(|_| ()), Err(PackError::NotInDonor { member: names[1].clone() }));
    }

    /// A donor pack of Obj_D whose component (ManyRef) lists the files `listed` of `files` (by index), and has `files`.
    fn donor_of(files: &[(&str, &[u8])], listed: &[usize]) -> Vec<u8> {
        const COMP: &str = "Component/Many/Obj_D.game__component__Many.bgyml";
        let list = Node::Array(listed.iter().map(|&i| Node::string(&member_work(files[i].0).unwrap())).collect());
        let param = file(dict(&[("Components", dict(&[("ManyRef", Node::string(&format!("?{COMP}")))]))]));
        let comp = file(dict(&[("Files", list)]));
        let mut members: Vec<(&str, &[u8])> =
            vec![("Actor/Obj_D.engine__actor__ActorParam.bgyml", &param), (COMP, &comp)];
        members.extend_from_slice(files);
        sarc::build(&members).unwrap()
    }

    /// A new actor with an add of ManyRef from Obj_D, its donor served as `first` at the first read and `second` after:
    /// the result, and how many donor files were copied out.
    fn make_with_donor_reads(first: Vec<u8>, second: Vec<u8>) -> (Result<(), PackError>, usize) {
        let mut reads = 0;
        let mut read = |rel: &str| {
            (rel == "pack:Obj_D").then(|| {
                reads += 1;
                if reads == 1 { first.clone() } else { second.clone() }
            })
        };
        let spec = b"longshot content pack 1\nname Obj_N\nfrom Obj_A\nadd-from Many Obj_D\n";
        COPIED.with(|c| c.set(0));
        let made = make(&base_pack(), spec, &mut read).map(|_| ());
        (made, COPIED.with(std::cell::Cell::get))
    }

    const F0: &str = "Component/Many/F0.game__many__M.bgyml";
    const F1: &str = "Component/Many/F1.game__many__M.bgyml";
    const F2: &str = "Component/Many/F2.game__many__M.bgyml";

    /// An add whose donor, replaced between the plan and the copy, has the same files with one of another size: the
    /// bytes counted are not those copied, so it is refused as a donor changed, before any file is copied out.
    #[test]
    fn an_add_whose_donor_file_changes_size_before_its_copy_is_refused() {
        let first = donor_of(&[(F0, b"x"), (F1, b"y")], &[0, 1]);
        let second = donor_of(&[(F0, b"x"), (F1, b"yyyyyyyy")], &[0, 1]);
        let made = make_with_donor_reads(first, second);
        assert!(matches!(made, (Err(PackError::DonorChanged { .. }), 0)), "{made:?}");
    }

    /// An add whose donor, replaced between the plan and the copy, keeps every planned file but its component now
    /// names another (F2 for F1): copying the planned files would leave the component naming a file the pack lacks,
    /// so it is refused as a donor changed, before any file is copied out.
    #[test]
    fn an_add_whose_donor_changes_what_its_component_needs_before_its_copy_is_refused() {
        let first = donor_of(&[(F0, b"x"), (F1, b"y")], &[0, 1]);
        let second = donor_of(&[(F0, b"x"), (F1, b"y"), (F2, b"z")], &[0, 2]);
        let made = make_with_donor_reads(first, second);
        assert!(matches!(made, (Err(PackError::DonorChanged { .. }), 0)), "{made:?}");
        // (the same donor at both reads: made, its two files copied)
        let same = donor_of(&[(F0, b"x"), (F1, b"y")], &[0, 1]);
        assert_eq!(make_with_donor_reads(same.clone(), same), (Ok(()), 3));
    }

    /// A donor pack of `name` whose `<reference>Ref` its ActorParam takes from its `$parent` (`<name>Base`), the
    /// component naming one file.
    fn inherited_donor(name: &str, reference: &str) -> Vec<u8> {
        let comp = format!("Component/{reference}/{name}.game__component__{reference}.bgyml");
        let f = format!("Component/{reference}/{name}F.game__many__M.bgyml");
        let parent_work = format!("Work/Actor/{name}Base.engine__actor__ActorParam.gyml");
        let param = file(dict(&[("$parent", Node::string(&parent_work))]));
        let refs = dict(&[(&*format!("{reference}Ref"), Node::string(&format!("?{comp}")))]);
        let parent = file(dict(&[("Components", refs)]));
        let c = file(dict(&[("Files", Node::Array(vec![Node::string(&member_work(&f).unwrap())]))]));
        let (pm, bm) = (
            format!("Actor/{name}.engine__actor__ActorParam.bgyml"),
            format!("Actor/{name}Base.engine__actor__ActorParam.bgyml"),
        );
        sarc::build(&[(&pm, &param), (&bm, &parent), (&comp, &c), (&f, b"x")]).unwrap()
    }

    /// The member tables read by `make` of a new actor (Obj_N, from Obj_A) with an add of each `(donor, reference)`.
    fn tables_read_with_adds(adds: &[(&str, &str)]) -> usize {
        let mut files = HashMap::new();
        let mut spec = String::from("longshot content pack 1\nname Obj_N\nfrom Obj_A\n");
        for (donor, reference) in adds {
            files.insert(format!("pack:{donor}"), inherited_donor(donor, reference));
            spec += &format!("add-from {reference} {donor}\n");
        }
        sarc::TABLES_READ.with(|c| c.set(0));
        let made = make(&base_pack(), spec.as_bytes(), &mut reader(files));
        assert!(made.is_ok(), "{made:?}");
        sarc::TABLES_READ.with(std::cell::Cell::get)
    }

    /// The member tables read by `make` of a new actor (Obj_N, from Obj_A) of the spec's `lines`, with `files`.
    fn tables_read_by(lines: &str, files: &[(&str, &str)]) -> usize {
        tables_read_in(&base_pack(), lines, files)
    }

    /// [`tables_read_by`] with the base pack `base`.
    fn tables_read_in(base: &[u8], lines: &str, files: &[(&str, &str)]) -> usize {
        let files = files.iter().map(|(f, t)| ((*f).to_owned(), t.as_bytes().to_vec())).collect();
        let spec = format!("longshot content pack 1\nname Obj_N\nfrom Obj_A\n{lines}");
        sarc::TABLES_READ.with(|c| c.set(0));
        let made = make(base, spec.as_bytes(), &mut reader(files));
        assert!(made.is_ok(), "{made:?}");
        sarc::TABLES_READ.with(std::cell::Cell::get)
    }

    /// `make` reads the base pack's member table once, whatever its lines: the ActorParam, a component changed
    /// through a file of its own (the component, the file and the copies' names), a removal (the trees it is checked
    /// against), a behaviour tree's copy (the tree it is of) and the writing of the pack all look the base up in that
    /// one read.
    #[test]
    fn make_reads_the_base_packs_table_once() {
        let life = r#"{"target": "component", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 9}]}"#;
        let tree = r#"{"tree": 1, "name": "New", "from": "AI/x.ainb",
            "patch": [{"op": "param", "node": "Seq", "name": "Count", "value": 5}]}"#;
        let with_tree = base_pack_with(&[("AI/x.ainb", &crate::ainb::tests::sample())]);
        assert_eq!(
            (
                tables_read_by("", &[]),
                tables_read_by("component LifeRef life.json\n", &[("life.json", life)]),
                tables_read_by("remove LifeRef\n", &[]),
                tables_read_in(&with_tree, "tree t t.json AI/New.ainb\n", &[("t.json", tree)]),
            ),
            (1, 1, 1, 1)
        );
    }

    /// A file with no `$parent` has no chain, and no table of its pack is read for one.
    #[test]
    fn a_file_with_no_parent_reads_no_table_for_its_chain() {
        let pack = base_pack();
        let doc = member(&pack, LIFE_A).unwrap();
        sarc::TABLES_READ.with(|c| c.set(0));
        assert!(chain_of(&pack, &doc).is_empty());
        assert_eq!(sarc::TABLES_READ.with(std::cell::Cell::get), 0);
    }

    /// An add whose component its donor's ActorParam takes from its parent: each of the two reads of the donor reads
    /// its member table once (its reference followed through the parent, its files walked and copied by one index),
    /// and the base pack's is read once for all the adds, not again for each.
    #[test]
    fn each_read_of_an_adds_donor_reads_its_table_once() {
        let none = tables_read_with_adds(&[]);
        let one = tables_read_with_adds(&[("Obj_D", "Many")]);
        let two = tables_read_with_adds(&[("Obj_D", "Many"), ("Obj_E", "Other")]);
        assert_eq!((one - none, two - none), (2, 4));
    }

    /// An add whose donor component names more files than a pack takes (the component and its 512 files: 513 writes,
    /// 514 with the new ActorParam): refused as too many files before any is copied out of the donor.
    #[test]
    fn an_add_past_the_packs_file_limit_is_refused() {
        assert_eq!(make_add_of(PUTS), (Err(PackError::TooManyFiles), 0));
    }

    /// An add that only the new ActorParam takes past the limit (the component and its 511 files: 512 writes, 513
    /// with the ActorParam): refused before any donor file is copied, as one past it by itself.
    #[test]
    fn an_add_that_the_actor_param_takes_past_the_limit_copies_nothing() {
        assert_eq!(make_add_of(PUTS - 1), (Err(PackError::TooManyFiles), 0));
    }

    /// A model change written after the add (the ModelInfo component's line, as the plan writes it after the adds)
    /// that takes the pack past the limit: the component and its 510 files, the ModelInfo copy and the ActorParam,
    /// 513 writes. Refused before any donor file is copied.
    #[test]
    fn an_add_that_a_later_model_change_takes_past_the_limit_copies_nothing() {
        let mi = r#"{"target": "component", "ops": [{"op": "set", "path": "Name", "value": "n"}]}"#;
        let later = "component ModelInfoRef mi.json\n";
        assert_eq!(make_add_then(PUTS - 2, later, &[("mi.json", mi)]), (Err(PackError::TooManyFiles), 0));
        // (one file fewer: 512 writes, made)
        let (made, copied) = make_add_then(PUTS - 3, later, &[("mi.json", mi)]);
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(copied, PUTS - 2);
    }

    /// A later change that goes through a file (Life's Params: the Life copy and the Params file's copy) that takes the
    /// pack past the limit: the component and its 509 files, two copies and the ActorParam, 513 writes. Refused
    /// before any donor file is copied.
    #[test]
    fn an_add_that_a_later_change_through_a_file_takes_past_the_limit_copies_nothing() {
        let life = r#"{"target": "component", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 9}]}"#;
        let later = "component LifeRef life.json\n";
        assert_eq!(make_add_then(PUTS - 3, later, &[("life.json", life)]), (Err(PackError::TooManyFiles), 0));
        let (made, copied) = make_add_then(PUTS - 4, later, &[("life.json", life)]);
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(copied, PUTS - 3);
    }

    /// An add that just fits (the component and its 510 files, with the new ActorParam: 512 writes) is made, its
    /// files copied: the limit counts the ActorParam once, and nothing else.
    #[test]
    fn an_add_that_just_fits_the_packs_file_limit_is_made() {
        let (made, copied) = make_add_of(PUTS - 2);
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(copied, PUTS - 1);
    }

    /// A changed game actor (Obj_A, ModelInfoRef in its own ActorParam) with an add of ModelInfoRef from another actor
    /// and then its model's change of ModelInfo (the plan writes the model's line after the adds): the lines set the
    /// reference in the spec's order, so the model's change is the one the actor has.
    #[test]
    fn a_model_change_after_an_add_of_its_reference_is_the_one_kept() {
        const MI_A: &str = "Component/ModelInfo/Obj_A.game__component__ModelInfo.bgyml";
        const MI_D: &str = "Component/ModelInfo/Obj_D.game__component__ModelInfo.bgyml";
        let param = file(dict(&[("Components", dict(&[("ModelInfoRef", Node::string(&format!("?{MI_A}")))]))]));
        let model = file(dict(&[("Name", Node::string("a"))]));
        let base = sarc::build(&[(PARAM_A, &param), (MI_A, &model)]).unwrap();
        let donor_param = file(dict(&[("Components", dict(&[("ModelInfoRef", Node::string(&format!("?{MI_D}")))]))]));
        let donor_model = file(dict(&[("Name", Node::string("d"))]));
        let mut files = HashMap::new();
        files.insert(
            "pack:Obj_D".to_owned(),
            sarc::build(&[("Actor/Obj_D.engine__actor__ActorParam.bgyml", &donor_param), (MI_D, &donor_model)])
                .unwrap(),
        );
        files.insert(
            "mi.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "Name", "value": "mine"}]}"#.to_vec(),
        );
        // (and an add of another reference: the ActorParam changed whichever line wins, as a written game file is)
        let spec = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\nadd-from ModelInfoRef Obj_D\n\
                     component ModelInfoRef mi.json\nadd-file Extra Component/ModelInfo/Obj_A.game__component__ModelInfo.bgyml\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let comps = read_member(&made, PARAM_A).get("Components").cloned().unwrap();
        assert_eq!(comps.get("ModelInfoRef").and_then(Node::text), Some(format!("?{MI_A}").as_str()));
        assert_eq!(read_member(&made, MI_A).get("Name").and_then(Node::text), Some("mine"));
    }

    /// A changed game actor (Obj_A, its own LifeParam file in the pack) whose path through Shared would make
    /// `Obj_A_Shared`, with an add whose donor file names a file of that same name: the add's file is the donor's,
    /// the copy takes another name.
    #[test]
    fn a_copy_never_takes_the_name_of_a_file_an_add_brings() {
        const SHARED_COPY: &str = "Component/LifeParam/Obj_A_Shared.game__life__P.bgyml";
        const EXTRA_D: &str = "Component/Extra/Obj_D.game__component__Extra.bgyml";
        let (param, life, own, shared) = in_place_parts();
        let base = sarc::build(&[(PARAM_A, &param), (LIFE_A, &life), (OWN, &own), (SHARED, &shared)]).unwrap();
        let d_param = file(dict(&[("Components", dict(&[("ExtraRef", Node::string(&format!("?{EXTRA_D}")))]))]));
        let extra = file(dict(&[("Life", Node::string("Work/Component/LifeParam/Obj_A_Shared.game__life__P.gyml"))]));
        let donors = file(dict(&[("MaxLife", Node::Int(77))]));
        let donor = sarc::build(&[
            ("Actor/Obj_D.engine__actor__ActorParam.bgyml", &d_param),
            (EXTRA_D, &extra),
            (SHARED_COPY, &donors),
        ])
        .unwrap();
        let mut files = shared_patch();
        files.insert("pack:Obj_D".to_owned(), donor);
        let spec = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent Life p.json\nadd-from Extra Obj_D\n";
        let made = make(&base, spec, &mut reader(files)).unwrap();
        assert_eq!(read_member(&made, SHARED_COPY).get("MaxLife"), Some(&Node::Int(77)), "the donor's file");
        let copy = params_copy(&made);
        assert_ne!(copy, SHARED_COPY);
        assert_eq!(read_member(&made, &copy).get("MaxLife"), Some(&Node::Int(9)), "the change in its own copy");
    }

    /// A name SARC cannot take for a new member: past 255 bytes, or not ASCII. The copy falls back to its hash name.
    #[test]
    fn a_name_the_pack_cannot_take_falls_back_to_the_hash() {
        for stem in ["s".repeat(212), "Sh\u{e9}red".to_owned()] {
            let src = format!("Component/LifeParam/{stem}.game__life__P.bgyml");
            let (param, _, own, shared) = in_place_parts();
            let life = file(dict(&[("Params", Node::string(&member_work(&src).unwrap()))]));
            let base = sarc::build(&[
                (PARAM_A, &param),
                (LIFE_A, &life),
                (OWN, &own),
                (SHARED, &own),
                (src.as_str(), &shared),
            ])
            .unwrap();
            let made = make(&base, IN_PLACE_SPEC, &mut reader(shared_patch())).unwrap();
            let copy = params_copy(&made);
            let crc =
                format!("Component/LifeParam/Obj_A_{:08x}.game__life__P.bgyml", crate::crc::crc32(src.as_bytes()));
            assert_eq!(copy, crc, "{stem}: the hash name");
            assert_eq!(read_member(&made, &copy).get("MaxLife"), Some(&Node::Int(9)));
        }
    }

    /// A name the pack holds twice (neither is replaced), and a name whose hash another member has: neither is a
    /// copy's.
    #[test]
    fn a_name_held_twice_or_of_a_taken_hash_is_passed_over() {
        let (param, life, own, shared) = in_place_parts();
        let twice =
            sarc::build(&[(PARAM_A, &param), (LIFE_A, &life), (OWN, &own), (OWN, &own), (SHARED, &shared)]).unwrap();
        let made = make(&twice, IN_PLACE_SPEC, &mut reader(shared_patch())).unwrap();
        assert_eq!(params_copy(&made), "Component/LifeParam/Obj_A_Shared.game__life__P.bgyml", "held twice");

        // (a member whose name is not ASCII, its hash as the archive has it: OWN's)
        const ODD: &str = "Component/Odd\u{e9}.bin";
        let mut clash = sarc::build(&[(PARAM_A, &param), (LIFE_A, &life), (ODD, b"x"), (SHARED, &shared)]).unwrap();
        let (odd, want) = (sarc::name_hash(ODD.as_bytes(), 0x65), sarc::name_hash(OWN.as_bytes(), 0x65));
        let at = (0..4).map(|i| 0x20 + i * 16).find(|&e| clash[e..e + 4] == odd.to_le_bytes()).unwrap();
        clash[at..at + 4].copy_from_slice(&want.to_le_bytes());
        let made = make(&clash, IN_PLACE_SPEC, &mut reader(shared_patch())).unwrap();
        assert_eq!(params_copy(&made), "Component/LifeParam/Obj_A_Shared.game__life__P.bgyml", "a taken hash");
    }

    const OWN: &str = "Component/LifeParam/Obj_A.game__life__P.bgyml";
    const SHARED: &str = "Component/LifeParam/Shared.game__life__P.bgyml";
    // (an add too: the ActorParam changed, as a written game file is, never put back the same)
    const IN_PLACE_SPEC: &[u8] = b"longshot content pack 1\nname Obj_A\nfrom Obj_A\ncomponent Life p.json\nadd-file Extra Component/LifeParam/Shared.game__life__P.bgyml\n";

    /// Obj_A changed in place: its ActorParam, its Life naming Shared, its own LifeParam file and Shared.
    fn in_place_parts() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let life = file(dict(&[("Params", Node::string("Work/Component/LifeParam/Shared.game__life__P.gyml"))]));
        (param, life, file(dict(&[("MaxLife", Node::Int(5))])), file(dict(&[("MaxLife", Node::Int(7))])))
    }

    /// The change through Life's Params.
    fn shared_patch() -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::new();
        files.insert(
            "p.json".to_owned(),
            br#"{"target": "component", "ops": [{"op": "set", "path": "Params/MaxLife", "value": 9}]}"#.to_vec(),
        );
        files
    }

    /// The member Life's Params names in a made pack.
    fn params_copy(made: &[u8]) -> String {
        work_member(read_member(made, LIFE_A).get("Params").and_then(Node::text).unwrap()).unwrap()
    }

    /// An item's name actor is its ActorParam's `ActorNameRef` along its parents (a reference to another actor's
    /// ActorParam reads as that actor), and what it bundles its PouchContent's `BundleActor`, a string or a list.
    #[test]
    fn an_items_name_actor_and_bundle_are_read_from_its_pack() {
        let param = file(dict(&[
            ("$parent", Node::string("Work/Actor/Item_Base.engine__actor__ActorParam.gyml")),
            ("Components", dict(&[("PouchContentRef", Node::string("?Component/PouchContent/Item_Arrow_10.bgyml"))])),
        ]));
        let base =
            file(dict(&[("ActorNameRef", Node::string("?Work/Actor/Item_Arrow.engine__actor__ActorParam.gyml"))]));
        let pouch = file(dict(&[("BundleActor", Node::string("Item_Arrow")), ("BundleActorNum", Node::Int(10))]));
        let listed =
            file(dict(&[("BundleActor", Node::Array(vec![Node::string("A"), Node::string(""), Node::string("B")]))]));
        let other = file(dict(&[
            ("ActorNameRef", Node::string("Item_Bomb")),
            ("Components", dict(&[("PouchContentRef", Node::string("?Component/PouchContent/Two.bgyml"))])),
        ]));
        let pack = sarc::build(&[
            ("Actor/Item_Arrow_10.engine__actor__ActorParam.bgyml", &param[..]),
            ("Actor/Item_Base.engine__actor__ActorParam.bgyml", &base[..]),
            ("Component/PouchContent/Item_Arrow_10.bgyml", &pouch[..]),
            ("Actor/Item_Two.engine__actor__ActorParam.bgyml", &other[..]),
            ("Component/PouchContent/Two.bgyml", &listed[..]),
        ])
        .unwrap();
        assert_eq!(actor_param_string(&pack, "Item_Arrow_10", "ActorNameRef").as_deref(), Some("Item_Arrow"));
        assert_eq!(bundle_actors(&pack, "Item_Arrow_10"), ["Item_Arrow"]);
        assert_eq!(actor_param_string(&pack, "Item_Two", "ActorNameRef").as_deref(), Some("Item_Bomb"));
        assert_eq!(bundle_actors(&pack, "Item_Two"), ["A", "B"]);
        assert_eq!(actor_param_string(&pack, "Nope", "ActorNameRef"), None);
        assert!(bundle_actors(&base_pack(), "Obj_A").is_empty(), "no PouchContent");
        assert_eq!(actor_param_string(&base_pack(), "Obj_A", "ActorNameRef"), None);
    }

    /// A pack shaped like the game's files (#4048): `ActorNameRef` inside `Components`, a reference to an
    /// `ActorSystem/ActorName/<name>` file (read along the `$parent` chain as `<name>`, the actor `read.item`
    /// looks its `_Name` label and icon up under), and PouchContent `BundleActor`s holding `Work/Actor/...`
    /// references: as a string, as a list, and one whose file is a member of the pack.
    fn game_shaped_items_pack() -> Vec<u8> {
        let boots = file(dict(&[(
            "Components",
            dict(&[(
                "ActorNameRef",
                Node::string("?ActorSystem/ActorName/Item_SampleBootsName.engine__actor__ActorName.bgyml"),
            )]),
        )]));
        let child = file(dict(&[
            ("$parent", Node::string("Work/Actor/Item_ChainBase.engine__actor__ActorParam.gyml")),
            ("Components", dict(&[("PouchContentRef", Node::string("?Component/PouchContent/Chain.bgyml"))])),
        ]));
        let base = file(dict(&[(
            "Components",
            dict(&[(
                "ActorNameRef",
                Node::string("?ActorSystem/ActorName/Item_ChainBaseName.engine__actor__ActorName.bgyml"),
            )]),
        )]));
        let single =
            file(dict(&[("BundleActor", Node::string("?Work/Actor/Item_Bomb.engine__actor__ActorParam.gyml"))]));
        let listed = file(dict(&[(
            "BundleActor",
            Node::Array(vec![
                Node::string("Work/Actor/Item_Arrow.engine__actor__ActorParam.gyml"),
                Node::string("?Work/Actor/Item_Boomerang.engine__actor__ActorParam.gyml"),
                Node::string("Item_Bomb"),
            ]),
        )]));
        let in_pack_bundle =
            file(dict(&[("BundleActor", Node::string("Work/Actor/Item_InPack.engine__actor__ActorParam.gyml"))]));
        sarc::build(&[
            ("Actor/Item_SampleBoots.engine__actor__ActorParam.bgyml", &boots[..]),
            ("Actor/Item_ChainChild.engine__actor__ActorParam.bgyml", &child[..]),
            ("Actor/Item_ChainBase.engine__actor__ActorParam.bgyml", &base[..]),
            ("Component/PouchContent/Chain.bgyml", &single[..]),
            (
                "Actor/Item_BundleList.engine__actor__ActorParam.bgyml",
                &file(dict(&[(
                    "Components",
                    dict(&[("PouchContentRef", Node::string("?Component/PouchContent/List.bgyml"))]),
                )]))[..],
            ),
            ("Component/PouchContent/List.bgyml", &listed[..]),
            (
                "Actor/Item_BundleInPack.engine__actor__ActorParam.bgyml",
                &file(dict(&[(
                    "Components",
                    dict(&[("PouchContentRef", Node::string("?Component/PouchContent/InPack.bgyml"))]),
                )]))[..],
            ),
            ("Component/PouchContent/InPack.bgyml", &in_pack_bundle[..]),
            ("Actor/Item_InPack.engine__actor__ActorParam.bgyml", &file(dict(&[("Components", dict(&[]))]))[..]),
        ])
        .unwrap()
    }

    #[test]
    fn a_components_actor_name_ref_reads_as_the_actor_it_names() {
        let pack = game_shaped_items_pack();
        assert_eq!(
            actor_param_string(&pack, "Item_SampleBoots", "ActorNameRef").as_deref(),
            Some("Item_SampleBootsName"),
            "Components.ActorNameRef reads as the actor it names"
        );
        assert_eq!(
            actor_param_string(&pack, "Item_ChainChild", "ActorNameRef").as_deref(),
            Some("Item_ChainBaseName"),
            "a parent's Components.ActorNameRef reads along the $parent chain"
        );
    }

    #[test]
    fn bundle_actor_references_read_as_actor_names() {
        let pack = game_shaped_items_pack();
        assert_eq!(bundle_actors(&pack, "Item_ChainChild"), ["Item_Bomb"], "a BundleActor reference as a string");
        assert_eq!(
            bundle_actors(&pack, "Item_BundleList"),
            ["Item_Arrow", "Item_Boomerang", "Item_Bomb"],
            "BundleActor references as a list, a plain name kept"
        );
    }

    #[test]
    fn a_bundle_actor_whose_file_is_in_the_pack_is_not_inlined_away() {
        assert_eq!(
            bundle_actors(&game_shaped_items_pack(), "Item_BundleInPack"),
            ["Item_InPack"],
            "a BundleActor reference whose file is in the pack reads as the actor it names, not inlined away"
        );
    }
}
