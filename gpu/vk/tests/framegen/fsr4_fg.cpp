// AMD FSR 4 Frame Generation (vk_fsr4_fg.cpp, vk_framegen.cpp, settings/framegen.cpp), cut from the production sources:
// (a) reset dispatch returns 0 while keeping have_frame = true (so un-interpolated reset frames are never displayed, and
//     the very next continuous frame interpolates with reset = false), plus FFX SDK 4.0.2 header check;
// (b) Auto cadence gating: only a single near-midpoint slot (steady 2:1) calls fsr4_fg_run; off-midpoint, 1x and 3x+ Auto
//     frames skip it (zero wasted PrepareV2) and fall back to FSR 3.1 FI; Fixed 2x skips FSR 3.1 FI when FSR 4 took the
//     frame (reset or continuous) or on !blend;
// (c) production framegen_now() / framegen_most() / ON_SETTINGS(framegen) capping: 4x -> FSR 4 (2x) -> 4x.
#include "check.h"
#include "gpu/vk/framegen_route.h"
#include "gpu/vk/thread_stack.h"
namespace framegen_route = mkwvk::framegen_route;
#include "std_all.h"
#include <algorithm>
#include <atomic>
#include <cfloat>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstring>
#include <initializer_list>
#include <memory>
#include <mutex>
#include <utility>
#include <vector>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>

#ifndef _WIN32
#define __declspec(x)
#endif
#include "api/include/ffx_api.h"
#include "api/include/ffx_api_types.h"
#include "api/include/vk/ffx_api_vk.h"
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunknown-pragmas"
#endif
#include "framegeneration/include/ffx_framegeneration.h"
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic pop
#endif
#ifndef _WIN32
#undef __declspec
#endif

#include "gpu/vk/framegen_auto.h"
#include "gpu/vk/framegen_rows.h"
#include "gpu/vk/vk_present_rect.h"

struct LsSettings {
    int frame_generation = 0, frame_generation_multiplier = 2, frame_generation_by = 0, nvidia_reflex = 0, amd_anti_lag_2 = 0;
};

