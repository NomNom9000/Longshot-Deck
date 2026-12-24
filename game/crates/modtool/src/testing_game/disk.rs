//! The fake game's files: the mod's own folder read from the disk as the game reads it, everything the game would
//! write (the mods' stores) kept in memory under [`USER`], so a test never writes to the author's disk.

use std::path::{Path, PathBuf};

use api::disk::{Disk, DiskError, EditLock, Entry, EntryKind, Locking, MemDisk, OsDisk};

/// The fake game's user folder: its stores live here, in memory.
pub const USER: &str = "/longshot-fake-game/user";

/// The disk a fake game sees.
#[derive(Debug, Default)]
pub struct TestDisk {
    mem: MemDisk,
}

impl TestDisk {
    /// A disk whose user folder is empty.
    pub fn new() -> Self {
        Self::default()
    }

    fn ours(path: &Path) -> bool {
        path.starts_with(USER)
    }

    /// The user folder.
    pub fn user() -> PathBuf {
        PathBuf::from(USER)
    }
}

impl Disk for TestDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        if Self::ours(path) { self.mem.read(path, limit) } else { OsDisk.read(path, limit) }
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        if Self::ours(root) { self.mem.read_inside(root, rel, limit) } else { OsDisk.read_inside(root, rel, limit) }
    }
    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        if Self::ours(dir) { self.mem.list(dir) } else { OsDisk.list(dir) }
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        if Self::ours(path) { self.mem.kind(path) } else { OsDisk.kind(path) }
    }
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        if Self::ours(path) { self.mem.meta(path) } else { OsDisk.meta(path) }
    }
    // (writes outside the user folder are refused: the fake game writes nothing of the author's)
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        Self::ours(path) && self.mem.write_atomic(path, data)
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        Self::ours(path) && self.mem.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        Self::ours(from) && Self::ours(to) && self.mem.rename(from, to)
    }
    fn link(&self, from: &Path, to: &Path) -> bool {
        Self::ours(from) && Self::ours(to) && self.mem.link(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        Self::ours(path) && self.mem.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        Self::ours(path) && self.mem.remove_dir(path)
    }
    fn sync_dir(&self, path: &Path) {
        self.mem.sync_dir(path);
    }
    fn make_dirs(&self, path: &Path) -> bool {
        Self::ours(path) && self.mem.make_dirs(path)
    }
    fn edit_lock(&self, _profile: &Path) -> Option<EditLock> {
        Some(EditLock::none())
    }
    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        if Self::ours(path) { self.mem.file_lock(path, alone) } else { Locking::Unavailable }
    }
}
