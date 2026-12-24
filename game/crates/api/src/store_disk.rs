//! A profile's mods from sources, read from the builder's mod store (docs/dev/reference/mod-store.md) through the same
//! [`Disk`] as every other mod: [`StoreDisk`] lays a version's record over a folder of its own under the store,
//! `<store>/@pin/<id>/<version>/<hash>/` (id and version hex-encoded), which is in no disk. The loader names a pin's
//! folder ([`pin_dir`]) for each `{"id", "version", "hash"}` entry of the profile; the store's records and blobs do the
//! rest: a read is the blob's bytes ([`mod_store::ModFiles::read`]), a RomFS layer serves the blob itself
//! ([`Disk::host_path`]), and a pin whose record is not whole, or holds another content hash, is no folder at all.
//!
//! The game only reads the store: installs, the records' last use and the collection are the builder's. Everything
//! else goes to the disk under it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mod_store::{ModFiles as _, PinState, RecordFiles, Store};

use crate::disk::{Disk, DiskError, EditLock, Entry, EntryKind, Locking, rel_ok};

/// The environment switch naming the store's folder (`<cache>/mods`), set by the builder that starts the game.
pub const SWITCH: &str = code_mods::STORE_SWITCH;

/// The folder a profile's pin is read at under the store, and whether a path is in one (`code_mods`: the builder's
/// reading of the same pins).
pub use code_mods::{is_pin, pin_dir};

/// A pin's key: id, version, content hash.
type Pin = (String, String, String);

/// A [`Disk`] that reads pins of the mod store at `store` through their records, and everything else from `inner`.
pub struct StoreDisk {
    inner: Arc<dyn Disk>,
    store: Store,
    root: PathBuf,
    open: Mutex<HashMap<Pin, Option<Arc<RecordFiles>>>>,
}

/// Where a path under the pins' folder is: the pin's files and the path inside the mod (`""` its root).
struct At {
    files: Arc<RecordFiles>,
    rel: String,
}

impl StoreDisk {
    /// `inner` with the store at `store` (`<cache>/mods`) laid over it.
    pub fn new(inner: Arc<dyn Disk>, store: &Path) -> Self {
        Self { inner, store: Store::at(store), root: store.to_path_buf(), open: Mutex::new(HashMap::new()) }
    }

    /// The pin's files, opened once: `None` when the store has no whole record of it with that content hash.
    fn files(&self, pin: &Pin) -> Option<Arc<RecordFiles>> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(f) = open.get(pin) {
            return f.clone();
        }
        let (id, version, hash) = pin;
        let files = match self.store.check_pin(id, version, hash) {
            Ok(PinState::Ready(_)) => self.store.open(id, version).ok().filter(|f| f.hash() == hash).map(Arc::new),
            Ok(state) => {
                let why = match state {
                    PinState::NoRecord => "not in the store",
                    PinState::OtherHash(_) => "the store holds another content hash for it",
                    PinState::MissingBlobs { .. } => "some of its files are missing from the store",
                    PinState::Ready(_) => "",
                };
                host_sys::log::info(&format!("mods: {id} {version}: {why}: the builder fetches it again at Play"));
                None
            }
            Err(e) => {
                host_sys::log::info(&format!("mods: {id} {version}: the store cannot be read ({e})"));
                None
            }
        };
        open.insert(pin.clone(), files.clone());
        files
    }

    /// `path` under the pins' folder: `Some(Err)` for a path there that names no file or folder of a pin.
    fn at(&self, path: &Path) -> Option<Result<At, DiskError>> {
        if !is_pin(&self.root, path) {
            return None;
        }
        let Some((pin, rest)) = code_mods::pin_of(&self.root, path) else { return Some(Err(DiskError::Missing)) };
        let Some(files) = self.files(&pin) else { return Some(Err(DiskError::Missing)) };
        Some(Ok(At { files, rel: rest.join("/") }))
    }
}

impl At {
    fn kind(&self) -> Option<EntryKind> {
        if self.rel.is_empty() {
            return Some(EntryKind::Dir);
        }
        if self.files.has(&self.rel) {
            return Some(EntryKind::File);
        }
        let dir = format!("{}/", self.rel);
        self.files.files().iter().any(|f| f.path.starts_with(&dir)).then_some(EntryKind::Dir)
    }