namespace mkwvk {

namespace rec { enum Boundary { B_DIRECT }; inline void boundary(Boundary) {} }

namespace fgr = framegen_rows;

static void logf(const char*, ...) {}

// ---- (a) fsr4_fg_frames reset/continuity semantics over FFX spy ----
namespace fsr4_test {
enum Fsr4FgSkip {
    FSR4_FG_SKIP_NONE = 0,
    FSR4_FG_SKIP_NOT_BUILT,
    FSR4_FG_SKIP_OFF,
    FSR4_FG_SKIP_NO_LIBRARY,
    FSR4_FG_SKIP_NO_MODEL,
    FSR4_FG_SKIP_INPUTS,
    FSR4_FG_SKIP_REFUSED,
    FSR4_FG_SKIP_TOO_MANY,
};
namespace fsr3_math {
struct Camera { float near_plane = 0.1f, far_plane = 1000.0f, fov_y = 1.0f; };
struct CameraBasis { float position[3]{}, right[3]{1, 0, 0}, up[3]{0, 1, 0}, forward[3]{0, 0, -1}; };
}
namespace fsr3_inputs {
struct Frame {
    VkImage depth_image = (VkImage)(uintptr_t)0x11;
    VkImage motion_image = (VkImage)(uintptr_t)0x22;
    uint32_t width = 1280, height = 720;
    float jitter[2]{}, frame_ms = 16.667f;
    bool reset = false, has_basis = true;
    fsr3_math::Camera camera;
    fsr3_math::CameraBasis basis;
};
}
static void note_other_work() {}

static std::atomic<int> g_why{FSR4_FG_SKIP_NONE};
static std::atomic<int> g_skip{FSR4_FG_SKIP_NONE};
static bool g_fg_asked = true;
static bool fg_asked() { return g_fg_asked; }
static bool load() { return true; }
static int fsr4_fg_unavailable() { return g_why.load(); }
static int skip(int why) { g_skip.store(why); return 0; }

struct Context {
    ffxContext context = (ffxContext)(uintptr_t)0x1234;
    uint32_t width = 0, height = 0;
    bool depth_infinite = false, hdr = false;
    VkFormat format = VK_FORMAT_UNDEFINED;
};
struct DeadContext { uint64_t frame = 0, value = 0; std::shared_ptr<Context> ctx; };

#include "cut/fsr4_fg_state.inc"

static State g_st;
static State& st() { return g_st; }

struct CallRecord {
    std::vector<uint64_t> order;
    bool reset = false;
    bool prep_called = false;
    bool gen_called = false;
    uint64_t frame_id = 0;
};
static CallRecord g_rec;

static ffxReturnCode_t fake_configure(ffxContext*, const ffxApiHeader* h) {
    g_rec.order.push_back(h->type);
    return FFX_API_RETURN_OK;
}
static ffxReturnCode_t fake_dispatch(ffxContext*, const ffxApiHeader* h) {
    g_rec.order.push_back(h->type);
    if (h->type == FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION_PREPARE_V2) {
        auto* p = (const ffxDispatchDescFrameGenerationPrepareV2*)h;
        g_rec.prep_called = true;
        g_rec.reset = p->reset;
        g_rec.frame_id = p->frameID;
    } else if (h->type == FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION) {
        auto* d = (const ffxDispatchDescFrameGeneration*)h;
        g_rec.gen_called = true;
        g_rec.reset = d->reset;
        g_rec.frame_id = d->frameID;
    }
    return FFX_API_RETURN_OK;
}
struct Library {
    ffxReturnCode_t (*configure)(ffxContext*, const ffxApiHeader*) = &fake_configure;
    ffxReturnCode_t (*dispatch)(ffxContext*, const ffxApiHeader*) = &fake_dispatch;
};
static Library g_lib;
static Library& lib() { return g_lib; }
static void free_dead(State&) {}
static void retire_context(State& s) { s.context.reset(); s.have_frame = false; }
static std::shared_ptr<Context> make_context(uint32_t w, uint32_t h, bool di, bool hdr, VkFormat fmt) {
    auto c = std::make_shared<Context>();
    c->width = w, c->height = h, c->depth_infinite = di, c->hdr = hdr, c->format = fmt;
    return c;
}
static FfxApiResource resource_2d(VkImage img, VkFormat, uint32_t, uint32_t, VkImageUsageFlags, uint32_t) {
    FfxApiResource r{};
    r.resource = (void*)img;
    return r;
}
static VkImageMemoryBarrier2 img_barrier(VkImage, VkAccessFlags2, VkAccessFlags2, VkImageLayout, VkImageLayout) {
    return VkImageMemoryBarrier2{};
}
static void emit_barriers(VkCommandBuffer, const VkImageMemoryBarrier2*, uint32_t) {}
struct GprofSpan { GprofSpan(VkCommandBuffer, const char*) {} };

#include "cut/fsr4_fg_frames_fn.inc"
}  // namespace fsr4_test

// ---- (b) & (c) framegen_now / appliers / framegen_record ----
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
struct { int framegen = 0, framegen_by = 1, reflex = 0, hdr = 0; } opts;
struct { bool offscreen = false, push_descriptor = true; } dev;
namespace headset { static bool on() { return false; } }
static int g_dlss_most = 0;
static int g_fsr4_most = 0;
static bool g_dlss_forced = false;
static bool g_fsr4_forced = false;
static bool dlss_fg_forced() { return g_dlss_forced; }
static bool fsr4_fg_forced() { return g_fsr4_forced; }
static int dlss_fg_most() { return (opts.framegen_by == 0 || g_dlss_forced) ? g_dlss_most : 0; }
static int fsr4_fg_most() { return (opts.framegen_by == 3 || g_fsr4_forced) ? g_fsr4_most : 0; }
static bool g_fsr4_wanted = false;
static bool fsr4_fg_wanted() { return g_fsr4_wanted; }
static bool dlssg_active() { return false; }
static bool dlss_fg_holds() { return false; }
static bool temporal_scene_now() { return true; }
static bool env_value_off(const char* v) { return v && v[0] == '0'; }
static int g_refresh_mhz = 60000;
static int display_refresh_mhz() { return g_refresh_mhz; }
static int frame_rate_cap_now() { return 60; }
static int framegen_target_row() { return 0; }
static int64_t g_now_ns = 1000000000LL;
static int64_t now_ns() { return g_now_ns; }
static int64_t gpu_time_ns() { return 16000000LL; }
static bool auto_guard_enabled() { return false; }
static bool row_takes_restart(const int*) { return false; }
static bool take_setting(int& held, int value) { return held != value ? (held = value, true) : false; }
static void reflex_row_publish(int) {}
static void antilag_row_changed(int) {}
static uint64_t reflex_frame() { return 0; }
static uint64_t antilag_frame() { return 0; }
static void full_barrier(VkCommandBuffer) {}
static void vkCmdCopyImage(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t, const VkImageCopy*) {}
static void display_main() { std::abort(); }
static bool init() { return true; }
static bool init_pq_framegen() { return true; }
static void drain_framegen_sets() {}

#include "cut/fg_h2d_state.inc"

struct AutoGuardState {
    framegen_auto::AutoGuard auto_guard;
    int64_t last_gpu_ns = 0;
    bool was_auto = false;
    std::atomic<uint32_t> pace_bad{0};
    std::atomic<int> log_max_made{-1}, log_cap_made{-1}, log_target_fps{0};
    std::atomic<uint32_t> log_downs{0}, log_ups{0}, log_hitches{0};
} fg_auto;

#include "cut/fg_auto_slots.inc"
static int multiplier() { return opts.framegen == 1 ? 4 : std::max(1, opts.framegen); }
#include "cut/fg_hold_restart_value.inc"
#include "cut/fg_hold.inc"
#include "cut/fg_applier_framegen.inc"
#include "cut/fg_applier_rows.inc"

static bool ensure_size(VkCommandBuffer, uint32_t w, uint32_t h, VkFormat format) {
    fg.w = w, fg.h = h, fg.mult = multiplier(), fg.color_format = format;
    fg.frame_ring = State::kFrameRing, fg.auto_slots = framegen_now() == 1;
    return true;
}
enum class FgMaker { None, BuiltIn, Dlss, Fsr3, DlssPaused, Fsr4 };
static FgMaker g_last_maker = FgMaker::None;
static void note_maker(FgMaker m) { g_last_maker = m; }
static void pass(VkCommandBuffer, const Pipe&, std::initializer_list<std::pair<VkImageView, VkSampler>>,
                 uint32_t, uint32_t, const void* = nullptr, uint32_t = 0) {}
static bool hud_source(VkCommandBuffer, VkImageView, VkFormat, uint32_t, uint32_t, int, int, uint32_t, uint32_t, bool) {
    return false;
}
struct DlssFgHud {};
static const DlssFgHud* hud_for_dlss_fg(bool, DlssFgHud&) { return nullptr; }
static int dlss_fg_frames(VkCommandBuffer, VkImage, VkImageView, VkFormat, uint32_t, uint32_t, int, const VkImage*,
                          const VkImageView*, bool, uint64_t, const DlssFgHud*) {
    return 0;
}
namespace fsr3_inputs {
struct Frame {};
static bool take(Frame&) { return true; }
}
namespace fsr3fi {
static bool wanted = true;
static uint32_t frames_wanted() { return wanted ? 1u : 0u; }
}
static int g_fsr4_calls = 0;
static bool g_fsr4_last_blend = false;
static bool g_fsr4_return = true;
static bool g_fsr4_took = true;
static bool fsr4_fg_run(VkCommandBuffer, const fsr3_inputs::Frame&, int, Img&, uint32_t, uint32_t, VkFormat, int,
                        bool blend, bool, uint64_t, bool* took = nullptr) {
    ++g_fsr4_calls;
    g_fsr4_last_blend = blend;
    if (took) *took = g_fsr4_took;
    return g_fsr4_return;
}
static int g_fsr3_calls = 0;
static std::vector<int> g_fsr3_counts;
static std::vector<uint64_t> g_fsr3_seqs;
static int fsr3fi_frames(VkCommandBuffer, OutSet&, int, uint32_t, uint32_t, uint64_t sequence, bool, const float*, const int*,
                         int count, const fsr3_inputs::Frame* = nullptr) {
    ++g_fsr3_calls;
    g_fsr3_counts.push_back(count);
    g_fsr3_seqs.push_back(sequence);
    return count;
}

#include "cut/fg_h2d_record.inc"

static void reset_fg(int fg_mode, bool blend) {
    fg.~State();
    new (&fg) State;
    fg.thread_started = true;
    fg.have_prev = blend;
    fg.prev_ring = blend ? 0 : -1;
    fg.last_at = blend ? g_now_ns - 33333333LL : 0;
    fg.game_ns = 33333333LL;
    fg_auto.auto_guard = {};
    fg_auto.was_auto = false;
    opts.framegen = fg_mode;
    framegen_row_publish(fg_mode);
    g_fsr4_calls = g_fsr3_calls = 0;
    g_fsr3_counts.clear();
    g_fsr3_seqs.clear();
    g_fsr4_return = g_fsr4_took = true;
    g_last_maker = FgMaker::None;
    for (auto& s : fg.sets) s.busy = false;
}
static bool one_present(int64_t step_ns = 33333333LL) {
    for (auto& s : fg.sets) s.busy = false;
    g_now_ns += step_ns;
    fg.last_at = g_now_ns - step_ns;
    return framegen_record(nullptr, (VkImageView)(uintptr_t)1, 1920, 1080, nullptr, false, 0, 0);
}

// ---- (d) production fsr4_fg_run Native HDR / SDR HUD-less routing ----
namespace fsr4_run_test {
enum Fsr4FgSkip { FSR4_FG_SKIP_NONE = 0, FSR4_FG_SKIP_INPUTS = 5 };
struct Pipe { int kind = 0; };
struct Img { VkImage image = VK_NULL_HANDLE; VkImageView view = VK_NULL_HANDLE; };
struct State {
    Img frames[4]{};
    Pipe hud_fsr4_pq{1};
    VkSampler nearest = (VkSampler)(uintptr_t)0x900;
} fg;
struct HudState {
    bool ready = false, layered = false, pq_made = false, layer_hdr = false;
    Img hudless{}, source{}, layer{};
    Pipe over_pipe{2}, over_pipe_rgba8{3};
} hud;
struct SettingsNow { int hdr_peak_brightness = 1000; };
static SettingsNow g_settings{};
static const SettingsNow& settings_now() { return g_settings; }
static bool g_hudless_switch = true;
static bool hudless_wanted(bool native_pq) { return !native_pq && g_hudless_switch; }
static bool g_pq_pipe_ok = true;
static bool ensure_hud_fsr4_pq() { return g_pq_pipe_ok; }
static bool fsr4_given = false;
static int g_skip = FSR4_FG_SKIP_NONE;
static int fsr4_fg_skip() { return g_skip; }
static int g_frames_calls = 0;
static int g_frames_ret = 1;
static VkImage g_seen_present = VK_NULL_HANDLE;
static VkImage g_seen_hudless = VK_NULL_HANDLE;
static int g_last_pass_kind = 0;
static void full_barrier(VkCommandBuffer) {}
static void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>>,
                 uint32_t, uint32_t, const void* = nullptr, uint32_t = 0) {
    g_last_pass_kind = p.kind;
}
static int fsr4_fg_frames(VkCommandBuffer, const fsr3_inputs::Frame&, VkImage present_color, VkImage hudless_color,
                          uint32_t, uint32_t, VkFormat, int, VkImage, bool, bool, float, uint64_t) {
    ++g_frames_calls;
    g_seen_present = present_color;
    g_seen_hudless = hudless_color;
    return g_frames_ret;
}

#include "cut/fsr4_fg_run_fn.inc"
}  // namespace fsr4_run_test
}  // namespace mkwvk

