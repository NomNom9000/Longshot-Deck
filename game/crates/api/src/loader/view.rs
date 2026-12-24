//! The content stage's ordered view (docs/dev/reference/content.md#the-ordered-view): what a content module's sync
//! reads (`read.placementsSync`, `rowSync`, `mapParamSync`, `mapPagesSync`) read. A file as the merge would serve it if
//! only the mods above the module in the list were on: the top whole copy of it among their layers (a layer's `romfs/`
//! over its `romfslite/` over its content stage's `romfs/`; an asset patch where the layer has no whole copy, applied
//! to the game's own file), else the game's own, then those layers' typed patches of it (their `patches/` and their
//! content stages' `patches/`, by layer and then by path) through the merge's applier
//! ([`content::merge::apply_patches`]). A file neither the game nor a layer has, which a patch makes from another (its
//! `from`), is made of that file as this view serves it, and listed in its folder, as the merge makes and lists it (an
//! event flow apart: no sync read reads one). Never the module's own layer or a later one's, so nothing a module
//! declares feeds back into what it reads.
//!
//! The view is made lazily, file by file: the last few files made are kept ([`RECENT`]), a table's index for the
//! module's run. Every file it serves is noted with a hash of its inputs, not of its bytes ([`StageView::identity`]):
//! the game's build and the game file's size, each layer copy's path, size and last write, and the text of each patch
//! of it, each with its mod; for a file made from another, that file's inputs too. A file looked for and not there is
//! noted by its folder's listing, once for every file looked for in it (a map looked for in each of `Banc/`'s folders
//! notes each folder, not each map in each), and a folder listed (`Banc/`, `RSDB/`) by its listing. The patch folders
//! of the layers above are read once a staging pass ([`PassPatches`]), each indexed by its patches' targets (read from
//! each file alone, `content::patch::head_of`): each module's view takes them from there, and reads only the folders
//! new to the pass (the outputs of a module staged in it, indexed as it first needs them, for every module below it). A
//! patch is parsed only when a file it changes is made, once a pass; a file's inputs hash its patches' texts, so a kept
//! plan's check parses none (but one that makes a new file: whether it does is part of what its folder lists, and is
//! found by making it). The stage keeps those with the module's plan ([`content::plan::Content::reads`]) and takes the
//! plan at a later start only while every one hashes the same ([`StageView::changed`]), which reads no game file but
//! those a listed new file is made from.
//!
//! Not in the view: an emulator mod's `romfs_ext/` (IPS patches and stubs), and member files, archives several mods
//! ship whole, what a whole pack changes in other packs and new packs, which change archives only (the sync reads read
//! none).

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use content::merge::{Rom, is_zs};
use content::patch::{Patch, PatchUse};
use content::plan::Read;
use content::read::Table;

use super::LayerSource;
use super::stage::{SEED, mix, mix_str};
use crate::disk::{Disk, EntryKind};
use crate::error::ErrorClass;
use crate::services::host::{ReadJob, StageReader};
use crate::services::served::{self, Failure, Served};

/// How deep a path is looked for in a mod's folder, at most.
const DEPTH: usize = 16;

/// How many of the files made last are kept, so a module that reads a file again soon (a map's two files, read for two
/// filters) does not make it again. Not every file of the run: a module that reads every map would hold them all.
const RECENT: usize = 8;

/// A folder's entries: each name and kind, by name.
type Listing = Vec<(String, EntryKind)>;

/// The patch folders of the layers above one module, each with its layer, in the layers' order.
type Folders = Rc<Vec<(usize, Arc<Folder>)>>;

/// A file made, by key (`None`: none served, or it cannot be read).
type Made = (String, Option<Rc<Vec<u8>>>);