    fn read(&self, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        if !self.files.has(rel) {
            return Err(if self.with(rel).kind().is_some() { DiskError::NotAFile } else { DiskError::Missing });
        }
        let max = u64::try_from(limit).unwrap_or(u64::MAX);
        if self.files.files().iter().any(|f| f.path == rel && f.size > max) {
            return Err(DiskError::TooLarge(limit));
        }
        self.files.read(rel, max).map_err(|e| DiskError::Io(e.to_string()))
    }

    fn with(&self, rel: &str) -> At {
        At { files: Arc::clone(&self.files), rel: rel.to_owned() }
    }

    fn join(&self, rel: &str) -> String {
        if self.rel.is_empty() { rel.to_owned() } else { format!("{}/{rel}", self.rel) }
    }
}

impl Disk for StoreDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        match self.at(path) {
            None => self.inner.read(path, limit),
            Some(at) => {
                let at = at?;
                at.read(&at.rel, limit)
            }
        }
    }

    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        match self.at(root) {
            None => self.inner.read_inside(root, rel, limit),
            Some(at) => {
                rel_ok(rel)?;
                let at = at?;
                at.read(&at.join(rel), limit)
            }
        }
    }

    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        let Some(at) = self.at(dir) else { return self.inner.list(dir) };
        let at = at.ok()?;
        if at.kind() != Some(EntryKind::Dir) {
            return None;
        }
        let prefix = if at.rel.is_empty() { String::new() } else { format!("{}/", at.rel) };
        let mut out: Vec<Entry> = Vec::new();
        for f in at.files.files() {
            let Some(rest) = f.path.strip_prefix(&prefix) else { continue };
            let (name, kind) = match rest.split_once('/') {
                Some((d, _)) => (d, EntryKind::Dir),
                None => (rest, EntryKind::File),
            };
            if !out.iter().any(|e| e.name.as_deref() == Some(name)) {
                out.push(Entry { name: Some(name.to_owned()), kind });
            }
        }
        Some(out)
    }

    fn kind(&self, path: &Path) -> Option<EntryKind> {
        match self.at(path) {
            None => self.inner.kind(path),
            Some(at) => at.ok()?.kind(),
        }
    }

    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        let Some(at) = self.at(path) else { return self.inner.meta(path) };
        let at = at.ok()?;
        let f = at.files.files().iter().find(|f| f.path == at.rel)?;
        // (a blob is never changed: its time is the record's install, as 100 ns ticks)
        Some((f.size, at.files.record().installed_at.saturating_mul(10_000_000)))
    }

    fn pin_source(&self, path: &Path) -> Option<String> {
        match self.at(path) {
            Some(Ok(at)) if at.rel.is_empty() => Some(at.files.record().source.url.clone()),
            Some(_) => None,
            None => self.inner.pin_source(path),
        }
    }

    fn host_path(&self, path: &Path) -> PathBuf {
        match self.at(path) {
            Some(Ok(at)) if at.files.has(&at.rel) => at.files.disk_path(&at.rel).unwrap_or_else(|_| path.to_path_buf()),
            Some(_) => path.to_path_buf(),
            None => self.inner.host_path(path),
        }
    }

    // (the store is the builder's: nothing under the pins is written, moved or removed)
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        self.at(path).is_none() && self.inner.write_atomic(path, data)
    }

    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.at(path).is_none() && self.inner.write_in_place(path, data)
    }

    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.at(from).is_none() && self.at(to).is_none() && self.inner.rename(from, to)
    }

    fn link(&self, from: &Path, to: &Path) -> bool {
        self.at(from).is_none() && self.at(to).is_none() && self.inner.link(from, to)
    }

    fn remove_file(&self, path: &Path) -> bool {
        self.at(path).is_none() && self.inner.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> bool {
        self.at(path).is_none() && self.inner.remove_dir(path)
    }

    fn sync_dir(&self, path: &Path) {
        if self.at(path).is_none() {
            self.inner.sync_dir(path);
        }
    }

    fn make_dirs(&self, path: &Path) -> bool {
        self.at(path).is_none() && self.inner.make_dirs(path)
    }

    fn edit_lock(&self, profile: &Path) -> Option<EditLock> {
        self.inner.edit_lock(profile)
    }

    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        self.inner.file_lock(path, alone)
    }

    fn writes(&self) -> bool {
        self.inner.writes()
    }
}

#[cfg(test)]
mod tests;
