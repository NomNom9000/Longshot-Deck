# Upscalers and frame generation

The game draws its 3D scene smaller than the output and upscales it with its own network. Longshot can replace that one
dispatch with a temporal upscaler (DLSS, FSR 3.1, FSR 4, XeSS, Snapdragon GSR 2), with a plain stretch (Off), or leave the network to run.
Separately, frame generation makes frames between the game's at the present. This page covers what each part is given and
the rules it keeps. Player settings are in [Settings](../../user/graphics-and-controls.md). How frame generation's sets
are paced and presented is in [architecture](architecture.md#frame-generations-presents).

## The engines

The declarative upscaler table lives in [`game/upscalers.toml`](../../../game/upscalers.toml), and `schema-gen` generates the
runtime C++, Rust, and TypeScript tables (`gpu/vk/upscaler_spec.h`, `game/crates/host-sys/src/upscaler_spec.rs`, and
`game/mods/menu/src/upscaler_spec.ts`). Runtime code and settings use the dense `0..=7` `Upscaler` enum (`Game = 0` .. `Off = 7`),
while [`upscaler_legacy_codec.rs`](../../../game/crates/host-sys/src/upscaler_legacy_codec.rs) maps legacy disk/INI IDs
(`0..=10` in [`upscaler_rows.h`](../../../gpu/vk/upscaler_rows.h), where `2`, `5`, `8` were separate Native AA entries)
to dense `(engine, resolution = 12)` pairs on load and round-trips them on save.

In memory and across the host–renderer contract ([`vk_api.h`](../../../gpu/vk/vk_api.h)), render resolution is
represented in monotonic twelfths (`0` = Dynamic/Auto, `4..=12` = `33%..=100%`; see `gpu/vk/scale_twelfth.h` and
`game/crates/host-sys/src/scale_twelfth.rs`). `LsSettings.resolution` and `LsCapabilities.auto_resolution` carry twelfths,
`LsRendererStatus.picture_size` (`uint16_t picture_size[2]`, replacing the removed `render_size` array) carries the output
picture size, and `LsRendererStatus.running_upscaler` carries the exact active upscaler (`upscaler() + 1`, `0` when unknown)
so Rust `facts.rs` derives fixed and `drs_min_scale` sizes and menu size notes matching renderer snapping and fallback.
The control bridge (`option_get drs_min_scale`) intentionally reports the saved preference (`0..=5`, e.g. `"42%"`) so
switching upscalers and scripted save/restore stay lossless, while `DrsMinRow` and `effective_drs_min_twelfth` display
and run the clamped floor (`50%`) with the clamp hint.
On disk, [`upscaler_legacy_codec.rs`](../../../game/crates/host-sys/src/upscaler_legacy_codec.rs) keeps legacy `0..=9` resolution
integers and legacy `0..=10` upscaler IDs (writing `"game-s-own"` and accepting `"games-own"` as an alias): the migration
reads them from `longshot_options.ini` and `launcher.ini` into twelfths + dense engine, and the settings writer encodes them
back in `settings.toml` so a downgrade still reads the file.

| Value (`Upscaler`) | Legacy INI ID(s) | Upscaler | Code | Needs |
|---|---|---|---|---|
| `0` (`Game`) | `0` | The game's own network | — | Nothing. The TAAU stand-in replaces it where the network would run on software multiplies (`RX_VK_TAAU_KEYS`). Where a fixed share's network is left out, [its fallback](#where-a-fixed-shares-network-is-left-out) draws |
| `1` (`Dlss`) | `1`, `2` (DLAA at `100%`) | NVIDIA DLSS | [`vk_dlss.cpp`](../../../gpu/vk/vk_dlss.cpp) | A build with NVIDIA's NGX SDK (`LONGSHOT_NGX`), an RTX GPU, NGX's runtime |
| `2` (`Fsr3`) | `3` | AMD FSR 3.1 | [`vk_fsr3.cpp`](../../../gpu/vk/vk_fsr3.cpp) | Nothing extra. AMD's shaders are compiled into every build (the `gen-shaders` crate) |
| `3` (`Fsr4`) | `4`, `5` (Native AA at `100%`) | AMD FSR 4 | [`vk_fsr4.cpp`](../../../gpu/vk/vk_fsr4.cpp) | A build with `--upscaler fsr4` and AMD's FSR 4 library on the player's PC |
| `4` (`Xess`) | `7`, `8` (Native AA at `100%`) | Intel XeSS | [`vk_xess.cpp`](../../../gpu/vk/vk_xess.cpp) | Windows, and Intel's `libxess.dll` beside the game |
| `5` (`Sgsr2`) | `9` | Snapdragon GSR 2 | [`vk_sgsr2.cpp`](../../../gpu/vk/vk_sgsr2.cpp) | Push descriptors. Built into every build |
| `6` (`Mako`) | `10` | MAKO Scaler | [`mako_scale.comp`](../../../gpu/vk/shaders/mako_scale.comp), `temporal_spatial` | Nothing. Built into every build |
| `7` (`Off`) | `6` | Off | `temporal_spatial` in [`vk_temporal.cpp`](../../../gpu/vk/vk_temporal.cpp) | Nothing. The network is skipped and its input is stretched with a linear filter |

No vendor library ships with Longshot. Each engine reports why it cannot run (`dlss_why`, `fsr4_why`, `xess_why`), and
the menu offers only the engines that can.

Eligible AMD FSR 4 passes with constant weight tables are unrolled subject to headroom and size limits. On FSR 4.1.2, the
shader set it was checked against, the expanded unroller folds the network's layers and the postpass; another FSR 4 version
keeps the previous unroller, for the layers only. On AMD's older Windows shader compiler (RDNA 1 and 2), constant weight
arrays are copied into a storage-buffer tail (`fsr4_arrays_to_buffer`) and the postpass stays at 32 lanes; on AMD's Windows
LLPC compiler (RDNA 3, 3.5 and 4), the buffer tail is skipped (direct unrolling folds the constant tables away without a tail
buffer), the postpass runs at 64 lanes (`fsr4_postpass_wave64`), and INT8 Lite's rolled `pass2` stays at 32 lanes. A compact
folded build (`<= 60k` words) wants 256 MiB of memory to spare on AMD's Windows compilers (`fsr4_compact_builds`), where its
compile memory (`< 60 MB`) was measured, and 8 GiB everywhere else. A tail-rewritten layer whose plain twin could not be made
is left rolled on every configuration. They are built into a pipeline cache of their own, `cache/longshot_fsr4_pipelines.bin`
(`own_cache` in `vk_fsr4.cpp`), apart from the translator's, whose files a new translator drops: an update keeps it.
`RX_VK_PCACHE_LOAD=0` neither reads nor saves it.

XeSS's context initializations build their pipelines into a cache of their own too, `cache/longshot_xess_pipelines.bin`
(`own_cache` in `vk_xess.cpp`): read once, written by the window's close (`xess_close`). With the cache's fetch lock on
(Intel's Windows driver) that save waits for a build under way 10 s a fetch at most (`kFetchQueueMs`), then leaves the file
as it was. `RX_VK_PCACHE_LOAD=0` neither reads nor saves it either.

DLSS, FSR 4, XeSS, FSR 3.1 and GSR 2 are engines of one **temporal chain** (`vk_temporal.h`). The chain finds the scene, makes
the inputs, keeps the history and writes the result into the network's output. An engine only turns the inputs into a
picture (`TemporalEngine`: `start`, `prepare`, `evaluate`, `release`, `memory`, `hdr`). With `RX_VK_FSR3_CHAIN=0`, FSR 3.1
instead runs on its own inputs (`vk_fsr3_inputs.cpp`), which carry the camera's motion only.

### MAKO Scaler

[MAKO](https://github.com/eugeniosegala/MAKO)'s open spatial upscaler (GPL-3.0-or-later; the pinned original is in
[`third_party/mako`](../../../third_party/mako/PROVENANCE.md)). It is not an engine of the temporal chain: it is the
second spatial choice, beside Off, and goes everywhere Off does (`temporal_spatial` in
[`vk_temporal.cpp`](../../../gpu/vk/vk_temporal.cpp)). The game's network is left out and `stretch_record` runs MAKO's
shader on its input instead, one dispatch, from one frame: no depth, motion, jitter, history or texture LOD bias, and no
anti-aliasing of its own ([the game's](#the-games-own-anti-aliasing) still runs). So:

- **HUD:** it runs before the HUD is drawn, so the HUD is never scaled by it, and frame generation takes its HUD-less
  copy right after it, as after any upscaler.
- **Frame generation:** Fixed and Auto work with AMD FSR 3.1 FG (its depth and motion are the chain's,
  `temporal_fg_inputs`) or the built-in maker. DLSS FG needs a temporal upscaler.
- **Resolution:** Dynamic resolution and the fixed shares of FSR 3.1 (33% to 100%, and Dynamic resolution's 42%). At
  100% it only sharpens.
- **HDR:** under Expanded the picture at this point is the SDR one (expanded at present). Under Native HDR, and with
  PsychoV35's RGBA16F scene, highlights are past 1: the contrast and the sharpening are measured against the light 1
  stands for around the pixel, and no light goes past the brightest of the four nearest texels.
- **Sharpness:** the row drives MAKO's own sharpening, and Longshot's RCAS pass is not run over its picture
  (`temporal_mako_drew`). At 0 it is a sharpened-cubic reconstruction with anti-ringing and no sharpening pass.

If its shader cannot be made, the log says so and the input is stretched linearly, as with Off (and the Sharpness row's
pass sharpens it).

### Snapdragon GSR 2

Qualcomm's 3-pass compute variant, a much smaller upscaler than FSR 3.1. Its passes are
[`shaders/sgsr2_*.comp`](../../../gpu/vk/shaders), adapted from
[SnapdragonStudios/snapdragon-gsr](https://github.com/SnapdragonStudios/snapdragon-gsr) at `d926f074bcb9`
(BSD-3-Clause, [`sgsr2.LICENSE`](../../../gpu/vk/shaders/sgsr2.LICENSE)); each file's head says what changed.

- Convert takes the chain's motion (the skinned draws' in it) in place of encoded velocities or a reprojection, at the
  nearest of each 3x3 pixels.
- Qualcomm's convert pass finds transparent things by comparing the colour with an opaque-only one (its alpha mask,
  350 x the largest channel's difference of the two tone mapped). The game hands over no opaque colour. With
  `RX_VK_REACTIVE=1` the renderer's [reactive mask](../../../gpu/vk/vk_reactive.h) gives that difference; it is off by
  default because in Link's house it covered the whole picture. Without it the alpha mask is 0, so particles, glows and
  water can ghost.
- The depth is the chain's reversed one (`fsr_depth`), kept reversed in the 16-bit float image for its precision.
- The inputs are exactly the render size. A change of the render size alone (the dynamic resolution) makes its
  render-size images again and keeps the picture's history; a change of the output size starts a new history.
- With Native HDR and PsychoV35 it takes the RGBA16F scene as linear light, as the other engines do
  ([below](#native-hdr-and-psychov35)); its own tone map, `c / (1 + max)`, takes any range.
- Its Render resolution steps are FSR 3.1's, 100 % being its native anti-aliasing. The picture is not sharpened by the
  passes: the Sharpness row sharpens it at the present, as every upscaler's.
- The texture LOD bias is FSR 3.1's.

## Vendor files

`longshot-builder` downloads a vendor's files only when asked (`--upscaler dlss,fsr4,xess`) and only with its license
accepted (`--accept-licenses nvidia,amd,intel`, which a launcher passes once the player said yes; `license_not_accepted`
otherwise). Each file comes from its vendor at one pinned release, is checked against its SHA-256, and is kept in the
builder's cache (`<cache>/runtimes/`) for every later build (`builder/crates/build-driver/src/runtimes.rs`). The accepted
licenses are kept in the profile's `profile.json` (`licenses`, each for its pin), so its updates need no new answer
until a pin moves. NVIDIA Streamline's headers need no license accepted (MIT) and are not downloaded: they are in the
repository, `third_party/streamline` ([the build](build.md#the-upscalers-runtimes)). Streamline's runtime is under NVIDIA's licenses and comes
only to a profile that takes it (`streamline`), with its receipt for them (`licenses.streamline`).
`scripts/fetch.py` downloads the same files for a developer ([setup](../setup.md#upscaler-sdks-optional)). How
players turn them on is in [advanced setup](../../user/advanced.md#optional-upscalers).

| Engine | `--upscaler` | What the build puts in the game folder | The game looks in, in order |
|---|---|---|---|
| DLSS | `dlss`: DLSS v310.9.16; built in from NVIDIA's SDK (`LONGSHOT_NGX_SDK` overrides it, and nothing of NVIDIA's DLSS SDK is downloaded) | `nvngx_dlss`, `nvngx_dlssg` in `ngx/` | `RX_VK_DLSS_DIR`, the game folder's `ngx`, then `%LOCALAPPDATA%\Longshot\ngx` (Windows) or `$XDG_DATA_HOME/longshot/ngx`, else `~/.local/share/longshot/ngx` (Linux). NGX takes the newest runtime it finds across them |
| FSR 4 | `fsr4`: built in from AMD's MIT headers in `third_party/fidelityfx` | Windows: FSR SDK v2.4.0 (FSR 4.1.2, FSR Frame Generation 4.0.2), `amd_fidelityfx_loader_vk.dll`, `amd_fidelityfx_upscaler_vk.dll` and `amd_fidelityfx_framegeneration_vk.dll`, with `LICENSE-AMD-FSR-SDK.md`, beside the game | `RX_VK_FSR_DIR`, the executable's folder (`bin`), then the game folder |
| XeSS | `xess` (in every Windows build) | Windows: `libxess.dll` 2.0.2.68 (78 MB), with Intel's license and notices, beside the game | `RX_VK_XESS_DIR`, the executable's folder, then the game folder |
| DLSS FG through Streamline | `dlss` on Windows: compiled from NVIDIA Streamline 2.14.16's MIT headers in `third_party/streamline` ([the build](build.md#the-upscalers-runtimes)), or from a developer's `LONGSHOT_SL_SDK=<sdk folder>` (`scripts/fetch.py streamline --accept-nvidia-license`) | For a profile that takes Streamline ([the build](build.md#the-upscalers-runtimes)): its runtime and NVIDIA's licenses beside `longshot-game.exe`. Else nothing: `scripts/fetch.py streamline --game <game folder>` puts Streamline's runtime (`sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`, `nvngx_dlssg.dll`, `NvLowLatencyVk.dll`) beside `longshot-game.exe` | Beside `longshot-game.exe` only, and only `sl.interposer.dll` with NVIDIA's signature ([below](#dlss-fg-through-streamline)) |

- A vendor DLL in the game folder that is not the pinned one (a newer one put there by hand) is left alone.
- A build without Streamline's headers (Linux, no DLSS, or a developer's `LONGSHOT_SL_SDK` with no `include/sl.h`,
  said in a note) compiles none of it (`vk_dlssg.cpp` and
  `vk_dlssg_layer.cpp` are stubs): a game folder that has Streamline's runtime beside
  `longshot-game.exe` then runs as without it. Streamline has no Linux runtime. Every Windows build with DLSS has the
  headers; only a profile that takes Streamline gets its runtime from the build. Without it, the game runs as
  a build without Streamline (no `vk: Streamline` line in the log).

- A profile keeps its upscalers in `profile.json`; `build --profile <id | dir> --upscaler ..` changes them
  (`--upscaler none` takes them out), and the next build or play builds the folder again with them.
- On Linux AMD publishes no FSR 4 runtime (a Vulkan `amd_fidelityfx_upscaler_vk.so` put beside the game stands in),
  and there is no XeSS for Linux.
- `RX_VK_FSR_DIR` and `RX_VK_XESS_DIR` are paths, which `longshot_env.txt` leaves out: set them in the environment or a
  `HOS_ENV_FILE` file. So is `RX_VK_DLSS_DIR` ([switches](switches.md#longshot_envtxt)).
- Never put NGX's core, `_nvngx.dll`, beside the game: it comes with NVIDIA's driver. Without `nvngx_dlssg.dll` in a
  folder above, frame generation takes the driver's own copy, which may be older (one that makes 1 frame at most, or
  refuses every set).

## Where a fixed share's network is left out

The fallback recognizes gameplay networks at 67%, 58%, 50%, 42% and 33% (`fixed_share_network` in
`vk_draw.cpp`). They need cooperative matrices, so `vk_shader.cpp` leaves them out on a GPU that is not NVIDIA's (unless
its 16x16x16 tiles run them), on software multiplies and without f16 shaders. `upscale_stub` then draws their output with
`fixed_share_upscale` (`shaders/fixed_share_upscale.comp`): AMD's FSR 1 EASU to the output's size, up to 2x a side. 42%
(2.4x) and 33% (3x) are beyond 2x: they are stretched linearly, as is any other program in that fallback. At 83%
(`1600x900 -> 1920x1080`), the game dispatches `9dc98871eb7fc101` (the full-size gameplay network, `gameplay_full = true`
in `upscale_stub`); when `9dc98871eb7fc101` is left out or forced to stub, `upscale_stub` bypasses `fixed_share_upscale`
(FSR 1 EASU) and uses `typed_upscale` (bilinear stretch, logging `the full-size network 9dc98871eb7fc101 is drawn by the
typed fallback`) for packed formats when linear sampling and a usable storage view are available, or falls back to the
ordinary blit otherwise, matching `gpu/vk/tests/upscale/upscale_fallback.cpp` (`9dc`, `9dc-same`, `9dc-same-no-storage`).
There is no edge smoothing of its own: the game runs its own morphological anti-aliasing before the upscale (programs
`26fe0c70`, `685adb41` and `6637ac1d`, after the tone map), so the input is already smoothed.

EASU takes the packed formats the game's scene uses. With the RGBA16F scene (Native HDR with PsychoV35) a fixed share
does not reach it and is blitted, as before.

`RX_VK_FIXED_SHARE_EASU=0` gives the plain linear stretch. A pipeline that cannot be made does too. The log says
`vk: fixed shares' upscale: ...`.

## What an engine gets

`temporal_upscale` takes the gameplay upscale's dispatch (by program key, or by a network of the same shape whose input
is this frame's scene). It checks the scene's camera, depth, formats and size, then builds one `TemporalFrame`:

| Input | Format and meaning |
|---|---|
| `color` | RGBA16F at the render size. Tone-mapped and square-root encoded (LDR), or linear light past 1 when the engine's `hdr()` says it takes native HDR |
| `depth` | R32F, 0..1. Reversed (`1 - d`) for an engine with `fsr_depth` (FSR 3.1) when the projection puts the near plane at 0; `depth_reversed` says so. Anything else reading this depth must check that flag |
| `motion` | RG16F in render pixels, towards the previous frame, jitter removed. Camera reprojection, with skinned draws drawn again with their previous bones (actor motion), and the simulated turf's blades drawn again with the direction each had the frame before, a blade found again by its root, within 20 units of the camera (`gpu/vk/dlss_turf.h`; `RX_VK_DLSS_TURF=0` leaves them the camera's motion, `=all` takes every blade), and the decorative short blades' corners of a patched copy of their mesh program drawn with this frame's and the frame before's constants (`gpu/vk/dlss_meshcap.h`; `RX_VK_DLSS_MESHCAP=0`) |
| `output` | RGBA16F at the output size (at the render size for DLAA and the native AA modes, scaled afterwards) |
| `jitter`, `jitter_phases` | This frame's sub-pixel offset in render pixels, and the sequence length (`dlss_jitter_phases`: 8 to 64 by scale) |
| `projection`, `near_z`, `far_z`, `fov_y` | The scene's projection without the jitter |
| `reset` | No usable history (see below) |

Inputs are allocated at the size the engine asks for (`in_w` × `in_h`), with the frame's part at the top left.
`RX_VK_REACTIVE=1` also builds a reactive mask for DLSS, FSR 3.1 and GSR 2 from blended draws (`vk_reactive.cpp`).

### DLSS feature size

The DLSS feature is created at the quality mode's **recommended** size from `NGX_DLSS_GET_OPTIMAL_SETTINGS`. The mode's
minimum and maximum size the input images and decide whether the existing feature can be reused. Each evaluation still
receives the frame's actual render size. Creating at the maximum makes models L and M cost more even when the render size
is smaller. DLAA creates at the output size. A render size that no mode takes is refused and logged once per size.

Quality's range holds Balanced's and Performance's sizes, so a fixed Render resolution asks for its own mode first
(`mode_wanted` in [`dlss_checks.h`](../../../gpu/vk/dlss_checks.h): 33% Ultra Performance, 50% Performance, 58% Balanced,
67%–92% Quality, 100% DLAA). A change to another mode makes the feature again once the row has held it for 30 frames. At Auto
(dynamic resolution, [`drs.h`](../../../gpu/vk/drs.h)) DRS starts at `100%` (`12/12`) on all 8 engines and forces scaled
`MaxQuality` (`drs_active_now()` sets `prefer_scaled`), keeping the feature across `100% -> 92% -> 83% -> 100%` without
recreating for DLAA; switching between fixed `100%` DLAA (`effective_fixed_native_aa()`) and DRS/scaled `100%` recreates
the feature once. `vk_dlss.cpp` tracks the requested DLAA mode (`feature_want_aa`) separately from the actual NGX mode
(`feature_aa`), so an NGX full-size `MaxQuality -> DLAA` fallback is reused across frames without thrashing.

### DLSS models

The DLSS model row (`dlss_model=`; `upscaler_rows.h` `model_preset`) sets the preset NGX is asked for. A model change
that alters the active preset makes the feature again once the row settles.

| Row (saved value) | Preset |
|---|---|
| Transformer (K) (0, default) | E below 7 GiB of VRAM in every mode, and below 9 GiB when NGX uses Quality (mode 2, including at Auto). Otherwise K. The row follows the active mode. |
| Transformer 2 (M) (1) | M |
| Transformer 2 (L) (2) | L |
| NVIDIA default (3) | `0`: the runtime picks per mode, so a runtime update can change it |
| CNN (E) (4), CNN (F) (5) | E, F |

`RX_VK_DLSS_PRESET=<letter>` (either case) or `0` wins over the row for one run, and the row shows
`Preset <letter> (RX_VK_DLSS_PRESET)`. The log's `vk: NVIDIA DLSS: ... preset <letter>` line is what was asked for; with
`RX_VK_DLSS_LOG=1`, NGX's `Using App hint Preset <letter>` lines are what it took.

### FSR 4 models

The FSR 4 model row (`fsr4_model=`; `LONGSHOT_SET=system/graphics:fsr4_model=auto-amd-s|lite-int8` over it for one run) picks AMD's network: Auto lets
AMD's own `IsSupported` choose (FP8 on RDNA 4, full INT8 on RDNA 3 and Strix Halo, the Navi 2 INT8 model on RX 6000, Lite
on Strix Point and Van Gogh); Lite forces the INT8 Lite provider.

The hook is for one file: FSR SDK 2.4's `amd_fidelityfx_upscaler_vk.dll` (4.1.2.4555), named by the SHA-256
the builder (`build-driver` `runtimes.rs`, checked against the table by its test) and `scripts/fetch.py` pin for it
(`fsr4_models.cpp`, `kKnown`). `fsr4_models::load_known` hashes the file beside AMD's
loader; only when it is that file does it load it from that path (before the loader asks for the name, so the loader's
own load finds this module), pin it, check that the module's file is the one hashed, and scan it. Any other file is not
loaded here and not scanned. `fsr4_models::install` then patches only each provider's `IsSupported` entry (`vtable[2]`),
after the 4.1.2 vtable shape check, and only in this process's copy; without the known library, with a shape that is not
understood, or with a vtable that changed under the scan, nothing is written (Auto). Once the loader has listed its
upscalers, `known_module_is_loaders` checks that the module under that name is still the one that was checked, and
otherwise the hook answers as AMD does (`release`). A newer AMD file is Auto only until its layout is read and its
SHA-256 added. The log's `vk: AMD FSR 4: models:` lines say what was found. Linux has no Lite provider: the row is hidden
and the switch does nothing.

Where AMD's library lists no FSR 4 for the GPU (its own `IsSupported` says no for every model: an NVIDIA or Intel GPU, a
Radeon AMD names for none) and the Lite provider is hooked, `load` asks the list again with Lite answering and, when
FSR 4 is listed then, runs every context on it (`g_standin`): FSR 4 is offered, the model row is not shown, AMD GPUs tune
it (selective Wave64 and direct unrolling; `LONGSHOT_SET=system/upscaling-settings:fsr4_tune=Off` disables tuning), non-AMD GPUs run AMD's own shaders, and the
log says `INT8 Lite stands in`. `RX_VK_FSR4_STANDIN=0` leaves FSR 4 off there, as it was.

### DLSS's log and memory

NGX starts on demand: when the menu asks whether DLSS can run (`dlss_probe`), at the first DLSS evaluation, or at
DLSS frame generation's first set. A log from the title screen may have no NGX lines yet.

NGX's own lines always come to the game, never to NGX's log files (the game folder's `ngx` is read only in the sandbox).
Without a switch the last 64 are kept and written to `longshot_log.txt` only when NGX fails to start, under
`vk: NVIDIA DLSS: <why>: NGX's last N lines:`, so a player's first log already says why. The same goes for the question
asked when the device is made, which device extensions DLSS frame generation needs (`dlss_fg_device_extensions`): it comes
before the start-up screen, so it is the one NGX answer a launcher's log holds, and its 0xbad00001 is either a GPU frame
generation does not run on (an RTX 30 or older) or NGX not learning the GPU's architecture ("unsupported hw detected").
NGX may not say its lines that early; none under the line is no answer. `RX_VK_DLSS_LOG=1` sends every
line in as it comes, as `ngx:`. Two kinds look like errors and are not:

- `failed to load NGXCore: 126`, twice: NGX looking for `_nvngx.dll` and `nvngx.dll` beside the game, which are not there
  on purpose, before it loads the driver's.
- `Feature ... failed to load from cache`: NGX finding no model among its own downloads
  (`C:\ProgramData\NVIDIA\NGX\models`) before it uses the game folder's `nvngx_dlss.dll`.

DLAA draws the 3D at full size, and DLSS and DLAA add images of their own beside the game's. On an 8 GB card, busy
areas can pass the driver's allowance and stutter; Quality or Balanced is safer there. The `vk: status:` line (every 600
frames) shows the video memory in use against the allowance, with DLSS's images, jitter and actor motion appended while
it draws, and `vk: over the driver's video-memory allowance` says when the game passed it.

For a controlled K/E comparison on an 8 GiB RTX card, use the same runtime and options file for both sides. Set its
Upscaler to DLSS and Render resolution to 67% (Quality), and set the Output resolution for each pair of runs. Leave
`RX_VK_TEST_VRAM_MB` unset so the card's real memory is measured. Pin program loading to Start on both sides so the
slow-load marker cannot change the mode between runs:

```sh
python -I scripts/dev.py ab --scene hyrule-field --options dlss-quality.ini \
  --a RX_VK_DLSS_PRESET=K --b RX_VK_DLSS_PRESET=E --separate --allow dlss_model --set RX_VK_LOAD=start
```

Check each run's `vk: programs are loaded` and `vk: NVIDIA DLSS: feature ... made` lines in the write-up. The DLSS
`vk: status:` lines report NGX allocations as `its own ... MB` when NGX reports a value. Use the same measured windows
to compare texture evictions, stalls and frame times.

### The RGBA16F scene

While the scene buffer is RGBA16F (a mod asks for it with Native HDR: the hdr system mod with its PsychoV35 tone mapper;
`settings/options.h scene_rgba16f`, the host's answer), the network's input and output are RGBA16F instead of packed B10G11R11.
DLSS/DLAA, FSR 4 and its native AA, XeSS and its Native AA, FSR 3.1 on the chain and GSR 2 take that scene
(`takes_rgba16f_scene`), and so does FSR 3.1 interpolation's admission. (`RX_VK_PSYCHOV35_DLSS` is gone: the route is
the scene's format, nothing else.)

- The network's colour is perceptual even when stored as RGBA16F. The prep pass still decodes it to linear light. The
  typed RGBA16F output pass writes the engine's linear result without encoding it again.
- The route waits until the engine's HDR feature or context exists (`the RGBA16F scene waits for the native HDR ... context`).
  `RX_VK_FSR4_HDR=0` and `RX_VK_XESS_HDR=0` keep those engines on their LDR contexts.
- FSR 3.1's legacy path (`RX_VK_FSR3_CHAIN=0`) does not take RGBA16F. The TAAU stand-in and Off accept the matching
  RGBA16F pair on their own paths, without the switch.
- The log names the route: `vk: RGBA16F scene <engine>: RGBA16F linear route; scene format ..., network input 97, output 97`.

The RGBA16F output shader header is generated by `mise run shaders`; `gpu/vk/tests/upscale/rgba16f_scene.cpp`
checks it.

## Sharpness

The Sharpness row (`vk_sharpen.cpp`, `shaders/sharpen.comp`) is AMD's RCAS over the gameplay upscale's output, whichever
upscaler wrote it: after the mods' world layer and before their screen effects, ReShade, the HUD and frame generation's
HUD-less copy. FSR's own sharpening stays off, so the scene is sharpened once. At 0 nothing runs.

- The picture is linear, and RCAS wants 0 to 1 in even steps to the eye: it is square-root encoded with 1 at the paper white,
  or, past it in Native HDR, at the brightest light around the pixel. HDR under the paper white is sharpened as SDR is, and
  no light is made brighter than the brightest beside it.
- The packed picture (B10G11R11) has few bits: what is written is put on its nearest step, so what did not change stays.
- The scene's depth lowers it: nothing on the sky (the depth's far end, where nothing was drawn), less from 30 m to 200 m,
  less on an outline against something far behind. The depth's jitter is taken out, and each rule is by five of its texels.
  A frame with no scene depth, or a picture upscaled from another size, is sharpened evenly; `RX_VK_SHARPEN_DEPTH=0` always.
- The RGBA16F scene (PsychoV35) with the game's own upscaler is sharpened too, though nothing else here takes that picture:
  its camera is kept for the Sharpness row alone (`temporal_sharpen_pair`).
- `vk: sharpness:` in the log says what it runs at; `m sharpen` is its span in `RX_VK_PASS_TIMING`.

## Temporal history

The chain starts a new history (`reset`) in the same frame when any of these holds:

- it is the first frame, or more than two frames have passed since the last evaluation;
- camera reprojection fails: a non-finite input or result, or a coefficient outside float range
  (`dlss_math::reprojection`). Without a valid reprojection, the old picture has no mapping to the new camera;
- the camera cuts (`dlss_math::camera_cut`, through `temporal_camera_cut`): 75 points across the screen, at 2, 8 and 32
  units from the camera, are taken back to the frame before, and fewer than 15 of them were on its screen at about the
  same distance (within 1.25 times). In the game a cutscene's next shot leaves 0 to 5 seen, and the camera's quick swing
  behind Link 25 to 36 a frame: the swing is not a cut, nor is a turn of 45 degrees in one frame; a turn of more than
  about 65 degrees or a jump of about 8 metres along the view is. That frame has no motion either, so every user of
  the motion starts again together: the engines and DLSS 5 (`f.reset`), DLSS Frame Generation through NGX (`f.reset`)
  and through Streamline (the motion), and FSR 3.1's frame interpolation, whose own inputs (`vk_fsr3_inputs.cpp`) ask
  the same test. The log says `vk: upscaler: a camera cut at frame N (K so far)` for the first 20 cuts of a run, then
  for every 100th (a cut is counted every time, logged or not); `RX_VK_DLSS_CUT=0` turns the test off for an A/B;
- a different engine draws (the previous engine is released);
- the engine made its feature or context again (`prepare` returned 2);
- the scene's format, the RGBA16F scene's route, or DLAA's before/after-bloom position changed. A change of position
  starts the engine's history alone: the camera and the actors are the same either side of the bloom, so that
  frame's motion is reprojected from the frame the engine drew at the other position (`moved`), not zeros;
- the previous evaluation failed with `retry` set.

Valid consecutive camera motion keeps history: walking, riding, the hookshot's pull, the camera's swing behind Link and
a fast turn of the camera are not cuts.

After 120 frames with no engine evaluation (menus, Off), `temporal_idle` releases the engine's feature or context and the
chain's images.

## The game's own anti-aliasing

The game anti-aliases the 3D itself, after its tone map and before the upscale: `26fe0c70ab9fc547` finds the edges,
`685adb41edc19de7` makes blend weights from them, and `6637ac1d052d22d4` blends and encodes the picture the upscale takes.
It runs with the game's own upscaler, with Off, with MAKO Scaler, and at 100%, while the **Anti-aliasing** row
(`system/graphics:game_aa`) is Game's own.

With the row Off, or while NVIDIA DLSS or DLAA draws that upscale (`temporal_dlss_drawing`: in this frame or the one or two before), the
weights dispatch is replaced by a clear of the weights image, so the third program passes the picture through
(`game_aa_left_out` in `vk_draw.cpp`). The edge dispatch still runs: a weights dispatch that is not replaced then always
has this frame's edges. The row takes effect at once. DLAA before the bloom runs before the tone map, so with Game's own
the pass stays there. In stills at the Market, DLAA given the unsmoothed picture kept more texture detail with edges as
clean. The other engines keep the pass: how they hold up in motion without it has not been judged.
`RX_VK_DLSS_GAME_AA=1` runs the pass under DLSS too; the row's Off holds over it. The row is the game's pass alone: an
upscaler's own smoothing stays, the FXAA of the gameplay network's stand-in with it (`RX_VK_TAAU_FXAA`).

## Camera jitter

The jitter is applied in the game's code (the hook sites `jitter.view*`, the core's engine callbacks in game/crates/game-core/src/engine.rs): the scene's projection gets a Halton (2, 3)
sub-pixel offset in its uniform buffers only, so shadows and culling see the unjittered camera.

1. After each evaluation, the chain publishes one `MkwVkJitter` (render width, height, sequence length) in a
   `TemporalJitter` ([`temporal_jitter.h`](../../../gpu/vk/temporal_jitter.h)). It has its own small mutex, never the
   upscaler's GPU/NGX lock. A sample older than 30 renderer frames reads as inactive (all zeros).
2. The host calls the renderer's `jitter_sample` callback once per present (`hos_dlss_jitter_clip` in
   [`host/rx_backend.c`](../../../host/rx_backend.c)) and caches it for every view of that frame. The chain's sample wins;
   FSR 3.1's own-inputs sample is the fallback.
3. The renderer reads the applied offset back from the camera's uniform buffer, so the host only has to pick offsets.

Use the batch callback, not three scalar option queries: a resize between them gives an incoherent sample.
`RX_VK_DLSS_JITTER=0` and `RX_VK_FSR_JITTER=0` turn the jitter off.

## Texture LOD bias

The game draws its 3D at 3/4 of the output and biases its world materials' samplers by -0.5 for that. An upscaler
drawing from another share adds to the samplers the game biases below 0 (`upscale_lod_bias` in `vk_draw.cpp`,
`upscale_lod_bias_for` in `upscaler_rows.h`):

| Upscaler | Added bias |
|---|---|
| DLSS, DLAA, FSR 3.1, FSR 4, FSR 4 Native AA, GSR 2 | `log2(share / 0.75) + offset`, offset -1: NVIDIA's DLSS guide and AMD's FSR 3.1 / FSR 4 specification, the output's detail and one mip step finer, resolved over frames (Quality -1.17, Performance -1.58, Native AA / 100% -0.58, Auto -1) |
| XeSS | `log2(share / 0.75)` below 75%; 0 at Auto and above |
| The game's own, Off, XeSS at `100%` (XeSS Native AA) | 0 |

The bias is part of every sampler's key: the Upscaler, Render resolution and Quality preset rows make the samplers
again. `RX_VK_UPSCALE_LOD_BIAS=0` adds none; `RX_VK_DLSS_LOD_OFFSET=<steps>` sets the DLSS / FSR offset for a run (clamped to
-3..0; `0` gives the render size's own detail).

## Resources and failures

| Rule | Where |
|---|---|
| FSR 3.1 and FSR 3.1 interpolation take their constants from a slice of the recording's upload stream (`uniform_upload`), never a ring sized by CPU frames. No room means the evaluation is rejected before it touches history | `vk_fsr3.cpp`, `vk_fsr3fi.cpp` |
| Images from an old size are retired on the GPU timeline (`vk_retirement_value()`), freed once `vk_timeline_completed()` passes it. A zero ticket (no timeline) is never freed early | `drop_image`, `free_dead` |
| Engine resources released while work may be in flight go through `temporal_later` | `vk_temporal.h` |
| A failed DLSS feature creation is not retried until a DLSS setting changes (`dlss_retry`), except one refused for want of video memory: it is tried again after 600 frames, at most three creations, then the refusal stays; any other result is final at once | `vk_dlss.cpp` `prepare`, `dlss_checks.h` `retry` |
| `prepare` returning -1, or a failed `evaluate` without `retry`, disables the engine for the run; the game's network draws from then on | `draw_engine` |
| An image refused to FSR 3.1 interpolation is tried again after 120 presents that ask for it, twice as long after each new refusal, at most 3600; at once at another display size or presented format, or after frame generation off and on. A made frame's image refused: the sets that fit are still made and the history is kept, a larger set is the built-in interpolation's | `vk_fsr3fi.cpp` `ensure_made`, `prepare`, `off` |
| DLSS and FSR 3.1 set `retry`: a failed evaluation drops that frame to the network and resets history. DLSS remakes its feature after 30 failures in a row | `kEngine`, `kChainEngine` |

General rules for retirement, mapped memory and failed creations are in
[architecture](architecture.md#rules-for-resources-and-presentation).

## Frame generation

The Frame generation row (`opts.framegen`: 0 Off, 1 Auto, 2–8 a fixed multiplier) and the Frame generation by row choose
who makes the frames. `framegen_record` in [`vk_framegen.cpp`](../../../gpu/vk/vk_framegen.cpp) tries, per set:

| Order | Maker | Inputs | When |
|---|---|---|---|
| 1 | NVIDIA DLSS Frame Generation (NGX) | The chain's depth, motion and camera, copied by `dlss_fg_inputs` after a successful evaluation; the picture from before the HUD ([below](#the-hud-for-dlss-fg-ngx)) | Fixed multiplier only, up to the runtime's most frames + 1 (`dlss_fg_most`); Auto runs as one where its 2x fits (below). Needs a temporal upscaler drawing; without one the set is skipped with `FG_SKIP_INPUTS` |
| 2 | AMD FSR 3.1 interpolation | Its own scene depth and camera motion, replaced by the chain's motion when the chain makes one (`temporal_fg_inputs` makes it even with no engine drawing) | FSR 3.1 FG chosen, or DLSS FG where DLSS-G does not run (`fsr3fi::frames_wanted`). Fixed or Auto |
| 3 | Built-in interpolation | Colour only: block-matched optical flow (`framegen_radius`, the developer mod's) | Whatever the others did not make |

With DLSS FG chosen and no upscaler picture (the game's menus, movies, loading screens), the set is shown as the game's
frame alone (`dlss_fg_holds`, `FgMaker::DlssPaused`), not handed to another maker.

### Auto by DLSS FG

DLSS-G makes fixed multipliers only. With DLSS FG chosen and NGX's answer in (`dlss_fg_most` > 0), Auto runs DLSS-G at
a fixed multiplier: `framegen_now` gives it, so the sets, the pacing (`fixed_dues`, `pace_lead`), `dlss_fg_inputs` and
V-Sync Auto's FIFO (`swapchain_dlssg`) are a fixed multiplier's.

- **The rule** (`framegen_rows.h` `auto_dlss_multiplier`): the highest M from 2 to the runtime's most + 1 with
  cap × M ≤ refresh × 1.005, the refresh from `display_refresh_mhz` (60 Hz when not known; the Visual FPS target,
  `framegen_target_row`, where that is lower) and the cap from `frame_rate_cap_now`. The slack takes a /1.001 mode (119.88 Hz) as its round rate. Uncapped takes 2x from 120 Hz. Where 2x
  does not fit (the rule's 1), Auto stays the renderer's own: a frame for each refresh, by FSR 3.1 or the built-in one.
- **When it is taken** (`auto_settle`, in `framegen_auto_dlss_update`, once a present on the replay's thread before
  `framegen_record`): the rule's value once it has held for 2 s, so a refresh that comes and goes does not make the sets
  and the swapchain again each time. At once on choosing Auto, at NGX's first answer and when DLSS-G stops making
  frames. The value is one atomic (`auto_dlss_settled`), written by that thread alone. The log says each change
  (`vk: frame generation: Auto by DLSS FG at ...`).
- **DLSS-G's feature** stays made while Auto is the renderer's own because 2x does not fit (`framegen_auto_dlss_keeps`,
  in `do_present` before `dlss_fg_idle`): making it on the way back took 139 to 246 ms on the replay's thread, and
  letting it go 39 to 69 ms (an RTX 4090), a long frame at each change of the cap. Its video memory stays taken
  meanwhile (0.5 to 0.6 GB at 5120x1440). It is kept only once Auto has run DLSS-G since it was chosen: a feature a
  Fixed multiplier made is let go when Auto comes at 1 (on a 60 Hz display, say, where the way back is cap 30 alone).
  Off, a fixed multiplier and the rule's 0 (DLSS FG makes no frames) let it go, as before. The first time Auto reaches
  DLSS-G in play still makes it. The display's refresh is read for Auto alone: Off and Fixed ask Windows nothing for it.
- `RX_VK_FG_AUTO_DLSS=0` keeps Auto the renderer's own. Under NVIDIA Streamline (`dlssg_active`) none of this runs: its
  own rows decide.
- The Frame generation row reads `Auto (DLSS FG)`; the Frame generation by row says why DLSS FG does not make Auto's
  frames (`framegen_auto_dlss_why`: 2x past the display, not said with a Visual FPS target set, or the switch).

The shared frame-generation history and output images use `RGB10A2` for Native HDR (PQ) and `RGBA8` for SDR input.
The format follows the frames through generation and presentation. A format change drains the pending sets and restarts
interpolation history. If the device cannot use the 10-bit storage images, Longshot presents the original HDR frames.

FSR 3.1 interpolation ([`vk_fsr3fi.cpp`](../../../gpu/vk/vk_fsr3fi.cpp)) is AMD's passes compiled from patched copies
of the SDK headers (`patches` in `gpu/vk/shaders/recipes.toml`; `third_party/` is unchanged). The patches read each made
frame's place `t` from the constant block's padding word, so any multiplier works, not only the midpoint. Optical flow
and the dilated inputs run once per game frame, the rest once per made frame. It is called every present, even with no
frames to make, so its history is always the previous frame.

### Its history and colour

- A reset (`Inputs::reset`, a skipped sequence number, a change in PQ encoding, peak luminance or HUD-less mode) makes no
  frames that present; the caller shows the game's frame.
- The captured present can hold PQ codes in UNORM storage. Both presentation paths pass `native_pq`; the interpolation
  and optical-flow constants then get transfer function 1 and 0..the HDR peak in nits. SDR uses transfer 0 and 0..1.

### The HUD

The game draws its HUD into the same picture as the scene, after the gameplay upscale.

1. `framegen_hud_before` copies the picture right after the upscale writes it, whoever drew the upscale.
2. At the present, `hud_source` (`shaders/fg_hud.comp`) finds the HUD as what the game drew since.
3. In SDR and Expanded HDR, by default (`RX_VK_FSR_FG_HUDLESS`, on) FSR 3.1 interpolates the HUD-less copy, and the HUD
   is laid over each made frame. With `=0`, the HUD is instead marked in the source's alpha (`Inputs::hud_mask`) and kept
   in place. Native HDR uses the marked, presented PQ frame when a copy is available, regardless of this switch.
4. In SDR and Expanded HDR, the HUD layer (`RX_VK_FSR_FG_HUD_LAYER`, on): the game blends its HUD as `D = B + T × S`, so
   from this frame's and the frame before's pictures before and after the HUD, `hud_layer` (`shaders/fg_hud_layer.comp`) fits per pixel how
   see-through the HUD is (T) and its colour (B), kept from frame to frame. FSR 3.1 is given the HUD-less colour as its
   present, and `shaders/fg_hud_composite.comp` lays `B + T ×` the made frame's own scene over each made frame; where T
   isn't known yet, the presented pixel. With `=0`, the presented frame is laid over as it is, and the real frame's
   scene shows through the HUD's see-through parts. Native HDR does not use the layer, regardless of this switch.
5. With no copy this frame (no gameplay upscale, or a picture that is not the presented size), the patched passes guess
   the HUD as pixels unchanged while the scene moves. `RX_VK_FSR_FG_HUD=0` runs AMD's passes unpatched, the HUD moving
   with the scene.

The copies are made while `framegen_hud_wanted()` (`vk_draw.cpp`'s `upscale_picture` asks it too): FSR 3.1 asked
(`fsr3fi::frames_wanted`, also true at DLSS FG, for the sets DLSS-G does not make), or DLSS FG through NGX making the
frames (below).

### The HUD for DLSS FG (NGX)

Given the presented picture alone, DLSS-G can move the HUD (the hearts, the minimap and its arrow, the button prompts)
with the scene's motion in the frames it makes (#1075). NGX takes a HUD-less colour for this (`HUDLess`: the scene
before any UI, the back buffer itself wherever no UI is), which is exactly `hud.hudless` above.

1. `framegen_record` gives `hud.hudless` to `dlss_fg_frames` (`DlssFgHud`) when `hud_source` made it this present, and
   `dlss_fg_frames` gives it to NGX as `pHudless`, at the back buffer's size and format (`RGBA8`, `RGB10A2` in Native
   HDR). Not on a present without a copy (a menu, a movie). `RX_VK_DLSS_FG_HUDLESS=0` gives the picture alone, as before.
   It does not follow FSR 3.1's own `RX_VK_FSR_FG_HUDLESS`.
2. Native HDR: the copies are the game's linear picture (`RGBA16F`) and the frame is the game's own HDR10 picture (PQ,
   Rec. 2020), so `hudless_pq` (`shaders/fg_hudless_pq.comp`) writes the scene under the HUD again, encoded as HDR10
   as the standards have it and as Longshot's own HDR10 output encodes a linear picture (`hdr_encode.comp`'s Expanded
   mode with no highlight gain, `vk_paint.cpp` `hdr10_of`): Rec. 709's primaries to Rec. 2020's (ITU-R BT.2087), 1 at
   the paper white (`HOS_OPT_HDR_WHITE`, the white the game is given too), then per channel ST 2084's PQ (ITU-R
   BT.2100) of the light over 10000 nits. Where no HUD is, the HUD-less picture is the presented frame itself.
   The log says it once (`vk: DLSS Frame Gen (NGX): Native HDR: the HUD-less picture under the HUD encoded as ...`). If
   its pipeline is not made, Native HDR gets no HUD-less picture.
3. The copies are made for DLSS-G itself where FSR 3.1 does not ask for them (`RX_VK_FSR_FG=0`, a GPU FSR 3.1 does not
   run on): `dlss_fg_takes_hud` (DLSS FG asked and running on a temporal upscaler, `dlss_fg_most() > 0`, at a
   multiplier of 2 or more, `framegen_now() >= 2`: a Fixed one, or Auto's by DLSS FG). Without FSR 3.1 the HUD layer is
   not made for it.
4. `RX_VK_DLSS_FG_UIR=1` (off, for an A/B): NGX's UI recomposition is asked at the feature's creation
   (`UserInterfaceRecompositionEnabled`), and each set is also given the HUD alone as `pUI` (`hud_ui`,
   `shaders/fg_hud_ui.comp`, `RGBA8`): how opaque each HUD pixel is, `1 - T` where the HUD layer knows its
   see-through amount, else 1, and its colour premultiplied so that `ui + (1 - a) × hudless` is this frame. DLSS-G then
   makes its frames from the scene alone and lays the HUD back over them. The layer is made for it then. A feature with
   UI recomposition wants the HUD alone with each HUD-less picture, so a set without it (its pass or image not made, no
   copy this present, Native HDR, where no HUD alone is made) is made by a feature without UI recomposition, made again
   so; after 6 such changes in a run UI recomposition stays off (`kFgUirChangesOff`, the log says it).
5. NGX's 600-present line counts the sets DLSS-G made with the HUD-less picture (and with the HUD alone).

What the copies cost at the output size: `hud.before` and `hud.after`, two of each at the picture's size and format
(`B10G11R11`: 4 bytes a pixel; `RGBA16F`: 8), `hud.source` and `hud.hudless` (4 bytes), and with the layer `hud.fit`
(8) and `hud.layer` (4, or 8 in HDR): 36 bytes a pixel in SDR, about 133 MB at 2560×1440 and 300 MB at 3840×2160. At DLSS
FG on a GPU FSR 3.1 also runs on (`fsr3fi::capable`), all of them were made before the HUD-less picture was given, for
FSR 3.1's fallback: giving it adds nothing. Without FSR 3.1, 24 bytes a pixel without the layer; `RX_VK_DLSS_FG_UIR=1`
adds `hud.ui` (4) and the layer.

DLSS FG through Streamline (below) is given the same HUD-less picture, in the swapchain image's form: its frames are
made at Streamline's present, not in `framegen_record` (**The HUD** there).

### DLSS FG through Streamline

In a Windows build with NVIDIA Streamline's headers (every Windows build with DLSS), with Streamline's runtime beside
`longshot-game.exe`, DLSS FG's frames are made and presented by Streamline's DLSS-G plugin
([`vk_dlssg.cpp`](../../../gpu/vk/vk_dlssg.cpp)) instead of NGX's DLSS-G called from `framegen_record`. The Frame
generation rows ask for it, and where both can run, the DLSS FG through row (`dlss_fg_through`, below) chooses
Streamline or NGX.

**When it starts.** Streamline hooks the instance, the device, the swapchain and the present (manual hooking), so
`dlssg_load` runs before Vulkan is loaded (`load_global`) and decides from the settings the run started with (`settings_start()`)
([`dlssg_rules.h`](../../../gpu/vk/dlssg_rules.h)): Frame generation Fixed, Frame generation by DLSS FG and the Upscaler
DLSS or DLAA (`kStreamlineUpscalers`; `RX_VK_DLSS`, `RX_VK_FSR4`, `RX_VK_XESS` and `RX_VK_FSR` over the row, in
`temporal_mode`'s order), and DLSS FG through at Streamline (`dlss_fg_through=0`, the default; at NGX the log says
`vk: Streamline: not started: the DLSS FG through setting chooses NVIDIA's NGX`). With another Upscaler the frames are
made as without Streamline: NGX's DLSS-G where that Upscaler's engine runs, else the renderer's own frame generation. FSR 3.1 and XeSS, which run on an NVIDIA GPU, so do
without Streamline's pacing: a choice, to extend `kStreamlineUpscalers` if one of them should have it. Started with FSR 4
on an NVIDIA GPU, Streamline gave up, and its DLSS-G plugin still presented every frame through a swapchain of
its own: the present call took 0.9 ms instead of 0.09, and the frames reached the screen less evenly and about 3 ms later. `RX_VK_DLSSG=0`,
`RX_VK_DLSS=0`, `RX_VK_DLSS_FG=0`, `RX_VK_FRAMEGEN=0` and `--prepare-shaders` each keep it off. Then, in order:
Streamline's files beside `longshot-game.exe`, an NVIDIA adapter (DXGI), NVIDIA's signature on `sl.interposer.dll`, that its plugins can resolve their own folder and NVIDIA's models folder
(`folder_resolves`), `slInit`, and `slIsFeatureSupported` for DLSS-G. Any no leaves the run exactly as a build
without Streamline.

The folders: each plugin calls `std::filesystem::weakly_canonical` on both as it loads. Where Windows refuses that to the
sandboxed game (seen on one PC, an RTX 4060), the plugin is left half loaded and the game faults. So the same calls
(`CreateFile2`, `GetFinalPathNameByHandleW`) are made first, of a folder that is not there on its parents too, as the
library does, and the log names the one refused:
`vk: Streamline: cannot be opened (CreateFile2, error N): <folder>` or `has no final path (GetFinalPathNameByHandleW,
error N; its NT form: N): <folder>`, then `not started`. Which call that PC refuses is not known yet. When it started,
`sl.interposer.dll`'s `vkGetInstanceProcAddr` is the renderer's loader for the whole run.

| State | `dlssg_loaded()` | `dlssg_active()` | What runs |
|---|---|---|---|
| Not started | no | no | NGX's DLSS-G and the renderer's own frame generation, as without Streamline |
| Running | yes | yes | Streamline's DLSS-G and Reflex. `framegen_now()` is 0, `framegen_on()`, `fsr3fi::frames_wanted()` and `vk_reflex.cpp`'s own Reflex are off, NGX's DLSS-G is not asked, every present is made on the render thread (`present_thread_on`) |
| Gave up | yes | no | Streamline said no for the GPU the renderer chose (`dlssg_device`), its plugins did not load (`dlssg_device_made`), or the rows ask DLSS FG while the Upscaler row's engine does not run here (DLSS or DLAA without its runtime) (`temporal_wanted()` false on a game frame with the Insert menu closed, `dlssg_before_present`: its runtime or DLL missing, NGX's answer). The renderer as without it, over Streamline's loader, which passes every call on; but every present stays on the render thread for the run (`present_thread_on` is settled once, on `dlssg_loaded()`) |

**A restart.** A change of the rows that brings Streamline in, or takes its frames away (Auto, Built-in FG or FSR 3.1
FG while it runs: no other frames can be made beside it), applies at the next start. The Frame generation by row
carries it (`dlssg_restart_needed` is its restart value), so closing the menu asks, and its line says what the restart
changes; the restart line and question call it Frame generation (Streamline) (the row's `restart_name`: Frame
generation and the Upscaler change it too). Frame generation Off needs none. A restart the DLSS FG through row alone
takes (`dlssg_rules::through_restart`: with that row as the run started there would be none) is that row's own
(`dlssg_through_restart`, said as `LS_FG_THROUGH_RESTART`, the row's `restartWhen`; `dlssg_restart_needed` leaves it
out), so one row says After restart.
The row only decides the start: changed while Streamline runs, Streamline goes on making the frames until the
restart (`asked()` still holds). Once Streamline's loader is the
renderer's (Running or Gave up), the Upscaler row's change to another Upscaler than DLSS or DLAA waits for the restart
too: DLSS goes on until then
(`dlssg_upscaler`, which `temporal_row` asks in place of the row for `temporal_mode`, `temporal_off`, `fsr3_chosen`,
the preview and the report), and the row says After restart (`upscaler_waits` is its restart value). Changed to FSR 4
at once, Streamline gave up and its DLSS-G plugin still presented every frame. A change between scaled DLSS and fixed
`100%` DLAA (changing Render resolution under DLSS), or any change without Streamline, is at once.

**The DLSS FG through row** (the graphics mod's `dlss_fg_through` in
[`game/mods/graphics/mod.toml`](../../../game/mods/graphics/mod.toml): `dlssg_through_row`, `dlssg_rules::through_row`,
sent as the renderer status's `fg_through`, which its `hideWhen`, `lockedWhen`, `hintWhen` and `textWhen` read; the
start reads it from the run's settings, `saved_rows`, and the rows from the game's snapshot now, `rows_now`). Shown
where DLSS FG's frames could be made both ways: `could_start` (Streamline's files beside `longshot-game.exe` with NVIDIA's signature,
the same `verifyEmbeddedSignature` as `dlssg_load`'s: its answer where Streamline started, else made once at the start
on a thread of its own, never on the menu's, as WinTrust can take long building the certificate chain; `signed_ok`
reads it; an NVIDIA GPU; DLSS FG running here as far as NGX knows) and NGX's DLSS-G runtime in a folder NGX looks in
(`dlss_fg_runtime_found`: under Streamline NGX's DLSS-G is never asked, so the file is what says NGX could make the
frames), with Frame generation on by DLSS FG and a temporal Upscaler; the rows are asked first. Locked, its line saying
why: `RX_VK_DLSSG=0` (NGX for the run, the row reads NGX), Frame generation's Auto, an Upscaler Streamline is not
started with. A saved NGX needs NGX's DLSS-G runtime (`through_saved`): without it (the launcher's builds share one
options file) the start and the rows take Streamline, and the log says so. A run started at NGX keeps the row where
NGX's own DLSS-G says no (`through_offered`, `through_could`: Streamline's files and DLSS running are enough), so a
player can choose Streamline again without editing the options file.

**What the menu says.** Running, DLSS FG's name on the Frame generation by row is DLSS FG (Streamline)
(`framegen_dlss_name`); the FPS counter says DLSS FG (`framegen_maker_name`: under the banner while the menu is open, a
longer name covers the help box's title at Large in a 16:9 window). The row's line at DLSS FG says Streamline makes the
frames, and where the rows take the restart that stops it, that no frames are made until then (no other maker runs
beside it, and the rows ask it for none), and NVIDIA Reflex's line says Off is On (whatever DLSS-G makes: Streamline
keeps its Reflex on while it runs), at On + Boost that the GPU's clocks are kept up, and, at Off as at On, the frame
limit below only while DLSS-G makes frames (not with Frame generation Off, nor paused in the game's own menus), for the
menu closed: the line is read with the Insert menu open, which turns DLSS-G off and the limit with it. Not started,
where it could start (its files there, DLSS FG running here as far as NGX knows) and the rows ask DLSS FG with a
temporal Upscaler other than DLSS or DLAA (FSR 3.1, FSR 4, XeSS; no switch choosing it), NGX makes the frames and the
row's line says DLSS or DLAA brings Streamline in (`dlssg_upscaler_keeps_out`, `dlssg_rules::upscaler_keeps_out`). The
row's help says both restarts: the choice waits for one where Streamline makes the frames, and where it could make them
(not started, could start) the choice is at once, with NGX's frames, and a restart brings Streamline in. A game without
Streamline, its files missing, `RX_VK_DLSSG=0` or a Streamline that gave up say nothing of it; with `RX_VK_DLSS_FG=1`
the row's line says that switch chooses, as without Streamline (the choice still reads DLSS FG (Streamline) while
Streamline makes the frames).

**Each frame.** `dlssg_sleep` after a present (the next frame's token, Reflex's sleep, the simulation-start marker);
`dlssg_inputs` from the temporal chain once its engine drew (depth and motion tagged, the camera's constants);
`dlssg_hold` before a game frame's present, after its acquire and its copy's submit (with Threaded rendering Off the
present is the game's own thread's, and nothing is held: no hold, no toggle); `dlssg_before_present`, which turns DLSS-G
on for a game frame with inputs and off for the Insert menu, the window's own presents, 60 game frames without inputs,
or rows that no longer ask, and gives up when the Upscaler row's engine does not run. The
other latency markers come from `vk_reflex.cpp`'s hooks. NGX starts once in a process, and under Streamline that start
is `sl.common`'s: `dlssg_load` gives Streamline the folders `vk_dlss.cpp` names for DLSS's runtime, or DLSS itself
fails with 0xbad00004.

**The HUD** (#1075, as for NGX above). DLSS-G makes its frames from the swapchain image, the HUD in it, so it is given
the picture from before the HUD as its HUD-less colour (`kBufferTypeHUDLessColor`). Streamline wants that in the
swapchain image's own form: the same size or extent, colour space and post-processing. While DLSS-G makes frames
(`dlssg_making() == 1` and the Insert menu closed, `dlssg_takes_hud`), `framegen_hud_before` copies the picture before
the HUD as it does for FSR 3.1 and NGX, and `do_present` makes the picture's sampled view even where its own present
does not scale it (SDR at the window's size). At each game frame's present, `present_image_with_trial` calls
`framegen_hudless_for_dlssg` after the picture's own copy into the swapchain image. It copies this frame's crop through
that view into an image of its own (`hud.frame`,
`RGBA8`, `RGB10A2` in Native HDR, made by `fg_copy`), makes the HUD-less picture from it with the same passes as for
NGX (`hud_source`, `hudless_pq` in Native HDR), then takes it the way the picture just went: the window's scale pass
(`framegen_scale`), the HDR pass (`framegen_hdr`), into the picture's place in an image of the swapchain's size and
format (`hud.bb`, black beside it, as the bars). `dlssg_hudless` tags it on the frame's token with
`eOnlyValidNow`, so Streamline copies it in the present's command buffer, as the next present writes the same image.
Its extent is the back buffer's (the picture's place where `RX_VK_DLSSG_RECT` tells it, else the whole image), and the
back buffer's extent is told again with it, as the two must be the same (`dlssg_inputs` tells the last present's, and
only with inputs). A game frame without one (no copy since: a menu, a movie; a reduced Output resolution, as for NGX)
removes the tag, so last frame's is not used. So do a mod's output effect on the picture (the CRT filter, Colour
vision: the scale pass would run it twice a present), an sRGB view of the picture (read decoded), and an image not made
at this size (tried again at the next size). While the present cannot use a copy, `framegen_hud_before` makes none
(`hud.sl_unused`) but keeps the picture's size, so a size changed meanwhile (the Output resolution back to full) is seen
when that ends; a copy left from before is never taken as a later frame's. Where a crop of the picture is
scaled, the HUD-less copy is scaled from its crop alone, so the 1 to 3 pixels along the picture's edges can differ from
the swapchain image's (read there as HUD). With the blurred sides (`wide.side`), the HUD-less picture's sides are
blurred from it, so near the hearts or the minimap they differ from the swapchain image's, which are blurred from the
HUD too: DLSS-G keeps them in place, as the HUD. The painter's overlays (the FPS counter, mod windows) are drawn after and are not in it, so
DLSS-G keeps them in place too. The log says
`vk: Streamline DLSS Frame Generation: given the picture from before the HUD (HUD-less colour, ...)` once, and every
600 game presents how many with DLSS-G on were given it. `RX_VK_DLSSG_HUDLESS=0` gives the swapchain image alone, as
before. UI recomposition (`kBufferTypeUIAlpha`, `enableUserInterfaceRecomposition`) is not asked yet. Its cost: the
copies as for NGX, plus `hud.frame` (4 bytes a pixel) and `hud.bb` (4, the swapchain's size); per frame one more copy
pass, the mask pass, the scale and HDR passes again, a blit and Streamline's own copy.

**Reflex's frame limit.** While DLSS-G makes frames, Streamline's Reflex holds the frames shown, the made ones with the
game's, to `refresh - refresh² / 3600` (`frame_limit_us`, from the display's refresh): 116 fps at 120 Hz, 138 at 144,
224 at 240, as NVIDIA's driver caps them under G-SYNC with V-Sync. It is set with V-Sync On and Auto, and none with the
menu's V-Sync Off (`vsync_row() == 2`), as the driver sets none without V-Sync: the renderer cannot tell a G-SYNC or
FreeSync display from one that is not (`vk_reflex.cpp` `fifo_min_interval_us`), so the menu decides, not VRR. The
game's frames are that divided by the multiplier: at 2x, 58 fps at 120 Hz, 29.5 at 60 Hz; under the game's 60 fps cap
from about 124 Hz down at 2x, and at 165 Hz at 3x (52 fps). Measured at 2x on a 48-240 Hz VRR display: at 240 Hz the
limit never binds; at 60 Hz with V-Sync On or Auto it keeps the game frames 27 ms from present to screen, where main's
FIFO queue reaches 133 ms; with V-Sync Off it held the game at 29.5 fps where main renders 60, hence none there. Auto
under Streamline is mailbox, not FIFO (`fg_fifo` needs `swapchain_dlssg()`, which is NGX's DLSS-G), so the limit keys on
the menu rather than the present mode. A fixed-refresh screen was not measured.

**The exit.** `mkwvk_close_asked` calls `dlssg_shutdown` whenever Streamline's loader is the renderer's: no call let in
any more, a Reflex sleep under way waited for, the present lock and the queue's taken and kept, the device idle, DLSS-G
off, `slShutdown`. Each wait is 2 s at most; past it Streamline is left as it is. Left to the process's end, the plugin
tears down in its DLL detach after its threads are gone, an access violation at every exit. A fatal end cannot wait
for that shutdown (it comes from any thread, perhaps under those locks): the renderer's (`replay_fatal`: a lost
device, a C++ exception out of the renderer) writes its FATAL line and the log out, then, when Streamline's loader is
the renderer's, writes the performance summary's last (the renderer's `atexit` writes it at the detach) and ends the
process before the DLLs' detach, with its exit code 3. Left to the detach, the game showed an access violation in the
plugin's teardown after the FATAL line, logged as a crash, and a crash's exit code in place of 3. The host's own FATAL
and its out-of-memory stop still end through the detach.

#### The driver's two metering laws

NVIDIA's driver shows a DLSS-G batch (the made frame, then the game's) by a schedule of its own (`VK_NV_present_metering`,
set by the plugin). At 2x with the game at 60 fps it follows one of two schedules, called laws here: under L1 the frames
reach the screen at even intervals, under L2 at uneven ones. The game cannot choose, but a gap between two frames on
the screen a few milliseconds longer than the game's frame makes the driver choose again. The pacing in
[`dlssg_pace.h`](../../../gpu/vk/dlssg_pace.h) rests on that. Its three numbers are constants there, each with a switch:

| Part | Constant, switch | What it does |
|---|---|---|
| The hold | `kHoldUs`, `RX_VK_DLSSG_HOLD` | A game frame's present goes to Streamline that long after the game's own present of it (the present job's `game_at`, which `do_present` hands to the hold), not when the renderer finished: the render time's variation no longer reaches the screen. Scaled with the game's frame above 60 fps. Not held while the game does not reach its cap, or when the present is late already |
| The grid | `kGridUs`, `RX_VK_DLSSG_HOLD_GRID` | While the game's own presents stay near a line fitted through its last 60, the hold counts from the line instead of the present: the game's own jitter is taken out too |
| The toggle | `toggle_for_floor`, `kToggleUs`, `RX_VK_DLSSG_TOGGLE` | When the reader below reads L2, one present is held that long, which leaves the screen gap that makes the driver choose again. Only at 2x with the game near 60 fps (`toggle_fits`), a second apart at least. How long: [from the screen's VRR floor](#the-toggles-hold-from-the-screen) |

The reader ([`dlssg_law.h`](../../../gpu/vk/dlssg_law.h)) tells the laws apart from when the presents reach the screen:
per half second, from each batch, the time between the first present's call of one batch and `first_pixel_out` of the
next batch's second present; a spread (p90 less the median) over the band's threshold (below) is L2. It asks after two
L2 half seconds in a row, abstains unless it read at least 10 of its last 20 half seconds, reads only batches of two,
and bounds its asks: after three holds that changed nothing it keeps quiet, each time twice as long, until it reads
three L1 half seconds with no L2 between them, and never asks more than six times a minute. With VRR off the driver has
no such laws and the reader stays quiet.

#### The toggle's hold from the screen

The driver chooses again when the screen goes without a new frame about as long as the longest frame the screen's VRR
holds, 1 / its floor: from 20.46 to 20.55 ms on a 48-240 Hz screen, just under 1 / 48 Hz (20.83 ms). A hold of 22 ms there changed
the law each time (15 of 15); 24 ms left gaps up to 27.5 ms on the screen, and holds that changed nothing left 28 to
29 ms. So the hold follows the floor: 1 / floor + 1167 µs, the margin 22 ms had at 48 Hz (`toggle_for_floor`).

At each swapchain made (`dlssg_swapchain_made`, from `create_swapchain`) the floor is read from the EDID of the
window's screen: Windows' display path for the window's monitor, then the monitor's device node and its `EDID` value
(`QueryDisplayConfig`, cfgmgr32; no rights asked). On HDMI only, and only from the HDMI Forum's block in the CTA-861
extension ([`edid_vrr.h`](../../../gpu/vk/edid_vrr.h)): a screen with its VRR turned off in its own menu gives a floor
of 0 there while its range limits still say 30 Hz. The log says it once per change (`the toggle's hold 22.0 ms, from
<screen>'s VRR floor (HDMI, 48-240 Hz in its EDID)`, or why it took the default).

Pitfalls:

- Only a 48 Hz floor was measured. The rule is used for floors of 40 to 52 Hz (20.4 to 26.2 ms) and 22 ms elsewhere,
  on DisplayPort (its ranges are not read), and where the EDID is not read; `RX_VK_DLSSG_TOGGLE=<us>` sets the hold
  by hand. By the rule, 22 ms is too short for a floor under 40 Hz (1 / 30 Hz is 33 ms): whether it changes the law
  there is not known either way, and the reader's bounds cap what holds that change nothing cost (three, then quiet
  for 30 s, doubled each time).
- The floor is read when a swapchain is made, not when the window moves: a window dragged to another screen with no
  new swapchain keeps the first screen's hold until one is made (a resize, a mode change).
- The default comes from the screen and is still no `hw` rule of [device policy](architecture.md#device-policy): its
  facts are the GPU's and the PC's, learned once before the device is made, and the screen is the window's, which
  changes during a run. It is read where the refresh is (`display_refresh_mhz`), at the swapchain.
- The laws were seen at the driver's default settings; with other settings the driver may keep L1, and the toggle
  then never fires.

Which frame `first_pixel_out` follows is the driver's state, not the game's: the batch before's made frame (that time
near 6.6 ms under L1) or its game frame, shown 8.3 ms later (near 14 to 15 ms). One PC showed both with the same build
(RTX 4090, driver 621.24): the game frame after VRR was turned off and on, and again the next morning; the made frame
after a restart. The reader has a band for each, 5.5 to 9 ms with L2 over 0.20 ms, and 11.5 to 17 ms with L2
over 0.50 ms, which takes only batches a 60 fps frame apart (at 40 fps the time falls in it too). It reads each half
second in the band most of its values fall in, and asks only on two L2 half seconds of the same band. The log says
which frame it follows (`the driver's present timing follows ...`), and once after 30 s unread (`the driver's metering
law has not been read for 30 s`).

The times come from Longshot's own Vulkan layer ([`vk_dlssg_layer.cpp`](../../../gpu/vk/vk_dlssg_layer.cpp)). Streamline's
interposer passes the game's instance layers to the loader, so a layer the game names sits between the plugin and the
driver and sees the plugin's presents, which the game does not. The layer is `longshot_vk.dll` itself: its manifest is
written at the start in `longshot_vk_layer` beside the DLL and its folder given to the loader in `VK_ADD_LAYER_PATH`.
The confined game writes nothing there: the builder writes the manifest before the start (`gather.rs` `prepare_layer`),
and the game uses it only when it names the game's own `longshot_vk.dll` (`dlssg_rules.h` `layer_manifest_names`). It is
never in a folder the game may write: a manifest names a DLL to load, and a mod could leave one for a later start.

**The layer's rule: it reads and passes on.** It asks for each present's times (`VK_EXT_present_timing`, a
`VkPresentTimingsInfoEXT` put ahead of the present's own chain) and never delays, reorders or removes a present, nor
changes a structure the plugin hands the driver. Only the game's own presents are held, in `dlssg_hold`.

Pitfalls:

- The layer is named only while Streamline is active. When the loader does not list it, there is no manifest (a game
  folder the builder could not write either) or the instance fails with it, the game starts without it: no reader, no toggle, the hold
  and the grid as they are. The same on a driver without `VK_EXT_present_timing`, `VK_KHR_present_id2` or calibrated
  timestamps (`dlssg_layer_device_extensions`).
- The toggle and the reader's bands are for 2x at 60 fps. At 3x and 4x (RTX 50) and at other frame rates the toggle
  holds nothing; the hold and the grid still apply. At 3x and 4x the reader takes no batches. At 2x at another frame
  rate it can still read and ask (at 90 fps the made image's band takes some values): the game lets the ask go
  (`k,...,0` in the layer's CSV), and the log says nothing. It says `one present held 22.0 ms` where a present is held
  (32 times at most).
- The NVIDIA app's DLSS override changes NGX's side: NGX takes DLSS's and DLSS-G's models from
  `C:\ProgramData\NVIDIA\NGX\models` where it has them, with the presets the app sets, over Longshot's
  `nvngx_dlss.dll` and `nvngx_dlssg.dll`. The log says so once. Streamline then looks for NVIDIA's version of each of
  its plugins, and loads them only when it finds all of them. When it does not, the log says once that it keeps the
  ones beside `longshot-game.exe`; `sl.log` says which it looked for.
- `sl.log` in the game folder's `logs\` (an organized folder's `diagnostics\logs\`) is Streamline's own log; its warnings and
  errors go to `longshot_log.txt` too.
- `RX_VK_DLSSG_LAYER_CSV=<file>` writes every present the layer sees and every half second the reader read, for
  measurements (its header comment lists the lines).

### FSR 4 Frame Generation

AMD FSR 4 Frame Generation (`vk_fsr4_fg.cpp`, `opts.framegen_by == 3` / `RX_VK_FSR4_FG`) uses AMD FidelityFX SDK v2.4.0's
ML Frame Generation (version 4.0.2) via `amd_fidelityfx_loader_vk.dll` and `amd_fidelityfx_framegeneration_vk.dll` on
supported AMD GPUs (up to 2x, 1 generated frame). It runs standalone on the replay command buffer without FFX's proxy
swapchain (`FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`), executing `ffxConfigure`,
`ffxDispatchDescFrameGenerationPrepareV2` (fed with the reversed depth, render-pixel actor motion and world-space camera
basis from `vk_fsr3_inputs`), and `ffxDispatchDescFrameGeneration`. Where available, it reuses the same HUD-less capture
and learned HUD layer composite as FSR 3.1 FG (and in Native HDR feeds the 10-bit PQ HUD-less picture from `hudless_pq`
before compositing the 10-bit PQ HUD via `fg_hud_fsr4_pq.comp`, falling back to FSR 3.1 FG's HUD-marked path if PQ
HUD-less encoding is unavailable). Reset dispatches (including Frame 0 / post-gap seeding) return `0` while keeping
`s.have_frame = true` so un-interpolated reset frames are never shown and Fixed 2x never warps Built-in optical flow
across a camera cut. Under Auto frame generation, FSR 4 FG runs only on a steady 2:1 midpoint cadence (`n == 2 && made_n == 1 && t[1] > 0.999f && |made_t[0] - 0.5| <= 0.15` for at least 2 consecutive matching Auto frames); non-2:1, 1x, off-midpoint, and 3x+ Auto frames reset the streak, skip
`fsr4_fg_run` (no wasted `PrepareV2`), and fall back to FSR 3.1 FG or Built-in FG (with FSR 3.1 FI seamlessly covering
the single reset frame entering Auto 2:1).

### Setup failures

Built-in interpolation is optional. Each pipeline and image is published only when complete. A failed pipeline,
sampler, image or view creation releases what was made and sets `fg.failed` (atomic; Reflex reads it through
`framegen_on()`) for the session, leaving ordinary presentation. A resize drains the display jobs and waits for the device
before replacing images; size and multiplier are committed only after every image exists.

## Proving an engine ran

A selected menu row proves nothing. Check the log:

- `vk: <engine> draws the game's upscale: WxH -> WxH`, and the status line's drawn-frame counts;
- `vk: <engine>: the game's upscale runs (<reason>)` when the chain falls back (`vk: fsr3: ...` for FSR 3.1 on its own
  inputs);
- frame generation's maker in the FPS counter and the Frame generation by row (`framegen_maker`), and DLSS-G's skip
  reason (`dlss_fg_skip`);
- for DLSS FG through Streamline, `vk: Streamline started for DLSS Frame Generation`, then `vk: Streamline DLSS Frame
  Generation: on, 2x`; `vk: Streamline: ... DLSS Frame Generation does not go through it in this run` when it gave up;
  `vk: Longshot's layer under Streamline: reads when DLSS FG's presents reach the screen` and `the driver's metering law
  is read` for the layer and its reader. No `vk: Streamline` line at all: it was not started (the rows, the files, the
  GPU or `RX_VK_DLSSG=0`).

## Switches

All switches are in [`switches.def`](../../../gpu/vk/switches.def) and [switches](switches.md). The ones you need here:

| Switch | Effect |
|---|---|
| `RX_VK_DLSS`, `RX_VK_FSR`, `RX_VK_FSR4`, `RX_VK_XESS` | Force or forbid an engine for one run, over the Upscaler row |
| `RX_VK_FSR3_CHAIN=0` | FSR 3.1 on its own inputs instead of the chain |
| `RX_VK_DLSS_PRESET` | A DLSS preset letter (or `0`) over the DLSS model row ([models](#dlss-models)) |
| `RX_VK_DLSS_LOG=1` | NGX's own lines in the game's log ([which are harmless](#dlsss-log-and-memory)) |
| `RX_VK_DLSS_DIR`, `RX_VK_FSR_DIR`, `RX_VK_XESS_DIR` | A folder looked in first for the vendor's runtime ([vendor files](#vendor-files)) |
| `RX_VK_DLSS_DEBUG` | `motion` shows the motion vectors; `alternate` shows the game's upscale every other frame |
| `RX_VK_DLSS_JITTER=0`, `RX_VK_FSR_JITTER=0` | No camera jitter for the temporal engines, or for FSR 3.1 |
| `RX_VK_UPSCALE_LOD_BIAS=0`, `RX_VK_DLSS_LOD_OFFSET=<steps>` | No upscaler texture bias, or the DLSS / FSR offset ([texture LOD bias](#texture-lod-bias)) |
| `RX_VK_FSR4_HDR=0`, `RX_VK_XESS_HDR=0` | FSR 4 and XeSS on their LDR contexts with native HDR |
| `RX_VK_REFLEX_LOG=1` | NVIDIA Reflex's latency timings in the log every 300 frames while Reflex is on |
| `RX_VK_FRAMEGEN=0`; `LONGSHOT_SET=system/graphics:frame_generation=2,system/graphics:frame_generation_multiplier=<n>` | Frame generation off, or a fixed multiplier for one run |
| `RX_VK_DLSS_FG`, `RX_VK_FSR4_FG`, `RX_VK_FSR_FG` | Force or forbid DLSS-G, FSR 4 FG or FSR 3.1 interpolation |
| `RX_VK_DLSSG=0` | Never start Streamline: NGX's DLSS-G makes DLSS FG's frames ([Streamline](#dlss-fg-through-streamline)) |
| `RX_VK_DLSSG_HOLD=<us>`, `RX_VK_DLSSG_HOLD_GRID=<us>`, `RX_VK_DLSSG_TOGGLE=<us>` | A/B the pacing of Streamline's presents, `0` each part off ([the laws](#the-drivers-two-metering-laws)); the toggle's hold set, in place of the one from the screen's floor. With the hold off, turn the toggle off too: the reader then reads the uneven law most of the time and asks a few times a minute, each a 28 to 31 ms screen gap |
| `RX_VK_DLSSG_LAYER=0`, `RX_VK_DLSSG_LAYER_CSV=<file>`, `RX_VK_DLSSG_RECT=0` | Without Longshot's layer under Streamline (so no toggle); what the layer sees, in a file; DLSS-G given the whole swapchain image, bars included (as even on the RTX 4090, 0.8 ms more latency) |
| `RX_VK_DLSSG_HUDLESS=0` | DLSS-G given the swapchain image alone, without the picture from before the HUD (**The HUD**), as before #1075's for Streamline |
| `RX_VK_FSR_FG_HUDLESS=0`, `RX_VK_FSR_FG_HUD_LAYER=0`, `RX_VK_FSR_FG_HUD=0` | A/B the HUD handling |

## Tools and checks

| File | What it is |
|---|---|
| `builder/crates/gen-shaders` | Compiles FSR 3.1's upscaler and interpolation passes into `gpu/vk/shaders` (at every build: nothing compiled is checked in) |
| `scripts/fetch.py dlss\|fsr\|xess\|streamline` | Fetch NVIDIA's, AMD's and Intel's SDK files for a local build ([setup](../setup.md#upscaler-sdks-optional)) |
| `gpu/vk/tests/dlssg/dlssg_source.cpp` | Streamline's seams in the renderer, the stubs of a build without it, Reflex's frame limit, the exit with a stand-in SDK |
| `gpu/vk/tests/dlssg/dlssg_pace.cpp` | The start rules, the hold, the grid and the law reader on made-up presents; the switches' defaults |
| `tests/py/test_sl_sdk.py` | The Streamline fetch and its file tables, the headers in `third_party/streamline` (that release's, the include closure), and the builder's runtime pin |
| `gpu/vk/tests/upscale/temporal_history.cpp` | Reprojection, reset rules and every engine's reset assignment |
| `gpu/vk/tests/upscale/temporal_jitter.cpp` | Jitter publication, freshness and the host's per-frame cache |
| `gpu/vk/tests/dlss/feature_size.cpp` | DLSS creation size, input range and reuse |
| `gpu/vk/tests/upscale/rgba16f_scene.cpp` | The RGBA16F scene's route per engine |
| `gpu/vk/tests/upscale/fsr_image_retirement.cpp`, `gpu/vk/tests/upscale/fsr_uniform_ownership.cpp` | FSR image retirement and constant ownership |
| `gpu/vk/tests/framegen/framegen_resources.cpp` | Frame generation setup failures and resize |
| `gpu/vk/tests/framegen/fsr3fi_hud_layer.cpp`, `gpu/vk/tests/framegen/fsr3fi_hudless_colour.cpp` | The HUD copy, mark and HUD-less source |

These checks run without a GPU or game. They do not prove image quality or GPU behaviour; test those in the game (see
[developing](../developing.md#run-the-game-for-a-test)).