/// One layer above the module, as the view reads it.
struct Above {
    /// Its mod.
    id: String,
    /// Its RomFS folders, the one whose copy of a path wins last: its content stage's `romfs/`, its `romfslite/`, its
    /// `romfs/` (as `build_layers` adds them).
    roots: Vec<PathBuf>,
    /// Its content stage's `romfs/` (the first of `roots`), when it has one: what its asset patches apply onto at a
    /// path the game has no file of.
    stage: Option<PathBuf>,
    /// Its patch folders and their names in the mod's folder: its content stage's, then its own.
    patches: Vec<(PathBuf, &'static str)>,
}

/// A typed patch of a patch folder, read: its text, and the patch parsed at its first need.
struct FolderPatch {
    /// Its path in the mod's folder, which orders a layer's patches.
    name: String,
    text: Vec<u8>,
    /// It names a file its target may be made from (its `from`, as the text says).
    makes: bool,
    /// The patch, parsed once (`None`: it is no patch, and is left out as the merge leaves it).
    patch: OnceLock<Option<Patch>>,
}

#[cfg(test)]
thread_local! {
    /// The patches parsed on this thread: what the tests count.
    pub(super) static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl FolderPatch {
    fn patch(&self) -> Option<&Patch> {
        self.patch
            .get_or_init(|| {
                #[cfg(test)]
                PARSED.with(|n| n.set(n.get() + 1));
                Patch::parse(&self.text).ok()
            })
            .as_ref()
    }
}

/// A patch folder's typed patches, in the merge's order, and which of them change each target (by its key).
struct Folder {
    patches: Vec<FolderPatch>,
    by_key: BTreeMap<String, Vec<usize>>,
    /// The targets, as spelled, of those that may make them ([`FolderPatch::makes`]), by key.
    new: BTreeMap<String, String>,
}

/// The typed patches of the patch folders read in one staging pass (the start's stage, or hot reload's from the first
/// changed mod down), by folder: each module's view reads a folder the pass read before from here, so a pass reads
/// every patch file once, not once for each module below it. A folder new to the pass (a module's outputs, staged in
/// it) is read at its first need. Made for one pass: a mod's own folder edited after it is read again by the next.
#[derive(Default)]
pub(super) struct PassPatches(Mutex<BTreeMap<PathBuf, Arc<Folder>>>);

impl PassPatches {
    /// The patches of the folder `dir`, named under `name` in its mod's folder, by target (as the merge reads them:
    /// one that cannot be read or names no target is left out; one that is no patch, once it is parsed).
    fn folder(&self, rom: &dyn Rom, disk: &dyn Disk, dir: &Path, name: &str) -> Arc<Folder> {
        if let Some(f) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get(dir) {
            return Arc::clone(f);
        }
        let mut files = Vec::new();
        if disk.kind(dir) == Some(EntryKind::Dir) {
            super::add_patches(disk, dir, name, 0, 0, &mut files);
        }
        let mut read = Folder { patches: Vec::new(), by_key: BTreeMap::new(), new: BTreeMap::new() };
        for f in files {
            let Some(text) = rom.host(&f.host, false).filter(|t| t.len() < content::patch::MAX) else { continue };
            let Some((target, from)) = content::patch::head_of(&text) else { continue };
            let key = content::layers::key(&target);
            read.by_key.entry(key.clone()).or_default().push(read.patches.len());
            if from.is_some() {
                read.new.entry(key).or_insert(target);
            }
            read.patches.push(FolderPatch { name: f.name, text, makes: from.is_some(), patch: OnceLock::new() });
        }
        let read = Arc::new(read);
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(dir.to_owned(), Arc::clone(&read));
        read
    }
}

/// A typed patch of a layer above.
struct PatchRead {
    /// Its layer, from 1 (the first above in the list).
    layer: usize,
    /// Its folder's patches, and which.
    folder: Arc<Folder>,
    at: usize,
}

impl PatchRead {
    fn get(&self) -> &FolderPatch {
        &self.folder.patches[self.at]
    }
}

/// What a layer above serves at a path.
enum Top {
    /// Its whole copy.
    Copy(usize, PathBuf),
    /// Its asset patch of the game's own file, or of the file its content stage made at the path (an alias's copy).
    Asset(usize, PathBuf, Option<PathBuf>),
}

impl Top {
    fn layer(&self) -> usize {
        match self {
            Top::Copy(l, _) | Top::Asset(l, _, _) => *l,
        }
    }
}

/// The game's files with the changes of the layers above one module (see the module's doc).
pub(super) struct StageView {
    rom: Arc<dyn Rom>,
    disk: Arc<dyn Disk>,
    above: Vec<Above>,
    /// The game's build ([`Rom::game_build`]), in every file's inputs.
    build: String,
    /// The staging pass's patch folders.
    pass: Arc<PassPatches>,
    /// The patch folders of the layers above, each with its layer, in the layers' order: taken from the pass at the
    /// first need.
    folders: RefCell<Option<Folders>>,
    /// The folders listed, by host path.
    lists: RefCell<BTreeMap<PathBuf, Option<Listing>>>,
    /// The files made last, by key, the latest last (at most [`RECENT`]).
    recent: RefCell<VecDeque<Made>>,
    /// The tables indexed, by key.
    tables: RefCell<BTreeMap<String, Option<Rc<Table>>>>,
    /// What was read, by key: the path as first named, and its inputs' hash.
    reads: RefCell<BTreeMap<String, (String, u64)>>,
}

impl StageView {
    /// The view of the game with the layers of `sources` over it (the rows above the module, in the list's order), its
    /// patch folders read anew.
    #[cfg(test)]
    pub(super) fn new(rom: Arc<dyn Rom>, disk: Arc<dyn Disk>, sources: &[LayerSource]) -> StageView {
        StageView::in_pass(rom, disk, sources, Arc::default())
    }

    /// The view of the game with the layers of `sources` over it (the rows above the module, in the list's order), in
    /// the staging pass `pass`, whose patch folders it shares.
    pub(super) fn in_pass(
        rom: Arc<dyn Rom>,
        disk: Arc<dyn Disk>,
        sources: &[LayerSource],
        pass: Arc<PassPatches>,
    ) -> StageView {
        let above = sources
            .iter()
            .map(|s| {
                let mut roots = Vec::new();
                let mut patches = Vec::new();
                if let Some(out) = &s.content {
                    roots.push(out.join("romfs"));
                    patches.push((out.join("patches"), "content/patches"));
                }
                if let Some(base) = &s.base {
                    roots.push(base.join("romfslite"));
                    roots.push(base.join("romfs"));
                    patches.push((base.join("patches"), "patches"));
                }
                let stage = s.content.as_ref().map(|out| out.join("romfs"));
                Above { id: s.id.clone(), roots, stage, patches }
            })
            .collect();
        StageView {
            build: rom.game_build(),
            rom,
            disk,
            above,
            pass,
            folders: RefCell::default(),
            lists: RefCell::default(),
            recent: RefCell::default(),
            tables: RefCell::default(),
            reads: RefCell::default(),
        }
    }

    /// What the module read, by path: what its plan keeps.
    pub(super) fn take_reads(&self) -> Vec<Read> {
        std::mem::take(&mut *self.reads.borrow_mut())
            .into_values()
            .map(|(target, view)| Read { target, view })
            .collect()
    }

    /// The first file of `reads` (a kept plan's) that would read otherwise now; `None` when each reads the same.
    pub(super) fn changed<'r>(&self, reads: &'r [Read]) -> Option<&'r str> {
        reads.iter().find(|r| self.identity(&r.target) != r.view).map(|r| r.target.as_str())
    }

