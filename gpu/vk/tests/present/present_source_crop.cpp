// A source crop as present_image's blits, the frame log's capture, frame generation's recording (built-in, FSR 3.1 and DLSS
// FG held) and the HDR pass take it (vk_replay.cpp, vk_framegen.cpp, cut): the same validated extent; a bad crop clears or
// skips, with no signed overflow.
#include "gpu/vk/thread_stack.h"   // (a cut of the renderer uses it)
#include "check.h"
#include "std_all.h"
#include <climits>
#include <condition_variable>
#include <initializer_list>
#include <new>
#include <utility>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>
#include "gpu/vk/vk_present_rect.h"
#include "gpu/vk/mod_gfx.h"
#include "gpu/vk/framegen_auto.h"
#include "gpu/vk/framegen_route.h"
using namespace mkwvk;
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
#include "cut/present_crop_state.inc"
struct { int framegen = 2; } opts;
struct LsSettings { int hdr_paper_white = 200, hdr_peak_brightness = 1000, hdr_contrast = 100; } now_settings;   // (the game's snapshot)
const LsSettings& settings_now() { return now_settings; }
struct { bool push_descriptor = true; std::mutex present_mu; } dev;
constexpr bool vkCmdPushDescriptorSetKHR = true;
constexpr uint32_t HDR_ENCODE_COMP_SPV[] = {0}, HDR_NITS_COMP_SPV[] = {0}, HDR_NITS32_COMP_SPV[] = {0},
                   HDR_PQ_COMP_SPV[] = {0};
