# Mods

The player page is [using mods](../../user/using-mods.md). This page is the loader's contract: what counts as a mod,
which file wins, and what the loader does not do.

## Two mod formats

A **manifest mod** is a folder with `mod.toml` in a profile's `mods/` (the Mod API's; the [profile](profiles.md) the
game plays). A mod made for emulators keeps **their layout** (bare `romfs/`, `exefs/` and `cheats/` folders,
`local/<name>/`, `contents/<title id>/<name>/`) and needs no conversion:

- **Its RomFS files and cheats** are the game's loader's (`api::loader`), below.
- **Its code** (the patch files and code modules in `exefs/`) makes it a code mod `local/<its path>`, with the
  permission `exefs` (`code_mods::find` and `plain_code`, the builder's and the game's one rule). Like a manifest mod's,
  it is built in only once the player accepted it as it is now (`trust.json`; the Mods tab or `mod allow`); until
  then the rest of the mod loads. A `sites.toml` in such a folder is not read.
- **A converted copy** (`Longshot.exe mod import <folder>`, still there for who wants a manifest mod) takes the original's place in the build while it
  brings the code (switched on, accepted, the same patch files and modules byte for byte), so the patches are applied
  once. Off or not accepted, the original stays a mod of its own. A folder already named as its copy's slug shares the
  copy's id, and the copy alone is the mod.
  Import takes a folder or a `.zip` (a 7z or RAR is extracted first: the launcher stages one into a folder). It copies
  the files one by one (never into memory) into a folder beside the mod's, which takes its place only once complete,
  so a large mod of the player's own disk (a randomizer of whole game files) imports as it does by hand: no byte
  limit, at most `files::FILES_MAX` (500,000) files with its `mod.toml`, each at most `mod_store::FILE_MAX` (4 GiB),
  refused when the disk has not room for it; a zip keeps the archive reader's checks (each entry's ratio and declared
  size, its paths, no links). `mod add` (a package or a folder of the player's own disk) has no byte limit either: a
  package is copied once into a scratch folder of the cache, and that copy is read, checked and kept (the file given
  may be written again meanwhile); it is kept as a package only when the game's own reader takes it (its limits), else
  unpacked into a folder of the profile; a folder's files are copied into a folder beside the mod's, which takes its
  place once complete (a mod added again from its own folder keeps it). A package's files are unpacked each into a
  file of its own, named by its place in the archive, so the mod keeps the archive's names (a disk that ignores case
  would join `assets/` and `Assets/`), and the mod's top folder in a zip is chosen by the names that ship (a
  `__MACOSX/` beside it does not count). A download (a release's file, an `.lsmod` source, a git host's archive of a commit) is
  at most `download::DOWNLOAD_MAX` (8 GiB): streamed to a file of the cache as it arrives and hashed on the way
  (never held in memory), refused before a byte is written when the server says more or the cache's disk has no room
  for it, stopped where the body runs past either, and its file removed on any error; a try that fails in a way that may
  pass (a timeout, a connection cut) is tried again from the start, a new file each time (curl's own retries are off:
  they would join two tries' bytes); a cancel is seen through the unpacking and the hashing too; it is then unpacked from the
  file as above, the mod's files (a package's, a git checkout's) at most 8 GiB together. The launcher keeps its own
  limits (its `src/mods/pick.rs`).
- **A patch set** (a console pack's `atmosphere/exefs_patches/<name>/`, its `.ips` and `.pchtxt` in the folder itself,
  no `exefs/`) is the exception: it brings no code until it is imported. `Longshot.exe mod import <folder>` copies its
  files into a manifest mod's `exefs/`, with the permission `exefs`; until then the game's loader takes it as a mod of
  this layout, and its row in the Mods tab says to import the folder. Once a manifest mod has its patch files, byte for
  byte under the names import gives them (`code_mods::patch_set_files`), on or not, the row says it was imported and
  that the folder can be removed.

| Code | What it does |
|---|---|
| [`game/crates/api/src/loader`](../../../game/crates/api/src/loader) | Finds mods (the profile's `mods/`, its source mods, `LONGSHOT_DEV_MODS`) and reads their order and switches from the profile's `profile.json` at `game_init` (`Loader::scan`), with the ExeFS patches' state; `source.rs` says where an entry's files are (a manual mod's folder, the mod store); `trust.rs` reads the profile's `trust.json`; publishes the start's RomFS layers (`Loader::publish_layers`); gives the Mods tab its rows (`tab`) and takes its edits; `list.rs` reads and writes `profile.json`'s `"mods"` |
| [`game/crates/content/src/layers.rs`](../../../game/crates/content/src/layers.rs) | The RomFS layers: which mod's file each RomFS path is served, through `hos_mods_romfs` (`game/crates/longshot-game/src/romfs.rs`) |
| [`host/nn_fs.c`](../../../host/nn_fs.c) | Asks `hos_mods_romfs` for every RomFS open, and lists mod-only entries in a folder (`hos_mods_dir_extras`) |
| [`host/prompts.c`](../../../host/prompts.c) | Merges the button prompts' entries into the last mod's own size table when no merged table is served |
| [`game/mods/cheats`](../../../game/mods/cheats) | The cheats system mod: runs the mods' Atmosphere cheats |
| [`builder/crates/game-files/src/patches.rs`](../../../builder/crates/game-files/src/patches.rs) | Reads the code mods' ExeFS patches at build time (build-driver's `clashes.rs` refuses those that would stop a hook site); the image (`builder/crates/image`'s `build`) writes them into `main` before it is relocated and lifted |
| `game/mods/mods-tab` | The Insert menu's Mods tab, a TypeScript system mod over `longshot/mods-host` (`game/crates/longshot-game/src/mods_host.rs`): the loader's rows, its edits by id |

## What a mod is (the game's loader, the emulators' layout)

For the game's loader, a folder holding a `romfs`, `romfslite`, `romfs_ext`, `exefs` or `cheats` folder, or a patch set
(`exefs_patches/<name>/` with `.ips` or `.pchtxt` in the folder). Files under `romfs` (and `romfslite`, under it)
replace or add to the game's RomFS; the game still has to understand them. A `romfs/<path>.lspatch` is an asset patch of
the game's file at `<path>` (or, where the mod's content stage made a file there, such as an alias's copy, of that
file, even at a path the game has a file of: the copy is what the mod serves there), and `romfs_ext/<path>.ips` and `.stub` patch or remove a file as the emulators do
([files.md](../../modding/files.md#asset-patches)). The loader reads no manifest and checks no format or file
type, and no host code runs from a mod.

- **ExeFS patches** (`exefs/*.ips`, IPS32, `exefs/*.pchtxt`) are applied when the game is built, since its code is
  compiled ahead of time, once the player accepted them ([two mod formats](#two-mod-formats)); a patch set's once it
  is imported. The build's read stage reads the patches of the mods that are on (and of mods off,
  behind a switch the game sets at its start: `exefs_switch.txt`, `game_files::switches`; a function a switched mod's
  code changes is translated for each state of its switches, [switching a code mod](builder.md#switching-a-code-mod))
  and writes them into `main` before it relocates it, the lift translates the patched code, and `exefs_patches.txt` in the game folder lists what
  was applied. A file is for the game when its build id (an IPS file's name, a pchtxt's `@nsobid`) is `main`'s. A new
  or changed patch file applies at the next build (play's, or `longshot-builder build --profile`). Turning a mod
  on or off applies its switched files at the next start. Files fixed at build time need a build to change state.
  The Mods tab and the log say which files wait for a build. Changed instructions and jump-table entries can both change a
  function's unit ([the builder](builder.md#the-lifts-cache)). A write outside `main`'s image or into the dynamic
  linker's tables makes the whole file unsupported; bytes into a relocated word are left out and counted in the file's
  line. Where files write different values at the same place, the build log and their notes on the Mods tab name the
  files and the range (a note names three overlaps and counts the others). The lowest file in the list wins every
  byte it writes, including any it restores to the game's value.
  A hook entered by `BL` sometimes ends with `B` to the instruction after that call. The builder writes `RET` there
  so the translated caller runs its continuation once. It checks the final patch writes for a routine made of patched
  instructions with that call as its only known entry, including when other files are switched off or refused. A complete
  instruction written by a code patch still counts when its bytes match the game's. Each file that
  supplies the branch (two mods with the same hook, each behind its own switch, both do) owns the return in both the
  image and the switch table. A mod that is off and built out takes no part. Its note and the build log name the
  branch and the call, or explain why the branch stays. A routine that only jumps on through a register (a trampoline
  to a code module's hook, or a tail call to the function the `BL` called) has no branch back and stays quiet.
- **Cheats** (`cheats/<build id>.txt`, the first 8 bytes of the code's build id in hex, any case) are listed on their
  mod's page in the Mods tab and switched there. Data cheats run every presented frame in a VM after Atmosphere's (opcodes 0 to
  A and C0 to C3); `{Master}` cheats are always on. A cheat that writes the game's code is listed as not supported.
  Their switches are the cheats mod's own (its global storage, a key a cheat); a list's older `"cheats"` is not read
  (a key of the file kept as it is).

## Discovery and order

- **Root.** The profile's `mods/` (`LONGSHOT_PROFILE`: [profiles](profiles.md)), the folder that holds its manual
  mods. A run without a profile has no player's mods: the system mods alone, and nothing is written (the log says
  `mods: no profile (LONGSHOT_PROFILE): ...`). `LONGSHOT_DEV_MODS` (mod folders joined by the OS's path separator; set
  by `longshot-builder mod run` (`Longshot.exe mod run` in a version folder) and the game's test mode) adds development mods: loaded beside the
  profile's, on, never written into its list. The game folder's `mods/` is not read by the loader.
- **Depth.** A mod sits one to four levels below the root, e.g. `mods/<name>/romfs` or
  `mods/contents/<title id>/<name>/romfs`. The search does not go below a folder it took as a mod.
- **Off.** A folder whose name starts with `-` or `_` is skipped with everything below it (logged as off); one starting
  with `.` is skipped silently. Prefixes inside a mod's `romfs` mean nothing. The Mods tab switches a mod off too.
- **Switch.** A mod copied into `mods/` starts off ([profiles](profiles.md#mods)).
- **Order.** The order is the list's: the Mods tab's, the last to supply a path wins. An archive several mods ship
  whole (a `.zs` whose game file is a SARC) is the exception: it is served as one archive, each file inside it from
  the mod that changed it, and the last to supply a path wins only where several changed that same file inside it.
  A mod the list does not name goes after the named ones, by its path below the root, ignoring case, and is written
  into the list (a manual mod
  with `"path": "mods/<its folder>"`). With an empty list the order is the paths', so numbering mods (`01-...`,
  `02-...`) at one level still sets it.
- **The list.** The profile's `profile.json` is the only list: its `"mods"`, each entry's switch under `"on"`
  ([profiles](profiles.md#mods)). An entry is a manual mod, `{ "id", "path": "mods/<name>", "on" }`, the folder
  `<profile>/mods/<name>`, or a source mod, `{ "id", "version", "hash", "on" }`, a version the builder installed in
  its mod store, read in place through the store's record (`store_disk.rs`'s `StoreDisk`, at the folder `pin_dir`
  names) when the builder names the store (`LONGSHOT_MOD_STORE`); a pin the store does not hold whole with that hash
  is said and left out. Without the store there are no source mods: one log line (`mods: no mod store
  (LONGSHOT_MOD_STORE): the profile's <n> source mods are left out, their entries kept`). The game writes only what the tab changed, onto the file as it is
  then, written in place; the profile's other keys, keys of an entry it doesn't know and entries of mods that aren't
  there are kept, in their places, and the file is never put aside. Files of 1 MB or more are refused. No `mods.json`
  (nor `longshot_mods.txt`, the list of builds before it) is read, and the builder reads the profile it was given.
- **The trust file.** The profile's `trust.json` is the only one ([the sandbox](sandbox.md#the-trust-file)): the code
  a player accepted and the unsafe tier's grants, each entry counting only for the copy of the mod its `"from"` names
  ([the trust file](sandbox.md#the-trust-file)). A run without a profile has none.
- **Lookup.** Paths are matched with `/` and lower case. Two files in one mod that differ only by case: which wins is
  not defined.
- **Links.** Inside a mod, links to folders (including a linked `romfs`) are not followed; links to files are. Finding
  the mods does not check for links: a mod folder, or a folder above it, that is a link is followed.
- **Limits.** At most 32 folder levels inside a `romfs`; a RomFS path is bounded by `HOS_ROMFS_PATH` (1024 bytes,
  `host/romfs.h`), and a mod's file whose host path does not fit `MAX_PATH` is left out, with a log line.
- **While the game runs.** Mods are indexed at start. A mod of scripts, or of files, ReShade presets, textures or Menu themes alone, added or removed, on disk or
  in `profile.json`, is taken in or out as the game runs; any other applies at the next start
  ([mods added and removed](../../modding/dev.md#mods-added-and-removed)). A switch `profile.json` changed is applied
  while the game runs ([hot reload](../../modding/dev.md)).

A path no mod supplies falls back to the game's file; a folder cannot replace a file. `HOS_FS_OVERLAY` (a test switch)
is looked at after mods and wins over them. Last, a texture an incomplete dump damages (zeros where its zstd frame
starts) is read as the stand-in the builder would have put there (`game_core::fixes::damaged_files`, `game/crates/game-core`), whether a mod, the
overlay or the game's romfs supplied it.

## Resource size table

The game sets aside a fixed size per file in its `System/Resource/ResourceSizeTable.*.rsizetable.zs`
(`ResourceSizeTable.Product.111.Nin_Ounce_NVN2.rsizetable.zs` in the current version). At a start with mod files,
Longshot serves one table made from the game's own, with the button prompts' font entry raised in it, every enabled mod's
own table merged in (the larger entry wins) and the entry of every file a mod serves raised to what its size needs; a
file the game doesn't have gets an estimate unless a mod's table gives it. Two mods that each grow files load together.
The table is written to `modcache/rsizetable.zs` in the game folder. A mod file whose path is in another case than the
game's takes the game's entry. A mod's table for another game version only raises the entries of its own mod's files.

A pack a mod serves (a path ending in `.pack.zs`, including one made in `modcache/` from member files, from another
whole pack's changes or from several mods' copies) is compared with the game's copy, member by member. The game loads
each member as a resource of its own, and the stock entries fit to the byte. A member that grew has its entry raised the
way a grown file's is; one the game's copy lacks gets an estimate; the others are left alone. The pack's own entry is
raised as any file's is. A pack that cannot be read is named in the log, which says whether the mod's copy or the game's
failed, and its members keep their entries. That includes a zstd frame that records no content size (some compressors
write those): it cannot be decoded. The log names at most 16 raised members and 4 unreadable packs. The summary line
counts the members and packs.

If the table can't be made, the last enabled mod's own table is served, with `host/prompts.c` merging the button
prompts' entries into it (the larger size of each), keyed by the game's own table name; a table it cannot merge is
served as it is, and the game's own button icons are used.

Without mods, `host/prompts.c` serves the table the game opens as the RomFS's own table of that name with the font's
entry raised, written to `cache/prompts/rsizetable.zs` at the start. No table is made at the build: the RomFS can hold
another version's tables beside the game's (a base dump with an update over it), or be another dump than the one the
build read, and a table that isn't the game's own makes it drop files it needs at the start (a crash reading guest
`0x1030`, #1109). When the RomFS has no table of the name the game opens, or no font entry in it, the game gets its own
table and its own icons. The prompts' copies of the textures and layouts are left out the same way when they are not the
size of the RomFS's files.

`content::texts` (`game/crates/content`) rewords one of the game's texts for PC; a mod with its own copy of that file wins.

## Log lines

`mods: <n> mods from <root>: <n> RomFS entries`, `mods: <mod>: <n> RomFS files (<n> replace the game's, <n> added)`
(with `, ExeFS patches` and `, cheats` when it has them), `mods: <path> <- <file>` (the first 200 files read from mods),
`mods: none in <root>`, `mods: ... is off`, `mods: <mod>: off (the Mods tab)`, `mods: the list (the order and the
switches) is <file>`, `mods: <mod>: ExeFS <file>: <state>`, `mods: resource size table: ...`,
`mods: <path> is a link to a folder: left out`, `mods: archives several mods have: ...` (how many were served as one
archive, how many as the lowest mod's own file), `mods: <path>: <n> mods' copies served as one archive, ...`,
`mods: <path>: <member> is changed by both <a> and <b>: <b>'s is used (lower in the list)`. What a whole pack changes in
the game's other packs: `mods: <pack>: <mod>'s changes inside it are put into the other packs that have the same files
(...)`, `... are not put into <n> packs that lack, or cannot take, <members>: ...`, `... are not used: <mod> (lower in
the list) puts its own in (...)`, `mods: <member> is changed by both <a> (in <pack>) and <b> (in <pack>): ...`,
`mods: <mod> changes <member> one way in <pack> and another in <pack>: ...` (10 lines a start). A member name with a
control character is still that one line: each such byte is `?`, and the name is cut at 160 bytes.

## The checked example

The files below show the order the mods' files are served in (`content::layers`, through `hos_mods_romfs`). A test
built them and ran the old `game/mods.c` and `host/prompts.c` against them; that C's RomFS part is the Rust now and the
block is no longer read by a test (the layers' own tests are `game/crates/content/src/layers.rs`'s). Its markers are
kept for one that reads it again. The paths are invented; this is test input, not a format Longshot reads. There is no list, so
the order is the paths'.

<!-- romfs-example -->
```json
{
  "mods/01-example/romfs/Example/message.txt": "first mod\n",
  "mods/01-example/romfs/Example/only-first.txt": "kept from the first mod\n",
  "mods/02-override/romfs/Example/message.txt": "second mod\n",
  "mods/_disabled/romfs/Example/off.txt": "not enabled\n",
  "mods/contents/demo-title/00-nested/romfs/Example/nested.txt": "nested mod\n",
  "mods/contents/demo-title/00-nested/romfs/Example/message.txt": "nested mod wins by its full path\n",
  "mods/03-code-only/exefs/ignored.txt": "not a real patch; not loaded\n"
}
```
<!-- /romfs-example -->

| Open | Result |
|---|---|
| `Example/message.txt`, `example\MESSAGE.TXT` | The nested mod's: `contents/...` sorts after `02-override` |
| `Example/only-first.txt` | The first mod's |
| `Example/off.txt`, `ignored.txt`, `Example`, `Example/missing.txt` | No replacement |

The old test also disabled mods one by one, ran with and without a mods folder, and checked that a mods folder
pointed at one mod loaded nothing. On Windows and macOS the file-system part is skipped.

## What the build stamps for the launcher

A build writes the table of its system mods into the game folder's `longshot_version.txt`, as one line
`system_mods=<name>:<sha256>:<flags>,...` (`<flags>`: 1 on, 2 always, 4 required; 8 is reserved, never reused): which
system mods the program embeds, at which version ([system mods](../../modding/system-mods.md)).

## Not part of the contract

No version field, dependencies, catalog or per-mod save folders. Code modules (`exefs/subsdk0` .. `subsdk9`) are
built in when their mod is on, where the console's loader puts them: by file name in the loader's order (rtld, main,
subsdk0..9, sdk), so a mod's `subsdk9` loads after the game's `subsdk0` and before `sdk`, which moves up
(`builder/crates/game-files/src/modules.rs`, listed in `exefs_modules.txt` with where each one is in the image, from
which a game that stops in a module's code [names its mod](crash-window.md#how-it-runs)). A mod's `subsdk0` loads after
the game's, not in its place. Mods whose modules can't be had together (each linked for the place the other needs, or of
one file name) are found before the patches are compared (`builder/crates/image/src/fits.rs`): the lower in the list
stays, and any other is left out whole. Its line in `exefs_modules.txt` is then `mod-left`, for which the loader holds
the mod back, one of the emulators' layout too (its files and cheats as well). A mod with a module of the same file name
as one that stays loses its code only, its modules (`left`) and code patches: it loads, with its files, scripts and data
patches. One whose code is the very same as that of the one that stays loses only its copy of it. A mod linked for its
place behind another's module loads there. Where its code shows neither that it is right there nor that it is not, it
loads all the same, and the build warns of it (`mod_not_sure`).

A `BL` in a module's code whose return address no path from its target reads (a helper that jumps back into its caller's
way out instead of returning) is built as a `B`, which runs as that `BL` does on the console: nothing reads the X30 it
sets. Lifted as a call, the caller would run its way out twice. The helper stays an
entry of the lift, which tail-calls it from the `B`. The build log says where
(`builder/crates/game-files/src/links.rs`). A function the module only takes the address of (a hook it stores in one of
the game's pointers) is found by that address, however far apart the code makes its two halves
([discovery](builder.md#the-whole-lift)).

A module may point one of the game's import slots at a function of its own, as it starts or later. The lift follows a
slot as it builds the game where the stub that reads it is a function of its own (a `BL`'s target), so its callers go
straight to the function. In a build with a mod's module they call the stub instead, which reads its slot as the game
runs: a direct jump while the slot holds what it held at the build, else a jump to the address in it, which finds in X16
the slot's address, as on the console
(`Plan::called` in `builder/crates/cfg/src/plan.rs`, `plt_stub` in `builder/crates/lift/src/lib.rs`). A stub that
code only branches into (`B`) is part of each function that does, and reads its slot, in a build with no such module; in
one with it, it is a function of its own like the others.

The function in a slot may call `setjmp`. The stub takes the host's setjmp (`host/hos_setjmp.c`) for the function it finds
there, so a `longjmp` made while that function runs comes back to it. A call through a pointer straight to a function that
calls `setjmp` (a `BLR`, as a mod's function makes of the one it replaced) has no host setjmp, in any build. One case
stops the game, at the stub's `BR`: a slot that a mod with no function that calls `setjmp` points at one of the game's
own that does, and that it did not hold at the build. The stub is the game's, so the log's `FATAL:` line names no mod
then. Following those too would have every call of an import store X19 to X28 in every build with a mod's module.

A module the build cannot take is left out, with why: it is not a module the loader reads, its layout or a relocation
cannot be placed, it uses a system call the host does not have (including one that makes code memory at
its start-up), or it imports a symbol nothing placed before it exports. `svcQueryMemory` reports each module's code,
read-only data and data, so a module finds the game's `main` by walking down from its own address. A walk up meets
`sdk`, as on the console. `HOS_QUERY_MEMORY_OLD=1` answers the whole image as one executable region, and that walk
gives up. Removing a mod does not undo what was saved with it, and an ExeFS patch stays in the game until it is built
again.
