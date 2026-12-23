//! The read stage over the game-files and image crates: the [`GameFiles`] the builder runs with.

use crate::layout;
use crate::options::GameSource;
use crate::stages::{Check, Disk, GameFiles, GameRead, Patches, RomfsDir, RomfsPlaced};
use build_base::{Error, IoContext, Result, fsx};
use build_core::game_layout::ROMFS_NOTE;
use build_core::report::Reporter;
use game_files::nup::{self, Nup, Part};
use game_files::{checks, disk, nso, patches, romfs, title};
use std::collections::BTreeSet;
use std::path::Path;

/// The read stage.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadStage;

/// The manifest mods of `profile` whose ExeFS patches and code modules a build takes (name, folder, on), in the order
/// of its `profile.json`: a mod's `exefs/` only under the permission `exefs` with its code accepted in the profile's
/// `trust.json` as it is now, else the mod is off (`game_files::code_mods::exefs_mods`). Each mod left out goes to
/// `log`, with why. None without a profile.
pub fn manifest_mods(profile: Option<&Path>, log: &mut dyn FnMut(String)) -> Result<Vec<patches::Mod>> {
    let cache = crate::layout::cache_root(crate::env_os);
    let store = mod_store::Store::in_cache(&cache);
    let mut mods = game_files::code_mods::exefs_mods(profile, Some(store.root()), log);
    // (the profile's source mods, read through the mod store's records in the builder's cache: `--cache`'s)
    if let Some(p) = profile {
        crate::modhook::note_profile(p);
        source_mods_whole(&cache, p, log)?;
        mods.extend(modtool::profile::store_code_mods(&cache, p, log));
    }
    game_files::code_mods::in_load_order(&mut mods, profile);
    Ok(mods)
}

/// Every source mod the profile has on, whole in the store at `cache`: one a cleared cache lost fetched again by its
/// hash from its source (`modtool::service::ensure_on_mods`). One that cannot be (offline, its source gone or no
/// longer listing that release) stops the build with `mod_unavailable`, naming it and its source: the player turns it
/// off, or builds again once it can be fetched. The profile is not changed.
pub fn source_mods_whole(cache: &Path, profile: &Path, log: &mut dyn FnMut(String)) -> Result<()> {
    if modtool::profile::missing_source_mods(cache, profile).is_empty() {
        return Ok(());
    }
    let play = |_: modtool::PlayRequest| std::process::ExitCode::FAILURE;
    let confirm = |_: &modtool::Confirmation| false;
    let cx = modtool::BuilderCx {
        profile_dir: Some(profile.to_path_buf()),
        game_input: None,
        version_dir: None,
        builds_dir: None,
        release: crate::sources::carried_version(),
        cache_dir: cache.to_path_buf(),
        output: modtool::OutputMode::Text,
        play: &play,
        confirm: &confirm,
    };
    let env =
        modtool::service::Env { cx: &cx, net: modtool::net::system(&cx), id: 0, events: &|_| {}, cancelled: &|| false };
    match modtool::service::ensure_on_mods(&env) {
        Ok(fetched) => {
            for id in fetched {
                log(format!("mods: {id}: not in the cache whole: fetched again from its source by its hash"));
            }
            Ok(())
        }
        Err(u) => Err(Error::player("mod_unavailable", unavailable_text(&u))),
    }
}

/// What the player reads when a mod the profile has on cannot be had.
pub fn unavailable_text(u: &modtool::service::Unavailable) -> String {
    let from = u.source.as_deref().map_or_else(|| "no source you added offers it".to_owned(), |s| format!("from {s}"));
    format!(
        "The mod {} {} is on in this profile, but its files are not on this PC and could not be fetched again ({from}: \
         {}). Connect to the internet and build again, or turn the mod off (the Mods tab, or \
         `Longshot.exe mod remove {}`).",
        u.id, u.version, u.why.text, u.id
    )
}