TEST_CASE("FSR 4 FG header version is 4.0.2") {
    CHECK((FFX_FRAMEGENERATION_VERSION_MAJOR == 4 && FFX_FRAMEGENERATION_VERSION_MINOR == 0 &&
           FFX_FRAMEGENERATION_VERSION_PATCH == 2));
}

TEST_CASE("fsr4_fg_frames returns 0 on reset dispatch while keeping have_frame true") {
    using namespace mkwvk::fsr4_test;
    g_st.~State();
    new (&g_st) State;
    g_skip.store(FSR4_FG_SKIP_NONE);
    fsr3_inputs::Frame f;
    const VkImage present = (VkImage)(uintptr_t)0x33;
    const VkImage out = (VkImage)(uintptr_t)0x44;
    const VkFormat fmt = VK_FORMAT_R8G8B8A8_UNORM;

    // Frame 0 (!blend, first 3D frame): seeds color history with reset = true, keeps have_frame = true, returns 0
    g_rec = {};
    CHECK(fsr4_fg_frames(nullptr, f, present, VK_NULL_HANDLE, 1920, 1080, fmt, 1, out, false, false, 1.0f, 1) == 0);
    CHECK((g_rec.prep_called && g_rec.gen_called && g_rec.reset));
    CHECK(g_st.have_frame);
    CHECK(g_skip.load() == FSR4_FG_SKIP_NONE);
    REQUIRE(g_rec.order.size() == 3);
    CHECK(g_rec.order[0] == FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATION);
    CHECK(g_rec.order[1] == FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION_PREPARE_V2);
    CHECK(g_rec.order[2] == FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION);
    const uint64_t id1 = g_rec.frame_id;

    // Frame 2: consecutive -> continuous, reset = false, frameID += 1, returns 1
    g_rec = {};
    CHECK(fsr4_fg_frames(nullptr, f, present, VK_NULL_HANDLE, 1920, 1080, fmt, 1, out, true, false, 1.0f, 2) == 1);
    CHECK((g_rec.prep_called && g_rec.gen_called && !g_rec.reset && g_rec.frame_id == id1 + 1));

    // Frame 3: sequence jump -> reset dispatch again, keeps have_frame = true, frameID += 2, returns 0
    g_rec = {};
    CHECK(fsr4_fg_frames(nullptr, f, present, VK_NULL_HANDLE, 1920, 1080, fmt, 1, out, true, false, 1.0f, 5) == 0);
    CHECK((g_rec.prep_called && g_rec.gen_called && g_rec.reset && g_rec.frame_id == id1 + 3));
    CHECK(g_st.have_frame);

    // Frame 4: consecutive after reset -> continuous again, returns 1
    g_rec = {};
    CHECK(fsr4_fg_frames(nullptr, f, present, VK_NULL_HANDLE, 1920, 1080, fmt, 1, out, true, false, 1.0f, 6) == 1);
    CHECK((g_rec.prep_called && g_rec.gen_called && !g_rec.reset && g_rec.frame_id == id1 + 4));

    // !fg_asked() must clear stale g_skip to FSR4_FG_SKIP_OFF (never leave FSR4_FG_SKIP_NONE)
    g_fg_asked = false;
    g_rec = {};
    CHECK((fsr4_fg_frames(nullptr, f, present, VK_NULL_HANDLE, 1920, 1080, fmt, 1, out, true, false, 1.0f, 7) == 0 &&
           g_skip.load() == FSR4_FG_SKIP_OFF && !g_rec.prep_called && !g_rec.gen_called));
    g_fg_asked = true;
}

