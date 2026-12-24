//! The RomFS as layers: the one view of the game's data every open of `rom:/` goes through. Ported from
//! `host/romfs_layers.c/h`.
//!
//! **The layers.** Layer 0 is the game's own RomFS (the host's index of the player's dump). It is never indexed here: a
//! path no layer above has is the game's file. Each mod that is on is a layer above it, in the list's order (the
//! loader adds each file and folder of its `romfs/` folder with [`Builder::add`], its mod's number as the layer). A
//! path several layers have is served the last layer's copy whole: "last layer wins", the mod lowest in the list. Every
//! layer's copy of a path is kept, in the layers' order, for the steps that make one file of several (the merged
//! archives). A file made in `modcache/` is served in the copies' place ([`Builder::made`]): an archive of several
//! mods' copies. A mod's asset patch (`crate::binpatch`) applied is that mod's copy of the path, made in `modcache/`
//! ([`Builder::add_made`]); an emulator mod's `romfs_ext/<path>.stub` takes a path out ([`Builder::remove`]: served a
//! host path that never exists). A path can also be served a host file whatever the layers have ([`Builder::serve`]): the resource size
//! table, fitted to the files the layers serve ([`Builder::fit_sizes`], `crate::restbl`) and written to the cache.
//!
//! **Publishing.** The layers are a [`Table`], built by a [`Builder`] and then published whole: the readers (the game's
//! file opens, on any game thread) take the live table with one short read lock that only a publish's pointer swap
//! ever holds the other way, so an open never waits for a rebuild, and sees either the old table or the new one, never
//! one half made. At the start the loader builds the first table and publishes it before the game's first open. In dev
//! mode a changed mod file rebuilds the layers while the game runs ([`Layers::rebuild`]): a new table is built beside
//! the live one, compared with it ([`Builder::changes`]), and published in its place.
//!
//! **What replaced the C's retired tables.** The C freed a replaced table once a count of its readers had been seen at
//! zero, and kept at most 16 retired ones (past that, a table stayed allocated for good). Here the published table is
//! an `Arc`: an open holds its own reference for the length of its lookup, and the old table is freed when the last of
//! them drops it. Nothing waits and nothing leaks, so there is no reclaim step and no count to keep; and since a
//! reader can never hold a table being freed, rebuilds are safe whatever readers did before (see
//! [`Layers::enable_rebuilds_late`]).
//!
//! An open that already resolved keeps its host path and the file there: a made file's name is its content's, so the
//! next open of the path gets the new file and one already open keeps the old.
//!
//! **The opened paths.** For the API's restart note, the paths the game opened since it started are noted at each open
//! while rebuilds are on ([`Layers::opened`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use crate::restbl::{self, Fit, FitError, SizeHost};
use crate::texts::Texts;

/// Paths served a host file whatever the layers have, at most (the size table needs one).
pub const SERVED_MAX: usize = 4;
/// First opens of a mod's file logged, at most (one line each, for the whole run).
pub const OPEN_LINES: u32 = 200;
/// Slots of the opened paths' set (a power of two).
pub const OPENS_CAP: usize = 16384;
/// Paths the set notes, at most: past that every path counts as opened (a reload offered too often, never one missed).
pub const OPENS_MOST: u32 = (OPENS_CAP / 4 * 3) as u32;

/// The key of a RomFS path ("UI/x.zs", no mount, no leading slash): in lower case (ASCII), one '/' between its parts.
/// The audio thread opens a stream as "Voice/Resource//Stream/x.bwav": a loose RomFS takes that, as Windows does, so a
/// run of slashes keys as one and a mod's file is found the same.
#[must_use]
pub fn key(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len());
    for c in rel.chars() {
        let c = if c == '\\' { '/' } else { c.to_ascii_lowercase() };
        if c == '/' && out.ends_with('/') {
            continue;
        }
        out.push(c);
    }
    out
}

/// Whether `key` is the folder `dir` (a key) or a path under it.
fn under_or_at(key: &str, dir: &str) -> bool {
    key.strip_prefix(dir).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// [`Layers::fingerprint`] of one table: FNV-1a 64 over what it serves.
fn table_print(table: &Table) -> u64 {
    let mut h = crate::fnv::SEED;
    let mut eat = |bytes: &[u8]| h = crate::fnv::mix(crate::fnv::mix(h, bytes), &[0xff]);
    for (key, e) in table.iter() {
        eat(key.as_bytes());
        eat(&[u8::from(e.is_dir)]);
        for c in e.copies() {
            eat(&(c.layer as u64).to_le_bytes());
            eat(c.host.as_os_str().as_encoded_bytes());
            eat(&c.size.to_le_bytes());
            eat(&c.mtime.to_le_bytes());
            eat(&[u8::from(c.made)]);
        }
        if let Some(m) = e.made() {
            eat(m.as_os_str().as_encoded_bytes());
            let meta = std::fs::metadata(m).ok();
            eat(&meta.as_ref().map_or(0, std::fs::Metadata::len).to_le_bytes());
            let at = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            eat(&at.to_le_bytes());
        }
    }
    h
}

/// FNV-1a 64 of a key: the opened paths' hash.
fn key_hash(s: &str) -> u64 {
    crate::fnv::hash(s.as_bytes())
}

/// One layer's copy of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerCopy {
    /// The mod's number in the list.
    pub layer: usize,
    /// Its file or folder on this PC.
    pub host: PathBuf,
    /// Its bytes, as the folder's listing gave them.
    pub size: u64,
    /// Last written, in 100 ns ticks (the listing's; 0 not known).
    pub mtime: u64,
    /// Made in `modcache/` of a file of the mod's that is not this path (an asset patch, `crate::binpatch`): the
    /// mod's copy as much as a file it ships whole, but gone with the made files when a rebuild cannot read the mods
    /// again ([`Builder::drop_gone`]).
    pub made: bool,
}

/// A path the layers have.
#[derive(Debug)]
pub struct Entry {
    rel: String,
    is_dir: bool,
    copies: Vec<LayerCopy>,
    made: Option<PathBuf>,
    /// The made file is a new one: neither the game nor a mod has a file at its path ([`Builder::is_new`]).
    new: bool,
    /// The copies a made file took the place of ([`Builder::take_copy`]: the file an asset patch applied onto, an
    /// alias's), served again when the made file is dropped ([`Builder::drop_gone`]) and they are still there.
    under: Vec<LayerCopy>,
    /// Its first open is logged: claimed atomically, by the thread that writes the line.
    logged: AtomicBool,
}

impl Clone for Entry {
    fn clone(&self) -> Entry {
        Entry {
            rel: self.rel.clone(),
            is_dir: self.is_dir,
            copies: self.copies.clone(),
            made: self.made.clone(),
            new: self.new,
            under: self.under.clone(),
            logged: AtomicBool::new(self.logged.load(Ordering::Relaxed)),
        }
    }
}