impl GameFiles for ReadStage {
    fn check(&self, game: &GameSource) -> Result<Check> {
        let (ok, build, text) = match game {
            GameSource::Nup(p) => checks::check(Some(p), None)?,
            GameSource::Folder { exefs, .. } => checks::check(None, Some(exefs))?,
        };
        Ok(Check { ok, build, text })
    }

    fn disk(&self, folder: &Path) -> Disk {
        Disk { free: disk::free_bytes(folder), spinning: disk::spinning(folder) }
    }

    fn check_writable(&self, out: &Path) -> Result<()> {
        checks::check_writable(out)
    }

    fn read_exefs(&self, game: &GameSource, exefs: &Path, staging: &Path, r: &Reporter) -> Result<GameRead> {
        read_exefs_of(game, exefs, staging, r, &[checks::SUPPORTED_BUILD])
    }

    fn patches(
        &self,
        exefs: &Path,
        profile: Option<&Path>,
        tables: &Path,
        hle: &BTreeSet<String>,
        r: &Reporter,
    ) -> Result<Patches> {
        let main = nso::Nso::load(&exefs.join("main"))?;
        let mods = manifest_mods(profile, &mut |l| r.log(l))?;
        // (the mods' code modules, placed where the console's loader puts them: image::build::layout)
        let mut modules = game_files::modules::collect(&mods, &mut |l| r.log(l));
        let files = patches::collect(
            &main,
            &mods,
            |files, written| {
                // (the mods whose modules can't be had together left out first: nothing of theirs takes part in what
                // follows)
                let mut said = image::fits::Said::default();
                if image::fits::needed(&modules) {
                    let game = nso::load_exefs(exefs)?;
                    said = image::fits::keep(&game, &mut modules, files, written, hle, &mut |l| r.log(l))?;
                    for (_, text) in &said.left {
                        r.warn("mod_left_out", text);
                    }
                    for (_, text) in &said.unsure {
                        r.warn("mod_not_sure", text);
                    }
                }
                if !files.is_empty() {
                    crate::clashes::refuse(&main, &sites::Tables::new(tables), files)?;
                }
                said.undo_no_code(&main, files, written);
                Ok(())
            },
            &mut |l| r.log(l),
        )?;
        let switched = files.iter().filter_map(|f| f.switch).collect::<BTreeSet<_>>().len();
        if switched > 0 {
            let code: BTreeSet<&str> = files
                .iter()
                .filter(|f| f.switch.is_some() && f.kind == patches::Kind::Code)
                .map(|f| f.mod_name.as_str())
                .collect();
            r.log(format!(
                "exefs: {switched} mod(s) built in behind a switch, {} of them with code (the game sets them at its \
                 start)",
                code.len()
            ));
        }
        let mut result = Patches { files, modules, ..Patches::default() };
        result.update_lists(&main);
        Ok(result)
    }

    fn image(&self, exefs: &Path, p: &mut Patches, hle: &BTreeSet<String>, image: &Path, r: &Reporter) -> Result<()> {
        let opts = image::build::Options { hle: hle.clone(), ..Default::default() };
        let game = nso::load_exefs(exefs)?;
        let modules = image::build::layout(game, &mut p.modules, &opts, &mut |line| r.log(line))?;
        let built = image::build::Image::build(modules, &p.files, &opts)?;
        built.write(image)?;
        r.log(format!(
            "image: {} modules, {} MB, {} hooks, {} unresolved imports",
            built.modules.len(),
            built.mem.len() >> 20,
            built.hooks.len(),
            built.unresolved.len()
        ));
        Ok(())
    }

