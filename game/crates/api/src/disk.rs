//! The files the mod API reads and writes: the mods folder, `profile.json` and its trust file, the system mods' folders,
//! the mods' stores. All of it goes through [`Disk`], so the loader and the stores are tested over [`MemDisk`] (and
//! from any thread: the stores' writer is one of its own), and the game runs over [`OsDisk`].
//!
//! A mod's own files are read only from inside its folder, never through a link at any part of the path
//! ([`Disk::read_inside`]): a mod cannot reach a file of the player's by a link it ships.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use content::plan::LINK_TMP;

/// What a folder's entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A plain file.
    File,
    /// A folder (not a link).
    Dir,
    /// Anything else: a link, a device, a FIFO.
    Other,
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name, `None` when it is not UTF-8 (never one Longshot ships or names).
    pub name: Option<String>,
    /// What it is (a link is [`EntryKind::Other`], never followed).
    pub kind: EntryKind,
}

/// Why a file could not be read. Its code is stable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiskError {
    /// There is no such file (or folder on the way).
    #[error("no such file")]
    Missing,
    /// It is larger than the reader takes.
    #[error("it is larger than the {0} bytes it may be")]
    TooLarge(usize),
    /// It is not a plain file (a folder, a device).
    #[error("not a file")]
    NotAFile,
    /// A part of its path is a link.
    #[error("a link (a mod's files are read from its own folder only)")]
    Link,
    /// A name that cannot be a mod's file.
    #[error("\"{0}\" is not a name a mod's file may have")]
    BadName(String),
    /// The system refused, for its own reason.
    #[error("{0}")]
    Io(String),
}

impl DiskError {
    /// The stable code: 1 missing, 2 too large, 3 not a file, 4 a link, 5 a bad name, 6 the system's.
    #[must_use]
    pub fn code(&self) -> u16 {
        match self {
            DiskError::Missing => 1,
            DiskError::TooLarge(_) => 2,
            DiskError::NotAFile => 3,
            DiskError::Link => 4,
            DiskError::BadName(_) => 5,
            DiskError::Io(_) => 6,
        }
    }
}

/// The file system, as the mod API uses it. Any thread.
pub trait Disk: Send + Sync {
    /// A whole file of at most `limit` bytes.
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError>;
    /// The file `rel` (`/` between its parts) inside `root`, at most `limit` bytes, with no link at any part below
    /// `root`. Its name's parts are checked first ([`part_ok`]).
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError>;
    /// A folder's entries, `.` and `..` left out; `None` when it cannot be read.
    fn list(&self, dir: &Path) -> Option<Vec<Entry>>;
    /// What `path` is, a link not followed; `None` when there is nothing.
    fn kind(&self, path: &Path) -> Option<EntryKind>;
    /// A plain file's size in bytes and its last write (100 ns ticks since 1970, 0 when not known), a link not
    /// followed; `None` when it is not a plain file. The RomFS layers keep both, to see a file edited in place.
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        let _ = path;
        None
    }
    /// The source of the mod store's pin whose folder is `path` (its record's source URL, `crate::store_disk`): `None`
    /// for anything else. The trust file binds a store mod's yes to it (`loader::trust`).
    fn pin_source(&self, path: &Path) -> Option<String> {
        let _ = path;
        None
    }
    /// The file on the disk that holds `path`'s bytes, for a reader that opens it itself (the RomFS layers): `path`,
    /// but a blob of the mod store for a pin's file (`crate::store_disk`). Never written to.
    fn host_path(&self, path: &Path) -> PathBuf {
        path.to_path_buf()
    }
    /// The file written whole and moved over the old one, so a crash never leaves half of it: `true` written.
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool;
    /// The file written in place (an existing one overwritten and cut to the new length, else made): for a file the
    /// sandbox's rule names, which a move over it would lose. `true` written whole; `false` leaves it as it was, as far
    /// as the disk lets that be put back (`launcher_profile::replace_in_place`).
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool;
    /// A file moved over another: `true` moved.
    fn rename(&self, from: &Path, to: &Path) -> bool;
    /// A file under a second name (a hard link), an older file there replaced: `false` where that cannot be. No default,
    /// as [`Disk::edit_lock`] has none: the game's disk is one over another, and would leave it out unseen.
    fn link(&self, from: &Path, to: &Path) -> bool;
    /// A file removed: `true` when it is not there now.
    fn remove_file(&self, path: &Path) -> bool;
    /// An empty folder removed.
    fn remove_dir(&self, path: &Path) -> bool;
    /// The folder's list of names flushed, so that a power cut never leaves what is written after it without the moves,
    /// links and removals made in the folder before it: called before what relies on them. As far as the system lets it: a
    /// failure is not told. No default, as [`Disk::link`] has none.
    fn sync_dir(&self, path: &Path);
    /// The folder and every one above it made.
    fn make_dirs(&self, path: &Path) -> bool;
    /// The profile folder `profile`'s edit lock (`launcher_profile::edit_lock`, the launcher's and the builder's), held
    /// while the returned value lives: `None` when another edit held it for the whole wait, or it can't be made. A disk
    /// over another passes it on; one no other program edits (the tests') needs none ([`EditLock::none`]). No default,
    /// so no disk over the system's leaves it out unseen.
    fn edit_lock(&self, profile: &Path) -> Option<EditLock>;
    /// The lock of the file at `path` (made empty, with its folder, when not there), held against the other runs of the
    /// game on this PC while the returned value lives, or until this one ends: shared with those that share it, or held
    /// alone (`alone`). It never waits. No default, as [`Disk::edit_lock`] has none.
    fn file_lock(&self, path: &Path, alone: bool) -> Locking;
    /// Whether it writes at all (`false`: a reading of the profile that never changes it, as the mod tools' `installed`
    /// is): what would only be tried and fail is not.
    fn writes(&self) -> bool {
        true
    }
}