    /// A folder's entries (cached): each name and kind, `None` when it is no folder.
    fn list(&self, dir: &Path) -> Option<Listing> {
        if let Some(l) = self.lists.borrow().get(dir) {
            return l.clone();
        }
        let l = self.disk.list(dir).map(|mut entries| {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            entries.into_iter().filter_map(|e| Some((e.name?, e.kind))).collect::<Vec<_>>()
        });
        self.lists.borrow_mut().insert(dir.to_owned(), l.clone());
        l
    }

    /// A RomFS path in a mod's folder `root`, each part in any case (as the layers key it; of two spellings, the
    /// last by name): its host path and kind.
    fn find(&self, root: &Path, rel: &str) -> Option<(PathBuf, EntryKind)> {
        let mut at = root.to_owned();
        let mut kind = EntryKind::Dir;
        for (n, part) in rel.split(['/', '\\']).filter(|p| !p.is_empty()).enumerate() {
            if n >= DEPTH || kind != EntryKind::Dir {
                return None;
            }
            let (name, k) = self.list(&at)?.into_iter().rfind(|(name, _)| name.eq_ignore_ascii_case(part))?;
            at.push(name);
            kind = k;
        }
        Some((at, kind))
    }

    /// What each layer above serves at `rel`, the nearest the module first: a layer's whole copy, else its asset
    /// patch (applied onto what its content stage made at the path, as the merge does, else onto the game's file), else
    /// what its content stage made.
    fn tops(&self, rel: &str) -> Vec<Top> {
        let asset = format!("{rel}{}", content::binpatch::EXTENSION);
        let mut out = Vec::new();
        for (i, a) in self.above.iter().enumerate().rev() {
            let in_root =
                |r: &PathBuf, rel: &str| self.find(r, rel).filter(|(_, k)| *k == EntryKind::File).map(|f| f.0);
            let own =
                |rel: &str| a.roots.iter().rev().filter(|r| a.stage.as_ref() != Some(*r)).find_map(|r| in_root(r, rel));
            let staged = a.stage.as_ref().and_then(|r| in_root(r, rel));
            if let Some(p) = own(rel) {
                out.push(Top::Copy(i + 1, p));
            } else if let Some(p) = own(&asset) {
                out.push(Top::Asset(i + 1, p, staged));
            } else if let Some(p) = staged {
                out.push(Top::Copy(i + 1, p));
            }
        }
        out
    }

