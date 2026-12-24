# Settings

Everything you can change is in Longshot's menu (<kbd>F1</kbd>), and it is saved as you go. This page shows how to open it,
which settings to start with on your PC, and what every row does.

## Open the menu

| Input | Open or close the menu | Move around it |
|---|---|---|
| **Keyboard** | <kbd>F1</kbd>, <kbd>Insert</kbd> or <kbd>Esc</kbd> (Insert is the **Open menu** key: **Controls → Bindings** takes any other) | <kbd>Q</kbd> and <kbd>R</kbd> (or <kbd>Tab</kbd> and <kbd>Shift</kbd>+<kbd>Tab</kbd>) switch tabs, the arrow keys (or <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd>) choose and change, <kbd>Enter</kbd> changes too, <kbd>Esc</kbd> goes back |
| **Controller** | **Select** and **Start** together, or the **Open menu** button of **Controls → Bindings** (**Home** by default; any button or buttons pressed together: a back button, the touchpad's click on a DualShock 4 or DualSense, Minus + R3) | LB and RB (or the triggers) switch tabs, the D-pad or the left stick chooses and changes, A changes and opens a page, B goes back |
| **Mouse** | | Click a tab or a row's name, click the left or right half of a value to lower or raise it, drag a slider, turn the wheel to scroll, right-click to go back |

- <kbd>F1</kbd>, and Select and Start together, always open the menu. On **Controls → Bindings**, **Open menu** takes
  another key or controller button (or none, leaving Insert to an overlay) and **Esc opens the menu** takes <kbd>Esc</kbd>
  off the list. A single **Open menu** button opens the menu as you let it go, if you pressed no other button while
  holding it: so a mod's shortcut can hold it then another (**Start**, then **A**) without opening the menu. While the
  menu is open, a button it uses itself (the face buttons, such as **A** to choose and **B** to go back, the D-pad, the
  shoulder buttons and the triggers) keeps that job there.
- Each row's help, beside the list, says what the row does and what the chosen value does.
- **Search settings**, at the top of every tab, finds a row by its name, its choices or its help, on any tab and on the
  Mods tab. Press <kbd>Enter</kbd> to type (with a controller, the **ABC** button opens keys on the screen), then pick a
  result to go to it. A row hidden just now is not listed.
- **Compact menu** shrinks the menu to the bottom left so you can watch the game while you change things. Right Shift
  (the **Compact menu** key of **Controls → Bindings**, which takes a controller's button or chord too) or the displayed **Compact** / **Full size** controller prompt switches it on and off.
- **Save, restart or quit** from the power button at the right of the menu's top bar.

### When a change applies

Most changes apply at once. A setting marked **After a restart** applies the next time the game starts: when you close
the menu, it asks. **Later** keeps the change for next time; **Restart now** restarts the game, and you lose any
progress since your last save.

A row for something your PC can't use is not shown, for example NVIDIA Reflex on a card without it, or the HDR rows while
HDR is off. Rows that hang on another row (such as **Custom frame rate cap**) appear when that row is set.

Your choices are saved with your profile ([where the files go](updates-and-saves.md#where-the-files-go)).

## Good starting points

On a first start the **Quality preset** is **Auto (this PC)**: it picks settings for your graphics card and its video
memory, then fine-tunes the render resolution while play runs. On a Steam Deck it does not fine-tune it: its row holds
where Auto put it, for the reason under **Auto (this PC)** below. If you change nothing, that is what you get. The **Output resolution** starts at 2560x1440, or at your screen's size where that is smaller, in your screen's shape.

| Your PC | Quality preset | Upscaler | Frame generation |
|---|---|---|---|
| **Steam Deck, handheld, integrated graphics, or a 4 to 6 GB card** | Auto (this PC): it picks Minimum (4GB), or Low (6GB) on a 6 GB card; on a Steam Deck it also sets Render resolution to 100%, which at the Deck's own screen is the panel's 1280x800 | Game's own, or AMD FSR 3.1 at Performance | Off |
| **Most PCs (8 GB card)** | Auto (this PC) | What Auto picks: NVIDIA DLSS on an RTX card, AMD FSR 4 on an RX 9000 card where your build has it, otherwise Game's own | Off |
| **A fast PC with a high-refresh monitor** | High (12GB) or Ultra (16GB+) | DLSS or FSR 4 at Quality; at 100% (DLAA, FSR 4 Native AA) for the sharpest picture | Auto, up to your monitor's refresh rate |

Keep **Game frame rate cap** at 60 on every PC.

- **Why 60:** higher caps and Uncapped are experimental: some bosses and cutscenes count frames and can misbehave. For
  smoother motion, use frame generation instead.
- **Frame generation** adds frames between the game's own. Motion looks smoother, but the game doesn't run faster and
  input delay goes up a little. **Auto** fills your display's refresh rate. **NVIDIA Reflex** and **AMD Anti-Lag 2**
  cut the added delay.
- **Sharpness:** start at 50 to 80% with any upscaler.
- **Ultrawide, 16:10 and 4:3:** leave **Aspect ratio** on your monitor's shape (the default). The 3D fills the screen and
  never shows less than a 16:9 screen would. The HUD keeps its size, at the screen's corners (**HUD layout** can keep it
  in the middle or place each part yourself). Movies keep their 16:9 shape with bars; **Fill title screen** zooms the
  title screen's. **Ultrawide menus** chooses how the game's own menus fill a wide screen.
- **HDR:** turn on **HDR** (Expanded or Native), then set **HDR peak brightness** to your monitor's.

## Every setting

Every row of the menu, tab by tab and in the menu's order, with its choices and its default. Tags on a setting say when
it applies: after a restart, only on some graphics cards, only while another row is set, or set for you by the quality
preset.

| Tab | Option | Choices | Default |
|---|---|---|---|
| Display | Fullscreen | Off, On (the same as <kbd>F11</kbd>) | Off |
| | Fullscreen monitor | Auto (current monitor), or a named connected screen. While windowed, chooses the next fullscreen destination; while fullscreen, moves the game. An unavailable choice is retained with a temporary fallback. | Auto (current monitor) |
| | Fullscreen mode | Auto (the graphics driver chooses, as before), Borderless (always drawn through the desktop: smooth streaming with Sunshine and capture with OBS), Exclusive (the game takes the screen while fullscreen and in front). Windows only; changes at once. | Auto |
| | V-Sync | Auto, On, Off | Auto |
| | HDR | Off, Expanded, Native (the game's) | Off |
| | Customize HDR | Opens the Customize HDR page: HDR paper white, HDR peak brightness, HDR contrast and HDR tone mapper (shown while HDR is on) | — |
| | Aspect ratio | Game's 16:9, your monitor's shape ("21:9 (monitor's)"), then the other shapes of the Output resolution's sizes (4:3, 16:10, 21:9, 32:9, ...). It moves the Output resolution with it, to that shape at the same height: your monitor's shape moves a 16:9 size to the picture drawn (1920x1080 to 2560x1080 on a 2560x1080 monitor; past 5120x2160's pixels, that shape at fewer, the picture the game draws for it: 3840x2160 to 6256x1760 on a 32:9 monitor), another shape to a size of it (4:3 from 1920x1080: 1440x1080), and the game's 16:9 moves it back. An Output resolution of another shape shows that shape here. With the Handheld profile, Game's 16:9 or your monitor's shape alone, at the handheld size, and the Output resolution stays as it is (after a restart) | Your monitor's |
| | Output resolution | Custom first, then the sizes, largest first: your screen's resolutions and the common ones of their shapes (2560x1440, 3840x2160 at 16:9; 1920x1200, 2560x1600 at 16:10; ...), and the common ultrawide ones whatever your screen (2560x1080, 3440x1440, 3840x1600, 5120x2160 at 21:9; 3840x1080, 5120x1440 at 32:9: on a narrower screen with bars above and below), each named by its size, the picture it draws, and its shape: "1920x1080 (16:9, Native)" your screen's own size, "2560x1440 (Game's)" the game's own, "2048x1152 (16:9)" its reduced size (80% of 2560x1440). A size of your monitor's shape sets the Aspect ratio to your monitor's shape and a 16:9 size to the game's 16:9 (on a 16:9 monitor, after another shape, to your monitor's shape, the same picture); a size of another shape draws that shape, and the Aspect ratio shows it (most changes apply after a restart) | 2560x1440, or your screen's size where that is smaller, in your screen's shape |
| | Custom output size | A size of your own, typed as `<width>x<height>`; shown while the Output resolution is Custom (most changes apply after a restart) | None |
| | Window scaling filter | Off, Catmull-Rom, Lanczos (shows "Not needed (window = output)" while the window is the Output resolution's size) | Off; a quality preset sets it |
| | NVIDIA Reflex | Off, On, On + Boost (shown only on NVIDIA GPUs with `VK_NV_low_latency2`). While frame generation runs (Built-in, FSR 3.1 or DLSS FG through NGX), Reflex runs at least at On (Off is On then; the row keeps its value), as NVIDIA's frame generation guidelines ask. While NVIDIA Streamline runs, whether or not it makes DLSS FG's frames, Reflex runs at least at On (Off is On then), at On + Boost with the GPU's clocks kept up, with its frame limit under V-Sync On or Auto while frames are made (at Off too), and with the menu closed: the menu turns DLSS FG's frames off while it is open; the row's line says so | Off |
| | AMD Anti-Lag 2 | Off, On (shown only on AMD GPUs with `VK_AMD_anti_lag`) | Off |
| | Frame generation | Off, Auto (it shows who makes its frames: DLSS FG, FSR 4 FG, FSR 3.1 FG or Built-in FG; FSR 4 FG runs under Auto only after 2 consecutive steady 2:1 midpoint frames and hands non-2:1, 1x, off-midpoint, or 3x+ frames to FSR 3.1 FG or Built-in FG), Fixed. At DLSS FG (Frame generation by), Auto runs NVIDIA DLSS Frame Generation at a fixed multiplier, the highest the display shows at the game's frame rate cap (frames × cap at most the refresh rate, or the Visual FPS target where that is lower: 2x at 60 fps from 120 Hz, 3x from 180 Hz and 4x from 240 Hz on an RTX 50; Uncapped, 2x from 120 Hz), chosen again once a change of refresh or cap has held for 2 seconds; where 2x does not fit, Auto makes a frame for each refresh as with the other makers, and Frame generation by says why (not with a Visual FPS target set). Changes at once; with Game queue priority (Debug tab) at Low and NVIDIA's driver on Windows, turning it on or off (from Off or Auto to Fixed, or back) waits for the next start, except while NVIDIA Streamline makes DLSS FG's frames (Frame generation by): Fixed to Off then changes at once | Off |
| | Frame gen. multiplier | Stepped slider from 2x to 8x (shown while Frame generation is Fixed); with DLSS FG up to what NVIDIA's runtime makes on the GPU (6x on an RTX 50, 2x on an RTX 40 without mods; with MFG Unlocker, its help box first names the multipliers only the mod makes, as experimental), and fixed 2x with FSR 4 FG. One multiplier to another changes at once | 2x |
| | Visual FPS target | Display Hz, 60, 72, 90, 120 (shown while Frame generation is Auto; caps the frame rate Auto aims for, never above the display's refresh; changes at once) | Display Hz |
| | Frame generation by | Shown while Frame generation is on. DLSS FG (NVIDIA DLSS Frame Generation: RTX 40 and newer, with a temporal Upscaler), FSR 4 FG (AMD FSR 4 ML frame generation: supported AMD GPUs in builds with FSR 4, up to 2x; under Auto it runs only after 2 consecutive steady 2:1 midpoint frames, falling back to FSR 3.1 FG otherwise), FSR 3.1 FG (AMD FSR 3.1's frame interpolation, from the scene's depth and motion: any GPU), Built-in FG. DLSS FG and FSR 4 FG are offered only where they run; elsewhere the row has FSR 3.1 FG and Built-in FG, and its line at FSR 3.1 FG says why not DLSS FG (the log has NVIDIA's answer). A saved FSR 4 FG choice on an unsupported setup stays shown with a note that FSR 3.1 FG makes the frames instead. At DLSS FG, FSR 3.1 makes the frames DLSS FG does not (Frame generation's Auto where DLSS FG's 2x does not fit the display at the game's frame rate cap). At DLSS FG, the game's own menus, movies and loading screens show only the game's own frames (they have no Upscaler picture to make frames from): the row's line and the FPS counter say DLSS FG paused. With an Upscaler that is not temporal, the built-in one makes the frames and the line says why. Changes at once; in a game built with NVIDIA Streamline (Windows, [advanced](advanced.md#optional-upscalers)), a change that starts or stops DLSS FG's frames (this row, Frame generation from Fixed to Auto or from Off or Auto to Fixed, the Upscaler between NVIDIA DLSS or DLAA and the others; Fixed to Off takes none) applies when the game next starts, named Frame generation (Streamline), which the menu asks for when it closes. While Streamline makes the frames, the choice reads DLSS FG (Streamline) and the row's line says so; the FPS counter reads DLSS FG, short enough to leave the help's title clear at Large. With another Upscaler (FSR 3.1, FSR 4, XeSS), the frames are made as in a game without Streamline: by NVIDIA's NGX where that Upscaler runs, else by the built-in one, and without Streamline's even pacing; the row's line then says that NVIDIA DLSS or DLAA brings Streamline in | DLSS FG where it runs, else FSR 3.1 FG (an options file's Auto from before is this default) |
| | DLSS FG through | Streamline, NGX: who runs NVIDIA DLSS Frame Generation's frames. Shown only with both NVIDIA Streamline's files (beside `longshot-game.exe`, with NVIDIA's signature) and NGX's DLSS FG runtime (`nvngx_dlssg.dll` in the game folder's `ngx` folder or your own, [advanced](advanced.md#optional-upscalers)), on an NVIDIA GPU that runs DLSS FG, and shown while Frame generation is on by DLSS FG with a temporal Upscaler. Streamline shows the frames at even times, with its own NVIDIA Reflex; NGX makes them as in a game without Streamline. A change applies when the game next starts (named DLSS FG through), which the menu asks for when it closes; until then, the one the game started with makes them, and the row's line says so. Locked, its line saying why, at Frame generation's Auto (Streamline makes a Fixed multiplier's frames only), and with an Upscaler other than NVIDIA DLSS or DLAA (NGX makes the frames then) | Streamline |
| | CRT filter | Off, Lottes aperture grille, Lottes consumer TV, Hyllian Fast, zfast CRT (changes at once; Native HDR bypasses it) | Off |
| | CRT lines | 240, 480, 720 virtual lines (shown with a CRT filter on; changes at once; capped at half the destination height) | 240 |
| | Brightness | -100% to 100%, in steps of 5: the whole picture lighter or darker, up to 1.5 stops either way (0 is the game's own picture; with every Picture row at its default the pass is not made) | 0 |
| | Contrast | 50% to 150%, in steps of 5, around mid grey | 100% |
| | Saturation | 0% (black and white) to 200%, in steps of 5 | 100% |
| | Gamma | 0.50 to 2.00, in steps of 0.05: moves the middle tones and keeps black and white; above 1.00 lifts the shadows, for a screen that shows the game too dark | 1.00 |
| | ReShade preset | Applies a built-in or imported preset to the gameplay scene before the HUD. Includes twenty Clarity looks for the game, depth effects and an HDR preset. See [ReShade FX presets](reshade-presets.md). | Off |
| | User preset file | A ReShade INI from the profile's `reshade/presets` folder (with User selected). | No preset |
| | Rescan ReShade presets | Refreshes the user preset list and reloads the selected file (with User selected). | — |
| | Colour vision | Off, Protan (red-green), Deutan (red-green), Tritan (blue-yellow). Changes apply immediately. | Off |
| | HDR paper white | 80 to 400 nits, in steps of 10 (while HDR is on) | 200 nits |
| | HDR peak brightness | 400 to 4000 nits, in steps of 100 (while HDR is on) | 1000 nits |
| | HDR contrast | 50% to 200% around mid grey, in steps of 5 (while HDR is on) | 100% |
| | HDR tone mapper | Vanilla (the game's curve), PsychoV35 (RenoDX's; with HDR set to Native). Compatible DLSS/DLAA, FSR 4/native AA, shared-chain FSR 3.1 and Snapdragon GSR 2 upscaling run automatically. Off, MAKO Scaler and the spatial/FXAA TAAU replacement support PsychoV35 directly. FSR 3.1 FG remains separately opt-in and 2x only; legacy own-input FSR upscaling remains unsupported | Vanilla |
| Graphics | Quality preset | Custom, Minimum (4GB), Low (6GB), Balanced (8GB), High (12GB), Ultra (16GB+), Auto (this PC) | Auto (this PC) on a first start; Custom in an options file from before it |
| | Profile | Docked, Handheld: the console's handheld size (1536x864), at the Aspect ratio's Game's 16:9 or your monitor's shape; the Output resolution is docked only (after a restart) | Docked; a quality preset sets it (Minimum: Handheld) |
| | GPU performance | Balanced, Maximum performance, System managed. Steam Deck (LCD and OLED) only: other systems lock the row and keep their own clocks. [Linux AMD clock modes](steam-deck-playbook.md#the-game-already-knows-its-on-a-deck) apply after a restart. | Balanced |
| | Game frame rate cap | Uncapped, 30, 40, 45, 48, 50, 60 (the console's), 72, 80, 90, 100, 120, 144, 165, 180, 240, Custom (changes at once) | 60 |
| | Custom frame rate cap | 30 to 240 FPS, in steps of 1 (shown while Game frame rate cap is Custom; changes at once) | 45 FPS |
| | FPS counter | Off, FPS, Frame time, Graph, Breakdown, Dev | Off |
| | Customize FPS Counter | Opens the Customize FPS Counter page (shown while the FPS counter is on): FPS counter position (Top right, Top left, Bottom right, Bottom left; Top right), FPS counter size (Auto, Small, Medium, Large; Auto), then Version and hardware at every level (Off, On; Off), then a line each of the Dev level (VRAM, Textures, Draws, Dispatches, Render passes, Draws skipped, Texture uploads, Pipelines built, GPU slot waits, Queue submits, Write-backs) and the footer's CPU and GPU lines and its render lines: the resolution the 3D is drawn at and what upscales it (Off, On; On each) | Version and hardware off, every line on |
| | Upscaler | Off (no upscaling), Game's own, NVIDIA DLSS (only in builds with NVIDIA's DLSS SDK, on NVIDIA RTX GPUs), AMD FSR 3.1 (every build, on GPUs it runs on), AMD FSR 4 (only in builds with FSR 4, on GPUs AMD's files cover), Intel XeSS (Windows, with Intel's `libxess.dll` beside the game); only those that run on this PC and build are listed. One saved that cannot run here (another GPU, a build without it) stays the choice, shown by its name with its line saying why, and the game's own runs, Snapdragon GSR 2 (Qualcomm's lightweight temporal upscaler, in every build, on any GPU), MAKO Scaler ([MAKO](https://github.com/eugeniosegala/MAKO)'s spatial upscaler, in every build, on any GPU: each frame on its own, with no anti-aliasing). NVIDIA DLAA, AMD FSR 4 Native AA and Intel XeSS Native AA are DLSS's, FSR 4's and XeSS's 100%, chosen on the Render resolution row; while one runs, the Upscaler row shows its engine. Changes at once; in a game built with NVIDIA Streamline (Windows, [advanced](advanced.md#optional-upscalers)) running DLSS Frame Generation, a change to another Upscaler than NVIDIA DLSS or DLAA applies when the game next starts: DLSS goes on until then, and the row says After restart | Game's own; Auto (this PC) chooses DLSS or FSR 4 where they run, never XeSS |
| | DLSS model | Transformer (K), Transformer 2 (M), Transformer 2 (L), NVIDIA default, CNN (E), CNN (F) (shown where DLSS runs, with DLSS or DLAA chosen as the Upscaler) | Transformer (K) with CNN (E) in its place below 7 GiB of video memory, or below 9 GiB while DLSS runs in Quality |
| | FSR 4 model | Auto (AMD's), Lite (INT8). Shown only on AMD GPUs that run FSR 4, on Windows with FSR SDK 2.4's upscaler DLL (the one the build fetches, checked by its SHA-256). On a GPU AMD lists no FSR 4 model for, Lite stands in and the row is not shown. Linux retains a saved Lite value but uses Auto. | Auto (AMD's) |
| | DLAA before the bloom | Off, On: where NVIDIA DLAA smooths the picture, after the game's bloom and tone map or before them (shown with DLAA only, that is NVIDIA DLSS at Render resolution 100%; changes at once) | Off |
| | Anti-aliasing | Game's own, Off: the game's smoothing of jagged edges, after its tone map. Off leaves it out for crisper detail and harder edges; an upscaler's own anti-aliasing is not affected. While NVIDIA DLSS or DLAA draws, it is left out either way, except with DLAA before the bloom, where Game's own keeps it (changes at once) | Game's own |
| | Dynamic resolution | Off, On: lets the renderer adjust the 3D resolution dynamically between Dynamic res. min. (50% by default) and 100% to hold Dynamic res. target across every upscaler (works with frame generation; hides the fixed Render resolution slider while On) | On; a quality preset sets it |
| | Dynamic res. target | Auto, or 30, 40, 45, 48, 50, 60, 72, 80, 90, 100, 120, 144, 165, 180 or 240 FPS (the Game frame rate cap's rates), or Custom: any rate from 20 to 240 FPS: the frame rate Dynamic resolution holds, frame generation's frames not counted, and no higher than the Game frame rate cap. Auto: the Game frame rate cap; with V-Sync on, the display's refresh when that is lower; Uncapped, the display's refresh (shown while Dynamic resolution is On) | Auto |
| | Dynamic res. min. | Filtered by the active Upscaler: 50% (default) to 75% on Game's own; 33%, 50% (default) to 75% on NVIDIA DLSS; all six stops (33%, 42%, 50% (default), 58%, 67%, 75%) on AMD FSR 4, AMD FSR 3.1, Intel XeSS, Snapdragon GSR 2, MAKO Scaler and Off, each with the size the 3D is drawn at for the Output resolution now (58% (2240x1260) at 3840x2160). Lowest 3D render scale Dynamic resolution may step down to in heavy scenes; it moves through every supported share from there to 100%. Switching to an upscaler that does not support your saved floor keeps your saved value on disk, runs at the nearest supported floor above it, and shows a hint explaining the active clamp until you switch back (shown while Dynamic resolution is On) | 50% (default) |
| | Render resolution | Stepped slider of fixed render scales (shown while Dynamic resolution is Off), ordered from lowest to highest (use Dynamic resolution above for automatic scaling), each share with the size the 3D is drawn at for the Output resolution now (50% (1920x1080) at a 3840x2160 output; the size follows the Output resolution, the Aspect ratio, handheld and the Upscaler). Game's own: 50%, 67%, 75%, 83%, 100% (each with its size). With DLSS or FSR 4: Ultra Performance (33%), Performance (50%), Balanced (58%), Quality (67%), 75%, 83%, 92%, 100% (DLAA or FSR 4 Native AA: the 3D at full size). With Intel XeSS the same stops, named by the XeSS mode each runs under: Ultra Performance (33%), Balanced (50%, 58%), Ultra Quality (67%, 75%), Ultra Quality Plus (83%, 92%), 100% (XeSS Native AA). With FSR 3.1: 33% to 92%, 100% (at full size). With Snapdragon GSR 2, MAKO Scaler and Off: the same stops as FSR 3.1. | Quality (67%) when Dynamic resolution is turned Off; a quality preset sets it |
| | Sharpness | 0 to 100%, in steps of 10 | 0%; a quality preset sets it |
| | DLSS 5 | Off, On: NVIDIA's DLSS 5 model adds detail to faces, skin and surfaces after the upscaler, before the HUD (it costs a lot of GPU time). Shown only with NVIDIA's `nvngx_dlssnr.dll` in the game's `ngx` folder (or `%LOCALAPPDATA%\Longshot\ngx`; on Windows also the community FP16 one in that folder's `fp16` folder, which RTX 20, 30 and 40 cards run), on an NVIDIA GPU, with NVIDIA DLSS, DLAA or AMD FSR as the Upscaler; Longshot does not include or download either file ([DLSS 5](dlss5.md)). The DLSS 5 settings row shows while it is On | Off |
| | DLSS 5 settings | Opens the DLSS 5 page (shown while DLSS 5 is On; [DLSS 5](dlss5.md) has every row): DLSS 5 preset (Default: our values for the rows below, tuned in the game; Custom: the values you last set there, kept while you try Default), Model resolution (25% to 100% of the picture), Detail strength and Colour strength (0 to 2), Style (Standard, Natural, Cinematic), Model strengths (As in OptiScaler, Model defaults, Applied: whether the next four reach the model), Intensity, Local structure, Local tone (0 to 2), Skin structure (Follows local structure, 0 to 2), Automatic skin mask (Off, On), Highlight guard (1.0x to 8.0x), and DLSS 5 model (Auto, NVIDIA, FP16: which file runs DLSS 5; only on an RTX 50 card with both DLSS 5 files, Windows; a change to it waits for the game to start again) | Default: Default, 65%, 1.64, 1.26, Cinematic, Applied, 1.62, 1.22, 1.14, 0.74, On, 1.7x, Auto |
| | Ray tracing | Off, Low, Medium, High (experimental): sets the rows of the Ray tracing settings page (at once; Custom when they were set by hand). Shown only on a GPU with ray tracing (from NVIDIA, an RTX card) | Off |
| | Ray tracing settings | A page of its own (shown only on a GPU with ray tracing, like the Ray tracing row): Ray-traced ambient occlusion (Off, Low, Medium, High, Ultra), Ray-traced sun shadows, lamp shadows, global illumination, lantern lights (needs global illumination) and reflections (each Off, On), Reflections: max roughness (Low, Medium, High, Max; Medium by default); all at once | Off |
| | Anisotropic filtering | Game's, 2x, 4x, 8x, 16x | 16x |
| | Variable Rate Shading | Off, Quality, Balanced, Performance, Fixed focal (one restart from Off; live afterward; shown only on a GPU with attachment VRS and storage support): adapts shading rate per tile across the whole screen, coarsening flat areas while keeping sharp edges and silhouettes at full detail; Fixed focal uses a static 1x1 center ellipse with coarser outer edges and no adaptive compute pass | Off |
| | VRS focal protection | Off, On (applies at once; shown while adaptive Variable Rate Shading is active): keeps Link, your Z-target, and Navi's attention target at full 1x1 detail while Variable Rate Shading is active | On |
| | Bloom resolution | 50%, 75%, Original | Original |
| | Depth of field | Off, On: blurs distant scenery and out-of-focus areas in gameplay and cutscenes (changes at once) | On |
| | Shadow resolution | Auto (for the card's memory), Game's (1600), High (2200), Highest (3072 at 16:9, the game's own highest; on a picture wider than 16:9 larger, 4512 at 21:9 and 5120 at 32:9): the sun's shadow maps, applies at once; Highest also keeps the nearest shadows from shimmering as much | Auto |
| | Steady sun shadows | Off, With Highest, Always: keeps the nearest sun shadows from shimmering as you turn, by fitting them on whole texels independent of the camera; below Highest the steady square is coarser standing still, so the default keeps it to Highest | With Highest |
| | Character shadow bias | A depth bias `<units>,<slope>` on the characters' own shadow maps, so characters and ferns do not shadow themselves black in the shade; units 0 or less: the game's own (for this run only) | `250000,0` |
| | Sun shadow bias | A depth bias `<units>,<slope>` on the sun's shadow cascades; empty: 3,4 past 4096 texels, below only a small slope on solid objects while an upscaler shifts the camera; `0,0`: the game's own (for this run only) | Empty |
| | View Distance & Vegetation | Scenery, decorative grass, simulated grass and sun shadows | Auto |
| | Turn off fluid simulation | Off, On. Stops the game's fluid simulation, including the fluid effects on the original simulated turf and ground mist. Can improve performance on lower-end systems. | Off |
| | Hide ground mist | Off, On. Hides low ground mist while its fluid simulation and simulated turf keep running. | Off |
| | Volumetric Fog | Opens volumetric-fog presets: Game's; Less close Fog; Clear Ground; Clear Sky; Fully clear; Custom. Custom reveals the Ground and Sky controls and can use one global profile or separate profiles for each area. | Game's |
| | Tree shadow smoothing | 0 to 95%, in steps of 5: evens the tree and grass shadows out over frames, so thin streaks near leaves settle (for this run only; experimental: with it on, the GPU hung once) | 0% (off) |
| | Tree shadow bound | 0 to 4: keeps the smoothed tree shadows within a (2r+1) x (2r+1) square of this frame's; 0 not bounded (for this run only) | 0 |
| | GPU device | Auto, or each graphics card by name (after a restart) | Auto |
| | VR Headset | Off, On: the game on a screen in an OpenXR headset (after a restart; [what it needs](advanced.md#headset)) | Off |
| | Benchmark settings | Your settings, 720p, 1080p, 1440p, 4K: what Run benchmark measures with. A preset is that output resolution with no upscaler and no frame generation, for the benchmark alone; every benchmark runs with V-Sync off and no frame rate cap ([the benchmark](#the-benchmark)) | 1080p |
| | Run benchmark | Starts the game again into the benchmark, then back into your game with its results ([the benchmark](#the-benchmark)) | — |
| | Last results | Shows the last benchmark's results (only once a benchmark has run) | — |
| Gameplay | Christmas | Off, On: Longshot's Christmas event (shown on 24 and 25 December; the same switch as on the Seasonal events page; [Seasonal events](#seasonal-events)) | On |
| | HUD layout | Screen's edges, Middle 16:9 or Custom | Screen's edges |
| | Customize HUD Placement | Opens the Customize HUD Placement page: the hearts and magic, the item buttons and the minimap, each moved and sized on its own, and Reset HUD placement (shown while HUD layout is Middle 16:9 or Custom) | — |
| | Ultrawide menus | Full width; Centred, blurred sides; Centred, black bars; Extended (with the Aspect ratio at the monitor's shape) | Centred, blurred sides |
| | Fill title screen | Off, On: on a screen wider than 16:9, with the Aspect ratio at the monitor's shape, the title screen's movies are zoomed to the screen's width, a little of their top and bottom cut off; Off keeps them in the middle 16:9 like the story movies (changes at once) | On |
| | Menu size | Small, Medium, Large: how large the menu, the FPS counter and the start-up screen are drawn. The Progress window fills the screen at each; at Large its text is a fifth larger, for a TV across the room | Medium |
| | Compact menu | Off, On: the menu small at the bottom left, so more of the game shows (the Compact menu key or the displayed Compact / Full size controller prompt switches it too) | Off |
| | Menu theme | Modern dark (the launcher's browns), Modern blue (slate greys and blue), Classic (the game's own tan and gold), then any [themes your mods add](../modding/themes.md); the menu, the FPS counter and the start-up screen. If a mod's theme cannot be read, open the menu and press F10 (or Y on a controller five times) to get Modern dark back | Modern dark |
| | Game language | The game's 16 languages, each by its own name (after a restart) | The language your version was built in, else English (US) |
| | Menu language | Auto (the game's language), or English, Português (Brasil), Español (Latinoamérica), Español (España), Français, Deutsch, Italiano, Nederlands, Polski, Русский, 日本語, 한국어, 简体中文, 繁體中文 | Auto |
| | Game speed | Per frame, Real time | Real time |
| | Pause in background | Off, On: the game stops while another window has the focus or its window is minimised (no picture, no sound, the processor and graphics card nearly idle) and goes on where it was when you come back. Turns Mute in background on and Controller in background off, and keeps them so while on | Off |
| | Field of view | 50% to 150%, in steps of 5; applies immediately during gameplay | 100% (original) |
| | Text speed | Normal, 2x, 4x, Instant (the sages' last words on the white screen keep the game's pace, for their voice) | Normal |
| | Text size | Original, 110%, 125%, 150%, 175% (dialogue, the fairy companion's hints and signs) | Original |
| | Skip title screen | Off, On (after a restart) | Off |
| | Autosaves to keep | 1 to 40: how many autosaves are kept before the oldest is replaced; manual saves have no limit (after a restart; [Saves](saves.md)) | 6 |
| | Disable low health warning | Off, On (stops the beep and Link's red flash at low health. The hearts still glow.) | Off |
| | Area name banner | Off, On (the place's name at the top of the screen for a few seconds as you enter a new area) | Off |
| | Skip opening | Off, On (skips the new-game opening: the story movie and the fairy waking your character; later cutscenes and the title screen stay) | Off |
| | Discord status | Opens the Discord status page ([Discord status](#discord-status)): Status text, Picture, Picture's text, Discord application id, Let mods set my Discord status (Off, On) | |
| | Seasonal events | Opens the Seasonal events page: each event's switch and settings, under its name ([Seasonal events](#seasonal-events)) | — |
| | Bug report | Saves a report into a new folder in `diagnostics/bug-reports` (`bug-reports` before 4.0) | |
| | Open the Progress window | Any key: select it, press the key (Delete there clears it: no key; Delete on the row puts F2 back). Opens what the save being played has done and what is left, area by area; Esc, B or its close box closes it. A controller's chord (both stick presses, LS+RS) is rebound on the mod's page of the Mods tab | F2 |
| | Side panel | Off, On entering an area, Always (at the right of the screen while you play: the lines you pinned in the Progress window first, then what you can get now in the area you are in, and the story's next step) | Off |
| | Side panel auto-scroll | Off, Slow, Fast (when the area has more lines than the side panel holds, its pages turn on their own: every 8 seconds, or 4; Off, they turn at Side panel: next page) | Off |
| | Side panel: next page | A key and a controller button or chord, each in its own box: select one, press the key or the buttons (Delete there clears it). Shows the side panel's next page while it shows, then the first again, and keeps it 8 seconds from the press | No key |
| | Side panel: show/hide | A key and a controller button or chord, each in its own box: select one, press the key or the buttons (Delete there clears it). Hides the side panel until pressed again or the Side panel row changes; pressed while it is off or gone, shows it for the area you are in | No key |
| | In Select menu | Off, List, Counters, Map, Full: a Progress tab in the Select (Minus) menu, after the Map (R or ZR on the Map opens it, a dungeon's map too), in that layout. List: your area and its kinds of secrets, what is within reach and the story's next step. Counters: found / total for each kind, and the nearest within reach. Map: your area's map with its secrets. X in these opens the Progress window. Full: everything the Progress window has; Y turns between its list and its map, A marks the line chosen | Off |
| | Labels over chests and Skulltulas | Off, On (a label floating over each chest, Piece of Heart and Gold Skulltula you can get now, near you; paler behind a wall) | Off |
| | Label distance | 10 to 100 m (how far from the camera those labels show; shown while Labels over chests and Skulltulas is On) | 40 m |
| | Hearts and magic X | From −15% to +15% of the picture's width (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Hearts and magic Y | From −15% to +15% of the picture's height (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Hearts and magic size | From 75% to 125% (used with HUD layout set to Custom; listed from Middle 16:9 on) | 100% |
| | Item buttons X | From −15% to +15% of the picture's width (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Item buttons Y | From −15% to +15% of the picture's height (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Item buttons size | From 75% to 125% (used with HUD layout set to Custom; listed from Middle 16:9 on) | 100% |
| | Minimap horizontal | From −15% to +15% of the picture's width (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Minimap vertical | From −15% to +15% of the picture's height (used with HUD layout set to Custom; listed from Middle 16:9 on) | 0% |
| | Minimap size | From 75% to 125% (used with HUD layout set to Custom; listed from Middle 16:9 on) | 100% |
| | Reset HUD placement | Restores the three groups to their usual positions and sizes (used with HUD layout set to Custom; listed from Middle 16:9 on) | — |
| Audio | Volume | 0 to 100%, in steps of 5 | 100% |
| | Mute in background | Off, On; on, and locked, while Pause in background (Gameplay) is on | Off |
| | Output device | Default or a named Windows playback device; applies live | Default |
| | Speaker layout | Auto, Stereo, 5.1, Mono (layout changes after a restart; Mono/Stereo live on stereo output) | Auto |
| | Controller speaker | Opens the Controller speaker page, for a DualSense on a USB cable: Controller speaker (Off, On; On — turns all controller-speaker sounds off without losing your per-sound choices), Speaker volume (0% to 200%, in steps of 10; 100%), Controller sync (-100 ms to 150 ms, in steps of 10: below 0 the TV waits, above 0 the controller waits; 0 ms), Controller headphones (Off, Controller sounds, All sound; All sound), Headphone volume (0% to 100%, in steps of 10; 80%), then where each kind of sound plays (Off, Controller only, Controller + TV): the fairy companion's voice (Controller only) and flight sounds (Controller + TV), targeting (Controller only), the instrument (Controller + TV), Pick-ups (Controller only), Items (Controller + TV), Fairies (Controller + TV), Menu sounds (Controller only), Stone of Agony (Controller only), Low health alarm (Controller only), Fishing (Controller only), Bottles (Controller only) | |
| | Microphone | Off, Default, or each microphone by name | Default |
| | Microphone gain | 0% to 400%, in steps of 10: the game's own input level, without changing the system's volume | 100% |
| | Test microphone | Start/stop capture; the Microphone level line under it shows the level while it runs | Stopped |
| | Microphone level | A live bar, shown while Test microphone runs: the level after the gain | |
| Controls | Bindings | Opens the Bindings page: every binding in one list, a row each with its key and its controller button or chord (Confirm on a field, then press the key, or the button or buttons together and let go; five seconds with none pressed, or Esc, cancels; Delete clears); **…** on a row opens its details: the second key and button, Toggle where there is one, Clear and Reset | |
| | Layout preset | Auto follows the first controller. Confirm is on the right on Switch controllers and on the bottom on Xbox, PlayStation, Steam and other PC controllers. HORI's GameCube-style Battle Pad counts as an Xbox controller, here and for the button prompts, when it sends an Xbox controller's buttons (not through Steam Input). Nintendo, Xbox / PC, Swap Face and Switch 2 Pro select a fixed layout. A face-button rebind also selects a fixed layout. | Auto |
| | Keyboard layout | On the Bindings page: Auto (the keyboard Windows uses, read once a Longshot window is in front: at the start that is when the window first takes focus, and until then the keys stay as your file has them), QWERTY, AZERTY, QWERTZ, Dvorak, Colemak: the default keys go to their places on it (Z Q S D on AZERTY), a key counts as one you bound yourself unless it is that control's default (a key an older profile holds at a default's US place counts as the default and moves with the layout; any other stays where it is). A default whose new key one of yours already has is left empty, and comes back when a layout without that clash is chosen. With keyboard prompts, the game's pictures of several movement keys at once show W A S D alone: on another layout they show the stick (Windows only, Linux reads the keys by their place) | Auto |
| | In play layout | Game's, Action game (while Link is in play, the bottom face button jumps, or talks and opens where the game offers it, the right one rolls, the left one attacks and the top one picks up and sets down, or puts the sword away), Adventure (the bottom one talks, opens, picks up, sets down and rolls, the right one jumps, the left one attacks and the top one puts the sword away), Custom (your own In play rows). The same places on every controller | Game's |
| | Button prompts | Auto, Switch, Xbox, PlayStation 4, PlayStation 5, Steam Deck, Keyboard (on the Bindings page; changes at once where the game allows it, else after a restart) | Auto |
| | Reset to defaults | an action, on the Bindings page: puts the game's controls and the shortcuts back to their defaults, after asking first (mods' keybinds stay) | — |
| | Camera speed | 50% to 400%, in steps of 25 | 100% |
| | Menu confirm button | Follow bindings, Bottom, Right, Left or Top | Follow bindings |
| | Menu back button | Follow bindings, Bottom, Right, Left or Top | Follow bindings |
| | N64 ocarina button prompts | Off, On (the instrument's notes shown as the N64's A and C buttons on a controller, on the staff and the line under it, whatever plays them; the icons only) | Off |
| | Disable camera centering | Off, On | Off |
| | Sprint | Off, On (a press of <kbd>Shift</kbd> or the left stick pressed in makes your character run, without rolling, until they stop or do something else; the Bindings page's Sprint: Toggle, on by default, turns off to sprint only while you hold it; turning Sprint on moves Shift and the left stick's press to Sprint) | Off |
| | Controller in background | Off, On; off, and locked, while Pause in background (Gameplay) is on | Off |
| | Stick dead zone | 0% to 50%, in steps of 1 | 20% |
| | Stick range | 70% to 100%, in steps of 5 | 95% |
| | Invert camera X | Off, On | Off |
| | Invert camera Y | Off, On | Off |
| | Invert aiming X | Same as camera, Off, On (the right stick's left and right while you aim with ZR held: the slingshot, bow, hookshot and longshot) | Same as camera |
| | Invert aiming Y | Same as camera, Off, On (its up and down while you aim) | Same as camera |
| | Vibration | Auto, Basic, Off | Auto |
| | Vibration strength | 25% to 200%, in steps of 25 | 100% |
| | Test vibration | an action: Confirm buzzes the controller used last; the value says what plays it | Motors |
| | DualSense HD Haptics | Off, On | On |
| | DualSense game-aware triggers | Off, On (shown while DualSense HD Haptics is On) | On |
| | DualSense light bar and mic light | Off, On | On |
| | Touchpad opens Map and Pause | Off, On | Off |
| | Hookshot: squeeze to fire | Off, On | Off |
| | Hookshot: let go to cancel | Off, On | Off |
| | Motion | Opens the Motion page: Motion controls (Off, On; On), Motion sensitivity X (10% to 600%) and Y (10% to 300%, in steps of 10; 100%), Invert motion X and Y (Off, On; Off), Motion deadzone (Low, Standard, High; Standard), Aim hand (Off, Left, Right; Right: shown with VR Headset on, [Headset](advanced.md#headset)), Recalibrate gyro, and Motion style (Original, Custom; Original) | |
| | DualSense: accent each note | Off, On | On |
| | Lift weak rumble | 0% to 100%, in steps of 5 | 0% |
| | Xbox direct rumble | Off, On | Off |
| | Xbox direct: detail on main motor | 0% to 100%, in steps of 5 (shown while Xbox direct rumble is On) | 50% |
| | Xbox direct: hit accents | 0% to 100%, in steps of 5 (shown while Xbox direct rumble is On) | 50% |
| | Xbox direct: trigger rumble | 0% to 100%, in steps of 5 (shown while Xbox direct rumble is On) | 20% |
| | Minimap button | Off, D-pad down. Hold for 0.35 s during gameplay to show or hide the minimap. This takes precedence over D-pad down Toggle. A tap changes boots on release. The profile remembers the choice. Off follows the in-game interface setting. | Off |
| | Keyboard | Auto (ignores the keyboard while a controller is connected), On, Off (ignores it too, except in the menu with no controller connected); F1 and the Open menu key always open the menu. A Steam Deck played in Desktop Mode outside Steam wants Auto: Steam Input's Desktop layout sends its stick and buttons to the game as the arrow keys, Enter, Esc and Tab | On |
| | Mouse camera | As the stick, Native, Off | Native |
| | Mouse sensitivity | 0.10 to 5.00, in steps of 0.10 | 1.00 |
| | Mouse aim sensitivity | 25% to 400% of Mouse sensitivity, in steps of 5; with Mouse camera on Native | 100% (as the camera) |
| | Invert mouse vertical | Off, On | Off |
| | Invert mouse horizontal | Off, On | Off |
| | Mouse turns items | Off, On: moving the mouse left or right turns the row of items while L or R is held | On |
| | Walk mode | Hold, Toggle | Hold |
| | Walk speed | 15% to 90%, in steps of 5 | 45% |
| | Open menu | A key, and a controller's button or buttons pressed together (a chord, such as Minus + R3), that open and close the menu; F1 and Select + Start always do too. Buttons pressed together act as they are pressed; one button acts as it is let go, if no other was pressed while it was held (so a mod's shortcut can hold it with another: Start, then A). While the menu is open, a button it uses itself (a face button, the D-pad, the shoulder buttons or the triggers) keeps its job there. A profile from before had its Menu shortcut and Controller menu button here | Insert, Home |
| | Esc opens the menu | Off, On: Esc opens it too, as a PC game's pause menu (open, Esc still goes back) | On |
| | Compact menu key | A key (as it is let go with nothing else pressed) and a controller's button or chord (as it is pressed) that make the menu compact, and full again (the displayed Compact / Full size prompt does too). A key the menu already uses (Enter, Esc, Backspace, Tab, Space, Delete, the arrows, W, A, S, D, Q, R, Home, End, Page Up, Page Down, a left click) keeps its job in the menu and makes nothing compact | Right Shift |
| | Command palette | A key and a controller's button or chord that open the menu at the command palette, the commands your mods offer, while you play | None |
| | Fast-forward | A key and a controller's button or chord: fast-forward while held, or a press on and the next off with Fast-forward toggle (shown while Enable cheats is on; with it off there is no fast-forward; the game still gets the input: ZL and ZR also Z-target and use items). A profile from before keeps its Fast-forward trigger here (ZL, ZR, ZL + ZR or F3) | None |
| | Your mods' keybinds | Each running mod's keybinds, the same as on its own page in the Mods tab: a change on one is a change on the other. One whose key or chord another binding uses says so in its help | |
| | F1 or Select + Start: the menu. F11: full screen. | The keys that always work, under Always: F1, or Select and Start together, opens the menu; F11 switches full screen. They can't be changed, so the menu can't be locked away | |
| NFC | NFC tag | None, then the tag files of your NFC folder, by their names | None |
| | Tap tag | Holds the chosen tag to the game's reader | |
| | Remove tag | Takes it off the reader | |
| | Scan tag on controller | Reads a tag you own with the supported console's Pro Controller (USB) and saves it in your NFC folder | |
| Debug | Enable cheats | The only row of Debug's **Cheats** page while it is off: Off, On (while on, the cheats below it: Inventory, then your character's (Heart protection, Damage taken, Invincible, Movement speed, Fast-forward toggle and speed, Switch age), **Movement** (No-clip flight, Double-tap to fly, Free camera, Mark position, Return to mark) and **World** (Time of day, Freeze day passage, Teleport)) | Off |
| | Autosave | On or Off. Turning Enable cheats on turns it off; turn it on again if you want it. Off skips supported autosaves, including the verified map transitions. You can still save manually. | On |
| | Player: Damage taken | Half, Normal, Double, Quadruple (on the Cheats page, live, while Enable cheats is on; Half rounds damage up to a quarter heart; Heart protection wins) | Normal |
| | Player: Fast-forward toggle | On: a press of the Fast-forward key or chord (Controls → Bindings) turns fast-forward on and the next one off, instead of holding it; opening the menu, a mod taking input, switching to another window, changing the binding or turning Enable cheats off turns it off | Off |
| | Player: Fast-forward speed | 150% to 400%, in steps of 50% | 200% |
| | Developer: Save my pipeline list | Saves a zip of the pipelines your play built into Downloads ([send your pipeline list](reporting-and-contributing.md#send-your-pipeline-list)) | |
| | Developer: Frame pacing | Off, On | Off; a quality preset turns it on |
| | Developer: Threaded rendering | Auto, On, Off (after a restart). Auto is On with 4 or more processor cores for the game, the recorder thread alone with fewer or when buffer pools have no mirrors, Off where it is not safe | Auto |
| | Developer: Descriptor reuse | Off, On (changes at once) | On |
| | Developer: Sampler cache | Off, On (changes at once) | Off |
| | Developer: Robust buffers | Auto, Off, On (after a restart) | Auto |
| | Developer: Present queue | Off, On (after a restart) | Off |
| | Developer: Skip Upscaler Wait | Off, On: the game starts its next frame while the upscaler finishes the last one (more FPS with an upscaler; best left on; does nothing on graphics cards without their own memory and on Intel GPUs; changes at once; `HOS_FRAME_SKIP_TAIL=0` turns it off for a run) | On |
| | Developer: Game queue priority | Off, Low (after a restart). Low asks a low GPU priority for the game's own work with NVIDIA's driver on Windows and frame generation at 2x or more at the start: its frames can be more even, but the game is much slower while another program uses the GPU. Nothing is asked elsewhere | Off |
| | Developer: ASTC as RGBA8 | Off, On (after a restart) | Off |
| | Developer: Intel shader compiles | Auto, Side by side, One at a time (after a restart; Intel graphics on Windows only) | Auto |
| | Developer: Intel quick compute builds | Off, On (changes at once; Intel graphics on Windows only) | On |
| | Developer: VRS rate overlay | Off, On (changes at once; shown on a GPU with VRS, unlocked while Variable Rate Shading is active): tints the 3D scene by its live VRS shading rate (green 1x1, yellow 1x2, cyan 2x1, red 2x2) | Off |
| | Developer: Mod inspector corner line | Off, On: a line in the screen's corner, always shown: the mods' script time and their faults (the mod inspector, <kbd>F8</kbd>, is the Mods tab's) | Off |
| | Seasonal events: pretend the date is | A date, as 2026-12-25, or a date and time, as 2026-12-25 18:00 (your PC's time zone): the seasonal events go by it instead of your PC's clock, to try an event's start and end; empty, your PC's clock | Empty |
| | Input recording: Record input | Records your input from the game's next update until you press it again: the controller, motion, the mouse camera, and the cheats' teleports and switches. The file goes in your folder, `recordings/`. For tests and bug reports | |
| | Input recording: Play recording | Opens a page: Stop playback while one plays, Last recording, then your recordings, newest first. your character is taken to a recording's age and map and put where it started; your controller does nothing for the game until it ends or you stop it, and the menu turns compact so you can watch | |
| | Input recording: Drift correction | Off, Every update, Every second, Every 5 s: how often a replay puts your character and the camera back on the recording while they are within 1 m of it | Every update |

For mouse-like motion aiming, set Motion style to Custom. Set Gyro active to Always or When the game allows, which activates
custom gyro while aiming supported items. Gyro space sets how controller rotations map to camera movement. You can adjust
horizontal and vertical sensitivity, the gyro dead zone and tightening, and pause by touching a supported controller's touchpad.
Use Recalibrate gyro in either style. Set the controller down until the row says Done. Touchpad pause needs SDL to see the
controller's touchpad: when motion comes from the HID fallback and SDL has no matching controller with touch data for it,
touching the touchpad does not pause the gyro. That is expected on a Steam Deck started from Steam: its built-in gyro
comes through the HID fallback, and Steam keeps SDL from opening the Deck's own controls, so its trackpads do not pause it.

The menu opens on the **Display** tab: the **Screen** (with **HDR**, its tuning on the **Customize HDR** page, shown
while HDR is on), the **Output** (with NVIDIA Reflex and AMD Anti-Lag 2), **Frame generation**, the CRT filter,
**Picture** (including ReShade presets) and **Accessibility**. The **Graphics** tab starts with **Global**: the Quality preset,
the Profile, GPU performance, the frame rate cap and the **FPS counter** (its position, size and lines on the **Customize FPS Counter** page, shown while it is on); then
**Upscaling**, **Neural Rendering** (DLSS 5, only where it runs), **Detail**, and **More graphics settings**: the graphics
card and the **VR Headset**. The **Gameplay** tab starts, on a seasonal event's days, with that event's switch ([Seasonal events](#seasonal-events)),
then the **HUD** (each part of it moved and sized on the **Customize HUD Placement** page, shown from **Middle 16:9**
on), then the menu's own size, theme and languages under **Interface**, then the game's own rows under **General**.

### The Debug tab

The **Debug** tab is for testing. Its **Cheats** page has **Enable cheats**; turned on, it shows
the cheats: flight through walls, a free camera, teleport, the time of day, the inventory and others. Turning cheats on
also turns **Autosave** off. Cheats that mods bring are on their pages of the Mods tab. The tab's **Developer** page
holds workarounds to try when a helper asks you to. The **FPS counter** is on the **Graphics** tab, under
**Global**.

## The benchmark

**Graphics → Benchmark → Run benchmark** measures how fast the game runs on your PC, the same way every time, so you
can compare settings, drivers or PCs. The game starts again into a new game of its own (your saves are not opened and
nothing is kept), skips the opening, and goes to two demanding places in turn: the **Market** with its crowd, then
**Hyrule Field** as Link comes out of the Market. In each, at 6:00 in the morning, Link stands still for 10 seconds, runs forward for
5, stands for 10, runs for 5 and stands for 10 while every frame is timed. Then a recorded route plays: Link is taken to
**Zora's Domain** and walks through it while it is timed. It plays at real speed, Link and the camera held to the recording, so every PC sees the same walk. Link takes no damage. It takes about three minutes, with **Benchmark v0.1** in the top left corner and the FPS counter on **Dev**; the controller, the mouse, the
keyboard and the menu do nothing until it ends (closing the window stops it). Keep the game's window in front: a timed
place whose frames stop for over a second (the window behind another, with **Pause in background** on) is timed again
from its start, and a run that cannot time it whole stops. Then the game starts again into your game and shows the
results, or, when the run stopped, why:

- **Avg FPS**: the average frame rate.
- **1% low** and **0.1% low**: the frame rates of the slowest 1% and 0.1% of frames. Lower lows than the average mean
  stutter.
- **p99 ms** and **Max ms**: the frame time 99% of frames beat, and the slowest frame.
- **Hitches**: frames over 50 ms and over three times the usual frame, the stutters you see (a shader built for the
  first time is one).
- **Still FPS** and **Moving FPS**: the average frame rate while Link stands, and while he runs (on the **All** row,
  over every place).

Above them it says what it ran on: the benchmark's version, Longshot's, the GPU and driver, the CPU, the size drawn and
the upscaler, and the settings. **Copy** puts all of it on the clipboard as text, **Open logs** opens the folder of the
game's logs (each run's log keeps its result).

**Benchmark settings** chooses what it measures with: **Your settings** as they are, or a preset (**720p**, **1080p**,
**1440p**, **4K**) that sets that output resolution with no upscaler and no frame generation, and every other row of
the Graphics and Display tabs (filtering, grass, shadows, post-processing, HDR, the CRT filter and the rest) at its default, for the benchmark alone: use
a preset to compare PCs. Your screen's rows (fullscreen, monitor) and the HUD's placement stay yours. Every benchmark
runs with V-Sync off, no frame rate cap, no fast-forward, Autosave off and Skip cinematics on, so it measures the PC,
not the cap; a setting you give it on the command line does not change these. A launch option that caps the frame rate
or scales the picture (`HOS_FPS_MAX`, `HOS_RES_SCALE`) is named in the results' **Settings** line as a change. **Last results**, there once a benchmark has run, shows the last results again.

From a terminal, `longshot-builder play --benchmark` runs it and prints the results instead (the program in your
Longshot version's folder; `--preset 1080p` for a preset, `--passes 3` to go round three times, `--benchmark-out
results.json` to keep them as JSON). It exits with 0 when the run finished.

## About some settings

- **Brightness, Contrast, Saturation and Gamma:** in **Display → Picture**, for a screen that shows the game too dark,
  too flat or too dull. If the game looks too dark, raise **Gamma** first: it lifts the shadows and keeps black and
  white where they are. They grade the whole picture, the HUD with it, in SDR and in HDR, and are remembered. While all
  four are at their defaults nothing is drawn. Sharpness is the Graphics tab's **Sharpness** row.
  When Brightness or Contrast raise the light, the bright tones are squeezed toward SDR white (in HDR, toward the peak
  brightness) so they stay apart instead of clipping together; SDR white, or the HDR peak, stays where it is. In HDR the
  paper white can move with these sliders. On Windows with NVIDIA Streamline DLSS Frame Generation, any output effect (this one
  with a slider moved, the CRT filter, Colour vision) makes the game withhold the picture from before the HUD that
  Streamline is otherwise given, so the HUD can move with the scene in the generated frames; keep the four at their
  defaults there if that bothers you.
- **Colour vision:** in **Display → Accessibility**, choose **Off**, **Protan (red-green)**,
  **Deutan (red-green)** or **Tritan (blue-yellow)**. The setting takes effect immediately and is remembered.
  It shifts colour differences while preserving brightness. The three modes are fixed presets and their
  usefulness varies by player and scene.

- **Quality preset** sets Render resolution, Window scaling filter, Sharpness, Frame pacing, Game speed, Profile and
  Shadow resolution for a card with that much memory. It leaves Frame generation as you chose it, and the Upscaler
  too, except that **Auto (this PC)** picks one. DLSS, FSR 4 and XeSS reach 100% only as DLAA or native AA, which a
  preset does not choose, so Balanced, High and Ultra give them 92%; **Auto (this PC)** still picks an upscaled share
  (at most 67% on DLSS, FSR 4 and XeSS).
  Changing most other rows yourself sets it to Custom.
- **View Distance & Vegetation** opens the distance controls. Auto follows the graphics quality tier. Minimum uses
  Performance, Low and Balanced use Original, High uses High and Ultra uses Ultra. Extreme is manual only.
  Choosing a distance preset clears individual distance overrides. Changing overall quality keeps them.
  **Object detail distance** controls model detail, including terrain; trees keep the game's own.
  **Steady model detail** (off by default) picks each model's detail by its distance from the camera and the game's own
  field of view: turning the camera, or a wider Field of view, no longer changes it.
  **Tree and bush distance** affects trees and undergrowth. **Ground detail distance** extends pebbles and small flowers. **Sun shadow distance** changes coverage
  independently of resolution. Farther shadows can look softer.
  The table shows the distances each preset applies to rows that still follow Auto.

  | Preset | Object detail | Trees and bushes | Ground detail | Decorative grass | Sun shadows |
  |---|---:|---:|---:|---:|---:|
  | Performance | 75% | 75% | 100% | 1× | 75% |
  | Original | 100% | 100% | 100% | 1× | 100% |
  | High | 125% | 125% | 200% | 2× | 100% |
  | Very High | 150% | 150% | 300% | 2× | 125% |
  | Ultra | 200% | 150% | 400% | 3× | 150% |
  | Extreme | 200% | 150% | 400% | 4× | 150% |

- **Grass renderer** controls the simulated grass around your character, or around the camera when it is far away
  (a cutscene's, or the free camera's). Auto currently uses Original. Off hides simulated grass and remembers the
  Longshot settings. Switching to Longshot may pause briefly to prepare shaders. **Grass quality** sets density,
  distance and fade start together. Density limits blades per full patch. Distance sets the radius of that grass. Fade
  start sets where grass begins thinning as a percentage of that radius.
  The fade can steepen automatically to stay within GPU capacity.
- **Reset to recommended** restores Auto on this page. **Restore original game settings** restores the game's
  distances and grass renderer. Reset to recommended follows the quality tier. Restore original also resets the hidden Longshot sliders to Balanced.
- **Auto (this PC)** chooses for the PC it runs on: the memory tier from the card's video memory (Minimum on an
  integrated GPU, a Steam Deck or a card without mesh shaders), DLSS on an NVIDIA RTX card or FSR 4 on an AMD RDNA 4 card (RX 9000)
  where the build has them. An integrated GPU on a PC that reports 4 CPU threads or fewer (not a Steam Deck) gets
  **Upscaler** Off at 33%, since the game's own upscaler has no 33% step and would run 50%. A PC already on Auto keeps its
  old choice until Auto chooses again, which it does by itself when the card or the screen changes; to get this one now,
  set another preset and back to **Auto (this PC)**. Each tier carries its own **Render resolution** with it, on the game's
  own upscaler: Minimum 50%, Low 75%, and Balanced, High and Ultra 100%. An RTX or RDNA 4 card that gets its hardware
  upscaler gets that upscaler's own share instead (Low: Performance at 50%, Balanced: 58%, High and up: 67%). The game's
  own upscaler has a 50% floor (Off at 33% on a 4-thread integrated GPU is the one exception), and the
  reason is the cost of pixels: on an integrated GPU or a card without mesh shaders, what a frame pays for is usually the
  pixels it has to fill, and half of each side is a quarter of them. The floor is deliberately low because Auto has to be
  safe on a PC it has never seen: on an Intel i3-1115G4's integrated graphics, even Minimum's 50% measured 60 to 220 ms of
  GPU time a frame in Kokiri Forest, 3 to 5 fps, which is why a machine with four threads or fewer starts a third lower
  again at 33%. The measuring described below is what lifts a row once Auto knows the machine, so a floor that looks
  conservative is not a ceiling. On a Steam Deck, known by the model the machine reports for itself (`Jupiter` the LCD,
  `Galileo` the OLED) or, where it does not say, by the name its graphics chip reports (LCD `Custom GPU 0405`, OLED
  `Custom GPU 0932`), it sets the Render resolution to 100% instead of Minimum's 50%. At the Deck's own screen the Output
  resolution is the panel, 1280x800 on either variant, so 100% is 1280x800 and Minimum's half of it is 640x400. Started
  docked, the Output resolution starts at the smaller of the display's size and the game's docked start size of 2560x1440:
  on a 1080p TV that is 1920x1080, and an Output resolution you saved there stays, including back at the Deck's own
  screen. 100% is a share of whatever that size turns out to be: this row is never a cap on the display you chose. The stepping described below does not run on a Deck, so the row Auto wrote holds through the game; what is
  drawn can still follow the Upscaler row's own stops, as it does on any PC. A Deck player who wants the frames more than
  the sharpness sets the row by hand and the game leaves it there. A Deck that was already on Auto when this changed keeps
  the row it was given until Auto chooses again: it does that by itself when the card it reports or the screen it starts on
  changes, and you can make it choose by setting another preset and back to **Auto (this PC)**. Elsewhere, once enough windows of play have been measured, Auto
  lowers the Render resolution a step while frames are missed with the GPU busy, or raises it while the cap holds with the
  GPU under half busy: at most two steps. It chooses again when the card or the screen changes; `longshot_log.txt`'s
  `Auto (this PC)` lines say what it chose and why.
- **The scaling rows**, in the picture's order: **Output resolution** is the size of the whole frame, HUD included. The
  **Upscaler** fills it from the 3D, whose share is the **Render resolution**. **Off** is no upscaler at all, not even
  the game's own: the fastest choice and the roughest edges (only what **Anti-aliasing** gives them). For DLAA
  or an upscaler's native anti-aliasing, turn **Dynamic resolution** off and set **Render resolution** to 100%.
  **Sharpness** sharpens the 3D right after the Upscaler, before the HUD is drawn, so never the HUD, menus or movies.
  The **Window scaling filter** then scales the frame to your window. For the sharpest picture, set the Output
  resolution to your screen's size: the filter row then shows "Not needed (window = output)". NVIDIA DLSS, AMD FSR 4 and
  Intel XeSS need files of their makers' ([optional upscalers](advanced.md#optional-upscalers)); AMD FSR 3.1 is in every
  build.
  For a non-AI alternative to the game's own upscaler, choose **Off** on the Upscaler row and select a smaller Render
  resolution. This stretches the picture with a linear filter; its appearance and performance differ from the game's network.
  On many graphics cards that are not NVIDIA's, the Steam Deck's among them, the game's networks for 67% and 50% cannot
  run. The **Game's own** upscaler then enlarges the picture with AMD's FSR 1 in their place, which keeps edges cleaner
  than a plain stretch.
  **MAKO Scaler** also leaves the game's network out and works from one frame at a time: it enlarges it with a
  sharper filter than Off's and its own sharpening, set by **Sharpness** (50 to 80% is a good start). It adds no
  anti-aliasing of its own (only what **Anti-aliasing** gives smooths edges), so edges can shimmer, more at low Render resolutions
  and in generated frames. It works with HDR, Dynamic resolution and frame generation (FSR 3.1 FG or Built-in FG), and
  does not touch the HUD.
- **Aspect ratio** is the game's 16:9, your monitor's shape, marked "(monitor's)", or another shape the Output
  resolution's sizes have (4:3, 16:10, 21:9, 32:9, ...). It and the **Output
  resolution** move each other, so each size is the picture drawn: on a 3440x1440 monitor, your monitor's shape moves
  1920x1080 to 2584x1080 (the same height, the width at your monitor's shape, as Custom where the list has no such
  size; one that would pass 5120x2160's pixels gets your monitor's shape at fewer, the picture the game already draws
  for it: 3840x2160 to 5120x2144, which keeps the GPU's load where it was) and the game's 16:9 moves it back, to the
  size it came from (after a restart, to the listed 16:9 size nearest it that draws it: 5120x2144 to 3840x2160); the game's own
  2048x1152 moves to 2752x1152 and back. Another shape moves it to a size of that shape at the same height, the
  listed one where there is one (4:3 from 1920x1080: 1440x1080, with bars at the sides on a 16:9 monitor; 21:9:
  2560x1080), and the game's 16:9 brings it back. Choosing a size of your monitor's shape sets the Aspect ratio to it,
  a 16:9 size to the game's 16:9, and a size of another shape shows that shape. With the Handheld profile it offers
  the game's 16:9 and your monitor's shape alone, drawn at the handheld size (1536x864) whatever the Output resolution,
  which it leaves as it is (a shape saved before shows as your monitor's shape, which it draws). From a size too tall
  for a 16:9 size the game draws at its height (4400x3304), the game's 16:9 moves it to the largest listed 16:9 size
  under it.
  A settings file from before (an older Longshot's, a launcher's) with a 16:9 size and your monitor's shape keeps
  them: the game widens that size to the monitor it starts on (1920x1080 draws 2584x1080 on a 21:9 monitor and
  1920x1080 on a 16:9 one), and the closed Output resolution shows the picture drawn. Only your own change in the menu
  saves another size. As the game starts, a size of your monitor's shape sets the Aspect ratio to your monitor's
  shape, and the game's own 2048x1152 (which the game draws at 16:9) to the game's 16:9.
  **Output resolution** lists the sizes largest first, each with its shape: your screen's own marked "Native" and the
  game's own 2560x1440 "Game's". The closed row shows the size and its shape ("Native" only in the list). The common ultrawide sizes are listed on every screen: on a 16:9 one a 21:9 or 32:9
  size draws that wider picture, the camera seeing more at the sides, with bars above and below in the window or
  fullscreen. A size larger than your screen is drawn at that size and scaled down. For a size the menu doesn't offer, choose
  **Custom** at the top of the list and type it in **Custom output size** (`<width>x<height>`, each side a multiple of
  8, from 640x360 up to 7680x2160's pixels, between 5:4 and 48:9); the menu says why it refuses one. A size the list
  has is chosen there instead.
  For three 16:9 monitors, use `5760x1080` or `7680x1440` with a window that spans all three.
- **Visual FPS target** (shown when **Frame generation** is **Auto**) caps the rate Auto aims for (**Display Hz**,
  **60**, **72**, **90**, or **120**, never above the display's own refresh). Auto also steps its made-frame cap down
  automatically if the GPU or display pacing becomes overloaded and skips interpolation across sudden single-frame
  hitches.
- **Frame generation by** chooses who makes the extra frames: **DLSS FG** (NVIDIA DLSS Frame Generation, RTX 40 and
  newer, the default where it runs: up to 6x on an RTX 50, 2x on an RTX 40 without mods), **FSR 3.1 FG** (AMD's, on any GPU, the
  default elsewhere) or **Built-in FG**. In a Windows game built with NVIDIA Streamline, DLSS FG's frames at a fixed
  multiplier with NVIDIA DLSS or DLAA as the Upscaler are made and shown through it, at a more even interval; NVIDIA's loader has to be there before the game
  opens its window, so turning them on or off asks for a restart (named **Frame generation (Streamline)**). The choice
  then reads **DLSS FG (Streamline)** (the FPS counter, shorter, says DLSS FG). With V-Sync On or Auto, the frames shown are then held
  just under the screen's refresh, as NVIDIA's driver holds them with G-SYNC (116 FPS at 120 Hz), so at 2x on a 120 Hz
  screen the game renders 58 FPS, not 60, and on a 60 Hz screen 29.5, with low latency. With V-Sync Off they are not
  held: the game renders more frames, and the picture can tear. **Frame pacing** (Debug tab) shows those frames at an even interval: less
  stutter, up to a frame of delay. **Present queue** (Debug tab) can make them more even with V-Sync Off on some cards,
  but lost the GPU on others: if the game then crashes before you reach the menu, turn the row off for one start with
  [a `LONGSHOT_SET` line](advanced.md#switches-longshot_envtxt) (`system/developer:present_queue=false`). **Game queue priority** (Debug tab) at **Low** can make them
  more even too, with NVIDIA's driver on Windows, but the game then slows down a lot while another program (a video, a
  stream, another game) uses the GPU; with it at Low, turning Frame generation on or off waits for the next start, except
  while NVIDIA Streamline makes DLSS FG's frames, where Fixed to Off changes at once.
- **DLSS FG through** chooses who runs DLSS FG's frames where both can: **Streamline** (the default) or **NGX**, NVIDIA's
  own library, as in a game without Streamline. The row shows only with Streamline's files and NGX's `nvngx_dlssg.dll`
  both in place, with Frame generation by at DLSS FG. A change applies after a restart (named **DLSS FG through**): until
  then, the one the game started with makes the frames, and the row's line says which makes them after it. At Frame
  generation's Auto, or with an Upscaler other than NVIDIA DLSS or DLAA, Streamline does not run, so the row is locked
  and its line says why. The log says which one runs: `vk: Streamline started for DLSS Frame Generation`, or `vk: Streamline: not
  started: the DLSS FG through setting chooses NVIDIA's NGX`. A game folder without NGX's `nvngx_dlssg.dll` uses Streamline
  even with NGX saved; and where NGX was chosen but does not make the frames, the row stays, so you can choose
  Streamline again.
- **Game frame rate cap** limits the frames the game renders: with a cap of 60 and Frame generation at 2x, the output
  reaches 120 FPS. A cap above 60 is experimental: the game keeps real time, but some cutscenes and bosses count frames
  and can misbehave. **Uncapped** renders as fast as the PC can; with V-Sync on, the display's refresh still holds it.
  Not every screen follows the cap. The pause menu, the game over screen and the Insert menu run at the cap, but at 60
  at least, and never above the display's refresh rate: on a display under 60 Hz they run at its refresh. The title screen and file select run at 60, as their movie does
  (the Insert menu opened over them runs at its own rate). Movies play at 60. A loading screen runs at the cap, 60 at most.
  The 30 and 45 FPS caps keep the game at real-time speed, even when Game speed is Per frame.
- **V-Sync:** Auto is mailbox where the driver has it (no tearing, no wait), else On, or Off on Windows. With NVIDIA's
  driver on Linux Auto is On: mailbox there made the game stutter now and then (`RX_VK_VSYNC_AUTO_FIFO=0` gives Auto's
  mailbox back). On waits for each refresh; Off shows each frame at once and can tear.
- **HDR:** Expanded expands the game's SDR picture; Native is the game's own HDR, with the **HDR tone mapper** row.
  With PsychoV35 the game's scene is also drawn at higher precision, so skies and the sun's glow have no bands (with frame
  generation on, its frames keep them until its own 10-bit fix).
  On Windows, if the game stays SDR, the HDR row's help says why ([HDR stays SDR](common-issues.md#windows-hdr-is-on-but-the-game-stays-sdr)).
- **CRT filter** adds scanlines and a phosphor mask to the finished SDR picture, HUD included; **CRT lines** is its
  virtual line count. Native HDR leaves it out.
- If the renderer cannot provide simulated grass pools or push descriptors, the Grass renderer row is locked.
  The game displays Original grass and keeps your saved choice, including Off, for the next supported run.
- **Bloom resolution** scales the image used for glow around bright lights. At 50% or 75% the glow stays on.
  **Depth of field** toggles the blur on distant scenery and out-of-focus areas in gameplay and cutscenes.
  **Fog resolution limit** on the Volumetric Fog page caps each dimension of the fog volume at 50% or 75%.
  Areas already below the limit keep their own resolution. When **Disable volumetric fog** is turned on, the fog
  volume is automatically capped at 50% without changing your saved **Fog resolution limit**, and turning it back off
  restores your saved limit immediately. All three keep the game's look by default and stay
  independent of distance presets and fog density profiles.
- **Anisotropic filtering** keeps the ground sharp at a slant; 16x costs little on most cards, and Game's is the
  console's own. Above Game's, a few effects can look grainy; Game's draws them as the console does.
- **Variable Rate Shading** shades parts of the picture more coarsely to raise the frame rate when the graphics card is
  the limit (Off, Quality, Balanced, Performance, Fixed focal; shown only on a GPU with attachment VRS and storage image
  support). Quality keeps the most detail, Performance the least, and Fixed focal keeps the middle sharp while coarsening
  the outer borders without per-frame analysis. Turning it on takes one restart, and that first start prepares the
  shaders again, so it takes longer. After that you can switch between the modes, Off included, without restarting. **VRS focal protection** (on by default while an adaptive mode is active) keeps Link, the active lock-on target, and Navi's attention target at full shading detail; it changes live without restarting.
- **Shadow resolution** sets the sun's shadow maps: Auto picks by the card's memory (the game's 1600 up
  to 6 GB, High at 8 GB, Highest from 12 GB). Highest is 3072 pixels a side at 16:9, the game's own
  highest. On a picture wider than 16:9 the view covers more ground at the sides, so Highest grows with it (4512 at 21:9,
  5120 at 32:9) to keep the shadows as sharp as at 16:9. On Highest the nearest shadows shimmer less while the camera turns or
  you walk: the shadow map near your character stays put in the world instead of following the view. The steady fit is
  a little coarser than the game's own fit standing still, so below Highest the game's fit is kept.
- **Decorative grass distance** sets how far the short grass blades reach: the starting forest's tufts and the moss on its stones. The game
  picks patches within 22 m of your character (30 m in the water region) and thins blades by distance from the camera, from 12 m to about
  20 m. 2x, 3x and 4x extend their radius and fades by that factor. Game's keeps the console's reach. Auto follows the view distance preset. The
  change applies at once.
  This row does not change the large-scale turf controlled by **Grass renderer**.
- **Volumetric Fog**, under **Graphics → Detail** below **View Distance & Vegetation**, controls the two environment-palette volumetric layers. **Game's** changes nothing. **Less close Fog** sets
  Ground scattering to 300% of each area's original value. **Clear Ground** and **Clear Sky** disable one complete layer, while
  **Fully clear** disables both. These named presets apply globally. **Custom** reveals the manual Ground and Sky
  sections and a **Use global settings** switch. With it on, one Custom profile applies everywhere; with it off, each
  visited area has its own Custom profile. Those profiles save automatically with the rest of the profile's settings.
  **Near density multiplier** and **Far density multiplier** scale each palette's effective values from x0.0 to x20.0 in 0.1 steps.
  At x1.0 they use the game's amount, and x0.0 removes that density. Neither
  density describes all visible haze. **Noise strength** scales each palette's cloud-like variation from 0.0% to 300.0% in 1.0 percentage-point steps; 0%
  makes that layer uniform, 100% retains the game's amount and 300% triples it. **Scattering strength** and
  **Emission attenuation** scale the area's original values from 0% to 500% in 10 percentage-point steps. At 100%
  they match the original palette, even when one Custom profile is shared across areas. Scattering preserves the palette's
  balance between haze and light shafts. Higher emission attenuation reduces the layer's glow. **Absorption** uses a
  0.0-to-3.0 scale in 0.1 steps. Higher values remove more light and can darken the entire scene. Each slider's **Game's** stop sits
  just left of zero and uses the palette's original value. The layer reset returns its controls to **Game's**.
  Older profiles keep their absolute Scattering strength and Emission attenuation until you adjust those sliders or
  reset their layer. The affected rows show **Previous value**, and changing a row switches that setting to percentages
  in the global profile or the current area's profile.
  Set **Layer enabled** to
  **Off** for complete removal of one layer. The master switch takes precedence and can remove gameplay fog such as the
  Lost Woods' black exits. Placed mist effects and local fog volumes are separate from these Ground and Sky controls.
  After starting the game, resource discovery can take a little while before Custom values first apply.
- **Ray tracing** (experimental; Graphics tab, Detail): ambient occlusion and sun shadows traced in place of the game's own, shadows
  from the lamps nearby (lanterns, torches, the fairy), which the game lights without any (their darkness is an estimate), light
  bounced into the shade on top of its baked light, and reflections of the scene where the game shows its environment map.
  The row shows only on a GPU with Vulkan ray queries (the graphics card's driver must offer them), and from NVIDIA only on
  an RTX card: on the others the driver traces in software. It sets the rows of the **Ray tracing settings** page at
  once: Low the ambient occlusion (Low) and the sun shadows, Medium adds global illumination and reflections, High every
  part; these levels are provisional until measured. It costs a lot of GPU time: ambient occlusion (Ultra), sun shadows,
  global illumination and reflections (Max roughness) together took the GPU from 9 ms to 17.4 ms a frame, about 8.5 ms more,
  at 4K with DLAA on an RTX 5090. All are Off by default and change at once. The first time global
  illumination or reflections are switched on, the game's lighting is patched in the background: it looks as before until
  that is done, a minute or so. **Ray-traced lantern lights** makes the lanterns' glowing bulbs, and flat surfaces the game draws
  glowing (windows, signs, panes), real lights that light and shadow their surroundings, on top of the game's baked glow; it goes
  through global illumination's light, so it needs that row on, and shows at night (by day the bulbs are out). With Ray-traced
  reflections on as well, the lights also give glossy surfaces (water, metal, polished floors) a highlight. Torches and
  campfires are not lights of this row yet.
- **GPU device** matters on a PC with more than one graphics card: Auto prefers a dedicated one. The card you choose is
  remembered as that card, not its place in the list.
- **Threaded rendering:** On draws the picture on threads of its own (a render thread and a recorder thread) while the
  game goes on to its next frame, for a higher frame rate on a processor with cores to spare; it can still show
  flashes. Auto counts the processor's cores for the game: both threads with 4 or more, the recorder thread alone with
  fewer, Off where it is not safe. On integrated GPUs (whose buffer pools are not mirrored by default), Auto keeps the
  render thread off and runs the recorder thread alone. The count is
  of the cores the game may run on: a launcher or tool that limits the game to some logical processors limits it too (two
  cores' four threads count as 2). Where the cores can't be read, it counts logical processors. It applies after a restart.
- **Robust buffers** drops a read past a buffer's end instead of stopping the GPU: Auto is on, on every card.
  **ASTC as RGBA8** is the [AMD texture workaround](common-issues.md#amd-blocky-textures-solid-rectangles-in-the-sky-or-dark-courtyard-surfaces).
  **Intel shader compiles** (Intel graphics on Windows): One at a time is the safe choice; Side by side builds faster
  on many cores but can crash in Intel's driver. Auto is side by side on the Arc B-series with driver 101.9154 or newer,
  and for the graphics pipelines the build prepares on every Intel GPU with driver 101.9175 or newer.
- **FPS counter** (Graphics, Global) has five levels: **FPS**; **Frame time** (with the 1% low, green at the cap's rate, amber under it,
  red under two thirds of it); **Graph** (the last 4 seconds, red marks over frames that took twice the cap's time);
  **Breakdown** (where each frame's time went: the game, the renderer, the waits); **Dev** (the renderer's own numbers,
  for bug reports). Its footer shows the version, CPU, GPU and driver, then the resolution the 3D was drawn at and what
  upscaled and anti-aliased it, as the last frame drew them. **Customize FPS Counter** (shown while the counter is on)
  sets its position and size, turns the Dev level's lines on or off and can show the footer at every level. The counter is the system mod *FPS counter*: turning it off in the Mods tab
  takes the counter and its rows away.
- **Game speed:** Per frame slows the game whenever it is below 60 fps; Real time keeps normal speed down to 15 fps.
- **Field of view** changes the gameplay camera's angle: 100% is the game's. Cutscenes, the HUD and movies keep theirs.
  It sets what the 16:9 part of the picture shows, so a value looks the same on every screen, and a wider or narrower
  screen adds to it. Lower it for a closer view.
- **Skip title screen** loads your most recent save at the start, once you have saved once. It presses A for you on the
  title screen, its file list and its Yes, each as soon as the game waits there; the game itself loads the save. Where
  the game does not tell its screens (another version of it, or none told by 45 s), it presses A every couple of
  seconds instead. With no save yet the title screen stays, so a new game can start. It waits while this menu is open.
  When the launcher starts the game on a save you picked, the game goes to that save the same way, whether this row
  is on or off, and the row stays as you set it. If that save is not there, the title screen's file list is left for
  you to choose from.
- **Game language** is saved with your other settings (`game_language` in your profile's `settings.toml`), read at the next start. An
  update keeps it, and so does a new version for that profile; the launcher's Game language on the Profiles page sets
  the same one. Until you choose one, the game is in the language its build was made in. **Menu language** is this
  menu's: its translations are machine-made, and corrections are welcome.
- **Bug report** saves what a report needs in a new folder ([what is in it](reporting-and-contributing.md#report-a-bug)).
- **Speaker layout:** Auto is 5.1 when the output device has 5.1 speakers, else stereo. Mono puts both channels in both
  ears. **Microphone** is what the game hears when its own microphone option is on; **Test microphone**
  shows its level.
- **Controller speaker** (a page on the Audio tab) plays chosen kinds of the game's sounds on a DualSense's own speaker:
  the companion's voice and flight, targeting, the instrument, pick-ups, items, fairies, the menus' sounds, the Stone of Agony,
  the low-health alarm, fishing and bottles, each Off, Controller only (no longer on the TV) or Controller + TV, with a
  volume for the speaker. **Controller sync** lines the two up: below 0 the TV's copy of the Controller + TV sounds waits
  for a controller that plays later, above 0 the controller waits for a TV that plays later. With headphones in the
  controller's jack, **Controller headphones** decides: All sound (as on the console) plays the whole game on them
  and the TV is silent, Controller sounds sends them only what would play on the speaker, Off leaves them out; they have
  their own volume. On a cable, while an instrument's sound plays on the speaker the vibration is at half, as the motors would shake it into
  crackling. With **DualSense HD Haptics** on, its taps play on the speaker together with these sounds; off, the speaker
  plays these sounds alone. On a USB cable (Windows), Windows must identify its sound card as belonging to the
  controller; the speaker is unavailable over the cable when the two cannot be matched. On Linux the card is found by its
  name: with several DualSense cards and Vibration off, none is chosen. Over Bluetooth the speaker works with **DualSense HD
  Haptics** on; headphones in the jack and a Controller sync above 0 are for the cable. Several DualSenses on the same
  kind of connection play the same sounds; with some on a cable and some on Bluetooth, the cabled ones do. The sounds are told apart by the archives of your own copy of the game, read at
  the start.
- **Mouse camera:** Native turns the camera with the mouse one to one, as in a PC game: the camera that follows your character,
  and also the aim (the bow, the slingshot, the hookshot, first person), the aim while locked on, the lock-on's own turn,
  riding the horse and the event and talk cameras you can turn. A controller works beside it: whichever of the mouse and
  the right stick turned the camera last has it. After the mouse, the view stays where you left it and the aim starts at
  the pitch the view had; after the stick, the camera and the aim are the game's own until the mouse moves again. As the
  stick uses the mouse in the right stick's place (<kbd>-</kbd> and <kbd>=</kbd> change the sensitivity in game); Off
  leaves the mouse out. The controller's right stick turns the camera with every choice. **Mouse aim sensitivity** is how
  far the aims turn for a mouse movement, in percent of Mouse sensitivity: at 100% they turn as far as the camera does.
  While an input recording is made or played, the aims take the mouse as the stick, so a replay turns them as the
  recording did.
  **Disable camera centering** stops the game turning the camera toward your movement, and keeps the aim's
  direction when you stop aiming, instead of swinging the camera back behind your character.
- **Camera speed** is how fast the right stick and the camera keys turn the camera, in percent of the game's own.
- **Stick dead zone:** how far a stick moves before it counts. Lower it for a precise stick, raise it for one that
  drifts. Any whole percent from 0% to 50%, 20% by default (it was 24% before: a dead zone you chose keeps its
  percent, and one you never touched is now 20%).
- **Stick range:** how far a stick is pushed before the game counts it as fully tilted. Some controllers report a
  little less than the whole way on a full push, and your character rolls only from a full tilt, so they keep running
  instead.
  The default, 95%, counts a push that close as a full tilt; if your character still runs, lower it to 90%. 100% passes the stick on as the controller reports it.
- **Vibration:** Auto plays the best each controller can (a DualSense its voice coils, on a cable or over Bluetooth;
  an Xbox One or Series controller all four motors; a Switch Pro Controller its HD rumble; a Steam Controller (2026) its
  grips, still experimental; a Steam Deck the actuators behind its trackpads, each side at the game's own pitch, in
  place of Steam's own rumble there; any other its two motors); Basic plays the two motors on every controller.
  **Test vibration** says what plays the controller you used last. **DualSense HD Haptics** (on) adds the DualSense's
  speaker and its L2/R2 to that: soft taps from the speaker, and a kick in a trigger you hold when something hits.
  **DualSense game-aware triggers** (on) makes R2 follow what your character holds on ZR: the bow and slingshot draw as you pull,
  the Hookshot has a notch to aim at, the Megaton Hammer is heavy and strikes, Din's Fire hums. It changes only what you
  feel, never what the game reads.
- **DualSense light bar and mic light** (on): the bar flashes red when your character is hit and breathes orange at one heart or
  less (after either it is blue); the microphone light breathes when the controller's battery is at 20 % or less.
- **Hookshot: squeeze to fire** and **Hookshot: let go to cancel** (both off) change how the Hookshot and Longshot on ZR
  work: squeezing an analog right trigger all the way fires without letting go; letting go of a held aim lowers it with
  the game's own Put Away button, which follows the game's Swap Jump Controls option.
- **Touchpad opens Map and Pause** (off): the left half of a DualSense or DualShock 4 touchpad presses Minus, the right
  half Plus, and the touchpad no longer opens the menu.
- **Lift weak rumble** makes faint vibration easier to feel, and **Xbox direct rumble** (off) mixes the game's vibration
  straight onto an Xbox pad's four motors.
- **Motion** (a page on the Controls tab): the gyroscope aims where the game uses motion, with Switch Pro controllers,
  pads in Switch mode, DualSense and DualShock 4. With Steam Input on, also the Steam Controller (2026), the DualSense
  (and Edge) and the Steam Deck's own controls (Windows, Linux and SteamOS), whose motion Longshot reads beside Steam:
  Steam keeps your layout for the buttons and sticks, and Longshot turns the controller's gyro on even when that layout
  doesn't use it. With several of them on, the one whose buttons or sticks you used last aims. Set the pad down for a
  second if the aim creeps. With the VR Headset on, **Aim hand** makes a VR controller aim the same way (Right by
  default; [Headset](advanced.md#headset)).
- **Walk mode** and **Walk speed:** while the Walk key is held (<kbd>Caps Lock</kbd> unless you change it), the movement
  keys tilt the stick only Walk speed of the way. With Toggle, one press walks and the next runs.
- **Sprint** (Controls tab, off by default): your character runs the game's own run, the one after a roll, without the
  roll. By default (its **Toggle** on the Bindings page's Sprint on), press <kbd>Shift</kbd>, or
  on a controller press the left stick in, and run: the sprint lasts until you stop (a few frames standing still, or a
  second and a half after a press made standing still, to start moving), or until you attack, target with ZL, use an
  item, talk, swim, climb or ride, or press it again. A roll, a jump or a turn, a U-turn too, keeps it. Opening the menu
  or the game's pause, or switching to another window, does not end it: back in the game, you have the same second and
  a half to move on. With the Toggle checkbox off, hold <kbd>Shift</kbd> or the left stick pressed in while you move
  instead; let go and you move as before.
  Sprint never presses A: you run past people, signs and pots without talking, reading or picking up, and A rolls or acts
  as usual, sprinting or not. In a conversation or a cutscene the left stick's press is the game's again (it hides the
  text box) and starts no sprint. Sprint is disabled while the instrument is waiting for a note. Turning the row on moves <kbd>Shift</kbd> from B
  to Sprint (B goes to <kbd>V</kbd>, when no control has V) and the left stick's press from LS to Sprint; turning it off
  puts them back. Controls you rebound yourself are left alone, and the Bindings page's **Sprint** row rebinds it.

### Seasonal events

Longshot has events for the time of year, each on within its own dates: **Christmas**, on 24 and 25 December,
brings snow, lying and falling, coloured lights in the streets and decorations. While an event is on, a welcome shows
once each time you start the game. **Seasonal events** on the Gameplay tab opens their page, with each event's switch
and settings under its name. On an event's days, its switch is also the first row of the Gameplay tab:

- **Christmas:** Christmas (the whole event, on), Falling snow (the mod's overlay) (on), Lying snow (on the ground) (on), Falling snow (the game
  engine's) (off; after a restart).
- **Christmas editors:** Lights helper: allow editing (off), bulb spacing and sag, and Props builder: allow editing
  (off).

Each event is a built-in mod (**Christmas**) with its own switch on the Mods tab as well; the event's switch leaves that as
you set it. To try an event out of its dates, the Debug tab's
Developer page has **Seasonal events: pretend the date is**.

### Discord status

**Discord status** shows "Playing Longshot" with where your character is, their age, hearts, tokens and pieces of
heart, and the time played, while the Discord app runs on this PC. It is a built-in mod: its switch is its row on the
Mods tab (on unless you turn it off), and its settings are on the Gameplay tab's **Discord status** page:

- **Status text:** the status's two lines, a template (below).
- **Picture:** the large picture, by the name of an art asset in the Discord application (1 to 32 letters, digits, `_`
  and `-`), taken as written: not a link, not a template. Default: `longshot`.
- **Picture's text:** shown on hover, a template as the status text's, on one line: what follows `{break}` is left out.
- **Discord application id:** the application the status is shown as, its bold name and its art. Default: Longshot's.
- **Let mods set my Discord status** (off): other mods you allowed to may put their own lines in your status.

The template's fields: `{location}`, `{age}`, `{map}` (the game's own name for it), `{hearts}`, `{max_hearts}`,
`{rupees}`, `{skulltulas}`, `{heart_pieces}`, `{version}` (v4.0.0), `{build}` (nothing on a release), `{commit}` and
`{release}` (all of it, as the menu shows it). `{break}` starts the second line. `{location|...}` shows what is inside
only when there is a location, `{!location|...}` only when there is none (any field works, and they nest); an empty
field takes its brackets and spaces with it. Write a brace as `{{`. An empty status text shows only the picture and the
time.

## Controls

Use a controller, or the keyboard and mouse. On the keyboard, <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> move
(hold <kbd>Caps Lock</kbd> to walk), the arrow keys (or <kbd>I</kbd> <kbd>J</kbd> <kbd>K</kbd> <kbd>L</kbd>) turn the
camera, and <kbd>E</kbd> is A (it selects **New Game** on the title screen).

The menu's **Controls** tab is in three sections. **General** applies to every way of playing: the **Bindings**
page, Camera speed, camera centering and Sprint. **Controller** changes a controller only, such as its sticks,
vibration and Motion. **Keyboard + Mouse** changes those alone, such as Mouse camera and Walk speed, which is how far
the movement keys tilt the stick while you walk.

**Plus (the game's pause) is <kbd>Tab</kbd>**, and the pad's Start is Plus.

**Toggle HUD** starts unbound. Assign a key or controller input on the **Bindings** page to hide or show the gameplay HUD during the current session. The dungeon's small-key count follows the minimap's
placement and visibility. The full map stays available with its own small-key count and the Boss Key icon when owned. While assigned, the shortcut takes priority
over any gameplay action on the same key or button.

**Save, restart or quit** from the power button at the banner's right end, beside the version: click it, or press
<kbd>E</kbd> past the last tab (Right on the tab bar's last tab), then <kbd>Enter</kbd>; choose Save, Restart or Quit.
**Save** requests an autosave. You can leave the game's pause menu or its Save submenu open. The game can disable saving during play. Power menu saves are unavailable on the title screen, during loading and during events such as conversations and cutscenes.

**Restart** and **Quit** let you cancel, save first, or continue without saving. If you choose to save first, Longshot waits for the autosave and any per-save mod data. Cancelling stops the restart or quit. A save already in progress can still finish.

If saving takes longer than expected, the game may still finish the save. Check the save list before trying again. A late save won't restart or quit the game. If you saved while climbing, swimming or falling, the game may return Link to an earlier safe position when you load the save.

**Change a binding** on the Controls tab's **Bindings** page. Every binding is there, a row each: the game's controls
(Game), the menu's shortcuts (Shortcuts), each running mod's keybinds (Mods), and last the keys that always work
(Always). A row has a key field and a controller field; Left and Right move between them. Press <kbd>Enter</kbd> or
Confirm on a field (or click it), then the key, or the controller's button: a game control takes one button, a
shortcut or a mod's keybind a button or several held together (a chord, such as Minus + R3), saved once you let go of
them all. <kbd>Esc</kbd>, a click elsewhere, or five seconds with nothing pressed cancels, so any button, B too, can be
bound. <kbd>Delete</kbd> clears the field.

**…** at the end of a row opens its details, with a controller as well as the keys: a game control's second key and
second button, its **Toggle** where it has one, **Clear** and **Reset** (its defaults back, keys and buttons). A
mod's keybind is the same setting as on the mod's own page in the Mods tab: a change on one is a change on the other.
**Reset to defaults** at the bottom of the page puts the game's controls and the shortcuts back, after asking first;
mods' keybinds stay as they are.

If a new binding is already in use, the menu names the other and asks: Rebind swaps them, the other control taking what
this field had (nothing, where it was empty). The game's prompts show a control's first button or key, and its second
where the first is empty or a button with no icon (Guide, except with the Switch prompts, or a stick's press with the
Steam Deck's). With no icon for either, Guide and a stick's press keep the game's own icon in the texts; elsewhere, and
for a control on no button, the control's default button shows, for A, B, X and Y in the layout the others of the four
are on. With neither X nor Y on a button with an icon, A at the bottom and B on the right count as Xbox / PC, though
Swap Face has them there too. When none of the four has an icon, it is the layout Auto gives a controller with the
prompts shown. The back paddles show as R4, L4, R5 and L5 (the supported console's Pro Controller's GR and GL as R4 and L4).
A row whose key or chord another binding uses says so in its help. A control's **Toggle** makes a Switch button
stay held from one press to the next (off by default), and Sprint run from a press until you stop or the next press
instead of while held (on by default), when the Controls tab's Sprint setting is On. The five note rows (the
instrument's notes) are unset until you bind them to inputs of your own. A bound note row plays its note instead of
the button, in the song lessons too: its key in place of the button's keys, its pad input in place of the button's
controller input, so a row bound on one leaves the button playing on the other. The note rows also take a direction of
the right stick (RS up, down, left, right; no other control does), to play the notes as the N64's C buttons did, for
example the low D on A and F, A, B and the high D on RS down, right, left and up. While the instrument is out, a note on
the stick takes the whole right stick from the camera. The notes on the staff and the line under it show each note's
input: its key with the keyboard's prompts, its pad input with a controller's, a disc with an arrow for a stick
direction. Each note row's name also shows, in its brackets, the N64 button that played its note (Ocarina note (L / A):
A for the low D, the C buttons' arrows for the others). With **N64 ocarina button prompts** on (Controls), a
controller's prompts show the notes that way on the staff and the line under it, whatever plays them; the notes still
play on their rows' inputs or their buttons, and the keyboard's prompts still show keys. A profile that had the old Ocarina controls setting on N64 /
GameCube gets N64 ocarina button prompts on, once; its bindings stay as they are, so bind the note rows to the stick
yourself to play the notes there.

**In play controls:** the six **In play** rows on the Bindings page give a button another job while Link is in play. In
menus, conversations, cutscenes and while the ocarina is out, the button does what it is bound to in the rows above. The
rows are empty until you bind them, and **In play layout** (Controls) set to Action game or Adventure fills their
controller buttons for you. They go by the button's place on the controller, so they stay put when you change the Layout
preset. The jump row overrides the game's Swap Jump Controls, which still applies to buttons not on these rows. Two rows
can share a button: with jump and talk both on the bottom one, it talks, opens or checks where the game shows that
prompt and jumps elsewhere. Once a conversation is open, the button that confirms in menus continues it. Pick up works
the same way beside a pot, a rock or grass, and the same button sets down what Link carries. The talk button does the
game's other prompts too, such as Dive or Ride. The roll button then rolls beside them, and beside people too. If you
leave Pick up or Talk empty, the roll button does that job as well, as the game's own button does. The rows take keys as
well, but no mouse buttons. The prompts show the input you chose. One on a shoulder button or a key is shown on its own, without
the face buttons around it. Set In play layout to Game's to clear them.

**Mouse in the game's menus (Windows):** the title screen, the pause menu, the map and the save dialogs free the mouse.
Point at an entry and left-click to choose it (A), right-click to go back (B); a click on a button prompt at the bottom
right (Select, Back, Default Settings ...) presses its button; the wheel turns the pause menu's pages,
and the map screen's on Key Items or over its tabs, scrolls lists and zooms the map, and dragging pans the map.

**Item carousel:** while <kbd>Q</kbd> or <kbd>R</kbd> (L or R) is held, moving the mouse left or right turns the row of
items one item at a time (Controls' **Mouse turns items**, on by default; off, moving the mouse leaves the choice where
it is). The mouse must be captured (click in the window) and **Mouse camera** on Native or As the stick. On Windows the
wheel turns the row too, a notch at a time, whatever that setting says.

**Rumble:** a Switch Pro Controller plays the game's HD rumble as the console does (on Linux it needs Steam's
udev rules, the `steam-devices` package on most distributions). A third-party pad in Switch mode that turns it into
weak rumble or none gets the plain motor rumble with the line `HOS_HD_RUMBLE=0` in
[`longshot_env.txt`](advanced.md#switches-longshot_envtxt).

**Linux:** the DualSense's, Steam Controller's and Switch Pro's fine haptics need access to the controller itself, which
your distribution's `steam-devices` package gives (install it, then reconnect the controller). Without it the Controls
page says what plays instead.

**DualSense haptics:** a DualSense on a USB cable plays the game's own fine vibration on its voice coils, through
RenHDrum, which is built into the game. With **DualSense HD
Haptics** on (the default) its speaker taps and its triggers kick back too; turn it off for the voice coils alone.
With **DualSense game-aware triggers** (also on) R2 follows the item on ZR.

**The supported console's Pro Controller over USB or Bluetooth (Windows):** the game reads it itself, with its motion
sensor and rumble. Choose its own Layout preset for its buttons and icons; its Home button opens this menu (**Controller
menu button**). On the **Controller** page, choose **GL** or **GR** for a control with a gamepad input slot.
Close Steam and any bridge program first: only one program can have the controller. Over Bluetooth
(a PC with Bluetooth LE), hold its **SYNC** button, the small one beside the USB port, with the game running until its
lights move: the game pairs it with this PC, and from then on any button wakes it. Don't pair it in Windows' Bluetooth
settings, which can't use it. A controller paired with a console stays the console's until you hold SYNC.

**GameCube controllers through the official adapter (Windows):** the official Wii U / Switch adapter (WUP-028) works once
Windows uses the WinUSB driver for it, the same one Dolphin asks for: in [Zadig](https://zadig.akeo.ie/), choose
**Options → List All Devices**, pick **WUP-028**, choose **WinUSB** and press **Replace Driver**. Each controller in its
four ports is a pad of its own; A, B, X and Y are the game's A, B, X and Y, Start is Plus, Z is R, and the L and R
triggers are ZL and ZR. The controller has no L or Minus button: bind those to another input in
**Controls → Bindings**. A wired controller rumbles when the adapter's second (grey) plug is in too. Close
Dolphin or any program that reads the adapter first: only one program can have it.

**NFC tags:** where the game asks for a figure's tag, the menu's **NFC** tab gives it one. The tags are dumps of tags you
own (`.bin`, or a Flipper Zero's `.nfc`) in `%LOCALAPPDATA%\Longshot\nfc` on Windows or `~/.local/share/longshot/nfc` on
Linux; the Longshot Launcher's NFC page adds and removes them. Choose one in **NFC tag** and press **Tap tag**. A real
tag held on that Pro Controller over USB is read too, and **Scan tag on controller** saves one. No tag is ever
written. **Tap tag** holds the tag **NFC tag** shows, also when you have just changed it.

<details>
<summary>Writing the controls in your settings file yourself</summary>

With the game closed, your profile's `settings/settings.toml` keeps the controls you changed under `[lines]`:

```toml
[lines]
pad_a = "0"
key_a = "69,13"
```

`pad_<button>` is a gamepad input by position: 0 bottom face button, 1 right, 2 left, 3 top, 4 Select or Back, 5 Home,
6 Start, 7 and 8 the stick presses, 9 and 10 the shoulder buttons, 11 to 14 the D-pad (up, down, left, right), 15 and
16 the triggers, -1 none. `key_<button>` is one or two
[Windows key codes](https://learn.microsoft.com/windows/win32/inputdev/virtual-key-codes) in decimal (69 is
<kbd>E</kbd>, 13 <kbd>Enter</kbd>), 0 none; the mouse's buttons are 1 (left), 2 (right), 4 (middle), 5 and 6 (side
buttons). The buttons are `a` `b` `x` `y` `l` `r` `zl` `zr` `plus` `minus` `ls` `rs` `left` `up` `right` `down`; for
keys only, the left stick's and the camera's directions and walking: `move_up` `move_down` `move_left` `move_right`
`cam_up` `cam_down` `cam_left` `cam_right` `walk`; and the five notes, which also take a `pad_` line:
`note_l` `note_r` `note_a` `note_y` `note_x`; the six In play controls, which take both lines too (none by default):
`act_jump` `act_roll` `act_sword` `act_put_away` `act_talk` `act_pick_up`; and `sprint`, which takes both lines (none by default; the Sprint row
gives it Shift and the left stick's press). A button the file leaves out keeps its default. A `toggle_<button>` line set to 1 turns
that button's Toggle on (not for `plus`, `minus`, the stick directions, `walk`, the notes or the In play controls; `toggle_sprint` set to 0
holds Sprint instead, on by default).

</details>

## Change one thing at a time

When something looks or runs wrong, change a single setting and compare the same place in the game. To report a
performance problem, follow [Report slow performance](performance-report.md).

### Insert menu buttons

Under **Controls**, set **Menu confirm button** and **Menu back button** independently. Follow bindings uses the game's A and B bindings. An explicit position takes priority over Follow bindings. If both choices select the same position, Confirm keeps it and Back uses a spare button. The saved choices remain unchanged. When both custom buttons are pressed together, Back wins. Reset to defaults on Controls → Bindings also returns both choices to Follow bindings after confirmation.
