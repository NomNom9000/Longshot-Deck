//! `import`: a mod in the emulators' layout (a folder with `romfs/`, `exefs/` or `cheats/`, or a patch set in
//! `exefs_patches/<name>/`, and no manifest) converted into a manifest mod, for who wants one (it plays without:
//! `code_mods::plain_code` is its code). A patch set does not play without: its files are in no `exefs/`, so the build
//! reads them only from the converted mod.
//!
//! The folder `<name>` becomes `<profile>/mods/local~<slug>/` with:
//!
//! - a `mod.toml` made for it: the id `local/<slug>` (the manifest's ids are `owner/name`, so the `local/` owner the
//!   emulator mods had, not `local.<slug>`, which the manifest reader refuses), its name the folder's, version
//!   `1.0.0`, and the permission `exefs` when it has ExeFS patches (their code is the unsafe tier's, so the player
//!   accepts it as for any mod's patches); its `romfs/` needs no permission (a manifest mod's `romfs/` is served as
//!   an emulator mod's was);
//! - its `romfs/` and `exefs/` as they were (the folder names in lower case, as a manifest mod has them), and the
//!   emulators' other RomFS folders, `romfslite/` and `romfs_ext/` (IPS patches and stubs), which a manifest mod's
//!   are served as too (docs/modding/files.md); an asset patch (`.lspatch`) in its `romfs/` stays one. A patch
//!   set's `.ips` and `.pchtxt`, which sit in the folder itself, are copied into that `exefs/`;
//! - not its `cheats/`: a manifest mod's cheats are not run (manifest.md: "A folder with `mod.toml` brings no code by
//!   the emulator path"), so they are left out and the result says so, as for any other file beside the three.
//!
//! The slug is the folder's name in lower case, each run of other characters written as one `-` (a run that starts
//! with `.` or `_`, as that), none at either end.

use std::path::{Path, PathBuf};

use crate::files::FILES_MAX;
use crate::ops::OpError;

/// An emulator mod converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// Its id, `local/<slug>`.
    pub id: String,
    /// Its folder's name in the profile's `mods/`.
    pub folder: String,
    /// Its files but `mod.toml`: each one's path in the mod and the file it is copied from (never read into memory:
    /// an import can be gigabytes).
    pub files: Vec<(String, PathBuf)>,
    /// The `mod.toml` made for it.
    pub manifest: Vec<u8>,
    /// Its files' bytes together.
    pub size: u64,
    /// Whether it has ExeFS patches (code: a build applies them).
    pub exefs: bool,
    /// What of the folder was left out (`cheats`, other files), by their path in it.
    pub left_out: Vec<String>,
}

impl Converted {
    /// Written as the folder `to`, refused first when its disk has not room for the files
    /// (`game_files::disk::free_bytes`): its content hash. The files are copied one by one into a new folder beside
    /// `to` and checked there as the profile reads a mod (hashed: its walk's count, names and links); only then does it
    /// take `to`'s place, so a source inside `to` (a folder of the profile's own `mods/` imported under its own name)
    /// is read whole first, and a copy or a check that fails leaves what was there. Nothing found beside `to` is
    /// removed: the folders it makes have names of their own.
    pub fn write(&self, to: &Path) -> Result<String, OpError> {
        self.write_with(to, game_files::disk::free_bytes(to))
    }

    fn write_with(&self, to: &Path, free: Option<u64>) -> Result<String, OpError> {
        let (staged, hash) = self.stage_with(to, free)?;
        staged.put()?;
        Ok(hash)
    }

    /// [`Self::write`]'s folder written beside `to` and hashed, not yet in its place: its content hash, and the
    /// folder [`crate::service::Staged::put`] puts there.
    pub(crate) fn stage(&self, to: &Path) -> Result<(crate::service::Staged, String), OpError> {
        self.stage_with(to, game_files::disk::free_bytes(to))
    }