// (vk_effects.h's output effects: none here, so framegen_hdr takes its one pass)
struct FxOutputFrame { int stage = 0, present = 0; float paper_white = 80, peak = 80; bool world = true; };
struct FxOutputImage { VkImage image = VK_NULL_HANDLE; VkImageView view = VK_NULL_HANDLE; };
bool fx_output_any(int, int) { return false; }
VkFormat fx_output_nits_format(int) { std::abort(); }
bool fx_output_run(VkCommandBuffer, const FxOutputFrame&, VkImageView, uint32_t, uint32_t, uint32_t, uint32_t, FxOutputImage*) {
    std::abort();
}
int fx_present(bool pq) { return pq ? MKWVK_FX_PRESENT_NATIVE : MKWVK_FX_PRESENT_SDR; }
FxOutputFrame fx_frame(int stage, bool pq) { FxOutputFrame f; f.stage = stage, f.present = fx_present(pq); return f; }
// (gpu/vk/vk_builtin_spv.h's lookup as with RX_VK_SHADER_DIR unset: the compiled-in words themselves)
#define BUILTIN_SPV_ARGS(words) words, sizeof words
bool init_scale() { std::abort(); }
bool make_pipe(Pipe&, const uint32_t*, size_t, std::initializer_list<VkDescriptorType>, int) { std::abort(); }
void logf(const char*) { std::abort(); }
void device_wait_idle_locked() { std::abort(); }
void drop_img(Img&) { std::abort(); }
bool make_img(Img&, uint32_t, uint32_t, VkFormat, VkImageUsageFlags) { std::abort(); }
void to_general(VkCommandBuffer, VkImage) { std::abort(); }
float hdr_uv[4]{};
int blits = 0, clears = 0, initializations = 0, sizes = 0, dispatches = 0, copies = 0;
uint32_t allocated_w = 0, allocated_h = 0;
namespace fsr3fi { bool wanted = false; bool frames_wanted() { return wanted; } }
namespace fsr3_inputs {
struct Frame {};
bool take(Frame&) { return true; }
}
bool fsr4_wanted = false;
bool fsr4_fg_wanted() { return fsr4_wanted; }
bool dlss_fg_forced() { return false; }
bool fsr4_fg_forced() { return false; }
int fsr4_calls = 0;
bool fsr4_fg_run(VkCommandBuffer, const fsr3_inputs::Frame&, int, Img&, uint32_t, uint32_t, VkFormat, int ask, bool blend,
                 bool, uint64_t, bool* took = nullptr) {
    ++fsr4_calls;
    const bool ok = ask == 1 && blend;
    if (took) *took = ok;
    return ok;
}
// (NVIDIA DLSS Frame Generation through NGX, vk_dlss.cpp: not asked for here, so the sets are the renderer's own; its HUD
// (vk_dlss.h DlssFgHud, vk_framegen.cpp hud_for_dlss_fg) none, as no picture is copied here)
bool dlss_fg_wanted() { return false; }
struct DlssFgHud {};
const DlssFgHud* hud_for_dlss_fg(bool, DlssFgHud&) { return nullptr; }
int dlss_fg_frames(VkCommandBuffer, VkImage, VkImageView, VkFormat format, uint32_t, uint32_t, int, const VkImage*,
                   const VkImageView*, bool, uint64_t, const DlssFgHud* hud) {
    CHECK((format == fg.color_format && !hud));
    return 0;
}
uint64_t reflex_frame() { return 0; }   // (vk_reflex.cpp: NVIDIA Reflex not on here)
// (who made each set's frames, for the Insert menu's Frame generation by row: the last one noted)
enum class FgMaker { None, BuiltIn, Dlss, Fsr3, DlssPaused, Fsr4 };
FgMaker last_maker = FgMaker::Dlss;
void note_maker(FgMaker m) { last_maker = m; }
// (vk_dlss.cpp dlss_fg_holds: DLSS FG chosen, and no Upscaler picture for the set, as in the game's own menus)
bool holds = false;
bool dlss_fg_holds() { return holds; }
bool fg_holds() { return holds; }
uint64_t antilag_frame() { return 0; }   // (vk_antilag.cpp: AMD Anti-Lag 2 not on here)
// (vk_framegen.cpp hud_source: FSR 3.1's source with the HUD marked; no picture copied here, the frame as it is)
bool hud_source(VkCommandBuffer, VkImageView, VkFormat, uint32_t, uint32_t, int, int, uint32_t, uint32_t, bool) {
    return false;
}
int fsr_calls = 0, fsr_result = 1;
bool last_native_pq = false;
int fsr3fi_frames(VkCommandBuffer, OutSet&, int, uint32_t w, uint32_t h, uint64_t sequence, bool native_pq, const float* t,
                  const int* slot, int count, const fsr3_inputs::Frame* = nullptr) {
    CHECK((w == allocated_w && h == allocated_h && sequence > 0));
    CHECK((count == 0 || (count == 1 && t[0] == 0.5f && slot[0] == 0)));
    last_native_pq = native_pq; ++fsr_calls; return fsr_result ? count : 0;
}
VkImageBlit last_blit{};
int32_t copy_pc[4]{};
void vkCmdBlitImage(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout,
                    uint32_t count, const VkImageBlit* b, VkFilter filter) {
    CHECK((count == 1 && filter == VK_FILTER_LINEAR)); ++blits; last_blit = *b;
}
void vkCmdClearColorImage(VkCommandBuffer, VkImage, VkImageLayout, const VkClearColorValue* c,
                          uint32_t count, const VkImageSubresourceRange* range) {
    CHECK((count == 1 && range->aspectMask == VK_IMAGE_ASPECT_COLOR_BIT));
    CHECK((c->float32[0] == 0 && c->float32[1] == 0 && c->float32[2] == 0 && c->float32[3] == 1)); ++clears;
}
bool init() { ++initializations; return true; }
bool init_pq_framegen() { return true; }
void drain_framegen_sets() {}   // (vk_framegen.cpp: no sets in flight here)
int multiplier() { return 2; }
int framegen_running() { return opts.framegen; }   // (the menu's frame generation, nothing held: gpu/vk/tests/framegen/framegen_hold.cpp's)
int framegen_now() { return framegen_running(); }   // (no Auto by DLSS FG here: the row as it runs)
bool ensure_size(VkCommandBuffer, uint32_t w, uint32_t h, VkFormat format) {
    ++sizes; allocated_w = w; allocated_h = h; fg.mult = multiplier(); fg.color_format = format; return true;
}
int64_t now_ns() { return 1000000; }
// (compat/longshot_env.h's reading of a switch's value: RX_VK_FG_GAME_CLOCK, read by framegen_record, is unset here)
bool env_value_off(const char* v) { return v && v[0] == '0'; }
int display_refresh_mhz() { return 60000; }
int framegen_target_row() { return 0; }
int64_t gpu_time_ns() { return 0; }
bool auto_guard_enabled() { return true; }
struct AutoGuardState {
    framegen_auto::AutoGuard auto_guard;
    int64_t last_gpu_ns = 0;
    bool was_auto = false;
    std::atomic<uint32_t> pace_bad{0};
    std::atomic<int> log_max_made{-1}, log_cap_made{-1}, log_target_fps{0};
    std::atomic<uint32_t> log_downs{0}, log_ups{0}, log_hitches{0};
} fg_auto;
int auto_slots(int64_t, int64_t, int64_t, int64_t&, float*, int64_t*, int) { return 0; }
void display_main() { std::abort(); } // Never started: isolated recorder sets thread_started.
void full_barrier(VkCommandBuffer) {}
void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>>,
          uint32_t, uint32_t, const void* pc = nullptr, uint32_t bytes = 0) {
    ++dispatches;
    if (&p == &fg.copy || &p == &fg.copy_pq) { CHECK(bytes == sizeof copy_pc); std::memcpy(copy_pc, pc, bytes); }
    if (&p == &hdr.pipe) { CHECK(bytes == 48); std::memcpy(hdr_uv, pc, sizeof hdr_uv); }
}
void vkCmdCopyImage(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout,
                    uint32_t count, const VkImageCopy* c) {
    CHECK((count == 1 && c->extent.width == allocated_w && c->extent.height == allocated_h)); ++copies;
}
#include "cut/present_crop_blits.inc"
#include "cut/present_crop_framegen.inc"
static void reset() {
    fg.~State(); new (&fg) State;
    fg.thread_started = true;
    blits = clears = initializations = sizes = dispatches = copies = 0;
    allocated_w = allocated_h = 0;
    fsr3fi::wanted = false; fsr_calls = 0; fsr_result = 1; holds = false;
    fsr4_wanted = false; fsr4_calls = 0;
    std::memset(copy_pc, 0, sizeof copy_pc);
}
static void check(uint32_t sw, uint32_t sh, const int* crop, uint32_t x, uint32_t y, uint32_t w, uint32_t h) {
    CAPTURE(sw);
    CAPTURE(sh);
    reset();
    blit_crop_to_rect(nullptr, 1, sw, sh, crop, 2, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, {3, 5, 1920, 1080});
    const bool valid = w && h;
    CHECK((blits == int(valid) && clears == int(!valid)));
    if (valid) {
        CHECK((last_blit.srcOffsets[0].x == int(x) && last_blit.srcOffsets[0].y == int(y)));
        CHECK((last_blit.srcOffsets[1].x == int(x + w) && last_blit.srcOffsets[1].y == int(y + h)));
        CHECK((last_blit.dstOffsets[0].x == 3 && last_blit.dstOffsets[1].x == 1923));
    }
    blits = clears = 0;
    blit_crop(nullptr, 1, sw, sh, crop, 2, VK_IMAGE_LAYOUT_GENERAL, 320, 180);
    CHECK((blits == int(valid) && clears == int(!valid)));
    if (valid) CHECK((last_blit.dstOffsets[0].x == 0 && last_blit.dstOffsets[1].x == 320));
    const bool recorded = framegen_record(nullptr, 1, sw, sh, crop, false, 0, 0);
    CHECK((recorded == valid && initializations == int(valid) && sizes == int(valid)));
    if (valid) {
        CHECK((allocated_w == w && allocated_h == h && dispatches == 2 && copies == 0 && fg.recorded->game_ring >= 0));
        CHECK(last_maker == FgMaker::None);   // (nothing to blend from yet: none made)
        CHECK((copy_pc[0] == int(x) && copy_pc[1] == int(y) && copy_pc[2] == int(w) && copy_pc[3] == int(h)));
        fsr3fi::wanted = true;
        CHECK((framegen_record(nullptr, 1, sw, sh, crop, false, 0, 0) && fsr_calls == 1 && fg.recorded->made == 1));
        CHECK((dispatches == 4 && copies == 0 && fg.recorded->game_ring >= 0 && last_maker == FgMaker::Fsr3 && !last_native_pq));
        fsr_result = 0;
        CHECK((framegen_record(nullptr, 1, sw, sh, crop, true, 0, 0) && fsr_calls == 2 && fg.recorded->made == 1));
        CHECK((last_maker == FgMaker::BuiltIn && last_native_pq));   // (FSR 3.1 made none: the renderer's own did)
        CHECK((dispatches == 9 && copies == 0 && fg.recorded->game_ring >= 0));
        holds = true;
        for (auto& set : fg.sets) { set.busy = false; set.game_ring = -1; }   // (three sets, no display thread to show them: free for a fourth)
        CHECK((framegen_record(nullptr, 1, sw, sh, crop, false, 0, 0) && fsr_calls == 2 && fg.recorded->made == 0));
        CHECK((last_maker == FgMaker::DlssPaused && dispatches == 11 && copies == 0 && fg.recorded->game_ring >= 0));   // (its copy and luma passes only)
        holds = false;
        fsr4_wanted = true;
        fg.have_prev = true;
        for (auto& set : fg.sets) { set.busy = false; set.game_ring = -1; }
        CHECK((framegen_record(nullptr, 1, sw, sh, crop, false, 0, 0) && fsr4_calls == 1 && fsr_calls == 2 && fg.recorded->made == 1));
        CHECK((last_maker == FgMaker::Fsr4 && fg.recorded->game_ring >= 0));
        fsr4_wanted = false;
        CHECK((copy_pc[0] == int(x) && copy_pc[1] == int(y) && copy_pc[2] == int(w) && copy_pc[3] == int(h)));
    } else {
        CHECK((dispatches == 0 && copies == 0 && !fg.recorded));
        fsr3fi::wanted = true; fg.have_prev = true;
        CHECK((!framegen_record(nullptr, 1, sw, sh, crop, false, 0, 0) && fsr_calls == 0));
        CHECK((dispatches == 0 && copies == 0 && !fg.recorded));
    }
    hdr.init = true; hdr.failed = false; hdr.w = 1920; hdr.h = 1080; hdr.out.image = 77;
    const int before = dispatches;
    CHECK(framegen_hdr(nullptr, 1, sw, sh, crop, 1920, 1080, false) == (valid ? 77 : VK_NULL_HANDLE));
    CHECK(dispatches == before + int(valid));
    if (valid) {
        CHECK((hdr_uv[0] == x / float(sw) && hdr_uv[1] == y / float(sh)));
        CHECK((hdr_uv[2] == (x + w) / float(sw) && hdr_uv[3] == (y + h) / float(sh)));
    }
}
TEST_CASE("every consumer takes the same validated source crop") {
    check(3440, 1440, nullptr, 0, 0, 3440, 1440);
    const int ordinary[] = {160, 90, 2240, 1260}; check(2560, 1440, ordinary, 160, 90, 2240, 1260);
    const int clipped[] = {2500, 1400, 100, 100}; check(2560, 1440, clipped, 2500, 1400, 60, 40);
    const int overflow[] = {1, 1, INT_MAX, INT_MAX}; check(640, 480, overflow, 1, 1, 639, 479);
    const int bad[][4] = {{-1, 0, 40, 40}, {0, -1, 40, 40}, {INT_MIN, 0, INT_MAX, 40},
                         {640, 0, 1, 1}, {0, 480, 1, 1}, {INT_MAX, INT_MAX, 1, 1}};
    for (const auto& c : bad) check(640, 480, c, 0, 0, 0, 0);
    const int disabled[][4] = {{INT_MIN, INT_MIN, 0, 10}, {-1, -1, 10, -1}, {20, 30, -1, -1}};
    for (const auto& c : disabled) check(640, 480, c, 0, 0, 640, 480);
    check(0, 480, nullptr, 0, 0, 0, 0);
    check(640, 0, nullptr, 0, 0, 0, 0);
    check(uint32_t(INT_MAX) + 1, 480, nullptr, 0, 0, 0, 0);
    check(640, uint32_t(INT_MAX) + 1, nullptr, 0, 0, 0, 0);
    uint32_t seed = 42;
    for (int i = 0; i < 4096; ++i) {
        seed = seed * 1664525u + 1013904223u; const int x = int(seed % 640);
        seed = seed * 1664525u + 1013904223u; const int y = int(seed % 480);
        const int c[] = {x, y, INT_MAX, INT_MAX};
        check(640, 480, c, uint32_t(x), uint32_t(y), uint32_t(640-x), uint32_t(480-y));
    }
    reset(); blit_crop_to_rect(nullptr, 1, 640, 480, nullptr, 2, VK_IMAGE_LAYOUT_GENERAL, {0, 0, 0, 100});
    CHECK((blits == 0 && clears == 0));
}