impl Entry {
    fn new(rel: &str) -> Entry {
        Entry {
            rel: rel.to_owned(),
            is_dir: false,
            copies: Vec::new(),
            made: None,
            new: false,
            under: Vec::new(),
            logged: AtomicBool::new(false),
        }
    }
    /// The path as the last layer spells it.
    #[must_use]
    pub fn rel(&self) -> &str {
        &self.rel
    }
    /// Whether it is a folder.
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
    /// Each layer's copy, in the layers' order: the last is served. None for a game file a made file is served for.
    #[must_use]
    pub fn copies(&self) -> &[LayerCopy] {
        &self.copies
    }
    /// The copy served (the last layer's), `None` for a path no layer has.
    #[must_use]
    pub fn top(&self) -> Option<&LayerCopy> {
        self.copies.last()
    }
    /// A file made in `modcache/` served in the copies' place.
    #[must_use]
    pub fn made(&self) -> Option<&Path> {
        self.made.as_deref()
    }
    /// The host file a mod's layers serve for it: the made file, else the top copy; `None` for a folder or a path the
    /// game's own file is served for.
    #[must_use]
    pub fn served(&self) -> Option<&Path> {
        if self.is_dir {
            return None;
        }
        self.made.as_deref().or(self.top().map(|c| c.host.as_path()))
    }
}

/// A path served a host file whatever the layers have.
#[derive(Debug)]
struct Served {
    key: String,
    host: PathBuf,
    whole: bool,
    told: AtomicBool,
}

impl Clone for Served {
    fn clone(&self) -> Served {
        Served {
            key: self.key.clone(),
            host: self.host.clone(),
            whole: self.whole,
            told: AtomicBool::new(self.told.load(Ordering::Relaxed)),
        }
    }
}

/// One table of the layers: every path a layer has, by its key, and the paths served whatever the layers have.
#[derive(Debug, Clone, Default)]
pub struct Table {
    paths: BTreeMap<String, Entry>,
    served: Vec<Served>,
    /// The mods' files a made file may hold something of that its own path's copies do not name: member files, patch
    /// files, pack specs, and whole packs whose changes went into others ([`Builder::made_from`]).
    inputs: Vec<PathBuf>,
    /// The folders an emulator mod's `romfs_ext/<folder>.stub` removes ([`Builder::remove`]), by key, each with the
    /// host path served for every path under it (one that never exists).
    removed_dirs: Vec<(String, PathBuf)>,
}

/// An entry of a folder the layers have and the game's own folder does not ([`Layers::dir_extras`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirExtra {
    /// Its name as the mod spells it.
    pub name: String,
    /// Whether it is a folder.
    pub is_dir: bool,
    /// Its size, as the mod's folder listed it.
    pub size: u64,
}

/// A path whose served file differs between the live table and a rebuilt one ([`Builder::changes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Its key.
    pub key: String,
    /// The path as its last layer spells it (the key when none does).
    pub rel: String,
    /// The host file served before, `None` the game's own.
    pub was: Option<PathBuf>,
    /// The host file served now, `None` the game's own.
    pub now: Option<PathBuf>,
    /// Whether it is a folder now.
    pub is_dir: bool,
    /// A folder an emulator mod's stub takes out or gives back: every path under it is served otherwise, opened or
    /// not, so a reload counts it as a path the game has loaded (the restart note is offered).
    pub whole_folder: bool,
}

/// Why a rebuild could not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LayersError {
    /// Rebuilds are not on: dev mode is off, or `HOS_MODS_WATCH=0`.
    #[error("the layers are not rebuilt while the game runs (dev mode is off)")]
    RebuildsOff,
    /// Another rebuild is under way.
    #[error("a rebuild of the layers is under way")]
    RebuildUnderWay,
}

impl Table {
    /// The path of a key.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.paths.get(key)
    }
    /// Every path, by key in byte order (the C's was its hash table's order).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.paths.iter().map(|(k, e)| (k.as_str(), e))
    }
    /// How many paths.
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }
    /// Whether no layer has any path.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    /// The layers `a` and `b` changed places: every copy keeps its mod, whose number moved (the Mods tab's move).
    pub fn swap_layers(&mut self, a: usize, b: usize) {
        for c in self.paths.values_mut().flat_map(|e| e.copies.iter_mut()) {
            c.layer = if c.layer == a {
                b
            } else if c.layer == b {
                a
            } else {
                c.layer
            };
        }
    }
    fn served_at(&self, key: &str) -> Option<&Served> {
        self.served.iter().find(|s| s.key == key)
    }
}

/// What a path serves, for comparing two tables: the host file (`None` the game's own), and for a mod's own copy its
/// listing's size and last write (an edit in place keeps the name).
#[derive(PartialEq)]
struct ServedFile<'a> {
    host: Option<&'a Path>,
    is_dir: bool,
    size: u64,
    mtime: u64,
}

fn served_of(e: Option<&Entry>) -> ServedFile<'_> {
    let none = ServedFile { host: None, is_dir: false, size: 0, mtime: 0 };
    let Some(e) = e else { return none };
    if let Some(made) = &e.made {
        return ServedFile { host: Some(made), is_dir: e.is_dir, size: 0, mtime: 0 };
    }
    match e.top() {
        Some(t) => ServedFile { host: Some(&t.host), is_dir: e.is_dir, size: t.size, mtime: t.mtime },
        None => none,
    }
}

fn served_same(a: &ServedFile<'_>, b: &ServedFile<'_>) -> bool {
    if a.host.is_none() || b.host.is_none() {
        return a.host == b.host;
    }
    a == b
}

/// A table being built: the start's, or a rebuild's beside the live one.
#[derive(Debug)]
pub struct Builder<'l> {
    layers: &'l Layers,
    table: Table,
    /// The live table a rebuild began from (`None` at the start).
    base: Option<Arc<Table>>,
}