    fn romfs(&self, game: &GameSource, out: &Path, staging: &Path, r: &Reporter) -> Result<RomfsPlaced> {
        let own = [romfs::INDEX_FILE, romfs::INDEX_NOTE, checks::DAMAGED_NOTE, ROMFS_NOTE];
        match game {
            GameSource::Nup(p) => {
                let n = Nup::open(p)?;
                let t = n.pick_title(None)?;
                std::fs::create_dir_all(staging).at(staging)?;
                // (the game folder's own index, of this .nup, taken as the staged one's start: a work folder made
                // anew, or the first build that stages it, indexes nothing again)
                if !staging.join(romfs::INDEX_FILE).is_file()
                    && build_core::game_layout::data(out).join(romfs::INDEX_FILE).is_file()
                {
                    let _ = romfs::reuse(&build_core::game_layout::data(out), staging, &n);
                }
                let (done, kept) = romfs::index_or_keep(&n, t, staging, &mut |_| {})?;
                if kept {
                    r.log("romfs: the index is of this package, made by these rules: kept");
                }
                let index = romfs::Index::open(&staging.join(romfs::INDEX_FILE))?;
                checks::check_game_romfs(&checks::Romfs::Index(&index), &format!("Your game file {}", p.display()))?;
                let note = staging.join(checks::DAMAGED_NOTE);
                // (an earlier build's from a dump read in place: the index is what the game reads now)
                fsx::remove_file(&staging.join(ROMFS_NOTE))?;
                if done.stand_ins.is_empty() {
                    fsx::remove_file(&note)?;
                } else {
                    fsx::write_atomic(&note, checks::damaged_note(&done.stand_ins).as_bytes())?;
                    checks::unresolved(&done.stand_ins)?;
                }
                // (the game reads a romfs folder beside it before the index (host/hos_main.c): a stale dump's folder
                // would win over the .nup. One the builder made goes at the swap; a player's own stays, said)
                let romfs_dir = if !out.join("romfs").is_dir() {
                    RomfsDir::None
                } else if crate::folder::romfs_made_here(out) {
                    RomfsDir::Remove
                } else {
                    RomfsDir::Theirs
                };
                Ok(RomfsPlaced {
                    files: done.entries,
                    bytes: done.bytes,
                    stood_in: done.stand_ins.iter().map(|s| s.damaged.clone()).collect(),
                    romfs_dir,
                    // (what an old build had and this one has none of: a damaged list, a dump's folder's name)
                    remove: [ROMFS_NOTE]
                        .into_iter()
                        .chain(done.stand_ins.is_empty().then_some(checks::DAMAGED_NOTE))
                        .map(str::to_string)
                        .collect(),
                })
            }
            GameSource::Folder { romfs: from, .. } => {
                checks::check_romfs_folder(from)?;
                checks::refuse_dump_links(from)?;
                // (a folder's romfs: no index read over it, staged or in the game folder, where it goes at the swap)
                for f in own {
                    fsx::remove_file(&staging.join(f))?;
                }
                // (a romfs folder already in the game folder that the builder did not make is the player's own: the
                // links would write over its files, and the note would then take the whole folder for the builder's)
                let dir = out.join("romfs");
                let there = dir.symlink_metadata().is_ok();
                let empty = std::fs::read_dir(&dir).is_ok_and(|mut e| e.next().is_none()) && !dir.is_symlink();
                if there && !empty && !crate::folder::romfs_made_here(out) {
                    return Err(Error::player(
                        "romfs_folder_theirs",
                        format!(
                            "The game folder already has a romfs folder, {}, that the builder did not make: it is \
                             yours, and a build from your dump would write over it. Move it out of the game folder, \
                             or choose another game folder, then build again.",
                            dir.display()
                        ),
                    ));
                }
                place_dump(from, out, staging, &own, r, &|a, b| std::fs::hard_link(a, b), on_share)
            }
        }
    }
}

