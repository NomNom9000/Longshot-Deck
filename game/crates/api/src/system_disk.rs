//! The script system mods, read from the program itself: [`SystemDisk`] lays the files the build embedded
//! ([`crate::system::built::SYSTEM_FILES`], made from `game/mods` by the schema crate) over the folder the loader reads
//! them at (`<game>/system_mods/<name>/`), which is in no disk. Whatever the game folder holds there is never read, so
//! no file can stand in for Longshot's own mods and none is hashed at a start: trust is being in the binary.
//!
//! `HOS_SYSTEM_MODS_DIR` (development) reads the sources instead ([`crate::system::source_dir`]); this disk is not used
//! for them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::disk::{Disk, DiskError, EditLock, Entry, EntryKind, Locking, rel_ok};

/// One embedded mod: its folder's name and its files, `(path in the folder, bytes)`.
pub type Embedded = (&'static str, &'static [(&'static str, &'static [u8])]);

/// A [`Disk`] that serves `root/<name>/...` from embedded files and everything else from `inner`.
pub struct SystemDisk {
    inner: Arc<dyn Disk>,
    root: PathBuf,
    mods: Vec<Embedded>,
}

/// The build's embedded script system mods, by name.
#[must_use]
pub fn built() -> Vec<Embedded> {
    use crate::system::built::{SYSTEM_FILES, SYSTEM_MODS};
    SYSTEM_MODS.iter().zip(SYSTEM_FILES.iter()).map(|(m, f)| (m.name, *f)).collect()
}

/// Where a path under the root is: the mod (`None`: the root itself) and the path inside it (`""` its folder).
struct At<'a> {
    files: Option<&'static [(&'static str, &'static [u8])]>,
    rel: String,
    disk: &'a SystemDisk,
}

impl SystemDisk {
    /// `inner` with `mods` laid over the folder `root` (the loader's `<game>/system_mods`).
    pub fn new(inner: Arc<dyn Disk>, root: &Path, mods: Vec<Embedded>) -> Self {
        Self { inner, root: root.to_path_buf(), mods }
    }

    /// `path` under the root: `Some(Err)` for one there that names no embedded file or folder.
    fn at(&self, path: &Path) -> Option<Result<At<'_>, DiskError>> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<&str> = rest.iter().map(|p| p.to_str().unwrap_or("\u{0}")).collect();
        let Some((name, inner)) = parts.split_first() else {
            return Some(Ok(At { files: None, rel: String::new(), disk: self }));
        };
        let Some(&(_, files)) = self.mods.iter().find(|(n, _)| n == name) else { return Some(Err(DiskError::Missing)) };
        Some(Ok(At { files: Some(files), rel: inner.join("/"), disk: self }))
    }
}

impl At<'_> {
    fn kind(&self) -> Option<EntryKind> {
        let Some(files) = self.files else { return Some(EntryKind::Dir) };
        if self.rel.is_empty() {
            return Some(EntryKind::Dir);
        }
        if files.iter().any(|(r, _)| *r == self.rel) {
            return Some(EntryKind::File);
        }
        let dir = format!("{}/", self.rel);
        files.iter().any(|(r, _)| r.starts_with(&dir)).then_some(EntryKind::Dir)
    }

    fn read(&self, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        let Some(files) = self.files else { return Err(DiskError::NotAFile) };
        match files.iter().find(|(r, _)| *r == rel) {
            Some((_, b)) if b.len() > limit => Err(DiskError::TooLarge(limit)),
            Some((_, b)) => Ok(b.to_vec()),
            None => {
                let dir = format!("{rel}/");
                Err(if files.iter().any(|(r, _)| r.starts_with(&dir)) {
                    DiskError::NotAFile
                } else {
                    DiskError::Missing
                })
            }
        }
    }

    fn join(&self, rel: &str) -> String {
        if self.rel.is_empty() { rel.to_owned() } else { format!("{}/{rel}", self.rel) }
    }

    fn list(&self) -> Option<Vec<Entry>> {
        let Some(files) = self.files else {
            return Some(
                self.disk
                    .mods
                    .iter()
                    .map(|(n, _)| Entry { name: Some((*n).to_owned()), kind: EntryKind::Dir })
                    .collect(),
            );
        };
        if self.kind() != Some(EntryKind::Dir) {
            return None;
        }
        let prefix = if self.rel.is_empty() { String::new() } else { format!("{}/", self.rel) };
        let mut out: Vec<Entry> = Vec::new();
        for (r, _) in files {
            let Some(rest) = r.strip_prefix(&prefix) else { continue };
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
}

impl Disk for SystemDisk {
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
        match self.at(dir) {
            None => self.inner.list(dir),
            Some(at) => at.ok()?.list(),
        }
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
        let (_, b) = at.files?.iter().find(|(r, _)| *r == at.rel)?;
        // (never changed while the program runs)
        Some((b.len() as u64, 0))
    }

    fn host_path(&self, path: &Path) -> PathBuf {
        match self.at(path) {
            None => self.inner.host_path(path),
            // (no file on the disk holds them: a reader that opens one itself finds nothing)
            Some(_) => path.to_path_buf(),
        }
    }

    fn pin_source(&self, path: &Path) -> Option<String> {
        if self.at(path).is_some() { None } else { self.inner.pin_source(path) }
    }

    // (the embedded files are the program's: nothing under the root is written, moved or removed)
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
mod tests {
    use super::*;
    use crate::disk::MemDisk;

    const MENU: &[(&str, &[u8])] = &[("mod.toml", b"id = 1"), ("src/main.ts", b"x")];

    fn disk() -> SystemDisk {
        let mem = MemDisk::default();
        mem.put("/g/system_mods/menu/mod.toml", "tampered");
        mem.put("/g/system_mods/stranger/mod.toml", "{}");
        mem.put("/g/other.txt", "kept");
        SystemDisk::new(Arc::new(mem), Path::new("/g/system_mods"), vec![("menu", MENU)])
    }

    #[test]
    fn the_embedded_files_are_read_and_the_game_folders_never() {
        let d = disk();
        assert_eq!(d.read_inside(Path::new("/g/system_mods/menu"), "mod.toml", 64).unwrap(), b"id = 1");
        assert_eq!(d.read(Path::new("/g/system_mods/menu/src/main.ts"), 64).unwrap(), b"x");
        assert_eq!(d.kind(Path::new("/g/system_mods/menu/src")), Some(EntryKind::Dir));
        assert_eq!(d.kind(Path::new("/g/system_mods/stranger")), None, "a folder put there is not seen");
        let names: Vec<_> = d.list(Path::new("/g/system_mods")).unwrap().into_iter().filter_map(|e| e.name).collect();
        assert_eq!(names, ["menu"]);
        assert_eq!(d.read(Path::new("/g/other.txt"), 64).unwrap(), b"kept");
        assert!(matches!(d.read_inside(Path::new("/g/system_mods/menu"), "mod.toml", 2), Err(DiskError::TooLarge(2))));
        assert!(!d.write_atomic(Path::new("/g/system_mods/menu/mod.toml"), b"y"));
    }
}