impl Builder<'_> {
    /// Layer `layer`'s copy of a path (`key` from [`key`]). Returns the layer whose file this one takes the place of
    /// (a lower layer's file of the same path, kept under it). A layer's second copy of a path (two spellings in
    /// another case on a case-sensitive file system) replaces its first; a folder and a file of one path, or two
    /// folders: the last layer's alone.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        key: &str,
        host: &Path,
        rel: &str,
        size: u64,
        mtime: u64,
        is_dir: bool,
        layer: usize,
    ) -> Option<usize> {
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel));
        let mut taken = None;
        if let Some(top) = p.copies.last() {
            if top.layer == layer {
                // (the same layer's other spelling of the path: its last, as the walk found it)
                p.copies.pop();
            } else if is_dir || p.is_dir {
                p.copies.clear();
            } else {
                // (kept under the new one, for the merged archives)
                taken = Some(top.layer);
            }
        }
        p.copies.push(LayerCopy { layer, host: host.to_owned(), size, mtime, made: false });
        p.is_dir = is_dir;
        rel.clone_into(&mut p.rel);
        taken
    }

    /// `key` taken out of the RomFS (an emulator mod's `romfs_ext/<path>.stub`): every layer's copy of it, and the game's
    /// own, unserved. A file is served `absent`, a host path that never exists (under a file: the stub's own path and
    /// a name after it), so the game's open of it finds nothing, as on the emulators; a folder (`is_dir`) the same for
    /// every path under it. The game's folder listing still names a removed game file.
    pub fn remove(&mut self, key: &str, rel: &str, absent: &Path, is_dir: bool) {
        if is_dir {
            let prefix = format!("{key}/");
            self.table.paths.retain(|k, _| k != key && !k.starts_with(&prefix));
            self.table.removed_dirs.push((key.to_owned(), absent.to_owned()));
            return;
        }
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel));
        p.copies.clear();
        p.under.clear();
        p.is_dir = false;
        p.made = Some(absent.to_owned());
    }

    /// Layer `layer`'s copy of `key` at `host` taken out (the file an asset patch applies onto, replaced by the made
    /// one: `crate::merge`), and kept under it, to be served again if the made file is dropped. Whether it was there.
    pub fn take_copy(&mut self, key: &str, layer: usize, host: &Path) -> bool {
        let Some(p) = self.table.paths.get_mut(key) else { return false };
        let Some(i) = p.copies.iter().position(|c| c.layer == layer && c.host == host) else { return false };
        let c = p.copies.remove(i);
        p.under.push(c);
        true
    }

    /// Undoes [`Builder::take_copy`]: layer `layer`'s copy of `key` at `host`, kept under it, put back in its place in
    /// the layers' order (a made file that could not be added). Whether it was there.
    pub fn put_back_copy(&mut self, key: &str, layer: usize, host: &Path) -> bool {
        let Some(p) = self.table.paths.get_mut(key) else { return false };
        let Some(i) = p.under.iter().position(|c| c.layer == layer && c.host == host) else { return false };
        let c = p.under.remove(i);
        let at = p.copies.iter().position(|c| c.layer > layer).unwrap_or(p.copies.len());
        p.copies.insert(at, c);
        true
    }

    /// Layer `layer`'s copy of a file made in `modcache/` for it (an asset patch applied, `crate::merge`), put in
    /// its place in the layers' order. A copy the layer has already (a file it ships whole) is kept: `false`. Called
    /// after every file is added, so the copies of the layers above it stay above it.
    pub fn add_made(&mut self, key: &str, rel: &str, layer: usize, host: &Path, size: u64, mtime: u64) -> bool {
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel));
        if p.is_dir || p.copies.iter().any(|c| c.layer == layer) {
            return false;
        }
        let at = p.copies.iter().position(|c| c.layer > layer).unwrap_or(p.copies.len());
        p.copies.insert(at, LayerCopy { layer, host: host.to_owned(), size, mtime, made: true });
        if at + 1 == p.copies.len() {
            rel.clone_into(&mut p.rel);
        }
        true
    }

    /// The path of a key in the table being built.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.table.find(key)
    }

    /// The path of `key`, added with no copy when there is none: a game file a made file is served for.
    pub fn path(&mut self, key: &str, rel: &str) -> &mut Entry {
        self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel))
    }

    /// The path of `key` served from the host file `host` (a file made in `modcache/`) instead of its copies, or from
    /// its copies again (`None`). Nothing when the table has no such path.
    pub fn made(&mut self, key: &str, host: Option<&Path>) {
        if let Some(e) = self.table.paths.get_mut(key) {
            e.made = host.map(Path::to_owned);
        }
    }

    /// Whether the file made for `key` is a new one: `new`, the game has no file at its path (one no mod ships either is
    /// listed in its folder, [`Layers::dir_extras`]).
    pub fn is_new(&mut self, key: &str, new: bool) {
        if let Some(e) = self.table.paths.get_mut(key) {
            e.new = new;
        }
    }

    /// `key` served from `host` whatever the layers have: as it is (`whole`), or with the button prompts' entries
    /// merged into it (the size table). At most [`SERVED_MAX`] paths; one more is ignored, as the C did.
    pub fn serve(&mut self, key: &str, host: &Path, whole: bool) {
        let served = &mut self.table.served;
        if let Some(s) = served.iter_mut().find(|s| s.key == key) {
            host.clone_into(&mut s.host);
            s.whole = whole;
        } else if served.len() < SERVED_MAX {
            served.push(Served { key: key.to_owned(), host: host.to_owned(), whole, told: AtomicBool::new(false) });
        }
    }

    /// The game's resource size table fitted to the files of the table being built ([`restbl::fit`]): the mods'
    /// tables merged into it and every file's entry raised to its size, written to `cache_dir`'s
    /// [`restbl::MERGED_FILE`] and served whole at the game's table's path. Called once every file is added and every
    /// made file is set, before [`Builder::publish`] (at the start and at each rebuild: a merged table the live one
    /// served is dropped first). With nothing to change, or no fit (no game table, it cannot be read, the file cannot
    /// be written), the last mod's own table, when one carries it, is served as any of the layers' files is, the
    /// button prompts' entries merged in (the C's fallback), else the game's own. Logs what it did, as the C did. The
    /// fit, `None` without one.
    pub fn fit_sizes(&mut self, host: &dyn SizeHost, cache_dir: &Path) -> Option<Fit> {
        let t0 = host_sys::time::now_ns();
        self.table.served.retain(|s| !(s.whole && restbl::is_size_table(&s.key)));
        let fit = match restbl::fit(&self.table, host) {
            Ok(Some(fit)) => fit,
            Ok(None) | Err(FitError::NoGameTable) => return None,
            Err(e @ FitError::GameTableUnread(_)) => {
                host_sys::log::info(&format!(
                    "mods: {e}: the last mod's own table is served, if one has it; mod files larger than the game's \
                     may not load"
                ));
                return None;
            }
        };
        let mut served = false;
        if let Some(bytes) = &fit.table {
            let path = restbl::merged_path(cache_dir);
            if host.write_zs(&path, bytes) {
                self.serve(&fit.key, &path, true);
                served = true;
            } else {
                host_sys::log::info(&format!(
                    "mods: cannot write {}: the last mod's own table is served, if one has it",
                    path.display()
                ));
            }
        }
        let ms = (host_sys::time::now_ns() - t0) / 1_000_000;
        host_sys::log::info(&format!(
            "mods: resource size table: {} tables of mods merged ({} entries), {} entries raised for mod files \
             ({} added files estimated), {} for the members of {} packs{}, {ms} ms",
            fit.tables,
            fit.merged,
            fit.raised,
            fit.estimated,
            fit.members,
            fit.packs,
            if served { ", served from modcache" } else { ": the game's fits" },
        ));
        Some(fit)
    }

    /// Layers `a` and `b` change places in the table being built.
    pub fn swap_layers(&mut self, a: usize, b: usize) {
        self.table.swap_layers(a, b);
    }

    /// Every path of the table being built.
    #[must_use]
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// Each path whose served file differs between the live table this rebuild began from and the new one. A mod's
    /// own copy edited in place (the same host path) counts by its size or last write; two folders never count. The
    /// new table's paths come first, then those only the old one has (the game's file again). Empty at the start.
    #[must_use]
    pub fn changes(&self) -> Vec<Change> {
        let Some(base) = &self.base else { return Vec::new() };
        let mut out = Vec::new();
        for (key, p) in &self.table.paths {
            let (a, b) = (served_of(base.find(key)), served_of(Some(p)));
            if served_same(&a, &b) || (a.is_dir && b.is_dir) {
                continue;
            }
            out.push(Change {
                key: key.clone(),
                rel: p.rel.clone(),
                was: a.host.map(Path::to_owned),
                now: b.host.map(Path::to_owned),
                is_dir: b.is_dir,
                whole_folder: false,
            });
        }
        // (a folder a stub takes out, or gives back: every path under it is served otherwise, the game's own files too)
        for (dir, absent) in &self.table.removed_dirs {
            if !base.removed_dirs.iter().any(|(d, a)| d == dir && a == absent) {
                let was = base.find(dir).and_then(Entry::served).map(Path::to_owned);
                out.push(Change {
                    key: dir.clone(),
                    rel: dir.clone(),
                    was,
                    now: Some(absent.clone()),
                    is_dir: true,
                    whole_folder: true,
                });
            }
        }
        for (dir, absent) in &base.removed_dirs {
            if !self.table.removed_dirs.iter().any(|(d, _)| d == dir) {
                out.push(Change {
                    key: dir.clone(),
                    rel: dir.clone(),
                    was: Some(absent.clone()),
                    now: None,
                    is_dir: true,
                    whole_folder: true,
                });
            }
        }
        for (key, p) in &base.paths {
            if self.table.paths.contains_key(key) {
                continue;
            }
            if let Some(was) = served_of(Some(p)).host {
                out.push(Change {
                    key: key.clone(),
                    rel: p.rel.clone(),
                    was: Some(was.to_owned()),
                    now: None,
                    is_dir: false,
                    whole_folder: false,
                });
            }
        }
        out
    }

    /// `key` in the new table as the live table has it: a change held back until the next start (the loader's size
    /// check). Nothing at the start.
    pub fn keep(&mut self, key: &str) {
        let Some(base) = &self.base else { return };
        let was = base.find(key).cloned();
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(key));
        p.copies.clear();
        p.made = None;
        p.under.clear();
        p.is_dir = false;
        // (none before: the game's own file, as a path with no copy and nothing made is)
        if let Some(was) = was {
            p.copies = was.copies;
            p.made = was.made;
            p.new = was.new;
            p.under = was.under;
            p.is_dir = was.is_dir;
            p.rel = was.rel;
        }
    }

    /// `key` served as the game's own file: what a held change leaves when the file served before must not stay (its
    /// mod left). The start's size table fits the game's own.
    pub fn drop_to_game(&mut self, key: &str) {
        if let Some(p) = self.table.paths.get_mut(key) {
            p.copies.clear();
            p.under.clear();
            p.made = None;
            p.is_dir = false;
        }
    }

    /// A mod's file the made files are made with, which their own paths' copies do not name.
    pub fn made_from(&mut self, host: &Path) {
        self.table.inputs.push(host.to_owned());
    }

    /// The new table made the live one again, but for the files `gone` says are no more: a path served one is the
    /// game's own. When a file a made file may be made of is gone, every made file is the game's own too: which made
    /// file holds what of it is not kept. What changed with it ([`Builder::changes`]): what a rebuild that cannot read
    /// the mods again leaves when files of theirs were removed. Nothing at the start.
    pub fn drop_gone(&mut self, gone: impl Fn(&Path) -> bool) -> Vec<Change> {
        let Some(base) = &self.base else { return Vec::new() };
        self.table = Table::clone(base);
        self.table.served.retain(|s| !gone(&s.host));
        // (a folder's stub gone: the folder is served again; its absent path is under the stub's own)
        self.table.removed_dirs.retain(|(_, absent)| !absent.parent().is_some_and(&gone));
        let made_lost = self.table.inputs.iter().any(|p| gone(p))
            || self.table.paths.values().any(|p| p.made.is_some() && p.copies.iter().any(|c| gone(&c.host)));
        for p in self.table.paths.values_mut() {
            if (made_lost && (p.made.is_some() || p.copies.iter().any(|c| c.made)))
                || p.made.as_deref().or(p.copies.last().map(|c| c.host.as_path())).is_some_and(&gone)
            {
                // (a copy a made file took the place of, still there, is served again in its layer's place: an alias's
                // copy whose asset patch was removed is served as it is, not lost until the next start. The files the
                // mods ship whole that are still there stay beside it, so a higher one that was served stays served)
                if p.under.is_empty() {
                    p.copies.clear();
                } else {
                    let mut kept: Vec<LayerCopy> =
                        std::mem::take(&mut p.copies).into_iter().filter(|c| !c.made && !gone(&c.host)).collect();
                    for c in std::mem::take(&mut p.under).into_iter().filter(|c| !gone(&c.host)) {
                        let at = kept.iter().position(|k| k.layer > c.layer).unwrap_or(kept.len());
                        kept.insert(at, c);
                    }
                    p.copies = kept;
                }
                p.made = None;
                p.is_dir = false;
            }
        }
        self.changes()
    }

    /// The new table live in the old one's place. The old one is freed once the last open holding it is done.
    pub fn publish(mut self) {
        let table = Arc::new(std::mem::take(&mut self.table));
        let mut live = self.layers.live.write().unwrap_or_else(PoisonError::into_inner);
        *live = Some(table);
        self.layers.published.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for Builder<'_> {
    /// A rebuild dropped without publishing is abandoned: the live table stays, and another rebuild may begin.
    fn drop(&mut self) {
        if self.base.is_some() {
            self.layers.rebuilding.store(false, Ordering::Release);
        }
    }
}