/// A dump's romfs `from` made the game folder `out`'s: hard-linked beside its `romfs/`, to take that folder's place
/// at the swap, or, where `link` is refused (the dump on another drive, a file system without links), read where it
/// is, named in `staging`. Never copied, but from a network share (`share` says whether it is one), which the Windows
/// sandbox can't let the game read. The installed `romfs/` is not touched here: the installed game reads it.
fn place_dump(
    from: &Path,
    out: &Path,
    staging: &Path,
    own: &[&str],
    r: &Reporter,
    link: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    share: fn(&Path) -> bool,
) -> Result<RomfsPlaced> {
    let (dir, new) = (out.join("romfs"), out.join(crate::folder::ROMFS_NEW));
    // (a stopped build's)
    crate::folder::drop_swap_folder(out, crate::folder::ROMFS_NEW);
    let files = fsx::files_under(from)?;
    let mut remove: Vec<String> = own.iter().map(|f| f.to_string()).collect();
    // (linked whole already, by an earlier build: nothing to make, so an update that changes nothing stays quick)
    if !files.is_empty() && files.iter().all(|rel| fsx::same_file(&from.join(rel), &dir.join(rel))) {
        return Ok(RomfsPlaced { files: files.len(), remove, ..RomfsPlaced::default() });
    }
    let files = files.len();
    crate::folder::clear_swap_name(out, crate::folder::ROMFS_NEW)?;
    std::fs::create_dir_all(&new).at(&new)?;
    crate::folder::note_swap_folder(out, crate::folder::ROMFS_NEW, &new)?;
    let replaced = RomfsPlaced { files, romfs_dir: RomfsDir::Replace, remove: remove.clone(), ..Default::default() };
    let Some(refused) = fsx::link_tree_with(from, &new, link)? else { return Ok(replaced) };
    // (its whole path, links and `..` resolved, in the spelling the game and its sandbox take: a launcher's
    // canonicalized path is `\\?\X:\...`)
    let whole = layout::plain(std::fs::canonicalize(from).at(from)?);
    if share(&whole) {
        copy_from_share(from, &new, out, r)?;
        return Ok(replaced);
    }
    crate::folder::drop_swap_folder(out, crate::folder::ROMFS_NEW);
    read_in_place(&whole, staging)?;
    remove.retain(|f| f != ROMFS_NOTE);
    // (an earlier build's folder goes at the swap)
    let romfs_dir = if dir.symlink_metadata().is_ok() { RomfsDir::Remove } else { RomfsDir::None };
    r.warn(
        "romfs_in_place",
        format!(
            "The game reads the romfs from your dump, as it can't be linked into the game folder ({refused}): keep {} \
             where it is.",
            whole.display()
        ),
    );
    Ok(RomfsPlaced { files, romfs_dir, remove, ..RomfsPlaced::default() })
}