TEST_CASE("Auto cadence gates FSR 4 FG to steady 2:1 streak and never triggers at 90@120 or 60@240") {
    using namespace mkwvk;
    g_fsr4_wanted = true;
    fsr3fi::wanted = true;

    // 90 fps on 120 Hz (11.111 ms frames, 8.333 ms refreshes): cycles {0.75} -> {0.50} -> {0.25, 1.0}.
    // Must NEVER call fsr4_fg_run across 12 frames (zero wasted PrepareV2, zero FSR 3.1 resets).
    g_refresh_mhz = 120000;
    reset_fg(1, true);
    fg.slot_next = g_now_ns + 8333333LL;
    for (int i = 0; i < 12; ++i) {
        CHECK(one_present(11111111LL));
    }
    CHECK((g_fsr4_calls == 0 && g_fsr3_calls == 12));

    // 60 fps on 240 Hz (16.667 ms frames, 4.167 ms refreshes): 4 slots (3 made) every frame.
    // Must NEVER call fsr4_fg_run across 12 frames.
    g_refresh_mhz = 240000;
    reset_fg(1, true);
    fg.slot_next = g_now_ns + 4166667LL;
    for (int i = 0; i < 12; ++i) {
        CHECK(one_present(16666667LL));
    }
    CHECK((g_fsr4_calls == 0 && g_fsr3_calls == 12));

    // Steady 60 fps on 120 Hz (16.667 ms frames, 8.333 ms refreshes): true 2:1 pair {0.5, 1.0}.
    // Frame 1 confirms the pair (streak=1, FSR 3.1 FI); Frame 2 seeds FSR 4 FG (reset returns false) while FSR 3.1 FI
    // seamlessly covers the single transition frame (no Built-in optical flow flash); Frame 3+ runs FSR 4 FG alone.
    g_refresh_mhz = 120000;
    reset_fg(1, true);
    fg.slot_next = g_now_ns + 8333333LL;
    CHECK((one_present(16666667LL) && g_fsr4_calls == 0 && g_fsr3_calls == 1 && g_last_maker == FgMaker::Fsr3));
    g_fsr4_return = false, g_fsr4_took = true;
    CHECK((one_present(16666667LL) && g_fsr4_calls == 1 && g_fsr3_calls == 2 && g_last_maker == FgMaker::Fsr3));
    g_fsr4_return = true, g_fsr4_took = true;
    CHECK((one_present(16666667LL) && g_fsr4_calls == 2 && g_fsr3_calls == 2 && g_last_maker == FgMaker::Fsr4));

    // A single non-2:1 frame resets the streak back to 0.
    CHECK((one_present(11111111LL) && g_fsr4_calls == 2 && g_fsr3_calls == 3 && fg.fsr4_auto_streak == 0));

    // Uneven Auto cadence with a game-only (made_n == 0) interval between made intervals: FSR 3.1 FI must still receive
    // the count-0 history call so its sequence stays continuous (F21).
    g_refresh_mhz = 60000;
    reset_fg(1, true);
    fg.slot_next = g_now_ns + 16666667LL;
    CHECK(one_present(25000000LL));   // (made slot at t=0.67)
    CHECK(one_present(10000000LL));   // (refresh snapped to game frame -> made_n == 0, count-0 history call)
    CHECK(one_present(25000000LL));   // (made slot again, consecutive sequence)
    REQUIRE((g_fsr4_calls == 0 && g_fsr3_counts.size() == 3 && g_fsr3_seqs.size() == 3));
    CHECK((g_fsr3_counts[0] >= 1 && g_fsr3_counts[1] == 0 && g_fsr3_counts[2] >= 1));
    CHECK((g_fsr3_seqs[1] == g_fsr3_seqs[0] + 1 && g_fsr3_seqs[2] == g_fsr3_seqs[1] + 1));

    // Fixed 2x first frame (!blend): seeds FSR 4 FG history with blend=false (returns false, took=true), skips FSR 3.1
    // and Built-in optical flow so the clean game frame is presented and Frame 1 is immediately continuous.
    g_refresh_mhz = 60000;
    reset_fg(2, false);
    g_fsr4_return = false, g_fsr4_took = true;
    CHECK((framegen_record(nullptr, (VkImageView)(uintptr_t)1, 1920, 1080, nullptr, false, 0, 0) &&
           g_fsr4_calls == 1 && !g_fsr4_last_blend && g_fsr3_calls == 0 && g_last_maker == FgMaker::None));

    // Fixed 2x camera-cut / reset frame (blend=true, fsr4_fg_run returns false, took=true): skips BOTH FSR 3.1 FI and
    // Built-in optical flow so no optical-flow frame is warped across the camera cut (clean game frame presented).
    reset_fg(2, true);
    g_fsr4_return = false, g_fsr4_took = true;
    CHECK((one_present() && g_fsr4_calls == 1 && g_fsr4_last_blend && g_fsr3_calls == 0 && g_last_maker == FgMaker::None));

    // Fixed 2x FSR 4 failure (returns false, took = false): falls back to FSR 3.1 FI
    reset_fg(2, true);
    g_fsr4_return = false, g_fsr4_took = false;
    CHECK((one_present() && g_fsr4_calls == 1 && g_fsr3_calls == 1 && g_last_maker == FgMaker::Fsr3));
}