/// The paths opened since the start: open addressing, a slot taken by one compare-and-swap, so opens on many threads
/// never wait for each other.
struct Opens {
    /// A key's hash with its low bit set; 0 empty.
    slots: [AtomicU64; OPENS_CAP],
    n: AtomicU32,
    full: AtomicBool,
}

impl Opens {
    const fn new() -> Opens {
        Opens { slots: [const { AtomicU64::new(0) }; OPENS_CAP], n: AtomicU32::new(0), full: AtomicBool::new(false) }
    }

    fn probes(h: u64) -> impl Iterator<Item = usize> {
        let start = h as usize & (OPENS_CAP - 1);
        (0..OPENS_CAP).map(move |k| (start + k) & (OPENS_CAP - 1))
    }

    fn note(&self, key: &str) {
        let h = key_hash(key) | 1;
        for i in Self::probes(h) {
            let was = self.slots[i].load(Ordering::Relaxed);
            if was == h {
                return;
            }
            if was != 0 {
                continue;
            }
            if self.n.load(Ordering::Relaxed) >= OPENS_MOST {
                break;
            }
            match self.slots[i].compare_exchange(0, h, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => {
                    self.n.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                // (another thread noted the same path in this slot first)
                Err(now) if now == h => return,
                Err(_) => {}
            }
        }
        self.full.store(true, Ordering::Relaxed);
    }

    fn has(&self, key: &str) -> bool {
        if self.full.load(Ordering::Relaxed) {
            return true;
        }
        let h = key_hash(key) | 1;
        for i in Self::probes(h) {
            let at = self.slots[i].load(Ordering::Relaxed);
            if at == h {
                return true;
            }
            if at == 0 {
                return false;
            }
        }
        false
    }
}

/// The RomFS layers as the game is served them: the published table and what the opens share.
///
/// The game has one, [`LAYERS`]; tests make their own.
pub struct Layers {
    /// The live table (`None`: no mod has any file yet, every open the game's own).
    live: RwLock<Option<Arc<Table>>>,
    /// Tables made live so far ([`Layers::published`]): changed with `live` under its write lock.
    published: AtomicU64,
    /// Rebuilds are allowed (dev mode), and opens are noted for the restart note.
    rebuilds: AtomicBool,
    /// A rebuild's [`Builder`] is out.
    rebuilding: AtomicBool,
    /// First opens logged so far ([`OPEN_LINES`] at most).
    logged: AtomicU32,
    opens: Opens,
    texts: OnceLock<Texts>,
    /// The live table's [`Layers::fingerprint`], made once a table (its table held weakly: a freed table's
    /// allocation is never another's while it is held).
    print: Mutex<Option<(std::sync::Weak<Table>, u64)>>,
}

impl std::fmt::Debug for Layers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layers").field("live", &self.live).field("rebuilds", &self.rebuilds).finish_non_exhaustive()
    }
}