    /// The patch folders of the layers above, from the pass.
    fn folders(&self) -> Folders {
        if let Some(f) = self.folders.borrow().as_ref() {
            return Rc::clone(f);
        }
        let mut out = Vec::new();
        for (i, a) in self.above.iter().enumerate() {
            for (dir, name) in &a.patches {
                out.push((i + 1, self.pass.folder(self.rom.as_ref(), self.disk.as_ref(), dir, name)));
            }
        }
        let out = Rc::new(out);
        *self.folders.borrow_mut() = Some(Rc::clone(&out));
        out
    }

    /// The patches of the layers above whose target is `key`, in the order the merge applies them (by layer, then by
    /// path), from the pass's folders by target: no other patch is looked at.
    fn patches(&self, key: &str) -> Vec<PatchRead> {
        let mut out: Vec<PatchRead> = self
            .folders()
            .iter()
            .flat_map(|(layer, f)| {
                let at = f.by_key.get(key).map(Vec::as_slice).unwrap_or_default();
                at.iter().map(|&at| PatchRead { layer: *layer, folder: Arc::clone(f), at })
            })
            .collect();
        out.sort_by(|a, b| (a.layer, &a.get().name).cmp(&(b.layer, &b.get().name)));
        out
    }

    /// Whether the game or a layer above has a file at `rel` (`tops`, what the layers serve there): a whole copy, what
    /// a layer's content stage made (an alias's copy), patched or, when its patch does not apply, as it is, or the
    /// game's own file, which an asset patch changes or leaves. An asset patch alone makes no file.
    fn has_file(&self, rel: &str, tops: &[Top]) -> bool {
        tops.iter().any(|t| matches!(t, Top::Copy(..) | Top::Asset(_, _, Some(_)))) || self.rom.game_size(rel).is_some()
    }

    /// The file a patch above makes `rel` from: the first patch's with a `from`, as the merge takes it. `None` when none
    /// has one, or the game or a layer has the file (its patches then change it).
    fn source_of(&self, rel: &str) -> Option<String> {
        let patches = self.patches(&content::layers::key(rel));
        if !patches.iter().any(|p| p.get().makes) || self.has_file(rel, &self.tops(rel)) {
            return None;
        }
        patches.iter().filter(|p| p.get().makes).find_map(|p| p.get().patch()?.from.clone())
    }