TEST_CASE("framegen_now caps 4x -> FSR 4 (2x) -> 4x through ON_SETTINGS(framegen)") {
    using namespace mkwvk;
    LsSettings now;
    now.frame_generation = 2;
    now.frame_generation_multiplier = 4;
    g_dlss_most = 0;
    g_fsr4_most = 1;

    struct Step { int by, most, want; const char* what; };
    const Step steps[] = {
        {1, 1, 4, "Built-in FG at 4x"},
        {3, 1, 2, "FSR 4 FG caps 4x to 2x"},
        {1, 1, 4, "Back to Built-in FG restores 4x"},
        {3, 1, 2, "FSR 4 FG caps again to 2x"},
        {3, 0, 4, "FSR 4 FG unavailable restores 4x"},
    };
    // Start from DLSS 2x (framegen_by=0, g_dlss_most=1) switching to Built-in 4x in the same snapshot:
    // applier_framegen must not cap using the previous snapshot's dlss_fg_most().
    g_dlss_most = 1;
    opts.framegen_by = 0, opts.framegen = 2;
    framegen_row_publish(2);
    for (const Step& s : steps) {
        now.frame_generation_by = s.by;
        g_fsr4_most = s.most;
        applier_framegen(now);
        applier_rows(now);
        CHECK_MESSAGE(framegen_now() == s.want, s.what);
    }
    g_dlss_most = 0;
}