/// Whether `path` (canonical, plain) is on a network share: Windows' `\\server\share\...`, which a mapped drive
/// resolves to too.
fn on_share(path: &Path) -> bool {
    let text = path.to_string_lossy();
    cfg!(windows) && text.starts_with(r"\\") && (!text.starts_with(r"\\?\") || text.starts_with(r"\\?\UNC\"))
}

/// A share's romfs copied into the game folder's `dir`, once there is room for it.
fn copy_from_share(from: &Path, dir: &Path, out: &Path, r: &Reporter) -> Result<()> {
    let size: u64 = fsx::files_under_with_metadata(from)?.iter().map(|(_, m)| m.len()).sum();
    let gb = |n: u64| n as f64 / 1e9;
    if let Some(free) = disk::free_bytes(out).filter(|&free| free < size) {
        return Err(Error::player(
            "romfs_no_room",
            format!(
                "Your dump is on a network share, so its files have to be copied into the game folder: {:.1} GB, and \
                 {:.1} GB is free there. Free some space, move the dump to a drive of this PC, or build from your .nup \
                 file.",
                gb(size),
                gb(free)
            ),
        ));
    }
    r.warn(
        "romfs_copied",
        format!("Your dump is on a network share, so its romfs is copied into the game folder: {:.1} GB.", gb(size)),
    );
    fsx::link_tree(from, dir)?;
    Ok(())
}

/// `romfs`, a dump's (canonical, plain), named in `staging` for the game to read where it is ([`ROMFS_NOTE`]).
fn read_in_place(romfs: &Path, staging: &Path) -> Result<()> {
    let Some(text) = romfs.to_str().filter(|t| build_core::game_layout::romfs_path_fits(t)) else {
        return Err(Error::player(
            "romfs_path_unreadable",
            format!(
                "The game can't be told where your dump is: its path is too long, or has characters that are no text: \
                 {}. Move or rename the folder, then build again.",
                romfs.display()
            ),
        ));
    };
    std::fs::create_dir_all(staging).at(staging)?;
    fsx::write_atomic(&staging.join(ROMFS_NOTE), text.as_bytes())
}

impl Patches {
    /// Describe the same selection to the image stage, the Mods tab and the game's switch loader.
    pub(crate) fn update_lists(&mut self, main: &nso::Nso) {
        self.applied = self.files.iter().filter(|f| f.takes()).count();
        self.list = if self.files.is_empty() { String::new() } else { patches::list_text(&self.files) };
        self.switches = game_files::switches::table_text(main, &self.files).unwrap_or_default();
    }
}

/// The game's name and icon as the read stage kept them: staged in `staging`, else (a dump's build, which reads no
/// title, or the first build that stages it) as the game folder `out` has them.
pub fn title_of(staging: &Path, out: &Path) -> (Option<String>, Option<Vec<u8>>) {
    match title::kept(staging) {
        (None, None) => title::kept(&build_core::game_layout::data(out)),
        kept => kept,
    }
}

/// The read stage's exefs ([`GameFiles::read_exefs`]) for a game of one of `builds` (each a build id's start): the
/// builder's own asks for the supported build alone; a test's synthetic game is a build of its own
/// (builder/crates/synthetic-game). The game's name and icon are kept in `staging` (the finish's folder: the game
/// folder gets them at the swap).
pub fn read_exefs_of(
    game: &GameSource,
    exefs: &Path,
    staging: &Path,
    r: &Reporter,
    builds: &[&str],
) -> Result<GameRead> {
    // (made again from nothing: a module an earlier build or another dump left would be loaded with these)
    fsx::remove_tree(exefs)?;
    let mut read = GameRead::default();
    match game {
        GameSource::Nup(p) => {
            let n = Nup::open(p)?;
            let t = n.pick_title(None)?;
            // (beside its place, then renamed: a read stopped half way leaves no exefs that looks whole)
            let part = exefs.with_extension("part");
            fsx::remove_tree(&part)?;
            nup::extract(&n, t, &part, Some(Part::Exefs), &mut |_| {})?;
            fsx::rename(&part.join(Part::Exefs.name()), exefs).at(exefs)?;
            fsx::remove_tree(&part)?;
            // (the game's own name and icon: nothing here stops a build)
            match title::from_nup(&n) {
                Ok(Some((name, icon))) => {
                    title::keep(staging, &name, icon.as_deref())?;
                    read.title = Some(name);
                }
                Ok(None) => {}
                Err(e) => r.log(format!("the game's name and icon could not be read from the package ({e})")),
            }
        }
        GameSource::Folder { exefs: from, .. } => {
            checks::refuse_dump_links(from)?;
            fsx::copy_tree(from, exefs)?; // (unpacked in the copy: the player's dump stays as it is)
            for rel in fsx::files_under(exefs)? {
                nso::unpack_in_place(&exefs.join(rel))?;
            }
        }
    }
    checks::check_modules(exefs)?;
    checks::check_build_in(exefs, builds)?;
    read.build_id = checks::main_build_id(exefs)?;
    let (name, icon) = title::kept(staging);
    r.log(format!(
        "the game: build {}, named {}, {}",
        &read.build_id[..read.build_id.len().min(8)],
        name.as_deref().unwrap_or("Longshot"),
        if icon.is_some() { "with its icon" } else { "no icon" }
    ));
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_core::report::Format;

    /// A stand-in dump's romfs: the names the check looks for, nothing of the game's.
    fn stand_in_dump(romfs: &Path) {
        std::fs::create_dir_all(romfs.join("Pack")).unwrap();
        std::fs::create_dir_all(romfs.join("System/Resource")).unwrap();
        std::fs::create_dir_all(romfs.join("System/HeapSize")).unwrap();
        std::fs::write(romfs.join("Pack/ZsDic.pack.zs"), b"stand-in").unwrap();
        std::fs::write(romfs.join("System/HeapSize/Default.Nin_Ounce_NVN2.HeapDef.byml.zs"), b"stand-in").unwrap();
    }

    #[test]
    fn a_dump_s_build_takes_no_romfs_folder_of_the_player_s() {
        let d = crate::scratch("romfs-theirs");
        let (dump, out, staging) = (d.join("dump/romfs"), d.join("out"), d.join("staging"));
        stand_in_dump(&dump);
        let game = GameSource::Folder { romfs: dump.clone(), exefs: d.join("dump/exefs") };
        let r = Reporter::to(Format::Json, Box::new(std::io::sink()));
        // (the player's own romfs folder, a mod's files in it: refused, and every file of it as it was)
        std::fs::create_dir_all(out.join("romfs/Pack")).unwrap();
        std::fs::write(out.join("romfs/Pack/ZsDic.pack.zs"), b"theirs").unwrap();
        let e = ReadStage.romfs(&game, &out, &staging, &r).unwrap_err();
        assert!(matches!(e, Error::Player { code: "romfs_folder_theirs", .. }), "{e}");
        assert_eq!(std::fs::read(out.join("romfs/Pack/ZsDic.pack.zs")).unwrap(), b"theirs");
        assert!(!crate::folder::romfs_made_here(&out), "not taken for the builder's");
        // (none there: made, and noted the builder's; a build after links it again)
        let build = || swapped(&out, ReadStage.romfs(&game, &out, &staging, &r).unwrap());
        fsx::remove_tree(&out.join("romfs")).unwrap();
        build();
        assert!(crate::folder::romfs_made_here(&out));
        assert!(fsx::same_file(&out.join("romfs/Pack/ZsDic.pack.zs"), &dump.join("Pack/ZsDic.pack.zs")));
        build();
        // (an empty one, as a stopped build or the player's mkdir leaves it: nothing to lose, made the builder's)
        fsx::remove_tree(&out.join("romfs")).unwrap();
        std::fs::remove_file(out.join(crate::folder::RECORD_FILE)).unwrap(); // (its note: the record's files)
        std::fs::create_dir_all(out.join("romfs")).unwrap();
        build();
        assert!(crate::folder::romfs_made_here(&out));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// What a build's swap does with what the read stage placed.
    fn swapped(out: &Path, placed: RomfsPlaced) {
        crate::folder::RomfsSwap::begin(out, placed.romfs_dir).unwrap().commit();
    }

    /// A rebuild leaves the installed `romfs/` as it was until its swap, and a swap that fails puts it back.
    #[test]
    fn a_rebuild_leaves_the_installed_romfs_until_its_swap() {
        let d = crate::scratch("romfs-swap");
        let (old, new, out, staging) = (d.join("old/romfs"), d.join("new/romfs"), d.join("out"), d.join("staging"));
        stand_in_dump(&old);
        stand_in_dump(&new);
        let r = Reporter::to(Format::Json, Box::new(std::io::sink()));
        let link = |a: &Path, b: &Path| std::fs::hard_link(a, b);
        let place = |from: &Path| place_dump(from, &out, &staging, &[ROMFS_NOTE], &r, &link, |_| false).unwrap();
        let installed_is =
            |dump: &Path| fsx::same_file(&out.join("romfs/Pack/ZsDic.pack.zs"), &dump.join("Pack/ZsDic.pack.zs"));
        swapped(&out, place(&old));
        assert!(installed_is(&old));
        let placed = place(&new);
        assert!(installed_is(&old), "the build in progress changes nothing the installed game reads");
        drop(crate::folder::RomfsSwap::begin(&out, placed.romfs_dir).unwrap());
        assert!(installed_is(&old), "a swap that did not finish is undone");
        swapped(&out, placed);
        assert!(installed_is(&new) && crate::folder::romfs_made_here(&out));
        // (a link refused part way: the installed folder stays whole until the swap takes it out)
        let some = std::cell::Cell::new(0);
        let part = |a: &Path, b: &Path| {
            some.set(some.get() + 1);
            if some.get() > 1 { Err(std::io::Error::other("refused")) } else { std::fs::hard_link(a, b) }
        };
        let placed = place_dump(&old, &out, &staging, &[ROMFS_NOTE], &r, &part, |_| false).unwrap();
        assert!(installed_is(&new) && !out.join(crate::folder::ROMFS_NEW).exists());
        swapped(&out, placed);
        assert!(!out.join("romfs").exists() && !crate::folder::romfs_made_here(&out));
        // (a player's own folder under a name a swap uses: left as it is, and the build says so)
        let theirs = |name: &str| {
            std::fs::create_dir_all(out.join(name)).unwrap();
            std::fs::write(out.join(name).join("theirs"), b"theirs").unwrap();
        };
        theirs(crate::folder::ROMFS_NEW);
        let e = place_dump(&old, &out, &staging, &[ROMFS_NOTE], &r, &link, |_| false).unwrap_err();
        assert!(matches!(e, Error::Player { code: "romfs_folder_theirs", .. }), "{e}");
        assert!(out.join(crate::folder::ROMFS_NEW).join("theirs").is_file());
        std::fs::remove_dir_all(out.join(crate::folder::ROMFS_NEW)).unwrap();
        swapped(&out, place(&old));
        // (noted for a move that then failed: the note is of that folder, not of whatever takes the name later)
        crate::folder::note_swap_folder(&out, crate::folder::ROMFS_OLD, &out.join("romfs")).unwrap();
        theirs(crate::folder::ROMFS_OLD);
        let placed = place(&new);
        assert!(crate::folder::RomfsSwap::begin(&out, placed.romfs_dir).is_err());
        assert!(out.join(crate::folder::ROMFS_OLD).join("theirs").is_file() && installed_is(&old));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A refused link, whatever drives this PC has: the dump is named for the game, nothing is copied, and the game
    /// folder's `romfs/` is forgotten with it, so one the player puts there later stays theirs.
    #[test]
    fn a_refused_link_names_the_dump_and_forgets_the_folder_it_made() {
        let d = crate::scratch("romfs-refused");
        let (dump, out, staging) = (d.join("dump/romfs"), d.join("out"), d.join("staging"));
        stand_in_dump(&dump);
        let r = Reporter::to(Format::Json, Box::new(std::io::sink()));
        let refused = |_: &Path, _: &Path| Err(std::io::Error::other("refused"));
        let placed = place_dump(&dump, &out, &staging, &[ROMFS_NOTE], &r, &refused, |_| false).unwrap();
        assert!(!out.join("romfs").exists() && !out.join(crate::folder::ROMFS_NEW).exists());
        assert!(placed.remove.is_empty(), "the note this build installs is not removed");
        let noted = build_core::game_layout::romfs_noted(&staging.join(ROMFS_NOTE)).unwrap();
        assert_eq!(noted, layout::plain(std::fs::canonicalize(&dump).unwrap()));
        std::fs::create_dir_all(out.join("romfs")).unwrap();
        std::fs::write(out.join("romfs/theirs"), b"theirs").unwrap();
        assert!(!crate::folder::romfs_made_here(&out), "the player's folder is not taken for the builder's");
        // (a share's is copied, the Windows sandbox reading none)
        let (out, staging) = (d.join("out-share"), d.join("staging-share"));
        swapped(&out, place_dump(&dump, &out, &staging, &[ROMFS_NOTE], &r, &refused, |_| true).unwrap());
        assert!(out.join("romfs/Pack/ZsDic.pack.zs").is_file() && !staging.join(ROMFS_NOTE).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A dump on another file system than the game folder, where no hard link can be made: its romfs is not copied
    /// into the game folder (26 GB, issue 3695), the game is told where to read it instead. Needs a second file system
    /// to refuse the link: /dev/shm, where it is not the one the scratch folder is on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dump_that_can_t_be_linked_is_read_where_it_is_not_copied() {
        use std::os::unix::fs::MetadataExt;
        let d = crate::scratch("romfs-no-link");
        let shm = Path::new("/dev/shm");
        if shm.metadata().map_or(true, |m| m.dev() == d.metadata().unwrap().dev()) {
            eprintln!("not tried: /dev/shm is not a second file system here");
            return;
        }
        let far = shm.join(format!("build-driver-romfs-no-link-{}", std::process::id()));
        let (dump, out, staging) = (far.join("dump/romfs"), d.join("out"), d.join("staging"));
        stand_in_dump(&dump);
        std::fs::create_dir_all(&staging).unwrap();
        let game = GameSource::Folder { romfs: dump.clone(), exefs: far.join("dump/exefs") };
        let r = Reporter::to(Format::Json, Box::new(std::io::sink()));
        let placed = ReadStage.romfs(&game, &out, &staging, &r);
        let copied = out.join("romfs/Pack/ZsDic.pack.zs").exists();
        let named = std::fs::read_to_string(staging.join("longshot_romfs.dir"));
        std::fs::remove_dir_all(&far).unwrap();
        placed.unwrap();
        assert!(!copied, "the romfs was copied into the game folder");
        assert!(!out.join("romfs").exists(), "no part of a romfs folder is left to be read before the dump's");
        assert_eq!(Path::new(&named.unwrap()), dump);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_profiles_accepted_manifest_mods_are_its_exefs_mods_in_its_order() {
        let d = crate::scratch("manifest-mods");
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        for m in ["one", "two"] {
            put(&format!("mods/{m}/mod.toml"), format!("id = \"x/{m}\"\npermissions = [\"exefs\"]\n").as_bytes());
            put(&format!("mods/{m}/exefs/E0.ips"), b"PATCHEOF");
        }
        put("mods/old/exefs/E0.ips", b"PATCHEOF");
        put("profile.json", br#"{"v":1,"mods":[{"id":"x/two","on":true},{"id":"x/one","on":false}]}"#);
        let hash = |_: &str| game_files::code_mods::code_hash(&[("exefs/E0.ips".to_owned(), b"PATCHEOF".to_vec())]);
        let from = |m: &str| {
            ::code_mods::from_content(&::code_mods::InTree { tree: &::code_mods::Fs, dir: &d.join("mods").join(m) })
        };
        put(
            "trust.json",
            format!(
                r#"{{"mods":[{{"id":"x/one","from":"{}","accepted":"{}"}},{{"id":"x/two","from":"{}","accepted":"{}"}}]}}"#,
                from("one"),
                hash("one"),
                from("two"),
                hash("two")
            )
            .as_bytes(),
        );
        let got: Vec<(String, bool)> = manifest_mods(Some(&d), &mut |_| {})
            .unwrap()
            .into_iter()
            .map(|(n, p, on)| {
                assert!(p.starts_with(d.join("mods")));
                (n, on)
            })
            .collect();
        assert_eq!(got, [("x/two".to_string(), true), ("x/one".to_string(), false)], "the list's order and switches");
        assert!(manifest_mods(None, &mut |_| {}).unwrap().is_empty(), "no profile: none");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
