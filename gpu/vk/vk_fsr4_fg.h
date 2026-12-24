// (longshot) AMD FSR 4 Frame Generation (ML Frame Interpolation 4.0.2, vk_fsr4_fg.cpp), through the AMD FSR API.
// Only the API's MIT headers are built in (third_party/fidelityfx/framegeneration), and only in a build with LONGSHOT_FSR.
// AMD's signed amd_fidelityfx_loader_vk.dll and amd_fidelityfx_framegeneration_vk.dll are loaded from the user's PC at run
// time; none ship with Longshot. Standalone (no proxy swapchain): runs on the replay command buffer with
// FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY, taking depth, motion and camera basis from vk_fsr3_inputs.
#pragma once

#include "vk_internal.h"
#include <cstdint>

namespace mkwvk {

namespace fsr3_inputs {
struct Frame;
}

/// Why AMD FSR 4 Frame Generation did not run (whole run, or the last set)
enum Fsr4FgSkip {
    FSR4_FG_SKIP_NONE = 0,
    FSR4_FG_SKIP_NOT_BUILT,   // built without LONGSHOT_FSR (--upscaler fsr4)
    FSR4_FG_SKIP_OFF,         // RX_VK_FSR4_FG=0
    FSR4_FG_SKIP_NO_LIBRARY,  // amd_fidelityfx_loader_vk.dll / amd_fidelityfx_framegeneration_vk.dll missing or unloadable
    FSR4_FG_SKIP_NO_MODEL,    // AMD's library lists no FSR 4.x frame generation provider for this GPU / OS
    FSR4_FG_SKIP_INPUTS,      // no scene depth, motion or world-space camera basis for this present
    FSR4_FG_SKIP_REFUSED,     // AMD's library refused context creation or repeated dispatches
    FSR4_FG_SKIP_TOO_MANY,    // asked for more than 1 generated frame (FSR 4.0.2 generates 1 frame -> 2x)
};

/// Whether this build has AMD FSR API headers compiled in (LONGSHOT_FSR)
bool fsr4_fg_built();
/// Whether this run wants AMD FSR 4 Frame Generation (Frame generation on, and FSR 4 FG chosen or RX_VK_FSR4_FG=1)
bool fsr4_fg_wanted();
/// Whether RX_VK_FSR4_FG=1 forces FSR 4 FG over the Frame generation by row (and FSR 4 FG can run here)
bool fsr4_fg_forced();
/// Whole-run reason why AMD FSR 4 Frame Generation cannot run; FSR4_FG_SKIP_NONE when it can (or is not yet probed)
int fsr4_fg_unavailable();
/// Why the last set was not made by AMD FSR 4 Frame Generation (FSR4_FG_SKIP_NONE when it made it)
int fsr4_fg_skip();
/// Most generated frames per game frame while FSR 4 FG is selected and available (1 -> 2x cap); 0 otherwise
int fsr4_fg_most();
/// Probes AMD's loader once for an FSR 4.x frame generation provider on this device (called from background startup & menu open)
void fsr4_fg_probe();
/// Dispatches FSR 4 Frame Generation (Configure -> PrepareV2 -> FrameGeneration) on `cmd`.
/// `present_color` is the frame to interpolate (GENERAL, `color_format`, w x h); `hudless_color` may be VK_NULL_HANDLE or a
/// distinct HUD-less image (GENERAL, `color_format`, w x h). `out_image` receives the generated frame when `count == 1`
/// (GENERAL, `color_format`, w x h). `color_format` is VK_FORMAT_A2B10G10R10_UNORM_PACK32 in 10-bit Native HDR PQ mode and
/// VK_FORMAT_R8G8B8A8_UNORM otherwise. Returns 1 if a continuous generated frame was recorded, 0 otherwise (on a reset
/// dispatch or `!blend` first frame with `count == 1`, seeds color history and returns 0 so the un-interpolated frame is not shown).
int fsr4_fg_frames(VkCommandBuffer cmd, const fsr3_inputs::Frame& f, VkImage present_color, VkImage hudless_color, uint32_t w,
                   uint32_t h, VkFormat color_format, int count, VkImage out_image, bool blend, bool native_pq,
                   float max_luminance, uint64_t sequence);
/// Releases the FSR 4 Frame Generation context after frame generation turns off or switches away
void fsr4_fg_idle();
/// Replay-thread per-present retirement hook during shutdown (called after command buffer submission)
void fsr4_fg_let_go();
/// Shutdown cleanup (vk_main.cpp close): marks closed and waits for replay-thread retirement and GPU completion
void fsr4_fg_close();

}  // namespace mkwvk
