# The build

How to run `longshot-builder`: its commands and options, the switches it reads, the compiler memory gate, the guest
profile, how long a build takes, and what each error means. How the builder works inside (the lift, the units, gen/,
the caches' keys) is in [the builder](builder.md); what a launcher reads from it is in [its events](build-events.md). To
set up a PC, see [setup](../setup.md); for quick builds against a base, see [developing](../developing.md#build-quickly).

## Build a game folder

A release's `longshot-builder` is one self-contained file per platform (`longshot-builder-<v>-linux-x64`,
`longshot-builder-<v>-windows-x64.exe`): the sources, assets, prebuilt objects and build tools are packed inside and
unpacked into its cache at the first use ([what a release carries](builder.md#what-a-release-carries)). A developer's
is `target/release/longshot-builder` once built (`cargo build --release -p longshot-builder`) and builds from the checkout it
is in. (A checkout has no Rust crates' licence notices, which only a release makes: its game folders get no
`data/licenses/rust-crates.txt`, and the build's log says so.) The tree it builds from (`host/`, `gpu/vk/`, `third_party/`, `assets/`) is, in order: `--root`,
`LONGSHOT_ROOT`, the pack it carries, the checkout above the program.

```sh
longshot-builder [play] [--profile <id | dir>] [--safe-start] [--benchmark ...] [-- game args]   # the profile's game, built first when it must be (below)
longshot-builder build --profile <id | dir> [--game <file.nup>] [settings]     # the settings written to the profile, its game folder made current
longshot-builder check --game <file.nup>                         # the supported build? (exit 0: yes; 1: no)
longshot-builder verify (--profile <id | dir> | --out <game folder>) [--repair]   # its files checked against what the build put there
longshot-builder steam-art --game <game folder>                   # the Steam banner from the player's own movie (below)
longshot-builder doctor [--profile <id | dir>]                   # what could stop Longshot here, each with its fix (below)
longshot-builder extract-romfs --game <file.nup> --out <folder>  # the original RomFS exported (below)
longshot-builder perf-report <game folder> [--send | --tick on|off]   # the performance statistics (profiling.md)
longshot-builder from-source --commit <40 hex> --out <version>   # a version folder from any commit's source (below)
longshot-builder fetch <tag|stable|nightly> --out <version folder> [--from <version folder> ...]   # a release installed (below)
longshot-builder info [--profile <id | dir>]                     # what a launcher reads instead of game files (below)
longshot-builder mod [--profile <id | dir>] <command> [arguments]     # the mod tools; built in by the Mod API's crate ([below](#the-mod-command))
longshot-builder dev <command> ...                               # developers: the profile-less build, the stages and tools (below)
longshot-builder --version                                       # the release it carries and its tree's hash
longshot-builder --help                                          # the usage (also -h, help)
```

`--profile` is a launcher's profile id (`default`, or `p-` and 8 lowercase hex digits), resolved through
`launcher-instance.json` beside the program (the profile must be installed), or a profile folder. The player's
commands take their locations from the environment alone (`LONGSHOT_CACHE`, `LONGSHOT_STORE`, `LONGSHOT_SHADER_STORE`,
`LONGSHOT_ROOT`, `LONGSHOT_NGX_SDK`, `LONGSHOT_BUILDER_EXE`: [build switches](#build-switches)), no flag.

The developer's commands are under `dev`:

```sh
longshot-builder dev build --game <file.nup> --out <game folder>   # a game folder for no profile, as a developer's tools make one
longshot-builder dev runtime <dir> [--game <file.nup>] --base <game folder>   # one sharing a base's files and caches (below)
longshot-builder dev prepare <game folder>                       # its shaders prepared again, supervised (exit 1: not now)
longshot-builder dev share <game folder> [--out <dir>]           # the pipeline list zipped for the "Submit your pipelines" issue
longshot-builder dev sources                                     # unpack the pack it carries now, and print the folders
longshot-builder dev stamps                                      # the compiler's and the shader translator's stamps
longshot-builder dev storage [--prune]                           # the cache by kind against its budget (below)
longshot-builder dev image | index | compile ...                 # one stage at a time (below)
```

`dev`'s commands also take `--cache <dir>`, `--ngx-sdk <dir>` and `--builder-exe <file>` in place of their variables.
`dev.py builder -- build --game ... --out ...` puts the `dev` in itself.

`--game` is a .nup, a .nx with an [executable tree](builder.md#the-romfs-read-in-place), or a folder with `romfs/` and `exefs/` in it (an unpacked dump: a developer's; its romfs is
hard-linked into the game folder, or, where it can't be, as across drives, read from the dump in place, which then has
to stay where it is: never copied, but from a Windows network share, which the game's sandbox can't read). A game folder built from a .nup reads its romfs from the .nup
in place: **keep the .nup where it was**, or the game stops with `nup_moved`. The same .nup moved elsewhere is
pointed at with `longshot-builder dev index --game <its new place> --out <the game folder>`: the index is made again for
it and the folder's record names it, once its size and table of contents are found to be the ones the folder was built
from (`not_the_same_nup` otherwise: build again). See [the romfs, read in place](builder.md#the-romfs-read-in-place).

| Option | What it does |
|---|---|
| `--profile <id \| dir>` | (`build`) The [profile](#play-the-version-folder-and-the-profile): the settings given (`--game`, `--language`, `--accept-licenses`, `--prepare-shaders`, `--streamline`, and `--upscaler` for standalone builds) written into its `profile.json` (each kept from the file when not given; a new one needs `--game`), then its game folder beside the program (`builds/default/`) made current as play makes it (`build_driver::play::ensure_built`: [play](#play)): built, built again, its shaders alone prepared, or nothing (a `done` event, `seconds` 0), with its mods, the stamp the fast check compares recorded. It holds the profile as play does ([one copy per profile](#one-copy-per-profile)) |
| `--prepare-shaders on\|off` | (`build`) The profile's `prepare_shaders`: `off` leaves the shader preparation to the game's first start |
| `--streamline on\|off` | (`build`) The profile's `streamline`: `on`, its Windows builds with `dlss` take NVIDIA Streamline's runtime once the profile holds the receipt of NVIDIA's licenses for it ([the upscalers' runtimes](#the-upscalers-runtimes)) |
| `--send-build-statistics` | (`build`, play) The player's yes, which a launcher passes: each build's end sent, with no log |
| `--work <dir>` | (`dev`) The work folder. Default: one per game folder in the per-user cache ([where things are](#where-things-are)) |
| `--store <dir>` | (`dev`) The stores' folder (the object store and the lifts' store), shared by every work folder. Default: `LONGSHOT_STORE`, else the cache's `store/` |
| `--root <tools>` | (`dev`) The tree to build from. Default: `LONGSHOT_ROOT`, else the pack the program carries, else the checkout above it |
| `--jobs N` | Workers for every step that runs side by side: the lift's units, the compilers, the prompts' textures, the shader preparation. Default: `LONGSHOT_JOBS`, else one per CPU thread but one; `0` is the default. The [memory gate](#the-compiler-memory-gate) holds back the big compiles either way |
| `--output json\|text\|recomplauncher` | How it speaks ([below](#output)): `json`, the [events](build-events.md) as JSON Lines on stdout and nothing else there; `text`, text for a person; `user`, text and a person's windows; `recomplauncher`, RecompLauncher's lines. Every command that builds or plays takes it |
| `--language <code>` | The game's language (`en-US`, `en-GB`, `fr`, `fr-CA`, `de`, `it`, `es`, `es-419`, `pt-BR`, `nl`, `pl`, `ru`, `ja`, `ko`, `zh-Hans`, `zh-Hant`). Default: a leftover `language.txt`'s on an update, else the system's (`LC_ALL`, `LC_MESSAGES`, `LANG`, `LANGUAGE`), else `en-US`. With `--profile`, kept in its `profile.json` (`language`). A build writes no `language.txt` (the maintainer's call: the launcher plays only builds of a builder that has `game_language=`). The language goes into the settings as `game_language=<code>`, only when they hold none: the profile's `settings.ini`, or without `--profile` the settings the game then reads (`config/settings.ini`, a flat folder's `longshot_options.ini`). A choice there, the Insert menu's or the launcher's, is never written over, and the language is not part of the build's key (a change needs no build). A folder built by a game from before (its `longshot_build.json` without the `game_language` feature) whose `language.txt` was written after that record, so by that game's menu (a build writes the record after `language.txt`, and one no newer is the build's own language), gives that language instead, whatever the update asks for. The old `language.txt` is read before the install, so a flat folder's counts too, and removed after it |
| `--upscaler dlss,fsr4,xess\|none` | Upscalers built in and their vendors' runtimes put in the game folder ([below](#the-upscalers-runtimes)). For a standalone build with `--profile`, kept in its `profile.json`. For an installed version, this option overrides the version's choices for this build |
| `--accept-licenses nvidia,amd,intel` | The vendors' licenses the player accepted: a runtime is downloaded only with its vendor's (`license_not_accepted` otherwise). With `--profile`, kept in its `profile.json` (`licenses`: each vendor's name and the pin it was accepted for, [below](#play-the-version-folder-and-the-profile)), so its rebuilds and plays need no new answer; without one (a developer's `dev build`), for that run only. A rebuild takes a license only when the profile accepted it at the builder's pin, and leaves out (`upscaler_dropped`, a warning) an upscaler whose license it can't take, rather than stop |
| `--compile-shaders most\|all` | What the shader preparation builds, written to `longshot_options.ini` (`compile_shaders=`): `most` (default), or `all`, the predicted pipelines too (about 40 % more time) |
| `--no-prepare-shaders` | (`dev build`) Leave the shader preparation to the game's first start |
| `--log <file>` | (`dev build`) A second copy of the log, beside the work folder's `build.log` |
| `--guest-profile <file>\|generate` | (`dev build`) Lift with this [guest profile](#the-guest-profile) instead of the tree's, or `generate`: an instrumented build to record one. A rebuild lifts with the tree's again |

Exit status: 0 done, 1 stopped (the `error` event says why), 2 a command line it does not take (said on stderr with the
usage).

### Verify a game folder

`longshot-builder verify --out <game folder>` (or `--profile <id | dir>`: the profile's game folder) checks every file the build put in the game folder against the note the
finish wrote at its swap (the record's `files`, in `longshot_build.json`: each file's size and SHA-256, [the
builder](builder.md#the-game-folder); a folder an earlier builder made has it apart, in `.longshot_installed.json`, until
its next build merges it), and says what it found: a `game_file_missing` or `game_file_changed` warning
for each damaged file, then one [`verify` event](build-events.md#the-events) with the lists. It only reads: nothing in
the folder is written, not even its lock. Exit status 0 when every file is as the build put it, 1 when not.

- **Missing**: a file the note lists is not there. **Changed**: another size, or the same size and another SHA-256.
- **Extra**: a file neither the build's nor the game's or the player's data (a `<name>.old` a stopped swap left, a
  ReShade preset): listed, never touched.
- **Excluded**: what the game and the player write there, never read nor touched: the saves (`user/`), the mods
  (`mods/`, `modcache/`), the settings (`longshot_options.ini`, `longshot_env.txt`,
  `mouse_sens.txt`), the caches and logs the game makes (`cache/`, `logs/`, `bug-reports/`, `saves-moved.txt`), the
  performance statistics (`longshot_perf.ini`, `perf_pending/`, `perf_sent/`), and any `<name>.hosnew`
  (`build_driver::verify::USER_DATA`).
- **Not checked**: a folder an older builder made noted SHA-1s, not SHA-256s (`game_files_unchecked`): the next update
  notes them (and copies each file in once more), and `verify` checks them from then on. The record
  (`longshot_build.json`, the note in it), an earlier builder's separate note and the lock are the builder's own and not hashed; a dump's `romfs/`,
  linked in, is not checked file by file.

| Option | What it does |
|---|---|
| `--repair` | (with `--profile`) The damaged files put back, holding the game folder (`game_folder_busy` while a build writes it): each from the work folder's copy (`finish/`, the compile's `build/`, the image's `image/`) when that copy still has the noted SHA-256, else by a rebuild through `ensure_built` (reason "damaged files to put back"; its events come before `verify`'s), which copies in every file not as the note says. Nothing else in the folder is written. Exit status 0 when the folder is whole after it |
| `--jobs N` | The files hashed side by side, and the rebuild's workers |
| `--output json\|text` | As a build's ([output](#output)) |

On this PC (Ryzen 9 7900X, NVMe) the SHA-256 of a game folder's 1.6 GB takes 0.6 s from the disk cache (2.5 GB/s, the
CPU's SHA instructions); the SHA-1 the note held before took 1.6 s, so the finish, which hashes each file it would copy,
got faster, not slower.

An update trusts the game folder's `longshot_build.json` for its game files and upscalers: they are
checked as a build's are (the places apart: `game_folder_overlaps`, `game_files_overlap`; the game files read and
checked again). The record holds no license: they are the profile's (`--profile`, and play) or `--accept-licenses`' for
that run, so a game folder copied or a record edited accepts nothing. An upscaler whose license is not accepted (none
in the profile, a vendor's new pin) is left out of the update with an `upscaler_dropped` warning; the game is still
updated. A record an earlier builder wrote, with its `accepted` list and `id`, still reads: both are ignored, and the
first play asks for the license again.

### Make the Steam banner in a game folder

```sh
longshot-builder steam-art --game <game folder>
```

The banner Steam shows on a game's details page can be made from the player's own movie, without a build. The command
opens the game folder's romfs — the staged index for a `.nup` install, the linked folder for a dump — decodes the pinned
frame of the staff-credit movie the recipe names, cuts the 1920x620 band and draws Longshot's mark on it. It writes
`longshot_hero.png` beside the game's executable, where the launcher reads it.

A whole banner already there is left alone, and the command returns before opening the romfs: asking twice costs nothing.
A failure leaves the folder as it was. No normal build makes or replaces the banner; a launcher, or a person, asks for it
when a Steam tile is added or updated.

### Extract RomFS

Run `longshot-builder extract-romfs --game <file.nup | dump folder> --out <existing folder>` to export the
original RomFS to a new `romfs/` subfolder. The command refuses an existing destination and leaves the original
copy intact. With `--output json`, the read stage's `progress` events count the bytes copied and a `done` event
names the exported folder.

## Output

`--output` says how a command that builds or plays speaks:

| `--output` | stdout | Windows |
|---|---|---|
| `json` | the [events](build-events.md) as JSON Lines and nothing else (a launcher: the Longshot Launcher, the Test Farm); play gives the game its launcher start-up ([events](build-events.md)) | never |
| `recomplauncher` | `progress <0..1> <the step>` and `error <text>`, the rest as text ([RecompLauncher](releases.md#recomplauncher)'s `prepare`) | never |
| `text` | text for a person; play's own lines on stderr | never |
| (none) | as `text` | the builder's windows, where a person may be looking (below) |

Without `--output`, play and `build` show the builder's windows as well as the text whenever a desktop is there (Linux:
`DISPLAY` or `WAYLAND_DISPLAY`) and nothing says nobody is looking (`HOS_HEADLESS=1`, a job of the PC's queue:
`LONGSHOT_JOB` or `LONGSHOT_JOB_*`, `CI`, RecompLauncher's Big Picture mode), started from a terminal or not; the other
commands (`dev`, `mod`, `fetch`, `info`, `verify`, `doctor`) show them only when stderr is not a terminal either
(`longshot-builder/src/output.rs`, `decide`). `--output text` is text alone. dev.py always passes `--output text`, or
`--output json` where it reads the events. `--output user` asks for the windows outright, as the Longshot Launcher does
for a shortcut's play. The program started with no arguments at all where a person may be looking
plays, wherever it is ([play](#play-the-version-folder-and-the-profile)), so a builder downloaded and opened shows its
setup.

The builder's windows (`builder/crates/ui`: Slint on its software renderer, drawn as the Longshot Launcher's redesign,
with its fonts):

- **The setup**, at the first play of a profile that names no game, drawn as the launcher's build page: the player's
  .nup (or a dump folder), one the launcher's search finds on this PC (`ui/src/discover.rs`: Downloads, Desktop,
  Documents, home and the mounted drives, one folder down) or one from the system's chooser; closing it or Cancel ends
  the program quietly (exit status 0). Then the optional modules this platform's builds take (NVIDIA DLSS; AMD FSR 4;
  Intel XeSS on Windows; Streamline's Frame Generation with DLSS on Windows). Each module is enabled in its dialog, which shows what it accepts first (the
  vendor's licence, `build_driver::runtimes::Vendor::notice`); the choices go into the profile as `build --profile`'s
  `--game`, `--upscaler`, `--accept-licenses` and `--streamline` would write them, Streamline's licence receipt with
  them (`longshot-builder/src/after.rs`, `setup`).
- **A build's progress**, once it has gone on for a moment: a first build (the profile's game folder not built yet,
  `build` of a new folder, or after the setup) on the same window's progress page, as the launcher's (a ring and a row a
  stage, each done stage's time, "About 4m 10s remaining" from `build_progress`'s seconds: `longshot-builder/src/progress.rs`,
  `BuildView`); a rebuild (a mod added, an update, a changed profile) in a small window of one bar. A play whose game
  folder is built shows none and starts the game at once; one whose shaders alone are to be prepared again too, the
  game preparing them behind its loading screen ([shader preparation](shader-preparation.md)).
- **The error window**; **the crash window**
  ([crash window](crash-window.md)); a mod's **question** (trust its code, grant a permission).

The progress goes through one seam, `UserUi` (`longshot-builder/src/progress.rs`: a step's sentence and how far the build is,
an error, the end), fed by the build's own events (the whole build's fraction; the shader preparation's own). Its
implementation is the builder's own windows (`builder/crates/ui`: Slint on its software renderer, styled like the
launcher): the progress window once a build has gone on for a moment, the error window. Where no window can open, each
step and percent and the error go on stderr.

### One stage at a time

For developers, to run and time a stage alone. Each takes `--output json`.

| Command | What it does |
|---|---|
| `longshot-builder dev image --game <...> --work <dir> [--out <folder>]` | The read stage: `<dir>/exefs/` and `<dir>/image/`, with no mod |
| `longshot-builder dev index --game <file.nup> --out <folder>` | The romfs's index alone, into `<folder>`; for a built folder, the same .nup at a new place pointed at (above) |
| `longshot-builder dev lift --work <dir> --repo <checkout> --exefs <dir>/exefs` | The lift, from `<dir>/image/` to `<dir>/gen/` (the lifter's own command: [the builder](builder.md#the-whole-lift)) |
| `longshot-builder dev compile --work <dir> [--store <dir>] [--jobs N] [--upscaler ..]` | The compile of `<dir>/gen/` and the tree into `<dir>/build/`, with the environment's switches (a release build only with `RX_RELEASE=1`) |
| `... compile --only renderer\|game` | The renderer alone (no lift needed: `dev.py vk`), or the game without the renderer |
| `... compile --dry-run` | What it would compile, and which files it reads are missing; nothing compiled |
| `... compile --third-party-objects <dir>` | The release's prebuilt third-party set, written to `<dir>`; no game needed |

`dev` also holds the lifter's parts alone (`lift`, `discover`, `sites`,
`profile`, `site-hooks`, `words`, `decode`; [the builder](builder.md#the-whole-lift)) and `tools` (`tools.lock`). A
release's packaging is a program of its own, `longshot-packager` ([releases](releases.md#tools)).

### A runtime for development (`dev runtime`)

A developer's game folder made from a base game folder (one the builder made, `dev.py base`'s), sharing with it what
it can, so that a runtime per checkout costs seconds and little disk (build-driver/src/dev_runtime.rs). It is an
ordinary `dev build` game folder (its record, its note); nothing marks it as a runtime but a copy's own note.
`longshot-builder info` lists `dev_runtime` among the builder's capabilities.

```sh
longshot-builder dev runtime <dir> --game <file.nup | dump> [--base <game folder>] [dev build's flags]   # a build
longshot-builder dev runtime <dir> --base <game folder> [--no-prepare-shaders] [--compile-shaders most|all]   # a copy
longshot-builder dev runtime <dir> --prepare-only [--compile-shaders most|all] [--jobs N]   # its preparation alone
longshot-builder dev runtime <dir> --base <game folder> --give-back                    # its caches back to the base
```

- **A build** (`--game`) is `dev build --out <dir>` with the same flags and events, and three things more. A file the
  finish installs whose SHA-256 is the one the base's install note lists for the same name goes in as a hard link of
  the base's file, kept only when the link is still the noted file (its size, time and inode; else a copy, as on
  another drive), a vendor's pin checked on it as on a copy; its note entry is valid as it is, and a later build swaps
  a new file in by rename, so nothing is ever written through a link. The finish's log line says how many were linked.
  Before the build, `<dir>/cache/` is seeded (below). Its shaders are prepared unless the caches stand for a
  preparation (below); the early preparation keeps to the same rule by itself, as it starts only beside caches with no
  program cache. A preparation that got to its end is noted and published (below). A folder holding nothing but a
  `cache/` (seeded by hand) is built into like an empty one.
- **A copy** (no `--game`) makes `<dir>` a copy of the base: each file the base's install note lists (and is still the
  noted file), and each file of a folder it notes whole (`romfs/`, a dump's), hard-linked; every other file cloned, the
  record and its note among them, and the build's settings file (`config/build.ini`, a flat folder's
  `longshot_options.ini`), which the builder writes `compile_shaders=` into. The game's own files (all of `config/` or
  a flat folder's `settings/` but that one, and `longshot_env.txt`, `language.txt`, `longshot_perf.ini`, `settings.ini`,
  `settings.toml`) are cloned only when `<dir>` has none, and never replaced or removed. Never copied: the play state
  (`cache/`, `logs/`, `diagnostics/`, `user/`, `bug-reports/`), a lock, a half-written `.new` or `.old`, a link, and
  `dev_packs.json` (dev.py's, left as it is). A `<dir>` copied before (or made by the old `dev.py packs`) is refreshed
  in place: a linked file that is still the base's and a clone of the same size and write time are kept, any other
  replaced (beside it, then renamed), and a file the last copy put there (or a build installed there) that the base no
  longer has removed. The last copy's names are in `<dir>/.longshot_runtime.json` (`{"base", "files"}`). Refused when
  `<dir>` and the base are one inside the other (`game_folder_overlaps`), when the base is not a game folder the builder
  made, or when `<dir>` holds files and is not one either (`not_built_here`). Then its caches are seeded for the base's
  stamp and its shaders prepared under the build's rule (as `dev prepare` does), noted and published. Its last `log`
  line says how many files were linked from the base and how many copied; then `done`.
- **`--prepare-only`** builds and copies nothing: `<dir>`'s shaders are prepared under the same rule for its own stamp,
  noted and published, under its game folder lock; when its caches stand, one `log` line says so and it ends at once.
  dev.py builds with `--no-prepare-shaders` and prepares this way in a job of its own (the GPU's). `--base` is taken
  and not needed.
- **`--give-back`** copies `<dir>`'s cache files that the base's `cache/` lacks, or has smaller, or as large and older
  (a run of the runtime made or grew them; never a smaller one), into it, under the base's game folder lock, and
  publishes them; the log says which. A file goes with its unit (an index, `.idx`, with its data, `.bin`), under the
  unit's renderer lock (`<data>.lock`) on both sides: a unit a running game holds is skipped, and the log says so.
  Refused (`runtime_not_of_base`) unless the two have one stamp, its format known.

**The stamp** of a folder's caches is its translator stamp and the renderer's program cache format
(`kProgramCacheFormat` in gpu/vk/vk_progcache.cpp, which the translator stamp does not cover): a build writes both in
`longshot_version.txt` (`translator_stamp=`, `program_cache_format=`). **A cache file** is one of the renderer's caches
that any folder of that stamp on these drivers can use: an allowlist in dev_runtime.rs (the program cache and its
index, its fallback, the shader store's reference, the module ids, the pipeline notes and their prediction and record,
the computes, the pipeline states, `longshot_prepared.bin`, the driver's pipeline cache with its stamp, base and play
files, the drawn textures, FSR 4's pipelines). The folder's own files are never shared: its driver's faults, its
markers of a preparation or a load under way (`longshot_prepare_skipped`, `longshot_load_start.txt`, `*.warming`,
`*.predicting`, `*.running`), the records of its preparation. A test fails when the renderer names a new file in its
cache folder that is on neither list. Cache files are cloned, copy-on-write where the file system has it (FICLONE on
Linux: Btrfs, XFS), else copied, with their write times; never linked, since the game writes its caches and the
renderer locks its program cache per folder (so parallel runs each need their own `cache/`).

**Seeding**: when `<dir>`'s `longshot_version.txt` names another translator stamp than the tree's (a copy: the
base's), or another program cache format, every regular file directly in its `cache/` but the locks is removed first.
Then `<dir>/cache/` gets each cache file it lacks from the base's `cache/` when the base has the same stamp, then from
the PC's shared shader cache folder of runtimes for the stamp and this PC's drivers
(`<cache>/shaders/<translator stamp>f<format>/<driver key>/`, apart from play's; none when the format is not known).

**Whether the caches stand for a preparation** is their note, `cache/longshot_runtime_caches.txt`: the stamp they are
known to be made for and the SHA-256 of the shader list they were prepared for. A preparation that got to its end
writes it; a seeding writes it when every one of a preparation's outputs (the program cache, its record, the pipeline
cache) came in now from the shared folder or from a base whose own note says the stamp (with the base's shader list when
the base gave them all). The preparation is left out only when the caches have those outputs, their note says the
stamp, and its shader list is the one the folder's install note lists now. Caches put there any other way (`dev.py
packs base --seed`'s, an older builder's) stand for nothing until a preparation, which goes over what is there. The game
checks every cache's stamps at its start, so a cache that is wrong costs time, never a wrong picture.

**Publishing**: `<dir>/cache/`'s cache files that the shared folder lacks, or has smaller, or as large and older, are
written there (a shared file is never made smaller), each beside its place and then renamed (a reader never sees half a
file), under the shared folder's preparation lock; a builder preparing there holds it, and then nothing is published. An
index (`.idx`) goes with its data (`.bin`), both or neither. A unit whose renderer lock (`<data>.lock`) a running game
holds, on either side, is left as it is. A failure is a warning
(`shader_cache_not_published`), never the run's.

## Play: the version folder and the profile

The program players start is the builder itself, in a **version folder** (a launcher's folder for one release, or any
folder of the player's), given a **profile** (the player's folder: their copy of the game, their settings and saves,
later their mods: [profiles](profiles.md)).

```text
<version>/Longshot.exe | Longshot   the builder (a release's longshot-builder): the program players start
<version>/builds/default/                  the game folder it builds (its record, longshot_build.json, inside)
<version>/builds/<stamp>/                  (the Mod API) the game folder of a profile's code mods, by their stamp
<version>/profile/                         the existing portable profile, or the default on Windows
<profile>/profile.json                     the profile (below)
<profile>/settings/settings.ini            the game's settings (longshot_options.ini's lines)
<profile>/saves/                           the saves alone: save/, save-work/
```

The game folder's name is `default` unless the Mod API gives the profile's code mods a stamp
(`build_driver::play::mods_stamp`, none in this release): the copy and the upscalers are in the fast check's stamp, not
in the name, so a launcher's paths (RecompLauncher's `done`, its logs) stay the same, and a changed copy updates the
folder in place rather than leaving a new one of gigabytes beside it.

`profile.json` is the profile's file ([profiles](profiles.md), read and written by
`builder/crates/launcher-profile` alone). The builder reads and writes five keys of it (`build --profile` writes them),
and keeps every other key as it was written, in its place:

| Key | What it is |
|---|---|
| `game` | The player's copy: a .nup, or a dump folder (`romfs/`, `exefs/`). A relative path is the profile folder's |
| `upscalers` | `dlss`, `fsr4`, `xess` (default none) |
| `language` | The game's language (`--language`'s codes); none: the system's |
| `prepare_shaders` | `false`: the shader preparation left to the game's first start. Default `true`, and written only when `false` |
| `streamline` | `true`: the player chose NVIDIA Streamline (`--streamline on`). Default `false`, and written only when `true` |
| `licenses` | The vendors' licenses the player accepted, each for the pin of the files it covers: `{"nvidia": "<pin>"}` (`--accept-licenses` on `build --profile` writes it). A rebuild downloads a vendor's files only when the profile accepted them at the builder's pin: a pin that moves asks again, and without it the upscaler is left out of the update (`upscaler_dropped`) |

A new profile the builder writes is `{"v":1,"name":"Default","game":...}`. A `v` above 1 is refused
(`profile_unreadable`: update Longshot). The record (`longshot_build.json`) keeps no launcher and no user folder: the builder knows no
launcher, and the mods are the profile's (a build or an update without one takes none). A record an earlier builder wrote, with a `user` or a
`launcher` key, still reads: the keys are ignored.

### Play

Started with no arguments in a version folder (a `builds/` or `profile/` beside the program, by any name), as
`longshot-builder play`, with `--profile <id | dir>` first, or as `Longshot.exe` or `Longshot` with no builder
command first, the builder plays:

1. The builder reads `profile.json` from `--profile` when supplied (an id resolved through
   `launcher-instance.json`, or a folder). For a version in the launcher's library, it tries the launcher's
   start-up profile, last selected profile, and Default in that order. These versions also use the launcher's
   build cache, including its shader store, when started directly. `LONGSHOT_CACHE` and `LONGSHOT_SHADER_STORE`
   can override their respective locations. The installed version's `version.json` selects the built-in
   upscalers for Play and the fast check. Older version records without module flags use the default
   build's modules. Standalone copies keep their upscaler choices in their profile and use `profile/`
   beside `builds/`. Set `LONGSHOT_PROFILE_DIR` or `LONGSHOT_BUILDS_DIR` to change those standalone paths.
   A relative override starts at the version folder. With `build` and `play`, `--builds-dir <dir>` takes
   precedence over `LONGSHOT_BUILDS_DIR`. If the builds directory is elsewhere, start the game through the
   builder so it can locate the executable and pass it the player profile.
2. **The fast check** (`build_driver::play::check`): the game folder's record keeps a stamp that each build or update
   for a profile writes (`stamp`: the builder's release and sources' hash, or a developer's build's version, size and
   time; the key of the profile's copy (by its canonical path), upscalers and language, and of Streamline's runtime
   when the profile takes it; the copy's size and time; the code mods' stamp when the Mod API gives one), and it
   is compared with now, then the shaders' key with this PC's drivers and GPUs (`shaders::would_prepare`, no Vulkan
   call; with `prepare_shaders` off, never a reason). A few stats and small reads (the fast check's line on stderr
   gives its time from the program's start).
3. `build_driver::play::ensure_built` acts only when the check says so (not built, built for no profile, another
   builder, the profile's copy, upscalers, language or Streamline choice changed, the copy itself changed, Streamline's
   runtime left out of the last build and its retry due): a rebuild; for the shaders to prepare again alone ("shaders
   only"), for a launcher's play (`--output json`) the shader preparation alone (`BuildOptions::shaders_only`), not a
   build, and for any other play nothing: the game starts and prepares them behind its own loading screen. A
   preparation that failed is noted in the game folder's `cache/longshot_prepare_failed_key.txt` by its inputs' key and
   not tried again until those inputs (the driver, the renderer, the shader list, the level) change. A first build is
   shown to a person on the builder window's progress page, a rebuild in its small window ([output](#output)). A
   rebuild that fails leaves the game it had, which is started.
4. The profile's folders made and tried for writing (`build_driver::play::prepare_profile`: the profile itself, where
   `settings/` (where `settings.ini` goes), `mods/`, and `saves/save` and `saves/save-work`). One that can't be used is said by the builder
   (`profile_unwritable`: an `error` event, and a message box in the builder's windows; exit status 121), and the game is
   not started.
5. The game, in its folder, with the player's arguments (all after a `--`), `LONGSHOT_PROFILE=<profile>` (absolute),
   `LONGSHOT_BUILDER_CHANNEL` ([the channel](#the-games-channel-to-its-builder)) and `LONGSHOT_SHADER_CACHE=<the shader
   cache folder>` ([where things are](#where-things-are)) in its environment; nothing else. The builder waits for it (on Linux SIGTERM
   and SIGINT another program sends the builder are passed on) and exits with its status.

**The launcher.** When the launcher starts the builder, it passes generic flags (`--output json`,
`--send-build-statistics`) and environment variables such as `LONGSHOT_CACHE`. The game environment and build record
carry no launcher location. With `--output json`, play sets `LONGSHOT_LAUNCHER_STARTUP=1` for the game when the
game folder's record has the `launcher_startup` feature and `HOS_HEADLESS` is not set; the builder reads no such
variable of its own.

The game takes three things from `LONGSHOT_PROFILE` (`host/longshot_profile.h`, [profiles](profiles.md#playing-a-profile-longshot_profile)):
its saves in `<profile>/saves/` (`save/`, `save-work/`), its settings in `<profile>/settings/settings.ini`, and the save slot it
starts on when Skip title screen is on, `profile.json`'s `start_slot`. These three come from the profile alone: no switch and no command line
names another place (a developer's or a test's run plays a throwaway profile of its own). The builder makes and tries the profile's folders before it starts the game (step 4 above); a saves folder the
game cannot make or write after all is a plain fatal error of the game's. The
shader and pipeline caches are in the builder's cache, shared by every build of the same shader translator on this
PC's drivers ([where things are](#where-things-are)). The rest stays where it is without a profile: the logs in the
game folder (`builds/<build>/logs/`), the recordings and the mouse's sensitivity in the per-user place (`%APPDATA%\Longshot`,
`~/.local/share/longshot`).

The profile and its `saves/` are made when missing. The first play of a profile whose `saves/` is empty copies the
player's earlier saves into it, once, and keeps them where they were: `save/` of the first that has a save of an
earlier game folder's `user/` in the version folder (`Longshot/`, `game/`, `builds/default/`), then of the per-user
place the game moved them to on its own (`%APPDATA%\Longshot`, `~/.local/share/longshot`), and its
`longshot_options.ini` as the profile's `settings/settings.ini` when the profile has none. A game started without a profile (a
developer's game folder) keeps its saves as before, moved once to the per-user place; the development tools and the
Test Farm start it with a profile of their own.

Play's command line changes no setting: `build --profile <id | dir>` writes `profile.json` (a new one, or the keys given
changed) and then runs the same `ensure_built`. With no copy in the profile, the builder says how to set the game up
(Easy Setup, or `build --profile <dir> --game <file>` once) and exits with 120; in the builder's windows its
[setup](#output) asks for them instead. That setup, and the window for a copy that is gone (Choose your game file), are
where play writes the profile's settings: the copy chosen, and the modules, licences and Streamline the player changed
there (applied to `profile.json` as it is under its lock, the rest kept). The profile's list of mods is written as
[Mods](profiles.md#mods) says.
A build or a start that failed: exit status 121, said in a message box in the builder's windows. A profile another start
is playing or building: exit status 123 ([one copy per profile](#one-copy-per-profile)). `--profile`, `--output` and
`--send-build-statistics` are play's own options (before a `--`).


With `--safe-start` (before a `--`), the game of that play (and its restarts) is given **`LONGSHOT_SAFE_START=1`**
(`build_driver::play::SAFE_START_VAR`), for a launcher's "Play without mods". The builder only passes it on: the Mod
API's game side reads it (no mod starts, and the Mods tab says why); this release's game does not read it yet.

With `--set <mod id>:<key>=<value>` (before a `--`, as many as wanted), the game of that play is given **`LONGSHOT_SET`**
(`build_driver::play::SET_VAR`), those settings joined with `,` (a comma of a value as `\,`): each holds for that play
alone, over the player's, and is never written ([system mods](../../modding/system-mods.md#a-setting-for-one-run-longshot_set)).
A restart the game asks for drops them, but for the VR Headset row's entry (`system/graphics:headset`), which it keeps
as `0` or `1` when the game takes its value as a toggle, so a play started in the headset comes back in it
(`build_driver::play::set_kept_on_restart`).

With `--benchmark [--passes N] [--preset 720p|1080p|1440p|4k] [--benchmark-out FILE]` (before a `--`), the game of
that play runs the built-in benchmark (#2501, [game/mods/benchmark](../../../game/mods/benchmark/README.md)): its first
start alone is given **`LONGSHOT_BENCHMARK=cli`**, `LONGSHOT_BENCHMARK_PASSES` (1 to 10, default 1) and
`LONGSHOT_BENCHMARK_PRESET` (empty: the player's settings), all three `ONE_OFF_VARS`, and `LONGSHOT_SET` with Skip
opening on, V-Sync off and no frame rate cap (every run), and the preset's settings (its `output_res`, no upscaler, no
dynamic resolution, 100%, no frame generation) after any `--set`. Once the game ends the builder reads the run's log for the game's last
`benchmark: result <JSON>` line and prints its table (exit 0; the JSON to `--benchmark-out` too), or its
`benchmark: stopped: <why>` (exit 1), or says none came (exit 1). The menu's Run benchmark asks through a file instead:
the game writes `<profile>/saves/save/.benchmark-request.json` (`{"format":1,"passes":1,"preset":"1080p"}`) and asks
for Restart now; at every start (play's and `game`'s) the builder takes the file, deleting it first (a crash never runs
it again), and gives that start `LONGSHOT_BENCHMARK=menu` and the rest the same way (`longshot-builder`'s
`benchmark.rs`).

### One copy per profile

Play holds its profile while it builds and while the game runs, `build --profile` while it builds (a build and a
play of one profile never run together), and `mod settings` for the few seconds it changes a profile's settings (a Play
then is told the profile is in use): an OS file lock on `<profile>/.longshot.lock`
(`build_base::lock::ProfileLock`), which goes with the builder however it ends (a crash too), and the builder's pid in
`<profile>/.longshot.pid` beside it (Windows keeps a locked file's bytes from every other program). A second start for
the same profile (a second click on the icon, Steam's Play again, the game started by itself while one runs) starts no
second game writing the same saves (`longshot-builder/src/single.rs`):

- The builder's windows: the running game's window is brought to the front (Windows: the window of the process the holding
  builder started, restored if minimised; Linux: not done), then exit status 0. With no window to bring (the game is
  still being built), a message box says Longshot is already running for that profile.
- `--output text`: said on stderr; `json` and `recomplauncher`: an `error` event, `profile_in_use`, too. Exit status
  **123** (recomplauncher.json's `exit_codes` explain it).

Another profile has its own lock: two profiles play at once. A profile folder whose lock can't be made (read-only) is
said on stderr and played without one. `longshot-builder doctor` says whether a profile is held now.

### The saves held while the game runs

Each run of the game, a restart's too, holds the profile's saves: an OS file lock on
`<profile>/.longshot-save-transfer.lock` (`build_base::lock::SaveLock`), the launcher's own save lock, the same file and
the same lock (exclusive; on Windows opened shared with no one; made when missing, never cut short; a link or a folder
there refused, `save_lock_invalid`). The launcher holds it while it changes a save (an import, a copy, an edit of its
progress) until the file is replaced, so no edit replaces a save under a running game, even one started without the
launcher. The launcher also holds it from just before it starts the builder until the builder runs, then lets it go:
play tries again every 25 ms for at most five seconds (`build_base::lock::SAVE_WAIT`). Still held after that, the game
is not started (`saves_busy`, said as `profile_unwritable` is; exit status 121). It is taken after the update, not
across it, so an edit can run while the game is built, and let go as the game ends.

The launcher owns Steam's tiles (its non-Steam game shortcuts); the builder writes none. Play shows no window when the
game is up to date, so the Steam Deck's Gaming mode goes straight to the game.

### Doctor

`longshot-builder doctor [--profile <dir>] [--output text|json]` checks what on this PC could stop Longshot
building or running, for the version folder it is in and the profile (`--profile`, else the default profile above), and
says a plain fix for each (`longshot-builder/src/doctor.rs`). It changes no setting; the folders' check makes one empty
file in each folder and removes it. With `--output json` it is one `doctor` event ([events](build-events.md#the-events));
with `text` its lines (doctor has no window). Exit status 0 when no check
failed, 1 when one did.

| Check | What it looks at |
|---|---|
| `vulkan`, `gpu`, `driver` | The game's own start rule (`gpu/vk/vk_main.cpp` `create_instance`, `pick_device`): a Vulkan 1.3 loader, an instance, and a GPU whose driver offers 1.3: the one the game picks (a discrete GPU, then an integrated one, the newer driver of two), with its driver's version. Asked in a process of its own (`doctor --vulkan-probe`, `build_core::vulkan`: the loader opened at run time), so a driver that crashes or hangs in the asking is said (`fail`). No GPU: on Linux, why, by the same causes as the game's own log line (`gpu/vk/compat/longshot_no_gpu.h`: NVIDIA's module not loaded, a real-time kernel). A software renderer alone (llvmpipe) fails; one GPU listed twice by two drivers (an AMD laptop's: the older crashed in its compiler) warns. The tree keeps no list of drivers the game refuses (`gpu/vk/device_policy.h` holds workarounds by driver, not refusals), so none is checked |
| `disk_space` | The room a build needs ([disk space](#disk-space)) where the cache (3 GB for a first build, 2 GB for an update, 0.6 GB more while a release's tools are still packed), the game folder (1 GB) and the profile (0.1 GB) are, added up for the places on one drive. Short: `warn` |
| `game_copy` | The profile's copy: named (`warn` when none is yet), there, readable, the supported version (`check`'s answer) |
| `folders` | The cache, the game folder and the profile writable (or the nearest folder above one not made yet) |
| `long_paths` | Windows: `HKLM\SYSTEM\CurrentControlSet\Control\FileSystem\LongPathsEnabled`, and, with it off, how near the deepest path a build writes (the cache's path and about 170 characters: the tree's deepest file under `sources/<id>/`) comes to 260: `warn` within 20, `fail` past it |
| `defender` | Windows: Defender's real-time protection on the cache, read from the registry (`DisableRealtimeMonitoring`, `Exclusions\Paths`, their policies). A build writes thousands of files there, each scanned as it is written: not excluded, `warn`, with how to add the exclusion (Windows Security, or `Add-MpPreference -ExclusionPath`). Windows shows the exclusions to administrators only: otherwise `unknown`, with the same explanation |
| `game_running` | The profile held by a play ([one copy per profile](#one-copy-per-profile)): `warn` |

On this PC (Ryzen 9 7900X, RTX 3090, Linux) every check is `ok` with a profile naming the supported .nup, and the
`game_copy` check `warn`s with none.

### Fetch a version

`longshot-builder fetch <tag | stable | nightly> --out <version folder> [--from <version folder> ...] [--platform
linux-x64|windows-x64] [--output json|text]` installs a release's `longshot-builder` into a version folder, as
`<out>/Longshot` (Linux) or `<out>/Longshot.exe` (Windows, made a windowed program: play's names), with
`longshot_release.json` beside it (the release, its channel and platform, the full file's name, size and SHA-256, the
manifest's stamps). The launcher calls it for every version it installs; the steps and the delta rules are
[releases](releases.md#deltas-applied)'s:

1. The published releases listed: the release mirror's `https://releases.magicbean.dev/MagicBeanDev/Longshot/releases.json`
   first (one file, no Worker in front; MagicBeanDev/Release's `scripts/mirror.py` writes it after each release),
   else the forge's (`https://git.magicbean.dev/api/v1/repos/MagicBeanDev/Longshot/releases`, 50 a page), asked of
   `git-cdn.magicbean.dev` first, then of git.magicbean.dev itself; `stable` and `nightly` are their channel's newest,
   a tag not in the list is asked for by its tag. A release taken from the mirror's list is confirmed with
   git.magicbean.dev itself before it is installed: one the forge no longer publishes is refused (`no_such_release`).
2. Its `SHA256SUMS` checked against `SHA256SUMS.sig` with the release key the builder carries
   (`scripts/release_keys.json`; `LONGSHOT_LAUNCHER_TRUST` or `LONGSHOT_TRUST` naming one more PEM key, for a test
   release).
3. Its manifest for the platform read, checked by `SHA256SUMS`. None: `no_builder_in_release`.
4. A delta from a `--from` folder's program, or a chain of up to 5 through the releases between, else the full file;
   every file checked by its size and SHA-256, each step deleted once used. A delta or chain that fails falls back to
   the full file.
5. Put in place atomically (written beside, then renamed), executable on Linux. The intermediate files are in
   `<out>/.fetch/`, deleted whatever happens. A folder that has the release already (its record, and its program's
   bytes) is left as it is (`present`).

Every download is an anonymous `GET` over https by the system's curl (Windows' own `System32\curl.exe`), redirects
followed over https only; no token or cookie is sent, so none can follow a redirect to the forge's storage.
`LONGSHOT_NO_CDN=1` (or `LONGSHOT_LAUNCHER_NO_CDN=1`) asks git.magicbean.dev alone. A file linked on the mirror that
fails is asked of the forge's same path (edge first); `LONGSHOT_NO_MIRROR=1` (or `LONGSHOT_LAUNCHER_NO_MIRROR=1`) skips the mirror, and so do the CDN switches: with those,
git.magicbean.dev alone. The forge has 10 seconds to confirm a release taken from the mirror's list: a 404, a
draft or another release answered refuse it; a timeout or another HTTP error leaves the mirror's signed release taken. It is cancellable (the progress
window's Cancel in the builder's windows; a launcher ends the process, and the next fetch clears what was left). With
`--output json` it says `fetch_progress` events, its `log` lines (which delta, why a fall back), then `fetched` or an
`error` ([events](build-events.md#the-events)). Exit status 0 done, 1 stopped.

### Info

`longshot-builder info [--profile <id | dir>] [--output json|text]` says what a launcher wanted to read from game files, so
it reads none, in one `info` event; a few file reads, no hashing, no network:

| Field | What it holds |
|---|---|
| `version` | `tag` (the release carried, `null` for a developer's build), `channel`, `source` (the sources' hash), `stamp` (the builder stamp play's fast check compares) |
| `protocol` | `2` (`PROTOCOL`, `longshot-builder/src/info.rs`): the command line and events' version; a launcher refuses a builder of another protocol, in one place |
| `program`, `platform` | this program, and `linux-x64` or `windows-x64` |
| `capabilities` | `builder`: what this builder can do (`play`, `profiles`, `fetch`, `from_source`, `info`, `verify`, `doctor`, `mod` (the `mod` command is dispatched; whether the Mod API's tools are behind it, `mod` itself says), `channel` ([the game's channel to its builder](#the-games-channel-to-its-builder)), `storage` ([the cache's budget](#the-caches-budget)), `streamline` (`build --streamline on\|off` writes the profile's choice, and a build of a profile that takes it puts Streamline's runtime in its game folder, [the upscalers' runtimes](#the-upscalers-runtimes)), `dev_runtime` ([`dev runtime`](#a-runtime-for-development-dev-runtime))); `game`: what the game in the profile's game folder can do, from the sources it was built from (the build record's `features`, `game/features.txt`'s names: `profile`; for a folder built before the record kept them, `longshot_version.txt`'s `features=` line). A launcher asks for a name, never a version |
| `profile` | `dir`, `exists`, `readable`, the keys the builder knows (`name`, `color`, `version`, `game`, `last_played`, `copy_of`, `start_slot` as a number, `upscalers`) and `keys`, every key in the file |
| `build` | the profile's game folder: `folder`, `present`, `up_to_date` (the fast check's answer, as play's: with the installed version's upscalers, and for a launcher's id its installation's cache), `stale` (why not, in its words), the record's `builder`, `stamp`, `game`, `upscalers`, `left_out` (upscalers asked for that the build left out for files it could not download: a launcher offers to add them by hand; while one is, `up_to_date`'s check reads the upscalers' cached files whole, about 100 MB for DLSS), `archives` (an object: for each upscaler left out, by its name, the vendor's ZIP at this builder's pins, the one `runtimes import` checks against, what a launcher links; chosen by the record, so a Linux builder's cross-build for Windows names FSR 4's and XeSS's too. `{}`: no links, nothing left out or no build. A protocol-2 builder from before it leaves the key out: a launcher then has no link to give) and `streamline` (`placed`, `kept`, `skipped`, `deferred`, or null: [the upscalers' runtimes](#the-upscalers-runtimes)) |
| `features` | the game's capabilities again (`capabilities.game`), for a launcher that read `features=` |
| `game` | the profile's copy, resolved (`path`), and whether it is there (`exists`) |
| `upscalers` | the effective build choices from the installed version or standalone profile |

### Building again for the game

A restart is the builder's: the game never starts a process of itself. The Insert menu's Restart now (and the control
bridge's `relaunch`) says `restart` over [its channel](#the-games-channel-to-its-builder) and exits normally (0); the
builder that started it, told so, starts the game again with the same arguments, through the fast check as any start.
`args.build` true (the Mods tab turned on a mod with code, or the Get mods page changed one) has it update the game
folder first, at most 3 builds in a row (a restart without a build starts the count again); the fourth ask is said and
the game's exit status is the builder's. A game that asked and then ended with another status (a crash) is not started
again. `longshot-builder game` builds nothing: it starts the game again as it is, and answers a build asked with
`build: false`, so the game's log says the change waits for a play. A builder that does not take the restart (no
answer, a refusal) leaves the game to exit. There is no exit code for it.

### The mod command

`longshot-builder mod <anything...>` (and `Longshot.exe mod ...`, a play name's own command) is the one dispatch point
of the mod tools: `build_driver::modhook::run(args, &BuilderCx) -> ExitCode`, the same kind of extension point as
`build_driver::play::mods_stamp`. The Mod API's `modtool` crate fills it; **in this release it only says so**: `mod tooling
not built in to this builder` (an `error` event with `--output json`, code `mod_tooling_missing`) and exit status **125**.

The builder reads its own flags first, before the subcommand: `--profile <id | dir>` and `--output <mode>`
(`mod --output json check ./x`). From the first other word on, everything is the hook's, untouched.

`BuilderCx` holds what the builder already knows, resolved as play resolves it: the `profile` folder (`--profile`, else
the default profile above), the `game` input its profile.json names (none when it names none or does not read), the
`version` folder, the `cache` folder, the output (`format`, `windows`), and `play`, a function that plays a profile with
extras: `PlayRequest { profile, extra_mod_dirs, game_args, env }`. It is the normal play path (the fast check, the update
when it says so, the game, the crash and restart handling; one copy per profile), for `mod run`'s "play this profile
with a dev mod linked in". Its status is the game's, or play's own (120 to 123); a Windows game's status over 255 is 121.
`game_args` go after a `--`: the builder reads none of them.

`extra_mod_dirs` reach the game in **`LONGSHOT_DEV_MODS`** (`build_driver::play::DEV_MODS_VAR`, host/longshot_profile.h),
the folders joined by the OS's path separator (`:`, `;` on Windows; a folder with it in its name is refused, on Windows
too, so the list has no quotes). This release only passes it on: the Mod API's game side reads it and links each
folder's mod in beside the profile's, for that run alone.

### The game's channel to its builder

Play gives the game it starts **one channel back to the builder** that started it, whose game end only that child
inherits (`build_core::channel`):

- Linux: one `AF_UNIX` `SOCK_SEQPACKET` socket pair, close-on-exec in the builder and cleared in the child after the fork
  alone. `LONGSHOT_BUILDER_CHANNEL=<fd>` names the game's socket.
- Windows: two anonymous pipes, one each way, inheritable only while the game is started, because std's `Command` has no
  handle list on a stable compiler: the builder starts nothing else then, and drops its copies of the game's ends as
  soon as the game has started. `LONGSHOT_BUILDER_CHANNEL=<read>,<write>` names the game's two handle values. Not one
  duplex pipe: a synchronous handle serialises its reads and writes, so the reader thread waiting on it would hold back
  every write, and a duplex pipe would need overlapped I/O in all three ends; handles reach the game by
  `DuplicateHandle` from the builder, not beside a message, so one pipe would carry nothing two do not.

The game's side is `host/builder_channel.{h,c}` (and the game's Rust client, `game/crates/longshot-game/src/builder_link.rs`,
which `bc_take` hands the ends to): at its start, right after the hand-over has read the
variable, `bc_claim` makes the ends non-inheritable (Linux: refusing anything that is not one `SOCK_SEQPACKET` socket) (so nothing the game starts has them)
and takes the variable out of its environment; `bc_take` later hands them to the Rust client, which says `hello` and
holds the channel for the run. The builder serves it on a thread while the game runs
(`build_driver::channel`); when the game exits, it reads whether the game asked for a `restart` at once, and
waits at most half a second for the thread (a process the game started that kept an end would hold it). It serves
nothing else and nobody else.

Beside the channel the confined game has **slots**, connections of their own the builder made before the start and
serves on threads of its own (the game's client `builder_link/slots.rs`; [the sandbox](sandbox.md#what-the-builder-does-for-the-game)).
Each speaks the same frames, one message a datagram (Linux) or a pipe message (Windows; the channel's two pipes are
byte streams). Each slot but the channel opens with a greeting (type 1) that says what the builder serves there; the
channel opens with `hello`:

| Slot | What it carries | Linux | Windows |
|---|---|---|---|
| the channel | the JSON ops below (type 14) | `LONGSHOT_BUILDER_CHANNEL`, one `SOCK_SEQPACKET` socket | `LONGSHOT_BUILDER_CHANNEL`, two anonymous pipes |
| pads | the controllers: a bounded snapshot each poll, motion and rumble commands (type 12, `build_core::pads`); the Switch 2 Pro Controller's NFC reader (type 15, `build_core::switch2`) | `LONGSHOT_PADS_FD`, a `SOCK_SEQPACKET` pair | the first of `LONGSHOT_BUILDER_PIPES`' two message-mode pipes (`PADS_SLOT`) |
| files | the player's files opened under the roots (type 13, `build_core::files_rules`; [the files slot](sandbox.md#the-files-slot)) | `LONGSHOT_FILES_FD`, a `SOCK_SEQPACKET` pair, a descriptor beside an `OPEN`'s or `LIST`'s reply | the second pipe (`FILES_SLOT`), a handle duplicated into the game |

A pads or files connection that dropped is made again by the channel's `reconnect`, at most 64 a slot a run. Of the sandbox's
own decisions, only these ends, the crash block and on Windows `LONGSHOT_NUP_HANDLE` are in the environment: the rest
is in `hello`'s `start` (below).

**Everything on it may be forged**: the game runs mod code, some native. So only typed ops, nothing generic (no
fetching a URL, no adding a source), and trust is never granted over it: an op that needs the player's yes asks in a
window of the builder's own (`ui::Ui::confirm`, `BuilderCx::confirm`: Enter, Escape, closing it and any key in its first
0.4 s decline; only a click on Accept accepts; with no window possible it says so, `confirm_declined`, and declines).

Every message is a frame of `wire::frame`'s format (a crate both sides take, as its pads' and files' records:
`builder/crates/wire`): an 8-byte header (`u16` type, `u16` flags, `u32` the payload's length,
little-endian), then at most 16 KiB. The channel takes one type, `BUILDER_JSON` (14; outside the types of the builder's
other connections, 1 to 13 and 15, which refuse it): the game's requests plain, the builder's replies and events with the reply bit (`0x8000`). Its
payload is one JSON message (a line's text, with no newline). A message over 16 KiB goes as a run of frames, each but
the last with the flag `MORE` (`0x0001`; no other flag is taken), joined up to 1 MiB. On Linux a frame is one
datagram, and an fd may travel beside it (`SCM_RIGHTS`, at most one: `build_core::channel::send_with_fd` and
`recv_with_fd`); on Windows a frame is read off the byte
stream as its header then its payload. A frame that breaks the rules (another type, the reply bit the wrong way, another
flag, a length that is not what came, a datagram cut) or a message over 1 MiB closes the channel. The messages:

```text
game    {"id":1,"op":"hello","v":2}
builder {"id":1,"ok":true,"result":{"v":2,"builder":"<stamp>","ops":["hello","profile","set_mods","restart","cancel", ...],"start":{...}}}
game    {"id":2,"op":"set_mods","args":{"mods":[{"id":"a","on":false}]}}
builder {"id":2,"ok":true,"result":{}}
builder {"id":3,"ok":false,"code":"refused","text":"..."}
builder {"event":"profile_changed"}
builder {"event":"progress","id":7,"fraction":0.4,"text":"..."}
```

- The first request is `hello` (`v` the version the game speaks, 2; `id` optional): its answer has the version, the
  builder's stamp and `ops`, the built-in ops and the ones the hook serves, and `start`, what the builder decided for
  this start (`build_core::channel::Start`), so the game works none of it out again: `settings` (the settings file,
  `build_core::settings_folder`: the profile's `settings/settings.toml`, else the game folder's `settings/`, its folder
  made and an older Longshot's files moved and copied in once, before the start; `host/options_path.c` takes it),
  `user` (the user folder the builder chose and serves the confined game, an older build's `user/` kept where it is
  while it holds saves, the move from an older place made or settled first: `build_core::user_folder`), `saves` (the
  saves' folder: the profile's `saves/`, else the user folder's), `saves_refused` (why the profile's saves cannot be
  used, a sentence), `note`
  (the builder's sandbox lines for the game's log), `needs` (Windows: what the confined game must read before it
  starts), `landlock` and `private` (Linux: the ABI the builder confined the game with and what became of the private
  folders, which the game takes only with the kernel's word, [sandbox](sandbox.md)). A key the builder decided nothing
  of is left out; a path that is no UTF-8 (Linux) is the array of its bytes. The game says `hello` first thing
  (`host/hos_main.c` `started_by_builder`, game/game.h `game_builder_started`, `game_builder_said`): a refused one, or
  an answer with no `start` (an older builder, version 1), ends the start, as no channel does; what it needs before `hello` (the channel's, the pads' and the files' ends, the crash block)
  stays in its environment.
- Built in (`build_driver::channel::BUILT_IN`; `open`, `trust`, `perf_send`, `save_download` and `bug_report` are
  `build_driver::game_ops`'):

  | Op | `args` | What the builder does | Answer, refusals |
  |---|---|---|---|
  | `hello` | none: `v` and `stamp` are keys of the request itself | the first request ([above](#the-games-channel-to-its-builder)) | `v`, `builder`, `ops`, `start`; `refused` for another builder's stamp, or none, in `play` |
  | `profile` | none | | the folder, `name`, `color`, `version`, `game`, `start_slot`, `upscalers`, `mods` |
  | `set_mods` | `mods`, a list of `{id, on}` | changes the order of the profile's mod entries and each one's `on`, nothing else: every other key of an entry (`granted`, `version`, `hash`, `path`, ...) stays as it is whatever the request carries; never touches `trust.json`; under the profile's edit lock | `not_found` for a mod not in the profile (adding one is an install), but for a built-in mod of this build: its first switch writes its entry, `{id, on}`, with the built-in mods' at the top (an entry a request leaves out stays there too); `system_required` for a required one switched off, its entry there or not (an entry sent as it is passes); `busy` while the lock is held |
  | `restart` | `build`, true or false | notes it; the game then exits normally and the builder starts it again ([as above](#building-again-for-the-game)) | `build`: whether it builds first |
  | `cancel` | `id` | stops that pending request, which answers `cancelled` | whether one was pending |
  | `open` | `what` alone | a link, or a log's or a bug report's file or folder, opened on the desktop by [the sandbox's rule](sandbox.md#what-the-builder-does-for-the-game) | `refused`, `busy` within a second of the last, `failed` |
  | `trust` | `id`, `key`, `value`, `from`, `until` | a change of the profile's `trust.json` kept only when it narrows the file, a grant taken back, in the entry of the copy of the mod the builder finds in the profile itself (its `"from"`; `api::loader::trust::record_for`, under the edit lock; [the trust file](sandbox.md#the-trust-file)), and only when that is the copy `from` names, the one the game loaded; no `from`, an older game's request, bound to the builder's copy as before. `until` is the deadline to start the change's write (Unix ms, 4 s after the game sent it; the game waits 5 s for the answer): no write starts after it, the lock waited for no longer, the time checked again after the profile's read and once the write's `.bak` is flushed, before the file is touched (`launcher_profile::write_in_place_if`). A write started by then is not called back and may end after `until`. The game says the change kept only when it has the reply as its 5 s wait ends: it takes a reply already queued before it looks at the clock (`Link::wait_for`), so one queued just past the 5 s may count, a true answer. A reply that comes later, even for a write that ended in time, is said not kept while the file holds the change: the grant taken back, the player's own change | `late` past `until` (the file left as it is), `stale` when the builder finds another copy than `from` (checked first: the file left as it is), a widening `refused`, a mod the profile has no copy of `refused`, a 257th change a run `busy` |
  | `perf_send` | `path` alone | a summary in the game folder's `perf_pending/` posted to the stamp's `perf_reports=`, on a thread of its own | `{"status"}`; `none` without an address, `busy` while one is in flight or past 64 a run |
  | `save_download` | `name`, `show`; Windows `handle` | a file of the game's (Linux: a memory file beside the frame) saved in the Downloads folder | `{"where", "dir"}`; `busy` within 2 s or past 16 a run |
  | `bug_report` | `version`, `gpu`, `options` (each at most 16 KiB); the picture as `save_download`'s file, Windows `handle` | the Insert menu's Bug report written in `bug-reports/<date>_<time>/` and its folder opened (`build_driver::bug_report`), on a thread of its own | `{"dir"}`; `busy` within 2 s of the last or past 16 a run |
  | `mods_watch` | none | the profile's `mods/` and `profile.json` walked every second from then on, each change told as a `mods_changed` event `{"paths": [...], "list", "overflow"}` ([hot reload](../../modding/dev.md#what-a-reload-does)) | `{}` |
  | `net_channel` | none | a channel of mods' network engine, one at a time ([net-engine](net-engine.md)) | its end beside the reply (Linux) or `handle` (Windows); `busy` while one is served |
  | `reconnect` | `slot`, `pads` or `files` | the game's connection made again (the pads': every start's; the files': a confined game's) | its end beside the reply (Linux) or `handle` (Windows); `refused` past 64 a slot a run |
  | `settings_write` | `text` alone, or `keep` `"unreadable"` alone | the profile's `settings/settings.toml` written whole and durably (at most 512 KiB, no NUL; the builder's path, never the game's), or the file copied as it is to `settings.toml.unreadable` | `{}` |
  | `message_box` | `title` (at most 128 bytes), `text` (at most 4 KiB, no control character but a line's end or a tab) | the game's warning shown by the builder's own SDL3, its title always `Longshot: ...`, on a thread of its own: the sandboxed game runs no program, and SDL's boxes on Wayland run zenity | `{"shown"}` once it is closed; `refused` past three a run |
  | `clip_cursor` | `on` alone, true or false | the cursor held in the client area of the game's own window while it is in front (Windows; the confined game's own `ClipCursor` is refused), or the clip the builder made let go; let go too when the channel ends ([sandbox.md](sandbox.md#what-the-builder-does-for-the-game)) | `{"held"}`; `refused` when the game's window is not in front, or off Windows |
- Every other op goes to the hook (`build_driver::modhook::serve(req, cx, events)`), which the Mod API's crate fills; here
  it answers `mod_tooling_missing` to all. A name that can't be an op (`[a-z0-9_]`, up to 32) is `unknown_op`.
- Codes: `unknown_op`, `bad_args` (not a JSON object, no op or id, `args` not an object), `refused` (no `hello` first, a
  version it does not speak, a message over the limit or a broken frame: then the channel closes), `busy` (16 requests wait for answers: more
  is `busy`; the edit lock held), `cancelled`, `not_found`, `stale` (`trust`'s copy no longer the profile's),
  `late` (`trust`'s write not started by its `until`), `mod_tooling_missing`.
- Events, unasked: `profile_changed` (profile.json changed since the builder last said anything: checked on each request,
  and not told for the game's own `set_mods`), `progress` and `done` (with the request's `id`).

**The profile's edit lock**, `<profile>/.longshot-edit.lock` (`launcher_profile::edit_lock(profile)`, an RAII
`EditGuard`): held only around a change to `profile.json` or `trust.json`, by the builder's `set_mods`, the launcher's
`mod` commands and the Mod API's ops, so a playing profile can be changed safely. It is not the playing lock
(`.longshot.lock`, held while the game runs). The file holds its holder's pid and when it was taken; a lock whose holder
is dead (Linux) or older than 30 s (everywhere) is stale and taken by the next edit; waiting for it is 2 s, then `busy`.

### Only the builder starts the game

The builder is Longshot: the program a player starts is the builder (`Longshot.exe`, `Longshot`), and the game
process it builds is `builds/<build>/longshot-game` (`longshot-game.exe`), a name nobody takes for the
game (`build_core::game_layout::program_name`). The game process runs only as the builder's child: started without the
builder's channel (`LONGSHOT_BUILDER_CHANNEL`, below), it says "Start Longshot with Longshot.exe" (a message box on
Windows; SDL's on Linux, stderr only with `HOS_HEADLESS`) and ends with 1, before anything of the game runs
(`host/hos_main.c`'s `started_by_builder`, `host/tests/game/start.cpp`). `--version`, `--help` and `longshot mod` still
answer. On Windows the builder works the sandbox's plan out itself before it starts the game ([sandbox](sandbox.md#windows)):
no run of the game's program comes first.

Every start of the game is the builder's, so every one has a channel:
- `play`: the full channel, served by `build_driver::channel::serve`.
- `longshot-builder game`: a play's channel, every op served (`longshot-builder`'s `play::open_channel`, with
  `build_driver::channel::serve`) for the profile `LONGSHOT_PROFILE` names, which it needs, so a developer's run is
  served as a player's is.
- The build's shader preparation (`--prepare-shaders`): a channel that answers `hello` (its `start` the settings file
  alone, whose `compile_shaders=` the preparation reads) and nothing else (`build_core::channel::hello_only`).

The game's `hello` carries the stamp of the builder that built it (`host/version.c`'s `LONGSHOT_BUILD_STAMP`, from the
record's `stamp.builder`: the build compiles it into `version.c` alone). `play`'s channel refuses another builder's game,
and a game with no stamp, a build for no profile (`build_driver::channel::stamp_matches`: one stamp, never empty; `play`
builds such a folder again with its own stamp first), and the game then
exits as with no channel. `game` and `hello_only` take any stamp (`Config::any_stamp`): a developer's tools start
packs and runtimes with whichever builder they have.
- `longshot-builder game [--wait-for-debugger] <game process> [<its arguments>...]` is how tools and tests start a game
  folder's program with arguments of their own (`dev.py`, the checks). Its status is the game's. A crash is recorded as
  a play's is ([crash window](crash-window.md#how-it-runs): the crash block, the record in the game folder's
  `bug-reports/pending/`, an organized folder's `diagnostics/bug-reports/pending/`; a bare program name is found through
  `PATH` first, so the folder is the program's), with no window and nothing sent: a line on stderr says where the
  record is (or that none could be written, or that the crash block could not be made), and a crash ends its restart
  loop. `--wait-for-debugger` gives the game `LONGSHOT_WAIT_FOR_DEBUGGER=1`: it waits at its first line
  until a debugger is attached, and the builder prints its process id; that run gets no crash block (the debugger owns
  the game's stops) and so no record.

The game ends with the builder: on Linux `PR_SET_PDEATHSIG` (`SIGKILL`) is set between fork and exec, on Windows it is
in the builder's kill-on-close job (it no longer breaks away). The builder's end of the channel closing ends the game
too (`builder_link.rs`'s reader: `hos_quit`), its saves already written.

## A builder from source

`longshot-builder from-source` makes a version folder on this PC from any commit's source: a pull request's head or
main's newest commit, which have no release: the player's PC compiles, not CI; what it makes
is a version folder like a release's, so play, profiles, Steam and the rest work as they do for one. The Longshot
Launcher runs it with the commit's **own** builder, which it compiles first from that source with the toolchain the
source pins ([pull requests' and main's builds](releases.md#pull-requests-and-mains-builds)): a builder of another
commit (the nightly) knows its own plan, compile steps and third-party list, not the source's. It takes
every tool from the source's tools.lock: the PC needs none of its own.

```sh
longshot-builder from-source --commit <40 hex> [--url <repository's API>] --out <version folder> [--name <version>]
                             [--jobs N] [--output json|text]
longshot-builder from-source --archive <file.tar.gz> [--commit <40 hex>] --out <version folder> [the same]
longshot-builder from-source --self --archive <file.tar.gz> ...                  the launcher's: this program is the commit's
```

| Option | What it does |
|---|---|
| `--commit <40 hex>` | The commit, by its full hash: its archive is downloaded from `<--url>/archive/<commit>.tar.gz`. With `--archive`, the commit the archive must name |
| `--url <base>` | The repository, as Forgejo's API names it (https only). Default `https://git.magicbean.dev/api/v1/repos/MagicBeanDev/Longshot` (the web page's own `/archive/` is not served for a commit). Not with `--archive`, but for `--self --archive <file> --commit <40 hex>`: the hand-off of a `--commit` build, whose `source.json` then names the archive's URL as its `from`. A commit whose builder is older than that hand-off's check (main 238971531 and before) refuses it (exit 2, `--url goes with --commit alone`): for such a commit, download `<--url>/archive/<commit>.tar.gz` and give `--archive <file> --commit <40 hex>` without `--url`, which hands over no `--url` (its `source.json` then says `archive` as its `from`) |
| `--archive <file>` | The commit's archive (git archive's `.tar.gz`, the commit in its pax header), given instead |
| `--self` | This program is that commit's own builder, just compiled (by the launcher, or by a `from-source` without it): the version is made of it, and nothing compiles it again. Refused by a builder that carries a pack already |
| `--out <folder>` | The version folder: its `Longshot` (Linux) or `Longshot.exe` (Windows, a windowed program) and `source.json`; anything else in it (`builds/`, `profile/`, `cache/`) is kept |
| `--name <version>` | The version's name the program carries (`--version`, the game's version line, the fast check's stamp): 1 to 64 of `[A-Za-z0-9._-]`. Default `source-<commit's first 8>`; the launcher passes its own (`pr-<number>-<commit's first 8>`) |
| `--jobs N`, `--output` | As for a build. The cache (`LONGSHOT_CACHE`) holds everything it keeps ([below](#what-it-keeps)) |

It goes as the release's builds do (MagicBeanAdmin/Release's `longshot.yml`,
`scripts/longshot_builder.py`), with what the source pins (`builder/crates/longshot-builder/src/from_source/`):

1. **The source** (`stage` `source`): the archive downloaded (at most 128 MB, curl), or the file given, then read by
   the Longshot Launcher's rules for a pull request's source (its `Core/PullRequestSource.cs`): its pax `comment` names
   the commit asked for; plain files and folders only (a link refused); every path, its top folder taken off,
   relative and inside the folder; no path twice, and at most 2 GB unpacked. It is unpacked into the cache through a
   `.part` folder. A commit without `builder/crates/longshot-builder` (older than the Rust builder)
   is refused, `no_builder_in_source`.
2. **Rust and the build tools** (`rust`, `source_tools`): the source's tools.lock's for this system
   ([tools.lock](releases.md#toolslock)), each downloaded, checked by its size and SHA-256, and unpacked once into
   `<cache>/from-source/tools/<name>-<hash>/` by the builder itself (no zstd, xz or tar program); the game's are linked
   into the source's tree. A source whose tools.lock does not name them all (older than it) is refused,
   `no_builder_in_source`.
3. **The crates** (`crates`): `cargo fetch --locked --target <this system's>` against crates.io, into the cargo home
   `<cache>/from-source/cargo/` (cargo checks each crate against Cargo.lock's SHA-256). Every later cargo run is `--offline
   --locked`.
4. **The commit's own builder** (`builder`), without `--self`: `cargo build --profile dist -p longshot-builder --target
   <triple> --locked --offline` with the release's flags (no path of this PC in it; Linux: linked by the tools' clang
   against their sysroot, glibc 2.35, with lld, libstdc++ linked in; Windows: by their llvm-mingw, the C runtime and
   libc++ linked in). A program that imports a C++ runtime (`libc++.dll`) or another library a PC need not have is
   refused. It is kept by the commit (`<cache>/from-source/builders/`), and runs the rest, `from-source --self`: its plan,
   its compile steps, its third-party list.
5. **What the builder carries** (`pack`): the source's shaders compiled (`gen/shaders/`, first: the third-party objects
   and the game's Rust read them; [gen-shaders](../../../builder/crates/gen-shaders/README.md), with the pinned glslang);
   the third-party objects (`dev compile --third-party-objects`, from the source's tree and
   its tools, into an object store kept in the cache); and `liblongshot_rs.a`, the game's Rust (`--profile game`, with
   RenHDrum in it), which the builder carries beside the pack. The pack writer (`sources::write`) puts these with the source's files, `VERSION`
   and the carried tools; each member is compressed quickly (by a zstd program when there is one, else the builder).
6. **The version folder** (`builder`): the program with the pack appended (`sources::attach`, as a release's). Its
   `--version` must name the pack (`pack_failed` otherwise). Then `<out>/Longshot` (`Longshot.exe`) through a `.new` file,
   and `source.json`.

Cargo and every compiler run at a low priority (nice 10; Windows' below-normal class), with as many cargo jobs as the
memory free holds at about 1 GB each (`--jobs` the most: [the memory gate](#the-compiler-memory-gate)). None of the
environment's Rust or C settings reach them (`RUSTFLAGS`, `CARGO_*`, `RUSTUP_TOOLCHAIN`, `CC`, `AR`, ...; a wrapper is set
to none), though cargo still reads a `.cargo/config.toml` above the cache (`~/.cargo/config.toml` when the cache is
under the home folder): the environment variables win over what it sets, but not every key. The release's flags reach
rustc one by one (`CARGO_ENCODED_RUSTFLAGS`; `RUSTFLAGS` is split at every space), so a cache in a path with a space
builds. C is compiled and archived by the tools' clang and `llvm-ar`, which opens Windows paths of more than 260
characters (a MinGW `ar` does not).

`source.json` in the version folder:

```json
{"v": 1, "commit": "<40 hex>", "version": "<name>", "signed": false, "from": "<the archive's URL, or archive>",
 "archive_sha256": "...", "rust": "1.99.1", "built_by": "longshot-builder <the running builder's version>",
 "program": "Longshot", "program_sha256": "...", "made": <Unix seconds>}
```

Run again for the same commit and name with the program still the bytes `source.json` names, it does nothing but its
last two events. The events: `stage` (`source`, `rust`, `source_tools`, `crates`, `pack`, `builder`, each with
`progress` on a bar of its own), `log` (each step's time among them), `warning`, then `from_source` and `done`, or an
`error` ([the events](build-events.md)). Exit status 0 done, 1 stopped, 2 a command line it does not take.

### What it keeps

```
<cache>/from-source/tools/<name>-<hash>/   tools.lock's tools, Rust among them
<cache>/from-source/cargo/                 the cargo home: crates.io's index and the crates
<cache>/from-source/archives/<commit>...   each commit's archive
<cache>/from-source/src/                   the last commit's tree (one at a time: a fixed path, so the compiled crates are reused)
<cache>/from-source/target/                cargo's target folder (the dependencies compiled once in the dist profile)
<cache>/from-source/builders/<commit>/     each commit's compiled builder
<cache>/from-source/store/                 the third-party objects' object store
<cache>/from-source/longshot-builder.lock  one build at a time per cache (work_folder_busy)
```

Together at most 8 GB (build-tools' `cache.rs`): over it, the least recently used goes first, never what the build
running uses, checked at its start and at its end. The folders builders and launchers kept before (`<cache>/rust/`,
`<cache>/cargo/`, `<cache>/lb/`) go at the first build, when they are plainly theirs and no older launcher is using them.

A run stopped anywhere (the launcher's Cancel kills the builder, and its children go with it: [the
build](#when-a-build-stops)) leaves only `.part` names and cargo's own folder, and the next run starts again from what
is kept.

### What it costs

Measured on this PC (Ryzen 9 7900X, 24 threads, 30 GB, NVMe, Linux), from an empty cache, the builder being a
developer's (it carries no tools, so all five Linux tools are downloaded; a nightly's carries them):

| Run | Time | Downloaded | Its steps |
|---|---|---|---|
| main before the Rust builder | 1 s | 23 MB | the archive, then `no_builder_in_source` |
| first, empty cache | 218 s | 325 MB (archive 25, Rust 120, tools 106, crates 55) | source 1 s, Rust 14 s, tools 4 s, crates 5 s, third-party objects 27 s, pack 3 s, the builder's compile 154 s |
| a new commit, Rust, crates and tools kept | 109 s | 0 (the archive given) | the builder's compile 106 s (the workspace's crates and the LTO link, fat when this was measured (thin since: about 2.5 times faster); the dependencies kept), the rest 3 s |

The cache then holds about 4 GB: Rust 0.6 GB, the cargo home 0.5 GB, the tools 0.5 GB (none with a nightly that
carries them), cargo's target folder 2 GB, the tree 0.6 GB. The program is about 190 MB (its pack: 560 MB of files,
165 MB compressed). With a nightly's builder, whose tools are the source's, a first run downloads about 220 MB.

### Its network

| Host | For |
|---|---|
| `git.magicbean.dev` | the commit's archive (Forgejo's API) |
| `static.rust-lang.org` | Rust |
| `github.com` (its release storage, redirected to) | glslang |
| `index.crates.io`, `static.crates.io` | the crates (cargo's sparse index, then the downloads) |
| `git-cdn.magicbean.dev`, then `git.magicbean.dev` | the other tools (tools.lock's URLs) |

### Its trust

This compiles code nobody reviewed and runs it with the player's rights: the builder that compiles it is the source's
own (its `build.rs` files and proc macros run while it compiles, and the program is what the player then starts), so a
pull request can do anything the player can. The Longshot Launcher says so before it starts one. What
`from-source` checks is that it builds what was asked: the archive is fetched by the commit's full hash over https and
must name that commit; the tools, Rust among them, are checked by their size and SHA-256, and the crates by Cargo.lock's,
**but every one of those pins is the source's own**: a pull request that changes `tools.lock` or `Cargo.lock` gets what
it pins. Where it may come from is not the source's: a tool's URL must be Longshot's package store's, or for Rust and
glslang their project's releases ([tools.lock](releases.md#toolslock)), which the builder (or launcher) that reads the
list decides. The result is not signed (`source.json`'s `signed: false`); nothing in it is
checked against a release.

## What builds again

Everything is cached by exactly what makes it ([the builder](builder.md#the-lifts-cache)):

- **The read stage** runs every build (about a second): the exefs, the patches, the image, and the romfs's index
  beside the lift and the compile.
- **The lift** is skipped when its key is the same (0.2 s). Otherwise only the units whose functions' keys changed are
  lifted again, and only units whose text changed are written: a mod, a hook site or an ExeFS patch that changes one
  function lifts one unit.
- **An object** is compiled again only when its compiler, flags, source or a header it read changed. A header edit
  compiles the files that include it; a new builder version that lifts the same units compiles nothing of the game.
  `host/version.c` and `gpu/vk/vk_version.cpp` carry the version line, so they compile again when the version or the
  sources' fingerprint changes.
- **A link** is skipped when nothing it reads changed.
- **The game's Rust** (`liblongshot_rs.a`, `longshot-rs/` over `game/crates/`) is never compiled in a player's build: a
  release's `longshot-builder` carries the library for its own platform, built from the tree it carries, and links a
  build of that tree with it (`builder/crates/build-compile/src/rust.rs`). A build of any other tree (a checkout, or
  `--root`), or for another platform, takes it from the object store by its inputs' key, or builds it there once with
  cargo ([the game's Rust in the store](#the-games-rust-in-the-store)): mise.toml's Rust, or `LONGSHOT_CARGO`'s. A
  tree without `builder/` (a release's, named with `--root`) can't be built by cargo, and stops with `rust_missing`.

### The game's Rust in the store

A checkout's build gets `liblongshot_rs.a` from the object store (`builder/crates/build-compile/src/rust_store.rs`),
the same one every work folder on the PC shares (`--store`, `LONGSHOT_STORE`; `dev.py` gives every checkout the
development folder's `store/`):

```
<store>/compile/v1/rust/libs/<key>/liblongshot_rs.a   a built library by its key; .used its last use, key.txt what the key hashed
<store>/compile/v1/rust/work/<tl>/src/                the one copy of the Rust's sources cargo builds
<store>/compile/v1/rust/work/<tl>/target/             cargo's one target folder for it
<store>/compile/v1/rust/work/<tl>.lock                held while a build copies into src/ and runs cargo
```

- **The key** hashes every file the library is built from: the crates longshot-rs needs (it and its path dependencies,
  a test's too, read from their Cargo.toml: no cargo runs), the workspace's Cargo.toml (trimmed to those crates)
  and Cargo.lock, what their build scripts and `include_*!` read (`game/`, `third_party/quickjs-ng`,
  `third_party/fonts`, `third_party/oxc-runtime`, `docs/modding/template`, `assets/longshot.png`,
  `tests/mod_vectors`, `tools.lock`, `gen/shaders/` and every file its `STAMP` names), the toolchain
  (`rustc -vV`, `cargo -V`), the target, the C compilers cargo is given, and the variables that change a Rust build
  (`RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `CARGO_PROFILE_*`, `CARGO_TARGET_*` but `CARGO_TARGET_DIR`, `LONGSHOT_GLSLANG`,
  `LONGSHOT_REQUIRE_SHADERS`), and the Rust store's own format (`longshot-rs store v2`, not the object store's
  `compile/v1/`). It names no folder: any checkout, any commit, whose Rust is the same links the stored library, and no
  cargo runs (`the game's Rust: from the store, <key>` in the log).
- **A miss** copies the inputs into `work/<tl>/src/` (`<tl>`: one for each toolchain, Cargo.lock and format), only the
  files whose bytes changed (an unchanged file keeps its time), each written with the time of the copy, removes what an
  earlier copy put there that the tree no longer has, and runs `cargo build --profile game -p longshot-rs` there under
  the lock, with `--remap-path-prefix=<src>=/longshot`. (Format v1's copy kept the source's time on Windows: a change
  older than the last build there looked unchanged to cargo, which kept the previous sources' crate, and the library was
  stored under sources it lacked. A builder with that copy still uses v1's keys and folders, apart from v2's. They go
  with the size cap; or, once all builders using the store (including v2 builders) have stopped, delete
  `<store>/compile/v1/rust/` whole. This also clears v2 libraries and work folders, so the next build runs cargo once.)
  Every checkout then looks the same to cargo: the ~190 crates from crates.io
  compile once for the PC, and a change builds only its crate and those that depend on it. Builds of two
  checkouts never share a stale build script's output, as one target folder shared between checkouts did. A second
  build that waits on the lock finds the first's library when their keys are the same. A file of the inputs the list
  misses is not in `src/`, so cargo's build fails; it never links a wrong library.
- **Its size** is kept to 30 GB (`LONGSHOT_RUST_STORE_MB`): after each cargo build the least recently used libraries
  and target folders go until it fits, never the ones just used nor a target folder another build holds. It is apart
  from [the cache's budget](#the-caches-budget): one warm target folder would be most of that budget. A work
  folder's old `rust-target/` (from before the store) is left as it is (a work folder may be shared, as a base's
  `pack-work` is): delete it by hand when nothing uses it.
- **A release** is as before: a player's build of the tree its program carries links the carried library, and the
  release's own library is built by `scripts/longshot_builder.py game-rust` in a folder of its own.

**CI publishing the store's entries (a design, not built).** The key is a pure function of the tree and the toolchain,
so a CI job can fill the store ahead of developers: after a push to `main`, a job of the pinned
toolchain builds the library for each target (a `dev rust-key --target <triple>` command, still to write, would print
the key without building) and uploads `libs/<key>/` to a store server (the Forgejo package registry as a generic
package named by the key, or the release server's object bucket). A build's miss would then look up `<key>` there
before running cargo, take the download when its SHA-256 matches the published one, and fall back to cargo on any
failure. What decides whether it pays: the key must not depend on anything the PC adds (the C compilers' paths are
in it today: a CI key would need the pinned toolchain's paths named relatively, or the C compilers' versions in their
place), and a library is tens of MB a target a head, so the server keeps the last few heads only.
- **The assets** are each cached by their inputs: one changed text archive remakes that language, one face's picture
  that face's prompts.
- **The shader preparation** has real work only when the shader translator's stamp changed ([the
  builder](builder.md#the-compile)): any code change to `gpu/vk/eden`, `gpu/vk/sirit`, `gpu/vk/compat`,
  `vk_shader.cpp`, `vk_bank.cpp` or `vk_state.h` makes every player translate every program again
  ([switches](switches.md#adding-or-removing-a-switch)).

## Build on one PC for another

A fast Linux PC can do the compile for a slower one, such as a Steam Deck. What moves is the **object store**, not the
game folder: the second PC runs its own build, finds every object in the store it was given, and only reads the game,
links and puts the folder together. No key holds a path or names the PC ([the builder](builder.md#the-compile)), so
the store works in any folder.

On both PCs, with the same release's `longshot-builder` saved as `Longshot` in a folder of its own, from that folder:

```sh
# the fast PC
LONGSHOT_STORE="$PWD/store" RX_MARCH=x86-64-v3 ./Longshot build --profile "$PWD/profile" --game "$HOME/Games/game.nup" --prepare-shaders off --output text
rsync -a Longshot store deck@steamdeck:longshot-deck/
# the other PC, in that folder
LONGSHOT_STORE="$PWD/store" RX_MARCH=x86-64-v3 ./Longshot build --profile "$PWD/profile" --game "$HOME/Games/game.nup" --output text
```

with each PC's own path to its .nup, and the other PC's user, host and folder in the `rsync` line.

The second build's log says how it went: `compile: 0 of 892 units compiled now`. `store/` can be deleted after it,
which frees little: the work folder's objects are hard links to the store's
([the stores](builder.md#the-stores-and-the-work-folder)).

The [fast check](#play) reads neither `RX_MARCH` nor `LONGSHOT_STORE`: a folder whose game folder is current builds
nothing. On the first PC that leaves the store empty, and on the second a retry with a better store compiles nothing.
Delete the folder's `builds/` first (its `profile/` keeps the saves).

- **The same on both:** the release, `RX_MARCH`, the upscalers (`--upscaler`), the profile's code mods, the other build
  switches and the game's version. One that differs is never a wrong build: the objects it changes are compiled there.
- **`RX_MARCH` must be given on both.** Without it the game is built at `-march=native`, whose flags name the PC's CPU:
  no object of the game's is found on another model. `x86-64-v3` is what every supported CPU has, the Deck's
  Zen 2 included, and the level of a release's prebuilt third-party objects, so those are still taken. What it costs in
  play against `native` has not been measured.
- **Play needs no `RX_MARCH`.** It is not in the stamp [the fast check](#play) compares, so the build stays current. Any
  later build without it (a new release, a code mod, an upscaler) compiles the whole game again for that PC's CPU.
- **The launcher** does not pass `RX_MARCH` to the builder, and lists only the versions it built, so this is for a
  folder without it.
- **The game folder itself does not move.** Its romfs index holds the .nup's absolute path, and its stamp that path and
  the file's time: the other PC would build it again.
- **The shaders are prepared on the PC that plays.** The pipeline cache is the GPU's and its driver's, and the
  translated programs' stamp holds what the translator is told of the GPU (`translator_stamp`, `gpu/vk/vk_shader.cpp`).
  Hence `--prepare-shaders off` on the first PC.
- **Over SSH, start it as a service.** SteamOS ends a session's processes when its SSH connection closes, `nohup` and
  `setsid` too: `systemd-run --user --working-directory="$PWD" bash -c '<the command>'` keeps the build going, as long
  as the user's systemd stays up: a Desktop session logged in on the Deck, or lingering on (`loginctl enable-linger`).
  The Deck run below had its Desktop session open.
- **Linux to Linux.** A Windows builder makes no Linux game.
- **Your own PCs only.** The store holds the game's code, compiled: it never goes to anyone else, nor to the forge, the
  chat or a file host ([the rule with no exceptions](../../../CONTRIBUTING.md#the-rule-with-no-exceptions)). Give
  nobody else write access to it: the second PC runs what is in it ([what the builder
  trusts](#what-the-builder-trusts)).

Measured with nightly-1528, no upscaler and no mods, shaders not prepared: an i7-9700K compiled 575 of the 892 units (the
rest were prebuilt) in a build of 9 min 1 s. Its store, 948 MB, given to a Ryzen 9 7900X with an empty cache and
another path to the .nup: 0 units compiled, 1 min 29 s, most of it the romfs's index, and `longshot-game` and
`longshot_vk.so` the same bytes as the first PC's. The same store on a Steam Deck (LCD, SteamOS 3.9): 0 units compiled,
the game linked 20 s in, and the build took 18 min 49 s, nearly all of it the shaders (1050 s), where the Deck's own
build, of nightly-1542 through the launcher, had compiled for 582 s before its shaders (930 s) could start. The game then started with no rebuild and ran the
benchmark through.

## Build switches

Read by the builder, not the game, so they are not in `switches.def`. An on/off switch follows the game's rule: unset,
empty, `0`, `false`, `off` or `no` is off.

The player's commands take their locations from the environment alone: `LONGSHOT_CACHE`, `LONGSHOT_STORE`,
`LONGSHOT_SHADER_STORE`, `LONGSHOT_ROOT`, `LONGSHOT_NGX_SDK` and `LONGSHOT_BUILDER_EXE`. The `dev` commands also take
`--cache <dir>`, `--ngx-sdk <dir>` and `--builder-exe <path>` (and `--store`, `--root` where they build), a flag
winning over its variable. Every other variable here is a developer's or a test's override.

**Where and how much**

| Switch | What it does |
|---|---|
| `LONGSHOT_CACHE_MB=<n>` | The [cache's budget](#the-caches-budget), in MB (12288; `0`: only what is held, used in the last hour or the newest of its kind). The least recently used of the whole cache goes first while it is over |
| `LONGSHOT_CACHE=<dir>` (`dev`: `--cache`) | The per-user cache: the work folders and, by default, the stores. Default: `%LOCALAPPDATA%\Longshot\cache\longshot-builder` on fresh Windows installations, `$XDG_CACHE_HOME/longshot/longshot-builder` (else `~/.cache/longshot/longshot-builder`) on fresh Linux installations |
| `LONGSHOT_STORE=<dir>` | The stores' folder (`dev`'s `--store` wins) |
| `LONGSHOT_ROOT=<dir>` | The tree to build from (`dev`'s `--root` wins) |
| `LONGSHOT_JOBS=<n>` | Workers (`--jobs` wins); `0` or empty: one per CPU thread but one. Not a whole number: `bad_jobs` |
| `LONGSHOT_MEM_GATE=0` | Compilers start by the job count alone ([below](#the-compiler-memory-gate)) |
| `LONGSHOT_MEM_LIMIT_GB=<n>` | Memory the compilers and the shader preparation beside them may reserve together, whatever is free now |
| `LONGSHOT_MEM_RESERVE_GB=<n>` | Memory the gate keeps free (1.5) |
| `LONGSHOT_NO_PREPARE=1` | Leave the shader preparation to the game's first start (as `dev build --no-prepare-shaders`, or a profile's `prepare_shaders` off). A preparation that dies or hangs inside the GPU driver's compiler is started again without that shader: [shader preparation](shader-preparation.md) |
| `LONGSHOT_PREPARE_EARLY=0` | Prepare the shaders after the finish, not beside the compile (a first build's) |

**The compile**

| Switch | What it does |
|---|---|
| `LONGSHOT_IR_LEVEL=<level>` | The lifted units' level (`O1`) |
| `RX_HOT_OPT=<level>` | The guest profile's hot units' level (`O2`; `O1` for a fast build, never measured) |
| `RX_COLD_OPT=<level>` | The level of the units of the functions the guest profile saw never run (`O1`, as the rest; `O0` compiles them faster, to twice the code) |
| `LONGSHOT_HOT_SPLIT=0` | The hot units' blocks the guest profile never saw run stay where LLVM puts them, as before the splitting. On by default (unset, `1` or any word but an off one), they move out of the hot code: the lift weights each branch of the hot units that ran but was never taken 0 (1 when it goes to a block that ran through another edge; else such a branch has no weights); the compile builds the hot units with LLVM's hot-cold splitting for those regions alone ([builder](builder.md#the-guest-profile)). `LONGSHOT_HOT_SPLIT_SKIP=<entries>` (hex, comma-separated) leaves functions out, as the functions the edits change always are: they get no new zero weights (their other weights are kept from a probability that would make a block that ran cold, as every function's in a hot unit). The compile's flags are a whole hot unit's, so LLVM can still move out such a function's region at a call of a cold helper (a float's slow path). Both are in the lift's key; a `longshot-builder dev compile` on its own refuses a lift made with the switch otherwise. At `0`, the IR, the compile's flags and every key are as without the splitting |
| `RX_HOT_LTO=0` | The guest profile's hot units compiled each to an object, as the others. Default (unset, or any word but an off one; x86-64 Linux and llvm-mingw): ThinLTO bitcode, optimised together at the link of the executable (or of `game.so`), which is given their CPU, its features (what the PC has switched off stays off), level and LLVM options; a function of another unit is inlined there up to 40 instructions. The link keeps what it made in the work folder's `lto/`, which LLVM prunes, so a link again compiles only what changed; a failed link of the game empties it, as lld takes a damaged entry as it is |
| `RX_A64_RT_O2=0` | The lift's runtime (`gen/rt`) at the lifted units' level instead of `-O2` |
| `RX_GAME_MODULE=1\|runtime-libc` | (Linux, development) The lifted game linked apart as `game.so` beside the executable, the guest libc's hooks inside it (`1`) or left in the runtime (`runtime-libc`): [the game module's link](builder.md#the-runtime) |
| `LONGSHOT_FP_NATIVE=0` | Every float add, subtract, multiply, divide, fused multiply-add and square root keeps its check for a NaN or a subnormal, as before the switch ([the lift](#the-lift-switches), below). On by default (unset, `1` or any word but an off one) |
| `LONGSHOT_SLIM=0\|<parts>` | The lifted code not written smaller, as before ([the lift](#the-lift-switches), below); a list names the parts that are (`marks`, `slow`, `sync`, `summaries`, `loop_polls`, `mark_widths`, `cold_sites`, `sparse_registers`, `table_indices`, `compact_hot`, with commas between; any other word stops the lift). On by default (unset, `1` or any on word): all of them |
| `LONGSHOT_WATCH_STORES=1` | (development) Every guest store the lift writes tests the write-watch's range, for the control bridge's `watch` ([reverse engineering](reverse-engineering.md#the-write-watch); `dev.py rt --re` sets it). Off (unset, or anything but `1`), the IR and every key are as without it. Never measured |
| `RX_MARCH=<level>` | The game's CPU level ([building for another PC](#build-on-one-pc-for-another)). Default: this PC's CPU (`-march=native`); `cpu_unknown` when clang cannot say what that is. A release's build (its tools' `BUILD_ORIGIN` `release`) on a CPU without x86-64-v3 (as LLVM defines it: AVX, AVX2, BMI1, BMI2, F16C, FMA, LZCNT, MOVBE, XSAVE and v2's) fails with `cpu_too_old`; a build from source (a checkout, `from-source`) on such a CPU is built at native, its third-party code too, without the prebuilt set. A build from source's carried game Rust (`from-source`) compiles the cloth's kernels at `RX_MARCH`'s level, else this PC's x86-64 level (`LONGSHOT_CLOTH_CPU`), fixed when the version folder is made: a later game build at a lower level, or the folder moved to an older PC, keeps them. `RX_MARCH` is not checked |
| `RX_VK_PGO=gen\|<file>` | The renderer counts branches for a profile, or builds with this one. Default: `assets/profiles/longshot_vk.profdata.xz` ([recording one](../developing.md#record-the-renderers-play-profile)) |
| `RX_VK_LTO=0` | The renderer's own files built each on its own, not as ThinLTO bitcode optimised together at its link. Default: ThinLTO on Linux (Market, RTX 3090: +0.7 % fps at 720p, +1.2 % at 4K, the link ~5 s longer on 24 threads); Windows builds file by file |
| `RX_RELEASE=1` | A release build: no console window, shaders prepared before the title. `build`, play's builds and `dev build` always are; `dev compile` only with it |
| `LONGSHOT_THIRD_PARTY_OBJECTS=<dir>\|0` | The prebuilt third-party objects. Default: the tools' `third_party_objects/`; `0`: compile them. With `compile --third-party-objects` (the release's set) only a folder named here is read: the objects it holds by their keys are taken into the new set as they are (the release's: the last release's set, `longshot-packager release last-objects`) |
| `LONGSHOT_CARGO=<file>` | The cargo that compiles the game's Rust when the builder carries none for the tree ([what builds again](#what-builds-again)). Default: the PATH's. Never the cargo `dev.py` builds its own crates with: the Test Farm's is a shim answering only that game build, so it takes `LONGSHOT_DEV_CARGO` instead |
| `LONGSHOT_DEV_CARGO=<file>` | The cargo `dev.py` runs its own crates with (`gen-shaders`, making the tree's generated shaders, and `build-tools`, installing `tools.lock`'s tools): [what builds again](#what-builds-again). Default: the PATH's cargo (`mise install` puts one there). A ready `LONGSHOT_BUILD` with no cargo here builds the tree as it is, its `gen/shaders` as they are: that is a tester's and the Test Farm's path, and `dev.py` says so on stderr when only `LONGSHOT_CARGO` is named |
| `LONGSHOT_RUST_STORE_MB=<MB>` | The size the store's game Rust (its libraries and shared cargo target folders) is kept to ([the game's Rust in the store](#the-games-rust-in-the-store)). Default: 30720 |
| `LONGSHOT_TRACY=1`, `LONGSHOT_TRACY_FIBERS=1` | A Tracy build ([profiling](profiling.md#tracy)); the game's fibers told to Tracy |
| `LONGSHOT_NGX_SDK=<dir>` (`dev`: `--ngx-sdk`) | NVIDIA's NGX SDK for `--upscaler dlss`, in place of the one the builder downloads; ignored by a build that did not ask for DLSS |
| `LONGSHOT_SL_SDK=<dir>` | A developer's NVIDIA Streamline SDK (`scripts/fetch.py streamline`), for a Windows build with `--upscaler dlss`, in place of the headers in `third_party/streamline` ([the upscalers' runtimes](#the-upscalers-runtimes)): the renderer with DLSS Frame Generation through Streamline (`-DLONGSHOT_SL` for `vk_dlssg.cpp` and `vk_dlssg_layer.cpp` alone); its runtime goes beside `longshot-game.exe` by `scripts/fetch.py streamline --game`, not by the builder. Without `include/sl.h` there, or a build without DLSS: built without it ([upscalers](upscalers.md#dlss-fg-through-streamline)) |
| `LONGSHOT_VERSION=<name>` | The release's name. Default: a `VERSION` or `version.txt` file at the root, else `git describe` of the version tags |

**The tools**

<a id="the-build-tools"></a>The build tools are the builder's own: `tools.lock`'s compiler, sysroot and libraries, in
its tree at `tools/<name>` (a release's `longshot-builder` carries them in its pack and unpacks them at its first use; a
checkout's come from `mise run tools` (the PC's shared tools-store, linked as the checkout's `tools/`), or `build-tools install .`; [releases.md](releases.md#toolslock)). Each is named to the compile by its variable below, over whatever the PC
sets: a player's own `LONGSHOT_HEADERS` or `LONGSHOT_MINGW` never stands in for them. The variables count only where the tree has
no such tool (a checkout without `tools/`), or for a developer who sets `LONGSHOT_OWN_TOOLS=1` (dev.py does, with its
`tools-store/`). The compile runs the builder's llvm without aliases: `bin/clang` (C++ with `--driver-mode=g++`) and
`bin/ld.lld`.

| Switch | What it does |
|---|---|
| `LONGSHOT_OWN_TOOLS=1` | The variables below, `EMSDK` and the PATH, in place of the tree's `tools/` (a developer's own tools) |
| `LONGSHOT_LLVM=<dir>` | The Linux compiler: an LLVM release's folder, `bin/clang` and `bin/ld.lld` (`tools/llvm`) |
| `EMSDK=<dir>` | An emsdk checkout: clang and lld in `upstream/bin` when `LONGSHOT_LLVM` names none, else the PATH (`~/emsdk`, `C:\emsdk`) |
| `RX_TARGET=windows`, `LONGSHOT_MINGW=<dir>` | The Windows game, with llvm-mingw's clang, headers and libraries (`tools/llvm-mingw` on Windows; on Linux: the Windows game built there with llvm-mingw's Linux build, which this names; its shaders are prepared on the PC that plays it) |
| `LONGSHOT_SYSROOT=<dir>` | The root a Linux build compiles and links against (`tools/sysroot`) |
| `LONGSHOT_HEADERS=<dir>` | The Vulkan, SPIR-V and VMA headers, each `<package>/<version>/include`, looked in first (`tools/headers`) |
| `LONGSHOT_VULKAN_HEADERS`, `LONGSHOT_SPIRV_HEADERS`, `LONGSHOT_VMA_HEADERS` | Each a package root or its `include/` |
| `LONGSHOT_FFMPEG=<prefix>` | FFmpeg's static libraries, with dav1d's (`tools/ffmpeg`; else, on Linux, `pkg-config`'s) |
| `LONGSHOT_SHADERC=<dir>` | `lib/libshaderc_combined.a` for the game's Rust (`toolchain/shaderc`), else CMake and Ninja build it |
| `LONGSHOT_SDL2=<file or dir>` | `libSDL2-2.0.so.0`, or its folder, to put beside a Linux game (`tools/sdl`) |
| `LONGSHOT_SDL_DIR=<dir>` | `SDL2.dll` and `SDL3.dll` to put beside a Windows game (`tools/sdl`; else the tree's `third_party/sdl2`) |
| `LONGSHOT_OPENXR=<dir>` | Khronos' OpenXR loader, `openxr_loader.dll` or `libopenxr_loader.so.1`, to put beside the game for the headset (`tools/openxr`; none: no loader there, [headset](headset.md#the-loader)) |
| `LONGSHOT_BUILDER_EXE=<path>` (`dev`: `--builder-exe`) | Given by a launcher: `longshot_version.txt` names the builder that made the folder |

**The read stage** takes the ExeFS patches of the profile's code mods (the Mod API's layer gives them;
[mods](mods.md#two-mod-formats)). The
shader preparation runs the game without the builder's own environment (its `LONGSHOT_*` switches, the tools'
libraries on the search path), but with `LONGSHOT_SHADER_STORE`, so it prepares in the store the game plays with.

<a id="the-lift-switches"></a>**The lift** keeps no unit's text by default: the compile has each made as it needs it ([the
builder](builder.md#the-units-texts)). `LONGSHOT_KEEP_IR=1` writes them to gen/ (5.7 GB), to read or compare them.
Every float add, subtract, multiply, divide, fused multiply-add and square root is the host's operation alone, without
its check for a NaN or a subnormal ([floating point](builder.md#floating-point)), and the game threads' MXCSR follows
FPCR.FZ; `LONGSHOT_FP_NATIVE=0` (or `off`, `no`, `false`, empty) lifts them with their check, as before. The switch is
in the lift's key and every function's: turning it on or off lifts every unit again. On main (Ryzen 9 3900X, RTX 3080)
the game's loop is 8 to 9 % shorter in the Market, Hyrule Field and Lake Hylia; the Steam Deck spends 7 to 9 % less CPU
time a frame (#2235).
`LONGSHOT_SLIM` has the lifted code written smaller, the same to the game, unless it is an off word (`0`, `off`, `no`,
`false`, empty), which lifts it as before. Unset or an on word (`1`, `on`, `yes`, `true`) enables
all its parts: `marks`, a page mark asks the GPU's page bitmap for its first page alone and is
made out of line; `slow`, an interrupt poll's and a float slow path's calls keep the general registers; `sync`, a register written on some ways into a block is stored to the
context on those ways, so that the others neither load nor store it; `summaries`, a direct call stores only the registers
its callee (or what it runs) may read and those the caller may read after it; `loop_polls`, an interrupt is polled for
only where control can come round again; `mark_widths`, a mark of a common width passes its address alone;
`cold_sites`, an indirect call or jump in code that never ran looks in its cache out of line; `sparse_registers`, a
register that costs more to load back after calls than it is used stays in the context; `table_indices`, a table
look-up's indices stay beside their table; `compact_hot`, hot functions but the busiest and code that never ran are made
for size, and the units share one copy of the helpers ([the builder](builder.md#smaller-lifted-code)). A list
(`LONGSHOT_SLIM=marks,sync`) takes those parts alone. `LONGSHOT_SLIM=marks,slow,sync,summaries,loop_polls`
is the default without the last five. The switch is in the lift's key and every function's: a change of it lifts every unit
again. `dev lift --slim <the same>` sets these parts for one lift. `dev words --slim <the same>` sets the parts that
apply to straight-line code (`summaries` does not: it is made for a whole lift).
A function of more than 60,000 mid IR instructions (a call counts as 40) is split into pieces of
about 20,000 for the compiler (`longshot-builder dev lift --split-over N --split-piece N`; `0`: no split). With `summaries` on, a hot function
of up to twice that size stays whole when its cuts would cost as much as half a piece (each a spill, a tail call and a
reload), unless either number is given. Lifted units are
compiled with two caps on LLVM's slowest passes (`-mllvm -cgpp-huge-func=1000 -grow-region-complexity-budget=1000`).
On this PC they took the compile's CPU time from 2,172 s to 1,821 s, and the longest unit from 171.5 s to 13.4 s.
The profile's hot units get a region budget of 4,000: the register allocator then keeps more values in registers in
the blocks that run most (their compile took the same time here, at `-march=znver2` and at `x86-64-v3`).

## The upscalers' runtimes

The builder downloads the vendors' files a build asks for itself (`builder/crates/build-driver/src/runtimes.rs`), each
from its vendor at one pinned release, checked against its SHA-256, and kept in `<cache>/runtimes/` for every later
build. Nothing is downloaded without its vendor's license in `--accept-licenses`. NVIDIA Streamline's headers are not
downloaded: they are under Streamline's MIT license and in the repository, `third_party/streamline` (the 2.14.16
release's, its `PROVENANCE.md`), and every Windows build with `dlss` compiles DLSS Frame Generation through Streamline
with them (a developer's `LONGSHOT_SL_SDK` in their place). None of Streamline's runtime is in the repository or comes
with them: without it beside `longshot-game.exe` the game runs as a build without Streamline.

Every download the builder makes goes through curl (these, the tools' store, a release's fetch, `mod`'s), which takes a
proxy the environment names (`HTTPS_PROXY`, `ALL_PROXY`, with `NO_PROXY`); on Windows, with none there, the user's proxy
setting (Settings, Network, Proxy) is applied to each URL as Windows applies it to HTTPS (`build_core::curl::proxy_args`):
its server for every scheme, or the `https=` one, else the `socks=` one (one for `http=` alone leaves HTTPS direct), and
not for a host its bypass list names (`*` wildcards, `<local>` for a name without a dot). A redirect keeps the first
host's answer; a setup script (PAC) is not read. The Longshot Launcher's own downloads went through it before the
builder took them over.

A DLSS, FSR 4 or XeSS file that can't be downloaded (offline, a network that does not reach GitHub, not the pinned
file) leaves that upscaler out of the build, never the build itself: `upscaler_left_out` (a warning; in the builder's
windows, a page before the game starts) says why, and how to add its files by hand. Streamline's runtime goes with
DLSS: none when DLSS was left out. A failure of this PC's (the cache's file not written or read: curl's write or read
error, wget's file error) stops the build, `runtimes_write_failed`, as any other does. The game folder's record keeps it
apart (`longshot_build.json`'s `left_out`, beside `upscalers`, what the build has). A play builds it in (`stale`: an
upscaler left out of the last build has its files now) once every file of every upscaler the profile asks for is in
`<cache>/runtimes/` with its pin's SHA-256 (read whole, only while one is left out), and that build takes them from the
cache alone (BuildOptions' `cache_only`): a file not there stops it before the game folder is touched, and nothing is
downloaded; Streamline's runtime not there is left out of it without a try (the record's `streamline`: `deferred`, no
retry at a play). A launcher's Rebuild (`build --profile`) builds again whenever the record has an upscaler left out or
Streamline deferred, and downloads what is missing. A cached file that is not its pin's is deleted when a build finds
it.

By hand, with no connection to GitHub on this PC: the warning names the ZIP of the vendor's repository at the pinned
commit (`https://github.com/<repository>/archive/<commit>.zip`, GitHub's download of it), which the player gets on any
device, then gives the builder: `longshot-builder runtimes import <that zip | the folder it was unpacked into>
[--profile <id | dir>]` (`runtimes_cmd.rs`; a launcher's id names its installation's cache, the one its plays use). It
takes the pinned files out of it, for either system, each checked against its SHA-256, into `<cache>/runtimes/`: a ZIP's
members by their names first, a folder's only where a pinned file would be (in it or in the one folder GitHub puts
everything in), a regular file reached by no link, at most 512 MB read of each, nothing left behind when it stops; its answer, an `info` event, says how many it took and the upscalers whose
files on this system are all there now (`{"files": 31, "ready": ["dlss"]}`), or an error, `no_vendor_files` (none of the
pinned files in it) or `not_a_vendor_zip`. The player still accepts the vendor's license first and downloads from the
vendor: nothing of theirs comes from Longshot.

Streamline's runtime is NVIDIA's, under NVIDIA's licenses (Streamline's, the NVIDIA RTX SDKs license for DLSS Frame
Generation, Reflex's), and comes only to a Windows build with `dlss` of a profile that takes it: the profile's choice
(`profile.json`'s `"streamline": true`, which `build --profile <id | dir> --streamline on|off` writes) and its receipt
(`licenses.streamline` at the builder's pin, the release's commit, which the launcher, or the builder's setup window, writes once the
player accepted NVIDIA's licenses for it). The build then downloads the 2.14.16 release's zip (276 MB, its SHA-256 checked), takes its
runtime out (`sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`, `nvngx_dlssg.dll`,
`NvLowLatencyVk.dll`) and the three licenses, each checked against its SHA-256, into `<cache>/runtimes/`, deletes the
zip, and puts them beside `longshot-game.exe`, the licenses as `LICENSE-NVIDIA-STREAMLINE.txt`, `LICENSE-NVIDIA-DLSS-FG.txt`
and `LICENSE-NVIDIA-REFLEX.txt`. The record says what came of it (`longshot_build.json`'s `streamline`, absent when not
asked): `placed`; `kept` (a file of it there is not the builder's, another release's: all of it is left as it is and
nothing is downloaded); `skipped`; `deferred` (a play's recovery of an upscaler, which downloads nothing, found it
not in the cache: a Rebuild gets it). A build not asked for it downloads none of it and takes out what an earlier build of
the builder's put there.

A file of the runtime that can't be had leaves Streamline out of that build (`streamline_skipped`, a
warning), never the build: it has DLSS as without Streamline. The runtime already beside the game, the pinned files, is
kept as it is and noted as the builder's, with no cache and no network. A play of the profile updates the game
folder to try again (`stale`: NVIDIA Streamline's files were left out of the last build) once the cache's mark of the
last try (`<cache>/runtimes/sl-runtime-<the pin's first 12 characters>.tried`) says it is time: 10 minutes after a
download that failed or after the pinned zip this PC's `tar` failed on once (a full disk, a file held), and never at
a play after files that are not the pinned ones (the zip or a file in it), with no `tar` at all, or after a `tar` that
failed twice (276 MB each time, and no different; an update for any other reason, and the next builder, try again); no
mark, at once. A launcher's Rebuild (`build --profile`) makes the same check as a play: it builds only when the check
says so. The choice is in the profile's key only when it is wanted, so a profile without it keeps the key an earlier
builder wrote: no rebuild for it; turning it on or off is a change of the profile, an update, as an upscaler's. `play`,
`build` (a launcher's Rebuild), `verify --repair` and `info` read it from the profile, whether `--profile` is a
launcher's id or a folder.

| `--upscaler` | Vendor | What the game folder gets |
|---|---|---|
| `dlss` | NVIDIA, DLSS v310.9.16 | DLSS built in from NVIDIA's SDK (`LONGSHOT_NGX_SDK` overrides the downloaded one, and then nothing of NVIDIA's DLSS SDK is downloaded); on Windows, DLSS Frame Generation through Streamline compiled from `third_party/streamline` (above), and for a profile that takes Streamline, its runtime and NVIDIA's licenses beside `longshot-game.exe`; DLSS's and DLSS Frame Generation's runtimes in `ngx/` |
| `fsr4` | AMD, FSR SDK v2.4.0 | FSR 4 built in from AMD's MIT headers; on Windows, AMD's Vulkan DLLs and licence beside the game. On Linux nothing is downloaded: the player's own Vulkan FSR 4 library is loaded |
| `xess` | Intel, XeSS 2.0.2.68 | Windows only: `libxess.dll` and Intel's licence and notices beside the game (XeSS is in every Windows build) |

A vendor DLL in the game folder that is not the pinned one (the player's own, newer) is left alone.

## The compiler memory gate

`build_core::memory::Gate` starts each compiler by the memory there is, not only by `--jobs`:

- A compile starts when the free memory, less what the running compilers may still take on top of what they hold now,
  keeps its own peak (an estimate from the unit's size and its largest function) and `LONGSHOT_MEM_RESERVE_GB` (1.5)
  free. With `LONGSHOT_MEM_LIMIT_GB` the needs of those running and its own must fit in that instead, whatever is free.
- Some always run: up to 4 on Windows (half the threads on smaller CPUs), which pages rather than fails; one on Linux.
- **What a running compiler holds** is the resident memory of the compiler and all its descendants. A compiler that
  has ended counts 0, and so does a counter that can't be read.
- The free memory is read again every second, so a program opened during a build makes later compiles wait.
- **One gate for the build**: the shader preparation that runs beside the compile on a first build (9.5 GB; on Linux
  `LONGSHOT_MEM_LIMIT_GB` when that is less) waits in the same gate until it fits beside the compilers running, or none
  is in. It counts in the room like a compiler but not toward the compilers that always run, so the compile goes on
  while it runs. The game is told the room it was let in for (`LONGSHOT_PREPARE_MB`). On Windows its need is 9.5 GB
  and 768 MB for each worker past half the CPUs, never cut to the limit, and it goes in only when that fits with 1 GB
  more for each of the compilers that always run (up to 4, which come in beside it whatever is left; 1 GB is a C++
  unit's estimate, `compile::CXX_MB`), never for the gate being empty: its translation takes a worker past half the
  CPUs only as that room allows ([the run](shader-preparation.md#the-run)). A PC without that room before the shader
  step (16 GB, or a lower limit) prepares after the finish instead, and none is let in once that step has come.

The scheduler starts the costliest units first; when the first waiting one does not fit, the next that does starts
instead, so the CPUs stay busy while a big one waits for room.

## Where things are

The work folders, the stores, the runtimes and the unpacked sources and tools are in the builder's cache, apart from the
game folder. `LONGSHOT_CACHE` (a `dev` command's `--cache`) selects the builder cache. On Linux a fresh installation uses
`$XDG_CACHE_HOME/longshot/longshot-builder` (usually `~/.cache/longshot/longshot-builder`). Fresh Windows installs use
`%LOCALAPPDATA%\Longshot\cache\longshot-builder`. A standalone release with an existing populated `cache/` beside its
program keeps using it. Older per-user caches with files are reused. A version under a marked portable launcher's
`Longshot/data/versions` uses the sibling `Longshot/cache/longshot-builder`. Developer builds use the per-user cache
unless overridden by `dev.py`.

Preparation and play use `shader-store/` inside the builder cache. An existing per-user shader pack in
`$XDG_CACHE_HOME/longshot/shaders` or `%LOCALAPPDATA%\Longshot\shaders` remains available to standalone builders
using system defaults. Selecting a cache explicitly also selects its shader store. `LONGSHOT_SHADER_STORE` overrides
either choice, including `0` to disable the store.

```
<cache>/work/<game folder's name>-<hash>/    exefs/, image/, gen/, build/, lto/, finish/, prepare/, build_times.json, build.log, longshot-builder.lock
<cache>/store/compile/v1/                    the object store
<cache>/store/compile/v1/rust/               the game's Rust: its libraries and its shared cargo build
<cache>/store/lifts/<key>/                   whole lifts
<cache>/runtimes/                            the upscalers' downloaded runtimes, by SHA-256
<cache>/shaders/<translator stamp>/<driver>/ the shader and pipeline caches of a game folder built for a profile
```

**The shader cache folder.** The prepared programs, the pipeline cache and its play files, the pipeline notes, the
preparation's record and the driver's faults of a game folder built for a profile (play's, `build --profile`) are in
`<cache>/shaders/<translator stamp>/<driver>/` (`build_driver::shaders::shared_dir`): the shader translator's stamp of
the build (`longshot_version.txt`'s `translator_stamp=`, `longshot-builder dev stamps`), and the first 16 hex digits of the
SHA-1 of this PC's drivers and GPUs as the fast check reads them (`shaders::driver_id`: the driver manifests and their
libraries' sizes and times, NVIDIA's version, each GPU, `LONGSHOT_SHADER_STORE`). They are what the caches are made
from and for, so every build and version of that translator shares them on these drivers: a new build of an unchanged
translator, a second profile's build of other code mods, or a version switched back to finds them prepared. A driver
update or a new translator is a new folder; the old one goes by the [cache's budget](#the-caches-budget). The builder
tells the game the folder in `LONGSHOT_SHADER_CACHE` (play, and its preparation, early or not), and seeds the pipeline
notes there. A game folder built for no profile (a developer's `build --out`, the Test Farm's) and a game started by
itself keep them in the game folder's `cache/`, as before.

What the player owns is in their profile, never in the cache: the licenses they accepted are its `profile.json`'s
`licenses` ([play](#play-the-version-folder-and-the-profile)), so emptying the cache loses nothing of theirs. The game folder is taken by its real place everywhere (absolute, and on
Linux with its links resolved), so a launcher's `--out` through a link and `play` from the folder itself are one folder
with one work folder.

A launcher gives `LONGSHOT_CACHE` a folder of its own (the Longshot Launcher: `longshot-builder` in its build files
folder), so its Storage page covers the builder's files too.

The layout and what each holds: [the builder](builder.md#the-stores-and-the-work-folder). A first build writes about
2 GB of objects and the executable there (the lifted IR, 5.7 GB, is made as the compile needs it and not kept: 26 MB of
gen/ stays); the builder warns (`low_disk_space`) below 3 GB free for a first build (9 GB with `LONGSHOT_KEEP_IR=1`)
and 1 GB in the game folder. Keep the work folder to keep updates quick; deleting it, or the whole cache, only makes the
next build a first build. The game folder must not be inside the work folder, the stores or the tools, nor hold them
(`game_folder_overlaps`).

### The cache's budget

Everything in the cache can be made again, so one rule keeps it to a size (`build_driver::storage`): **least recently
used first, within one budget** over every kind it holds, 12 GB by default (`LONGSHOT_CACHE_MB`). The stores' own caps
before it came to 9 GB (the object store's 8 GB, the lifts' 1 GB), and what had none comes to about 3 GB more for one
game folder (its work folder, the unpacked sources and tools, the vendors' files): 12 GB holds one release's whole
cache, its shader caches among it, with room for a second (a version switched back to, a profile's code mods).

| Kind | What one entry is | Its last use |
|---|---|---|
| `objects` | an object of the object store (`<store>/compile/v1/objects/`) | its time, made new by each build that uses it (a day at most behind) |
| `lifts` | a whole lift (`<store>/lifts/<key>/`) | its `complete`, made new when a build takes it |
| `shaders` | a shader cache folder (`<cache>/shaders/<translator stamp>/<driver>/`) | its `.used`, at each play and preparation |
| `shader-store` | the whole store (`<cache>/shader-store/`): counted, never let go, as every shader cache points into it (the renderer keeps it to a size) | its folder's time |
| `runtimes` | a vendor's file or SDK folder (`<cache>/runtimes/`) | its time, made new by each build that uses it |
| `tools`, `sources` | an unpacked tool or tree (`<cache>/tools/`, `<cache>/sources/`) | its `.used`, at each build |
| `work` | a work folder (`<cache>/work/<name>/`) | its `build.log`, `build_times.json` or `game_folder.txt` |
| `mods` | a folder or file of the Mod API's store (`<cache>/mods/`) | its `.used`, else its time; the Mod API registers its own rule (`storage::register`) |

A file hard-linked elsewhere counts its share (a work folder's objects are links of the store's). What has no use left
goes first, whatever the budget (below). While the rest is over the budget the least recently used entry goes, whatever its kind, but never one used in the last hour, one held
(a work folder a build holds, a lift a build uses, a shader cache folder a running game holds, and while any build
runs, the tools, sources and vendors' files) nor the most recently used of each kind. What a stopped write left (a
`.part`, a `.tmp`, a work folder's `.gone-`) goes once it is a day old, whatever the budget.

What a newer version replaced goes too, whatever the budget, as each update leaves about 2 GB of it:

- **A shader cache folder** once no game folder uses it, and an hour after its last use. Each game folder that prepares
  its shaders in it or plays from it is noted there (`.users/`, `shaders::note_user`), and uses it while it exists and
  its build is of that translator (a runtime's: and of that program cache format), or while the drive it is on is not
  there. So a version still installed doesn't lose its shaders to an update, however long ago it was played. Over the
  budget they can still go, as the least recently used, and its next start prepares them again. One whose users may
  not all be noted (an earlier builder made it or used it since, or a note can't be read) goes two weeks after its last
  use, when a newer one is there.
- **An unpacked tree or tool** a day after its last use, when a newer one of its name was used since. The program it
  came in unpacks it again if it is needed.

A build prunes at its end, once it holds no lock, and play at its end at most once an hour (`<cache>/.pruned`: measuring the whole cache is
slow on a hard drive); `the cache: ... let go` in the log; the stores are the build's own (`LONGSHOT_STORE`, `dev`'s
`--store`: a developer's shared store is under the same budget).

`longshot-builder dev storage [--output json|text]` says each kind's size and how many entries it has, against the
budget, and with `--prune` prunes to it first: a [`storage` event](build-events.md#the-events). `--store` names the
stores as a build's does.

### What the builder trusts

longshot-builder trusts its own per-user cache once it unpacked it: what it carries (`<cache>/sources/`, `<cache>/tools/`)
is checked file by file against its SHA-256 as it is unpacked, the folder renamed into place whole, and then taken as it
is at every later build, as are the work folders, the object store and the lifts' store. So anyone who can write the
cache can change what the next build compiles: it is the player's own folder (or the launcher's, `LONGSHOT_CACHE`), and
nothing else should be given write access to it. The environment it runs in is trusted the same way. `LONGSHOT_ROOT`
(`dev`'s `--root`) builds from another tree, and `LONGSHOT_OWN_TOOLS=1` from the environment's compiler. The tools'
variables (`LONGSHOT_LLVM`, `LONGSHOT_SYSROOT`, `LONGSHOT_FFMPEG`, `LONGSHOT_SDL2`, `LONGSHOT_SDL_DIR`, `LONGSHOT_OPENXR`,
`LONGSHOT_MINGW`, `LONGSHOT_HEADERS`, the `LONGSHOT_*_HEADERS`) name the compiler and libraries when the tree carries none. The
stores and the cache are `LONGSHOT_CACHE`, `LONGSHOT_STORE`, `LONGSHOT_SHADER_STORE`, `LONGSHOT_OBJ_STORE` and `LONGSHOT_THIRD_PARTY_OBJECTS`;
`LONGSHOT_NGX_SDK` names the DLSS SDK; `LONGSHOT_PERF_URL` is where `perf-report` sends. The build switches (`RX_*`,
`A64_*`, `LONGSHOT_KEEP_IR`, `LONGSHOT_IR_LEVEL`, `LONGSHOT_TRACY`, `LONGSHOT_FSR`, ...: [build switches](#build-switches))
change the code it makes. A launcher that runs longshot-builder for a player should start it with none of these but its own locations
(`LONGSHOT_CACHE`, `LONGSHOT_NGX_SDK`, `LONGSHOT_BUILDER_EXE`; `--jobs` as a flag): every other `LONGSHOT_*`, `RX_*` and `A64_*` variable
cleared, so nothing in the player's environment (a developer's settings left behind, or something planted there)
redirects the build.

## The guest profile

The lifter places and optimises the game's code by the guest profile, `assets/profiles/guest.profile.xz` ([the
builder](builder.md#the-guest-profile); what it was recorded on: [assets/profiles](../../../assets/profiles/README.md)).
It replaces the hot list and the hot pieces' clang profile. It holds addresses, hashes and counts, nothing of the
game's code, so it is committed, xz-compressed (2.8 MB; 13.8 MB of text), and read as it is.

Every build uses it: branch weights and entry counts in the IR; the functions that ran most in `lifted_hot_*` units at
`-O2` (`RX_HOT_OPT`); the functions it saw never run in `lifted_cold_*` units at `-O1` (`RX_COLD_OPT`; `longshot-builder
dev lift --cold-unit-cost 0` keeps them in the regular units). A function whose code changed since the recording (a game
update, an ExeFS patch) takes none of its counts: it is built as without a profile. `--guest-profile <file>` builds
with another profile, `--guest-profile generate` an instrumented game to record one.

### Record the guest profile

1. Build an instrumented game folder: `longshot-builder dev build --game <file.nup> --out <folder> --work <work>
   --guest-profile generate` (its own folder and work folder: every unit counts its blocks and branches, and
   `<work>/gen/profile_map.txt` says what each counter counts).
2. Play the scenes the profile should cover with that folder's game and `HOS_GUEST_PROFILE=<raw>` set: `host/guest_profile.c` writes the counts every 10 s and at exit. Create
   `<raw>.reset` to clear the counters (after the loading), `<raw>.dump` to write them now.
3. Make the profile, adding to the committed one (read compressed as it is), and compress it: `longshot-builder dev profile
   --map <work>/gen/profile_map.txt --raw <raw> --into assets/profiles/guest.profile.xz --out guest.profile`, then
   `xz -9e -c guest.profile > assets/profiles/guest.profile.xz`. Several `--raw` files add up. The counts of the
   same code add up; a function whose code changed keeps the new runs' alone. Leaving `--into` out starts afresh.
4. Build again: the profile is in the lift's key, so the next build lifts and compiles the game with it. Note what it
   was recorded on in assets/profiles/README.md.

A profile changes the game's code layout and levels: measure it like any perf change (the
[measure skill](../../../.claude/skills/measure/SKILL.md)), on this PC and another GPU.

`--guest-profile <file>` builds with a profile not committed yet, to measure it first.

## Build times

Measured on a Ryzen 9 7900X (12 cores, 24 threads, 30 GB), NVMe SSD, Linux, at the default jobs (23: every thread but
one), from `build_times.json` in the work folder, with the giant-function split and the compile caps (above) and no unit
texts kept. A **first build** with a cold lift took 180 s (lift 5 s, compile 164 s, finish 9 s). It compiles about
1,000 units: the lifted game's 495 (the lift's units, [the builder](builder.md#the-units-texts)) and the host's, the
renderer's and the third-party code's, which a release's prebuilt objects mostly spare. Its work folder then holds
1.7 GB. An **update with nothing changed** takes about 2 s (the read 1 s, the finish 1 s: the romfs index and the assets kept,
nothing copied in), with or without the .nup in the disk cache. The functions the guest profile saw never run are
built at `-O1` (`RX_COLD_OPT`): on a Ryzen 7 5700X3D (8 cores, 15 jobs, Windows) a first build's compile took 243 s
against 187 s with them at `-O0` (the compilers' time summed 2,485 s against 1,642 s), for an executable of 435 MB
against 540 MB and code that is no slower where the profile's scenes did not reach. The shader preparation comes after and is
not in these times: about 5 minutes on an RTX 3090 with `most`.

### Disk space

A first build needs **about 5 GB free** (and the cache keeps itself within [its budget](#the-caches-budget), 12 GB): the work folder ends at 1.7 GB, the game folder about 0.6 GB (and the romfs's
index, 16 MB), a release's
longshot-builder unpacks what it carries into its cache (about 0.6 GB: the sources and the build tools), and the builder
warns (`low_disk_space`) below 3 GB free for a first build ([where things are](#where-things-are)). This is the one
place the number is worked out: the player docs ([requirements](../../user/requirements.md)) link here.

The player docs (`docs/user/`) quote these figures and link here: change them together. How to measure them again:
[developing](../developing.md#measure-the-build-time).

## When a build stops

Every failure a player can act on is an `error` event with a stable `code` and a sentence for the player; the full
list is in [the events](build-events.md#codes). The builder's own failures (`io`, `tool_failed`, `bad_data`) ask for
the build log, `build.log` in the work folder.

| Code | What happened | What to do |
|---|---|---|
| `game_not_found`, `game_folder_incomplete`, `not_a_nup` | `--game` is neither a .nup or .nx package nor a folder with `romfs/` and `exefs/` | Choose the .nup the dumper wrote |
| `nx_unsupported`, `nx_damaged` | Unsupported NX version or layout, or invalid archive metadata or block data | Use a tree made with NXConvert `pack-nup`, verify the archive, or choose the original .nup |
| `nup_missing`, `nup_incomplete`, `nup_unreadable`, `nup_locked`, `nup_drive_error` | The .nup can't be opened, ends early, is locked by another program (Windows: a backup, sync or virus scan), or its drive failed a read | Close what holds it, copy it again, or build from a copy on another drive |
| `nup_path_too_long`, `nup_path_not_unicode` | The .nup's path is longer than the game takes (1023 bytes), or not valid Unicode: the game reads the .nup from there | Move the .nup to a folder with a shorter, plain path |
| `nup_damaged` | The .nup lists its files in a way the game would refuse at its start (a file's data past its end, two files sharing data of other sizes) | Copy the .nup again from the dumper, or dump again |
| `nup_moved` | The game folder's index names a .nup that is gone or not the one it was built from (said by the game at its start) | The same .nup moved: `longshot-builder dev index --game <it> --out <folder>`; else build again from the .nup where it is now |
| `not_the_same_nup` | `index` was given another .nup than the one the game folder was built from | Build the folder again from it |
| `unsupported_build`, `not_a_module` | Not the supported version (program `0400486024DEC000`, v131072, build `e0f3ccfa`) | Dump the supported version; `check` says which build it is |
| `romfs_incomplete`, `dump_damaged`, `dump_has_links`, `dump_unreadable` | Files missing or damaged (more than the stand-ins can cover), or links in an unpacked dump | Dump again; `longshot_damaged_files.txt` lists what was damaged |
| `work_folder_busy` | Another build holds the work folder | Wait for it, or stop it |
| `game_folder_not_writable`, `game_folder_overlaps`, `game_files_overlap` | The game folder can't be written, or it and the builder's own folders or the game files are inside one another | Choose a folder of your own |
| `romfs_folder_theirs` | A build from an unpacked dump, into a game folder that has a `romfs` folder the builder did not make | Move that folder out of the game folder, or choose another game folder |
| `romfs_path_unreadable` | A build from an unpacked dump that can't be linked into the game folder, whose path is over 600 bytes or no UTF-8 text | Move or rename the folder, then build again |
| `romfs_no_room` | A build from an unpacked dump on a Windows network share, which is copied, into a drive without room for it | Free some space, move the dump to a local drive, or build from the .nup |
| `game_running`, `stage_failed` | The new files could not replace the old (the game is running from there) or could not be written; the old game is untouched | Close the game, free room, build again |
| `disk_full`, `drive_error` | No room, or the drive could not read its own files | Free room; repair the drive (`chkdsk <drive> /f` on Windows) |
| `not_built_here` | `verify` of a folder this builder did not build (no `longshot_build.json`) | `build` into it once |
| `profile_unreadable` | A profile's `profile.json` that is not a JSON object or is of a newer format, or a profile with no copy where `--profile` needs one | Set the game up again from the launcher, update Longshot, or give `--game` |
| `tools_incomplete` | The program carries no pack (a developer's build) and is not in a checkout, or a build tool is missing | `--root <checkout>`, or a release's `longshot-builder` |
| `tool_failed` | A tool the build ran failed | Read `build.log` |
| `license_not_accepted`, `bad_license` | An upscaler's vendor files are needed without its license in `--accept-licenses`, or a name there is not `nvidia`, `amd` or `intel` | Accept the license, or build without that upscaler |
| `download_failed` | A vendor's runtime could not be downloaded, or its SHA-256 did not match | Check the connection and build again |
| `compiler_missing`, `cpu_unknown`, `vulkan_headers_missing`, `ffmpeg_missing` | A tool or a package is missing | [Setup](../setup.md#3-set-up-the-compiler); `RX_MARCH` for `cpu_unknown` |
| `cpu_too_old` | A release's build on a CPU without x86-64-v3 (AVX2, BMI1, BMI2, F16C, FMA, LZCNT, MOVBE or another of its features): the message names what it lacks | Build from source (the launcher's main or a pull request), which is built for this CPU; [requirements](../../user/requirements.md) |
| `dlss_sdk_missing` | `--upscaler dlss` without NVIDIA's SDK (not downloaded, no `LONGSHOT_NGX_SDK`) | `--accept-licenses nvidia`, or build without DLSS |
| `compile_failed`, `link_failed`, `renderer_link_failed` | A file did not compile, or a module did not link | Read `build.log`. The next build does not fail the same way at once: a lifted unit that failed is lifted again, a failed link's objects compiled again, and the game link's `lto/` made again |
| `image_missing`, `lift_missing` | `lift` or `compile` alone, before the stage before it | Run `image`, then `lift` |
| `bad_jobs`, `bad_language`, `bad_upscaler`, `bad_compile_shaders` | An option's value | The text names what it takes |

Warnings do not stop a build: `slow_disk`, `low_disk_space`, `asset_not_made` (the game shows its own text, prompts or
shaders without it), `shaders_not_prepared` (the game prepares them at its first start), `romfs_in_place` (an unpacked
dump's romfs can't be linked into the game folder, so the game reads it from the dump), `romfs_copied` (one on a Windows
network share, copied into the game folder), `no_npdm`, and the button prompts' (`prompts_*`, `prompt_picture_*`);
[the events](build-events.md#codes) list them all.

A [hook site](hooks.md#why-a-build-stops-here) that does not resolve stops the lift with its own message, naming the
site.

## Where dev data lives

Everything the development tools keep goes in one **development folder**, apart from the player's data
(`~/.local/share/longshot`, `%APPDATA%\Longshot`): `~/.local/share/longshot-dev` on Linux (`$XDG_DATA_HOME`),
`%LOCALAPPDATA%\longshot-dev` on Windows, or `LONGSHOT_DEV_HOME`. `python -I scripts/dev.py paths` prints it and each
part; `dev.py paths <part>` prints one, for scripts.

**On Windows, run the game from a shell outside a packaged app.** A Store (MSIX) app that keeps AppData virtualized (the
Claude desktop app is one) has its processes' writes under `%LOCALAPPDATA%` and `%APPDATA%` put in a copy of its own
(`%LOCALAPPDATA%\Packages\<app>\LocalCache\`), and the tools it starts, the builder among them, inherit that. The
confined game is in the sandbox's container, not that app's package: it sees the real folders, so a run folder the tools
made is not there for it (`dev.py smoke` stays on the title screen: `skip title: there is no saved game`), nor a shot it
staged in the user folder's `temp\` for them. A terminal of your own (or the app's terminal panel, when it starts shells
outside the package) sees the real folders, as the game does.

| Part | What | Its own variable |
|---|---|---|
| `bases/` | Shared bases, one per commit of main (`dev.py base`) | |
| `tools-store/` | `tools.lock`'s build tools, one folder per `tools.lock`, shared by every checkout (`dev.py` names them with `LONGSHOT_OWN_TOOLS=1`; `dev.py builder --tree <other>` takes that tree's `tools.lock`) | |
| `store/` | The builder's stores, which every base and runtime shares (`compile/`, `lifts/`): `dev.py` passes `--root <tree> --store <this folder>` | `LONGSHOT_STORE` |
| `cargo/` | The cargo target folders `longshot-builder` is compiled in, one per checkout (`<checkout>-<hash>`: a shared one gives stale greens) | |
| `sccache/` | The compiler cache every checkout's cargo shares, when `sccache` is installed (`dev.py` sets `RUSTC_WRAPPER`; `LONGSHOT_SCCACHE=0` turns it off) | `SCCACHE_DIR` |
| `queue/` | The job queue's `history.jsonl`, jobs' `tmp/`, `nvcache/` | `LONGSHOT_QUEUE_STATE` |
| `config/` | `dev_build.json`, `job_queue.json` | |
| `builder-cache/` | `longshot-builder`'s per-user cache for every dev build (runtimes, sources, tools, and the shared shader cache `shaders/<translator stamp>/<drivers>/` that `dev runtime` seeds runtimes from): `dev.py` sets it, so a dev build never fills the player's `~/.cache/longshot-builder` | `LONGSHOT_CACHE` |
| `work/` | `mise run build`'s work folders, one per checkout (`work/<checkout>-<hash>`; `work-windows/`: `RX_TARGET=windows`), for a build, an update, a lift or a compile | `--work` |
| `sdk/` | `scripts/fetch.py`'s SDKs: `ngx-linux/`, `ngx-windows/`, `ffx/`, `xess/`, `sl/` | `LONGSHOT_NGX_SDK` |
| `runs/` | Game runs: `control/` (`longshot_ctl.py`), `memtour-*`, `cover-*` | `--root`, `--out` |
| `update/` | `dev.py update`'s worktree `tree/`, `work/`, the game folder's `backups/`, `history.md` | |
| `tools/` | glslang (`mise run setup`) and Tracy's capture tools (`mise run tracy-tools`) | |

`mise run build -- <longshot-builder args>` is `dev.py builder -- <args>`: it compiles this checkout's `longshot-builder`
(into `cargo/`, or takes `LONGSHOT_BUILD`, a ready-made one), and runs it with the tree, the store and its `work/` folder
as its `--work` unless you give one. `mise run build-dev` is `dev.py builder -- compile`. Both the compile of
`longshot-builder` and its build, update, lift or compile are jobs of the PC's queue (mode `build`), run directly when
they are inside a job already (`dev.py base`, `rt`, `vk`, or any script a job runs: a queue's `LONGSHOT_JOB` or
another of its markers, or a running job's process above this one, whatever environment reached it; a job never
queues again, since its ticket could wait for a timed run that waits for the job around it), with
`LONGSHOT_QUEUE=0`, for the Test Farm
(`LONGSHOT_BUILD` with `LONGSHOT_BUILD_JSON=1`) and where the queue can't be written (`why_direct` in
`scripts/devtools/packs.py`). The compile of `longshot-builder` takes the shared `cargo/` folder's lock only once its job
runs, never while it waits for a slot. Every `dev.py builder` command, not only a build, gets the development folder's
`builder-cache/`.

The queue's tickets are in `$XDG_RUNTIME_DIR/longshot-queue` (Windows: `%LOCALAPPDATA%\Longshot\queue\tickets`).
Tooling's sign-in and chat files stay in `~/.config/longshot` (`%APPDATA%\Longshot`). A checkout keeps its own
`build-linux/` (`build-windows\`: runtimes, `dev.py game`'s folders, `deps/`). On a PC set up before the development
folder, run `python -I scripts/dev.py migrate` once, with no job in the queue (`--dry-run` says what would move). The
development folder's `builder/` is the build tools' folder of the `dev.py` before `tools-store/`: `migrate` says when it
is there, and you delete it once no checkout of yours is that old (it holds downloads only). `dev.py disk --prune` lists
what nothing reads any more, with its size: an older `dev.py`'s bases, `builder/`, `stores/` (the objects and lifts
before `store/`) and `~/.cache/longshot-objects` and `-lifts` (`%LOCALAPPDATA%\Longshot\objects`, `lifts`), among the rest it can remove
([developing](../developing.md#disk-what-uses-it-and-what-goes)). A runtime made again over a build whose shader translator changed (its
`translator_stamp`) drops its game caches and takes the base's; over a base that only moved, it keeps them. The Test Farm sets its stores
and `HOME` itself.

## Tools

| Tool | Purpose |
|---|---|
| `longshot-builder` | A game folder from your dump, and each stage alone |
| `longshot-builder dev` | The lifter's parts: discovery, the sites, the whole lift, the guest profile, single words |
| `cargo run -p build-compile --example plan -- --work <dir>` | What the compile would build, and with which flags |
| `cargo run --release -p build-assets --example assets -- <step> ...` | One asset step alone |