/// A profile's edit lock while it lives ([`Disk::edit_lock`]).
pub struct EditLock {
    _guard: Option<launcher_profile::EditGuard>,
}

impl EditLock {
    /// None to hold: a disk no other program edits.
    #[must_use]
    pub fn none() -> EditLock {
        EditLock { _guard: None }
    }
}

/// What [`Disk::file_lock`] gives.
pub enum Locking {
    /// The lock, held.
    Held(FileLock),
    /// Another holds it, in a way this one cannot be beside.
    Busy,
    /// The disk has no locks, or the file cannot be made.
    Unavailable,
}

/// A file's lock while it lives ([`Disk::file_lock`]).
pub struct FileLock {
    _held: Box<dyn Send + Sync>,
}

/// How long the game waits for another program's edit of the profile: less than theirs, so a frame's edit gives up
/// sooner (it is kept for the run and asked again at the next start).
pub const EDIT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// A part of a path inside a mod: what every system can hold as a name, and nothing that leaves the folder or names a
/// device (`CON`, `NUL`, `COM1`, ..., with any extension, and with a superscript digit).
#[must_use]
pub fn part_ok(p: &str) -> bool {
    content::portable_part_ok(p)
}

/// `rel`'s parts checked as [`part_ok`] says, and that it names a file (no trailing `/`).
pub fn rel_ok(rel: &str) -> Result<Vec<&str>, DiskError> {
    if rel.is_empty() || rel.ends_with('/') {
        return Err(DiskError::BadName(rel.to_owned()));
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.iter().all(|p| part_ok(p)) { Ok(parts) } else { Err(DiskError::BadName(rel.to_owned())) }
}

/// The real file system (`std::fs`, and the host's atomic write).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsDisk;

fn io(e: &std::io::Error) -> DiskError {
    if e.kind() == std::io::ErrorKind::NotFound { DiskError::Missing } else { DiskError::Io(e.to_string()) }
}

fn read_limited(mut f: std::fs::File, limit: usize) -> Result<Vec<u8>, DiskError> {
    let meta = f.metadata().map_err(|e| io(&e))?;
    if !meta.is_file() {
        return Err(DiskError::NotAFile);
    }
    if meta.len() > limit as u64 {
        return Err(DiskError::TooLarge(limit));
    }
    let mut out = Vec::with_capacity(meta.len() as usize);
    // (one byte more than the limit: a file that grew since is refused, never cut short)
    std::io::Read::by_ref(&mut f).take(limit as u64 + 1).read_to_end(&mut out).map_err(|e| io(&e))?;
    if out.len() > limit {
        return Err(DiskError::TooLarge(limit));
    }
    Ok(out)
}

impl Disk for OsDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        read_limited(std::fs::File::open(path).map_err(|e| io(&e))?, limit)
    }

    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        let parts = rel_ok(rel)?;
        // (every folder on the way below root, then the file itself: none may be a link. Looked at before the open
        // and the open's own file checked after it)
        let mut at = root.to_path_buf();
        for (i, p) in parts.iter().enumerate() {
            at.push(p);
            let meta = std::fs::symlink_metadata(&at).map_err(|e| io(&e))?;
            if meta.file_type().is_symlink() {
                return Err(DiskError::Link);
            }
            let last = i + 1 == parts.len();
            if !last && !meta.is_dir() {
                return Err(DiskError::Missing);
            }
            if last && !meta.is_file() {
                return Err(DiskError::NotAFile);
            }
        }
        read_limited(std::fs::File::open(&at).map_err(|e| io(&e))?, limit)
    }

    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        let rd = std::fs::read_dir(dir).ok()?;
        let mut out = Vec::new();
        for e in rd.flatten() {
            let kind = match e.file_type() {
                Ok(t) if t.is_symlink() => EntryKind::Other,
                Ok(t) if t.is_dir() => EntryKind::Dir,
                Ok(t) if t.is_file() => EntryKind::File,
                _ => EntryKind::Other,
            };
            out.push(Entry { name: e.file_name().into_string().ok(), kind });
        }
        Some(out)
    }

    fn kind(&self, path: &Path) -> Option<EntryKind> {
        let m = std::fs::symlink_metadata(path).ok()?;
        Some(if m.file_type().is_symlink() {
            EntryKind::Other
        } else if m.is_dir() {
            EntryKind::Dir
        } else if m.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        })
    }

    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        let m = std::fs::symlink_metadata(path).ok()?;
        if !m.is_file() {
            return None;
        }
        let ticks = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_nanos() / 100).unwrap_or(u64::MAX));
        Some((m.len(), ticks))
    }

    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        host_sys::files::atomic_write(path, data)
    }

    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        // (the file there opened first, never asked to be made: a sandbox may let the game write a file it names and make
        // none; one this write made taken away again when it fails)
        launcher_profile::write_file_in_place(path, data).is_ok()
    }

    fn edit_lock(&self, profile: &Path) -> Option<EditLock> {
        launcher_profile::EditGuard::take(profile, EDIT_WAIT).ok().map(|g| EditLock { _guard: Some(g) })
    }

    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        if path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_err()) {
            return Locking::Unavailable;
        }
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path);
        let Ok(file) = file else { return Locking::Unavailable };
        // (the system lets it go when the file is closed, so also when the game ends in any way)
        let got = if alone { file.try_lock() } else { file.try_lock_shared() };
        match got {
            Ok(()) => Locking::Held(FileLock { _held: Box::new(file) }),
            Err(std::fs::TryLockError::WouldBlock) => Locking::Busy,
            Err(std::fs::TryLockError::Error(_)) => Locking::Unavailable,
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> bool {
        std::fs::rename(from, to).is_ok()
    }

    fn link(&self, from: &Path, to: &Path) -> bool {
        match std::fs::hard_link(from, to) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return false,
        }
        // (a file is there: made beside it under a passing name, then moved over it, so one that cannot be moved leaves
        // the older file as it was. The passing name starts with LINK_TMP, which no stage's
        // output may, and holds the process and a count: never a file a stage made, nor another link's)
        static LINKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = LINKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(dir) = to.parent() else { return false };
        let tmp = dir.join(format!("{LINK_TMP}{}-{n}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        if std::fs::hard_link(from, &tmp).is_err() {
            return false;
        }
        let moved = std::fs::rename(&tmp, to).is_ok();
        // (gone once it is moved, but where `to` was that same file already: POSIX's rename then leaves both names)
        let _ = std::fs::remove_file(&tmp);
        moved
    }

    fn remove_file(&self, path: &Path) -> bool {
        match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    fn remove_dir(&self, path: &Path) -> bool {
        std::fs::remove_dir(path).is_ok()
    }

    fn sync_dir(&self, path: &Path) {
        // (Windows: NTFS keeps its changes of names in their order, so none after them is there without them)
        if cfg!(not(windows))
            && let Ok(dir) = std::fs::File::open(path)
        {
            let _ = dir.sync_all();
        }
    }

    fn make_dirs(&self, path: &Path) -> bool {
        std::fs::create_dir_all(path).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MemNode {
    File(Vec<u8>),
    Dir,
    Link,
}

/// A file system in memory, for tests: paths are kept as they are given (`/` between parts), folders made as files
/// are put.
#[derive(Debug, Default)]
pub struct MemDisk {
    nodes: Mutex<BTreeMap<PathBuf, MemNode>>,
    locks: MemLocks,
}

/// The locks held in a [`MemDisk`]: how many share each, 0 one held alone.
type MemLocks = Arc<Mutex<BTreeMap<PathBuf, usize>>>;

/// One of them, let go when dropped.
struct MemLock {
    locks: MemLocks,
    path: PathBuf,
}

impl Drop for MemLock {
    fn drop(&mut self) {
        let mut l = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = l.get_mut(&self.path).filter(|n| **n > 1) {
            *n -= 1;
        } else {
            l.remove(&self.path);
        }
    }
}

fn clean(p: &Path) -> PathBuf {
    p.components().filter(|c| !matches!(c, Component::CurDir)).collect()
}

impl MemDisk {
    /// An empty one.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut BTreeMap<PathBuf, MemNode>) -> R) -> R {
        f(&mut self.nodes.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn dirs_above(nodes: &mut BTreeMap<PathBuf, MemNode>, p: &Path) {
        let mut a = p.parent();
        while let Some(d) = a {
            if d.as_os_str().is_empty() {
                break;
            }
            nodes.entry(d.to_path_buf()).or_insert(MemNode::Dir);
            a = d.parent();
        }
    }

    /// A file put there, with the folders above it.
    pub fn put(&self, path: impl AsRef<Path>, data: impl Into<Vec<u8>>) {
        let p = clean(path.as_ref());
        self.with(|n| {
            Self::dirs_above(n, &p);
            n.insert(p, MemNode::File(data.into()));
        });
    }

    /// A link put there (never followed: what a mod's link would be).
    pub fn put_link(&self, path: impl AsRef<Path>) {
        let p = clean(path.as_ref());
        self.with(|n| {
            Self::dirs_above(n, &p);
            n.insert(p, MemNode::Link);
        });
    }

    /// A file's bytes now.
    #[must_use]
    pub fn get(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        let p = clean(path.as_ref());
        self.with(|n| match n.get(&p) {
            Some(MemNode::File(d)) => Some(d.clone()),
            _ => None,
        })
    }

    /// A file's text now.
    #[must_use]
    pub fn text(&self, path: impl AsRef<Path>) -> Option<String> {
        self.get(path).map(|b| String::from_utf8_lossy(&b).into_owned())
    }
}

impl Disk for MemDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        let p = clean(path);
        self.with(|n| match n.get(&p) {
            None => Err(DiskError::Missing),
            Some(MemNode::File(d)) if d.len() > limit => Err(DiskError::TooLarge(limit)),
            Some(MemNode::File(d)) => Ok(d.clone()),
            Some(_) => Err(DiskError::NotAFile),
        })
    }

    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        let parts = rel_ok(rel)?;
        let mut at = clean(root);
        self.with(|n| {
            for (i, p) in parts.iter().enumerate() {
                at.push(p);
                let last = i + 1 == parts.len();
                match n.get(&at) {
                    None => return Err(DiskError::Missing),
                    Some(MemNode::Link) => return Err(DiskError::Link),
                    Some(MemNode::Dir) if last => return Err(DiskError::NotAFile),
                    Some(MemNode::File(_)) if !last => return Err(DiskError::Missing),
                    Some(MemNode::File(d)) if d.len() > limit => return Err(DiskError::TooLarge(limit)),
                    Some(MemNode::File(d)) => return Ok(d.clone()),
                    Some(MemNode::Dir) => {}
                }
            }
            Err(DiskError::Missing)
        })
    }

    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        let d = clean(dir);
        self.with(|n| {
            if !matches!(n.get(&d), Some(MemNode::Dir)) && !d.as_os_str().is_empty() {
                return None;
            }
            Some(
                n.iter()
                    .filter(|(p, _)| p.parent() == Some(d.as_path()))
                    .map(|(p, node)| Entry {
                        name: p.file_name().and_then(|f| f.to_str()).map(str::to_owned),
                        kind: match node {
                            MemNode::File(_) => EntryKind::File,
                            MemNode::Dir => EntryKind::Dir,
                            MemNode::Link => EntryKind::Other,
                        },
                    })
                    .collect(),
            )
        })
    }

    fn kind(&self, path: &Path) -> Option<EntryKind> {
        let p = clean(path);
        self.with(|n| {
            n.get(&p).map(|node| match node {
                MemNode::File(_) => EntryKind::File,
                MemNode::Dir => EntryKind::Dir,
                MemNode::Link => EntryKind::Other,
            })
        })
    }

    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        let p = clean(path);
        self.with(|n| match n.get(&p) {
            Some(MemNode::File(d)) => Some((d.len() as u64, 0)),
            _ => None,
        })
    }

    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        let p = clean(path);
        self.with(|n| {
            if !p.parent().is_none_or(|d| d.as_os_str().is_empty() || matches!(n.get(d), Some(MemNode::Dir))) {
                return false;
            }
            n.insert(p, MemNode::File(data.to_vec()));
            true
        })
    }

    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.write_atomic(path, data)
    }

    fn link(&self, from: &Path, to: &Path) -> bool {
        let (f, t) = (clean(from), clean(to));
        self.with(|n| {
            let Some(node @ MemNode::File(_)) = n.get(&f).cloned() else { return false };
            n.insert(t, node);
            true
        })
    }

    fn rename(&self, from: &Path, to: &Path) -> bool {
        let (f, t) = (clean(from), clean(to));
        self.with(|n| match n.remove(&f) {
            Some(node @ MemNode::File(_)) => {
                n.insert(t, node);
                true
            }
            Some(other) => {
                n.insert(f, other);
                false
            }
            None => false,
        })
    }

    fn remove_file(&self, path: &Path) -> bool {
        let p = clean(path);
        self.with(|n| {
            if matches!(n.get(&p), Some(MemNode::File(_))) {
                n.remove(&p);
            }
            !matches!(n.get(&p), Some(MemNode::File(_)))
        })
    }

    fn remove_dir(&self, path: &Path) -> bool {
        let p = clean(path);
        self.with(|n| {
            if n.keys().any(|k| k.parent() == Some(p.as_path())) || !matches!(n.get(&p), Some(MemNode::Dir)) {
                return false;
            }
            n.remove(&p);
            true
        })
    }

    fn sync_dir(&self, _path: &Path) {}

    fn make_dirs(&self, path: &Path) -> bool {
        let p = clean(path);
        self.with(|n| {
            Self::dirs_above(n, &p);
            if matches!(n.get(&p), Some(MemNode::File(_) | MemNode::Link)) {
                return false;
            }
            n.insert(p, MemNode::Dir);
            true
        })
    }

    fn edit_lock(&self, _profile: &Path) -> Option<EditLock> {
        Some(EditLock::none())
    }

    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        let path = clean(path);
        let mut l = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        match l.get(&path).copied() {
            None => l.insert(path.clone(), usize::from(!alone)),
            Some(n) if n > 0 && !alone => l.insert(path.clone(), n + 1),
            Some(_) => return Locking::Busy,
        };
        Locking::Held(FileLock { _held: Box::new(MemLock { locks: Arc::clone(&self.locks), path }) })
    }
}