    /// Whether `rel` would be made through more new files, one from another, than the merge follows
    /// ([`content::patch::FROM_MAX`]; files that name each other too): it makes no such file.
    fn too_deep(&self, rel: &str) -> bool {
        let mut at = rel.to_owned();
        for _ in 0..=content::patch::FROM_MAX {
            let Some(from) = self.source_of(&at) else { return false };
            at = from;
        }
        true
    }

    /// Whether the patches above make a new file at `rel` (one that is made, not only asked for).
    fn makes(&self, rel: &str) -> bool {
        self.source_of(rel).is_some() && self.made(rel).is_some()
    }

    /// A host file's size and last write, or its bytes' hash where the last write is not known.
    fn stamp(&self, h: u64, path: &Path) -> u64 {
        let h = mix_str(h, &path.to_string_lossy());
        match self.disk.meta(path) {
            Some((size, at)) if at != 0 => mix(mix(h, &size.to_le_bytes()), &at.to_le_bytes()),
            _ => self.rom.host(&self.disk.host_path(path), false).map_or(h, |d| mix(h, &d)),
        }
    }

    /// The hash of what `rel` is read from in this view: the game's build, the game file's size, each layer copy and
    /// asset patch above (its mod, path, size and last write) and each patch of it (its mod, name and text). A folder
    /// (`rel` ends in `/`): the game's build and its listing, each entry's name and whether it is a folder. A file made
    /// from another (a patch's `from`): that file's hash too.
    pub(super) fn identity(&self, rel: &str) -> u64 {
        self.identity_of(rel, content::patch::FROM_MAX)
    }

    /// [`StageView::identity`], through at most `left` new files made one from another.
    fn identity_of(&self, rel: &str, left: usize) -> u64 {
        let key = content::layers::key(rel);
        // (the build: a game update that keeps a file's size still reads otherwise)
        let mut h = mix_str(mix_str(mix_str(SEED, "longshot content view 3"), &self.build), &key);
        if let Some(dir) = rel.strip_suffix('/') {
            return match self.entries(dir) {
                Some(list) => {
                    list.iter().fold(mix_str(h, "folder"), |h, (n, is_dir)| mix_str(mix(h, &[u8::from(*is_dir)]), n))
                }
                None => mix_str(h, "no folder"),
            };
        }
        for t in self.tops(rel) {
            let (word, l, p) = match &t {
                Top::Copy(l, p) => ("copy", *l, p),
                Top::Asset(l, p, _) => ("asset", *l, p),
            };
            h = self.stamp(mix_str(mix_str(h, word), &self.above[l - 1].id), p);
            if let Top::Asset(_, _, Some(onto)) = &t {
                h = self.stamp(mix_str(h, "onto"), onto);
            }
        }
        h = match self.rom.game_size(rel) {
            Some(n) => mix(mix_str(h, "game"), &n.to_le_bytes()),
            None => mix_str(h, "no game file"),
        };
        for p in self.patches(&key) {
            let f = p.get();
            h = mix(mix_str(mix_str(h, &self.above[p.layer - 1].id), &f.name), &f.text);
        }
        if left > 0
            && let Some(from) = self.source_of(rel)
        {
            h = mix(mix_str(h, "from"), &self.identity_of(&from, left - 1).to_le_bytes());
        }
        h
    }

    /// `rel` noted as read.
    fn note(&self, rel: &str) {
        let key = content::layers::key(rel);
        if self.reads.borrow().contains_key(&key) {
            return;
        }
        let view = self.identity(rel);
        self.reads.borrow_mut().insert(key, (rel.to_owned(), view));
    }