    fn stage_with(&self, to: &Path, free: Option<u64>) -> Result<(crate::service::Staged, String), OpError> {
        if let Some(free) = free.filter(|&f| f < self.size) {
            return Err(OpError::new(
                "no_space",
                format!("{}: {} bytes to copy, {free} free on its disk", to.display(), self.size),
            ));
        }
        let parent = to.parent().ok_or_else(|| fail(to, "no folder above it"))?;
        std::fs::create_dir_all(parent).map_err(|e| fail(parent, e))?;
        // (made new: a folder already there is not this import's, and is left alone)
        let new = build_base::fsx::temporary(to);
        std::fs::create_dir(&new).map_err(|e| fail(&new, e))?;
        let staged = crate::service::Staged::new(new.clone(), to);
        self.copy_into(&new)?;
        let hash = crate::hash::of_dir(&new).map_err(|e| OpError::new("failed", format!("{}: {e}", to.display())))?;
        Ok((staged, hash))
    }

    /// Its files streamed into new files under `dir` (writable, whatever the source's attributes: `fs::copy` keeps a
    /// read-only one on Windows), then its `mod.toml`.
    /// The content hash [`Self::write`] would give its folder, read from the files where they are (nothing written):
    /// a plan's, so a mod pack can pin an emulator mod it has not installed.
    pub fn hash(&self) -> Result<String, OpError> {
        use content::archive::Digest as _;
        let mut buf = vec![0u8; 1 << 16];
        let mut digests: Vec<(&str, String)> = Vec::with_capacity(self.files.len() + 1);
        for (rel, from) in &self.files {
            if crate::files::ships(rel) {
                let (h, _) = crate::hash::of_file(from, &mut buf).map_err(|e| fail(from, e))?;
                digests.push((rel, h));
            }
        }
        digests.push((api::manifest::file::NAME, format!("{:x}", content::archive::Sha256::digest(&self.manifest))));
        Ok(mods_stamp::tree_hash_of_digests(digests.iter().map(|(r, h)| (*r, h.as_str()))))
    }

    fn copy_into(&self, dir: &Path) -> Result<(), OpError> {
        for (rel, from) in &self.files {
            let p = dir.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(|e| fail(parent, e))?;
            }
            let mut src = std::fs::File::open(from).map_err(|e| fail(from, e))?;
            let mut out = std::fs::File::create_new(&p).map_err(|e| fail(&p, e))?;
            std::io::copy(&mut src, &mut out).map_err(|e| fail(from, e))?;
        }
        let m = dir.join(api::manifest::file::NAME);
        std::fs::write(&m, &self.manifest).map_err(|e| fail(&m, e))
    }
}

fn fail(p: &Path, e: impl std::fmt::Display) -> OpError {
    OpError::new("failed", format!("{}: {e}", p.display()))
}

/// The emulator-layout folder's parts this converts: its top folder's name in lower case.
fn part(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "romfs" => Some("romfs"),
        "romfslite" => Some("romfslite"),
        "romfs_ext" => Some("romfs_ext"),
        "exefs" => Some("exefs"),
        "cheats" => Some("cheats"),
        _ => None,
    }
}

/// Whether `dir` is an emulator mod: no manifest (`mod.toml`), and a `romfs`, `romfslite`, `romfs_ext`, `exefs` or
/// `cheats` folder (any case),
/// or a patch set (`exefs_patches/<name>/` holding `.ips` or `.pchtxt` in the folder itself).
#[must_use]
pub fn is_emulator_mod(dir: &Path) -> bool {
    if dir.join(api::manifest::file::NAME).exists() {
        return false;
    }
    code_mods::is_patch_set(&code_mods::Fs, dir)
        || std::fs::read_dir(dir).is_ok_and(|r| {
            r.flatten()
                .any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && part(&e.file_name().to_string_lossy()).is_some())
        })
}

