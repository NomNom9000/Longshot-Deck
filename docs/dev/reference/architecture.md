# Architecture

Longshot runs the game's Switch 2 code natively on x86-64 Windows and Linux. Its AArch64 code is lifted ahead of time
from your own dump to LLVM IR and compiled with clang. Horizon OS and NVN2 are implemented natively in the host, and the
game's GPU work is replayed on Vulkan. Nothing is emulated at run time.

This page covers how the parts fit together, how a build becomes a game folder, how a frame moves through the parts,
how the renderer accounts for memory and decides per PC, and the rules the code keeps. To build and run it, see
[setup](../setup.md) and [the build](build.md). For switches, see [switches](switches.md). For timing tools, see
[profiling](profiling.md).

## The parts

| Part | Where | What it is |
|---|---|---|
| The builder | [`builder/`](../../../builder) | `longshot-builder`: reads the dump, lays out the image, lifts each guest function to LLVM IR through its mid IR, compiles and links the game and the renderer, writes the game folder ([the builder](builder.md)) |
| The host | [`host/`](../../../host) | Horizon OS: threads, SVCs, memory, file system, HID, audio, display, and NVN2 (`nvn_native.c`) |
| The game | [`game/`](../../../game) | Everything about the game: the hook sites (as data the lift reads) and their callbacks ([hook sites](hooks.md)), the game's features, the mods' loader, its Insert menu rows and its Rust; behind [`game/game.h`](../../../game/game.h) and [`host/game_host.h`](../../../host/game_host.h) ([the game side](#the-game-side)) |
| The game's Rust | [`longshot-rs/`](../../../longshot-rs), [`game/crates/`](../../../game/crates) | The one staticlib the game links (`liblongshot_rs.a`): the game's crates, ported from its C one part at a time |
| The renderer | [`gpu/vk/`](../../../gpu/vk) | The Vulkan back end: replays NVN2 command streams, translates shaders, presents, runs upscalers and frame generation |
| Vendored code | [`third_party/`](../../../third_party), `gpu/vk/eden`, `gpu/vk/sirit` | Eden's SM86 shader recompiler, SDL, stb_truetype, zstd, libopus, Tracy, the upscaler SDKs' headers. Each part of `third_party/` is checked against its `PROVENANCE.md`; `gpu/vk/eden` and `gpu/vk/sirit` are adapted copies kept in the tree |

At run time the game is one program and one library. The lifted code and the host are linked into `longshot(.exe)`;
the renderer is `longshot_vk.so` / `longshot_vk.dll`, which the host loads:

```mermaid
flowchart TD
    subgraph exe["longshot(.exe)"]
        lifted["the lifted game (gen/'s units):<br/>the game's code, libc, nn::util, NVN2's front end"]
        rt["the runtime (gen/rt): the context, guest memory,<br/>page marks, a64_lookup for indirect calls"]
        host["the host (host/): Horizon OS's SVCs and the HLE<br/>nn:: functions, files, input, audio, NVN2 (nvn_native.c)"]
    end
    vk["the renderer (gpu/vk, longshot_vk.so / .dll):<br/>replays the op stream on Vulkan, translates shaders, presents"]
    lifted <--> rt
    lifted -->|SVCs, HLE calls, NVN2 calls| host
    host -->|game_call, the guest's callbacks| lifted
    host -->|"the op streams at each queue submit (MkwVkHost / MkwVkRenderer)"| vk
```

The lineage: mkw-recomp (Mario Kart World) supplied the first lifter, runtime, NVN2 layer and Vulkan back end, and
Longshot continues [Hookshot](https://git.magicbean.dev/MagicBeanDev/Hookshot). `host/` and `gpu/` stay close to
mkw-recomp so its fixes still apply as a patch, which is why game-specific code goes in new files where possible.

### The game side

`host/` and `gpu/` are the generic Switch: Horizon OS and the NVN2 replay, which know nothing of the game. Everything
about the game is in `game/` ([its README](../../../game/README.md)). The line between them is two headers:

- [`host/game_host.h`](../../../host/game_host.h): what the host gives the game. Guest memory and `Ctx`, calling the
  game's functions (`game_call`), the RomFS and the file readers, logging, the settings (the game's snapshot, `game_settings()`, and the renderer's status, `rx_status`), input, the
  frame's clock, the input recordings and the button prompts. `game/` includes it and nothing else of `host/` or
  `gpu/` (bar the lift's runtime, `a64.h`).
- [`game/game.h`](../../../game/game.h): what the game gives the host and the renderer. Its start (`game_init`), the
  frame's hooks, the input hooks, the control bridge's game commands, the Mods and Cheats pages, the performance
  summary, the files mods replace, the game's settings for the Insert menu and its post-process passes. It is all
  `host/` and `gpu/` include of `game/`. Its names are generic (`game_*`): no file of `host/` or `gpu/` names an
  `game_` symbol.

`tests/repo/tests/game_boundary.rs` checks both sides. Each header's other half is generated: `game.h` from the game's
Rust exports, host-sys's `ffi.rs` from `game_host.h` ([the C–Rust line](ffi.md)). Each hook is a plain C function; a table of function pointers is used
only where the host keeps one already (the control bridge's `HosControlGame`). The game's C is compiled with the
host's flags into the same game binary; any C++ of the game's (`game/*.cpp`) too, with `-std=c++17 -fno-exceptions
-fno-rtti` added, and since the C driver links the game it may use nothing of the C++ runtime (no `new`, `throw`,
`typeid` or the standard library's compiled parts). The game's Rust is linked into it through `longshot-rs`, the one
staticlib: two would each carry Rust's standard library. A player's build compiles no Rust: a release's builder carries
`liblongshot_rs.a` built from the tree it carries for its platform (`builder/crates/build-compile/src/rust.rs`).

### From dump to game folder

`longshot-builder build` runs the whole build ([the build](build.md), [the builder](builder.md)). The stages:

```
.nup ──read (game-files)──▶ exefs/ (the code modules; LZ4 and ZBIC segments decoded)      ┐
  │                         longshot_romfs.idx in the game folder: the romfs read in place  │ on a thread of its own,
  │                                                                                         │ beside the lift and compile
  │  image (image::build): the modules in Eden's layout from 0x80000000 (rtld, main, subsdk*, sdk),
  │  the mods' ExeFS patches written into main, relocated, imports bound, the HLE set hooked
  ▼
image/image.bin + image.json
  │  lift (cfg, sites, edits, lift, passes, llvm): discovery; the hook sites and patches placed as mid IR edits;
  │  each function as mid IR, simplified, written as LLVM IR; units cut by compile cost
  ▼
gen/: units.txt (each lifted_*.ll unit's text made as the compile needs it), table.c, imports.c, image.c, rt/
  │  compile (build-compile): clang -O1 (hot units -O2, never-run units -O0), the host against gen/rt, the renderer;
  │  objects by key; lld
  ▼
longshot(.exe) = lifted game + host/      longshot_vk.so / longshot_vk.dll = gpu/vk, loaded by host/rx_backend.c
  │  finish: the files swapped in; assets from the romfs (texts, prompts, shader list, pipeline lists, icon)
  ▼
the game folder   ──shaders: longshot --prepare-shaders──▶ the shader store and cache/
```

Each stage is cached by exactly what makes it, and the caches outlive a builder release:

| Cache | Where | Keyed by |
|---|---|---|
| The lift | `gen/lift.key`, the lifts' store `<store>/lifts/<key>/` | the lifter's sources, the edits' data, the image, the options, the site tables, the host sources the lift reads, `main.npdm`, the guest profile |
| A lifted unit | `gen/units.txt` | the lifter, the IR options and its functions' keys (each function's instructions, labels, tables, edits, profile counts) |
| An object | the object store `<store>/compile/` | the compiler's identity, the flags, the source's content, every header it read |
| A link | `build/` | what it reads and writes |
| An asset | the work folder | exactly the romfs files and repository assets it is made from |
| The shader caches | the shader cache folder (play's: `<cache>/shaders/<translator stamp>/<driver>/`, [where things are](build.md#where-things-are); else the game folder's `cache/`), the shader store | the shader translator's stamp (its sources' tokens), the drivers and GPUs |

No path, builder version or build-wide option is in a key, so one mod, site or patch change rebuilds only what it
changed, and a new builder release reuses the object store ([the builder](builder.md#the-compile)).

### The mid IR and the hook sites

The lifter does not write C and patch it. Each guest function is built as mid IR (`builder/crates/mir`): blocks of typed
SSA values over the guest state's locations, each instruction's semantics from the Arm ARM (`crates/sem`). Every change
Longshot makes to a function is an edit of that IR, in Rust data (`crates/edits`): each [hook site](hooks.md)'s form,
placed by `crates/sites` from `game/`'s tables, the supported build's patches, and the host's entry hooks of the
SDK's functions. The function builder writes them in as it builds the function, where it knows each instruction's
place, so nothing matches lifted text. The passes then share page marks and remove the guest state's dead reads and
writes, and the LLVM writer syncs the state with the context only where it must: guest memory never aliases the CPU
state, registers are SSA values between the places that need them in memory, flags are values.

### gen/, the runtime and the host

gen/ is the contract between the lift and the compile ([the gen/ folder](builder.md#the-gen-folder)): the units and
`units.txt`, the function table (`table.c`, what `a64_lookup` searches), the import stubs (`imports.c`), the boot
constants `host/hos_main.c` reads (`image.c`, through the game module's table `rt/a64_module.c`), and the runtime in `gen/rt/`, copied from
[`builder/rt`](../../../builder/rt) with the lift ABI's fixed config (`a64_config.h`). The host is compiled with `-I gen/rt`, so the
lifted code and the host share one guest model: the context, guest memory, the page marks, the exclusive monitor, the
setjmp calls, the float helpers ([the runtime](builder.md#the-runtime)).

The host reads the game's romfs through one API, [`host/romfs.h`](../../../host/romfs.h), over the builder's index of
the player's .nup (`host/romfs_index.c`) or a romfs folder ([the romfs, read in place](builder.md#the-romfs-read-in-place)).
At its start the game opens the index beside `image.bin` and checks that the .nup it names is there and is the one it
was built from (its size and its TOC's SHA-256), or stops with `nup_moved`. Then a game's file call
(`host/nn_fs.c`) finds its file in this order:

```mermaid
flowchart TD
    call["the game opens a file of its RomFS (nn_fs.c)"] --> overlay{"HOS_FS_OVERLAY has the file?<br/>(developers)"}
    overlay -->|yes| ovfile["the overlay's file"]
    overlay -->|no| mods{"a mod has the file?<br/>(mods.c)"}
    mods -->|yes| modfile["the mod's file"]
    mods -->|no| damaged{"a texture damaged in this dump,<br/>with a whole stand-in? (game_core::fixes::damaged_files)"}
    damaged -->|yes: the stand-in| api
    damaged -->|no| api["host/romfs.h"]
    api --> where{"an index open?"}
    where -->|no| folder["the romfs folder<br/>(--romfs, or romfs beside the game)"]
    where -->|yes| entry["the file's entry in longshot_romfs.idx:<br/>its offset and size in the .nup"]
    entry -->|stored as it is| inplace["read in place from the .nup, at its offset"]
    entry -->|stored as one zstd frame| copy{"a decoded copy open or kept?"}
    copy -->|yes| reuse["that copy"]
    copy -->|no| decode["decoded whole from the .nup at its open,<br/>kept after its close (256 MB of closed copies,<br/>the least recently used let go first)"]
```

A folder of the RomFS is listed from `romfs.h` with the mods' own entries added.

### The game folder

What the build puts in it is listed in [the builder](builder.md#the-game-folder): the game and the renderer (a folder an
older builder made has them in `bin/`, which the host still reads), `image.bin`, `longshot_romfs.idx`, the
assets and the build's records. It has no `romfs` folder: the game reads the .nup in place, so the .nup must stay where
it was. What the game writes at run time goes in two subfolders, which the game side creates (`longshot-game::layout`, and
`gpu/vk/vk_paths.h`):

- `cache/`: the program cache (`longshot_programs.bin` and `.idx`), pipeline caches, this PC's pipeline state list
  (`longshot_pipeline_states.bin`) and `longshot_driver_faults.txt`. The caches are made for this translator and GPU, so
  they can be deleted. A game longshot-builder starts for a profile keeps all of them in the shared shader cache folder
  instead (`LONGSHOT_SHADER_CACHE`: `<the builder's cache>/shaders/<translator stamp>/<driver>/`, every build of that
  translator on this driver sharing it; `vk_paths.h` `cache_path`), and its `cache/` holds only what the build put
  there. Deleting the driver faults file sends the programs that crashed the driver's compiler to it again, and
  deleting the state list loses the pipelines this PC's play recorded.
- `logs/`: logs and traces. In a folder the builder organized (its image in `data/image.bin`), it is
  `diagnostics/logs/`, beside the crash records' `diagnostics/bug-reports/`; the host makes `diagnostics/` again when
  it is missing.

The programs' SPIR-V is not in `longshot_programs.bin` but in the player's **shader store** (`gpu/vk/spirv_pack.h`):
`%LOCALAPPDATA%\Longshot\shaders` on Windows, `$XDG_CACHE_HOME/longshot/shaders` (else `~/.cache/longshot/shaders`) on
Linux, in `spirv.zpack` and `spirv.zidx`. Each program's SPIR-V is kept there once, by its content, for every game folder,
as a zstd frame (level 1: about 3.7x smaller, about 70 µs a stage to read back), and a record names its place
and hash: a read gives those words or nothing, whatever is at that place now. Builds with different translators share
nearly all of it (99.6% of programs between a stable and a nightly), so a further build adds about 0.15 GB of records
instead of about 8 GB. The cache file's head names the store, and a cache of a store that is gone starts over. Deleting
the store while no game runs is safe: each game folder prepares again. A store made again is new files put in the old
ones' place, never the old ones cut short, so a game still reading them keeps them (Linux), and while one has them open
they are not replaced (Windows). Builds from before the compression keep their own `spirv.pack` and `spirv.idx` in the same
folder: neither reads or removes the other's. `longshot-builder` and the launcher keep `LONGSHOT_SHADER_STORE` for the game they start (the
shaders' preparation at the build, the launcher's Play), so the shaders are prepared in the store the game plays with.
The primary program cache records its store's id and folder in `longshot_shader_store_ref.txt`. A
game started directly with no `LONGSHOT_SHADER_STORE` can reopen that store to keep its prepared
programs. The check runs off the startup thread with a 750 ms deadline. If the store is missing,
unreadable, or too slow, the original cache and record stay intact. The game releases their lock
and uses `longshot_programs.fallback.bin` with its own index and lock. It uses the standard store
for the fallback when available and keeps SPIR-V inline otherwise. Later starts can reuse the
fallback until the original store returns. An explicit `LONGSHOT_SHADER_STORE` still selects the
store the builder or player requested. A deleted standard store is recreated, which invalidates
caches that still name its old generation.

When shader preparation opens a shared pack larger than 8 GiB, it can compact it to at most
6 GiB if no other current renderer has it open. Compaction keeps the most recently appended
blobs and verifies their hashes. Existing program caches resolve moved blobs by hash and
retranslate evicted ones as needed. Normal launches don't perform the compaction.

### The host

- **The SDK is replaced at the `nn::` boundary.** `HLE(<mangled name>)` functions in `host/` stand in for the SDK's
  OS-facing functions. The rest of the SDK (libc, `nn::util`, `nn::mem`, NVN2's front end) runs as lifted code. Any
  OS-facing import with no implementation gets a generated stub that logs its first call.
- **Memory** is one reservation of 512 GB (`host/hos.h`). The image sits at `0x80000000`, the heap grows up from 64 GB,
  and address regions grow down from 512 GB. Memory is committed when it is handed out or first touched.
- **Guest threads** run on virtual cores (`HOS_VCORES`, on by default).
- **The game's code stays in memory** (Linux). A guest thread that faults on a page of code the page cache let go waits
  for the disk with its virtual core held, and the threads behind it, the main thread among them, wait too: on a 16 GB
  PC with the game on a hard drive, frames of 100-500 ms while playing. So a host thread at nice 19
  ([`host/code_warm.c`](../../../host/code_warm.c), `HOS_CODE_WARM`) touches each cached page of the process's
  main executable's mappings every 2 s, and the kernel reclaims other memory first. It touches each run of cached pages
  with one `madvise(MADV_POPULATE_READ)` of at most 64 KB on Linux 6.10 and later (a page at a time through
  `process_vm_readv`, or `/proc/self/mem` under the game's sandbox, on older kernels, for a run that fails, or with
  `HOS_CODE_WARM_COPY=1`). Its `code:` line in the log, once a minute, says how much code it keeps, what a pass
  costs and which way it touched.
- **Game-specific hooks** are gated on the game's build ID, never matched by guest address alone. For example, MKW's
  hooks check `hos_game_is_mkw`.

### The renderer

- `host/nvn_native.c` implements NVN2 over guest memory in place: objects live wherever the game puts them. Command
  buffers record an op stream (`gpu/render/rx_nvn.h`), and queue submits hand that stream to the back end.
- `gpu/vk` replays it on Vulkan 1.3. Guest pools are imported as host memory: host pointers, or on Linux dma-bufs of
  the guest window where `/dev/udmabuf` opens and the driver takes them (NVIDIA's does not). By default a discrete
  card's buffer pools are also mirrored in VRAM and an integrated GPU's are not (`mirrors` in `device_policy.h`;
  `buffer_mirrors` On or Off overrides that on either). A pool without a mirror is read from its import itself: every
  pool where mirrors are off, and on a discrete card a pool whose mirror could not be made or was over the mirrors'
  budget (`mirror_make` in `vk_memory.cpp`). SM86 programs go
  through Eden's recompiler to SPIR-V, and mesh and task programs use `VK_EXT_mesh_shader` or a compute fallback
  (`RX_VK_MESH_SHADERS`). NVN wrote those programs for 32-lane warps. Where a compute stage can be held to 32 lanes, the
  fallback's warp is the subgroup's, and on RADV it stays the subgroup's on GCN too (RX 400/500 and Vega, 64 lanes
  only), where it compiles and draws right. On AMD's Windows driver on GCN, whose compiler took minutes over each such
  stage, and on Mesa's Intel driver, a 32-invocation stage with no warp operation in a loop has its ballots, votes and
  shuffles go through workgroup memory instead (`device_policy.h` `mesh_shared_warp`, `RX_VK_MESH_SHARED_WARP`).
  Where every task and mesh draw takes the fallback, its draws go in batches of up to 8 (`RX_VK_FALLBACK_OVERLAP`,
  [`fallback_overlap.h`](../../../gpu/vk/fallback_overlap.h)): the game's plants are many draws of a few workgroups each,
  which one after another behind their barriers left a GCN GPU idle. A batch's draws each take a slice of the one records
  area (their stages are pushed its address and a shift of their records' stride), their task stages and then their mesh
  stages run side by side behind one barrier each, and their draws follow in order. Only a direct draw whose records
  surely fit a slice, with at most 64 task workgroups, whose task and mesh stages read no image and no stage writes memory,
  joins; any other draws the batch first and goes alone, and a draw the batch took has its after-draw work (a mod's
  history blend or effects) run once, when it is drawn. Not where some mesh draws are native, nor with the fallback's warp or
  attribute counters (Mesa's Intel driver, some of AMD's Windows drivers) or the packed4 layout, nor with ray tracing on
  (its scene captures each draw's records as they are made): those draw one by one whatever the switch says. A slot's
  payload is retired, then destroyed once its last recording completed, when it is outgrown or its thread ends. On an RX 580 (RADV) in Zora's River, the switch on against off within each run: the fallback
  went from 10.3 to about 4.7 ms a frame, +14.9 % fps at 1080p and +20 % at 1440p upscaled from 1080p.
- Its threads: the game's own; a render thread that replays every command buffer (under Auto where its mode is safe,
  from 4 cores with mirrored buffer pools or on the Steam Deck's APU on Linux; otherwise the game's submitting thread
  replays); a recorder thread,
  wherever Auto's mode is safe, that makes the driver's calls for the replay and ends and submits each part it hands
  over; and a presenter thread ([threads.md](threads.md)).
- `gpu/vk` is the only renderer. Without a usable Vulkan nothing is drawn, and the log says "no renderer".
- The interface between the host and the renderer is `MkwVkHost` / `MkwVkRenderer` in
  [`gpu/vk/vk_api.h`](../../../gpu/vk/vk_api.h). Its version, `MKWVK_API_VERSION`, is a hash of that header and every
  header of the tree it includes (`game/game.h` with the settings snapshot and `game/settings_caps.h`,
  `gpu/render/rx_nvn.h`), which the builder computes and gives to the two files that compare it (`host/rx_backend.c`,
  `gpu/vk/vk_main.cpp`). Any change to those headers is a new version with no number to bump, and two changes to the
  interface never conflict on one. Both binaries are rebuilt together: the renderer takes a host of its own version
  only, so neither side checks the other's version for a member: a member of the table is used when it is set. A
  change of meaning with no change of a header (a protocol, an order of calls, a struct of `gpu/vk/ui_draw.h`) says so in a comment in `vk_api.h`,
  which makes it a new version. `scripts/replay_bench.py` builds each side's bench from that side's source tree
  (`--src-a`, `--src-b`).
- The overlays over the window's image (the mods' UI, the Insert menu's frame and page, the FPS counter) are drawn by the renderer's own painter (`gpu/vk/vk_paint.h`): a pipeline (`shaders/paint.vert`,
  `paint.frag`; another with `paint_gradient.frag` once a radial gradient is drawn) a target format, anti-aliased convex
  shapes and stb_truetype glyphs on its lists, its textures copied in on the present's own command buffer as only the
  rects that changed, its colours made the target's (linear for an sRGB view, HDR10 at the paper white, the Colour
  vision mode's correction). No UI library: the menu's pages are game-ui's ([UI's draw list](ui-draw-list.md)).
- The host publishes small samples that the renderer reads, such as the pointer (`MkwVkPointer`,
  `host/display_pointer.h`) and the frame's jitter (`MkwVkJitter`). Each sits behind a short lock of its own. The
  renderer never calls the window system for them, and no window call runs while one of those locks is held.

Why Vulkan: the game draws its detailed geometry with NVN2 task and mesh programs, which `VK_EXT_mesh_shader` runs as
they are. `VK_EXT_external_memory_host` lets the GPU use the game's pools in place instead of through copies, SPIR-V
comes straight from Eden's IR, and a program's own descriptors are one set, pushed at the draw
(`VK_KHR_push_descriptor`, `bind_descriptors` in `vk_draw.cpp`; a set from a pool where `layout_pushes` says the set
cannot be pushed). The ray tracing terms, a mod's coat and the mesh capture add a set of their own each. Nothing is bindless. The
renderer is a library of its own
(`longshot_vk.dll`, `longshot_vk.so`), loaded by `host/rx_backend.c`. Where its code comes from is in
[`gpu/PROVENANCE.md`](../../../gpu/PROVENANCE.md).

## The frame pipeline

With the render thread on (Threaded rendering, `RX_VK_ASYNC`), a frame passes through four stages. In order: the game's
threads, the render thread (`replay_thread_main` in `vk_replay.cpp`), the presenter thread if it is on, and the GPU.

Notation: `P(k)` is present k, `S(k)` is the main thread's CPU signal for frame k, and `G(k)` is when the GPU finishes
frame k.

1. The main thread and its Presentation Thread hand over frame k's submits (`submit_q`: a capture of the pages
   written, then a job). The game's queues stop at an `nvnCommandBufferWaitEvent` on an event the CPU signals, so
   nothing can be recorded yet.
2. The Presentation Thread calls the present. It is held until `S(k)`.
3. The main thread runs **the game's frame wait**: `nvnSyncWait`, with no timeout, on the previous present's fence. The
   wait ends at `G(k-1)`.
4. The main thread signals `S(k)` (`nvnEventSignal`), with a capture of what was written since the submits.
5. `P(k)` is handed over (`RX_VK_PRESENT_AFTER_SIGNAL`, on). The render thread replays jobs as they come: the submits'
   memory work, then the signal's job, which records the frame's draws in parts and submits each part when it ends: a
   part ends at the first place the game has ended its render pass from `RX_VK_PART_MIN` (120) draws on (a submission's
   first from `RX_VK_PART_FIRST`, 32), and at `RX_VK_PART_MAX` (512) at most ([threads.md](threads.md)). With **the
   frame gate** (`RX_VK_FRAME_GATE=1`, a test) it starts frame k's jobs only once `P(k)` is handed over: whole frames.
6. The present's job records the copy into the window and calls `vkQueuePresentKHR`. On Linux, NVIDIA's driver holds
   that call until the copy is done.
7. Meanwhile the game's threads build the next frame. Each readback (`nvnBufferInvalidateMappedRange`) waits for the
   part that writes its range back.

So a frame is a ring: `G(k-1)` releases the frame wait, the signal follows, the render thread records frame k, and the
GPU runs it until `G(k)`. Nothing of frame k can be recorded before `S(k)`, and `S(k)` follows the frame wait.

### The waits

| Wait | Where | Why |
|---|---|---|
| The game's frame wait | the game | It keeps the game at most one frame ahead of the GPU. It also puts each read of GPU results (the exposure meter, the culling tables) one frame after its frame, and guards the per-frame memory the game fills in turn |
| The present after the signal (`RX_VK_PRESENT_AFTER_SIGNAL`, on with the render thread) | `vk_replay.cpp` | Present k is handed over after `S(k)`, once the game has written the frame's data; at most `RX_VK_FRAME_GATE_MS` (1000) |
| The frame gate (`gate_ready`, `RX_VK_FRAME_GATE=1`, off: a test) | `vk_replay.cpp` | Whole frames: a frame's jobs start at its present. Jobs a game thread waits on go through at once (`gate_upto`), and so does any job held past `RX_VK_FRAME_GATE_MS` (1000) with no present behind it. Off, jobs replay as they come |
| One present ahead (`RX_VK_PRESENTS_AHEAD`, 1) | `vk_replay.cpp` | Present k+1 is not accepted until present k is replayed |
| The present | the driver | NVIDIA on Linux returns when the frame's GPU work is done; other drivers return at once. `RX_VK_PRESENT_THREAD=1` (off) moves the present to a thread and queue of its own |

### What does not shorten the frame

The GPU idles at the start of each frame while the render thread records, and this is a property of the design, not
something to tune away. These have all been measured and do not help:

- **Recording faster at the end of the frame.** The GPU is behind by then, so the time saved goes to the present's wait.
- **Feeding the GPU sooner at the frame's start.** The idle time moves to mid-frame instead.
- **More presents ahead, or the presenter thread alone.** Frame k+1's draws still wait for `S(k+1)`.
- **Recording ahead of the signal.** The game writes per-frame data just before every signal, so a
  frame's first part is never final early.
- **Answering the frame wait early.** The frame's last recording both reads and writes the game's memory, so the only
  earlier answer is two frames ahead, and that made shadows flicker.

The way to a shorter frame is recording the geometry passes faster, because that is where the GPU outruns the render
thread.

### What the log counts

Every 600 presents, `vk: frame overlap (600 presents)` gives the GPU's idle time and upload time per frame, measured with GPU
timestamps. It splits them into the time before the frame's first recording with a draw and the time after. A second
line, `vk: frame overlap, by place`, gives a pair for each of the 2nd to 12th recordings, so you can see where in the
frame the GPU waited (`gpu/vk/frame_overlap.h`). The `vk: frame ahead` lines count what arrived with the signal.

## Memory budget

[`gpu/vk/mem_account.h`](../../../gpu/vk/mem_account.h) is the one place where the renderer's roughly twenty memory pools
meet. Each pool reports what it holds. One log line sums them beside the driver's count, and one arbiter asks the pools
for memory back when the card is nearly full. `gpu/vk/tests/memory/mem_account.cpp` checks it.

### The budget line

The line appears every 600 presents, after `vk: memory:`, `vk: memory heaps:`, `vk: default blocks` (what VMA's own
blocks hold, by memory type), `vk: image blocks`, `vk: sparse mirror blocks` (their pool's 64 KB pages, and the pages
the driver refused it a new block for), `vk: render target images:` and `vk: VRAM:`:

```
vk: budget: VRAM <sum> of <allowed> MB (<used> MB by the driver, <unaccounted> MB unaccounted): <pool> <MB>, ...; RAM <sum> MB (the process's private memory <private> MB): <pool> <MB>, ...
```

Pools are listed largest first. Pools under 1 MB are grouped as `others`. Each pool is listed under the heap its memory
is in. On Linux, the guest memory behind `imports` is shared memory, so it is not part of the private figure.

| Pool | What it holds |
|---|---|
| `textures`, `sparse textures`, `textures in RAM` | The texture cache |
| `target pool` | Images from dead render targets, kept for the next target of the same shape |
| `dead images`, `dead buffers` | Allocations that are released but still wait for the GPU |
| `other images`, `other buffers` | Every image or buffer made through `vk_vma.cpp` that no other pool reports: upscaler and frame generation images, recording streams, the 24 MB guest page table, mesh rings |
| `blocks free` | Free space inside the allocator's blocks (the driver counts a whole block as used) |
| `mirrors`, `shadows` | VRAM copies of the game's pools, and the write-back's second copy |
| `staging` | The texture upload arenas |
| `captures`, `capture spares`, `capture staging spares`, `capture table` | Submit-time copies of guest pages, plus spares kept for reuse |
| `imports`, `retired imports`, `retired records` | Guest memory the driver has pinned for the GPU |

Capture spares are bounded by twelve buffers and their existing byte allowance
(at most 768 MB, 32 MB while Linux is reclaiming memory). A completed capture
that fits the allowance replaces spares of the most represented size first,
oldest-returned on a tie. The incoming buffer counts as a representative too,
so it can replace its own class without flushing the only spare of another
class. This lets the cached size mix follow a new area's submissions while
retaining rare large loading spares through repeated small returns. Otherwise a pool
of unsuitable sizes can reject every return of the new size and allocate it
again on every submission. Prewarm workers' byte and slot reservations remain
protected; a speculative prewarm never displaces a returned spare. Displaced
buffers are destroyed outside the spare-pool mutex, using the usual asynchronous
release path unless `RX_VK_CAP_FREE_ASYNC=0` is set.

With `RX_VK_CAP_READY` (on on Linux) the places are by size: the twelve are for the spares of 32 MB and more, and the
smaller ones have 32 of their own, within the same byte allowance. A completed capture that finds its kind's places
full replaces a spare of that kind (the most represented size among them first, as above), so a small return never
lets a large spare go for a place; one that finds the bytes short replaces any spare, as above. With
`RX_VK_CAP_ARENA_MB`, an arena buffer goes to the capture free thread when
retired. Its space in the arena becomes reusable once the worker destroys the
buffer. Set `RX_VK_CAP_FREE_ASYNC=0` to destroy the buffer and return its space
synchronously on the retiring thread.

`unaccounted` is the driver's count less the VRAM sum. It is the memory the renderer did not allocate itself: the
swapchain, the driver's pipelines and its own objects, memory the upscaler libraries allocate internally, two small
buffers made outside the allocator, plus a few tens of MB of timing noise. It reads `n/a` without
`VK_EXT_memory_budget`.

### The arbiter

At every eviction pass (every 10 presents), the arbiter compares `pressure` (the driver's count less the free space the
textures could still take) against two thresholds:

| Level | Trigger |
|---|---|
| 1 | `pressure` past 90% of the driver's allowance |
| 2 | the driver's count itself past 97% of the allowance |

At level 1 or 2, the pools that keep memory only for reuse are asked in order, until the excess is covered:

1. `capture spares`: trimmed to 32 MB (`cap_free_trim`). This happens only where the spares are device memory, as on an
   integrated GPU.
2. `staging`: idle VRAM arenas are released at the next present.
3. `blocks free`: compaction runs at the next present.
4. `target pool`: `pool_trim`, keeping half its cap at level 1 and nothing at level 2.

Steps 1 to 3 run once each time the level rises, and memory counts as calm again after 60 looks in a row at level 0.
Without that rule, a pool that is costly to remake would be freed and remade every pass. What the pools return comes
off the 90% rule's excess, not the 97% rule's. Mirrors, shadows, imports and captures in use are never
asked. Mirrors keep their own budget instead (`gpu/vk/mirror_budget.h`). Each return is logged as
`vk: budget: gave back`.

What the pools leave comes off the texture cache's budget. Within the allowance that budget never falls below a floor
(`gpu/vk/vram_compact.h`: 1800 MB on a card the driver allows under 8 GB, a quarter of the allowance above, and on the
smaller cards a floor that rises with an idle card up to half the allowance), so a full card does not evict the textures
in use one pass after another. Past the allowance there is no floor (`floor_within`): the driver pages VRAM out to system
memory there, and only the textures used in the last 60 presents stay.

Below 60 fps, the compaction hold's three-second and reserve's ten-second waits, and the keep time for GPU-drawn
textures, go by each texture's own time since it was last used (`vram_compact::AgeClock`, marked at each look at the
budget; presents slower than 2 fps count as at 2 fps). The eviction's own wait stays 60 presents, and a texture the GPU
drew is kept at least 120, since the game samples some textures at intervals measured in frames.
`RX_VK_EVICT_BY_PRESENTS=1` keeps every wait in presents; at 60 fps or above they are the same either way.

A texture the GPU drew that an eviction lets go is written back into the game's memory first, since its image holds the
only copy of its texels. Its copies go into the present's uploads and nothing waits for them: the texture stays in the
cache, *retiring*, its bytes counted as already gone, until a later present finds the GPU past the copies. Then its
texels go into its memory and it is destroyed. The game may be using that memory for something else by then, its threads
storing as the texels go in: a page the CPU wrote since the drawing keeps the CPU's bytes, known by its stamp, its write
mark or a capture not taken yet, asked right before the page is written and again right after, and the texels go in by
compare-and-swap, 16 bytes at a time (`memory_publish`, `gpu/vk/guarded_write.h`). A mark can be older than the drawing:
one the replay's collection set again on a page no capture has scanned yet, or the renderer's own. Those have a value of
their own (`MkwVkHost.mark_older`), which any store of the game's replaces: an eviction leaves such a page alone, while a
texture written back because the game is about to read it goes in, unless the mark is a store's that was found after the
drawing was recorded, and until the next capture takes the mark. Host code that writes more than a page of guest memory
for the game marks it before its first byte as well as after its last (`hos_writing`, `host/hos.h`;
`host_sys::mem::writing` in Rust): a file's read takes milliseconds, and until its mark the memory would look unused. (The
cloth's particles, moved in place, are marked after only.) A stack's stores never mark, so its pages are marked when the game
hands it over (`hos_thread_create`, `InitializeFiber`). One used, drawn into or
finalized while retiring is live again, and one drawn over by another image since is not written back
(`gpu/vk/evict_retire.h`). Guest pages unmapped or remapped under a retiring texture (`vmap_changing`) write it back
into the old mapping at once and make it live again; its pending write-back is dropped, since it would land in the new
mapping. `RX_VK_EVICT_WRITEBACK_WAIT=1` waits for the write-backs in the eviction pass instead, as
before; that wait drained the queue and made a 320 ms frame on an RX 580.

### Each heap's budget

The allowance above is the sum over the device-local heaps, and one heap can be full while the sum has room. A card
without resizable BAR, and an AMD APU on Windows, has a second device-local heap of 256 MB that the CPU can write: the
window of VRAM (or of the UMA carve-out) behind the BAR. VMA puts a host-visible buffer the GPU reads there, the staging
arenas among them. On a Legion Go (8 GB UMA) a save load's staging took that heap to 252-277 MB of the 243 MB AMD's
driver allows while VRAM as a whole stood at 1.9 of 7.8 GB, and the driver refused every submit after
(`vk: submit ... failed (-2)`, VK_ERROR_OUT_OF_DEVICE_MEMORY): a black screen with the sound going on (#1879).

- `create_buffer` makes a host-visible buffer within its heap's budget first, so VMA takes the next memory type the
  buffer can use (system memory) when that heap is full, and makes it as before where no heap has room
  (`RX_VK_BUFFER_BUDGET=0`: as before). The `vk: memory heaps:` line shows each heap's use and budget.
- A submit the driver refuses for want of memory is made again, up to three tries, after the GPU's earlier work has
  finished, and the next present frees the idle staging arenas and the image reaper's queue, and trims the capture
  spares to 32 MB once a run of refusals (`gpu/vk/submit_retry.h`, `vk_replay.cpp`'s `submit_or_retry`;
  `RX_VK_SUBMIT_RETRY=0`: dropped, as before).
  For 10 s after a refusal, the last try's too, the system heap counts as past its watermark (`retired_give_back.h`
  `kRefusedHoldMs`): imports outside every game pool and retired ones wait only their short wait, and no capture spare
  is made ahead or kept from a worker. With `RX_VK_SUBMIT_RETRY=0` nothing of this happens.
  Nothing is destroyed under the queue's lock. `RX_VK_TEST_SUBMIT_REFUSE=<n>` refuses the first try of every n-th
  submit, so any card plays the path.
  The window's copy of a present is never dropped: its command buffer also holds the overlays' uploads, output images'
  first layouts and pop-out reads. Refused on every try (or once with `RX_VK_SUBMIT_RETRY=0`), the game ends with a
  report (`present_image_with_trial`).

## The memory check

`RX_VK_MEM_CHECK=1` counts breaks of the memory-sync rules. It never changes what the renderer does, and with it unset
each hook costs one flag test. It logs the first eight cases of each kind
and a summary every 600 submits (`vk: mem check`). Counts are totals since the start.

The renderer keeps several copies of each guest page: the pages captured at each submit, the VRAM mirrors, and the
write-back shadows. Most flashes and stale frames have come from two of those tables disagreeing, and the check tells
you which rule broke and on which page.

| Counter | Rule |
|---|---|
| `take_open`, `collect_open` | A capture is taken, and written pages are collected, only between recordings |
| `seq_mismatch` | Each submission takes the capture its own submit made (`takes not paired` counts paths the check does not cover) |
| `live reads` | Nothing the replay reads comes from live guest memory ([rule 2](#rules-from-mkw)), broken down by why no capture had the page. It counts only the pages a mirror sync copies, on every GPU. A replay read that finds no capture for its page (`memory_read_as_submitted`, `vk_memory.cpp`) takes the live page without being counted here, and what the GPU reads from a pool without a mirror is not seen here either |
| `gen_back` | The 64-bit page generation counter only goes up |
| `sync_over_gpu`, `sync_over_gpu_only` | Candidates only: a mirror sync copied over a page the GPU wrote. The check reads the page back. `replaced` means a word went back to its previous value, which is either a loss or the CPU resetting a counter, and the bytes cannot tell those apart. `on a page no CPU write made dirty` is the certain part: a real loss |
| `pages late at the replay` | Not a break. These are pages the replay found late (`RX_VK_LATE_AT_REPLAY`, on). Use `=0` to A/B against the behaviour without it |
| `by a part done at the capture` | The `sync_over_gpu` candidates that `RX_VK_LATE_BY_PART` (on) did not call late: the part that wrote the page back was done when the capture was made, so its copy holds the GPU's words. `replaced` beside it counts those whose words went back anyway, the rule's to answer for (or a counter reset, as above). Use `=0` to A/B |

The rules and counters are in [`gpu/vk/mem_check.h`](../../../gpu/vk/mem_check.h), which has no Vulkan in it and is
driven by `gpu/vk/tests/memory/mem_check.cpp`. The hooks are in `vk_memory.cpp` (`memory_capture_submit`, `memory_take_capture`,
`mirror_sync`) and `vk_replay.cpp` (`submit_q`, `submit_memory_work`).

The check has blind spots:

- A GPU write of more than 64 MB in one binding is tracked as a range, so every page in it counts as written.
- With `RX_VK_CAPTURE_WAIT=0`, every page the GPU ever wrote is a candidate.
- Host writes that carry no write mark are not covered. `host/tests/memory/guest_writes.cpp` holds those to the rule by
  their source text instead.

## Device policy

[`gpu/vk/device_policy.h`](../../../gpu/vk/device_policy.h) is where the renderer decides by the PC: the GPU's vendor and
driver, VRAM, RAM, CPU count and OS. `gpu/vk/tests/device/device_policy.cpp` runs every rule on made-up PCs.

- **`DeviceFacts`** is what `create_device` (`vk_main.cpp`) learns once, before the device is made. Rules ask the
  facts (including `arch()` / `arch_name()` from [`gpu/vk/gpu_arch.h`](../../../gpu/vk/gpu_arch.h), plus `rdna1()`..`rdna4()`
  and `amd_win()`), never Vulkan.
- **`device_policy(facts)`** gives each rule's default for this PC.
- **`device_policy_settings(policy, facts, settings)`** applies the developer mod's hidden settings over them, then
  **`device_policy_env(policy, facts, get)`** the three switches still over them; both record which fields they set. The
  result is `dev.policy`.

Each field's comment says **read** (its site uses `dev.policy`) or **site** (its site still decides with its own
switch, and the header only mirrors the rule for the log and the test). Sizes that depend on the driver's allowance are
computed in `policy_rule`, and each site calls the rule again at its first use.

The program cache's stamp covers `vk_shader.cpp`, `vk_bank.cpp`, `vk_state.h`, `eden/`, `sirit/` and `compat/`
(`builder/crates/build-compile/src/generated/shader_stamp.rs`). `device_policy.h` is not in the stamp, so every field `vk_shader.cpp` reads must be folded
into `translator_stamp`. The test fails if one is not.

### How settings and switches are read

`device_policy_settings` reads the system/developer mod's hidden settings over the defaults, once as the run starts
(`settings_start()`): a yes/no rule is a choice, `Auto` (the PC's default), `Off` or `On`; `fsr4_tune` and
`position_invariant` only turn their rule off. A number is `0` (Auto) or its value, held to the field's range. A run sets
one with `LONGSHOT_SET=system/developer:<key>=<value>` ([the gone switches](switches.md#the-gone-switches) lists them).

`device_policy_env` reads the three that stay switches (`RX_VK_ASTC_CPU`, `RX_VK_QUEUE_PRIORITY`, `RX_VK_EQ_BIAS`) by one
rule:

- **Yes/no:** unset or empty gives the default. `0`, `false`, `off` or `no` turns it off (any case, surrounding spaces
  ignored). Any other value turns it on.
- **Number:** `RX_VK_EQ_BIAS` takes digits with at most one decimal point, 0 to 65536; `RX_VK_QUEUE_PRIORITY` a level's
  name or an off word. Anything else is ignored, the default stays, and the log says so.

`RX_VK_WARP64` and `RX_VK_FRAG_SHUFFLE_FALLBACK` keep their own parsing in `make_profile`.

### The log

After `vk: driver:`, six `vk: policy:` lines appear: the facts, the driver fixes, what the card can do and what was
measured, sizes by the allowance, auto settings and threads, and finally the settings and switches. A `*` after a value
means a setting or a switch set it, and the last line names them along with any ignored values. A field still decided at its site
shows only its default.

### Adding or changing a rule

1. Write the rule in `device_policy()` as a test of the facts. Test the **driver** (`driver_id`) when the cause is a
   driver's code, and the vendor only when it is the hardware. Add a version bound when a report names the driver that
   fixed it. The field's comment says which PCs it applies to, why, the issue, the driver version and the switch.
2. If you need a fact the struct lacks, add it to `DeviceFacts` and fill it in `create_device`.
3. If the rule needs a way to force it for an A/B, give it a hidden setting of the developer mod (`game/mods/developer`,
   `hidden = true`, `abi = ["renderer"]`, `restart = true`), read it in `device_policy_settings` and give it an `Sw`
   value. Prefer a default that is right for every PC over a new setting.
4. Make the site read `dev.policy`, not Vulkan, the vendor ID or the environment.
5. Add the field to `gpu/vk/tests/device/device_policy.cpp` (`kBools` or `kNums`), with its value on every made-up PC (`kPcs`) and a
   case for its setting (`kSettings`).
6. If the rule changes what a GPU gets, say which GPUs and how in the pull request.
7. If the rule is for Metal's drivers alone (MoltenVK, KosmicKrisp) and no switch or setting turns it on elsewhere, its sites
   in the hot paths also test `kMacPaths` ([`gpu/vk/mac_paths.h`](../../../gpu/vk/mac_paths.h)): false off Apple, so the
   compiler leaves that code out of the Windows and Linux builds. A check that runs such a path off Apple builds with
   `LS_MAC_PATHS=1`.

Some rules are keyed on a fact that may be the wrong one, and settling each needs a run on that hardware:

- **The native float add list** (`native_fadd_listed`).
- **Intel vendor rules** (the equal-depth margin, the part split before a draw, the uniform snapshot). These also catch
  Mesa's Intel driver.
- **"NVIDIA" rules.** These also catch NVK.
- **`mesh_no_optimizer`** on RDNA 3 and 4.
- **Small-card sizes**, such as the mirrors' third of VRAM on a 4 GB card.
- **The worker counts' thresholds.**

## Rules from MKW

These rules come from mkw-recomp. The code that keeps each one carries a `// doc:` comment pointing here, so
read the rule before you simplify that code.

1. **Cross-queue `nvnCommandBufferWaitEvent` is honoured.** The game's queues hand stages back and forth with events,
   and replaying them in arrival order on one Vulkan queue causes flashes. `submit_job` (`vk_replay.cpp`) replays each
   submission as far as its waits allow, keeping state per queue. A stopped queue's submits still do their memory work
   in submit order and run later, when what they wait on is signalled.
2. **Nothing the replay reads comes from live guest memory.** Games write per-frame data ahead of the GPU. Every read
   comes from submit-time captures, and pools up to `capture_pool_mb` (64) are captured from their creation, not
   from their first GPU use (`vk_memory.cpp`). Check: `live reads` in the [memory check](#the-memory-check) stays near 0.
   That counter sees only the syncs into the mirrors: a replay read that finds no capture for its page falls back to
   the live page (`memory_read_as_submitted`) without being counted, so a near-0 count does not prove the rule for
   those reads. The rule covers what the renderer copies: the syncs into the mirrors and the uploads. A pool without a
   mirror (by default every pool of an integrated GPU, `!f.discrete()`; every pool with `buffer_mirrors=Off`; on a
   discrete card a pool whose mirror could not be made or was over budget) is read by the GPU itself as it runs the frame,
   by when the game may have written the next frame's data over them. For that, uniform buffers are copied as
   submitted by default on Intel alone (`ub_snapshot` in `device_policy.h` and its row, `ub_snapshot_wanted` in
   `vk_draw.cpp`; a range the GPU wrote earlier stays bound in place even there, where it can be). AMD's APUs, the
   Steam Deck's among them, bind their uniform buffers in place by default, copying a range that cannot be bound
   (unaligned, or outside the pools), one the command stream itself updated (`ub_overlay`) and one a mod's program hook
   patches (`program_hooks.h`) as on every GPU, and the check above cannot see what the GPU reads in place.
3. **Texture and sampler registrations are queued in order with the submits** (`register_texture_queued`), never
   applied out of band. Applied at once, a frame being replayed would sample the next frames' render targets, which
   have another size.
4. **GPU timestamps drive dynamic resolution.** Counter reports (`NOP_REPORT_COUNTER`, `vk_replay.cpp`) give the time
   since the frame's present, scaled by `RX_VK_TS_SCALE` (0.1), in the 19.2 MHz counter ticks the game reads. The game's
   resolution controller has to settle where the PC can actually keep up. If the controller read the replay's real
   clock, it would see the replay's lag instead of GPU time and drop to its floor. Check: the render size it picks over
   time.
5. **Clears after draws, and draws that sample a target their pass already wrote (or write a target an earlier draw of
   the pass sampled), get passes of their own** (`clear_after_draws`, `draw_hazards` in `vk_draw.cpp`). Within one pass
   the GPU orders attachment writes only with each other, not with texture reads. A draw that samples a target it
   writes itself stays in the pass.
6. **2D views of 3D textures need `VK_EXT_image_2d_view_of_3d`.** Without the extension, such a sample gets no view.
7. **The CPU saturates first.** The game's threads, the replay, captures and pipeline compiles share the cores, and
   extra helper threads have lowered fps before. Measure thread counts (`HOS_THREAD_TIMES`, `HOS_SAMPLE`); never raise
   them by default (`RX_VK_CAPTURE_THREADS`).

## Frame generation's presents

These rules apply to a fixed frame generation multiplier, and to Auto where it runs DLSS FG at one
([Auto by DLSS FG](upscalers.md#auto-by-dlss-fg)). Breaking any of them looks as if frame generation were off:
the FPS counter and the display thread's counts say the frames were made on time, but the screen shows the game's
frame rate. `gpu/vk/tests/framegen/framegen_fixed_pace.cpp` runs the timing functions through a model of the display loop.

1. **Frame pacing is measured on the screen, not in the log.** The display thread's `shown on time` and `shown apart`
   counts measure its present calls, and a present can still wait for the GPU after the call. Use PresentMon's
   `DisplayedTime` (the share under 2 ms, p10 to p90). To find where a frame waited, compare `DisplayLatency` against
   `CPUBusy` and `GPULatency` + `GPUTime`. The method is in the
   [measure skill](../../../.claude/skills/measure/SKILL.md).
2. **A set is shown on the game's timeline, in every present mode** (`fixed_on_timeline`, `fixed_dues`, `pace_lead`
   in `vk_framegen.cpp`), whatever the Frame pacing setting says.
   - Under immediate (V-Sync Off), a set presented as it arrives shows almost only the game's frame.
   - Spacing a set's frames evenly makes the motion stutter as much as the game's frame times vary.
   - Under FIFO, a frame goes at its time but no sooner than a refresh after the frame before (`fifo_slot`).
   - The game's timeline is the game's thread's presents (`fixed_clock`, the time `present` in `vk_replay.cpp` was
     called), not the render thread's hand-over of the frame. The hand-over comes after the main thread's signal and the
     frame's replay, a few milliseconds later and several times less even, and the screen follows whichever the set's
     times are taken from. So the presents give the intervals and the hand-over's lag after them, smoothed, the phase:
     the GPU's delay (rule 3) then takes up only how much the lag varies, and stays under a game frame even when the lag
     is near one. A set whose present is not known is put at its hand-over, the lag kept.
   - That holds while the game runs at its cap. Below it, the game's thread waits in its present: for the main thread's
     signal that the frame's data is written, then for room in the render thread's queue. Each present then comes the
     game's own work after the present before let it go, and sets placed on them take in how both vary. `fixed_clock`
     smooths how long the thread waited in its present (`game_wait`, from the present's time to its job in the queue,
     taken in `enqueue`): over 1 ms the sets are at their hand-over, under 0.5 ms they go back on the presents. Without
     the render thread (`RX_VK_ASYNC=0`) no wait is taken and the sets stay on the presents.
     `RX_VK_FG_GAME_CLOCK=0` takes the times from the hand-over for an A/B.
   - `RX_VK_FG_TIMELINE=0` turns this off for an A/B.
3. **The GPU's delay is fed back only from sets taken as they came** (`pace_delay`, and `as_came` in `display_main`).
   A set that was late for another reason (no free swapchain image, the display thread busy) would raise the delay by
   its own lateness. That pushes the next set's copies later still, and at 4x the delay grows to a whole game frame.
   Nor from a set after a long game frame, on the game's timeline or in the hand-overs (`pace_feeds`): it came early or
   late by that frame, not by the GPU.
4. **A set presented ahead needs a frame slot for every frame of both sets in flight, plus two sets' spare swapchain
   images** (`present_slots_for` in `vk_replay.cpp`; `create_swapchain` in `vk_main.cpp`; `present_ahead_wanted`).
   - Each present waits for the copy last made in its slot. With fewer slots, a set's copies wait behind each other, or
     behind the shown set's copies and all the game work queued before them.
   - Under FIFO, a set too big for the chain to hold, or a display whose refresh is unknown, gets one set's spare images
     and frame slots, not two: the frames then go out as they come, and two sets would only deepen FIFO's queue.
   - The slot count is `dev.swap_slots`, at most `kPresentSlotsMax` (8). `RX_VK_FG_TIMELINE=0` keeps 3 slots.
   - An app may hold only imageCount - minImageCount acquired images, so the next set's copies go out as images come
     free (`copy_up_to`), never all-or-nothing.
   - Whatever a copy reads must live through `kPresentSlotsMax` presents after it: the overlays' staging buffers and
     old textures (`kFramesLater` in `vk_paint.cpp`), and the painter's vertex buffers (`kRing`).
5. **A present waits on the queue it is made on.** On the replay's graphics queue it waits behind the game's next
   frame. A compute family's queue runs beside it and gives far more even frames (the Debug tab's Present queue row, `present_queue`,
   `create_device`). It is **off by default on every PC**, because with frame generation it lost the device on
   an RTX 5080 and gave an RTX 4090 a black screen. The cause has not been found.
6. **Under FIFO the made frames do not queue** (`fifo_catch_up` and `fifo_pick` in `vk_framegen.cpp`;
   `fifo_min_interval_us` in `vk_reflex.cpp`). FIFO shows one frame per refresh. Once the game's rate times the
   multiplier passes the refresh, the sets would queue, hold the game back and show each game frame later and later.
   - FIFO's catch-up keeps the most frames of a set that still let its game frame (its last) appear within a refresh
     of its time. The frames left out are spread evenly over the set (6x with 3 shown: the 2nd, 4th and 6th), and their
     copies are never made.
   - At most all made frames but one are left out, so 2x keeps its made frame.
   - A set on the game's presents whose game frame was due before the render thread handed it over (its lag past the
     smoothed one by more than the set's lead and the GPU's delay, as with a present held in the replay) is measured
     from where its hand-over puts that frame, as with `RX_VK_FG_GAME_CLOCK=0`. Its frames cannot be shown sooner, and
     measured from a time already past it left all its made frames out but one.
   - The GPU's delay is still fed back against the set's first frame.
   - `RX_VK_FG_FIFO_CAP=1` (off) uses Reflex to cap the game at the multiplier's share of refresh − refresh²/3600.
     This suits G-SYNC and FreeSync displays only: on a fixed-refresh display it leaves refreshes without a new frame.

## Rules for resources and presentation

Each line below is enforced by a game-free check under `tests/` ([run the checks](../developing.md#run-the-checks)).

- **CPU reads of GPU-written mapped memory** take three steps: a copy-to-host-read barrier
  (`capture_host_read_barrier`), a wait on the owning fence or timeline value, and `invalidate_mapped` before the read.
  This covers screenshots, frame dumps and frame-log slots.
- **CPU writes to mapped memory are flushed before GPU use:** texture staging slices (aligned to
  `nonCoherentAtomSize`), UI texture uploads, and each recording's streams. Mapped memory need not be coherent.
- **Per-frame constants live in the recording's upload stream** (FSR's included), never in a ring sized by CPU frames.
- **Release on the GPU timeline, not by present count.** Anything retired waits for `vk_retirement_value()`. This
  covers FSR images from an old size and retired samplers.
- **A failed creation is never cached as a handle.** Samplers, image views and texel buffer views retry, at most once
  per present (or texture frame) per key. An object is published only when it is complete: frame generation's
  pipelines and images, recording streams and descriptor pools, and imports (`vkBindBufferMemory` is checked).
- **Samplers stay under `maxSamplerAllocationCount`.** One sampler is kept per distinct create info, and from 3/4 of
  the room the least recently used one is retired (`sampler_room` in `vk_draw.cpp`). `bind_descriptors` refuses a
  draw with a failed sampler and never substitutes another filter.
- **Texel buffer views** are keyed by the imported `VkBuffer`, not by guest address, and are released before their
  buffer (`destroy_import_buffer`).
- **`VK_ERROR_DEVICE_LOST` is terminal everywhere,** presentation included. `device_lost()` writes its report, then
  `replay_fatal()` flushes the log and exits.
- **A failed swapchain replacement still retires the old chain.** It is dropped, and the next present recreates the
  chain before acquiring. Reflex checks the swapchain generation before it marks a frame.
- **Files are written to a temporary and replaced atomically:** PNGs and the pipeline caches. The pipeline caches are
  read and written through file mappings, never a cache-sized buffer.
- **Presentation geometry** lives in `vk_present_rect.h`. A crop is clipped by `present_source_rect`, and an empty
  crop gets a black clear. The host's aspect describes the picture after the crop.
- **Temporal history is reset in the same frame when camera reprojection fails.** This applies to every upscaler path
  and to frame interpolation.
- **Float colour outputs are kept finite** (`GuardFragmentOutputs`, `RX_VK_NAN_GUARD`). A single NaN spreads through
  the bloom to the whole picture.
- **Fog and exposure come from the game's own values.** No Longshot factor scales them.
- **A program the driver's compiler faulted on is never sent to that driver again**, in this run or later ones
  (`gpu/vk/driver_faults.h`, `RX_VK_DRIVER_FAULTS`).
- **The renderer's own compute pipelines are asked again without the optimizer** when the driver refuses the optimized
  build (`extern_guarded_compute`; `texture_compute_pipeline` for the texture pipelines and the upscale helpers, through
  the pipeline cache). Intel's Windows driver on the Arc A-series answered `VK_ERROR_UNKNOWN` for optimized builds it made
  without the optimizer, and the GPU ASTC decoder was lost to it: every ASTC texture decoded on the CPU (#1874).
- **Render conditions read reports from earlier in the same stream**, so they cannot be resolved at record time.
- **Mesh compute fallback pipelines** use a static vertex stride. Binding one invalidates dynamic strides, so the draw
  path drops both vertex-bind skip caches at that bind.

## Mod UI in the renderer

Script mods describe their UI with `longshot/ui`; the game side keeps each mod's tree, checked whole at each batch
(`game/crates/api` `services::ui`, `game/crates/ui`'s shadow). Its UI thread lays out and paints the trees into a draw
list each present (`game/crates/ui`, `game/crates/longshot-game` `ui.rs`), and the renderer (`gpu/vk/vk_ui.cpp`) only
uploads the atlas pages and images that changed and draws the list on the renderer's painter (`gpu/vk/vk_paint.h`:
pipelines of its own, `shaders/paint.vert` with `paint.frag` and `paint_gradient.frag`) in the overlays' frame, over the
game and under the Insert menu. The list is a contract a second renderer can implement: [UI's draw
list](ui-draw-list.md). The channel, its caps and its elements are [game/DESIGN.md](../../../game/DESIGN.md) ("The mods'
UI in Rust"). These rules keep the threads apart and the game untouched when no mod has a UI.

1. **The renderer reads one frame that never changes.** Once a present, on the thread that presents, `ui_tick` hands
   the input over and takes the frame back (`MkwVkHost.ui_present`, version 64: `game/game.h` `game_ui_present`); the
   frame is the host's until the next call, and no pointer into it is kept past that call. The Mods tab is a mod's UI
   too (the mods-tab system mod, over `longshot/mods-host`).
2. **Nothing without a mod UI.** With no mod that has mounted anything the frame is empty: nothing is uploaded or drawn,
   and nothing of the UI service is made before a mod's first commit (gate 5, [parity-gates.md](parity-gates.md)).
3. **A focused mod window holds the game's input back as the menu does, and the menu stays on top.** While the last
   frame says a window has the focus (`MKW_UI_OUT_FOCUS`, unless it passes the input on: `ui_captures_input`), its
   keys are the window's: the menu, which reads its own keys before UI takes the rest (`MkwVkHost.ui_begin`, then
   `take_key_press`), leaves Esc to a window with the focus, so Esc closes the window instead of opening the menu. F1, Insert and the controller's
   menu button still open the menu, which then has every input, and draws over the mods' HUD and windows.
4. **The renderer never changes a mod's value.** It hands the player's input over; the game side's widgets decide, and
   the mod hears their events at its next frame.
5. **The World roots' depth test never waits, and costs nothing without a World root.** The thread that presents publishes
   the World roots it draws that ask for it (`vk_ui.cpp` `occlusion_tick`, `world_depth_publish`). At the frame's
   gameplay upscale, where the scene's depth is whole (`vk_draw.cpp` `world_depth_at`, before any upscaler takes the
   dispatch; `vk_temporal.cpp` `temporal_world_depth`, with the camera `temporal_note_scene_draw` took, engine or not),
   the recording copies five depth texels around each root's point into a small mapped buffer (`vk_world_depth.cpp`). A
   later present reads that copy only once `vk_timeline_completed()` has passed the recording's value. If every copy is
   still in flight, the frame goes untested: no fence or timeline wait is added anywhere. Each tap's depth goes back to a
   distance through the scene's own projection (`world_depth.h`; `fsr3_math.h`'s model), and the share hidden fades or
   hides the root as it is drawn. With no World root that asks, each place that would test is one relaxed load
   (`world_depth_wanted`). `gpu/vk/tests/world/world_depth.cpp` checks this. A root of `occlude="depth"` drawn in the scene is not
   tested here: the world layer tests each of its pixels ([the world layer](#the-world-layer), rule 7).
6. **A mod's pictures are data the game side decodes, never work of the render thread's.** A mod's PNG is read and
   decoded by the game side on a thread of its own and capped (`services::images`, the `lsmod-images` thread); the
   renderer copies an image into a texture once, by its id, through the painter's texture path (`gpu/vk/vk_paint.cpp`
   `user_texture`), and gives it back when the frame drops it. With no mod image there is no decoding thread.

## Texture packs replace at upload

How a texture pack's image takes a game texture's place (the Modding API spec's 6.3, spike S5; a pack's author reads
[docs/modding/textures.md](../../modding/textures.md)). The rules live in `gpu/vk/texture_pack.h` (no Vulkan, tested by
`gpu/vk/tests/texture/texture_pack.cpp`); `gpu/vk/vk_texture.cpp`'s `pack_*` functions and the game side's `game/crates/longshot-game`
`textures.rs` (through `game/game.h`'s `game_texture_replacement*`) follow them.

1. **A texture is known by its bytes, never by its address.** The renderer's texture is a GPU address and a descriptor, and
   the game moves its textures (the game side's texture compaction), so nothing else names it. For each texture a pack
   replaces, the game side gives the renderer its data's size, signature and full hash in the file the game is served
   (`GameTextureReplacement`), worked out by `game_init` before the renderer starts, and again on a thread of its own when
   a pack is switched, added, removed or edited while the game runs (rule 8). The game side
   (`api::textures::start`, the rules in `content::textures`) names a pack's images from the texture index,
   `modcache/texture_index.txt`, made once from the player's own RomFS (each `.bntx.zs` file's header, made again when
   the game's build, the texture files or their sizes change), and keeps each replaced texture's numbers in
   `modcache/texture_hashes.txt`, for the game's build, by its served file's source, size and time, so a later start
   reads only what changed.
2. **Two stages, and the second only on a candidate.** At a texture's first whole upload, for each replaced size equal to the
   storage's or up to `kSlack` (256 KB) below it, the shape-free `texture_ahead::signature` (eight runs of 64 bytes, read where
   they are); only when one matches, the full XXH64 over that size as `astc_reuse::Hasher` makes it. An ASTC texture's
   `blocks_hash`, made at every first whole upload already (`reuse_upload`, through `blocks_hash_memoized`), is that hash when
   the sizes are equal. Other formats are hashed only while a pack is on.
3. **The override is a separate image, for sampling only.** The game's image is uploaded as always; the pack's image (any
   size, its own full chain of levels made by blits, RGBA8 viewed as UNORM or sRGB as the game's view is) is used by
   `texture_view(..., ViewUse::Sample)` for a view of the whole texture (every level from the first, one 2D layer) in a
   normalized format of up to 10 bits a channel (the 8-bit ones, the 5-6-5, 5-5-5-1, 4-4-4-4 and 10-10-10-2 packings, BC1 to
   BC5 and BC7, ASTC). Its swizzle is the game's from the descriptor and the view, before what the game's own image needs for
   its storage (the 5-5-5 formats' R and B swap): the pack's image is plain RGBA. A channel the game's format lacks reads as
   it would there (G and B zero, A one: an R8 or BC4 texture's replacement gives red alone). Copies, render passes, storage
   views and views of some levels keep the game's image, so the game's content is never lost and nothing the game reads back
   changes. A shader's texel fetch through a sampled view cannot be told from a sample there: it reads the pack's image at
   the game's coordinates (a limit; textures loaded from `.bntx` files are sampled).
4. **The override follows the texture's bytes.** `texture_written` (the GPU rendered, copied or stored into it) takes it
   away. An upload after the first (the CPU wrote the storage, a page it shares was written, the game made a texture again in
   storage it used before) looks the texture up again: the override stays with the same bytes, goes with others, and comes
   with another replaced texture's. When it comes or goes, or an image becomes ready, the draws' resolved views go stale by
   `texture_pack_generation`: `texture_view_of`'s cache checks it on every hit (after `RX_VK_EXACT_STALE`'s path, which keeps
   a view through another texture's going, never through this), and so does the descriptor reuse (`DescBound::pgen`). Not
   `destroy_gen`, which the upscalers read as a texture gone. A view still resolved to an image let go would sample freed
   memory.
5. **The game's thread never waits for a pack, and a pack's images are in the budget.** Images are decoded by the game side
   (`game_texture_replacement_image`, size capped at `GAME_TEXTURE_PACK_MAX_SIDE` and the device's largest 2D image) on the
   renderer's `lsmod-texdec` thread; until one is ready its textures sample their own image. At most `kPackFrameBytes`
   (64 MB) of them go to the GPU a frame, the rest the next. One image serves every texture with those bytes; while held its
   bytes count in the texture cache's (`total_bytes`), and the ones no texture uses are kept up to `kPackKeep` (512 MB), then
   let go oldest first, once the GPU is done with them. The pack image's layout change, copy and blits go on the upload
   command buffer, submitted before the recording that samples it.
6. **No pack, nothing runs.** With `game_texture_replacements_generation()` at 0 (no pack has replaced a texture in
   this run) nothing is listed or hashed beyond what the ASTC reuse does and no thread is made; the renderer reads that
   one number each frame. `RX_VK_TEX_PACKS=0` draws the game's own textures with packs on, for an A/B.
7. **Unverified (S5): the uploaded storage is the BRTI's data byte for byte**, including the padding of its levels. The check
   is one game run, twice: `RX_VK_LOG_TEX_HASH=1` in one area (each first whole upload's L.size, full hash and signature;
   with a pack on, also over the replaced sizes the slack reaches), written to `logs/longshot_texture_hashes.txt`, never to
   the log (the lines are hashes of the game's data, and the log goes into crash reports and the Bug report); copy that file
   aside after each run and compare it with the game files' index. No tool reads the file yet (the C era's `nx2/texture_index.py --check-log` is not in this tree): compare its
   sizes and hashes with those of `modcache/texture_hashes.txt` by hand.

The renderer also exports `mkwvk_texture_decode` (`gpu/vk/texture_decode.cpp`, looked up by name by `host/rx_backend.c` when
the back end loads, given to the game side as `hos_texture_decode`): level 0 of a BNTX texture made RGBA8 on the CPU for an
upscale recipe's job, by texdecode's block-linear and ASTC decoders and its own BC1 to BC5 and BC7 ones (`gpu/vk/tests/texture/texture_decode.cpp`).
8. **The packs may change while the game runs.** A replacement has an id, one for its bytes and its image (path, size and
   time), which the game side keeps for the process: the renderer's decode thread and images are keyed by it, so a change
   never moves one under them. When `game_texture_replacements_generation` moves, `texture_frame` reads the list into a
   new table (never changing one an upload may be reading) and looks every uploaded texture up again, those with an
   override first, for at most `kPackSweepNs` (1 ms) a frame (`pack_resweep`). An override is decided by the size and
   hash its upload matched, kept on the texture, so nothing is read for it. A texture without one is read only while its
   storage is still what was uploaded (`pack_storage_unchanged`); one written since is looked up at its next upload. A
   texture the GPU wrote keeps the game's content. A decode thread that does not start is tried again 5 s on. Recipes stay the start's, so a pack with one waits for the next start.

## Screen effects

Script mods' own fragment shaders over the picture (`longshot/gfx`, the Modding API spec's 10.3; an author reads
[docs/modding/gfx.md](../../modding/gfx.md)). The game side keeps the list (`api::services::gfx`)
and publishes each effect as a `GAME_PASS_SHADER` pass of `game_post_passes` (`longshot-game::post`); the renderer takes
them (`gpu/vk/fx_list.h`), checks them against the template (`gpu/vk/fx_spirv.h`, plain C, no Vulkan) and draws them
(`gpu/vk/vk_effects.cpp`); `gpu/vk/tests/fx/` checks them.

1. **No effect, nothing runs.** `fx_poll` (once a present, beside `temporal_idle`) asks `game_post_passes` (MkwVkHost
   version 55) and, until a mod's effect has been listed once, only compares the list's generation. The dispatch path asks `fx_any()`, one relaxed load, before it looks for the upscale's picture
   or input; `upscale_picture` is looked for only with FSR 3.1 interpolation, ReShade, an effect on or a world layer to
   draw. `RX_VK_FX=0` keeps every effect off for an A/B.
2. **Nothing but checked SPIR-V reaches a driver.** The game side checks a shader against the template when the mod makes
   the effect (`api::spirv`, the Rust port of `fx_spirv.h`, so the mod gets the reason), and the renderer
   checks the same words again before `vkCreateShaderModule`. The two share one set of cases
   (`tests/support/spirv_cases.json`, made by `tests/support/spirv_cases.py`) and must judge each alike. The template allows one fragment entry point, the picture
   at set 0 binding 0, uv at location 0, one vec4 output, a push constant block of float vectors (the params, read by
   name from the module), and nothing else: no buffer, storage image, specialization constant, discard, atomic, barrier
   or pointer cast or copy (a store is judged by the memory its pointer points into); every loop a counted one (constant start, bound and step, the counter left alone by the body), at
   most 1,024 turns through loops inside each other and calls; back edges only from a loop's continue block; no
   recursion. The renderer never compiles GLSL: the mod's author does, with the pinned glslang (docs/modding/tools.md), and `-g` keeps the
   source, which the game side compares with the mod's `.glsl`. The renderer copies a shader's words and params out of
   the game side's list as it takes it (the list is valid only until its generation has changed twice).
3. **The points are the gameplay upscale's.** Before it: the network's input (`fx_run(..., MKWVK_FX_BEFORE_UPSCALE)` ahead
   of every stand-in in the dispatch path), square-root encoded, decoded for the shader and encoded again. After it:
   `finish_upscale_picture`, on every path that writes the picture (FSR 3.1's, the temporal chain's, the TAAU
   stand-in's, the network's own dispatch, the upscale stub's), **before** ReShade's and `framegen_hud_before`, so frame
   generation's HUD-less copy and its made frames carry the effect. `beforeHud` (`GAME_PASS_OUTPUT`) is the same moment
   in the game (its HUD is drawn right after the upscale), after the `afterUpscale` effects. With the Vanilla tone map the
   input is RGB9E5 bits in a B10G11R11 image (the game packs them through an R32UI view; the network samples them as
   RGB9E5, at every share run so far): `fx_load.comp` reads them through an RGB9E5 view and `fx_store.comp`'s `FX_RGB9E5`
   packs them again (the specification's shared exponent conversion, exact at its ties; `gpu/vk/tests/fx/fx_rgb9e5.cpp`) through
   an R32UI view. Both views are the texture's own, each for its use alone (`texture_level0_view`: cached with the texture,
   destroyed with it, made again on a later frame after a failed allocation), only over a MUTABLE_FORMAT image and a view
   whose sampled channels are where they are (`upscale_picture`'s `scene_swizzled`, from `texture_sampled_moves_rgb`:
   texture_view's own swizzle, `RX_VK_9E5_SWAP` included). The RGB9E5 store's pipeline is made at the first effect that
   meets that input (`e5_ready`), so a GPU without it loses only those effects (`unsupported`, said once). An input read
   in another format is not written (`unsupported`). The upscale stub's path, and the RGBA16F scene with the game's own
   upscaler (a picture only Sharpness and the world layer take), never call `fx_run` before the upscale: an effect there
   stays `waiting`.
4. **The passes are the renderer's own images, the game's picture written once.** `fx_load.comp` copies the picture into an
   image of the effects' own (one pair per size: render, output; RGBA16F, but before the upscale RGBA32F where the GPU
   samples it with a linear filter, stores and draws into it (`State::before`), so the square-root scene squared keeps
   its darkest values and an effect that passes it through gives it back as it was; the effects' pipelines there are made
   in that format; with half floats there the RGB9E5 input is not taken (`unsupported`: 2^-13 squared is 0 in them), the
   other inputs are; the log says the images' size when they are made, and they are kept until the game closes), each
   effect draws one full-screen triangle from
   one into the other (dynamic rendering, push descriptors, the params as push constants), and `fx_store.comp` writes the
   last back in the picture's format, finite and not below 0. Full barriers around them, `texture_written` after, and the
   draw path's binds made again (`bound().reset()`, `descriptors_disturbed`).
5. **GPU time is measured, capped and reported.** Two timestamps around each effect's pass, read back at the present
   without waiting (a ring of 4 an effect); over `MKWVK_FX_BUDGET_US` (2 ms, `RX_VK_FX_BUDGET_US`) averaged over 8 frames,
   or 8 times it in one frame, the effect is stopped for the session. Each effect's state, its GPU time and why it stopped
   go to the game side through `game_post_report` when they change (its time every 60 presents), which the mod reads with
   `info()`. Its pipeline is let go on the GPU timeline, as everything retired is.
6. **The player switches each effect.** A mod's page in the Mods tab lists its effects (the mods-tab system mod's
   Screen effects, `game/mods/mods-tab/src/main.tsx`; `renderer_effects`), each with a switch of the player's for the
   session (`LS_ACTION_EFFECT`, `fx_player_set`): off, it is not drawn and the mod is told it is
   waiting; the page's help gives the mod's effects' GPU time beside its script's.
7. **Output effects run at present, after everything the game draws.** `gfx.outputEffect`'s effects are listed as
   `GAME_PASS_OUTPUT_FX` entries at `GAME_PASS_PRESENT` (MkwVkHost version 58), one entry a pass under the effect's id,
   each with its `GameOutStep` (its image's size and format, what it samples at bindings 0 to 3, the params the renderer
   fills). The window's scaling (`vk_framegen.cpp` `framegen_scale`, from the window's present, frame generation's
   display thread and the headless captures) takes them for the SDR picture, after the scaling and the sides, with the
   HUD and the made frames in it, before the Insert menu and the mods' windows (`record_overlays`): `fx_output_run` draws
   each pass into its own image or, the last, into the stage's (RGBA8 for the SDR picture, RGBA16F for nits) with up to
   four samplers (nearest or linear, clamped or opaque black outside), and the window takes its last image as it took
   the scaled picture. An effect without `hdr` is on the SDR picture always: before the expansion while the game
   presents Expanded HDR, and bypassed (`unsupported`, saying so) while it presents its own HDR. With `hdr`, while the
   game presents HDR the HDR pass (`framegen_hdr`) grades the picture into linear nits first (`hdr_encode.comp` built
   with `HDR_NITS`), the effects run over that, and `hdr_pq.comp` encodes their image; with none of those, the one
   `hdr_encode` pass as before. The template's check allows their passes' extra samplers (`FxShaderInfo.inputs`);
   `gfx.effect`'s keep the picture alone. `fx_output_on()` (a relaxed load) is all present asks with none. Each
   present tells them whether the frame drew the game's 3D world (the game side's: the scene system mod watches
   the world's program with `gfx.programs`, `MkwVkHost.wide_sides`, version 73; `wide_sides_tick`'s `world_now`): the `worldDrawn` param, and an effect's `when`
   (`GAME_OUT_WORLD`, `GAME_OUT_NO_WORLD`) leaves it out of the frames without or with it. An effect's split (`GamePass.split`, version 61,
   `Effect.setSplit`) draws its last pass right of the line only, and left of it the picture it was given, through
   `fx_copy.frag` in the same rendering: a live before/after for `longshot/ui`'s `Compare`, at no extra pass. An effect's nits are RGBA16F, or RGBA32F (`GamePass.hdr`
   2, version 62: `hdr_encode.comp`'s `HDR_NITS32`, the stage's images) while one that asks for them runs on a GPU that is
   not small (`device_policy.h` `small_vram_textures`, or integrated: half floats there, logged once; each output effect's "made" line names the formats it was made for).
   Every effect with `hdr` there makes its last pass's RGBA32F pipeline too, since the stage draws all its effects in one
   format: one that asks for full floats, or one the driver refused its full-float pipeline (the effect is kept, the stage
   in half floats), counts while it is on and in the nits stage, even on frames its `when` skips (`nits_format`).
8. **The scene's depth, before the upscale only.** A `gfx.effect` at `beforeUpscale` with `inputs: ["depth"]` is still a
   `GAME_PASS_SHADER` pass, with a `GameOutStep` as `out` (null for every other screen effect): the picture at binding 0,
   `GAME_OUT_FROM_DEPTH` at binding 1, and at most the fill `GAME_FILL_DEPTH_MODEL` (`gpu/vk/fx_depth.h` reads it; any
   other shape, or at another point, is stopped). Only such an effect's shader may sample binding 1 (`fx_depth::inputs_ok`
   in `make_effect`; the game side refuses it at `gfx.effect()` already); its pipeline uses the output effects' layout. At
   `fx_run`, the depth is the camera's that `vk_temporal.cpp` keeps for the upscalers and the World roots
   (`temporal_scene_depth`: this frame's or the last one's, `in` at its size, its depth texture not destroyed since),
   sampled in place (moved to `DEPTH_STENCIL_READ_ONLY_OPTIMAL` as the upscalers and ReShade sample it, through
   `temporal_scene_depth_view` and their own cache of depth-aspect views; nearest; no copy), and `depthModel` is filled
   from its projection
   (`world_depth.h`'s `d = a + b / v`, and the share of the depth image the scene fills). Without that camera, or a
   depth it cannot sample, or a projection that is not a plain perspective one, the effect is not drawn that frame
   (`unsupported`, the reason logged once) and the others are. With no such effect, `fx_depth_wanted()` (a relaxed load)
   is false and nothing is kept for it: `temporal_note_scene_draw` keeps the camera only when something asks. After the
   upscale no depth is offered (it would be render-sized and jittered under an output-sized picture); frame generation's
   made frames carry what the effect drew on the real frames before them. `gpu/vk/tests/fx/fx_depth.cpp`.
9. **The renderer's state is its status.** `gfx.renderer()` reads `LsRendererStatus.render_state` (an HDR10 swapchain,
   `present_native_pq`, the menu open, as bits) and `.memory_tier` through `longshot-game::post`'s sink, when a
   mod calls it: nothing is pushed to the game side.

## Program hooks

What the mods ask of the renderer's handling of the game's own programs (`gfx.programs`, #2434: the game features that
were the renderer's, such as the shadows' bias, the menus' sides, move into system mods on these).
The game side keeps the hooks (`api::services::gfx_programs`) and publishes them whole as `game_program_hooks`
(`longshot-game::programs`, MkwVkHost version 72; the history blend 73; the world's composite 101); the renderer takes them into `gpu/vk/program_hooks.h`'s table
(plain C++, no Vulkan, `tests/program_hooks_test.cpp`) once a present in `program_hooks_poll`, and the draw path asks it.

1. **The renderer knows no program.** A hook names a program by its key; what the key is, is the mod's. Nothing in
   `program_hooks.h` or `vk_program_hooks.cpp` names a key (`gpu/vk/tests/program/hooks.cpp` checks it).
2. **No hook, nothing asked.** `program_hooks_now()` is one acquire load, null while no mod has a hook; a watched
   program's mark is one more. The dynamic state's fast path is skipped only while a pipeline hook by program is listed (a
   bias by program is not in the packed state); one by shape keeps it, the fast state made under the hooks' generation.
3. **A table is the renderer's copy.** Taken whole when the list's generation moves (the list is valid only until it has
   changed twice), a hook the renderer refuses is logged with why and left out; a table stays alive 16 generations
   after it was current, for a draw that took it.
4. **The kinds.** A *watch*: each draw and dispatch marks its program's last present; once a present the renderer hands
   the presents since each watched program's last draw to `game_programs_seen`. A *draw skip*: a native system mod's
   `gfx().skip_draws(&programs)` call registers a batch of draw skips (renderer ABI 107). Each lasts until its hook is
   released or the mod stops. The draw path checks it after recording watches. Compute dispatches still run,
   but a later draw or dispatch can read a target the skipped draw would have written. Check those dependencies
   for each program before suppressing it. For the 12 ground-mist programs verified by the Fluid effects system
   mod, hiding mist leaves fluid simulation and simulated turf running. The mod retries the batch while
   Hide ground mist is on and slots are unavailable.
   A *pipeline* hook: a depth bias, by program or by the targets' shape, added to the game's (or in its place); the
   renderer adds one shadow bias of its own, on the sun's maps no hook matches while an upscaler's camera jitter is on
   (`gpu/vk/sun_jitter_bias.h`; the Shadows system mod's are
   hooks by shape: the characters' maps, square and depth only up to 768; the sun's past 4096, or past 768 when set). A
   *constant* hook adjusts one positive, finite float in the GPU copy of a program's uniform buffer (3 to 18) during `uniform_range`. A power of 1 multiplies by the factor and −1 divides by it. Native system mods can also set a minimum (power 0). Grass uses this for the flower update so it can leave the shared foliage view alone. An *after-draw* effect is a
   screen effect at `GAME_PASS_AFTER_DRAW` with its program (`GamePass.program`): at the end of each of that program's
   draws, the pass is ended and `fx_run_after` runs it on the draw's first colour target (level 0, layer 0), with the
   effects' own images (`img[2]`) and budget. A *history* hook: at the end of each of its program's draws, the draw's
   first colour target, when RGBA8 and storable, blended with its own last result (`history_blend`,
   `shaders/history_blend.comp`: the weight, a neighbourhood bound, the channels), with two history images a program
   kept while its hook is, under one lock, the old size's and a released hook's given back 120 presents later
   (`gpu/vk/tests/draw/mask_history_retire.cpp`). A *curve* hook (`GAME_HOOK_CURVE`, `patchCurve`) names no program: it
   brings a tone map fit's constants, the luminance weights that tell its channels apart and a curve of float
   operations (`GAME_CURVE_*`, checked again here: each operand made before it, of its type). A fragment stage keeps
   a size-scaled membership summary of its aligned 32-bit code words (`program_hooks::Words`). A program whose
   summary may contain all the curve's constants takes the curve's hash in its key (`curve_for`). Other programs
   keep their keys and cache entries. Within a hook-table generation, the renderer logs once if a curve reaches
   100,000 checks without a candidate.
   Translation of a candidate runs
   `ir_opt/curve_pass.h`, which finds the fit's shape in the IR (the scene times a constant-buffer exposure, the fit's
   FMA, the channels by their weights, target 0 under a peak of the exposure's bank) and emits the curve there, or
   leaves the program as it is and logs why. A change of the curves (the table's `curves_hash`) drops the programs
   picked before it. The renderer knows no fit and no curve: the hdr system mod's PsychoV35 is one
   (`game/mods/hdr`). A *world* entry (`GAME_HOOK_WORLD`) is not a mod's hook: the game side ends every list with the
   key of the world's lighting composite (`system/scene`'s `WORLD`), and the ray tracing parts ask
   `program_is_world_composite` where the opaque world is lit and the fog goes over it.
5. **The scene buffer's format is the host's.** A mod asks for the RGBA16F scene (`game_core::render::want_scene_rgba16f`);
   the host takes it with Native HDR alone (`hos_scene_rgba16f`, the site `render.sceneFormat`), and the renderer asks
   the host (`MkwVkHost.scene_rgba16f`, version 73) where the upscalers decide which scene they take
   (`settings/options.h scene_rgba16f`), and where the ray tracing parts do (`rt::scene_format`,
   [ray tracing](ray-tracing.md#hdr)).

## The coat

A mod's coat over whatever faces the sky (`gfx.coat`: the Christmas mod's snow). The game side eases the amount and
finds where the sky is (`api::services::coat`), and publishes both as `game_coat` (`longshot-game::coat`,
`game.h`'s `GameCoat`); the renderer draws it inside the game's own lit programs (`gpu/vk/vk_coat.cpp`, the patch in
`gpu/vk/coat_spirv.h`). `gpu/vk/tests/coat` checks the patch on a module of its own making, and the block's math.

1. **It is a lit variant.** The variants of `gpu/vk/vk_rt_lit.cpp`, first the ray tracing rows', take the coat as one
   more bit: a copy of the program with its fragment module patched, built on a worker after everything the frame
   waits for, drawn once its pipeline is ready. It goes with either row or both: its patch goes in first (after
   theirs the ambient is no longer the shape it looks for), its descriptor set is numbered after theirs
   (`Program::coat_set`). Like theirs it is noted in no pipeline list and no program cache, so what looks a stage's
   code up by its program's number (the mesh capture, the scene's emitters) is given the game's own program. While the
   variant wanted is being made (`rt::lit_choice`), the one with the coat last drawn with is, whatever rows it has: a
   row switched changes the light and never takes the coat away. With none, the rows' own. A draw that would wait for
   another pipeline (a descriptor in pieces, a triangle list for the provoking vertex) goes without the coat instead.
2. **No coat, nothing asked.** `coat::wanted()` is one relaxed load a draw; no variant is made until a mod's coat
   has an amount above 0, and at 0 the game's own programs are drawn. `RX_VK_COAT=0` is the kill switch.
3. **The patch goes before the light.** It finds the base colour, the normal, the roughness and the ambient by the
   shape of the game's lighting (the account is at the top of `coat_spirv.h`), and changes them where the surface
   faces up, before the lighting loop reads them. A module without the colour or the normal is left alone; no value is
   guessed. Which of the colour's three values is red, green and blue is told by the sun's colour words, else by the
   samples they come from, else by the ambient each is multiplied with; where none tells, all three take the coat's
   luminance. Two looks: a broad surface is judged by its geometric normal as well, covered whole and its detail
   levelled; what mesh programs draw (leaves, grass) by its own normals alone.
4. **The place of a pixel is the draw's own camera's.** The block (`coat_view.h`) is made from the scene block the draw
   has bound, jitter and all, so nothing is a frame late, and the motion vectors and the depth are the game's.
5. **What takes it** (`coat::takes`): draws into a target of the scene's format and size, opaque, or blended with the
   depth test EQUAL (another layer of a surface already there), and not skinned.
6. **The shelter map.** 128 x 128 cells of 1 m around the camera, a tile of 16 x 16 cells at a time: the physics step
   casts two rays straight down a cell, the ground's kind and the water's over it, for 150 µs a step at most
   (`game_core::rays`'s columns), the nearest tiles first, and each tile is kept while the map stays. A tile that is
   known is looked at again by 16 of its cells, others each time, after 30 s and then ever later (4 minutes at most)
   while they say the same; one that says something else is cast whole, and all are after a load. The shader
   compares the sixteen cells around a place each by itself and blends the answers, and shelters only what most of them
   are over: a post or the foot of a wall shelters nothing, and the coat thins out over the first two metres under a
   roof, not at a line. A cell not known yet shelters nothing and comes in over 1 s. The square
   is handed to the renderer five times a second while cells come in, and not at all otherwise.
7. **The amount and the fades are in the block.** A variant first drawn comes in over eight steps
   (`Program::coat_fade`), each a copy of the block at its own dynamic offset, so nothing pops as pipelines finish;
   one that takes another's place goes on from its step.
8. **A device that cannot** (a set too many, an object not made) draws the game's own programs, said once in the log.

## The world layer

What script mods draw inside the 3D scene (`gfx.world` of `longshot/gfx`, the Modding API spec's 10.1; an author reads
[docs/modding/world.md](../../modding/world.md)). The game side keeps the shapes
(`api::services::gfx`) and publishes them each frame they change as `game_world_draws` (`longshot-game::world`); the
renderer makes them its primitives (`gpu/vk/world_list.h`, into `gpu/vk/mod_world.h`'s list) and draws them
(`gpu/vk/vk_world_layer.cpp`, its math in `gpu/vk/world_layer.h`, its shaders `shaders/world.vert`, `world.frag`);
`gpu/vk/tests/world/` checks them. The same pass draws the UI's World roots of `occlude="depth"` (rule 7) and, before
the shapes, the mods' glTF models (rule 8).

1. **The renderer reads its own copy, never shapes being changed.** At the end of its frame the game side publishes one
   immutable list of every running mod's shapes, each with its kind, a shape that follows an actor at its position this
   frame, only when something changed or a shape follows an actor; it stays valid until the generation has changed
   twice. The thread that presents takes the newest once a present (`world_layer_poll`, beside `fx_poll`) when its
   generation moved and copies it at once into the renderer's own primitives (`world_list::make`: a box its 12 edges, a
   circle its 48 segments, a billboard a quad or a text); a billboard's image is copied once, by the id the game side gave
   it, and kept while a list names it.
2. **Nothing without a shape.** Until a list with a shape has been taken, `world_layer_poll` compares the game side's
   generation and returns; the dispatch path asks `world_layer_any()`, one relaxed load, before it looks for the
   upscale's picture (`upscale_picture`, and the stub's path) or keeps the scene camera (`temporal_note_scene_draw`). An
   empty list (every shape released) leaves `world_layer_any()` false. `RX_VK_WORLD=0` draws nothing for an A/B.
3. **Drawn on the gameplay upscale's picture, as part of the scene.** In `finish_upscale_picture`, on every path that
   writes the picture, before the screen effects after the upscale (so a grade applies to it) and frame generation's
   HUD-less copy (so made frames carry it), at the output's size (lines and letters stay sharp, and nothing is fed to a
   temporal upscaler without motion vectors). The camera is the scene's own (`temporal_world_scene`: the view-projection
   and projection `temporal_note_scene_draw` took this frame, kept in a copy of its own, `world_cam`: every upscaler takes
   the chain's camera as it draws, before the world layer runs), its jitter taken out in the vertex stage; the viewport is
   upside down as the game's own draws are.
4. **Each fragment is tested against the scene's depth, never waited for.** The fragment stage fetches the scene's depth
   texel under its pixel (the scene fills the picture) and turns it into a view distance through the scene's projection
   (`world_depth.h`'s model), compared with the fragment's own (its clip w) less a bias (`world_layer.h bias`: 5 cm and
   0.4%); `hide` discards it behind, `fade` keeps a third of its alpha, `none` never tests. The depth is the frame's own,
   whole at the upscale, in GENERAL as the renderer keeps every image; nothing is read back to the CPU.
5. **Data only reaches the GPU.** The quads (`world_layer.h build`: 80 bytes each, grouped by texture) are copied into the
   recording's stream (`stream_copy`, flushed with it) each frame the layer draws; a mod's image is uploaded once by its id
   through the stream (RGBA8 sRGB, sampled as linear colour; at most 32 MB a frame) and let go on the GPU timeline when no
   list names it; texts use the bundled Libertinus Sans Bold baked once by `stb_truetype` (`third_party/stb`, private to
   the file) into one R8 atlas, at the first list with a text. No shader of a mod's runs: the pipeline is the renderer's,
   one per picture format, blended where the format can be (`COLOR_ATTACHMENT_BLEND`, else not drawn, said once).
6. **Caps.** 16,384 shapes and 16,384 primitives a mod (the game side's `LimitError`), 65,536 primitives a frame for every
   mod together and 64 images a list (`world_list.h`; the rest left out), a text 128 bytes.
7. **World roots drawn in the scene (`occlude="depth"`) are the UI's drawing in the world layer's pass, never a wait.** The
   thread that presents lays such a root out as any World root and draws it with the painter into its cell of one atlas
   (`world_layer.h` `Atlas`: 2,048 x 1,024 texels of the overlays' own format, 64 cells, each kept while its root's size
   fits; `vk_world_layer.cpp` `world_labels_atlas` makes it at the first such root). Its list is drawn on the present's
   own command buffer, after the frame's textures are up and before the window's pass (`vk_paint.cpp` `offscreen`: the
   atlas cleared whole, then the labels; the painter's vertex buffers doubled, as a frame draws twice), and the present
   publishes the labels with their points and sizes (`world_labels_publish`, under the layer's lock). The world layer
   draws each as a quad (`label_quad`: on its point, in pixels as high as the root is over the picture, or in metres),
   after the shapes, the nearest last, its texels unmultiplied, tested as rule 4 says with `hide`. The atlas is written and
   read on one queue only, each side after a full barrier: a recording after a present's submit reads that present's
   labels; a cell let go is taken again only `Atlas::kReuse` (8) presents later, so a recording that named it on its way
   to the queue reads nothing there rather than another label; labels are published only once the atlas has been drawn
   into once (its layout is never `UNDEFINED` when sampled). Nothing is read back. Without such a root no atlas exists,
   the labels' bit of `world_layer_any()` is clear (one relaxed load for both), and publishing none is one relaxed load;
   the atlas is let go 600 presents after the last root, destroyed in the poll past the timeline's value then. A root with
   no cell, an HDR window, a format without 8 bits a channel or `RX_VK_WORLD=0` draws it over the picture as `hide`.
8. **Models are meshes copied once, checked, and drawn first with a depth of their own.** A mod's glTF model is read and
   checked on the game side (`content::assets::gltf` on `api::services::models`' reader thread: every offset, count and
   index, its caps) and published with the shapes, the same generation, as its own list (`game_world_models`, MkwVkHost
   version 56: each model a transform, a tint and its mesh). The poll copies each mesh once by its id
   (`world_models::make`) and checks it again (every index below its vertices, every part inside its indices, every
   texture's size: nothing the GPU reads is out of range whatever the list says; a bad mesh is kept as bad, never
   checked again, never drawn), and lets go of the meshes no list names, their buffers and textures on the GPU timeline.
   A mesh is uploaded once through the recording's stream into a buffer of its own (its vertices, 32 bytes each, then its
   indices) and its textures into images (RGBA8 sRGB, the 32 MB a frame the images share); the renderer's copies are let
   go once it is up. `draw_models` draws them before the shapes in a pass of its own, with a second pipeline of the
   renderer's (`shaders/model.vert`, `model.frag`: vertices pulled from the mesh's buffer by the index buffer, one draw
   a part, the parts' records in the stream) and a depth image of the picture's size (D32F, else D16), cleared each
   frame: opaque and masked parts first, writing it, then blended ones, testing it only; both sides of each face, lit by
   one light from above. Each fragment is tested against the scene's depth as rule 4 says. Caps: 16,384 models and
   4,000,000 triangles a list (`world_models.h`; the rest left out); the game side's are 200,000 triangles a mod.

## Render-target recipes

A mod with `gfx.textures` may size some of the game's render targets with a `recipe.json`, and ask for an upscale of its
textures ([docs/modding/textures.md](../../modding/textures.md#recipes)); `api::textures::start`
reads it at the game side's start (`content::textures::recipe` checks it), before the packs.

1. **Only the game side's own list.** `content::textures::recipe::TARGETS` lists the scalable targets and their sizes;
   each is a target the game side already sizes for a setting, and a recipe picks one of those sizes (the largest not
   over the scale asked). `sunShadow` is Shadow resolution's sizes (the shadows system mod: the game's own 1600, 2200,
   3072). Adding a target means one more setting that sizes it through code already proven, never a new size the
   game's code was not run with.
2. **The player's setting wins.** The shadows system mod takes the recipe (`api::textures::target_level`) only where
   the row is Auto (`resolution_with`).
3. **No recipe, nothing read**: one file looked for in each `gfx.textures` mod's folder at the start.
4. **An upscale recipe runs no model in the game.** Its `upscale` part
   ([textures.md](../../modding/textures.md#upscale-recipes)) is checked (a `https` address, a
   SHA-256, a weight-only format: ONNX or safetensors; a scale of 2 to 4; name patterns) and becomes a job number made
   from the whole recipe. The start writes the launcher's runner its job, `modcache/upscale/<owner>__<name>/<job>/`, the
   textures the patterns name in the player's index, and, once the runner's `done.json` says that job, walks the job's
   `textures/` as the mod's pack before the mod's own `textures/` (authored images win). What the runner makes is made
   from the game: it stays in `modcache/`. The game fetches nothing for a recipe and starts no runner.
5. **The runner reads the game's own pictures, which the game writes off its start.** For a job not done, the start
   only collects the textures (`content::textures::upscale::collect`: plain 2D, made at most 8192 a side, 2^28 input
   pixels a job); a thread of their own (`lsmod-upscale`, `longshot-game::textures`) reads level 0 of each from the
   file the game is served for it (a mod's file in the game's place is what is upscaled), has the renderer's decoder
   make it RGBA8 on that thread, and writes `in/<file>/<name>.png`, then `job.json` last, each texture with its `"in"`
   (`api::textures::write_job`). The decoder is `gpu/vk/texture_decode.cpp`'s `mkwvk_texture_decode`, an export the
   host looks up by name as `mkwvk_close_asked` is, as soon as it loaded the module, and gives the game side as
   `hos_texture_decode`. Values as stored (no sRGB conversion), one channel as grey, two as red and green. A format it
   does not take is left out of the job. `in/sources.txt` holds each picture's served file (path, size, time): a later
   start makes only what changed, and none without a recipe whose job is not done (gate 5). With no decoder (the
   renderer did not load) no job is written.

## The Insert menu

The game owns every setting of the Insert (F1) menu. Each is a `[[settings]]` table of a system mod's `mod.toml`: the
area mods (`game/mods/graphics`, `audio`, `controls`, `gameplay`, `interface`, `developer`) for what the renderer and
the host act on, and the feature's own mod for a row that changes the game (Field of view, Sprint, the HUD's layout,
the cheats...). The menu system mod (`game/mods/menu`, TypeScript) draws them on the mods' UI: `src/layout.ts` keeps the tabs, pages, headings and links,
and each setting goes where its declaration's `place` says (`view.ts` `laidOut`).

The renderer knows no menu. Whether it is open, and every way it opens and closes, is the game's (`api`
`services/menu_input.rs`: its keys, the controller's button, the page's Back, the held close, a permission prompt, debug
pages, the compact key, the test script), and so is the hosted page ([settings declarations](settings-declarations.md#hosting-the-menus-frame)).
Each present the renderer calls `MkwVkHost.ui_begin` before it takes the UI's keys (`game_ui_begin`: whether the game's
page has every input, and which keys are the game's), hands the input to `ui_present`, where the game says what is
hosted and reads the page's answer, and draws the frame it gets back. The state is one `Mutex`: presents come one at a
time, and the game's and the control bridge's threads read it or ask it to hold or close.

- **A setting's key is its line** in the options file and its name over the control bridge. Every saved key is in
  FROZEN in `game/crates/api/tests/settings_keys.rs`: a new setting's key goes there, and a setting renamed or moved keeps its key,
  or players lose that value. The menu mod's test holds every row where it is (`PLACED` in
  `game/mods/menu/test/menu.test.ts`).
- **Its texts are the translations' keys**: a setting moved keeps its label, help and choices to the character.
- **The game hands its values over as a typed snapshot** (`LsSettings`, [`game/settings_abi.h`](../../../game/settings_abi.h),
  generated from the declarations; a keybind is two fields, its key's virtual-key code `<name>` and its controller chord
  `<name>_pad`, a bit `1 << HOS_PAD_*` each of the controller's own inputs, the chord's `a`, `b`, `x` and `y` where the
  game's faces are bound). The host reads a field per use (`HOS_SETTING(field, otherwise)`, `host/game_settings.h`;
  `HOS_SETTING_START` for one read once for the run, which reads the settings file at its first ask and gives
  `otherwise` to a host function the game calls on its way through that first read, the Auto layout's `hos_pad_device`).
  The renderer reads them where they are used: `settings_now().<field>`, or `settings_start().<field>` for one that
  takes a restart or is read once for the run (`gpu/vk/settings/settings.h`). A feature's file of `gpu/vk/settings/`
  registers an applier (`ON_SETTINGS`) only for an effect run when a value moves, or a value the renderer holds itself
  (`take_setting`, into `settings/options.h`'s `Options`: a preview in trial, a lock); `apply_settings_snapshot`
  (`MkwVkRenderer.settings_apply`) runs them, and `settings_init` runs every applier once first, taking the values with
  no effect (the start pass, `settings_reg::starting()`).
- **Settings flow one way.** The game makes every rule (`longshot-game` `engine_rules.rs`: the Quality presets, Custom,
  Auto (this PC)'s choice at a start, its Render resolution for the upscaler that runs and its tuning in play, a
  low-spec first start, a new install's Output resolution) and keeps every line of the file, the
  renderer's bookkeeping too (`memory_budget`, `auto_for`, `auto_tuned`, `auto_steps`: the graphics mod's hidden
  settings; the devices' ids and names, written from the capabilities' lists). The renderer writes nothing back.
- **The devices are the game's** (`api` `services/devices.rs`, over `host/game_host.h`): the audio output, the microphone
  and its test, the fullscreen monitor, the NFC tags, the vibration test, Save, Restart and Quit. It tells the host a choice as
  the settings move, lists the devices as the menu opens, and takes their buttons; their lists and facts go into the
  capabilities and status on the way to the game (`host_sys::settings_link::GamePart`), so the renderer never sees them.
- **The output sizes and shapes are the game's too** (`api` `services/output.rs`): the Output resolution's sizes from
  the screen's modes and sizes, following the window's screen, the picture each makes, and the Aspect ratio's monitor's
  shape, the one the host widened to at the start (the saved fullscreen monitor when Fullscreen is on, else the main
  one), then the sizes' other shapes. The Aspect ratio and the Output resolution move each other, one picture
  (`settings/service.rs` `pair_follows`: the player's change from the menu, its Reset or the control bridge; a shape
  moves the size to that shape at the same height, and a size of a shape of its own shows that shape:
  `options_value`; a shape with no size the game takes there, should one come, sets the Aspect ratio back,
  `Output::aspect_kept`), and a
  file where they part takes the Aspect ratio its size draws once the monitor is known (`longshot-game`
  `settings_now.rs` `pair_aspect_output`): a 16:9 size with the monitor's shape is never rewritten, so it follows the
  monitor each run starts on, and the closed Output resolution row shows the picture drawn (`settings_host.rs`
  `output_closed_text`: the list's label less "Native", which stays in the open list). The renderer asks the host for the run's picture size (`MkwVkHost.output_picture`).
- **The renderer says why in codes.** A setting it locks (`RENDERER_LOCK`) and an upscaler it does not offer come back as a
  reason code (`not_dlss`, `fsr4:3`), which the game turns into the menu's text (`api` `services/renderer_reasons.rs`).
- **What only the renderer knows goes back** as its capabilities (`LsCapabilities`: the GPUs, the upscalers that run,
  each setting it locks and why) and its status (`LsRendererStatus`, [`game/settings_caps.h`](../../../game/settings_caps.h)).
  A button of the renderer's (Bug report, the ReShade rescan...) is pressed by its key (`RENDERER_ACTION`). Save my
  pipeline list is the game's (`longshot-game` `pipeline_share.rs`): the renderer writes its list out and gives the
  GPU's facts (`MkwVkRenderer.pipeline_list`).
  The facts it reports (Auto's choice and this PC's fingerprint, `low_spec`, `auto_preset_off`, the start's size, the
  devices' ids; `auto_load`, what it measured in play) the game takes at
  its frame (`settings_now.rs` `take_facts`).
- What a feature's file asks of the rest of the renderer is declared in `gpu/vk/settings/module.h`. The build compiles
  every `gpu/vk/settings/*.cpp`: besides the features' files, `settings.cpp` (the snapshots and registries), `caps.cpp`,
  `actions.cpp` and `tick.cpp` (the renderer's own work of each present).
- What the game decides about the picture comes as post-process passes (`game_post_passes`): the CRT filter and Colour
  vision are the CRT and colour-vision system mods' output effects ([screen effects](#screen-effects)).

## Tools

| Tool | Use |
|---|---|
| `scripts/memtour.py` | Drives a game through areas and writes the `vk: budget:` figures to `mem.csv`, one column per pool |
| `scripts/perf.py chain` | Walks each frame back from its present in a `HOS_CHAIN` recording |
| PresentMon | Frame generation's pacing on screen ([rule 1](#frame-generations-presents)) |