    /// The entries of the game's `dir` and those the layers above add to it (their files, then the new files their
    /// patches make), in that order: each name (of two spellings, the first) and whether it is a folder. `None` when
    /// neither the game nor a layer has the folder.
    fn entries(&self, dir: &str) -> Option<Vec<(String, bool)>> {
        let mut out = self.rom.game_list(dir);
        for a in &self.above {
            for root in &a.roots {
                let Some((path, EntryKind::Dir)) = self.find(root, dir) else { continue };
                let out = out.get_or_insert_with(Vec::new);
                for (name, kind) in self.list(&path).unwrap_or_default() {
                    if !out.iter().any(|(o, _)| o.eq_ignore_ascii_case(&name)) {
                        out.push((name, kind == EntryKind::Dir));
                    }
                }
            }
        }
        let mut under = content::layers::key(dir);
        if !under.is_empty() && !under.ends_with('/') {
            under.push('/');
        }
        let depth = under.matches('/').count();
        for (_, f) in self.folders().iter() {
            for (_, target) in f.new.range(under.clone()..).take_while(|(k, _)| k.starts_with(&under)) {
                let mut parts = target.split('/').skip(depth);
                let Some(name) = parts.next() else { continue };
                let there =
                    |out: &Option<Vec<(String, bool)>>| out.iter().flatten().any(|(o, _)| o.eq_ignore_ascii_case(name));
                if !there(&out) && self.makes(target) {
                    out.get_or_insert_with(Vec::new).push((name.to_owned(), parts.next().is_some()));
                }
            }
        }
        out
    }

    /// `rel` as this view serves it, decompressed: made, or one of the [`RECENT`] made last.
    fn made(&self, rel: &str) -> Option<Rc<Vec<u8>>> {
        let key = content::layers::key(rel);
        {
            let mut recent = self.recent.borrow_mut();
            if let Some(at) = recent.iter().position(|(k, _)| *k == key) {
                let kept = recent.remove(at).expect("found");
                let f = kept.1.clone();
                recent.push_back(kept);
                return f;
            }
        }
        let zs = is_zs(rel);
        let mut base = None;
        let mut from = 0;
        for t in self.tops(rel) {
            match &t {
                Top::Copy(_, p) => base = self.rom.host(&self.disk.host_path(p), zs),
                Top::Asset(l, p, onto) => match self.asset(rel, p, onto.as_deref()) {
                    Ok(made) => base = Some(made),
                    Err(why) => {
                        host_sys::log::warn(&format!(
                            "mods: content.read: {}'s asset patch of {rel} is not applied: {why}",
                            self.above[l - 1].id
                        ));
                        // (as the merge leaves it: what the layer's content stage made is served as it is, else the
                        // layers below serve the path)
                        let Some(onto) = onto else { continue };
                        base = self.rom.host(&self.disk.host_path(onto), zs);
                    }
                },
            }
            from = t.layer();
            break;
        }
        // (a new file: made of the file a patch names, as this view serves it. How far it is from a file that is there
        // is asked first: a file of the chain kept from an earlier read must not make it one the merge refuses)
        let source = if from == 0 { self.source_of(rel) } else { None };
        let base = match &source {
            Some(_) if self.too_deep(rel) => None,
            Some(source) => self.made(source).map(Rc::unwrap_or_clone),
            None if from == 0 => self.rom.game(rel),
            None => base,
        };
        let made = base.and_then(|base| {
            // (the patches of the layer that serves the file and of those below it: a copy lower in the list wins over
            // the patches above it, as in the merge)
            let kept: Vec<PatchRead> = self.patches(&key).into_iter().filter(|p| p.layer >= from).collect();
            let uses: Vec<PatchUse<'_>> = kept
                .iter()
                .filter_map(|p| {
                    Some(PatchUse { patch: p.get().patch()?, layer: i32::try_from(p.layer).unwrap_or(i32::MAX) })
                })
                .collect();
            let made = if uses.is_empty() { None } else { content::merge::apply_patches(&base, &uses) };
            // (a new file none of whose changes applies is not made)
            made.or_else(|| source.is_none().then_some(base)).map(Rc::new)
        });
        let mut recent = self.recent.borrow_mut();
        if recent.len() >= RECENT {
            recent.pop_front();
        }
        recent.push_back((key, made.clone()));
        made
    }