/// The emulator mods at `root`: itself when it is one, and each folder in it that is one (sorted). In a mod's folder
/// only a patch set is one more: a pack with `romfs/` at its root and `atmosphere/exefs_patches/<name>/` is both.
pub fn find(root: &Path) -> Result<Vec<PathBuf>, OpError> {
    let mut found = Vec::new();
    let is_mod = is_emulator_mod(root);
    if is_mod {
        found.push(root.to_path_buf());
    }
    // (a patch set's files are in the folder itself: nothing in it is looked for)
    if !code_mods::is_patch_set(&code_mods::Fs, root) {
        walk(root, 1, is_mod, &mut found);
    }
    found.sort();
    if found.is_empty() {
        return Err(OpError::new(
            "not_found",
            format!(
                "{}: no mod in the emulators' layout (romfs, exefs, cheats, or atmosphere/exefs_patches/<name>, and no \
                 mod.toml) within {DEPTH} folders",
                root.display()
            ),
        ));
    }
    Ok(found)
}

/// How deep below the folder given mods are looked for: an emulator's `contents/<title id>/<name>/romfs` is at 3.
pub const DEPTH: usize = 4;

/// The emulator mods in `dir`'s folders, `depth` deep (links, dot folders and a manifest mod's folder never looked
/// in). In a mod's folder (`in_mod`) only patch sets are found, and its own `romfs/`, `exefs/` and `cheats/` are not
/// looked in.
fn walk(dir: &Path, depth: usize, in_mod: bool, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !e.file_type().is_ok_and(|t| t.is_dir()) || (in_mod && part(&name).is_some()) {
            continue;
        }
        let p = e.path();
        let set = code_mods::is_patch_set(&code_mods::Fs, &p);
        let is_mod = is_emulator_mod(&p);
        if is_mod && (set || !in_mod) {
            out.push(p.clone());
        }
        if !set && depth < DEPTH && !p.join(api::manifest::file::NAME).exists() {
            walk(&p, depth + 1, in_mod || is_mod, out);
        }
    }
}

/// The slug of a folder's name, as an id's part takes it: lower case, `a`-`z`, `0`-`9`, `.`, `_`, `-`, at most 64 bytes,
/// starting and ending with a letter or a digit, no two of `.` `_` `-` together.
#[must_use]
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if s.ends_with(|last: char| last.is_ascii_alphanumeric()) {
            // (only the first of a run of other characters is written)
            s.push(if matches!(c, '.' | '_') { c } else { '-' });
        }
        if s.len() == 64 {
            break;
        }
    }
    let s = s.trim_end_matches(['.', '_', '-']);
    if s.is_empty() { "mod".into() } else { s.into() }
}

/// The mod's name: `name`, or (none) its folder's.
fn name_or_folder(dir: &Path, name: Option<&str>) -> String {
    name.map_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), str::to_owned)
}

/// The id [`convert`] gives the emulator mod at `dir` named `name` (none: its folder's name), reading nothing:
/// `local/<slug>`.
#[must_use]
pub fn id_of(dir: &Path, name: Option<&str>) -> String {
    format!("local/{}", slug(&name_or_folder(dir, name)))
}

/// The emulator mod at `dir` converted into a manifest mod's files, named `name` (none: its folder's name).
pub fn convert(dir: &Path, name: Option<&str>) -> Result<Converted, OpError> {
    convert_with(dir, name, mod_store::FILE_MAX)
}

