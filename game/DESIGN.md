# The game side in Rust: the design

This is the contract the Rust code under `game/` follows. It is short on purpose: what each part owns, the rules
between parts. Read it before you change a crate's public items, and change it in
the same commit when you do.

The game side is everything that is about the game rather than about the Switch: the hook sites and their
callbacks, the player features, the game's settings, mods and the whole mod API. The host (`host/`) and the renderer
(`gpu/`) are generic Switch emulation. The two sides talk through two C headers and nothing else:

- `host/game_host.h`: what the host gives the game (guest memory, calling guest code, logging, options, input, the
  frame clock, the RomFS, the network engine, the audio bus);
- `game/game.h`: what the game gives the host and the renderer (start-up, frame and input hooks, the control bridge's
  game commands, the sites' slots, the menu rows, the post-process passes).

The crate `host-sys` binds `game_host.h` by its own names: every host call goes through that one place, and every
declaration in it is a function or a global the host defines. Each side's declarations are generated from the other's
(`ffi-gen`: `game.h` from `longshot-game`'s exports with cbindgen, host-sys's `ffi.rs` from `game_host.h`), checked in
and compared in CI ([the C–Rust line](../docs/dev/reference/ffi.md)).

## Core and system mods

One test decides where a feature lives: **if turning it off leaves the game as Nintendo shipped it, it is a system mod;
if the game needs it to run correctly on a PC, it is core.**

| | What | Where |
|---|---|---|
| Core, always on | the heap retry, the job barriers, the high-fps correctness fixes, the damaged files, the texture compaction, the OCB preload hold, the state tap, boot and save plumbing, the site runtime, the mod runtime | `game/crates/*` |
| System mods, shipped, can be turned off, never deleted | text speed and size, Field of view, Damage taken, sprint and walk, widescreen UI, Skip title and autoload, cheats, heart containers, scene, shadows, grass and simulated turf, Voice language, save slots, OCB hold's switch, area names, Discord, the mod inspector, the CRT and colour-vision shaders, the game's settings menu | `game/mods/<name>/` |

A system mod is either native (a Rust crate implementing `api::Mod`) or a script (TypeScript, as `discord`,
`mod-inspector`, `menu` and `mods-tab` are today). Both kinds use the mod API and only the mod API. (The one
exception to the folder-per-built-in-mod rule below: the Insert menu's fallback, `longshot-game/src/menu_fallback.rs`,
is no mod at all but engine code, with a UI tree of the engine's own, `engine:menu-fallback`, shown only while
`system/menu` or `system/mods-tab` fails to load or start; a player never sees it listed and cannot switch or remove
it.) Each is one self-contained folder, laid out
as a player's mod: its `mod.toml` in the player's format (a native one is the folder with a `Cargo.toml`; its
`mod.toml` names no code, and is checked by `api::manifest::native` when the game is built), and the hook sites it
alone handles in its own `sites.toml`: each site's row and where it is in each supported game build (`builds.<id>`), in
the one format of every owner's sites (the core's `game/sites/sites.toml`, a player's mod's), read by one reader
(`game/crates/site-table`) for the lifter and for `game-sites`' `build.rs`. Each site has one owner, and a mod uses only
the core's sites and its own. A build with no place for one of a mod's required sites leaves that mod out, and the
loader holds it back with why (`game_sites::placed_in_build`); it never fails the build. Their callbacks are in its
`src/hooks.rs` ([system mods](../docs/modding/system-mods.md#built-in-rust-mods)); Text speed and size
(`game/mods/text`, TypeScript) holds all of its own (its site, and its `rules.toml` over it) and is named nowhere
else. `game-core` keeps the guest
helpers more than one user shares and the core's sites.

## The crates

One Cargo workspace at the repository's root. One staticlib, `longshot-rs`; everything else is an `rlib`. The game and the builder are built in separate cargo invocations, never together (`cargo build -p longshot-rs`
alone): the builder's `mod test` links `modtool`, which turns on host-sys's stand-in host (`fake`), and Cargo would turn
it on for the game too. `host_sys::FAKE` says which a build has, and `game_init` refuses to start a game built with it. (The hook-site
runtime is `game-sites`, since the builder has a crate `sites` already: the tables' reader.)

| Crate | Path | Owns | `unsafe` |
|---|---|---|---|
| `guest` | `game/crates/guest` | `GuestCtx` (a guest thread's registers, borrowed for one call), `GuestPtr<T>` (a checked guest address of a `Pod` type), `GuestAddr`, vector registers. The only crate that touches guest memory. | yes, each block with `// SAFETY:` |
| `host-sys` | `game/crates/host-sys` | The FFI to `host/game_host.h`: raw `extern "C"` declarations by the header's names, the `Ctx` layout, and thin safe wrappers (log, options, clocks, input, keys and input movies, the menus' mouse, RomFS and `.zs` reads, named locations, the host's features and C site callbacks on game sites, guest ranges, words and marks, a read that cannot fault, system-region allocations, word waits and virtual cores, folders and switches, the trust file's change through the builder, the mods' network engine, the run's switches set and its quit), each with a `fake` branch for tests. The mods' controller (its watch, presses, rumble and pointer capture: `hos_pad_*`, `hos_pointer_*`, `hos_rumble_mod`). The walks hot reload makes of the mods' folders, and the builder's notices' type (`host_sys::watch`, over `host/mod_watch.h`). | yes, FFI only |
| `binds` | `game/crates/binds` | The controls' bindings: which gamepad inputs and keys press each control, what a rebind takes from the others, Sprint's layout and the Layout presets. Pure: `longshot-game` keeps the table beside the settings and the host copies it. | no |
| `game-core` | `game/crates/game-core` | The game itself, typed: named addresses and field offsets, `#[repr(C)]` mirrors of the game's structs, `game_call` bindings, and the game services the API reads through (flags, actors, items, camera, pad, player, state, texts, pause, spawn, attach, rays, rewards, watch). Also the core fixes. No raw offset outside `game_core::layout`. | no |
| `game-sites` | `game/crates/game-sites` | The hook-site runtime: each site's flag and slot (exported to the lifted code), handler chains, data-rule values and tables, outcome sites, retiring and reclaiming, the frame phases and the `MainThread` token. | yes: exports read by the lifted code |
| `api` | `game/crates/api` | The mod API: the `Mod` trait, the value model, the bindings generated from the schema, every service, permissions, the undo journal, storage, settings, events, claims, the mod registry and loader, hot reload's watch. Without its `runtime` feature (default on), the manifest's reader alone, for `longshot-game`'s build. | no |
| `content` | `game/crates/content` | What mods add to the game's files: the RomFS layers over the host's index and the resource size table fitted to them, the text layer (MSBT and the named tags), content packs, archives, patches, behaviour-tree edits, the BNTX textures and their BC7 blocks (bc7enc's port). Without its `runtime` feature (default on), the formats alone, no `host-sys`, for `longshot-game`'s build script. | no |
| `script` | `game/crates/script` | Script mods: the `Engine` trait, QuickJS-ng behind our own small FFI (`third_party/quickjs-ng`, compiled by the crate's `build.rs`), budgets and faults, the TypeScript compiler (oxc), source maps, workers. | yes: the QuickJS FFI |
| `schema` | `game/crates/schema` | The API's schema (`game/modapi/schema/*.toml`) read and checked, and every output made from it: the Rust bindings (used by `api`'s `build.rs`), `longshot.d.ts`, `reference.md`, `permissions.md`, `schema.json`, the guide's generated blocks. | no |
| `ts-transform` | `game/crates/ts-transform` | The game's TypeScript compile (oxc): `script::ts`'s, re-exported, and the `api` build script's, which compiles the script system mods' TypeScript ahead into the program (`api::system::precompiled`). | no |
| `mods-stamp` | `game/crates/mods-stamp` | The mods a build took (the build record's `"mods"`): the canonical list, its hashes and what changed since; SHA-256 and hex (`api::system` re-exports them). Shared with the builder (`game_files::code_mods`), so both sides make the stamp by one code. | no |
| `profile-mods` | `game/crates/profile-mods` | The Mod API's part of a launcher profile (docs/dev/reference/profiles.md's Mods), over the builder's `launcher-profile` (`profile.json` v1 kept whole, the folder's layout): `"mods"` read and written in place, the profile's trust file and `mods/`, the mods' switches `LONGSHOT_PROFILE` stands for, and its mods' stamp (over `mods-stamp`). For the game (`api`'s list, `longshot-game`'s start) and the builder (`play::mods_stamp`). | no |
| `mod-format` | `game/crates/mod-format` | `mod format`: a mod's JavaScript and TypeScript formatted with oxc's formatter, for the builder's `modtool`. | no |
| `schema-gen` | `game/tools/schema-gen` | The dev tool that writes the schema's outputs into the repository (`--check` compares). Replaces `modapi/generate.py`. | no |
| `ffi-gen` | `game/tools/ffi-gen` | The dev tool that writes the C–Rust declarations into the repository: `game/game.h` from `longshot-game`'s exports (cbindgen) and host-sys's `ffi.rs` from `host/game_host.h` (`--check` compares). | no |
| `longshot-game` | `game/crates/longshot-game` | `game/game.h`'s functions, `extern "C"`: start-up (the loader's scan), the frame, input hooks, the control bridge, the input movie's hooks, menu rows, the Mods tab's rows and edits, the options file's game lines, post-process passes, the world layer, the mods' UI (UI: `game_ui_present`), the mods' audio mix and its Ogg Vorbis decoder, the client of the builder's channel and connections (`builder_link`: the mod ops, the pads, the files). Wires the crates together (the services' host parts, the loader's packages, `content.read`'s reader, the effects' SPIR-V check) and registers the native system mods (its `build.rs` makes their registry from `game/mods/*`). | yes: exports |
| `game-ui` | `game/crates/ui` | UI, the mods' UI (`longshot/ui`; "The mods' UI in Rust" below): the channel's ops checked, its trees, styles resolved into taffy's and parley's, taffy layout, parley text, the glyph atlas (skrifa's outlines rasterised by zeno), the behaviour widgets and the focus model, the draw list (the renderer's contract) and the UI thread; its reference renderer for the tests. | no |
| `longshot-rs` | `longshot-rs/` | The one staticlib linked into the game binary. Depends on `longshot-game`; later on the host's and renderer's crates. | no |
| system mods | `game/mods/<name>` | One crate (or TypeScript folder) a mod. | no |

Dependencies point one way:

```
host-sys  <-  guest  <-  game-sites  <-  game-core
host-sys  <-  content
game-core, game-sites, content  <-  api  <-  script
api (and guest, for a site handler's registers)  <-  game/mods/*
everything  <-  longshot-game  <-  longshot-rs
schema: a build dependency of api, the library of schema-gen
ts-transform  <-  script, and api's build script
mods-stamp  <-  api, and the builder's game-files
mods-stamp, launcher-profile  <-  profile-mods  <-  api, longshot-game, and the builder's build-driver
launcher-profile  <-  api (the profile's edit lock, for the game's changes of its trust file)
```

The loader in `api` starts script mods through a trait of its own (`api::script::ScriptHost`), which `script`
implements, so `api` does not depend on the interpreter. A system mod depends on `api` (and `guest`) alone; never on
`game-core`, `game-sites`, `content` or `host-sys`.

**Libraries.** serde, serde_json, thiserror and toml, as the builder. Also:

- `oxc_*` =0.157.0 (`ts-transform`, for `script` and `api`'s build): the TypeScript compiler.
- `cc` (`script`'s and `cloth`'s build dependency): compiles the vendored QuickJS-ng C, and the cloth kernels' C++
  (`game/crates/cloth/kernels`), for each target with the right compiler and flags (`x86_64-pc-windows-gnullvm`
  included), which a hand-written `build.rs` would get wrong.

- `oxc_formatter` and `oxc_formatter_core` (`mod-format`): oxc's formatter, oxfmt's engine, so the builder's `mod format`
  needs no Node. oxc does not publish it, so the two crates are copied from oxc's repository at the commit of
  `crates_v0.157.0`, the compiler's release (`third_party/oxc-formatter`, its `PROVENANCE.md`); the oxc crates they share
  with the compiler are crates.io's: one copy of each.
- `miniz_oxide` (`content`): inflate for mods' zip packages and PNGs, pure Rust.
- `lewton` (`longshot-game`): the mods' Ogg Vorbis sounds, decoded whole and streamed a packet at a time, in place of
  a C decoder: pure, safe Rust, no C to vendor.

- `taffy` =0.16.0, `parley` =0.13.0 (its `complex-scripts` a `game-ui` feature), `skrifa` =0.49.0 (parley's own),
  `zeno` =0.3.3, `lyon_tessellation` =1.0.20 (`game-ui`): UI's layout, text, glyph outlines and rasteriser and Canvas
  tessellator (MIT or Apache-2.0, their data crates Unicode-3.0); `png` for the reference renderer's pictures only (`game-ui`'s `reference` feature, not the game's).

Nothing else. The other oxc crates come from crates.io, pinned by checksum in `Cargo.lock` as the builder's are, not from
`third_party/oxc/vendor`: players no longer compile Rust (they link the `liblongshot_rs.a` their builder carries), so the offline
vendor folder has no reader left.

**Settings.** The builder's edition (2024), `rust-version`, `rustfmt.toml` (`max_width = 120`) and lints, with clippy's
pedantic group on in the game's crates (`missing_errors_doc` and `module_name_repetitions` allowed). `unsafe_code` is
`deny` for the workspace; the five crates in the table that need it allow it at their root, and every `unsafe` block
has a `// SAFETY:` line. The profile that links into the game has `panic = "abort"`; nothing unwinds across
`extern "C"`.

## Threads

| Thread | What runs there | What it may touch |
|---|---|---|
| the game's main thread, at the acquire phase | the mod runtime: every script callback, every native mod's `frame`, the services' frame steps, settings and permission changes, the journal | everything, through `&MainThread` |
| the game's main thread, at a serial hook site outside the phase | a mod's own serial site's listeners, in place ("Serial in-place listeners" below) | everything, through the `&MainThread` `phase::in_place` lends |
| any game thread, at a hook site | site handlers | its own `GuestCtx`, atomics, a handler's own `Sync` state, published tables |
| host threads (the decoders, workers, the folder watch, the TypeScript compile at start-up) | what a service hands them | channels and `Arc`s only |
| the renderer's threads (the menu) | reading published snapshots, setting a setting | `api::settings::Published`, atomics |

`game_sites::MainThread` is a zero-sized token that is neither `Send` nor `Sync`. Only the frame phase creates one, on the
main thread, for the length of the phase (and `phase::in_place`, for a serial site's visit on that same thread);
tests make one with `MainThread::for_tests()` (feature `test-support`).
Every service method that needs the main thread takes `&MainThread` (or a `ModCx`, which holds it), so calling one from
a site handler or a host thread does not compile. State that the main thread owns lives in a `MainCell<T>`, which is
`Sync` but lends its value only to a holder of the token.

A site handler gets a `&mut GuestCtx` and nothing else. What it reads is either its own atomics or a table published
whole (an `Arc` swapped in, the old one retired). Rules a script sets reach the game this way: never a script call on a
game thread, but a mod's own serial site reached on the main thread.

## Site chains

The site tables are the one list of every site the host knows (`game/sites/sites.toml`, then each built-in mod's
`game/mods/<name>/sites.toml`): every row that is not a data rule is a site with a flag and a slot, an engine
feature's when its row names its callback (`engine`), an outcome site when its keys say it changes the outcome on a
worker thread; the core's `[[value]]`s and `[[table]]`s are what the data rules read. `game-sites`' `build.rs` reads
them with site-table, the lifter's reader, and generates, besides each supported build's placed sites (`PLACED`), for each site, the two symbols the
lifted code names (`hos_site_on_<ident>`, a byte, and `hos_site_fn_<ident>`, the slot), its dispatcher, and its entry in
the table. The lift and its key do not change.

- **A site's own callback** (an engine feature's, or one set at run time) runs last, innermost.
- **Handlers** (`Sites::add(site, priority, handler)`) run lowest priority first, the earlier added first among equals.
  Each runs the rest with `cx.next()` and returns the site's answer. One that does not call `next` stops the chain.
- **A handler is Rust** (`fn(&mut SiteCx<'_>) -> i32`) or C (`unsafe extern "C" fn(*mut Ctx) -> c_int`, for the host's
  own features that sit on sites: zstd, prompts, the mouse look, the scene format).
- **The callee.** A replace site's hook stores the function it wraps in the thread's `hos_site_callee`. The chain keeps
  the site's own and puts it back before each handler, since a handler's own calls into the game reach other replace
  sites, which store theirs.
- **The cursor is the guest context's,** not the OS thread's: a fiber can resume on another OS thread in the middle of
  a handler, and its chain goes on there. A context claims a place at its first chain and keeps it.
- **Outcome sites** (a branch, allow, jump, replace or can-return site on a worker thread) take no
  handler and no callback at run time: `add` and `set` refuse them with `SiteError::Outcome`. Their engine callback
  alone answers, since nothing would order a run-time answer with the game's other threads.
- **A system mod on an outcome site** answers through an engine callback of its own crate (Voice language's
  `options.voiceWritten`, in the mod's `sites.toml`): `longshot-game` installs it at start after the core's
  (the registry's `NATIVE_ENGINE`, each crate's `hooks::ENGINE_CALLBACKS`), whether the mod runs or not, and it reads a value the mod sets while it runs and puts back when
  it stops. Turning the mod off is a change of that value, never a change of the chain.
- **Removing a handler** returns at once; a hook already in the chain on another thread may still run it. The removal
  hands back a `Retired` guard: what the handler uses is let go only once the site's readers have been seen at zero
  after the removal (the grace period), at the next reclaim (the acquire phase).
- **Tables.** A data rule's table is published whole (`Tables::publish`, one atomic exchange); the old one is retired and
  freed once its readers have been seen at zero. Publishing the live table again is a no-op, not a retirement (a
  republished live table was freed under its readers before).
- **A mod's own sites** (its namespaced `sites.toml`, placed at build time) get slots of the `HOS_MODSITE` pool; a mod
  holding `hooks.unsafe` handles them through `api::hooks`.
- **Every mod by the same tiers.** A handler, a rule or a listener at a site needs the tier of what it reaches
  (`hooks.observe`, `hooks.change`, `hooks.unsafe`: docs/dev/reference/hooks.md#permissions), a built-in mod's native
  handler too (`ModApi::site_handler`: `hooks.change` at the core's sites, `hooks.unsafe` at its own, never another
  mod's). No hook gate asks whether a mod is a system mod.
- **The site runtime is a script mod's.** A mod's TypeScript handlers (`src/sites.ts`) are made a site runtime by the
  script host as the loader starts the mod from its folder. A native built-in mod has neither at run time (its code is
  in the game, its folder is not shipped), so it cannot start one: a built-in mod whose handlers are to run in the site
  runtime is a TypeScript mod. Shadows' fit is measured there game-free (`game/mods/shadows/tests/site_runtime.rs`)
  and stays native until its port is the mod.

## The `Mod` trait

```rust
pub trait Mod: Send + 'static {
    /// Called once when the mod starts, on the main thread, with its permissions granted.
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError>;
    /// Called at each acquire phase while the mod runs.
    fn frame(&mut self, cx: &mut ModCx<'_>) {}
    /// One of its settings changed (the player, the mod itself, a save).
    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {}
    /// Called once before the mod stops. What it registered is undone by the journal afterwards, whatever it does here.
    fn stop(&mut self, cx: &mut ModCx<'_>) {}
}
```

`ModCx` holds the `MainThread` token, the mod's id and grants, and its journal, and gives its manifest
(`cx.manifest()`). Every service is reached from it
(`cx.settings()`, `cx.hooks()`, `cx.flags()`, `cx.gfx()` ...) and checks the mod's permissions exactly as the script
bindings do: the bindings call the same typed methods. Script system mods are found in the game folder's
`system_mods/`, trusted only when their files hash to the build's table.

**The native mods' registry.** Native system mods are registered at compile time, by a generated list:
`longshot-game`'s `build.rs` walks `game/mods/*/`, and each folder with a `Cargo.toml` is a built-in Rust mod (crate
`sysmod-<name>`); one with no crate and no `runtime` is settings alone (`api::mods::Declarations`, which does nothing). For each it reads `mod.toml` with the game's own reader (`api::manifest::native::parse`, a
build-dependency on `api` without its `runtime` feature: the manifest's code alone), so a bad file fails the build with
the mod's name and the reader's error, and it writes `registry::NATIVE_MODS: [api::mods::NativeMod; N]`: the folder's
name, the `mod.toml` embedded (`include_str!`), that text parsed once at its first use into a `&'static Manifest`, and
the constructor. The loader, the menu's start-up rows and the input movies' old option numbers read the parsed
manifest; the constructor runs only when the loader starts the mod, which gets its manifest from `cx.manifest()`.
Each crate's `lib.rs` has one entry point, `api::native_mod!(<the mod>, keys: [<the setting keys its code reads>])`:
it is `pub fn new() -> impl Mod`, checks at compile time that each key is one its `mod.toml` declares
(`api::manifest::native::declares`), and gives the crate's tests `manifest()`. The game reaches a mod's crate only
through the registry, but for a few named bridges to the host (`longshot-game/tests/registry.rs`).

Adding a built-in Rust mod: its folder `game/mods/<name>/` (`mod.toml` with `id = "system/<name>"`, `Cargo.toml` with
`name = "sysmod-<name>"`, `src/lib.rs` with its `api::native_mod!` line), and its crate in three lists cargo needs and
a build script cannot write: the workspace's `members`, its `[workspace.dependencies]` and `longshot-game`'s
`[dependencies]` (`tests/registry.rs` holds the three to the folders).

**TypeScript unless native code is needed.** A built-in mod is TypeScript, a script system mod over the public API
(the CRT filter, Colour vision, Area names, the Discord status, the menu and its Mods tab, the mod inspector), unless
it truly needs native code: speed on a game thread, or native work on the same hit, that the public API cannot give a
script yet. Its settings are no reason: `store = "options"` and a `"place"` are any mod's. Those that stay Rust, and
why:

| Mod | Why it is Rust | What moves it |
|---|---|---|
| `shadows` | Its fit runs in place on the game's worker threads at `shadow.cascadeSize`, `shadow.fitSplits`, `shadow.fitBasis` and `shadow.fitBox`, about 7 to 9 hits a frame, each reading and writing floats over 4 to 6 args: a script listener there is told a frame later and changes nothing | The site runtime (hooks step e), once it measures close enough to native there: shadows' fit is its first measured case |
| `grass` | Grass distance scales three words on the foliage view's stack in place at its own site (`foliage.grassReach`), on the game's worker thread, each view of every frame, before the view copies them to the GPU: a script listener there is told a frame later and changes nothing | The site runtime (hooks step e), as shadows' fit: three floats read and written at one hit per view, a smaller case than shadows' |
| `scene` | The present reads its world flag on the presenting thread, each present, to tell the renderer (`hos_wide_ui_tick`'s `GameWideSides.world`); a script's state is not reachable there | A per-present tick as public API, with widescreen's |
| `sprint-walk` | A synchronous filter of the controller's input on the input thread (the walk stick, the sprint button) and in-place handlers on `sprint.link` and `sprint.stance`, worker sites, on the same hit as the game reads them | Mod-declared input actions with a synchronous pad filter, and in-place handlers on worker sites (hooks steps c and g) |
| `widescreen` | The per-pane UI: it calls game functions and wraps them (the HUD's panes moved and scaled each), ticks at each present, and sizes the picture at start; none of it is in the public API | Calling and wrapping game functions, a per-present tick and the start-time picture size, as public API |
| `voice-language` | It answers an outcome site (`options.voiceWritten`), an engine callback installed at start on a worker thread that changes the game's outcome; outcome sites take no handler at run time, so no script can answer one | Outcome answers on serial outcome sites (hooks step c), if the site can be made serial; else it stays |
| `camera-centering` | As `voice-language`: it answers an outcome site (`camera.followYaw`, a jump on a worker thread) from its setting | As `voice-language`'s |
| `prompts` | The host's events as the game makes and finalizes its NVN memory pools (`game_prompts_pool`, from `host/nvn_native.c`'s HLE), on the game's render threads: the button prompts' textures are GPU data no site sits over, written in place (and the layouts) when the face or the controls change | A host event for a memory pool made, and writes of GPU memory, as public API |
| `graphics`, `audio`, `controls`, `interface`, `gameplay`, `developer` | The area mods: no code, the declarations of the renderer's and the host's settings (#2434), which the game owns and the renderer and the host read as a snapshot made from them at the build (`game/settings_abi.h`, `schema-gen`); the native readers need it before any script runs | Nothing: their settings' effects are the renderer's and the host's |
| `save-slots` | Eight of its sites are outcome sites on worker threads (the caption manager made for N slots, the two slot choosers, the refresh after a save, the save list's caption lookup, its Back and New Save, its skipped animation waits), two of them reached as the game boots, before any mod starts; it calls the game's functions (the overlay's guides and a text pane's string). Its engine callbacks read the run's counts from the options file as the game side read it at its start (`api::settings::options::early_line`), and only when the loader's scan loads the mod (`api::system::loads_at_start`) | Outcome answers on serial outcome sites and calling game functions as public API; the boot sites stay engine callbacks |
| `cheats` | Its Atmosphere cheat VM writes the game's memory at once and in the VM's order (`memory_write_now`, a read seeing the run's own writes), reads the bases and the raw controller (`pad_hid`) and other mods' `cheats/*.txt`: none of it a script may do, and the VM runs every cheat's program each frame | Immediate memory writes, the bases and raw HID as public permissions; the VM's cost per frame measured in a script first |

Heart containers is TypeScript: `romfs.load` reads the eight dungeons' map files on Longshot's reader thread (zstd
with the game's dictionaries, `bcett.byml.zsdic` for a frame that names none), its own BYML reader finds each one's
`Obj_Heart_Container` placement id, `game.flags.placement` reads their flags every 2 s, and `player.provideStat`
gives the count to the core's map refresh (`game_core::travel`), which makes the pieces of heart from it; its BYML reader
and count are the native ones', their tests its parity test (`test/parity.test.ts`, the native tests' cases and
fixture). Skip title screen is TypeScript over the engine's title skip, armed at `game_init` by its manifest's `system.titleSkip` (`api::title_skip`: the title graph served changed by
`content::ainb::title`, the save picked by `game_core::title`, #2464's and #1577's way): no presses, no sites. Its Skip opening is two `rules.skips` of the
opening's events, which leave their timelines (`Dm_Kokiri_0000`, `Dm_Kokiri_0030`, the only ones they start) unstarted
as the core's own opening skip did. Damage taken is TypeScript over one last rule of `rules.damageTaken` (`last`: after the other mods' rules, at both of
the game's writes of Link's life; its parity with the native mod on written hits in the commit before its crate went),
gated on the Cheats mod's Debug tools through `"reads"`. Field of view is TypeScript over `longshot/camera`'s `setFovScale`, a factor the core's lens at `camera.lens` applies
(`game_core::camera::lens`; its parity with the native lens on written hits in the commit before its crate went). Text speed
and size went first: `rules.toml` on
`text.letterStep` (a scale and a keep), its parity with the native handler on written hits in the commit before its
crate went, and kept by game-sites' tests of the same file.

**No back doors.** A system mod reaches the game only through `api` and the permissions it declares. When one needs
something the API lacks, the API grows: a service method with its schema entry, so a script mod can do the same.

## The undo journal

One journal, `api::journal::Journal`, records every effect of every API call that changes something outside the mod
itself, for every mod, system mods included. **Turning a mod off undoes everything it did.** An entry is one of two
kinds:

- **A write to the game's saved state** (a flag, an item, a placement's flag, a memory write): its place, the value
  before and the value the mod wrote. These follow the game's saves: a save asked marks what was
  made so far, written makes it saved, and a save loaded drops what was not saved. Turning the mod off puts back its
  unsaved writes at the next frame's writes, each only where the game still holds what the mod wrote. Every stop does
  so (the player's switch, faults, a failed start, a reload); the Mods tab's page of a mod that is off says what its
  stop undid, left and kept (`Counts::undone`, `left`, `saved`: `loader::tab::changes_text`).
- **A live effect** (a site handler, a data rule, a published table's part, a setting row, a post-process pass, a
  claim, a camera override, a pause or HUD hide, a UI tree, a world shape, a timer, a subscription, a spawned actor):
  a typed `Live` value whose undo is total. Turning the mod off undoes them all at once, newest first.

A service never keeps a mod's effect anywhere but in the journal and in its own per-mod state that the journal's undo
clears. Hot reload is a stop and a start through the same path, so it is uniform: every mod, every kind of effect.

## Settings

Every setting, the game's own included, is declared in a mod's `mod.toml` (`settings`), read by one reader
(`api::manifest::setting::read`, the fields of `docs/modding/settings.md`) and made a `SettingDecl`
(`api::settings::decl::decl_of`): a script mod's at its start, a built-in Rust mod's at its registration. There is no
built-in-only path: `store`, `place`, `presetExempt`, `shownIf`, `hints` and `defaultText` are any mod's, so a TypeScript
mod's row in the Insert menu, kept in `longshot_options.ini`, is a Rust mod's (a button, and until input movies name
settings by key `legacyId`, are a system mod's alone):

```rust
pub struct SettingDecl {
    pub key: &'static str,          // the line in longshot_options.ini, or the id in mod.toml
    pub kind: SettingKind,          // Toggle, Choice{choices}, Slider{lo, hi, step}, Number, Text{max}, Color, Keybind
    pub default: SettingValue,
    pub label: &'static str,
    pub help: &'static str,
    pub section: Section,           // its place: tab, heading, after/before a key, order
    pub restart: bool,
    pub preset_exempt: bool,
    pub store: Store,               // Options (longshot_options.ini), Run, or the scope's: global, profile or save
    pub legacy_id: Option<u16>,     // the old HOS_OPT_* number, for input movies recorded before
    pub shown_if: Option<Cow<str>>, // shown only while this other setting is on
    pub format: Format,             // a slider's text: its unit ("%"), the default's own text ("100% (original)")
}
```

- **Keys never change.** A system mod's setting keeps today's key exactly, so `longshot_options.ini` reads the same and
  `game/crates/api/tests/settings_keys.rs`'s FROZEN stays as it is. Settings with `Store::Options` are kept in the options file
  through the host, as today.
- **The `HOS_OPT_*` ids go away** on the game side: code reads a typed setting by key (`cx.settings().get::<bool>("sprint")`).
  `legacy_id` is kept only so an input movie that recorded an option change by number still replays.
- **The menu.** Each setting's declaration says its place (tab, section, `after`/`before`, order). The **Menu** system
  mod (`mods/menu`, TypeScript) reads every declaration and row through `longshot/settings-host`, draws them with the
  mods' UI as the Insert menu's body and sends the player's changes back by key. The renderer draws no row: it is handed
  the settings as a typed snapshot and says what this PC can run
  ([docs/dev/reference/settings-declarations.md](../docs/dev/reference/settings-declarations.md)).
- **The engine's settings, the game's (#2434).** The renderer's and the host's settings are declared by the area mods
  (`game/mods/<area>`, [settings.md](../docs/modding/settings.md#the-engines-settings)) with their FROZEN keys; the game
  reads and writes `longshot_options.ini` (`longshot-game` `options_store`: lines kept in place, values by codec, the
  old files' moves); the renderer reads a typed snapshot, `LsSettings` (`game/settings_abi.h`, generated by `schema-gen`
  from the built-in native mods' `mod.toml`: every setting with an `"abi"`, the area mods' and an optional mod's such as
  `system/hdr`'s, which read their declared defaults while that mod is off), through one call (`MkwVkRenderer.settings_apply`, version 71), and reports what it
  alone knows (`capabilities`, `renderer_status`: `game/settings_caps.h`). The menu system mod lays the settings out;
  input movies still name a setting by its `legacyId`.
- **Published values.** Site handlers on other threads read a setting through a `Published<T>` (an atomic the settings
  service stores on each change), never through the service.

## The script engine

`script::Engine` is the boundary between the API and an interpreter:

```rust
pub trait Engine {
    type Runtime: Runtime;
    fn create(&self, limits: &Limits, host: RuntimeHost) -> Result<Self::Runtime, EngineError>;
}
pub trait Runtime {
    fn run_entry(&mut self, path: &str, deadline: Deadline) -> Result<(), Fault>;
    fn call(&mut self, callback: CallbackId, args: &[Value], deadline: Deadline) -> Result<Value, Fault>;
    fn heap(&self) -> HeapStats;
    fn collect(&mut self);
    fn interrupt_handle(&self) -> InterruptHandle;   // Send: the watchdog asks the interpreter to look at its deadline
}
```

The only engine is QuickJS-ng, reached through our own bindings (`script::qjs::sys`, plus a small C shim for the
header's inline functions), so we control the heap limit (our allocator, charged per mod), the interrupt (a CPU-time
deadline, polled every 10,000 steps, with a watchdog for long builtins), stack limits and source maps. The API's
functions reach a script through the generated tables in `api::bindings`: the engine converts its values to
`api::Value` and back, and never knows a service. Every budget and limit is the schema's.

TypeScript is compiled with oxc 0.157.0 with these options (ES2023, JSX automatic from `longshot/ui`, a source
map), behind `script::ts::compile`, and the builder's `mod test` compiles with the same module.

## Mods need no Node

A mod's author needs the builder and nothing else: its `mod` command (the crate `modtool`, `Longshot.exe mod ...`)
makes, checks, formats (`mod-format`), types, tests, packs, publishes and runs a mod, and installs mods from sources, on
the game's own crates (`api`'s manifest reader, `script` for TypeScript and the engine, `content` for packages and
assets). `mod test` runs a mod's tests on the game's own script engine and API services, with the game under them faked
in Rust (`modtool::testing_game`), so a test runs on the engine the mod will run on. Node is never needed; a package
from npm is vendored into the mod (`mod vendor`). A new tool goes into `modtool`, not into Node.

## The post-process interface

The renderer draws post-process passes; the game decides which. Every one is a mod's: a screen effect at a point of the
gameplay upscale (`gfx.effect`) or an output effect at present (`gfx.outputEffect`), Longshot's own CRT filter and
colour-vision correction among the latter. `game/game.h`:

```c
typedef enum { GAME_PASS_SHADER = 3, GAME_PASS_OUTPUT_FX = 4 } GamePassKind;
typedef enum { GAME_PASS_BEFORE_UPSCALE = 0, GAME_PASS_AFTER_UPSCALE = 1, GAME_PASS_OUTPUT = 2, GAME_PASS_PRESENT = 3 } GamePassPoint;
typedef struct {
    uint64_t id;                 /* stable while the pass lives */
    uint32_t kind, point;        /* GamePassKind, GamePassPoint */
    int32_t order;               /* lower first at one point */
    const char *code;            /* its GLSL fragment source (UTF-8) */
    const uint32_t *spirv;       /* its SPIR-V, checked against the effects' template */
    const uint8_t *block;        /* its params' push constant block */
    /* ... */
    uint32_t step, steps, hdr, when;   /* GAME_PASS_OUTPUT_FX: one entry a pass, listed together under the effect's id */
    const GameOutStep *out;      /* GAME_PASS_OUTPUT_FX: the pass's image (size, format), its inputs, the renderer's params */
} GamePass;
typedef struct { uint64_t generation; uint32_t count; const GamePass *passes; } GamePassList;
/* The passes to draw this frame. Any thread; the list stays valid until the generation changes twice. */
const GamePassList *game_post_passes(void);
```

The CRT and colour-vision system mods (`game/mods/crt`, `game/mods/colour-vision`) are output effects through the public
`longshot/gfx` (`ModApi::gfx`, the code a script mod's `gfx.outputEffect` reaches), their shaders in their folders
(`effects/*.glsl`; their `.glsl.spv` compiled when Longshot is built, the `gen-shaders` crate, into `gen/shaders/mods`,
and installed beside them under the system mods' trust hash). They stay Rust mods only because
their settings are Insert-menu rows with options-file lines (`crt_filter`, `crt_lines`, `colour_vision`, frozen in
`game/crates/api/tests/settings_keys.rs`), which a script mod's settings have not. The renderer has no CRT or colour-vision pass,
and no fixed pass kind of a system mod's.

**What stays the engine's**, and why:

- **Present and capture routing** (`gpu/vk/vk_replay.cpp`'s present, the headless frames and shots, the bridge's
  captures; `vk_framegen.cpp` `framegen_scale`): where the finished picture goes is the renderer's, and it routes through
  the output effects generically (`fx_output_on`, `fx_output_any`, `fx_output_run`), not by any mod's setting. A mod
  cannot place a pass at the swapchain itself, nor change what a shot or the bridge captures: it gets the stage.
- **The HDR pass's nits stage** (`framegen_hdr`: `hdr_encode.comp`'s `HDR_NITS` variant, the output effects that take
  nits, `hdr_pq.comp`): the SDR-to-HDR expansion, the contrast grade, Native's decode and the PQ encode are the
  renderer's HDR rows'. Colour vision's correction in nits is no longer fused into it: it is the mod's pass over the
  nits image, so Expanded and Native HDR are corrected by the same shader the SDR picture is.
- **The Insert menu's own palette correction** (`vk_paint.cpp`, `gpu/vk/colour_vision.h`'s CPU `correct_srgb`): the
  menu is drawn after every output effect, by the renderer, so no mod's pass can reach it; it reads the colour-vision
  mod's `colour_vision` setting (`colour_vision_mode`) while that mod's effect runs (`fx_output_ran_of`).
- **Bypassing an SDR effect on Native HDR**: an output effect without `hdr` is not run on the game's own PQ codes
  (`unsupported`, saying so); the CRT mod reads `gfx.renderer().nativeHdr` to put its "Bypassed: Native HDR" hint on
  its row (`settings.setHints`, any mod's).
- **A picture the game presents in an sRGB format** reaches the scale pass and the output effects decoded (as it reached
  the renderer's CRT filter); the game presents UNORM pictures, which they see as the display shows them.

## The mods' UI in Rust

The mods' UI was laid out and drawn by the renderer in C++ over Dear ImGui (`gpu/vk/vk_modui.cpp`,
`modui_layout.cpp`, the theme header, `vk_imgui.cpp`) from a snapshot the game side built (the old service). The new UI
replaces it: the game side owns the whole pipeline, and the renderer only uploads textures and draws one list of primitives.
The mod API has not shipped, so its surface is new, with no shims: `longshot/ui` is the new UI's (`longshot/ui/kit` its
kit), and the old channel is gone (below, Later). The UI always runs (no switch).

```
 mod's runtime (QuickJS)          main thread (acquire phase)        UI thread (ticked per present)       renderer
 ┌─────────────────────┐ commit  ┌──────────────────────────┐ change ┌───────────────────────────────┐ frame ┌──────────┐
 │ reconciler (the same│ ──────▶ │ ops checked whole        │ ─────▶ │ trees, styles resolved, taffy │ ────▶ │ upload   │
 │ runtime.js), kit TS │         │ (game_ui::ops, Shadow),  │        │ layout, parley text, widgets, │       │ dirty    │
 │                     │ ◀────── │ events to onEvents       │ ◀───── │ focus, draw lists per root    │ ◀──── │ pages,   │
 └─────────────────────┘ events  └──────────────────────────┘ events └───────────────────────────────┘ input │ draw     │
                                                                                                           └──────────┘
```

**The crate** `game-ui` (`game/crates/ui`), no `unsafe`, no host: `ops` (the wire format below, parsed and checked),
`shadow` (the main thread's view of a mod's tree: ids, kinds, links, mounts and caps, so a batch is refused whole before
anything moves), `style` (typed style definitions, tokens, the theme, and the resolver: a node's style ids, its state
bits and the theme's generation to one cached resolved style), `doc` (the UI thread's trees, a mod each), `layout`
(taffy 0.16, a tree per root), `text` (parley 0.13: fonts, layout, the editor), `atlas` (skrifa's outlines, parley's own font reader, rasterised by zeno into pages),
`canvas` (a Canvas's commands, lyon's tessellator), `paint` (a laid-out root to its [draw list](../docs/dev/reference/ui-draw-list.md)),
`widgets` and `nav` (the behaviour primitives and the one focus model), `core` (all of it, synchronous: what the tests
and `mod test` drive) and `thread` (the UI thread around `core`). `api::services::ui` is the main thread's part;
`longshot-game::ui` the C side (`game.h`'s `game_ui_*`).

### The wire format (`longshot/ui`)

A batch is a JSON array of ops, committed once a frame by the reconciler (`native.commit`, the next group's) and
checked whole by the main thread: the first op that breaks a rule refuses the batch (a fault, as today), and the
reconciler sends its trees again. Ids are 1 to 2^31 - 1, the mod's.

| Op | Does |
|---|---|
| `["style", sid, def]` | style `sid` defined, once (a style is never changed; a second definition is refused) |
| `["unstyle", sid]` | style `sid` let go: refused while a node names it (the reconciler counts the nodes that name a style given inline, and lets it go once none does; `styles()`'s are kept) |
| `["create", id, kind, props]` | a node (`props` an object or null) |
| `["set", id, props]` | the props given replace the node's; `null` takes one off |
| `["text", id, string]` | a Text's text |
| `["insert", parent, id, before]` | `id` made a child of `parent` before `before` (0: last) |
| `["remove", id]` | the node and what is under it gone (unmounted first) |
| `["reset"]` | every node and style of the mod's gone |
| `["mount", id, surface, opts]` | a root on `"hud"` (`{region, hideWithGame, id, title, anchor, margin}`), `"window"` (its root a `Window`; `{focus}`), `"settings"` (`{title}`, the Mods tab's to read), `"debug"`, `"world"` (its root a `World`), `"slot"` (`{mod, name}`, made `{hash}` by the main thread before the batch is checked) or `"map"` (`{map}`: `"pause"`, the default, `"minimap"` or `"both"`; `ui.hud`) |
| `["unmount", id]` | off its surface |
| `["lifetime", id, seconds]` | a mounted root goes after them on the UI thread's clock, playing its exit (`mount(..., { for })`); its mod hears `expire` and unmounts it |
| `["draw", id, commands]` | a Canvas's commands, whole (today's channel's, colours may be tokens) |

**Kinds.** Every node takes `style` (a style id, or an array of them: later ones win) and `onLayout`. The behaviour
primitives are Rust's; the kit (`Button`, `Toggle`, `Row`, `Card` ...) is TypeScript over them.

| Kind | Props | Children |
|---|---|---|
| `Box` | | any |
| `Text` | `maxLines` (1 to 1000: cut with an ellipsis) | none (its text by `text`) |
| `Image` | `src` (a PNG of the mod's folder), `fit` (`"contain"`, `"cover"`, `"fill"`, `"none"`) | none |
| `Icon` | `name` (a built-in icon) | none |
| `Pressable` | `disabled`, `selected`, `help`, `focusKey`, `autoFocus`, `onPress`, `onFocus`, `onBlur` | any |
| `List` | `count`, `itemSize` (virtual px along it), `first` (the index of its first child), `selected`, `onPress`, `onChange`, `onRange`, `clickSelectsFirst` (a click presses only when it went down on the selected row and that row is still selected as it is let go: on another row it only selects it, on the blank it does nothing) | the items from `first` |
| `Slider` | `value`, `min`, `max`, `step`, `commitOnRelease`, the input props, `onChange` | none |
| `Choice` | `options` (texts), `value` (an index), the input props, `onChange` | none |
| `Keybind` | `value` (a key's name), `pad`, the input props, `onChange` | none |
| `TextInput` | `value`, `placeholder`, `maxLength`, `multiline`, the input props, `onChange`, `onSubmit` | none |
| `Scroll` | `axis` (`"block"`, `"inline"`, `"both"`), `follow` (`"none"`, `"end"`) | any |
| `Canvas` | `onPointer` (its commands by `draw`) | none |
| `ButtonPrompt` | `action` (`"confirm"`, `"back"`, `"updown"`, `"leftright"`, `"tabs"`, `"key"`), `keyName`, `gameIcon` | none |
| `Window` | `title`, `x`, `y`, `width`, `height`, `resizable`, `dock` (`"top"`, `"bottom"`, `"start"`, `"end"`), `passInput`, `onClose`, `onMove`, `onResize` | any |
| `Tabs` | `titles` (texts), `selected`, `onChange` | its panels, one shown |
| `World` | `at` (`{x, y, z}` or `{actor: {id, generation}}`), `offset`, `maxDistance`, `fade`, `occlude`, `metres` | any |
| `Compare` | `value` (0 to 1: the divider), the input props, `onChange` | two: before, after, over each other |
| `MapAnchor` | `mapPage` with `mapXz` (`[x, z]`), or `mapPos` (`{x, y, z}`, `mapPage` optional); or `mapLayer` and `mapMarker`; `mapFloor`, `mapOffset` (`[x, y]`) | any |
| `MapSide` | `side` (`"right"`, `"left"`), `gap` | any |
| `Slot` | `name` (other mods fill it), or `of` (a ModPage: that mod's settings root fills it) | none: its fillers', laid out in its width, as tall as they are |

A `Slider` shows its value at its end (`options`, its own text a step, or the number and its `unit`); a `Window` takes
`fullscreen` (the whole screen, never dragged); a `Scroll` takes `selected` (a child kept in view) and a `List`
`follow`, as a `Scroll`'s (kept at its end until the player scrolls back from it); a debug page hosted hears `open` and
`close`. `Image` and `Icon` take `tint`; `Icon` takes `item` (the game's picture of an item, an image the main thread reads:
its `src` is `item:` and the name). **World roots** are placed by the main thread each frame (its projection of the
point, the actor followed with `actors.read`, `Msg::World`) and painted centred above it; the frame gives each root's
batches a group (`MkwUiRoot`) the renderer places: a World root at its point on the renderer's picture, scaled about
it for `metres`, faded by its distance and by the depth test at its point (`vk_world_depth.h`), or drawn in the scene
into the world layer's atlas (`occlude: "depth"`). **Map roots** are laid out over the whole screen and shown while
their map is up; the main thread places the maps and each root's `MapAnchor`s each frame (`api::services::ui_map`, from
`game_core::map::placement`; `Msg::Map`, sent when anything moved) and the UI thread paints each anchor moved onto its
spot (no layout), cut to the map, faded with it (`game_ui::map`). **Slots**: a filler root is laid out in its slot's width and painted
where its owner painted the slot (cut to what of it shows); its controls join the owner's window's focus. **The hosted
page**: the renderer asks each present for a mod's settings or debug root laid into a rect (`MkwUiInput.host_*`; the
Insert menu's body is `system/menu`'s), draws its group where it asked, and while it shows gives it the menu's input
(`MKW_UI_IN_HOSTED`); Back it does not take (no `@back` or `@no` control) and its `@close` controls come back as
`MKW_UI_OUT_BACK` and `MKW_UI_OUT_CLOSE`. The HUD layout page's places (the player's region, or hidden) are sent by
the main thread (`Msg::HudPlace`) by each HUD root's key (its mount's `id`, else `#n`).

"The input props": `disabled`, `label` (its name: the Insert menu's help box's title while it has the focus), `help`,
`focusKey`, `autoFocus`, `onFocus`, `onBlur`, `onReset`. A `List` is
virtualised by the reconciler and the UI thread together: the UI thread says which items show (`range`, `{first,
last}`, with some to spare), the `List` component renders those alone, and each child is laid out at its index times
`itemSize`.

**Styles.** `styles({...})` interns each style once (`["style", sid, def]`); a node names them by id. A resolved style
is `{ layout: taffy::Style, text: parley's text properties, visual }` and nothing else: there is no layout or text model of
UI's own between a mod's style and the libraries that use it, and a definition's keys are those fields' own names,
camelCase. The resolver (`game_ui::style::Resolver`) merges three things: the base properties, the state variants that
apply (`hover`, `focus`, `press`, `selected`, `disabled` blocks, in that order, while the node is in that state, a
Pressable's or its nearest Pressable ancestor's), and the theme's tokens; it caches the result by (the node's style ids,
its state bits), cleared when the theme changes. No CSS parser (simplecss or lightningcss later, and only if `.css` files
are ever wanted).

- taffy's `Style`: `display`, `boxSizing`, `position`, `direction` (inherited, as CSS's: RTL runs a row from the right),
  `overflow` (or `{x, y}`), `inset`, `margin`, `padding`, `border` (one length or `{left, right, top, bottom}`: taffy's
  physical sides), `size`, `minSize`, `maxSize`, `gap` (one length or `{width, height}`), `aspectRatio`, `alignItems`,
  `alignSelf`, `justifyItems`, `justifySelf`, `alignContent`, `justifyContent`, `flexDirection`, `flexWrap`,
  `flexBasis`, `flexGrow`, `flexShrink`, `gridTemplateRows`, `gridTemplateColumns` (a count of `1fr` tracks, or `n`,
  `"nfr"`, `"auto"`), `gridAutoFlow`, `gridRow`, `gridColumn` (`{start, end}` or `{span}`); a `Window`'s and a
  `Scroll`'s `flexDirection` is `column` unless the style gives one (a `Box`'s is taffy's `row`);
- parley's text properties (inherited): `color`, `fontSize`, `fontWeight` (100 to 900, `"normal"`, `"bold"`),
  `fontStyle`, `lineHeight` (a multiple, or `{px}`), `letterSpacing`, `wordSpacing`, `font` (`"ui"` or `"game"`:
  `text::TextFont`, the host's fonts first), `fontVariantNumeric` (`"tabular"`: OpenType `tnum`), `textAlign`,
  `textWrapMode`;
- the visual (`game_ui::style::Visual`): `background`, `borderColor` (the widths are taffy's `border`), `borderRadius`
  (one length or `{topLeft, topRight, bottomRight, bottomLeft}`), `boxShadow` (`{x, y, blur, spread, color}`),
  `radialGradient` (`{x, y, radius, color}`: `color` at that fraction of the box fading to its `background` `radius`
  virtual px away, dithered),
  `opacity` (0 to 1: the node and what is under it), `accent` (a widget's fill, thumb, caret and selection), `translate`
  (`{x, y}`) and `scale` (painted with its children, its place in the layout kept); a clip is taffy's `overflow` other
  than `visible`;
- animation (`game_ui::anim`): `transition` (seconds, or `{<property> | all: seconds | {duration, delay, easing}}`, the
  properties `opacity`, `background`, `color`, `borderColor`, `translate`, `scale`, `size`; a state's block's merged
  over the base's property by property), `enter` and `exit` (`{opacity, translate, scale, duration, delay, easing}`,
  each value one or `[from, to]`), the easings CSS's (`linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`,
  `step-start`, `step-end`, `cubic-bezier(...)`, `steps(n[, start])`).

**Animation** is the UI thread's, by the presents' `dt` (`mod test`: its frames'). A node with a transition or an enter
has a `NodeAnim`: when a layout of its root gives it new values, each that its transition names eases from what it
showed; while one runs the root is painted again each present with the values of the moment (a size: laid out again),
no style resolved again and nothing sent to the main thread, and the output says `ANIMATING`. `translate` and `scale`
move what a node painted (its children, its hits) in the draw list. A HUD root's or a window's `exit` plays from its
last draw list after it is unmounted or removed (the mod's tree has it gone at once): the list faded, moved and scaled
as a root group of its own until it ends; a mod stopped takes them all down at once.

A length is virtual px (a number, of the 1920 x 1080 screen), `"n%"`, `"auto"` where it makes sense, or a size token. A
colour is `"#rrggbb"`, `"#rrggbbaa"` or a colour token. **Theme tokens are sent as tokens** and resolved by the UI
thread against the theme the player chose (the Menu theme: Modern dark, Classic, Modern blue or a mod's; each a data
file, `theme`, docs/modding/themes.md; a `Box`'s `builtinTheme` draws it and what is under it in the compiled-in Modern
dark): the
colours `$ink`, `$inkBright`, `$muted`, `$accent`, `$accentInk`, `$danger`, `$warn`, `$good`, `$surface`, `$surfaceRaised`,
`$surfaceSunken`, `$border`, `$focus`, `$shade`, `$selected`, `$hover`, `$backdrop`, `$backdropGlow`, `$wordmark`; the
sizes `$text.small`, `$text.body`, `$text.large`, `$text.title`, `$space.0` to `$space.8`, `$radius`, `$radius.pill`,
`$row`. A theme change resolves every style again (the built-in theme's resolutions are kept apart and stay); no mod
hears of it.

**Events** (`[nodeId, name, payload]` at the mod's next frame, as today): `press`, `change`, `submit`, `focus`,
`blur`, `reset`, `close`, `move`, `resize`, `pointer`, `layout` (`{width, height}`: the node's laid-out size, when it
changes), `range` (`{first, last}`), `reorder` (`{from, to}`) and `grab` (the held item's index, -1 none) of a list the
player puts in order (a Box with `onReorder`, its children the items, their handles Boxes with `part: "handle"`, none moved across its `reorderSplit`;
`game_ui::core`'s `reorder`: the hold is the UI thread's alone, painted as an offset an item, the layout untouched),
`expire` (a root's lifetime ran out: always posted, the reconciler unmounts it). The UI thread keeps them for the main thread (`UiSink::take_events`), each with
its mod's serial.

**Caps** (`game_ui::caps`): 4,000 nodes, 4,096 styles and 4 KiB a style's definition a mod; 17,216 ops and 1 MiB a
batch; 4 KiB a text, depth 64, and the window, HUD and canvas caps.

### Threads, caching and what an idle tree costs

The main thread checks a batch whole against the mod's `Shadow` (a copy of its tree that replaces it only when every op
held) and sends the UI thread what was kept, typed (`game_ui::core::Msg`). The UI thread (`lsmod-ui`,
`game_ui::thread::UiThread`) is woken each present by the presenting thread, which hands it that present's input and
takes the newest frame it finished, so a present never waits for a layout and the UI is at most one present behind its
input. A root is laid out and painted again only when it changed: its taffy tree is kept between layouts and given only
what changed (a node's style, its measure, its children: bevy_ui's way), so taffy's caches keep every clean subtree; its
draw list is kept until then, and a present with no change finishes no frame (the renderer draws the last one again,
`same`, uploading nothing). Glyphs are rasterised by zeno from skrifa's outlines into 1024 x 1024 pages (R8 masks; a colour glyph is drawn as its
outline, the RGBA pages kept for a font that has them), four
sub-pixel bins across and sizes in quarter pixels (as bevy_text's), and a full atlas lets go of its least recently drawn
page under a new id; only a page's dirty rect is sent. Events go back through the UI thread's own queue
(`UiSink::take_events`), each with its mod's serial.

**The renderer** (`gpu/vk/vk_ui.cpp`): the frame drawn on the renderer's painter (`gpu/vk/vk_paint.h`, pipelines of its
own, `shaders/paint.vert` with `paint.frag` and `paint_gradient.frag`) in the overlays' frame: convex polygons with a
pixel's anti-aliased fringe (rounded rects with a radius a corner, borders a width a side, images, glyph quads from the
pages, a mesh's triangles; scissors, and rounded clips by cutting what reaches a clip's corner to its polygon; shadows
as a few fading rects; radial gradients per pixel, dithered), the HDR and sRGB paths the painter's. An SDF drawer of the
contract (per-corner rounded rects, borders, erf shadows, rounded clips, the maths the reference renderer and the
contract's page give) may replace the tessellation later, against the same frames.

### The spike's metrics

Game-free, by `cargo run --release -p game-ui --example ui_metrics` (one JSON line each) and the size probes
(`ui_size`, `ui_size_empty`, `--profile game`, with and without `complex-scripts`): a present's CPU time idle and
with one text changed in a 500-node window, and with every style resolved again (a theme change); the draw list's size
a frame (what the GPU draws); the atlas's pages and bytes for 2,000 distinct CJK letters at 3840 x 2160; a controller
step over a 20 x 10 grid; CJK and Arabic lines drawn by the reference renderer; UI's cost in a binary. The game's own
(menu CPU and UI GPU a frame in play, the Deck, the RX 580) need runs in the game.

### Open questions of the spike

- The UI is one present behind its input (the thread runs beside the present); a synchronous tick on the presenting
  thread would remove that frame at the present's cost.
- The controller's focus model is a nav of the UI's own; bevy_input_focus scores by edge distance with an alignment
  gate and penalty: the same shape.

## Deferred

- **Code modules that write the game's code at their start-up** (exlaunch and the like: a `subsdk` with a system call
  that makes or maps code memory). The spec's plan is to run such a start-up once at build time in a confined AArch64
  emulator, check its writes as data and apply them as a patch, cached by hash. Not built, and no interpreter, emulator
  library or native run stands in: the build leaves such a module out with its reason (`game_files::modules::refusal`,
  "running that start-up when the game is built is not supported yet"), which the build log and the Mods tab's
  "left out" line show. Revisit after #2286 and the new IR settle.
- **Mods' glTF models are lit by one fixed light from above** (`shaders/model.frag`'s `kLight`) where the spec's 10.1
  asks for the scene's sun: use the game's sun direction once the renderer exposes it.
- **A camera rig on a bone's own matrix.** Today a rig follows a bone through a hidden actor attached to it
  (`camera.follow`, a frame behind the bone); a true bone-matrix site needs the bone matrices' layout and a site after
  the skeleton's update.
- **Hiding Link's head for a first-person eye.** Only the whole model's shown byte is known, not its parts; a rig's
  `near` around 0.2 m with the eye inside the head stands in.
- **Code signing comes later.** The runtime design (#2434: the runtime built once in CI, the game module and the DLSS
  plugin linked on the player's PC) leaves Authenticode signing of the runtime and the builder out for now: only
  `SHA256SUMS` is signed, as today, and the builder checks the runtime against it when it unpacks it. Which certificate
  (a paid OV one, Azure Trusted Signing, SignPath's open-source programme) is decided when signing is built; the key
  would be a sealed release secret, opened only on the deploy runner. The locally linked game module and plugin stay
  unsigned, as a game folder is today.
- **A game→launcher action (open Mods) is a separate design, later.** The game knows no launcher: no launcher's name
  or program in the build record or the environment, and no action of the game's opens one.

## Errors

Every fallible public function returns a `thiserror` enum. API errors (`api::ApiError`) carry the schema's error class
(`ArgumentError`, `PermissionError`, `LimitError` ...), a message, and a stable code (`ApiError::code()`) that never
changes meaning; scripts see the class, native mods match the enum. Logging an error is the caller's choice, not a side
effect of making one.