/// The game's RomFS layers: the one shared instance (the host's file opens reach it from every game thread through
/// `game.h`). It holds only the published table and the opens' shared notes; the loader in `api` owns what builds it.
pub static LAYERS: Layers = Layers::new();

/// A reader's hold of one table, for several lookups in the same table (the C's `romfs_hold`; not noted as opens).
#[derive(Debug)]
pub struct Held<'l> {
    layers: &'l Layers,
    table: Arc<Table>,
}

impl Held<'_> {
    /// [`Layers::resolve`] in the table held, without noting the open.
    #[must_use]
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        self.layers.resolve_in(&self.table, rel, false)
    }
    /// The table held.
    #[must_use]
    pub fn table(&self) -> &Table {
        &self.table
    }
}

impl Default for Layers {
    fn default() -> Layers {
        Layers::new()
    }
}

impl Layers {
    /// Layers with no table: every open the game's own.
    #[must_use]
    pub const fn new() -> Layers {
        Layers {
            live: RwLock::new(None),
            published: AtomicU64::new(0),
            rebuilds: AtomicBool::new(false),
            rebuilding: AtomicBool::new(false),
            logged: AtomicU32::new(0),
            opens: Opens::new(),
            texts: OnceLock::new(),
            print: Mutex::new(None),
        }
    }

