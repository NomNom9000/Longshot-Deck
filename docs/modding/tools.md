# The tools: Longshot.exe mod

Every mod tool is the builder's: the program the launcher runs to build your game (`Longshot.exe` on Windows, the
builder's binary of the same name elsewhere) answers `Longshot.exe mod <command>`. It makes, checks, tests and packs
a mod, and installs mods from sources, on the game's own crates: the same manifest reader, TypeScript compiler (oxc),
script engine and package reader the game uses. Nothing needs Node, npm, Python or a Longshot checkout.
`Longshot.exe mod help` lists every command and its options.

```text
Longshot.exe [--profile DIR] [--output text|json] mod <command> [options]
```

- `--profile DIR` is the launcher profile a command works on (`run`, `install`, `installed`, `add`...); the builder's
  default profile otherwise. The builder's flags go before `mod` or right after it, never after the command. The
  commands that only read (`installed`, `resolve`, `source list`, `search`, `tags`, `emulators`, `permissions`...)
  answer for a profile not set up yet, one whose `profile.json` names no game files: a launcher shows mods and sources
  before the player has chosen the game ([What the game will do](#what-the-game-will-do)).
- The builder's cache, where the mod store and the sources' listings are, is `LONGSHOT_CACHE`'s ([the mod
  store](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/mod-store.md)).
- `--output json` prints one JSON document and nothing else on stdout, for a launcher or an agent:

  ```json
  {"ok": true, "command": "pack", "result": {}, "notes": ["the lines a person would have read"]}
  {"ok": false, "command": "pack", "error": {"code": "failed", "text": "..."}, "result": null, "notes": []}
  ```

  `result` is the command's own (each is below; `null` when it has none). On a failure what it found is kept in
  `result` (`check`'s problems are the failure's reason).

The exit status is 0, 1 (a failure: a problem found, a test failed), 2 (a usage error) or 77 (a tool it needs is not
installed: `check --types` without tsgo). `run`'s is the game's.

A command that takes a mod's folder takes it as its first argument: the folder with `mod.toml` ([the manifest](manifest.md#modtoml); default: the one you
are in).