    /// An asset patch applied to the game's own file, or to the file its layer's content stage made at the path
    /// (`onto`), as the merge applies it.
    fn asset(&self, rel: &str, patch: &Path, onto: Option<&Path>) -> Result<Vec<u8>, String> {
        let patch = self.rom.host(&self.disk.host_path(patch), false).ok_or("it cannot be read")?;
        let head = content::binpatch::head(&patch).map_err(|e| e.to_string())?;
        let original = match onto {
            Some(file) => self
                .rom
                .host(&self.disk.host_path(file), is_zs(rel))
                .ok_or_else(|| format!("the copy its content made of {rel} cannot be read"))?,
            None => self.rom.game_original(rel).ok_or_else(|| format!("the game has no {rel}"))?,
        };
        head.check(&original).map_err(|e| e.to_string())?;
        content::binpatch::apply(&original, &patch).map_err(|e| e.to_string())
    }

    /// A row of a table, the table indexed at its first read and kept. The tables are the game's and those the layers
    /// above add ([`served::table_files`], as the game's reader finds them); their listing is noted, so a version put in
    /// later runs the module again.
    fn row(&self, table: &str, key: &str) -> Result<Option<String>, Failure> {
        let rel = served::table_file(&served::table_files(self), table)?;
        let k = content::layers::key(&rel);
        let kept = self.tables.borrow().get(&k).cloned();
        let t = match kept {
            Some(t) => t,
            None => {
                // (the index holds the bytes: out of the files made last, so they are not copied)
                self.note(&rel);
                let data = self.made(&rel);
                self.recent.borrow_mut().retain(|(at, _)| *at != k);
                let t = data.map(Rc::unwrap_or_clone).and_then(|data| match Table::new(data) {
                    Ok(t) => Some(Rc::new(t)),
                    Err(e) => {
                        host_sys::log::warn(&format!("mods: content.read: {rel}: {e} (its reads are null)"));
                        None
                    }
                });
                self.tables.borrow_mut().insert(k, t.clone());
                t
            }
        };
        let Some(t) = t else { return Ok(None) };
        Ok(t.row(key.as_bytes()).unwrap_or_else(|e| {
            let key: String = key.chars().take(80).collect();
            host_sys::log::warn(&format!("mods: content.read: {rel}'s row {key}: {e}"));
            None
        }))
    }
}

impl Served for StageView {
    fn file(&self, rel: &str) -> Option<Rc<Vec<u8>>> {
        self.note(rel);
        self.made(rel)
    }

    fn exists(&self, rel: &str) -> bool {
        // (as the merge serves it: a file the game or a layer has, or a new one a patch makes from another)
        let tops = self.tops(rel);
        let found = self.has_file(rel, &tops) || self.makes(rel);
        // (one not there: its folder's listing, which a file put there later changes, noted once for every file looked
        // for in it; and, with an asset patch of it that serves nothing, the path itself, whose inputs hold the patch)
        match rel.rsplit_once(['/', '\\']) {
            Some((dir, _)) if !found && !dir.is_empty() => {
                self.note(&format!("{dir}/"));
                if !tops.is_empty() {
                    self.note(rel);
                }
            }
            _ => self.note(rel),
        }
        found
    }

    fn folder(&self, dir: &str) -> Option<Vec<(String, bool)>> {
        self.note(&format!("{dir}/"));
        self.entries(dir)
    }
}

impl StageReader for StageView {
    fn read(&self, job: &ReadJob) -> Result<Option<String>, Failure> {
        match job {
            ReadJob::Row { table, key } => self.row(table, key),
            ReadJob::Placements { map, param, actor, whole } => {
                served::placements(self, map, param.as_deref(), actor.as_deref(), *whole)
            }
            ReadJob::MapParam { page } => served::map_param(self, page),
            ReadJob::MapPages => served::map_pages(self),
            _ => Err((ErrorClass::NotAvailable, "the content stage reads placements, rows and map pages only".into())),
        }
    }
}