    /// What the live table serves, as one number: each path's key and, for each layer's copy, its mod's number, its
    /// file, size and last write, and a made file's (its size and last write read once). It changes when a mod's
    /// file, a made file (content, an asset patch) or the mods' order changes what is served; made once a table (a
    /// rebuild's table is another). 0 with no table.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let table = self.live();
        let mut g = self.print.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((weak, print)) = g.as_ref()
            && std::sync::Weak::ptr_eq(weak, &Arc::downgrade(&table))
        {
            return *print;
        }
        let print = table_print(&table);
        *g = Some((Arc::downgrade(&table), print));
        print
    }

    /// How many tables were made live so far (a publish, a swap of layers): read under the live table's lock, so it
    /// changes with the table, never before or after it. Unlike [`Layers::fingerprint`] it never comes back to an
    /// earlier value: a reader that finds it the same before and after a read read one table.
    #[must_use]
    pub fn published(&self) -> u64 {
        let _live = self.live.read().unwrap_or_else(PoisonError::into_inner);
        self.published.load(Ordering::Relaxed)
    }

    /// The start's builder: an empty table, published with [`Builder::publish`] before the game's first open.
    #[must_use]
    pub fn builder(&self) -> Builder<'_> {
        Builder { layers: self, table: Table::default(), base: None }
    }

    /// Rebuilds allowed from now on, and the game's opens noted for the restart note: before the game's first
    /// open (the C's `romfs_counted`). Without it no table is replaced while the game runs.
    pub fn enable_rebuilds(&self) {
        self.rebuilds.store(true, Ordering::SeqCst);
    }

    /// The same once the game runs (a game that started with no mods and got its first ones): always `true` here.
    ///
    /// The C refused (0) when the start's table was not empty, since a reader that had entered without counting itself
    /// might still hold it; with the table behind an `Arc` no reader can hold a freed table, so nothing is refused.
    pub fn enable_rebuilds_late(&self) -> bool {
        self.enable_rebuilds();
        true
    }

    /// A rebuild: a new, empty table beside the live one, which stays as it is until [`Builder::publish`]. The paths
    /// served whatever the layers have (the size table) carry over. Refused while rebuilds are off or another rebuild
    /// is under way.
    pub fn rebuild(&self) -> Result<Builder<'_>, LayersError> {
        if !self.rebuilds.load(Ordering::SeqCst) {
            return Err(LayersError::RebuildsOff);
        }
        if self.rebuilding.swap(true, Ordering::AcqRel) {
            return Err(LayersError::RebuildUnderWay);
        }
        let base = self.live();
        let table =
            Table { paths: BTreeMap::new(), served: base.served.clone(), inputs: Vec::new(), removed_dirs: Vec::new() };
        Ok(Builder { layers: self, table, base: Some(base) })
    }

    /// The live table (an empty one when none is published).
    #[must_use]
    pub fn live(&self) -> Arc<Table> {
        self.live.read().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
    }

    /// A hold of the live table, for several lookups in it.
    #[must_use]
    pub fn hold(&self) -> Held<'_> {
        Held { layers: self, table: self.live() }
    }

    /// Layers `a` and `b` change places in the live table (the Mods tab's move after the start; the loader rebuilds
    /// nothing while the list's order is not the start's): a copy of it, changed, published.
    pub fn swap_layers(&self, a: usize, b: usize) {
        let mut table = (*self.live()).clone();
        table.swap_layers(a, b);
        let mut live = self.live.write().unwrap_or_else(PoisonError::into_inner);
        *live = Some(Arc::new(table));
        self.published.fetch_add(1, Ordering::Relaxed);
    }

    /// The texts reworded for the PC, read from the host once.
    pub fn texts(&self) -> &Texts {
        self.texts.get_or_init(Texts::from_host)
    }

    /// The host file for a RomFS path ("UI/x.zs", no mount, no leading slash), `None` for the game's own: what the
    /// game's opens ask. While rebuilds are on, the open is noted for the restart note.
    ///
    /// In order: a resource held by the startup Guide; a path served whatever the layers have (as it is, or with the
    /// button prompts' entries merged in);
    /// else a mod's file of the path (made of the copies, or the last layer's), the button prompts' entries merged
    /// into it when it is the size table; else, for a path no mod has, the button prompts' own files and the texts
    /// reworded for the PC. Each mod file's first open is logged, [`OPEN_LINES`] at most in all.
    #[must_use]
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        let note = self.rebuilds.load(Ordering::SeqCst);
        self.resolve_in(&self.live(), rel, note)
    }

    fn resolve_in(&self, t: &Table, rel: &str, note: bool) -> Option<PathBuf> {
        let key = key(rel);
        if note {
            self.opens.note(&key);
        }
        if let Some(startup) = host_sys::prompts::startup_file(&key) {
            return Some(startup);
        }
        if let Some((_, absent)) = t.removed_dirs.iter().find(|(d, _)| under_or_at(&key, d)) {
            return Some(absent.clone());
        }
        if let Some(s) = t.served_at(&key) {
            if s.whole {
                // (the size table made from the final files: the prompts' entries are in it)
                if !s.told.swap(true, Ordering::Relaxed) {
                    host_sys::log::info(&format!("mods: {rel} <- {} (merged)", s.host.display()));
                }
                return Some(s.host.clone());
            }
            // (none made: the last mod's own table, the prompts' merged in)
            let merged = host_sys::prompts::romfs(&key, Some(&s.host));
            if !s.told.swap(true, Ordering::Relaxed) {
                let how = if merged.is_some() { " (with the button prompts' sizes merged in)" } else { "" };
                host_sys::log::info(&format!("mods: {rel} <- {}{how}", s.host.display()));
            }
            return Some(merged.unwrap_or_else(|| s.host.clone()));
        }
        let Some((p, host)) = t.find(&key).and_then(|p| p.served().map(|h| (p, h))) else {
            return host_sys::prompts::romfs(&key, None).or_else(|| self.texts().file(&key, None));
        };
        // (the size table: the prompts' entries merged in)
        let merged = host_sys::prompts::romfs(&key, Some(host));
        // (claimed before it is written: the game's threads and content.read's reader open the same paths at once)
        if !p.logged.swap(true, Ordering::Relaxed) && self.logged.fetch_add(1, Ordering::Relaxed) < OPEN_LINES {
            let how = if merged.is_some() {
                " (with the button prompts' sizes merged in)"
            } else if p.made.is_some() {
                " (made of the mods' copies)"
            } else {
                ""
            };
            host_sys::log::info(&format!("mods: {rel} <- {}{how}", host.display()));
        }
        Some(merged.unwrap_or_else(|| host.to_owned()))
    }

    /// The layers' file for this exact RomFS path, before the button prompts' replacements (what the prompts build
    /// on): a path served whatever the layers have only when the prompts may merge theirs into it.
    #[must_use]
    pub fn file(&self, rel: &str) -> Option<PathBuf> {
        let key = key(rel);
        let t = self.live();
        if let Some(s) = t.served_at(&key) {
            return (!s.whole).then(|| s.host.clone());
        }
        t.find(&key).and_then(Entry::served).map(Path::to_owned)
    }

    /// Whether any of these files is replaced, as seen in one published layer table.
    pub fn replaces_any<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> bool {
        let layers = self.live();
        paths.into_iter().any(|rel| {
            let key = key(rel);
            layers.served_at(&key).is_some() || layers.find(&key).and_then(Entry::served).is_some()
        })
    }

    /// Listing a RomFS folder: each entry directly in it that the layers have and the game's own folder (`base_dir`, a
    /// host folder; `None` when there is none) does not, by the name its mod spells it: a mod's file or folder, a file
    /// made at a path of its own, and the folder such a file is in. A game file a made file is served for is not one:
    /// the game's folder lists it. In key order.
    #[must_use]
    pub fn dir_extras(&self, rel: &str, base_dir: Option<&Path>) -> Vec<DirExtra> {
        let t = self.live();
        let mut prefix = key(rel);
        while prefix.ends_with('/') {
            prefix.pop();
        }
        let depth = if prefix.is_empty() { 0 } else { prefix.split('/').count() };
        let mut out: Vec<DirExtra> = Vec::new();
        // (the folders of new files, which no mod's folder is: each once, by key)
        let mut folders: BTreeMap<&str, String> = BTreeMap::new();
        for (k, p) in t.iter() {
            let made = p.made().filter(|_| p.new && p.top().is_none());
            if p.top().is_none() && made.is_none() {
                continue;
            }
            let name = if prefix.is_empty() {
                k
            } else {
                match k.strip_prefix(prefix.as_str()).and_then(|r| r.strip_prefix('/')) {
                    Some(r) => r,
                    None => continue,
                }
            };
            if name.is_empty() {
                continue;
            }
            if let Some((folder, _)) = name.split_once('/') {
                if made.is_some()
                    && let Some(real) = p.rel.split(['/', '\\']).filter(|s| !s.is_empty()).nth(depth)
                {
                    folders.entry(folder).or_insert_with(|| real.to_owned());
                }
                continue;
            }
            // (the name as the mod spells it: the path's last part, never a made file's name in modcache/)
            let real = p.rel.rsplit('/').next().unwrap_or(&p.rel).to_owned();
            let size = match made {
                Some(file) => std::fs::metadata(file).map_or(0, |m| m.len()),
                None => p.top().map_or(0, |t| t.size),
            };
            out.push(DirExtra { name: real, is_dir: p.is_dir, size });
        }
        for real in folders.into_values() {
            if !out.iter().any(|e| e.name.eq_ignore_ascii_case(&real)) {
                out.push(DirExtra { name: real, is_dir: true, size: 0 });
            }
        }
        out.retain(|e| !base_dir.is_some_and(|d| d.join(&e.name).exists()));
        out
    }

    /// Whether the game opened the path (`key` from [`key`]) since the start, noted at each open while rebuilds are on.
    /// `true` also when more paths were opened than are noted (a restart said too often, never one missed). Any thread.
    #[must_use]
    pub fn opened(&self, key: &str) -> bool {
        self.opens.has(key)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_run_of_slashes_keys_as_one() {
        assert_eq!(super::key("Voice/Resource//Stream/X.bwav"), "voice/resource/stream/x.bwav");
        assert_eq!(super::key("Voice\\\\Resource/\\Stream/x.bwav"), "voice/resource/stream/x.bwav");
        assert_eq!(super::key("UI/x.zs"), "ui/x.zs");
    }

    use super::*;

    fn add(b: &mut Builder<'_>, rel: &str, host: &str, layer: usize) -> Option<usize> {
        b.add(&key(rel), Path::new(host), rel, 1, 0, false, layer)
    }

    #[test]
    fn the_keys_and_the_fingerprint_hash_stay_fnv_1a() {
        assert_eq!(key_hash("pack/actor/a.pack.zs"), 0x7e11_4e4b_a603_abb6);
        let layers = Layers::new();
        let mut b = layers.builder();
        add(&mut b, "x", "/m/x", 1);
        assert_eq!(table_print(b.table()), 0x9de1_79f4_b6e6_12f1);
    }

    #[test]
    fn keys_are_lower_case_with_slashes() {
        assert_eq!(key("UI\\Tex/A.ZS"), "ui/tex/a.zs");
    }

    #[test]
    fn the_last_layer_wins_and_keeps_the_others() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        assert_eq!(add(&mut b, "Pack/A.pack", "/m0/A.pack", 0), None);
        assert_eq!(add(&mut b, "Pack/a.pack", "/m1/a.pack", 1), Some(0), "takes mod 0's place");
        assert_eq!(add(&mut b, "Pack/A.PACK", "/m1/A.PACK", 1), None, "the same layer's other spelling");
        let e = b.find("pack/a.pack").unwrap();
        assert_eq!(e.copies().iter().map(|c| c.layer).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(e.rel(), "Pack/A.PACK");
        b.publish();
        assert_eq!(layers.resolve("pack/A.pack"), Some(PathBuf::from("/m1/A.PACK")));
        assert_eq!(layers.resolve("Pack/B.pack"), None, "the game's own");
        assert_eq!(layers.file("Pack/A.pack"), Some(PathBuf::from("/m1/A.PACK")));
    }

    /// A copy taken out for a made file (`take_copy`) and put back (`put_back_copy`, when the made file is not added)
    /// is in its place in the layers' order again, and served as before.
    #[test]
    fn a_copy_put_back_is_in_its_place_again() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        for layer in 0..3 {
            add(&mut b, "Made/A.bin", &format!("/m{layer}/A.bin"), layer);
        }
        let layers_of =
            |b: &Builder<'_>| b.find("made/a.bin").unwrap().copies().iter().map(|c| c.layer).collect::<Vec<_>>();
        assert!(b.take_copy("made/a.bin", 1, Path::new("/m1/A.bin")));
        assert_eq!(layers_of(&b), [0, 2]);
        assert!(!b.put_back_copy("made/a.bin", 1, Path::new("/m0/A.bin")), "not the copy taken");
        assert!(b.put_back_copy("made/a.bin", 1, Path::new("/m1/A.bin")));
        assert_eq!(layers_of(&b), [0, 1, 2]);
        assert!(!b.put_back_copy("made/a.bin", 1, Path::new("/m1/A.bin")), "once");
        b.publish();
        assert_eq!(layers.resolve("Made/A.bin"), Some(PathBuf::from("/m2/A.bin")));
    }

    #[test]
    fn the_fingerprint_is_kept_for_a_table_and_changes_with_what_it_serves() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let none = layers.fingerprint();
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m0/A.pack", 0);
        b.publish();
        let one = layers.fingerprint();
        assert_ne!(one, none);
        assert_eq!(layers.fingerprint(), one, "the same table");
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m1/A.pack", 0);
        b.publish();
        assert_ne!(layers.fingerprint(), one, "another mod's file served");
    }

    /// A reader that compares what it read under by the fingerprint can take a table that came and went during its
    /// read for the one before (A, B, then A again: the same print). The publish count grows with every table made
    /// live, the same files or not, so a count the same before and after a read is one table read.
    #[test]
    fn the_publish_count_grows_with_every_table_made_live() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let none = layers.published();
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m0/A.pack", 0);
        b.publish();
        let (one, print) = (layers.published(), layers.fingerprint());
        assert_ne!(one, none);
        assert_eq!(layers.published(), one, "the same table");
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m0/A.pack", 0);
        b.publish();
        assert_eq!(layers.fingerprint(), print, "the same files served");
        assert_ne!(layers.published(), one, "another table");
        let two = layers.published();
        layers.swap_layers(0, 0);
        assert_ne!(layers.published(), two, "a swap's table");
    }

    #[test]
    fn a_folder_and_a_file_keep_the_last_alone() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "X", "/m0/X", 0);
        assert_eq!(b.add("x", Path::new("/m1/X"), "X", 0, 0, true, 1), None);
        assert_eq!(b.find("x").unwrap().copies().len(), 1);
        assert!(b.find("x").unwrap().served().is_none(), "a folder serves no file");
    }

    #[test]
    fn made_files_and_served_paths() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m0/A.pack", 0);
        b.made("pack/a.pack", Some(Path::new("/cache/merged")));
        b.serve("sys/sizes.zs", Path::new("/cache/sizes"), true);
        b.serve("sys/other.zs", Path::new("/m0/other"), false);
        for i in 0..SERVED_MAX {
            b.serve(&format!("more/{i}"), Path::new("/x"), true);
        }
        assert_eq!(b.table().served.len(), SERVED_MAX, "one more is ignored");
        b.publish();
        assert_eq!(layers.resolve("Pack/A.pack"), Some(PathBuf::from("/cache/merged")));
        assert_eq!(layers.resolve("Sys/Sizes.zs"), Some(PathBuf::from("/cache/sizes")));
        assert_eq!(layers.file("sys/sizes.zs"), None, "a whole size table is not the prompts' to build on");
        assert_eq!(layers.file("sys/other.zs"), Some(PathBuf::from("/m0/other")));
        let lines = host_sys::fake::log_lines();
        assert!(lines.iter().any(|(_, l)| l == "mods: Pack/A.pack <- /cache/merged (made of the mods' copies)"));
        assert!(lines.iter().any(|(_, l)| l == "mods: Sys/Sizes.zs <- /cache/sizes (merged)"));
        let _ = layers.resolve("Pack/A.pack");
        assert_eq!(host_sys::fake::log_lines().len(), lines.len(), "a path's first open alone is logged");
    }

    #[test]
    fn rebuilds_compare_keep_and_publish() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/m0/a", 0);
        add(&mut b, "b", "/m0/b", 0);
        add(&mut b, "gone", "/m0/gone", 0);
        b.publish();
        assert_eq!(layers.rebuild().unwrap_err(), LayersError::RebuildsOff);
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        assert_eq!(layers.rebuild().unwrap_err(), LayersError::RebuildUnderWay);
        add(&mut r, "a", "/m0/a", 0);
        add(&mut r, "b", "/m1/b", 1);
        add(&mut r, "new", "/m1/new", 1);
        let changes = r.changes();
        let keys: Vec<_> = changes.iter().map(|c| (c.key.as_str(), c.now.is_some())).collect();
        assert_eq!(keys, [("b", true), ("new", true), ("gone", false)]);
        r.keep("b");
        assert_eq!(r.find("b").unwrap().top().unwrap().host, PathBuf::from("/m0/b"), "held back");
        r.publish();
        assert_eq!(layers.resolve("new"), Some(PathBuf::from("/m1/new")));
        assert_eq!(layers.resolve("gone"), None);
        assert!(layers.rebuild().is_ok(), "the rebuild is over once published");
    }

    #[test]
    fn an_abandoned_rebuild_leaves_the_live_table() {
        let layers = Box::new(Layers::new());
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        add(&mut r, "a", "/m0/a", 0);
        drop(r);
        assert!(layers.live().is_empty());
        assert!(layers.rebuild().is_ok());
    }

    #[test]
    fn a_held_table_outlives_a_publish() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/old", 0);
        b.publish();
        let held = layers.hold();
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        add(&mut r, "a", "/new", 0);
        r.publish();
        assert_eq!(held.resolve("a"), Some(PathBuf::from("/old")));
        assert_eq!(layers.resolve("a"), Some(PathBuf::from("/new")));
    }

    #[test]
    fn the_fitted_size_table_is_served_whole() {
        use crate::restbl::tests::{FakeSizes, GAME_TABLE, table};
        host_sys::fake::reset();
        let mut h = FakeSizes { table: Some(GAME_TABLE.to_owned()), ..FakeSizes::default() };
        h.game.insert(GAME_TABLE.to_owned(), table(&[("Model/A.bfres", 3000)], &[], 160));
        h.game.insert("Model/A.bfres.zs".to_owned(), vec![0; 1000]);
        h.host.insert(PathBuf::from("/m0/A.bfres.zs"), vec![0; 2000]);
        h.host.insert(PathBuf::from("/m0/sizes.zs"), table(&[("Sound/B.bars", 9)], &[], 160));
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        b.add(&key("Model/A.bfres.zs"), Path::new("/m0/A.bfres.zs"), "Model/A.bfres.zs", 2000, 0, false, 0);
        b.add(&key(GAME_TABLE), Path::new("/m0/sizes.zs"), GAME_TABLE, 9, 0, false, 0);
        let fit = b.fit_sizes(&h, Path::new("/g/modcache")).unwrap();
        assert_eq!((fit.merged, fit.raised), (1, 1));
        b.publish();
        let merged = PathBuf::from("/g/modcache/rsizetable.zs");
        assert_eq!(layers.resolve(GAME_TABLE), Some(merged.clone()), "the merged table, not the mod's");
        assert_eq!(layers.file(GAME_TABLE), None, "the prompts do not build on a whole table");
        let written = h.written.borrow();
        assert_eq!(written[0].0, merged);
        let t = crate::restbl::Restbl::parse(&written[0].1).unwrap();
        assert_eq!((t.get("Model/A.bfres"), t.get("Sound/B.bars")), (Some(6016), Some(9)));
        assert!(host_sys::fake::log_lines().iter().any(|(_, l)| l.contains("served from modcache")));
    }

    #[test]
    fn a_rebuild_that_fits_drops_the_merged_table() {
        use crate::restbl::tests::{FakeSizes, GAME_TABLE, table};
        let mut h = FakeSizes { table: Some(GAME_TABLE.to_owned()), ..FakeSizes::default() };
        h.game.insert(GAME_TABLE.to_owned(), table(&[("A", 10)], &[], 160));
        h.host.insert(PathBuf::from("/m0/New.bfres"), vec![0; 1]);
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        b.add(&key("New.bfres"), Path::new("/m0/New.bfres"), "New.bfres", 1, 0, false, 0);
        assert!(b.fit_sizes(&h, Path::new("/c")).unwrap().table.is_some());
        b.publish();
        assert!(layers.resolve(GAME_TABLE).is_some());
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        // (the mod gone: nothing to fit, the game's own table again)
        h.game.insert("New.bfres".to_owned(), vec![0; 1]);
        r.add(&key("New.bfres"), Path::new("/m0/New.bfres"), "New.bfres", 1, 0, false, 0);
        assert_eq!(r.fit_sizes(&h, Path::new("/c")).unwrap().table, None);
        r.publish();
        assert_eq!(layers.resolve(GAME_TABLE), None);
    }

    #[test]
    fn swaps_layers() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/m0/a", 0);
        add(&mut b, "b", "/m1/b", 1);
        b.publish();
        layers.swap_layers(0, 1);
        let t = layers.live();
        assert_eq!(t.find("a").unwrap().top().unwrap().layer, 1);
        assert_eq!(t.find("b").unwrap().top().unwrap().layer, 0);
    }

    #[test]
    fn finds_replaced_resources_without_copying_the_host_path() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        let deep = format!("/mods/{}/révision/UI/layout.blarc", "part/".repeat(70));
        add(&mut b, "ui/layout.blarc", &deep, 0);
        b.publish();
        assert!(layers.replaces_any(["Mals/USen.sarc.zs", "UI/Layout.blarc"]));
        assert!(!layers.replaces_any(["Mals/USen.sarc.zs", "UI/Another.blarc"]));
    }

    #[test]
    fn lists_a_folders_extras() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "UI/New.zs", "/m0/romfs/UI/New.zs", 0);
        add(&mut b, "UI/Deep/x.zs", "/m0/romfs/UI/Deep/x.zs", 0);
        b.add("ui/deep", Path::new("/m0/romfs/UI/Deep"), "UI/Deep", 0, 0, true, 0);
        add(&mut b, "Top.zs", "/m0/romfs/Top.zs", 0);
        b.path("ui/made.zs", "UI/Made.zs");
        b.made("ui/made.zs", Some(Path::new("/cache/m")));
        b.publish();
        let names: Vec<_> = layers.dir_extras("UI/", None).into_iter().map(|e| (e.name, e.is_dir)).collect();
        assert_eq!(names, [("Deep".to_owned(), true), ("New.zs".to_owned(), false)]);
        let root: Vec<_> = layers.dir_extras("", None).into_iter().map(|e| e.name).collect();
        assert_eq!(root, ["Top.zs"]);
    }

    #[test]
    fn lists_new_made_files_and_the_folders_only_they_are_in() {
        // (no mod's folder holds them, so none of the folders on the way is an entry of its own)
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "UI/Deep/x.zs", "/m0/romfs/UI/Deep/x.zs", 0);
        b.add("ui/deep", Path::new("/m0/romfs/UI/Deep"), "UI/Deep", 0, 0, true, 0);
        for (rel, made) in [("UI/Deep/y.zs", true), ("UI/Fresh/z.zs", true), ("UI/Gone.zs", false)] {
            b.path(&key(rel), rel);
            b.made(&key(rel), made.then_some(Path::new("/cache/n")));
            b.is_new(&key(rel), true);
        }
        b.publish();
        let listed = |dir: &str| -> Vec<(String, bool)> {
            layers.dir_extras(dir, None).into_iter().map(|e| (e.name, e.is_dir)).collect()
        };
        assert_eq!(listed("UI/"), [("Deep".to_owned(), true), ("Fresh".to_owned(), true)], "Gone was not made");
        assert_eq!(listed("ui/deep"), [("x.zs".to_owned(), false), ("y.zs".to_owned(), false)]);
        assert_eq!(listed(""), [("UI".to_owned(), true)], "a caller drops the folders the game has");
    }

    #[test]
    fn notes_the_opens_while_rebuilds_are_on() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let _ = layers.resolve("A/b");
        assert!(!layers.opened("a/b"), "not noted while rebuilds are off");
        layers.enable_rebuilds();
        let _ = layers.resolve("A/b");
        assert!(layers.opened("a/b"));
        assert!(!layers.opened("a/c"));
    }

    #[test]
    fn a_full_set_says_every_path_was_opened() {
        let layers = Box::new(Layers::new());
        for i in 0..=OPENS_MOST {
            layers.opens.note(&format!("p/{i}"));
        }
        assert!(layers.opened("never/opened"));
    }
}
