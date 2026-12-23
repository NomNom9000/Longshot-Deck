# Saves

Players move saves with the launcher: [moving your saves](../../user/updates-and-saves.md#moving-saves), and
[updates and saves](../../user/updates-and-saves.md) for what an update keeps. This page is what a developer needs: the
files, where they live, how the save script works and how a save gets into the repository.

## Tools

| Tool | What it does |
|---|---|
| [`scripts/longshot_saves.py`](../../../scripts/longshot_saves.py) | `list`, `import`, `export` between Longshot, Hookshot and the emulators; `scrub` and `check-repo-saves` for the repository's saves. Standard library only |

## The files

Longshot, Hookshot and the emulators that run the game keep the same files, so a transfer is a byte-for-byte copy:

```
<save folder>/
  account.sav
  option.sav            the game's own settings
  slot_NN/              one per save slot
    progress.sav
    caption.sav         the Load screen's header and picture
```

**Which folder a slot is.** The game has 6 slots a quest: `slot_00` to `slot_05`, and Master Quest's `slot_06` to
`slot_11`. With the save slots system mod (`game/mods/save-slots`, on by default) each quest has 50, and past the game's
6 the two quests take turns, so neither ever writes the other's folders:

| Slots | Normal | Master Quest |
|---|---|---|
| 1 to 6 (the game's) | `slot_00` to `slot_05` | `slot_06` to `slot_11` |
| 7 to 50 | `slot_12, 14, 16, ... 98` | `slot_13, 15, 17, ... 99` |

So a folder number is not a slot number past `slot_11`: slot i (0 up) of the normal game is folder `i` below 6, else
`12 + 2(i - 6)`; of Master Quest `6 + i` below 6, else `13 + 2(i - 6)` (`game/crates/api/src/save_start.rs`'s
`file_slot`, which the save slots mod's `src/files.rs` re-exports; its `quest_slot` is the inverse). A tool
that places, imports or lists saves goes by this (the launcher's free-slot placement assumes the game's 6). An emulator,
or Hookshot, sees the game's 12 folders alone: the others travel with an export, unused there.

The save folder is `save/<user id>/` under the [profile](profiles.md)'s `saves/` the game plays (`LONGSHOT_PROFILE`), or
under the user folder for a game started with no profile (a developer's game folder). The user id is `5a3c9e1f0b7d24680000000000000001` in every
Longshot and Hookshot build (`user_uid` in `host/nn_applet.c`; `host/nn_fs.c` mounts `save/<id>`).

| Where | User folder |
|---|---|
| Linux | `$XDG_DATA_HOME/longshot` (`~/.local/share/longshot`), so every build shares it (the builder moves an old `user/` beside the executable there once, before the start: `build_core::user_folder`) |
| Windows, launched by the launcher | `%APPDATA%\Longshot` (the launcher passes `--user`) |
| Windows, started directly | `%APPDATA%\Longshot` too (the builder moves an old `<game folder>\user` there once, before the start, unless the folder holds an entry of the same name as any of `user`'s already or one is a link; then `<game folder>\user` stays. The move copies each entry under `.moving-<name>`, renames them in, commits by renaming `.moving-names` to `.moved-names`, then deletes the old entries: a start cut anywhere leaves every save in the place the next start uses, and `build_core::user_folder`'s tests cut it at every step) |
| Any, with `--user <folder>` | `<folder>` (its saves only without a profile) |

A launcher profile's `saves/` (`LONGSHOT_PROFILE`: [profiles](profiles.md)) takes the user
folder's place for `save/` and `save-work/`. A mod's own save folder (`game/crates/api/src/profiles.rs`, spec 9.6's
"save profile": a mod with `"saves": "separate"` or `save.flags`) takes it in turn for the run: `game_init` chooses it
from the mods that load and calls `hos_saves_profile` (`host/nn_fs.c`) before the guest's first instruction, so the
folder is `<saves>/save/.profiles/<name>/` with its own `save/<user id>/`, `save-work/` and `profile.json`, and the
player's own `save/<user id>/` is never opened. The mods' own per-save data (`storage.save`) is not in that folder:
there is one store of it, `<saves>/modstore/save/<user id>/slot_NN/`, and a profile's slot NN is its
`slot_NN/.profiles/<name>/<owner>~<mod>.json` there (`StorageConfig::save_profile` in `game/crates/api/src/storage.rs`).
Data an older Longshot kept in `<saves>/save/.profiles/<name>/modstore/save/` is moved once, at the start that plays
that profile (`move_mod_saves` in `profiles.rs`): each file is written into the store, then deleted; a file the store
already has stays where it was and is never overwritten; the folders it empties are removed. The game saves stay where
they were. A folder that cannot be made or written ends the start. With no such
mod the saves are the folder above, untouched. A transfer to an emulator copies `save/<user id>/` alone. (In these docs
a "profile" is the launcher's alone; the mod API keeps its names, `storage.saves.profile` and `SaveProfile`.)

## When a slot reaches disk

The game can save from the System tab without sending a save request. The host tracks the files in [nn_fs.c](../../../host/nn_fs.c) so these saves and scheduled autosaves report the same events. Set `HOS_GAME_TRACE_SAVES=1` to see the phase, write number and physical folder number in the log.

- `Started` assigns a process-local write number when the game opens `progress.sav` for writing. The game can open `caption.sav` first.
- `Staged` means progress received data and closed successfully. The caption may still be pending.
- `Published` means the host saw both files written and closed for that slot on the same mount and a successful commit. In-place writes also need a commit. An in-place save through a linked account folder, linked slot directory or linked file can change another destination. The host withholds confirmation for these writes, even if the game wrote the files successfully.
- `Discarded` means the host lost evidence for the pair. Keep any unconfirmed work pending.

Internal readers call [`StorageNotes::save_write_events`](../../../game/crates/api/src/storage.rs) with a separate `SaveWriteCursor` each. Match the mount generation, write number and physical slot. A remount starts a new generation even for the same account. Each phase carries the host's monotonic time in nanoseconds. Writes published together share one commit time. If `missed` is nonzero, drop associations that depended on the missing history. Read once more at shutdown after the last commit, even if no more frames run.

Mod storage drains requests, loads, account changes and writes in order, including at shutdown. An open write keeps its destination across a load or account change. A late publication can finish the outgoing save without replacing the new playthrough. Staged slot deletions reach storage only after a successful commit confirms the folder is gone. In-place deletions take effect on removal.

A linked account folder can still use a staged save. If the game has to write in place through that link, the host cannot verify the account. It logs `mod save data unavailable on this mount` and skips per-save mod data for that mount. The game can still write its own files.

When the game writes in place, the host first copies a file it is about to change to `save-work/<user id>.<folder>-<file>.<n>.kept`, for example `….slot_00-progress.sav.0.kept`. If a write fails, the host puts the copy back when the game closes the file, so the slot keeps its earlier save. With no room for the copy, the host refuses the writes and leaves the file as it is, so a save on a full drive fails here as it does through the work copy. The game tries a failed save again at once and without end, so it goes through once there is room. If the copy can't be put back, the host keeps it, tries again each time the game opens a file of the save, and refuses changes to that file until then. While a file is open for writing or its copy is not back yet, the game can't remove or rename it. If another program has put a different file there, the host leaves that file alone and the copy stays. A `.kept` file still there after the game closes comes from a game that was killed during such a save, or from a copy that couldn't be put back. Its name says which file it is of. Longshot never writes over it and doesn't restore it by itself.

A second mount of the same account keeps the working playthrough. If the storage queue overflows, storage drops uncertain snapshots and replays the last displaced mount and load before the surviving requests. If the host cannot identify the loaded slot, for example after reading through a linked file, storage suspends new snapshots until a known load or a return to the title screen.

The observation order places file events relative to requests and grants. A write number identifies a file operation. It cannot prove which native request caused the write, which rewards the game serialized or whether the mod data reached disk.

Opening a file on a staged or in-place save mount takes the same exclusive lock as Commit. A read can therefore wait for a slow commit. Files named `progress.sav` or `caption.sav` outside a canonical slot directory can open normally, but they cannot confirm a slot write.

### How the power menu confirms a save

The power menu asks the game's autosave scheduler for a save, during play and while the pause menu is open ([`game_core::save_now`](../../../game/crates/game-core/src/save_now.rs)). The game chooses the slot, captures the picture, prepares the caption and writes both files as for any autosave. A power-menu save is refused with `paused` while the game's native Save confirmation is loaded. Confirm or cancel it first, since the autosave would replace its prepared manual caption.

**Any save begun after the request counts.** Longshot asks only when the save manager has nothing left of an earlier save: its job is idle, nothing is asked of it and every file write has finished. It notes the last write number after that check. The game serializes progress only once it has queued a write, so a write with a higher number holds the player's progress from the request or later, whether the menu or the game asked for it. The request succeeds once the host has committed such a write and [mod storage](../../../game/crates/api/src/storage.rs) has handled the commit and written its files, with no failed per-save write since the request. Quit and Restart follow only then. Longshot doesn't wait for the save's card to refresh in the list.

**The waits it may pass.** [A permit](../../../game/crates/game-core/src/save_now/request.rs) applies only to the menu's request. During play, the same Link actor in the same scene can use the last recovery point while the game waits for a fresh position (a ladder, a vine, a vase). During a pause, the same pause can also pass the autosave's pause wait. The scene, temporary storage and safety checks stay the game's.

**When the permit ends** (the pause closes, the map, the save folder or Link changes, or two seconds pass), Longshot clears the pending bit, with the job idle, where the scheduler itself would discard a request. Once the chooser has started, a refusal sets the job's stage back to idle: otherwise the game would run the chooser again every frame and refuse every later save. If the game has asked for a save of its own since, it shares the pending bit, so the job is left as it is and only the permit ends.

**The slot.** While the menu's request waits, the save-slots mod chooses and checks the slot even when the game has its stock six, and the game's own chooser never runs for it, since that one can replace a second manual save. A free slot's folder may be there already as long as it holds no save. Any other autosave with no slot to take gets the game's own answer, slot -1.

Two seconds without a new write give `busy`, ten without a commit `unconfirmed`, and a commit whose mod data isn't written by then `published_unconfirmed`. The log names the cause of a failure the menu has no reason for (`save now: ...`). The game may still finish a save the menu gave up on. It never triggers the exit.

## The script

```sh
python -I scripts/longshot_saves.py list
python -I scripts/longshot_saves.py import <name> [--profile ID] [--keep-settings] [--dry-run] [--force]
python -I scripts/longshot_saves.py export <name> [...same options]
python -I scripts/longshot_saves.py import --from DIR      # or: export --to DIR
```

`<name>` is `hookshot`, `lichii`, `frizti` (or `fritchii`), `orchid`, `pokedinner`, `eden`, `eglantine` or `nx2navi`.
`--longshot DIR` and `--hookshot DIR` name those sides' folders; `--backup-dir` moves the backup.

How it works:

- **Finding saves.** Each program has a list of data folders per OS (`EMULATORS`, `LONGSHOT`, `HOOKSHOT` at the top of
  the script). Under each, every layout in `LAYOUTS` is searched, and a profile found by more than one
  is taken from the first: Eden's
  `nand/user/save/account/<id>/0400486024DEC000/0`, then `nand/user/save/0000000000000000/<id>/0400486024DEC000`,
  NX2navi's `profile/save/<id>`, then `user/save/<id>` and `save/<id>`. More than one profile with saves stops the
  script until you pass `--profile`.
- **Safety.** It refuses while Longshot, Hookshot or an emulator runs, while NX2navi has a save waiting in
  `profile/save-tx`, or when the save holds a link (`--force` skips the first two; `--dry-run` also skips the running
  check). Importing from Hookshot checks the save as the launcher does: only `account.sav`, `option.sav` and `slot_NN`
  folders (each with a `progress.sav`, and no other file but `caption.sav`), no link, no empty file, none over 4 MB.
- **Backup, then swap.** The side being overwritten is copied to `<import|export>-<name>-<YYYYmmdd-HHMMSS>/` in the
  launcher's backups folder (`$XDG_DATA_HOME/longshot/save-backup` on Linux, `%LOCALAPPDATA%\Longshot\oot-save-backups`
  on Windows). The new save is copied into a folder inside the target and swapped in only when the copy worked. All the
  target's `slot_*` are replaced, and its `account.sav` and `option.sav` when the source has them (`--keep-settings`
  keeps `option.sav`).

`tests/py/test_longshot_saves.py` covers discovery for every program, the copies, backups and checks on made-up saves,
including the Windows rules run on Linux.

## Saves in the repository

`assets/saves/` holds a few scrubbed saves so the Test Farm and the tests start from the same spot
(`scripts/longshot_ctl.py launch <game folder> --repo-save <name>`, see [control bridge](control-bridge.md)). The
rules and layout are in [assets/saves/README.md](../../../assets/saves/README.md). To make one:

1. Start the game with a new, empty user folder, play to the spot, save and quit.
2. `python -I scripts/longshot_saves.py scrub <save folder> --slot NN --out assets/saves/<name>` (`<name>`: a-z, 0-9,
   `-`). It writes `slot_00/progress.sav`, `slot_00/caption.sav` and a `README.md` to fill in, prints every change, and
   writes nothing if a step fails.
3. `python -I scripts/longshot_saves.py check-repo-saves` must pass.

What `scrub` changes:

- **The picture.** `caption.sav`'s JPEG becomes a flat mid-grey JPEG of the same size, with its length updated.
- **The date.** Six 8-byte entries (a 32-bit key, a 32-bit value, little-endian) in `caption.sav`'s header hold the
  date: year `0x9811a3f7`, month `0xdfd840d3`, day `0xbd46f485`, hour `0x23f3d75e`, minute `0x27853bf7`, second
  `0x5ee50bed`. Each must appear once before offset 1392, all six on one 8-byte grid; all are set to 2026-01-01 00:00:00. Both files' modification
  times are set to one moment.
- **Nothing else.** The saves hold no player name (`--name-field FILE:OFFSET:LENGTH[:ascii|utf16le]` is there for one
  found later; `--name NAME`, default `FARM`, does nothing until then). `progress.sav` is copied as it is. `account.sav` and `option.sav` are never shipped: the game makes
  them when it loads a lone slot.

`caption.sav`'s layout (from `caption_json` in `host/control.c`): magic `04 03 02 01`; the scene's and map's names at
684 and 748; a 32-bit 1392 at 540; the JPEG's length (32-bit) at 1392; the JPEG from 1396 to the end. `scrub` and
`check-repo-saves` refuse any other layout. `check-repo-saves` also caps `progress.sav` at 512 KB and `caption.sav` and
each `README.md` at 16 KB, and decodes every picture to check it is flat grey.