/// A [`MemDisk`] that can fail where a test asks it to, and says what was written.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct FaultDisk {
    /// The files.
    pub mem: std::sync::Arc<MemDisk>,
    /// A file that cannot be removed (another program holds it).
    pub held: Option<PathBuf>,
    /// A content folder another run stamps as in use as soon as a file is removed.
    pub chosen: Option<PathBuf>,
    /// A content folder another run, refused its lock, marks as soon as a file is removed.
    pub marked: Option<PathBuf>,
    /// Another run's start that takes a content folder at a moment of the sweep's.
    pub taker: Option<Taker>,
    /// It has no locks.
    pub no_locks: bool,
    /// Reading a file of a mod's panics.
    pub read_panics: bool,
    /// A file of a mod's, saved with these bytes as soon as it is read; another run making the same content folder has
    /// written its plan by then.
    pub saved: Option<(PathBuf, Vec<u8>)>,
    /// The last write each file with none has (a [`MemDisk`]'s have none).
    pub at: u64,
    /// The files written whole ([`Disk::write_atomic`]), in order.
    pub written: Mutex<Vec<PathBuf>>,
    /// The folders flushed ([`Disk::sync_dir`]): the names in each at that moment, and whether it or one above it had a
    /// `plan.json` then.
    pub synced: Mutex<Vec<(PathBuf, Vec<String>, bool)>>,
}