TEST_CASE("fsr4_fg_run feeds PQ HUD-less source in Native HDR and falls back if PQ HUD-less is unavailable (F5)") {
    using namespace mkwvk::fsr4_run_test;
    const VkImage shown_img = (VkImage)(uintptr_t)0x101;
    const VkImage hudless_img = (VkImage)(uintptr_t)0x202;
    const VkImage out_img = (VkImage)(uintptr_t)0x303;
    fg.frames[0] = {shown_img, (VkImageView)(uintptr_t)0x111};
    hud.hudless = {hudless_img, (VkImageView)(uintptr_t)0x222};
    hud.source = {(VkImage)(uintptr_t)0x404, (VkImageView)(uintptr_t)0x444};
    hud.layer = {(VkImage)(uintptr_t)0x505, (VkImageView)(uintptr_t)0x555};
    Img out_frame{out_img, (VkImageView)(uintptr_t)0x333};
    mkwvk::fsr3_inputs::Frame f{};
    const auto reset_spy = [&] {
        g_frames_calls = 0;
        g_frames_ret = 1;
        g_skip = FSR4_FG_SKIP_NONE;
        g_seen_present = g_seen_hudless = VK_NULL_HANDLE;
        g_last_pass_kind = 0;
        fsr4_given = false;
        g_hudless_switch = true;
        g_pq_pipe_ok = true;
    };

    // 1. Native HDR + hud.ready + hud.pq_made + fg_hud_fsr4_pq ready:
    //    FSR 4 FG receives HUD-less PQ image as present_src (never HUD-baked frame), then composites 10-bit PQ HUD.
    reset_spy();
    hud.ready = true, hud.pq_made = true, hud.layered = false;
    bool took = false;
    CHECK(fsr4_fg_run(nullptr, f, 0, out_frame, 1920, 1080, VK_FORMAT_A2B10G10R10_UNORM_PACK32, 1, true, true, 1, &took));
    CHECK((took && fsr4_given && g_frames_calls == 1 && g_seen_present == hudless_img && g_seen_hudless == VK_NULL_HANDLE &&
           g_last_pass_kind == 1));
    CHECK(fsr4_given);

    // 2. Native HDR + hud.ready + !hud.pq_made (PQ HUD-less unavailable):
    //    Must refuse to interpolate HUD-baked frame so FSR 3.1 FI's HUD-marked alpha path takes over instead.
    reset_spy();
    hud.ready = true, hud.pq_made = false, hud.layered = false;
    took = true;
    CHECK_FALSE(fsr4_fg_run(nullptr, f, 0, out_frame, 1920, 1080, VK_FORMAT_A2B10G10R10_UNORM_PACK32, 1, true, true, 2, &took));
    CHECK((!took && g_frames_calls == 0 && g_last_pass_kind == 0));
    CHECK_FALSE(fsr4_given);

    // 3. Native HDR + hud.ready + hud.pq_made + fg_hud_fsr4_pq pipeline unavailable:
    //    Passes both present_src (with HUD) and hudless_src (PQ HUD-less) so FFX extracts HUD without corrupting interpolation.
    reset_spy();
    hud.ready = true, hud.pq_made = true, hud.layered = false;
    g_pq_pipe_ok = false;
    CHECK(fsr4_fg_run(nullptr, f, 0, out_frame, 1920, 1080, VK_FORMAT_A2B10G10R10_UNORM_PACK32, 1, true, true, 3, &took));
    CHECK((took && g_frames_calls == 1 && g_seen_present == shown_img && g_seen_hudless == hudless_img &&
           g_last_pass_kind == 0));

    // 4. SDR + hud.ready + hud.layered: feeds HUD-less image and composites via learned HUD layer (over_pipe_rgba8).
    reset_spy();
    hud.ready = true, hud.pq_made = false, hud.layered = true, hud.layer_hdr = false;
    CHECK(fsr4_fg_run(nullptr, f, 0, out_frame, 1920, 1080, VK_FORMAT_R8G8B8A8_UNORM, 1, true, false, 4, &took));
    CHECK((took && g_frames_calls == 1 && g_seen_present == hudless_img && g_seen_hudless == VK_NULL_HANDLE &&
           g_last_pass_kind == 3));

    // 5. SDR + hud.ready + !hud.layered (RX_VK_FSR_FG_HUD_LAYER=0): feeds present_src + hudless_src.
    reset_spy();
    hud.ready = true, hud.pq_made = false, hud.layered = false;
    CHECK(fsr4_fg_run(nullptr, f, 0, out_frame, 1920, 1080, VK_FORMAT_R8G8B8A8_UNORM, 1, true, false, 5, &took));
    CHECK((took && g_frames_calls == 1 && g_seen_present == shown_img && g_seen_hudless == hudless_img &&
           g_last_pass_kind == 0));
}

TEST_CASE("fsr4_fg_forced takes priority over dlss_fg_most in framegen_most") {
    using namespace mkwvk;
    opts.framegen_by = 0;
    opts.framegen = 4;
    framegen_row_publish(4);
    g_dlss_most = 3;
    g_fsr4_most = 1;
    g_dlss_forced = false;
    g_fsr4_forced = true;
    CHECK(framegen_most() == 1);
    CHECK(framegen_now() == 2);
    g_fsr4_forced = false;
    CHECK(framegen_most() == 3);
    CHECK(framegen_now() == 4);
}