| Command | What it does |
|---|---|
| [`init`](#init) | A new mod: its manifest, `src/main.ts`, `tsconfig.json`, the API's types |
| [`types`](#types) | The API's types in `types/` written again |
| [`check`](#check) | The mod as the game would take it; with `--types`, TypeScript's type check too |
| [`format`](#format) | Its sources formatted |
| [`test`](#test) | Its tests, headless, on the game's engine over a fake game; or in the real game |
| [`run`](#run) (`dev`) | The game played with the mod linked in, in dev mode, the control bridge on |
| [`vendor`](#vendor) | The npm packages it imports copied into `vendor/` |
| [`pack`](#pack) | Its `.lsmod` |
| [`anim`](#anim) | A glTF's animations as a file the game plays |
| [`data`](#data) | Your own game's names, on your PC alone |
| [`re`](#re) | Reverse engineering over your own game's code: its strings, calls, constants and vtables, on your PC alone |
| [`asset`](#asset) | Changed game files as asset patches, edited from your own game's files |
| [`source`, `search`, `tags`, `details`, `install`, `update`, `pin`, `beta`, `enable`, `remove`, `installed`, `show`, `add`, `import`, `emulators`, `gc`](#sources-and-the-store) | Mod sources, the store and the profile's mods |
| [`permissions`](#permissions) | The API's permissions as the game asks for them |
| [`installed`, `resolve`, `build-state`, `settings`](#what-the-game-will-do) | What the game's next start makes of the profile's mods, and a mod's settings |
| [`serve`](#serve) | The mod operations as JSON lines, for a launcher |
| [`where`, `doctor`](#where-and-doctor) | Where everything is, and what is missing |
| [`status`, `log`, `reload`, `restart`, `relaunch`, `eval`, `shot`, `press`, `stick`, `sequence`, `release`, `wait`, `teleport`, `age`, `option`, `saves`, `slots`, `watch`, `mem`, `quit`, `raw`](#the-running-game) | The running game, over its control bridge |
| [`allow`](#allow) | A mod of the profile trusted, in the builder's own window |

## What the tools run on your PC

`check` and `pack` read the mod's files and compile its modules without running any of them. **`test` runs
the mod's code and its test files** on the game's engine, outside the game's sandbox; **`run` plays the game with the mod in it**, under the game's own sandbox and with the permissions you granted.
`check --types` runs tsgo, the mod's own when its `node_modules/.bin` has one. So run `test` and `check --types` only on
mods you trust, as you would `npm test` on a project you cloned. `vendor` copies files and never runs a package's code
or contacts npm; `install` never runs a mod's code either.

## Making a mod

### init

```text
Longshot.exe mod init [folder] [--id OWNER/NAME] [--test]
```

A new mod in the folder (made when it is not there): `mod.toml` (its first line, `#:schema <url>`, naming the
manifest's [schema](#schema) for taplo and Even Better TOML), `src/main.ts` (it logs Link's hearts: change it into yours), `tsconfig.json` for TypeScript 7,
`types/` (as [`types`](#types) writes it), a `.gitignore` and a README. With `--test` it writes a starter test too,
`test/main.test.ts` (two tests of the hearts it logs, which [`test`](#test) runs and passes); without it, no test. The
id is `--id`'s (`owner/name`; `owner.name` is taken too), else `local/<the folder's name>`: the owner `local` is for a
mod never published, and `longshot` and `system` are Longshot's own. A folder that has a `mod.toml` already is refused;
a file of the others that is there already is kept.

Result: `{"id", "dir", "written": [...], "kept": [...]}`.

The `tsconfig.json` is the one every example uses: `target` and `lib` ES2023, the language the game runs; `module`
ESNext with `moduleResolution` Bundler, so an import names a `.js` file the game finds as its `.ts`; TSX through
`longshot/ui`; `strict`, `isolatedModules`, `verbatimModuleSyntax` and `noEmit`; `include` `src`, `test` and `types`.

### types

```text
Longshot.exe mod types [folder] [--game] [--lib]
```

Writes the API's TypeScript types into the mod's `types/`, for your editor and tsgo (the game never reads them: it
strips types as it compiles):

- `types/longshot.d.ts`: the API's declarations (`longshot`, `longshot/game`, ...), those of the builder that wrote
  them: run `types` again after a Longshot update;
- `types/longshot-testing.d.ts`: the test API (`longshot/testing`: `Tests`, `FakeGame`, `Assert`; [testing](testing.md));
- `types/longshot-env.d.ts`: the mod's own, from `mod.toml`: its required features (the API's types give a field a
  build can lack as `T | null`; a required one is `T`) and its declared settings (`settings.get` and `set` take only
  their ids, each with its value's type). Run `types` again after changing `requires` or `settings`;
- `types/mod.schema.json`: `mod.toml`'s JSON Schema, a copy of what [`schema`](#schema) prints, for an editor with no
  network.

A `mod.toml` whose first line names no schema is given the `#:schema` line, and a `mod.toml` that names no
`"$schema"` is given one as its first field, the schema's URL (the rest of the file is kept as it is). A file that already says the same is left alone. None of them ships: `types/` is yours, and the `.gitignore` leaves
them out. Result: `{"api": "<API version>", "files": [{"file", "written"}]}`.

`--game` also writes the types made from **your own copy of the game**, read where the builder has your game's files
(the game it built, as [`data`](#data) reads them), beside mod.toml:

- `longshot-components.d.ts`: a type for each actor component type with its paths (through the files it names:
  `LifeParameters/MaxLife`) and their types, and `ContentComponents` augmented with each component reference, so an
  actor's `components` ([content](content.md#component-types)) is typed;
- `longshot-components.json`: the same as data (`{"written", "refs", "types"}`);
- `longshot-ainb-schema.txt`: the node classes a behaviour tree's [new nodes](behaviour.md#new-nodes) may be, the
  schema the game makes of your game's trees.

They are made of the game's files: **never commit or ship them** (the mod's `.gitignore` lists them, and
[`pack`](#pack) leaves them out); write them again after a game update. With them in the folder, [`test`](#test)'s fake
game checks your content's components and a tree's new nodes against them (`game.content`'s `problems`). With `--game` the result also has `"game":
{"actors", "types", "trees"}`.

`--lib` also writes a library's published declarations, `mod.d.ts` beside mod.toml ([mods
together](mods-together.md)): `declare module "mod:<id>"` with each name of `"exports"` as the entry module exports it
(through `export ... from` and `export *`), each return type `R` as `Promise<Awaited<R>>`, its JSDoc kept, and the
imports of other packages its types need. The types come from oxc's isolated declarations, what a declaration file
can say of a module from its text alone, without TypeScript: write each export's parameter types, and its return type
unless it returns a literal. An export whose types cannot be said, a name the entry does not export or one that is not
a function is listed (`not ok - ...`), nothing is written and the command fails; the result has `"problems"`. Commit
`mod.d.ts`: it ships. [`check`](#check) says when it is stale (not what `--lib` makes now; its first comment lines
aside).

### schema

```text
Longshot.exe mod schema
```

Prints `mod.toml`'s JSON Schema (draft 2020-12): every field with its description, the permissions, the patterns of
ids and versions, and the rules between fields ([the manifest](manifest.md#every-field)). It is made from the game's
own reader of manifests, so it is this Longshot's. A mod's `mod.toml` names the served copy,
`"$schema": "https://longshot.magicbean.dev/schemas/mod.schema.json"`, and [`init`](#init) and [`types`](#types) write a copy into `types/mod.schema.json`.
Longshot's own built-in mods' fields are in it too (`rust`, a setting's `native` and `place`, `ipc`,
`system`), each said to be theirs alone. Result: `{"url", "schema"}`.

### permissions

```text
Longshot.exe mod permissions
```

Lists the Mod API's permissions as this Longshot's game asks the player for them: each one's name, risk and the words
of its prompt, and whether only Longshot's own built-in mods may hold it. The table is the API schema's, made into the
game at its build, so this command is the stable way to read it: a launcher or a tool asks here, keeps no copy of its
own, and never reads the schema's files (whose folder may move). Result: `{"format": 1, "permissions": [...]}`, in the
schema's order; within a format, keys are only ever added. Each permission: `{"name", "risk", "told", "system",
"off_pc", "raw", "pattern", "held_by"}`: `risk` `low`, `medium`, `high` or `unsafe` (the [tier](permissions.md) the prompt
puts it in), `told` what the player is told at the grant, `system` held by built-in mods alone (a player's mod that
asks for it is refused), `off_pc` a way off the PC (never held with raw data), `raw` raw data that stays on the PC (`romfs.read`,
`memory.read`, `stats.system`: never held with a way off it), `pattern` a name a mod fills in
(`net:<origin>`, asked for as `net:wss://example.org`), `held_by` the permissions whose grant gives it (itself, and for
a hooks tier each tier above it).

### check

```text
Longshot.exe mod check [folder] [--types]
```

The mod as the game would take it, without running it:

- its manifest, by the game's own reader, and the lint rules: permissions declared and used, imports, data reads, the
  package's files, budgets, its `api` against this Longshot's;
- every module it ships compiled as the game compiles it (TypeScript by oxc; JavaScript parsed) and linked from its
  entry and its content module as the game links them: each import an API module this version has (the content
  module's only those it may), a `mod:` dependency, or a file of the mod that ships;
- its images (PNG, as the game decodes them), its glTF models, and its animation files, each made again from the glTF
  beside it so it is the mod's own ([assets](assets.md));
- its own hook sites (`sites.toml`), by the builder's reader of them;
- its [typed patches](files.md#typed-patches-changing-keys-not-whole-files) (`patches/`), each read as the game reads
  it (a file under `node_modules`, which a package leaves out, as a warning); in an
  [event flow patch](files.md#event-flows), a warning for an op that names an id only a later op gives (the ops apply in
  order, so the game leaves it out unless the flow has an event of that name). What needs the game's own file (its
  keys, a flow's events) the game checks as it applies the patch. A patch the content module makes by a call
  ([`patch`](content.md#typed-patches)) is not checked here, as nothing of the mod runs: [`test`](#test) and the game
  check it at the call;
- that it holds no [`data`](#data) output;
- with `--types`: the API's types written (as `types` writes them) and TypeScript 7's `tsgo --noEmit -p <folder>` run,
  the mod's own (`node_modules/.bin`) else the PATH's. Without tsgo it says so and exits 77.

A folder of a checkout's `game/mods/` is a built-in mod, checked as the game takes its own: its `system/` id
allowed, a Rust one's `mod.toml` by the native reader and its `sites.toml` as the core's. Anywhere else a `system/` id is
refused, as the game refuses a player's mod claiming one.

Errors fail it; warnings and hints do not. Result: `{"id", "version", "problems": [{"file", "line", "col", "severity",
"code", "text"}], "errors", "warnings", "types": "checked" | "not installed" | null}` (`line` and `col` when the
problem has a place).

### format

```text
Longshot.exe mod format [folder] [--check]
```

The mod's JavaScript and TypeScript (`.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.mjs`, `.cjs`, `.jsx`) formatted with oxc's
formatter, the engine of oxfmt: 120 wide by default, or a `.oxfmtrc.json`'s `printWidth`, `useTabs`, `tabWidth`,
`semi`, `singleQuote`, `jsxSingleQuote`, `trailingComma`, `arrowParens` and `bracketSpacing`. Left out:
`node_modules/`, `dist/`, `vendor/`, dot folders, and the declarations the tools make (`types/`'s, a library's
`mod.d.ts`). A file that does not parse is named, not rewritten. With `--check` nothing is written and the command fails
naming each file that is not formatted. JSON is left as it is.

Result: `{"files", "changed": [...], "failed": [...]}`.

### test

```text
Longshot.exe mod test [folder] [--filter TEXT] [--echo]
```

The mod's tests, headless, in the game's own script engine over the API's own services, with the game under them faked
in Rust: no game, no window, nothing of the game's files. `--filter` runs the tests whose name has the text; `--echo`
prints the mod's log lines as they come. [Testing](testing.md) is the guide.

Result: `{"mod", "tests": [{"name", "file", "ok", "status", "ms", "frames", "error"}], "passed", "failed",
"skipped"}` (`error` null when it passed, why it was skipped when it was).

```text
Longshot.exe mod test [folder] --game [--save NAME] [--window] [--timeout S]
Longshot.exe mod test [folder] --live [--filter TEXT] [--socket ADDR] [--timeout S]
```

The same test files in the real game ([testing](testing.md#in-the-game)):

- `--game` plays the profile in the game's **test mode**: the mod (or every mod of a folder of mods) loads alone, in
  dev mode; its tests run once a save is loaded, then the game quits. Headless and muted unless `--window`. `--save`
  names the save the run says it started from (`HOS_MOD_TESTS_SAVE`, what `game.loadSave` checks); `--timeout` is the
  game's own limit (1800 s; at least 30). The game writes `results.json` and `junit.xml` into a new folder of the
  cache's `mod-tests/`, named in the first line; they are taken only whole and when the game's exit code is the one
  they say.
- `--live` runs them now in the game [`run`](#run) started (dev mode), over the control bridge, beside your play.

Each test's line is printed as above, then `N passed, N failed (in the game)`. Result: the game's `results.json`:
`{"passed", "failed", "skipped", "exit", "mods": [{"mod", "tests": [{"file", "name", "status", "message", "stack",
"frames", "ms"}]}]}`.

### run

```text
Longshot.exe mod run [folder] [--eval] [-- game arguments]
```

The dev loop. The mod is checked as `check` checks it (without `--types`), then the profile is played through the
builder's own play (a build first when it needs one) with the mod's folder **linked in, not copied**: the game reads the
folder where it is, in place of a mod of the same id in the profile, on with no list entry; its sandbox reads it too.
The game starts in **dev mode** (`--mod-dev`: `dev.enabled()`, `log.debug` lines, the control bridge's dev-only
requests; [dev](dev.md)). What follows `--` is passed to the game as it is.

Reloading is the game's own: the loader watches every running folder mod where its folder is, and a folder outside the
profile's `mods/` is walked **every 2 seconds**, so saving a file reloads the mod with nothing more from you. A change
of `mod.toml`, its sites or its `exefs/` waits for the next start, as for any mod. `HOS_MODS_WATCH=0` turns the watch
off.

The game's [control bridge](#the-running-game) is on, at an address of the profile's own (a socket in a private
folder of `$XDG_RUNTIME_DIR` on Linux, a named pipe on Windows; the second line says it), so the commands below find
this game without being told. `--eval` lets [`eval`](#the-running-game) run code in the game (`HOS_CONTROL_EVAL=1`).
`mod dev` is the same command, by its old name.

The command ends when the game does: **its exit status is the game's**. Result: `{"id", "folder", "bridge"}`.

### vendor

```text
Longshot.exe mod vendor [folder] [--condition NAME]...
```

The npm packages the mod imports, copied into `vendor/` with its imports rewritten to them, so the game loads them as
the mod's own files ([packages](packages.md#npm-packages-in-a-mod)). Install them first with the package manager you
like (`npm install left-pad`); `vendor` reads `node_modules/` and never contacts npm or runs a package's code.

- It reads the mod's scripts in `src/`, `test/` and `tests/`, and resolves each import of an npm package in
  `node_modules/` as Node and the bundlers do (package.json's `exports` with the conditions `import`, `module` and
  `default`, and each `--condition` you add; then `module` and `main`). An import used only for its types is left.
- It copies only the files reached, into `vendor/<name>@<version>/`, with each package's licence files and each
  module's TypeScript declarations.
- It rewrites each import into the relative path of the vendored file (`../vendor/left-pad@1.3.0/index.js`).
- It records `vendor/longshot-vendor.json` (it ships): each package's name, version, licence, content hash and files,
  and what each rewritten import was, so the next run updates them and removes a package no longer imported. A folder
  of `vendor/` it did not make is never touched.
- It refuses Node's built-in modules (`node:fs`), native addons, a package exported only for `require`, files the game
  cannot load, and CommonJS that calls `require()`. CommonJS that requires nothing (`module.exports = ...`, UMD) is
  made a module.

Nothing is written unless all of it can be done. Result: `{"packages": [{"name", "version", "license", "sha256",
"files"}], "rewritten": [{"file", "from", "to"}], "removed": ["<name>@<version>"], "record":
"vendor/longshot-vendor.json"}`.

### pack

```text
Longshot.exe mod pack [folder] [--out FILE]
```

The mod's package, `<owner>.<name>_<version>.lsmod` in its folder (or `--out`): its shipped files in a zip. The mod is
checked first, as `check` checks it without `--types`, and a mod with a problem is not packed; then the package is read
back with the game's own archive reader, so a name or a size the game would refuse fails here. What ships: `mod.toml`,
`src/`, `vendor/`, a library's `mod.d.ts`, the mod's assets, data, README and licences; never tests (`test/`, `tests/`,
`*.test.ts`), `types/`, `node_modules/`, the npm and TypeScript project files or dot files ([packages](packages.md)).

Result: `{"id", "version", "file", "size", "sha256", "files": [...]}`; `sha256` is the mod's [content
hash](publishing.md#the-content-hash), the same for the folder and the package.

### anim

```text
Longshot.exe mod anim <file.gltf|.glb> [--out FILE] [--fps 60] [--loop] [--name NAME]
```

A glTF's named animations written as an animation file the game plays (`.anim.bfres`; [assets](assets.md)): `--out`
defaults to the glTF's name with `.anim.bfres`, `--name` (the name in the file's header) to that file's name, `--fps`
to 60, the frames a second the game plays a clip at. Keep the glTF beside the file under the same name: `check` makes
the file again from it, at 60 or 30, to see it is your own. A file an earlier `mod anim` wrote at its old default, 30,
plays twice as fast: write it again.
Older animations containing rotation channels may play with their bones turned the wrong way. Regenerate them before
packing your mod, since `check` no longer recognizes them as your own. The rotation fix leaves animations without
rotations unchanged.

Result: `{"file", "size", "animations": [{"name", "frames", "bones"}]}`.

### mesh

```text
Longshot.exe mod mesh <file.glb|.gltf> [--out FILE.lsmesh] [--image FILE.png] [--height M | --scale S] [--yaw DEG] [--atlas PX]
```

A glTF you exported made a static mesh (`.lsmesh`) and its base colour image, for `prop` or an actor's `mesh`
([assets](assets.md#static-meshes)). No game file is read. `--out` defaults to the glTF's name with `.lsmesh`,
`--image` to the mesh's name with `_basecolor.png`. The mesh stands on its base, centred, at the glTF's own size in
metres, `--scale`d or `--height` metres tall, turned `--yaw` degrees about Y. Several materials, or a texture that
repeats, make one atlas of `--atlas` pixels a side (2048; at most 4096). It refuses an output that is the glTF, a file
the glTF reads, or the other output. The glTF and its files are at most 256 MiB, its textures at most 4096 pixels a
side and 64 of them, and the whole at most 544 MiB once read (eight textures of the largest size and the geometry).

Result: `{"mesh", "image", "vertices", "triangles", "size": [x, y, z], "tiles", "notes"}`.

### skeleton

```text
Longshot.exe mod skeleton --model <ModelProjectName>.<FmdbName> [--out FILE.skeleton.gltf]
```

A model's skeleton from **your own copy of the game**, as a glTF to animate against ([assets](assets.md)): a node a
bone, with its name, its children and its rest pose (translation, rotation, scale), and no mesh. The model is the
copied actor's ModelInfo's `<ModelProjectName>.<FmdbName>` (`Model/<that>.bfres.zs` of your game), read where the
builder has your game's files (as [`data`](#data) reads them). `--out` defaults to `<model>.skeleton.gltf` here, and
must end in `.skeleton.gltf`: the file is made of your game's model, so **never commit or ship it**, and
[`pack`](#pack) leaves such files out.

Result: `{"file", "bones"}`.

### shapes

```text
Longshot.exe mod shapes --model <ModelProjectName>.<FmdbName>
```

A model's shapes and materials from **your own copy of the game**, read as [`skeleton`](#skeleton) reads the model:
each shape with its material, its vertices, its index count at each level of detail (the most detailed first), the
bone it hangs on and the bones its vertices are weighted to. A shape is the part of the mesh one material draws, so a
material's name is what [`actors.setMaterialVisible`](reference.md#actors) hides. Nothing is written; the list names
your game's parts, so keep it on this PC, as [`data`](#data)'s reference. An actor's named groups of materials (the
ones its gear hides) are parameters, not in the model: `await read.component(file, "EquipmentUserParam")` reads them,
`file` the file name of the actor whose pack holds them.

Result: `{"model", "materials": [{"name", "shapes"}], "shapes": [{"name", "material", "bone", "vertices", "skin",
"lods", "skinned"}]}`.

### asset

```text
Longshot.exe mod asset extract <path>...   [--mod DIR] [--force]
Longshot.exe mod asset extract <path> --patch FILE.json [--patch FILE.json]... [--mod DIR] [--force]
Longshot.exe mod asset diff [path...]      [--mod DIR]
Longshot.exe mod asset edit <path>...      [--mod DIR] [--force]
Longshot.exe mod asset status              [--mod DIR]
Longshot.exe mod asset to-patch <path>...  [--mod DIR]
Longshot.exe mod asset files [prefix]
Longshot.exe mod asset json <path>
```

A mod's changed game files as [asset patches](files.md#asset-patches) (`romfs/<path>.lspatch`, [the
format](lspatch.md)), made from copies of **your own game's** files that you edit. A path is the file's in the RomFS,
with or without its `.zs` (`Model/Link.bfres` or `Model/Link.bfres.zs`); a path under `extracted-assets/` or `romfs/`
is taken too. The game's files are read as [`data`](#data) reads them. `--mod` is the mod's folder (default: here).

- `extract`: the game's file, decompressed, written to `extracted-assets/<path>` (its `.zs` left off) to edit, as the
  game serves it with the mod: its whole copy (`romfs/`'s, else `romfslite/`'s) when it ships one, else its patch
  applied. A copy with edits no patch holds yet is not written over without `--force`. After a game update that
  changed the file, the old patch no longer applies: `--force` extracts this game's file and keeps the old patch until
  `diff` writes the new one. Before any copy it writes `extracted-assets/.gitignore` (`*`), which git takes over every
  rule above it, so the copies are never committed whatever the mod's own `.gitignore` says (which it leaves as it is). A
  `.gitignore` inside `extracted-assets/`, or (where git is installed) a file there git already tracks, is refused
  first: run `git rm --cached -r extracted-assets` for the latter. When git is installed but cannot say (a damaged
  index), nothing is written either.
- `diff`: each edited file of `extracted-assets/` (or those named) written as its patch (whole or not at all: a
  patch there before is kept until the new one is complete), against the game's file; a
  file that is the game's again has every patch of it removed (`romfs/`'s and `romfslite/`'s, so none is served in
  its place). It says what it wrote.
- `edit`: `extracted-assets/<path>` made again from the game's file and the mod's patch (or whole copy).
- `status`: each patch and whole game file in `romfs/` and `romfslite/` (a patch's suffix in any case, as the game
  takes it); for a patch, whether it was made from your game's file
  (after a game update that changed the file it was not: extract and diff it again); and each extracted file whose
  edits no patch holds yet.
- `to-patch`: a whole game file the mod ships in `romfs/` (or `romfslite/`) made a patch, and the whole file removed (a file the same as
  the game's is only removed).
- `files`: the game's paths in the RomFS (those starting with `prefix`), to find the file to extract or patch. No mod
  folder is read. A pack is listed as the one file it is, without its members.
- `json`: a BYML file of the game's as JSON, as the mod API's [`content.read`](content.md#reading-the-games-data) reads
  it (the whole document, up to `mod data`'s limit, past the scripts' own): what a
  [typed patch](files.md#typed-patches-changing-keys-not-whole-files)'s paths name. No mod folder is read. Not a file
  inside a pack.
- `extract <path> --patch FILE.json`: a preview, to see what typed patches make of a file before the mod ships them: the
  file as `extract` has it, with their ops applied too, in the order given (their `target` is not read), written to
  `extracted-assets/.preview/<path>`. Your copy to edit is left alone, each preview writes over the last, and `diff`
  and `status` leave them out: the game applies a typed patch itself, so its changes never go in an asset patch too. One
  path at a time, of a BYML file directly in the RomFS, not one inside a pack; the patches that change BYML (`ops`,
  `rows`, `placements`, `flags`, `rails`), not a text archive's (`texts`), an event flow's (`flow`) or the sound links'
  (`links`). If an op is not applied, or a `"where"` matches nothing, each is named and nothing is written.

**Files inside a pack are not read** by any `asset` command: only files directly in the RomFS. An actor's parameters
(`Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml`, the first example of a [typed
patch](files.md#typed-patches-changing-keys-not-whole-files)) are in its pack, `Pack/Actor/Enemy_Octorok.pack.zs`, so
they are not listed, shown or previewed, though a typed patch changes them in the game.

**`extracted-assets/` is your game's data**: `pack`, `check` and the store never ship it and the content hash leaves it
out. No pristine copy is kept beside it: the original is always read from your game.

Result: `{"files": [{"path", "action" | "state", "note"}]}`; `files`'s is `{"files": [path...]}`, `json`'s
`{"path", "document"}`.

### sites port

```text
Longshot.exe mod sites port [folder] --to IMAGE [--from IMAGE] [--write] [--json]
```

A mod's own hook sites (`sites.toml`: an [unsafe mod](unsafe.md)'s, or a built-in mod's in `game/mods/<name>`) found in
another game build, and with `--write` each found one's entry for that build added to its row (`builds.<build> = { fn =
"f_..." }`, after the row's last key). IMAGE is what a lift made of that build on this PC from your own dump: a folder
with `image.json` and `image.bin`, or the lift's work folder (`<work>/sa/image`). The table is read by the builder's own
reader, and each site is looked for in the build's code as the build looks for it, so a site found here is one the
build will find:

- **there**: its row has an entry for the build already;
- **found**: a signature finds it there once and its guards hold: its own, else another build's entry's (the `--from`
  build's first), whose offset, signature and guards the new entry then carries;
- **found with a longer signature**: with `--from` (the image of a build the site has an entry for), its code there,
  its signature's words then the words after them, up to 16, finds it once and its guards hold: written as the new
  entry's signature;
- **needs a person**: not there, there several times, or found once where a guard differs (its function changed);
  `--write` still writes the entries of the other sites found.

A function the mod calls (`[[function]]`) is found the same way, and what is found must also be where a function of the
build begins (and not an import's stub): a match anywhere else is passed over for the next signature, and with none left
it needs a person. When the image doesn't give its functions, the match is reported as unverified.

A row that names one of the game's own sites is the game's table's to find, and left out. Nothing is sent anywhere;
the suggestion's words are your build's, so check them before you publish them. `--json` prints the result; the
command fails when a site is not found. Result: `{"build", "sites": [{"name", "ok", "function", "why", "unverified",
"suggest": {"signature", "function"} | null}]}`.

### Screen effects: glslang

A screen effect's shader ([gfx](gfx.md)) is a `.glsl` file, and the game compiles it when the mod makes the effect
(keeping the result in its cache until the file changes): a mod ships the `.glsl` alone. `shaders` is the same compile
here, to see the errors before a start:

```sh
Longshot.exe mod shaders [folder] [--check]
```

`shaders` compiles every `.glsl` in the mod's folder (outside dot folders, `node_modules` and `dist`) as a fragment
shader into SPIR-V 1.0, with the compiler the game has inside (shaderc, glslang inside: nothing to install), and checks
each against the effect template as the game does. An error names the file and line. It writes the `.glsl.spv` beside
each (a look at the SPIR-V; `mod pack` leaves them out, and the game does not read them); `--check` writes nothing and
fails when a `.spv` there is not what its `.glsl` compiles to now.

Result: `{"files", "ok", "failed"}` (the `.glsl` files, `/`-separated, relative to the folder).

## data

```text
Longshot.exe mod data [--out FILE] [--json] [--lists a,b] [--language L]
```

The game data reference, from **your own game**: the names of its actors, maps, items, flags, songs, sounds, messages,
models, textures and tables, which these docs never list (they are the game's data). It reads the game where the
builder has it: the version folder's RomFS index (a game built from a `.nup`), else its `romfs/` folder, else the game
input's when it is a dump's folder; with the game's own readers. It fetches nothing and writes nowhere but `--out`.

- Without `--json` or `--out` it says each list's count; `--json` prints the document; `--out FILE` writes it.
- `--lists actors,flags` takes only those lists (default: all ten). `--language` is the texts' language (an archive's
  code such as `USen`, or a language such as `en-US`; default: the game's).
- The document: `{"data": 1, "notice", "longshot", "made", "game": {"language", "languages"}, "lists": {name:
  [rows]}}`, each row an object with a `"name"`, each list sorted, so two runs on one game give the same lists.
- The game's files name its flags by hash only: a row of `flags` is named from Longshot's [flag name
  list](flag-names.md) when the list has its hash, with its `category` and `meaning`, else by the hash; its `hash`
  is always there.

**Never share it.** It carries a notice near its start: *"longshot mod data: made on this PC from the player's own game
(its names and texts). Keep it on this PC: never put it in a mod, a package, a repository, an issue or a chat."*
**`--out` inside a mod's folder is refused**, and `check` and `pack` refuse a mod folder that holds a file
with the notice. With `--output json` the result is the document when `--json` is given, else `{"file", "counts"}`.

## re

```text
Longshot.exe mod re index [--work DIR | --image DIR]
Longshot.exe mod re fn F | dis F | callers F [--depth N] | callees F [--depth N] | xrefs ADDR
Longshot.exe mod re strings TEXT [--regex] | const VALUE | vtable ADDR | vslot F
```

Reverse-engineering tools for an [unsafe mod](unsafe.md)'s author, who needs a function of the game's to hook (a
[site of their own](unsafe.md#your-own-hook-sites-sitestoml-and-longshothooks)) or to call
([`hooks.call`](unsafe.md#calling-the-games-functions)) that the team has not named. They answer from a **code index
of your own game**, made on your PC: what the lift's discovery finds in your game's image (its functions, its calls, the
addresses, strings and constants its instructions make, the function pointers in its data), the facts Longshot's own
developers use ([reverse engineering](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/reverse-engineering.md)).

**`re index`** makes it, once for each game build (again after a game update, or a change to the ExeFS mods the build
takes, which change the code). It reads the image the builder lifted your game from: the work folder, in the builder's
cache, of the profile's game folder (so build the game once first); `--work DIR` names another work folder,
`--image DIR` a folder with `image.json` and `image.bin`. Discovery runs on the image alone, as `longshot-builder dev facts` does: an ExeFS patch a player can switch at play time
has its other function bodies lifted too, and what only those bodies hold (a function, a call) is not in the index. It
takes about a minute, and writes the index into the
builder's cache, `<cache>/re/<build>-<generation>` (a few hundred MB; never a mod's folder), where the queries find the one made
last. It fetches nothing and sends nothing. Result: `{"index", "build", "image", "counts"}`.

| Query | What it prints |
|---|---|
| `fn F` | A function: its size in instructions, module, code ranges, how many calls reach it, its calls (a virtual call with its slot), the strings it uses, the vtables it is in |
| `dis F` | Its instructions, each branch's target named and each address it makes with the string there |
| `callers F [--depth N]` | Who calls F (`bl` and tail calls), and who calls them, up to N calls away (default 1) |
| `callees F [--depth N]` | What F calls, the same way, and its virtual calls (`vcall slot N`: their target is not known from the code) |
| `xrefs ADDR` | Every call to ADDR, every instruction that makes its address, loads or stores it, and every data word that holds it |
| `strings TEXT [--regex]` | The strings the code makes the address of that hold TEXT (with `--regex`, that match it: Rust's `regex`), at most 500, each with the functions that use it |
| `const VALUE` | The functions with that constant: a `mov`/`movk` sequence, an immediate (`add`, `cmp`, logical), an `fmov`'s float, or a 4- or 8-byte value the code loads. Decimal or `0x` hex; a negative one is found as 64 and as 32 bits (`mod re const -- -0x10` for a negative hex) |
| `vtable ADDR` | The function pointers from ADDR on, each with its slot (its byte offset in the table) |
| `vslot F` | The vtables F is in, at which slot, and how many virtual calls go through that slot |

F is a function's entry: `f_80123450`, `0x80123450`, `80123450`, or an exported symbol's name. An address inside a
function is refused with the function it is in (`not an entry; it is inside f_...`). Addresses print as hex without
`0x`, and every row is `key=value` pairs. With `--output json` the result is the answer: the rows as an array of
objects, `fn` an object, `dis` an array of lines.

**Never share any of it.** The index, and everything a query prints, is made of your own copy of the game: its code's
addresses, its names and its texts. Keep it on your PC: never put it in a mod, a package, a repository, an issue, a
pull request or a chat, nor paste it to anyone helping you. What a mod ships is what a [`sites.toml`
holds](unsafe.md#your-own-hook-sites-sitestoml-and-longshothooks): a name, an offset and a few instruction words, most
with their operands masked. To remove the index, delete the cache's `re/` folder.

### A worked example

Made up here (your game's names, addresses and texts are its own): you want to know when the game shows a pause
message whose text, in your game's files, is `Paused`.

```console
$ Longshot.exe mod re index
indexing .../work/Longshot-1a2b3c4d/image (its discovery: a minute or so)
index of build 0123456789abcdef... in .../re/0123456789abcdef-18f3c2a1b: 210000 functions, ...
$ Longshot.exe mod re strings Paused
addr=81a00040  text="Paused"  functions=[f_80345600]
$ Longshot.exe mod re callers f_80345600 --depth 2
depth=1  function=f_80300100  from=f_80345600  pc=80300158  kind=bl
depth=2  function=f_80200000  from=f_80300100  pc=80200a10  kind=bl
$ Longshot.exe mod re fn f_80345600
function: f_80345600
entry: 80345600
instructions: 42
labels: 3
module: main
runs: 80345600-803456a8
callers: 1
calls:
  kind=bl target=f_80345900
  kind=vcall slot=28
strings:
  addr=81a00040 text="Paused"
$ Longshot.exe mod re dis f_80345600
80345600  a9bf7bfd  stp x29, x30, [sp, #-0x10]!
80345604  f000b5c0  adrp x0, #23834624
80345608  91010000  add x0, x0, #64  ; 81a00040 "Paused"
8034560c  940000bd  bl #756  -> 80345900 <f_80345900>
...
```

`f_80345600` makes the string's address and is called from one place, `f_80300100`: the candidate. `dis` shows its
words for a signature (a few instructions with the branch targets and the `adrp` pages masked: [signatures](../dev/reference/hooks.md#signatures)),
and its entry is a site's `builds.<your build> = { fn = "f_80345600" }`. A site on it with a listener that logs
([`listen`](unsafe.md#your-own-hook-sites-sitestoml-and-longshothooks)), and one play, confirm it runs when the message
shows. `mod sites port` finds it again in the next game version.

## Sources and the store

A player's mods come from **sources**: a repo (an index of many mods, signed), or a single mod (a git repository, or an
`.lsmod` at an HTTPS URL). What they are and how they are trusted is in [publishing](publishing.md); where installed
mods are kept is the [mod
store](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/mod-store.md). These commands
are the operations the launcher and the game's Mods tab use ([the mod
operations](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/mod-ops.md)): with
`--output json`, each result is the operation's.

| Command | What it does |
|---|---|
| `source add <url> [--path DIR] [--follow-branch] [--accept-key KEY] [--yes]` | Shows what the URL is (a repo or a single mod, its name, its key, its mods); with `--yes` adds it. `--path`: a single mod in a sub-folder of a git repository. `--follow-branch`: a single git mod's default branch offered too, as a pre-release. `--accept-key`: a repo's new key accepted |
| `source list [--refresh]` | The sources in your order (refreshed: fetched again), the [default repo](publishing.md#the-default-repo) among them unless you removed it; a source never fetched yet is fetched first |
| `source refresh [url]` | One source fetched again, or every one: the sources list (only the one named) |
| `source remove <url>` | A source removed (its installed mods stay); the default repo, once removed, stays removed until added again |
| `source order <url>...` | Your order of the sources, every one once: the first that offers an id is the one used |
| `search [words] [--tag T]... [--sort relevance\|name\|updated] [--page N] [--per-page N] [--source URL] [--unsafe] [--fits]` | The mods the sources offer, each with the release an install takes (the newest that loads here) and a newer one held back. Mods of the unsafe tier are left out unless `--unsafe`; `--fits`: only those with a release that loads here, a content-only mod (no `api`) among them |
| `tags [--source URL]` | The tags and categories the sources' mods have, each with how many mods |
| `details <id> [--source URL]` | A mod's releases (each with its tier, fit, whether it loads here and why not, licence, dependencies, withdrawn, beta), readme, licences and vendored packages |
| `install <id> [--version V] [--source URL] [--sha256 HASH] [--plan]` | A mod into the store and the profile (by default the newest release that loads here: [betas and what a release needs](publishing.md#betas-and-what-a-release-needs)), with every required dependency the profile lacks. `--plan`: only what it would fetch |
| `update [id] [--refresh]` | One mod, or every one with an update: the newest release that loads here (a pinned mod stays) |
| `pin <id> <version>`, `unpin <id>` | A mod kept at a version (installed at it first), or let move again |
| `beta <id> on\|off` | Get a mod's betas (installs and updates take the newest release that loads here, beta or not), or its stable releases only, the default. Kept by the builder for every profile; set before or after installing. It is about what an install or an update takes on its own: `--version` still installs the beta it names, a source that follows its branch still takes the branch's commit when it loads, and turning betas off never moves an installed beta back to an older stable (its next stable newer than it is its update) |
| `enable <id>`, `disable <id>` | A mod of the profile switched on or off (`profile.json`, in place, under its lock), by the Mods tab's rules |
| `order <id> --up\|--down\|--to N` | A mod moved in the profile's load order (system mods stay first) |
| `remove <id \| mods/folder> [--all-profiles] [--keep-files]` | A mod out of the profile (or of every profile); a mod of your own has its files in `mods/` deleted unless `--keep-files` (a folder that the game lists under another id, or that holds another mod, is kept). A folder of `mods/` that no entry names is deleted the same way |
| `installed` | Every mod the next start sees, as the game reads it, with its updates and pins ([below](#what-the-game-will-do)) |
| `show <id>[@version]` | A version in the store: its files, source, hash and dates, and its other versions |
| `add <file.lsmod \| file.zip \| folder> [--plan] [--replace [ID]]` | A mod of your own copied into the profile's `mods/`. Over a mod of the same id it is refused unless `--replace` names that id (a bare `--replace`, last: any), and a replace with other files drops the old mod's grants. `--plan`: only what it would add |
| `import <folder \| file.zip \| file.rar \| file.7z> [--name NAME] [--plan] [--replace [ID]]...` | Emulator mods (bare `romfs/`, `romfslite/`, `romfs_ext/` ([kept as they are](files.md#emulator-mods-romfslite-and-romfs_ext)), `exefs/`, or `atmosphere/exefs_patches/<name>/` patch files, up to four folders deep; a patch set inside another such mod too) converted once into mods `local/<name>` in the profile's `mods/`. Two that would be one id are refused before anything is written: import each folder alone, with `--name` for one. Over a mod of the profile's of the same id (an earlier import, a mod added) it takes the old mod's place; given `--replace ID` (once for each), only over those it names: another is refused, naming each such mod, and nothing is written then. The result says which it replaced; one with other files drops the old mod's grants. `--name`: the one mod's name; `--plan`: only what it would add (ids, content hashes, code, permissions, which it would replace), nothing written |
| `emulators` | The emulators on this PC (Eden and its forks, yuzu, suyu, sudachi, citron, torzu, Ryujinx) and their mods for this game, for `import` |
| `gc [--dry-run]` | The store's versions no profile uses removed (each mod's previous version kept 14 days) |

A `.zip` is read by the game's own archive rules: no entry out of its folder, no link, the size caps.

Trusting a mod's permissions always goes through the builder's own confirmation window, whoever asks. `show`'s result is
`{"id", "version", "hash", "source", "installed", "last_used", "keep", "size", "files": [{"path", "size", "blob"}],
"missing", "versions"}`.

### The results a launcher reads

With `--output json` these are stable: keys are only ever added. `null` is a value not known.

- A release's **tier**: `risk` (`low`, `medium`, `high`, `unsafe`: its riskiest permission; one the schema does not
  have counts as `unsafe`), `unsafe` (bool), `replaces_game_files` (bool: it ships a whole file in `romfs/` or
  `romfslite/`; [asset patches](files.md#asset-patches) alone do not count. Longshot works it out from the files for
  a single-mod source; for a repository it is the index's own value, `false` when the index leaves it out). Its
  **fit**: `fits`
  (bool, or `null` for a 0.x API release that gives no `api_minor`), by the loader's rule against `game_api`.
- **Held back**: `held`, `{"version", "prerelease", "code", "why"}` or `null`: the newest release this player would
  be offered (a beta only with betas on) when it is newer than the one an install or an update takes and does not
  load here; `code` the loader's reason (`api`, `longshot`, `game-build`, `feature`), `why` the sentence to show
  (`1.3.0 needs Longshot >= 4.2.0; this is 4.1.0`). `beta`: the player asked for the mod's betas (`beta <id> on`).
- `search`: `{"mods": [{"id", "name", "summary", "description", "source_code", "tags", "categories", "icon", "source", "from_repo", "latest": {"version",
  "api", "sha256", "size", "prerelease"}, "held", "beta", "installed", "clash", "risk", "unsafe", "replaces_game_files", "fits", "licence"}], "total", "page", "revision"}`, the
  tier, fit and licence those of `latest`, the release an install takes (the newest that loads here; `null` when
  none does), else of `held`. `icon` is the index's picture, else, for an installed mod, its own
  (below). `revision` names what the page was read from: the sources and their listings, the player's beta
  preferences, and the Longshot, nightly, API and game build it is judged for. It changes when one of those does, so a
  caller reading page by page can tell that two pages are of different lists.
- **A mod's own listing** ([`icon`, `images`, `longDescription`](manifest.md#the-mods-listing)) is given as absolute
  paths of files on the PC, so a launcher shows it offline: `"icon"` (a path or `null`), `"images"` (a list of paths,
  the first the cover; `[]` for none) and `"long_description"` (the Markdown file's path or `null`). A file the mod
  lacks, or one that fails `mod check`'s test of it (a picture that is not a PNG or JPEG of the allowed size, Markdown
  over 64 KiB or not UTF-8, a file reached through a link), is left out. For a mod in the builder's store a path is its
  file's blob (`<cache>/mods/blobs/<2 hex>/<sha256>`, no extension: read pictures by their first bytes); for a mod of
  the profile's own folder it is the file there; a package (`.lsmod`) put in the profile's `mods/` by hand gives none
  (install it, or unpack it into a folder). Read them, never write them.
- `details`: the mod's `id`, `name`, `summary`, `description`, `source_code`, `manifest`, `readme`, `icon`, `screenshots`, `source`, `from_repo`,
  `licences`, `vendored`, `clash`, `categories`, `game_api`, `images`, `long_description` (the stored version's own
  listing, above; `icon` is the index's picture, else the mod's own), `latest` (`{"version", "sha256", "size",
  "prerelease"}`: the release an install takes), `held`, `beta`, that release's `risk`, `unsafe`,
  `replaces_game_files`, `fits`; and `versions`: `[{"version", "api", "api_minor", "sha256", "size", "permissions",
  "git", "files", "prerelease", "dependencies", "requires", "min_nightly", "game_builds", "loads", "why", "licence", "withdrawn",
  "risk", "unsafe", "replaces_game_files", "fits"}]` (`loads`: it passes the loader's check here; `why` the sentence
  when it does not). A withdrawn release is never the newest, an update or a dependency.
- `beta`: `{"id", "beta", "changed"}`.
- `tags`: `{"tags": [{"name", "mods"}], "categories": [{"name", "mods"}]}`, by name, lower case.
- `install --plan`: `{"plan": [{"id", "version", "sha256", "source", "needed_by"}], "missing": [{"id", "needs", "range",
  "why"}]}`, what is needed first; `needed_by` is `null` for the mod asked for. `install`: `{"id", "version", "sha256",
  "code", "dependencies": [plan entries]}`; a missing dependency stops it before anything is fetched (`not_found`),
  one the profile has at an incompatible version too. Its `why` names the matching `mod update <id> --version
  <version>` or `mod pin <id> <version>` command, or says that its source has no matching release.
- `installed`: [what the game will do](#what-the-game-will-do), below. `pin`: `{"id", "pinned", "moved"}` (`moved`: the update
  it made, or `null`); `unpin`: `{"id", "was_pinned"}`.
- `enable`, `disable`: `{"id", "on", "changed", "code", "restart"}`. Refused, with these codes (`set_mods` too):
  `system_required` (a required system mod switched off), `system_not_loaded` (a system mod this build lacks),
  `not_found`, `needs_trust` (switched on while its code or unsafe permissions wait for the player's acceptance).
- `order`: `{"id", "from", "to", "order"}`, places from 1, `order` the ids as they now are; `system_mod` for a
  system mod.
- `allow <id> --yes --sha256 HASH [--permissions a,b]` (a launcher that showed its own prompt): `{"accepted": true}`,
  written as the window's Accept writes it; `content_changed` when the files are not `HASH` now.
- `add --plan`: `{"id", "version", "sha256", "replaces", "same_content", "code", "permissions"}`. `add`: `{"id",
  "version", "sha256", "replaced", "grants_dropped", "code", "restart"}`.
- `import`: `[{"id", "sha256", "left_out", "code", "restart", "replaced", "grants_dropped"}]`; `replaced`: it took
  the place of the profile's mod of that id.
- `remove`: `{"id", "profiles", "deleted"}`; for a folder no entry names, `{"id": null, "path", "profiles": [],
  "deleted"}`.
- `emulators`: `{"emulators": [{"name", "data_folder", "mod_folders", "problem"}], "mods": [{"emulator", "name",
  "folder", "source", "enabled", "code", "romfs_files", "romfs_bytes", "romfs_ext", "patches", "modules", "cheats", "already"}],
  "looked"}`; `enabled` is the emulator's own switch, `already` the profile's `mods/` folder with the same files, or
  `null`.
- `source refresh`: the `source list` array.

A repo's `longshot-repo.json` may give a release `dependencies` (as `mod.toml` writes them), `licence`, `withdrawn`,
`prerelease`, `api_minor`, `requires`, `game_builds` and `replaces_game_files`, and a mod `categories`.

### What the game will do

`installed`, `resolve`, `build-state`, `settings` and `languages` say what the profile's next start makes of its mods, read by the
game's own loader (its manifest reader, resolver, trust and the build's lists) without the game, and they write nothing
but what `settings --set` and `--reset` change. A launcher shows them and keeps no copy of the game's rules.

| Command | What it does |
|---|---|
| `installed` | Every mod the next start sees: the profile's (its `mods/` and the store's), Longshot's built-in ones, then the profile's entries whose files are not there |
| `resolve [--on ID]... [--off ID]...` | The load order at the next start, why each mod that is on does not load, and where each one's dependencies stand; with `--on` and `--off`, as if those mods were switched so (a preview: nothing is written) |
| `build-state` | The code and ExeFS patches the last build put into the game, against what the mods have now |
| `settings <id> [--set KEY=VALUE]... [--reset [KEY]...] [--user DIR]` | A mod's declared settings with their values; `--set` and `--reset` (every key, a save's and a run's left to the game, or those named) change them as the Mods tab does |
| `languages` | The Game language row's choices at the next start: `{format, game, chosen, languages, left_out}`, `languages` the game's 16 then each [game language](i18n.md#game-languages) a mod that is on adds, each `{id, name, base, mod}` (`mod` null for the game's; `id` is what the settings' `game_language` holds), `chosen` that line as written (null for none), `left_out` each mod's language the game leaves out with why. A launcher's own Game language lists these rather than a list of its own |

They read the game folder the profile's next play uses: `builds/<stamp>` of the version folder for the profile's code
mods, else `builds/default` (`game.built` is `false` when the code mods have no build yet: everything with code waits
for one). What the game knows only while it runs is not decided: the API features its build has (`requires`), its game
build (`game.builds`), and its release when neither the game folder nor the version folder has a
`longshot_version.txt`.

Each result is a document with `"format": 1`; within a format, keys are only ever added. `game` is `{"profile",
"version_dir", "folder", "stamp", "built"}`, or `null` while the profile is not set up: its `profile.json` names no game
files yet (no `"game"`). The commands answer all the same, for what they can without the game: `installed` lists the
profile's mods and Longshot's built-in ones, `resolve` the load order of those (the script built-in mods are read from
the program, as the game reads them: no folder of the game holds them). While no game folder is built for the
profile's next start, each built-in mod is `installed`'s state `not-built` ("not built yet": it comes with the game's
build at the next Play), with no `load_order`; a built-in script mod the next start would not read (one that loads
only with a mod of the player's, when the profile has none) is then listed from the build's own table, its `version`
and `manifest` `null`. Only `build-state` needs the game: on a profile not set up it fails with the code `no_game`
(exit status 1).

- `installed`: `{"format", "game", "list", "skipped", "mods": [...]}` (the mod operations' `installed` too: the
  game's Mods tab, `serve` and the command line read the same document), `mods` in the list's order (the system mods
  first). `list` is the list file's own state, `{"state", "path", "old_lists"}`: `state` `profile` (the profile's
  `profile.json`, the one list the game reads), `none` (no profile, or no `profile.json` yet) or `not-a-list` (one the
  game cannot read as a list: no switch of it is read); `old_lists` the lists from before profiles the game folder still holds
  (`mods.json`, `longshot_mods.txt`), which neither the game nor the build reads. `skipped`: the entries of `mods/` left
  out by name (a `-` or `_` first), `[{"path", "why"}]`. Each mod: `{"id", "name", "version", "kind", "system",
  "native", "required", "on", "live", "folder", "state", "why", "load_order", "manifest", "manifest_problem",
  "code_hash", "trust", "warning", "build", "content", "in_profile", "sha256", "source", "pinned", "update" (`{"version", "sha256", "size", "prerelease"}` or `null`), "held", "beta", "path",
  "icon", "images", "long_description"}` (the last three its own listing as files, above).
  - `system`: one of Longshot's built-in mods. `required`: a built-in mod the player cannot switch off (a launcher
    shows its switch on and locked; switching it off answers `system_required`). Every other built-in mod switches as
    the player's own do, its switch kept in `profile.json`, and `on` is that switch.
  - `in_profile`: `profile.json` has an entry for it. `content`: what it brings, `{"romfs_files", "romfs_more",
    "cheats", "exefs_patches", "modules"}` (`romfs_more`: past 100000 files, not all counted; `cheats` the headers of
    its `cheats/` files, a mod of the emulators' layout).
  - `kind`: `system`, `dev`, `files` (the emulators' layout), `source` (from the store) or `manual` (the profile's
    `mods/`). `state`: `off`, `broken`, `not-loaded`, `held`, `loads` (its files alone), `starts` (its script), or
    `missing` (an entry whose files are not there) or `not-built` (a built-in mod, while the game is not built). `why`: the Mods tab's reason. `load_order`: its place among the
    mods that load (from 0), else `null`.
  - `manifest`: the game's reading of its `mod.toml`, every default filled in: `{"id", "name", "version", "author",
    "description", "sourceCode", "icon", "images", "longDescription" (as the manifest gives them: paths in the mod),
    "licence", "runtime", "entry", "content", "api", "builds", "permissions": {"required", "optional"}, "net", "ipc",
    "exports", "dependencies": [{"kind", "id", "range"}], "minNightly", "requires", "claims", "reads", "replaces", "multiplayer",
    "saves", "saveFlags": [{"id", "kind", "default", "min", "max"}], "defaultLanguage", "sites", "settings", "switch"}`.
    `reads`: the other mods' settings it reads, `"<mod>:<id>"` (with the permission `settings.read`). A dependency's `kind` is `required`, `optional`, `hidden`, `incompatible` or `unordered`, its `range` `>= 1.2.0` or
    `*`. `switch` is how the player switches it: `{"system", "enabled", "required"}`, `enabled`
    `always` or `with-mods` (a system mod) or `player`. `settings` are as `settings` gives them, without values. It is
    `null` when its `mod.toml` is refused, and `manifest_problem` is then `{"field", "text"}`, `field` the top-level key
    at fault (`""` the file itself).
  - `code_hash`: the hash of its own code (its `sites.toml`, and with `exefs` its ExeFS patches), `null` without.
    `trust`: `{"accepted", "asks", "observe_only", "unsafe": {"required", "granted", "missing"}}`: `accepted` its code
    is what the player accepted (or it has none, or needs no acceptance); `asks` the game holds it until the player
    accepts `warning`, the text the Mods tab shows (`null` when it asks nothing); `observe_only` its code is its
    `sites.toml` alone under `hooks.observe` alone, taken with no acceptance and no warning
    ([observe-only](unsafe.md)). A system mod is accepted and granted what it lists.
  - `build`: as `build-state` gives it.
  - `sha256`, `source`, `pinned`, `update`, `held`, `beta`, `path`: the profile's entry, as the mod operations'
    `installed` has them (`null` for a mod the profile has no entry of). `pinned` is the version it is pinned at, and
    a pinned mod's `update` is `null`. `update` is the newest release that loads here and is newer than the one
    installed; `held` a newer one that does not load, and why ([held back](#the-results-a-launcher-reads)).
- `resolve`: `{"format", "game", "switched", "order", "off", "needs"}`. `switched`: `--on` and `--off` as
  `[{"id", "on"}]` (`[]` without them); a mod the profile has no entry of is read as if it had `{"id", "on"}`. `order`: the ids that load, in load order. `off`: each mod
  that is on and does not load, `{"id", "reason", "other", "text"}`: the resolver's reason (`not-installed`,
  `version-not-installed`, `api`, `longshot`, `dependency-missing`, `dependency-disabled`, `dependency-failed`,
  `dependency-version`, `incompatible`, `claim`, `cycle`) or the loader's own (`broken`: its `mod.toml` is refused or
  two copies claim its id; `held`: its code waits for its warning or a build, or the build left it out); `other` the mod, feature or claim it
  names; `text` the Mods tab's words. `needs`: by id, for each mod that is on, its dependencies on other mods,
  `[{"dep": {"kind", "id", "range"}, "state", "have"}]`, `state` `loads`, `wrong-version`, `missing`, `off` or
  `wont-load` (on, and does not load itself), `have` the version that loads, else the newest there.
- `build-state`: `{"format", "game", "rebuild", "mods"}`. `rebuild`: the mods that are on whose code waits for a build
  (the Mods tab's Restart to apply). `mods`: each mod with code, ExeFS patches or code modules, `{"id", "on", "code",
  "held", "needs_build", "exefs", "modules"}`: `code` `none`, `system`, `asks`, `waits` (accepted, not in the build as
  it is now), `left` (the build left it out: `held` says why) or `built`; `exefs` `{"files", "built", "waiting",
  "other", "bad", "note"}` or `null`; `modules` `[{"file", "state", "note"}]`, `state` `built`, `waits` or `left`;
  `needs_build` a build would change what it has in the game.
- `settings`: `{"format", "id", "version", "settings", "changed"}`, `changed` the keys `--set` and `--reset` gave. Each
  setting: `{"id", "type", "label", "help", "default", "store", "scope", "restart", "place", "presetExempt",
  "shownIf", "lockedBy", "presetValues", "hints", "defaultText", "secret", "group", "developer", "experimental", "heading", "readOnly", "value", "text", "is_default",
  "editable"}` and its type's own (`options`;
  `min`, `max`, `step`, `unit`, `displayScale`; `maxLength`). A slider's or a number's `min`, `max`, `step`, `default` and
  `value` are unscaled; its `text` is the value times its `displayScale` (`null`: none), with its `unit`, as the menu's row shows it, except at its default when the setting has a `defaultText`, which the row shows instead. `store` is `options` (a line of the player's settings file: the profile's
  `settings/settings.toml`, under the mod's id), `run`, or its scope's (`global`, `profile`, `save`: the mod's settings store in the game's user
  folder); `place` is `{"tab", "section", "after", "before", "order"}` or `null`; `presetValues` is `{"setting", "values"}` (`values` each
  option's label it names and the value under it; [Set by a preset](settings.md#set-by-a-preset)) or `null`, and
  `presetChanged` is `true` on a preset's row whose option chosen fills in a row that now differs from it; `group`
  is the tab the row goes in on
  a launcher's page and `heading` its heading there, or `null`, and `developer`, `experimental` and `readOnly` are `true`
  or `false` (a `readOnly` row is not `editable`, and its `--set` is refused) ([A launcher's
  layout](settings.md#a-launchers-layout)). A choice setting's `value` is
  the index of its option (0 for the first), and `text` is that option's label, read-only; every other setting's `text`
  is its value as the menu shows it (a slider's or a number's at its default aside, as above). A `--set` value is JSON (`true`, `3`, `"#ff0000"`, `{"key": "F1", "pad": null}`),
  else text; a choice takes the same form as its `value`, the option's index (`--set mode=1`), never its label (a preset's `--set` fills its rows in, as the game's does: [Set by a preset](settings.md#set-by-a-preset)). Refused: `bad_args` (not one of its values), `not_found`,
  `refused` (a setting of scope `save` follows the save slot; one of `store` `run` lives for a run alone; a `readOnly`
  one is the mod's to write), and
  `game_running` while the game plays the profile: the game's own Mods tab and Insert menu edit its settings live,
  holding them in memory and writing them over a change made beside it, so a running game's settings are changed
  there. `--user DIR`: the game's user folder (default the one the game chooses: `%APPDATA%\Longshot`,
  `$XDG_DATA_HOME/longshot` or `~/.local/share/longshot`).

## serve

```text
Longshot.exe mod serve
```

The mod operations as JSON lines on stdin and stdout, for a launcher that keeps one builder open: `{"id": N, "op":
"...", "args": {...}}` in, `{"id": N, "ok": true, "result": ...}` or `{"id": N, "ok": false, "code", "text"}` out, and
the events (`progress`, `done`, `profile_changed`) as they come. The protocol is [the mod
operations](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/mod-ops.md).

## where and doctor

```text
Longshot.exe mod where [--socket ADDR]
Longshot.exe mod doctor [--socket ADDR]
```

`where` says where the builder keeps what a mod author looks for: the profile and its `mods/`, the game input, the
built game, its program and its log (`logs/longshot_log.txt`), the cache and the store, the control bridge's address,
and whether a game answers there. Result: `{"profile", "profile_mods", "game_input", "game", "exe", "log", "cache",
"store", "bridge", "running"}` (`running`: the bridge's `status`, or `null`).

`doctor` says the same as checks, each with what to do: the built game and a profile are needed (exit 1 when one is
missing); a running game is a note. Its result adds `"checks": [{"what", "ok", "fix"}]`.

## The running game

<!-- the running game's commands -->
```text
Longshot.exe mod status
Longshot.exe mod log [id] [--lines N] [--follow]
Longshot.exe mod reload [id]
Longshot.exe mod restart [id] [--timeout S]
Longshot.exe mod relaunch [--timeout S]
Longshot.exe mod eval <code> | -f FILE [--id ID] [--timeout S]
Longshot.exe mod shot [PATH] [--after FRAME] [--timeout S]
Longshot.exe mod press <BUTTONS> [--frames N] [--at N] [--exclusive | --no-exclusive] [--no-wait] [--timeout S]
Longshot.exe mod stick <L|R> <X> <Y> [the same options]
Longshot.exe mod sequence <SCRIPT|FILE> [--units frames|hos] [the same options]
Longshot.exe mod release [--all]
Longshot.exe mod wait <EVENT> [--frames N] [--frame N] [--state S] [--map NAME] [--timeout S]
Longshot.exe mod teleport [INDEX|MAP] [--arrive S] [--no-wait] [--timeout S]
Longshot.exe mod age [child|adult] [--arrive S] [--no-wait] [--timeout S]
Longshot.exe mod option get [NAME] | option set NAME VALUE
Longshot.exe mod saves
Longshot.exe mod slots [--thumbs DIR]
Longshot.exe mod watch [--events LIST] [--every N] [--log TEXT] [--flags LIST] [--changes] [--count N]
Longshot.exe mod mem read ADDR SIZE [--format hex|base64|u8|u16|u32|u64|f32] | mem write ADDR HEX
Longshot.exe mod quit
Longshot.exe mod raw <JSON> [--timeout S]
```

These talk to the game [`run`](#run) started, over its control bridge (a local socket the builder listens on for the
game; [the protocol](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/dev/reference/control-bridge.md)).
They are the bridge's one command line: the developers' `scripts/longshot_ctl.py` hands its commands to these (the
builder of its run, else on Linux the one listening at the socket, else `LONGSHOT_BUILD`'s, else `longshot-builder` on
`PATH`). Each takes
`--socket ADDR` for another game's bridge (default `HOS_CONTROL`, else `run`'s own). A mod's `id` is the one given, else
the `mod.toml` of `--mod DIR`, else of the folder you are in. With nothing answering they fail with `no_game`; a refusal
of the game keeps its code (`refused`, `busy`, `timeout`...) as `--output json`'s `error.code`. `mod help` lists them.

| Command | What it does |
|---|---|
| `status` | The game (frame, frame rate, state, window, map, version, its snapshot) and each mod's state, faults and last fault, and a question of a mod's that waits for the player |
| `log` | A mod's last lines (50, `--lines`); `--follow` prints the new ones as they come until the game closes |
| `reload` | A folder mod loaded again, at the game's next frame (the game does it by itself when a file changes); it keeps its `dev.keep` values |
| `restart` | A folder mod started again from its entry, in a new runtime (its `dev.keep` values gone) |
| `relaunch` | The game itself started again by its builder (it reads `mod.toml` again); waits until the game started again answers (`--timeout`, 120 s) |
| `eval` | Code run in the mod's own runtime, with its grants and budgets, as a module whose imports are the mod's; its default export printed as JSON, then its log lines and its error. Only with `run --eval`, for a folder mod that is no system mod and is granted nothing of the unsafe tier |
| `shot` | A PNG of the next present (or the first after `--after`): at `PATH`, else in `shots/` beside the socket. The game writes it in its own `temp/` under a name of the command's, which moves it |
| `press`, `stick`, `sequence` | Buttons (`"A"`, `"A+B"`, `"ZL+LUP"`) or a stick (x and y from -1 to 1) held for N frames (8), from `--at` frames on; or steps: `HOS_INPUT_SCRIPT`'s text (`0:A/8,60:A/8`, in seconds and milliseconds with `--units hos`), or a file of it or of JSON steps (`[{"buttons": "A", "at": 0, "frames": 8}]`). `--exclusive` leaves the player's own devices out meanwhile; `--no-wait` answers once queued |
| `release` | This client's queued inputs let go; `--all`, everyone's |
| `wait` | Until an event: `in_play`, `present` (`--frames`), `frame` (`--frame`), `state` (`--state boot\|intro\|menu\|loading\|play`), `loading_start`, `loading_end`, `change`, `map` (`--map`); `--timeout` 60 s |
| `teleport`, `age` | The debug teleport to a destination's index or map (none: the destinations), the Debug tab's Switch age (none: the other age); `--arrive S` then waits for the map (`age`: the reload's end) |
| `option` | The Insert menu's settings: all, one, or one set (`VALUE` a number, `on` or `off`) |
| `saves`, `slots` | The save folder the game uses; its slots (`*` the newest, Continue's), `--thumbs` writing their pictures as `slot_NN.jpg` |
| `watch` | Events as they come (`present`, `state`, `log` with `--log TEXT`, `map`, `game` with `--flags` and `--changes`), every `--every` presents, `--count` of them; with `--output json` one JSON line each |
| `mem` | Guest memory read or written (the game started with `HOS_CONTROL_MEM=ro` or `rw`) |
| `quit` | The game closed |
| `raw` | One request of the bridge's protocol (`'{"cmd": "status"}'`), its reply printed |

Result: the bridge's reply (`status`: its reply with `mods`, the mods' reply, beside its own fields; `shot`: `path` is
where the picture is, `game_path` where the game wrote it; `slots`: the slots).

## allow

```text
Longshot.exe mod allow [id] [--grant PERMISSION]...
```

A mod of the profile trusted as the game's Mods tab asks it: the builder's own window shows the mod (its version,
source, content and code hashes, code files and permissions), and **only the player's Accept** writes anything. Its
code is accepted and the unsafe tier its `mod.toml` requires granted; each `--grant` is one more permission it
declares, granted on Accept too. A coding agent cannot answer the window. Exit 1 when the player declines. Result:
`{"accepted"}`.

## What the builder's tools do not do yet

The game binary's old `longshot mod` (and Node's `longshot-mod` before it) had commands the builder has not taken over:
`lint` (part of `check`). `longshot mod ...` on the game's exe now says to use `Longshot.exe mod`.
