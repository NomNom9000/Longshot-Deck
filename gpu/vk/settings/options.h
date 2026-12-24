// The settings as the renderer holds them (Options), and what the rest of the renderer asks of its settings, statistics,
// start-up screen, dynamic resolution and Auto (this PC) files (settings/*.cpp, vk_stats.cpp, vk_startup.cpp, vk_drs.cpp,
// vk_auto.cpp).
#pragma once
#include <atomic>
#include "auto_settings.h"

#include "vk_internal.h"
#include "settings/settings.h"   // (settings_now, settings_start: the game's settings, read where they are used)


namespace mkwvk {

/// The values the renderer holds itself, apart from the game's snapshot: each is a setting's value as the renderer runs it
/// while it differs from the game's (an Output resolution preview in trial, a module's lock, the environment, the
/// window's own fullscreen, a device or card found by its id), or the renderer's own state (the preset's memory tier,
/// the controls' Toggle column). Every other setting is read from the snapshot where it is used: settings_now().<field>,
/// settings_start().<field> for one that takes a restart or is read once for the run. The appliers (ON_SETTINGS) set
/// these from the snapshot
struct Options {
    int framegen = 0;     // made frames: 0 off, 1 Auto (to the display's refresh), or 2 to 8 times the game's frames
    int framegen_by = 0;  // (longshot) who makes them at 2x and up: 0 DLSS FG (NVIDIA DLSS Frame Generation), 1 Built-in FG
                          // (the renderer's own, vk_framegen.cpp; vk_dlss.cpp dlss_fg_wanted), 2 FSR 3.1 FG (AMD FSR 3.1's
                          // frame interpolation, vk_fsr3fi.cpp asked), 3 FSR 4 FG (AMD FSR 4 ML frame generation,
                          // vk_fsr4_fg.cpp, fixed 2x). At 0, FSR 3.1 makes what DLSS-G does not (Frame generation's
                          // Auto); where DLSS-G cannot run, 0 is FSR 3.1 FG and the row has it and Built-in FG.
                          // An options file's 0 from before was Auto, DLSS FG where it runs: the same default
    int vsync = 0;        // (longshot) V-Sync, the swapchain's present mode (vk_main.cpp create_swapchain, made again at once): 0 Auto
                          // (mailbox where the driver has it), 1 On (FIFO), 2 Off (immediate)
    int hdr = 0;          // (longshot) HDR10 out (vk_framegen.cpp framegen_hdr): 0 off, 1 the SDR picture expanded, 2 the game's own (native) HDR; when the display has it (the swapchain made again at once)
    int resolution = 0;   // the 3D's (Render resolution): 0 Auto (the game's dynamic resolution), else a share of the output,
                          // 1..6 = 100%, 75%, 67%, 50%, 58%, 33% (upscaler_rows.h; the hook sites dynres.*, render.fixedScale*)
    int drs_min_scale = 2; // (longshot) Dynamic resolution minimum floor: 0 33%, 1 42%, 2 50% (default), 3 58%, 4 67%, 5 75% (drs.h)
    int drs_target_fps = 0;    // (longshot) Dynamic resolution target in FPS: 0 Auto (cap / V-Sync), else drs.h target_fps_for_option
    int upscale = 0;      // to the window (Window scaling filter, saved as upscaling): 0 off (the plain copy), 1 Catmull-Rom, 2 Lanczos
    int reflex = 0;       // NVIDIA Reflex: 0 off, 1 on, 2 on + boost (vk_reflex.cpp; NVIDIA GPUs with VK_NV_low_latency2)
    int dlss = 0;         // the Upscaler (its name from before FSR: options files and the tests' stand-ins keep it): 0 the game's
                          // own network, 1 NVIDIA DLSS, 2 NVIDIA DLAA (a build with NVIDIA's SDK only), 3 AMD FSR 3.1 (vk_fsr3.cpp),
                          // 4 AMD FSR 4, 5 its native AA (a build with FSR 4 only). upscaler_rows.h; vk_temporal.cpp. Saved as dlss
    int dlss_model = 0;   // DLSS's network, by its preset: 0 K (transformer, or CNN E by heap and mode), 1 M, 2 L
                          // (second-generation transformer), 3 NVIDIA's default (upscaler_rows.h model_preset; vk_dlss.cpp).
                          // RX_VK_DLSS_PRESET over it
    int fsr4_model = 0;   // (longshot) AMD FSR 4's network: 0 Auto (AMD's own pick for this GPU), 1 Lite (the faster INT8
                          // network; upscaler_rows.h FSR4_MODEL_LITE; vk_fsr4.cpp). A run's LONGSHOT_SET over it
    int skip_upscaler_wait = 1;   // (longshot) Skip Upscaler Wait: 1 the frame limiter waits for the frame before up to its
                                  // upscale (vk_replay.cpp skip_tail_on). Saved as skip_upscaler_wait
    int dlss_pre_bloom = 0;   // (longshot) DLAA before the bloom: 0 off (DLAA after the game's bloom and tone map), 1 on
                              // (vk_temporal.cpp pre_bloom_wanted; DLAA only). Saved as dlss_pre_bloom
    int anisotropy = 4;   // (longshot) Anisotropic filtering: 0 the game's own (1x or 2x), 1 2x, 2 4x, 3 8x, 4 16x (the
                          // device's limit at most; gpu/vk/vk_draw.cpp aniso_override)
    int fullscreen = 0;   // borderless, at the monitor's size: F11 is the same setting
    int gpu_device = 0;   // graphics card index: 0 Auto, 1..N device 0..N-1 (gpu/vk/vk_main.cpp; RX_VK_DEVICE)
    int prompts = 0;      // the button icons: 0 Auto (the controller), 1 Switch, 2 Xbox, 3 PS4, 4 PS5, 5 Steam Deck (host/prompts.c)
    int preset = 0;       // quality preset: 0 Custom, 1 Minimum (4GB), 2 Low (6GB), 3 Balanced (8GB), 4 High (12GB), 5 Ultra (16GB+),
                          // 6 Auto (this PC), kAutoPreset (its tier: budget)
    int budget = 0;       // the preset the settings came from, kept when another row turns the preset to Custom: Minimum's (1)
                          // trims the textures' mips on a small card (vk_texture.cpp low_vram_texture_mips). Saved as memory_budget;
                          // 0: none, and Custom goes by Auto (this PC)'s tier (memory_tier_now). No preset or row sets the
                          // VRAM budgets: one rule by the card (texture_budget.h, mirror_budget.h)
    int mic = 1;          // (longshot) the ocarina's microphone: 0 Off, 1 the system's default, 2.. a device as host->mic_name lists it (host/nn_audio_in.c)
    int reshade = 0;      // (longshot) the ReShade preset: 0 Off, 1 User (its file in reshade/selected.txt), 2.. those installed now (reshade/fx_packs.h)
};
extern Options opts;
// ---- the game side (game/game.h, reached through MkwVkHost's version 49 table: gpu/vk/settings/) ----
// (the game's settings, every system mod's, kept by the game side: the menu draws them in place by key and sets them as the
// player does, made at the game's next frame)
bool game_setting_value(const char* key, int* out);   // (its value now as an int; false: no such setting, or no game side)
void game_setting_store(const char* key, int value);
// (the options file's game lines: each line read handed over; the game's keys and their text written back from it)
constexpr int kAutoPreset = 6;   // (the Quality preset Auto (this PC): auto_for_gpu, auto_settings.h)

void settings_init();             // (the options from the file, once)
void auto_for_gpu(const VkPhysicalDeviceProperties& props, ::auto_settings::Hardware hw);   // (the card chosen: Auto's profile)
void auto_tune_measure(double gpu_ms, double draws, double fps);   // (the replay's 120-present windows: Auto (this PC) measured in play)
bool drs_allowed();   // (RX_VK_DRS=0 or HOS_RES_SCALE set: false, lets vk_replay skip the 1 s DRS window)
void drs_tick(double gpu_ms, double draws, double native_fps);   // (~1 s native-present windows: host DRS for Render resolution = Auto)
void drs_reset();   // (reset host DRS controller and republish atomic snapshot when upscaler/resolution/preset changes)
/// (longshot) The V-Sync row as this run applies it: Auto is Off while a headset runs. 0 Auto, 1 On, 2 Off
int vsync_row();
/// The Fullscreen mode row as the swapchain is made for it (vk_main.cpp): 0 Auto, 1 Borderless, and with Exclusive 4, or 5
/// while the window is fullscreen and in front (the state read from Windows itself). 0 elsewhere than Windows
int fullscreen_mode_key();
/// The colour correction the Insert menu's palette takes now: the Colour vision system mod's mode (its `colour_vision`
/// setting; 0 Off, 1 Protan, 2 Deutan, 3 Tritan; 0 with the mod off). Its output effect corrects the picture. Any thread
int colour_vision_mode();
/// The live AMD Anti-Lag 2 row, shared atomically between menu edits and presentation threads.
void antilag_row_changed(int on);
int antilag_row();
/// (longshot) The Threaded rendering row as this run resolved it, once, at the start (threaded_rendering.h's rule: On, or what
/// Auto picks for this PC), in its two halves: render_thread_wanted, the render thread (On; Auto from 4 cores when buffer pools
/// are mirrored), and recorder_thread_wanted, the recorder thread (On; Auto at any core count where the run is safe, alone
/// with serial replay below 4 cores or when only buffer-pool mirrors are absent). What the row says,
/// not the environment's switches: RX_VK_ASYNC and RX_VK_RECORDER, when set, are read over it by their own readers
/// (vk_replay.cpp render_thread_mode, vk_recorder.h mode_from_env). A change of the row applies at the next start. Any thread
bool render_thread_wanted();
bool recorder_thread_wanted();
void set_gpu_count(int count);
/// (longshot) The row with this value takes a restart from now on, its start value (framegen_restart_value) what the game
/// runs with: Frame generation's where the replay's queue's global priority follows it (vk_main.cpp create_device, once the
/// device is made). The settings host keeps the rows' restarts (#2434): the renderer's status says while a change waits for
/// this one (LS_FG_WAITS_RESTART). True for Frame generation's value; false for any other (nothing follows it)
bool row_takes_restart(const int* value);
std::string driver_text();   // (vk_main.cpp: the driver as it names itself, for the log and Save my pipeline list)
std::string device_name_text();   // (vk_main.cpp: the GPU the game runs on, as its driver names it)
bool output_preview_request(uint32_t width, uint32_t height);
int output_preview_seconds();
bool output_preview_answer(bool keep);
void renderer_tick();             // (each frame shown: UI's input and the renderer's own work of a present)
/// (longshot) The scene buffer is RGBA16F now, not the game's R11G11B10F: a mod asked for it with Native HDR (the host's
/// hos_scene_rgba16f, the hook site render.sceneFormat; MkwVkHost.scene_rgba16f, version 73). The upscalers take it then
bool scene_rgba16f();
int framegen_target_row();   // (the Visual FPS target: the game's frame_generation_target, 0 to 4)
/// (longshot) The game's frame rate cap in effect, frames a second (the Game frame rate cap setting, HOS_FPS_MAX over it): 30 to
/// 240, 0 Uncapped. Frame generation's Auto by DLSS FG reads it (vk_framegen.cpp), and the performance summary. Any thread
int frame_rate_cap_now();
bool render_resolution_auto();   // (the selected Auto row, before host DRS; any thread)
bool drs_active_now();           // (host DRS active now; any thread)
int resolution_scale();       // (the fixed path's scale in 1/10000: the Resolution row's, as a twelfth of the output)
bool effective_resolution_auto();   // (runtime resolution Auto after host DRS)
int effective_resolution_id();   // (runtime resolution row value after host DRS and the upscaler's snapping, upscaler_rows.h kPercent)
int effective_resolution_scale();   // (runtime scale in 1/10000 after host DRS, RX_VK_DRS=0 restores resolution_scale())
/// (vk_drs.cpp) The largest render size the upscaler is given now at an output of ow x oh (full: DLAA and the other native
/// AA modes): a fixed Render resolution step's size (HOS_RES_SCALE over it, as the host's fixed path takes it), the top of the
/// host's dynamic resolution under Auto, the full size at full scale; 0x0 for the game's own dynamic size (Auto with
/// RX_VK_DRS=0), which names no largest size ahead
void upscale_input_largest(uint32_t ow, uint32_t oh, bool full, uint32_t& w, uint32_t& h);
/// (from the host: HOS_OPT_RESHADE_SPLIT and _BACKGROUND_PAUSED)
void renderer_option_set(int id, int value);
/// (version 71, #2434) The game's settings as it holds them: each row set as the snapshot says (one that takes a restart from
/// at_start's), without a save. 1 taken; 0 a snapshot of another layout. Any thread
int apply_settings_snapshot(const LsSettings* now, const LsSettings* at_start);
/// (version 71) What this PC can run (game/settings_caps.h): 1 filled, 0 the card not chosen yet. Any thread
int fill_capabilities(LsCapabilities* out);
/// (version 71) What the renderer does now: 1 filled. Any thread
int fill_renderer_status(LsRendererStatus* out);
/// (version 74, #2434) The game's action, typed: 1 done, 0 none, -2 refused. Any thread
int take_renderer_action(const LsRendererAction* action);
/// (version 74) A mod's screen effects: their count, out filled up to cap. Any thread
int fill_renderer_effects(const char* mod_id, LsEffectStatus* out, int cap);
/// The memory tier the settings go by (1 Minimum ... 5 Ultra): the preset Custom came from (memory_budget), else the preset's,
/// else, for Custom with none (Custom chosen on the preset row, or an options file from before memory_budget), Auto (this PC)'s
/// tier for this PC; 0 before the card is known
int memory_tier_now();
int upscaler_family_now();   // (the vendor's upscaler that runs now, HOS_UPSCALER_*: LsRendererStatus.upscaler)
void note_shown_frame(bool game_frame, int shown = 1);   // (the frame rates the FPS counter shows)
/// The game's picture's size (the Output resolution, its crop) and the window's, at each present: the Window scaling filter
/// row says when it is not needed
void note_present_sizes(uint32_t picture_w, uint32_t picture_h, uint32_t window_w, uint32_t window_h);
/// Over the window's image `index` (TRANSFER_DST_OPTIMAL before and after), w x h: UI's frame (the start-up
/// screen, the game's settings page, the mods' UI), drawn on the painter (vk_paint.h). Nothing recorded while none shows
void record_overlays(VkCommandBuffer cmd, uint32_t index, uint32_t w, uint32_t h, int colour_vision);
/// (headless shots, RX_VK_SHOT_MENU) What record_overlays draws over the window, the same way, over another image:
/// TRANSFER_DST_OPTIMAL before and after, R8G8B8A8_UNORM with colour-attachment use, view a view of it
void record_overlays_image(VkCommandBuffer cmd, VkImage image, VkImageView view, uint32_t w, uint32_t h, int colour_vision = 0);
bool test_hud_enabled();
bool record_test_capture(VkCommandBuffer cmd, VkImage image, VkImageView view, uint32_t w, uint32_t h);
/// (longshot) The start-up screen while the shaders are prepared (vk_main.cpp, vk_progress.h), drawn by record_overlays under the
/// counter and the menu. Null takes it away.
struct StartupView;
void startup_screen(const StartupView* view);
/// (MkwVkRenderer.startup_view, version 78) The start-up screen as it is now, for the game side, which draws it
int fill_startup_view(LsStartupView* out);
/// (MkwVkRenderer.frame_stats, version 79) The frame statistics a mod reads (longshot/stats); detail what it needs measured
int fill_frame_stats(LsFrameStats* out, int detail);
int fill_pipeline_list(LsPipelineList* out);   // (settings/pipeline_list.cpp)
/// (MkwVkRenderer.frame_samples, version 87) The frames presented after since_ns (the host's clock), oldest first, the last
/// 4 s at most, on the host's clock: their count, out filled up to cap (the newest)
int fill_frame_samples(LsStatsColumn* out, int cap, int64_t since_ns);
/// The start-up screen's fade to black as it ends: 0 none, 1 black (vk_main.cpp prepare_with_screen)
void startup_fade_to(float f);
/// (longshot) The Upscaler row's one-time questions (NGX's start among them) asked on a thread of their own, once a run, as the
/// start-up screen asks them: by the start-up's worker, whether the game or the launcher shows the bar (vk_main.cpp
/// prepare_with_screen), and for a run with no window, whose start-up screen never shows (vk_temporal.cpp temporal_prewarm)
void upscalers_probe_start();

} // namespace mkwvk