/// Another run's start ([`FaultDisk::taker`]): it tries the folder's lock each time the sweep reads the time of a file
/// in the folder, or each time it removes one.
#[cfg(test)]
pub(crate) struct Taker {
    /// The folder.
    pub folder: PathBuf,
    /// Its lock.
    pub lock: PathBuf,
    /// As a file of it is removed; else as the time of one is read.
    pub at_removal: bool,
    /// The lock, once it has it.
    pub held: Mutex<Option<FileLock>>,
}

#[cfg(test)]
impl FaultDisk {
    fn taken(&self, path: &Path, removal: bool) {
        if let Some(t) = &self.taker
            && t.at_removal == removal
            && path.starts_with(&t.folder)
            && let Locking::Held(l) = self.mem.file_lock(&t.lock, false)
        {
            *t.held.lock().unwrap() = Some(l);
        }
    }
}

#[cfg(test)]
impl Disk for FaultDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        self.mem.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        assert!(!self.read_panics, "the test's panic, reading {rel}");
        let read = self.mem.read_inside(root, rel, limit);
        if let Some((path, data)) = self.saved.as_ref().filter(|(p, _)| *p == root.join(rel)) {
            self.mem.put(path, data.clone());
            // (another run made the same folder from the file as it was before, and has written its plan)
            let used = self.written.lock().unwrap().iter().rfind(|p| p.ends_with("used")).cloned();
            if let Some(used) = used {
                self.mem.put(used.with_file_name("plan.json"), "{}");
            }
        }
        read
    }
    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        self.mem.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.mem.kind(path)
    }
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        self.taken(path, false);
        // (a [`MemDisk`]'s files have no time: the other run's stamp is of now)
        let stamped = self.chosen.as_ref().is_some_and(|d| path == d.join("used"));
        self.mem.meta(path).map(|(len, at)| (len, if stamped { u64::MAX } else { at.max(self.at) }))
    }
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        self.written.lock().unwrap().push(path.to_owned());
        self.mem.write_atomic(path, data)
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.mem.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.mem.rename(from, to)
    }
    fn link(&self, from: &Path, to: &Path) -> bool {
        self.mem.link(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        self.taken(path, true);
        if let Some(d) = &self.chosen {
            self.mem.put(d.join("used"), "");
        }
        if let Some(d) = &self.marked {
            self.mem.put(d.join("unlocked"), "");
        }
        self.held.as_deref() != Some(path) && self.mem.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        self.mem.remove_dir(path)
    }
    fn sync_dir(&self, path: &Path) {
        let there = self.mem.list(path).unwrap_or_default().into_iter().filter_map(|e| e.name).collect();
        let plan = path.ancestors().any(|p| self.mem.kind(&p.join("plan.json")).is_some());
        self.synced.lock().unwrap().push((path.to_owned(), there, plan));
        self.mem.sync_dir(path);
    }
    fn make_dirs(&self, path: &Path) -> bool {
        self.mem.make_dirs(path)
    }
    fn edit_lock(&self, profile: &Path) -> Option<EditLock> {
        self.mem.edit_lock(profile)
    }
    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        if self.no_locks { Locking::Unavailable } else { self.mem.file_lock(path, alone) }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_link_replaces_the_older_file_and_one_that_fails_leaves_it() {
        let dir = std::env::temp_dir().join(format!("longshot-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("made"), dir.join("out"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        assert!(!OsDisk.link(&dir.join("missing"), &to), "no file to link");
        assert_eq!(std::fs::read(&to).unwrap(), b"old", "a link that failed leaves the older file");
        assert!(OsDisk.link(&from, &dir.join("first")), "nothing there before");
        assert_eq!(std::fs::read(dir.join("first")).unwrap(), b"new");
        // (a stage's own output named as the old passing name was, beside it: left as it is)
        std::fs::write(dir.join("out.link"), b"alias").unwrap();
        assert!(OsDisk.link(&from, &to));
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(OsDisk.link(&from, &to), "over itself, as a folder made again links it");
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("out.link")).unwrap(), b"alias", "another output is not touched");
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(LINK_TMP))
            .collect();
        assert!(left.is_empty(), "no passing name left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    /// The operating system's lock of a file: several share it, one has it alone, and it is free when they let go.
    #[test]
    fn the_os_disks_file_lock_is_shared_or_held_alone() {
        let dir = std::env::temp_dir().join(format!("longshot-file-lock-{}", std::process::id()));
        let path = dir.join("locks").join("0a0");
        let held = |l: &Locking| matches!(l, Locking::Held(_));
        let (a, b) = (OsDisk.file_lock(&path, false), OsDisk.file_lock(&path, false));
        assert!(held(&a) && held(&b), "its folder made, and shared");
        assert!(matches!(OsDisk.file_lock(&path, true), Locking::Busy));
        drop((a, b));
        let alone = OsDisk.file_lock(&path, true);
        assert!(held(&alone), "let go: free");
        assert!(matches!(OsDisk.file_lock(&path, false), Locking::Busy));
        drop(alone);
        assert!(held(&OsDisk.file_lock(&path, false)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The operating system's disk's edit lock is the profile's, the launcher's and the builder's: not taken while one
    /// of theirs holds it, and theirs waits while the game's is held.
    #[test]
    fn the_os_disks_edit_lock_is_the_launchers() {
        let dir = std::env::temp_dir().join(format!("longshot-edit-lock-{}", std::process::id()));
        let theirs = launcher_profile::edit_lock(&dir).expect("the launcher's lock");
        assert!(OsDisk.edit_lock(&dir).is_none(), "held by another program's edit: not taken");
        drop(theirs);
        let ours = OsDisk.edit_lock(&dir);
        assert!(ours.is_some(), "free: taken");
        assert!(
            launcher_profile::EditGuard::take(&dir, std::time::Duration::from_millis(50)).is_err(),
            "the launcher waits while it is held"
        );
        drop(ours);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_a_mod_file_may_have() {
        for ok in ["main.js", "a b", "con2.txt", "x.y.z"] {
            assert!(part_ok(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a.", "a ", "a:b", "CON", "nul.txt", "COM1", "lpt9.log", "COM\u{b9}", "a\\b"] {
            assert!(!part_ok(bad), "{bad}");
        }
        assert!(rel_ok("dir/").is_err());
    }

    #[test]
    fn reads_inside_never_through_a_link() {
        let d = MemDisk::new();
        d.put("/m/a/src/main.js", "x");
        d.put_link("/m/a/lib");
        assert_eq!(d.read_inside(Path::new("/m/a"), "src/main.js", 10), Ok(b"x".to_vec()));
        assert_eq!(d.read_inside(Path::new("/m/a"), "lib/x.js", 10), Err(DiskError::Link));
        assert_eq!(d.read_inside(Path::new("/m/a"), "src", 10), Err(DiskError::NotAFile));
        assert_eq!(d.read_inside(Path::new("/m/a"), "src/main.js", 0), Err(DiskError::TooLarge(0)));
        assert_eq!(d.read_inside(Path::new("/m/a"), "../a/src/main.js", 10).unwrap_err().code(), 5);
        let names: Vec<_> = d.list(Path::new("/m/a")).unwrap().into_iter().map(|e| (e.name.unwrap(), e.kind)).collect();
        assert_eq!(names, [("lib".into(), EntryKind::Other), ("src".into(), EntryKind::Dir)]);
    }
}