/// [`convert`] with `file_max` the most bytes one file may have (the tests' small one).
fn convert_with(dir: &Path, name: Option<&str>, file_max: u64) -> Result<Converted, OpError> {
    let name = name_or_folder(dir, name);
    let slug = slug(&name);
    let id = format!("local/{slug}");
    let all = build_base::fsx::files_under(dir).map_err(|e| fail(dir, e))?;
    let set = code_mods::is_patch_set(&code_mods::Fs, dir);
    let mut files = Vec::new();
    let mut left_out = Vec::new();
    let mut total = 0u64;
    for rel in all {
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        let path = dir.join(&rel);
        let (top, rest) = rel_s.split_once('/').unwrap_or((rel_s.as_str(), ""));
        let meta = std::fs::symlink_metadata(&path).map_err(|e| fail(&path, e))?;
        // (a patch set's files sit in the folder, not in exefs/: they become the manifest mod's exefs/)
        let target = if set && rest.is_empty() && meta.is_file() && code_mods::patch_name(top) {
            format!("exefs/{top}")
        } else {
            match part(top) {
                Some(p @ ("romfs" | "romfslite" | "romfs_ext" | "exefs")) if !rest.is_empty() && meta.is_file() => {
                    format!("{p}/{rest}")
                }
                Some("cheats") => {
                    if !left_out.iter().any(|l| l == "cheats") {
                        left_out.push("cheats".into());
                    }
                    continue;
                }
                _ => {
                    left_out.push(rel_s);
                    continue;
                }
            }
        };
        if !build_base::fsx::relative_ok(&target) || target.split('/').any(|p| p.starts_with('.')) {
            left_out.push(rel_s);
            continue;
        }
        // (what the profile's walk of the mod takes, `mod_store::FILE_MAX` a file: refused now, not at its next enable)
        if meta.len() > file_max {
            return Err(fail(&path, format!("more than {file_max} bytes, the most one file of a mod may have")));
        }
        total = total.saturating_add(meta.len());
        // (its mod.toml is one more)
        if files.len() >= FILES_MAX - 1 {
            return Err(fail(dir, format!("more than {FILES_MAX} files")));
        }
        files.push((target, path));
    }
    let exefs = files.iter().any(|(p, _)| p.starts_with("exefs/"));
    if files.is_empty() {
        return Err(fail(dir, "no romfs or exefs files to convert (a manifest mod does not run cheats)"));
    }
    // (a mod.toml, as mod init writes: the schema's line first, then the fields in the order a person reads them)
    let quoted = |s: &str| toml::Value::String(s.to_owned()).to_string();
    let mut text = format!(
        "{}\nid = {}\nname = {}\nversion = \"1.0.0\"\n",
        api::manifest::file::SCHEMA_LINE,
        quoted(&id),
        quoted(&name)
    );
    if exefs {
        text.push_str("permissions = [\"exefs\"]\n");
    }
    let manifest = text.into_bytes();
    api::manifest::parse_toml(&manifest, api::manifest::Reader::Player)
        .map_err(|e| fail(dir, format!("its mod.toml: {e}")))?;
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(Converted { id, folder: format!("local~{slug}"), files, manifest, size: total, exefs, left_out })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    fn converted(s: &Scratch, name: &str) -> (Converted, api::manifest::ModManifest) {
        let c = convert(&s.path().join(name), None).unwrap();
        assert!(c.manifest.starts_with(api::manifest::file::SCHEMA_LINE.as_bytes()), "the schema's line first");
        let manifest = api::manifest::parse_toml(&c.manifest, api::manifest::Reader::Player).unwrap();
        (c, manifest)
    }

    /// Every file of `c` with its bytes, `mod.toml` among them, in the order of their paths.
    fn read(c: &Converted) -> Vec<(String, Vec<u8>)> {
        let mut all: Vec<(String, Vec<u8>)> =
            c.files.iter().map(|(p, from)| (p.clone(), std::fs::read(from).unwrap())).collect();
        all.push(("mod.toml".into(), c.manifest.clone()));
        all.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        all
    }

    #[test]
    fn a_romfs_mod() {
        let s = Scratch::new("import-romfs");
        s.write("Green Grass/RomFS/Model/grass.bfres", "g");
        assert!(is_emulator_mod(&s.path().join("Green Grass")));
        let (c, m) = converted(&s, "Green Grass");
        assert_eq!(c.id, "local/green-grass");
        assert_eq!(m.id, "local/green-grass");
        assert!(m.permissions.is_empty() && !c.exefs);
        let all = read(&c);
        let paths: Vec<&str> = all.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["mod.toml", "romfs/Model/grass.bfres"]);
        assert!(paths.iter().all(|p| crate::files::ships(p)), "every file ships");
    }

    /// A mod of the player's own disk past the 512 MiB a package was once held to (a randomizer's whole game files) converts: its files
    /// are copied, not read, and have no byte limit. Writing it is refused when the disk has not room for it.
    #[test]
    fn a_large_mod_converts_without_being_read_and_needs_room_to_be_written() {
        let s = Scratch::new("import-large");
        let big = s.write("Big/romfs/a.bin", "");
        std::fs::File::options().write(true).open(&big).unwrap().set_len((512 << 20) + 1).unwrap();
        let c = convert(&s.path().join("Big"), None).unwrap();
        assert_eq!(c.files, [("romfs/a.bin".to_owned(), big.clone())]);
        assert_eq!(c.size, (512 << 20) + 1);
        // (a disk with less room than its files: refused before anything is written)
        s.write("Small/romfs/a.bin", "abc");
        let c = convert(&s.path().join("Small"), None).unwrap();
        let e = c.write_with(&s.path().join("out"), Some(2)).unwrap_err();
        assert_eq!(e.code, "no_space", "{e:?}");
        assert!(!s.path().join("out").exists());
        c.write_with(&s.path().join("out"), Some(3)).unwrap();
        assert_eq!(std::fs::read(s.path().join("out/romfs/a.bin")).unwrap(), b"abc");
        // (a file over what the profile's walk takes is refused at once)
        s.write("Over/romfs/a.bin", "abc");
        assert!(convert_with(&s.path().join("Over"), None, 2).unwrap_err().text.contains("one file"));
        assert!(convert_with(&s.path().join("Over"), None, 3).is_ok());
    }

    /// A folder of the profile's own `mods/` imported under its own folder's name: its files are read before it is
    /// replaced, and a read-only source file gives a writable copy, which the next import can replace.
    #[test]
    fn an_import_onto_its_own_folder_keeps_its_files() {
        let s = Scratch::new("import-self");
        let a = s.write("mods/local~grass/romfs/a.bin", "a");
        let mut perm = std::fs::metadata(&a).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&a, perm).unwrap();
        let to = s.path().join("mods/local~grass");
        let c = convert(&to, Some("Grass")).unwrap();
        c.write(&to).unwrap();
        assert_eq!(std::fs::read(to.join("romfs/a.bin")).unwrap(), b"a");
        assert!(to.join("mod.toml").is_file());
        assert!(!std::fs::metadata(to.join("romfs/a.bin")).unwrap().permissions().readonly());
        // (the old folder's read-only file is made writable so it can go, on Windows too)
        let mut perm = std::fs::metadata(to.join("romfs/a.bin")).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(to.join("romfs/a.bin"), perm).unwrap();
        let c = convert(&to, Some("Grass")).unwrap();
        let hash = c.write(&to).unwrap();
        assert_eq!(hash, crate::hash::of_dir(&to).unwrap());
        assert_eq!(std::fs::read(to.join("romfs/a.bin")).unwrap(), b"a");
        let left: Vec<_> = std::fs::read_dir(s.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["local~grass"], "nothing left beside it");
        // (a folder beside it that is not this import's is left alone)
        s.write("mods/.local~grass.importing/keep", "k");
        convert(&to, Some("Grass")).unwrap().write(&to).unwrap();
        assert!(s.path().join("mods/.local~grass.importing/keep").is_file());
    }

    /// A copy that goes through but fails its check (folders deeper than the profile's walk takes) leaves the folder
    /// that was there, and nothing beside it.
    #[test]
    fn a_copy_that_fails_its_check_keeps_what_was_there() {
        let s = Scratch::new("import-deep-check");
        let deep = (0..=crate::files::DEPTH_MAX).map(|i| format!("d{i}")).collect::<Vec<_>>().join("/");
        s.write(&format!("src/romfs/{deep}/a.bin"), "new");
        s.write("mods/local~src/romfs/a.bin", "old");
        let to = s.path().join("mods/local~src");
        let c = convert(&s.path().join("src"), None).unwrap();
        let e = c.write(&to).unwrap_err();
        assert!(e.text.contains("deeper"), "{e:?}");
        assert_eq!(std::fs::read(to.join("romfs/a.bin")).unwrap(), b"old");
        let left: Vec<_> = std::fs::read_dir(s.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["local~src"]);
    }

    /// A copy that fails (here, a source file gone after conversion) leaves the folder that was there.
    #[test]
    fn a_failed_import_keeps_what_was_there() {
        let s = Scratch::new("import-failed");
        s.write("src/romfs/a.bin", "new");
        let gone = s.write("src/romfs/b.bin", "x");
        s.write("mods/local~src/romfs/a.bin", "old");
        let to = s.path().join("mods/local~src");
        let c = convert(&s.path().join("src"), None).unwrap();
        std::fs::remove_file(gone).unwrap();
        assert!(c.write(&to).is_err());
        assert_eq!(std::fs::read(to.join("romfs/a.bin")).unwrap(), b"old");
        let left: Vec<_> = std::fs::read_dir(s.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["local~src"]);
    }

    #[test]
    fn the_emulators_other_romfs_folders_and_asset_patches_are_kept() {
        let s = Scratch::new("import-romfs-ext");
        s.write("Ext/romfslite/a.bin", "a");
        s.write("Ext/ROMFS_EXT/UI/b.bin.ips", "PATCHEOF");
        s.write("Ext/romfs_ext/UI/c.bin.stub", "");
        s.write("Ext/romfs/UI/d.bin.lspatch", "LSPATCH");
        assert!(is_emulator_mod(&s.path().join("Ext")));
        let (c, _) = converted(&s, "Ext");
        let all = read(&c);
        let paths: Vec<&str> = all.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            [
                "mod.toml",
                "romfs/UI/d.bin.lspatch",
                "romfs_ext/UI/b.bin.ips",
                "romfs_ext/UI/c.bin.stub",
                "romfslite/a.bin"
            ]
        );
        assert!(c.left_out.is_empty());
    }

    #[test]
    fn a_name_with_punctuation_gets_an_id_a_manifest_takes() {
        let long = format!("{} b", "a".repeat(63));
        let cut = "a".repeat(63);
        for (name, want) in [
            ("Fierce Deity Armor + Reskins", "fierce-deity-armor-reskins"),
            ("Armor (Red) - HD", "armor-red-hd"),
            ("_Grass_", "grass"),
            ("Grass_v1.2", "grass_v1.2"),
            (long.as_str(), cut.as_str()),
            ("+++", "mod"),
        ] {
            let s = Scratch::new("import-punctuation");
            s.write(&format!("{name}/romfs/a.bin"), "a");
            let (c, m) = converted(&s, name);
            assert_eq!(c.id, format!("local/{want}"), "{name}");
            assert_eq!(m.name, name);
        }
    }

    #[test]
    fn an_exefs_patch_mod() {
        let s = Scratch::new("import-exefs");
        s.write("60fps/exefs/0123456789abcdef.ips", "PATCHEOF");
        let (c, m) = converted(&s, "60fps");
        assert!(c.exefs);
        assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
        assert!(api::manifest::permission::info("exefs").is_some_and(|i| i.is_unsafe()), "the unsafe tier's");
    }

    #[test]
    fn a_mixed_mod_leaves_its_cheats_out() {
        let s = Scratch::new("import-mixed");
        s.write("all/romfs/a.bin", "a");
        s.write("all/exefs/b.pchtxt", "@nsobid-00");
        s.write("all/cheats/0123.txt", "[inf]");
        s.write("all/readme.txt", "hi");
        let found = find(s.path()).unwrap();
        assert_eq!(found, [s.path().join("all")]);
        let (c, m) = converted(&s, "all");
        assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
        assert_eq!(c.left_out, ["cheats", "readme.txt"]);
        let all = read(&c);
        assert_eq!(all.len(), 3);
        // (the converted folder hashes as its files do: what the profile's entry and trust name)
        let out = Scratch::new("import-mixed-out");
        c.write(&out.path().join("m")).unwrap();
        let want = crate::hash::of_files(all.iter().map(|(p, b)| (p.as_str(), b.as_slice())));
        assert_eq!(crate::hash::of_dir(&out.path().join("m")).unwrap(), want);
    }

    #[test]
    fn mods_are_found_four_folders_deep_and_not_deeper() {
        let s = Scratch::new("import-deep");
        s.write("contents/0100F2C0115B6000/Faster Text/romfs/a.bin", "a");
        s.write("a/b/c/d/too-deep/romfs/x", "x");
        let found = find(s.path()).unwrap();
        assert_eq!(found, [s.path().join("contents/0100F2C0115B6000/Faster Text")]);
    }

    #[test]
    fn a_manifest_mod_and_an_empty_folder_are_not_imported() {
        let s = Scratch::new("import-none");
        s.write("m/mod.toml", "");
        s.write("m/romfs/a", "a");
        assert!(find(s.path()).is_err());
        assert_eq!(slug("..Ünïcode Mod!"), "n-code-mod");
    }

    /// Atmosphere's `exefs_patches/<name>/`: the patch files are in the folder, with no `exefs/`. Import copies them
    /// into the manifest mod's `exefs/` and asks for `exefs`. A readme, a folder of notes, and patch files that are
    /// not in an `exefs_patches` folder are not that mod.
    #[test]
    fn a_patch_set_is_converted_into_exefs() {
        let s = Scratch::new("import-patch-set");
        let ips = b"PATCH\x00\x01\x40\x00\x01\x11EOF";
        s.write("pack/atmosphere/exefs_patches/fps/e0.ips", ips);
        s.write("pack/atmosphere/exefs_patches/fps/more.pchtxt", "@nsobid-e0\n@enabled\n00000050 22\n");
        s.write("pack/atmosphere/exefs_patches/fps/readme.txt", "x");
        s.write("pack/atmosphere/exefs_patches/notes/readme.txt", "no patch files");
        s.write("other/patches/x/e0.ips", ips);
        let set = s.path().join("pack/atmosphere/exefs_patches/fps");
        assert!(is_emulator_mod(&set));
        assert!(!is_emulator_mod(&s.path().join("pack/atmosphere/exefs_patches/notes")));
        assert!(!is_emulator_mod(&s.path().join("other/patches/x")));
        let (c, m) = converted(&s, "pack/atmosphere/exefs_patches/fps");
        assert_eq!(c.id, "local/fps");
        assert_eq!(m.name, "fps");
        assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
        assert!(c.exefs);
        let all = read(&c);
        let got: Vec<(&str, &[u8])> = all.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect();
        assert!(got.iter().any(|(p, b)| *p == "exefs/e0.ips" && *b == ips));
        assert!(got.iter().any(|(p, b)| *p == "exefs/more.pchtxt" && b.starts_with(b"@nsobid-e0")));
        assert!(got.iter().any(|(p, _)| *p == "mod.toml"));
        assert_eq!(all.len(), 3);
        assert_eq!(c.left_out, ["readme.txt"]);
        assert!(game_files::patches::patch_files(&set).is_empty(), "the build reads exefs/, not the set itself");
    }

    /// One pack: each set is its own mod, and a `contents/<title id>/<name>/` mod beside them is too. The name's case
    /// does not matter. A set whose name starts with `_` is still found, as any other emulator folder is.
    #[test]
    fn several_sets_in_one_pack_and_a_contents_mod_beside_them() {
        let s = Scratch::new("import-pack");
        s.write("pack/atmosphere/exefs_patches/fps/e0.ips", "PATCHEOF");
        s.write("pack/atmosphere/exefs_patches/hud/a.pchtxt", "@nsobid-e0\n");
        s.write("pack/atmosphere/exefs_patches/_off/e0.ips", "PATCHEOF");
        s.write("Upper/ATMOSPHERE/EXEFS_PATCHES/Cap/E0.IPS", "PATCHEOF");
        s.write("contents/0100F2C0115B6000/Faster Text/romfs/a.bin", "a");
        s.write("other/patches/x/e0.ips", "PATCHEOF");
        s.write("pack/atmosphere/exefs_patches/notes/readme.txt", "no");
        let found = find(s.path()).unwrap();
        let rels: Vec<String> =
            found.iter().map(|p| p.strip_prefix(s.path()).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(
            rels,
            [
                "Upper/ATMOSPHERE/EXEFS_PATCHES/Cap",
                "contents/0100F2C0115B6000/Faster Text",
                "pack/atmosphere/exefs_patches/_off",
                "pack/atmosphere/exefs_patches/fps",
                "pack/atmosphere/exefs_patches/hud",
            ]
        );
        let grass = convert(&s.path().join("contents/0100F2C0115B6000/Faster Text"), None).unwrap();
        assert!(!grass.exefs && grass.files.iter().any(|(p, _)| p == "romfs/a.bin"));
        let cap = convert(&s.path().join("Upper/ATMOSPHERE/EXEFS_PATCHES/Cap"), None).unwrap();
        assert_eq!(cap.id, "local/cap");
        assert!(read(&cap).iter().any(|(p, b)| p == "exefs/E0.IPS" && b == b"PATCHEOF"));
    }

    /// The files import wrote are what `patches::collect` reads: named under `exefs/`, classified against main.
    #[test]
    fn a_converted_set_is_found_by_patches_collect() {
        let s = Scratch::new("import-collect");
        let ips = b"PATCH\x00\x01\x40\x00\x01\x11EOF";
        // (a pchtxt offset counts the NSO header, as an IPS offset does, unless @flag offset_shift adds it back)
        let pchtxt = b"@nsobid-e0\n@flag offset_shift 0x100\n@enabled\n00000050 22\n";
        s.write("exefs_patches/fps/e0.ips", ips);
        s.write("exefs_patches/fps/more.pchtxt", pchtxt);
        s.write("exefs_patches/fps/readme.txt", "x");
        let c = convert(&s.path().join("exefs_patches/fps"), None).unwrap();
        let out = Scratch::new("import-collect-out");
        for (p, b) in read(&c) {
            out.write(&p, b);
        }
        let nso = bare_main();
        let mut said = Vec::new();
        let files = game_files::patches::collect(
            &nso,
            &[("local/fps".into(), out.path().to_path_buf(), true)],
            |_, _| Ok(()),
            &mut |l| said.push(l),
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].file, "e0.ips");
        assert_eq!(files[0].kind, game_files::patches::Kind::Code);
        assert_eq!(files[0].writes, [(0x40, 0x11)]);
        assert_eq!(files[1].file, "more.pchtxt");
        assert_eq!(files[1].kind, game_files::patches::Kind::Code);
        assert_eq!(files[1].writes, [(0x50, 0x22)]);
        assert_eq!(files[0].hash, format!("{:08x}", game_files::patches::fnv32(ips)));
        assert_eq!(files[0].mod_name, "local/fps");
        assert!(said.iter().any(|l| l.contains("local/fps/exefs/e0.ips")), "{said:?}");
        let list = game_files::patches::list_text(&files);
        assert!(
            list.contains(&format!("local/fps\te0.ips\t{:08x}\tcode\t", game_files::patches::fnv32(ips))),
            "{list}"
        );
    }

    /// A main large enough for the two writes above, and empty everywhere else (a write of a new byte is code).
    fn bare_main() -> game_files::nso::Nso {
        use game_files::nso::{Nso, Segment};
        Nso {
            name: "main".into(),
            build_id: "e0".into(),
            bss_size: 0,
            segments: [
                Segment { name: ".text", offset: 0, size: 0x80 },
                Segment { name: ".rodata", offset: 0x80, size: 0x80 },
                Segment { name: ".data", offset: 0x100, size: 0 },
            ],
            image: vec![0u8; 0x100],
            mod0: 0,
            bss: (0x100, 0x100),
            dynamic: std::collections::BTreeMap::new(),
            symbols: Vec::new(),
            relocs: Vec::new(),
            eh_funcs: Vec::new(),
            entries: Vec::new(),
        }
    }
}
