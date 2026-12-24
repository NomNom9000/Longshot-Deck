// Frame generation holds on 2D menus and loads (no 3D scene this frame) for every maker and mode, and stays on for every
// 3D route (the game's own, FSR 3.1, temporal, TAAU, DLSS): vk_temporal.cpp's scene notes, vk_draw.cpp's stand-ins and
// vk_framegen.cpp's framegen_record run together; and dispatch's stamping order.
#include "gpu/vk/thread_stack.h"   // (a cut of the renderer uses it)
#include "check.h"
#include "std_all.h"
#include <climits>
#include <condition_variable>
#include <initializer_list>
#include <utility>
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#include "dlss_checks.h"
#include "framegen_auto.h"
#include "framegen_route.h"
#include "upscaler_rows.h"
#include "vk_present_rect.h"
#define EXPECT(x) do { if (!(x)) { \
    std::fprintf(stderr, "FAIL:%d %s [ctx=%s]\n", __LINE__, #x, g_ctx); \
    ++g_failures; \
} } while (0)
static int g_failures = 0;
static const char* g_ctx = "init";
namespace mkwvk {
namespace ur = upscaler_rows;
typedef void* VmaAllocation;
struct DeviceState {
    bool push_descriptor = true;
} dev;
struct Options {
    int framegen = 2;
    int dlss = 0;
    int framegen_by = 0;
    int hdr = 0;
} opts;
struct Texture {
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t depth = 1;
    uint32_t layers = 1;
    uint32_t levels = 1;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
    VkImageAspectFlags aspect = VK_IMAGE_ASPECT_COLOR_BIT;
    VkImageUsageFlags usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
};
struct PreBloomFrame {};
struct PreBloomTrigger {};
struct Camera {
    float current[16]{};
    float projection[16]{};
    float jitter[2]{};
    float near_z = 0, far_z = 0, fov_y = 0;
    uint32_t width = 0, height = 0;
    Texture* depth = nullptr;
    uint64_t depth_gen = 0;
    uint64_t frame = 0;
    VkFormat scene_format = VK_FORMAT_UNDEFINED;
    const Texture* color = nullptr;
    bool valid = false;
};
struct SceneDepth {
    Texture* texture = nullptr;
    uint32_t width = 0, height = 0;
    uint64_t generation = 0, frame = 0;
};
struct TemporalState {
    std::mutex mu;
    uint64_t cam_takes = 0;   // (cameras taken: the tie bias's publish reads it)
    Camera cam;
    Camera world_cam;
    SceneDepth reshade_depth;
    std::atomic<uint32_t> out_w{0}, out_h{0};
    std::atomic<uint64_t> asked_frame{0};
    PreBloomFrame pre;
    uint64_t pre_frame = 0;
    uint64_t pre_drawn = 0;
    std::atomic<const Texture*> pre_scene{nullptr};
    std::atomic<uint64_t> pre_scene_frame{0};
    uint64_t status_passed = 0;
    std::vector<int> skins;
};
static TemporalState g_ts;
static TemporalState& st() { return g_ts; }
static uint64_t g_frame_no = 100;
static uint64_t texture_frame_no() { return g_frame_no; }
static uint64_t texture_destroy_generation() { return 1; }
static bool g_scene_rgba16f = false;
static bool scene_rgba16f() { return g_scene_rgba16f; }
static bool g_fsr3_on_chain = true;
static bool g_fg_on = true;
static bool g_fg_asked_dlss = false;
enum { FG_SKIP_NONE = 0, FG_SKIP_INPUTS = 5 };
static std::atomic<int> fg_skip{FG_SKIP_NONE};
[[maybe_unused]] static int temporal_row() { return opts.dlss; }
static bool fsr3_wanted() { return !g_fsr3_on_chain && opts.dlss == ur::FSR3; }
static int temporal_mode() {
    if (opts.dlss == ur::FSR3) return g_fsr3_on_chain ? ur::FSR3 : ur::GAME;
    if (opts.dlss == ur::DLSS || opts.dlss == ur::FSR4 || opts.dlss == ur::XESS || opts.dlss == ur::SGSR2)
        return opts.dlss;
    return ur::GAME;
}
static bool temporal_wanted() { return temporal_mode() != ur::GAME; }
static bool temporal_spatial() { return (opts.dlss == ur::OFF || opts.dlss == ur::MAKO) && temporal_mode() == ur::GAME; }
[[maybe_unused]] static bool framegen_on() { return g_fg_on; }
static bool fg_asked() { return g_fg_asked_dlss; }
namespace fsr3fi {
    static bool wanted_flag = false;
    static uint32_t frames_wanted() { return wanted_flag ? 1u : 0u; }
}
static bool g_fsr4_wanted = false;
static bool fsr4_fg_wanted() { return g_fsr4_wanted; }
static bool dlss_fg_forced() { return false; }
static bool fsr4_fg_forced() { return false; }
static bool temporal_fg_inputs() { return temporal_mode() == ur::GAME && (fsr3fi::frames_wanted() != 0 || fsr4_fg_wanted()); }
static bool sharpen_depth_wanted() { return false; }
static bool world_layer_any() { return false; }
static bool world_depth_wanted() { return false; }
static bool fx_depth_wanted() { return false; }
static bool pre_bloom_wanted(int) { return false; }
namespace reshade { static std::atomic<bool> depth_requested{false}; }
static float g_cam_ubo[0x230 / 4]{};
static bool g_cam_ubo_ok = false;
static bool memory_read_as_submitted(uint64_t addr, void* dst, size_t n) {
    if (!addr || !g_cam_ubo_ok || n > sizeof g_cam_ubo) return false;
    std::memcpy(dst, g_cam_ubo, n);
    return true;
}
static void set_valid_camera_ubo(uint32_t w, uint32_t h) {
    std::memset(g_cam_ubo, 0, sizeof g_cam_ubo);
    // View-projection at 0x30 (identity)
    g_cam_ubo[0x30 / 4 + 0] = 1.0f; g_cam_ubo[0x30 / 4 + 5] = 1.0f;
    g_cam_ubo[0x30 / 4 + 10] = 1.0f; g_cam_ubo[0x30 / 4 + 15] = 1.0f;
    // Projection at 0x70: plain perspective, w row (0, 0, -1, 0) at 0xa0
    g_cam_ubo[0x70 / 4 + 0] = 1.0f;
    g_cam_ubo[0x84 / 4] = 1.5f;     // p11 > 0
    g_cam_ubo[0x98 / 4] = -1.002f;  // p22
    g_cam_ubo[0x9c / 4] = -0.2f;    // p23 -> n > 0, f > n
    g_cam_ubo[0xa0 / 4] = 0.0f; g_cam_ubo[0xa4 / 4] = 0.0f;
    g_cam_ubo[0xa8 / 4] = -1.0f; g_cam_ubo[0xac / 4] = 0.0f;
    g_cam_ubo[0x120 / 4] = (float)w;
    g_cam_ubo[0x124 / 4] = (float)h;
    g_cam_ubo_ok = true;
}
static void note_output(const Texture* out, uint32_t level) {
    g_ts.out_w.store(std::max(1u, out->width >> level), std::memory_order_relaxed);
    g_ts.out_h.store(std::max(1u, out->height >> level), std::memory_order_relaxed);
}
static void free_dead(bool) {}
static void pre_learn(TemporalState&) {}
static bool stretch_record(VkCommandBuffer, VkImageView, Texture*, VkImageView, uint32_t, uint32_t, bool* = nullptr) { return true; }
static bool fail(const char*) { return false; }
template <class... T> static void logf(const char*, T...) {}
static int g_draw_engine_calls = 0;
static int g_stretch_calls = 0;
static int g_dlss_fg_inputs_ready = 0;
static void fg_inputs(VkCommandBuffer, bool, Texture*, VkImageView, Texture*, uint32_t) {
    if (!temporal_spatial()) g_ts.cam.valid = false;
}
static bool stretch(VkCommandBuffer, uint64_t, bool known, Texture* in, VkImageView in_view, Texture* out,
                    VkImageView out_view, uint32_t out_level) {
    if (!in || !in_view || !out || !out_view) return false;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (ow < in->width || oh < in->height) return false;
    if (!known) {
        if (ow <= in->width) return false;
        note_output(out, out_level);
        if (!g_ts.cam.valid || g_frame_no - g_ts.cam.frame > 1 || in->width != g_ts.cam.width || in->height != g_ts.cam.height)
            return false;
    } else {
        note_output(out, out_level);
    }
    g_ts.cam.valid = false;
    ++g_stretch_calls;
    return true;
}
static bool draw_engine(VkCommandBuffer, TemporalState&, int, const Camera&, uint64_t, bool, Texture*, VkImageView,
                        Texture*, VkImageView, uint32_t) {
    ++g_draw_engine_calls;
    g_dlss_fg_inputs_ready = 1;
    return true;
}
namespace fsr3_inputs {
struct Frame {
    VkImageView color = VK_NULL_HANDLE, depth = VK_NULL_HANDLE, motion = VK_NULL_HANDLE;
    uint32_t width = 0, height = 0;
    float jitter[2]{};
    int camera = 0;
    bool reset = false;
    float frame_ms = 16.667f;
    uint64_t frame = 0;
};
static bool scene_match = true;
static bool wanted() { return fsr3_wanted() || fsr3fi::frames_wanted() != 0 || fsr4_fg_wanted(); }
static bool scene_format(VkFormat f) {
    if (f == VK_FORMAT_B10G11R11_UFLOAT_PACK32) return true;
    return f == VK_FORMAT_R16G16B16A16_SFLOAT && scene_rgba16f() && (fsr3fi::frames_wanted() != 0 || fsr4_fg_wanted());
}
static bool colour_pair(VkFormat i, VkFormat o) { return i == o && scene_format(i); }
static bool is_scene(const Texture* in) { return in && scene_match; }
static bool prepare(VkCommandBuffer, Texture* in, VkImageView in_view, Frame& out) {
    if (!in || !in_view) return false;
    out.color = in_view; out.depth = in_view; out.motion = in_view;
    out.width = in->width; out.height = in->height; out.frame = g_frame_no;
    return true;
}
static bool take(Frame& out) {
    out.width = 1280; out.height = 720; out.frame = g_frame_no;
    return true;
}
static uint32_t jitter_size(int) { return 8; }
static void upscaled(uint32_t, uint32_t, uint32_t, uint32_t) {}
} // namespace fsr3_inputs
namespace fsr3 {
struct Inputs {
    VkImageView color{}, depth{}, motion{}, reactive{};
    uint32_t render_width{}, render_height{}, upscale_width{}, upscale_height{};
    float jitter[2]{};
    uint32_t jitter_phases = 8;
    int camera = 0;
    float frame_time_ms = 16.667f;
    bool reset = false;
    VkImageView output{};
    VkFormat output_format = VK_FORMAT_UNDEFINED;
};
static int upscale_calls = 0;
static bool upscale(VkCommandBuffer, const Inputs&) { ++upscale_calls; return true; }
static VkImageView output_view() { return (VkImageView)(uintptr_t)99; }
} // namespace fsr3
namespace reactive {
struct Mask { VkImageView view = VK_NULL_HANDLE; };
static bool mask(VkCommandBuffer, uint32_t, uint32_t, uint32_t, uint32_t, VkImageView, Mask&) { return false; }
} // namespace reactive
namespace upscale_route {
enum class Route { Network, StandIn, Blit, Engine, Stretch };
struct Sample { Route route = Route::Network; int engine = 0; uint32_t in_w = 0, in_h = 0, out_w = 0, out_h = 0; };
static bool wanted() { return false; }
static void publish(const Sample&) {}
} // namespace upscale_route
struct Out {
    std::mutex mu;
    VkSampler point = (VkSampler)(uintptr_t)1;
    VkPipeline pipe = (VkPipeline)(uintptr_t)1;
    VkPipelineLayout layout = (VkPipelineLayout)(uintptr_t)1;
    uint64_t drawn = 0;
    const char* reason = nullptr;
    bool told_first = true;
};
static Out g_fsr_out;
static Out& out_state() { return g_fsr_out; }
static bool make_out_pipeline() { return true; }
static void descriptors_disturbed() {}
static void vkCmdBindPipeline(VkCommandBuffer, VkPipelineBindPoint, VkPipeline) {}
static void VKAPI_CALL push_desc_stub(VkCommandBuffer, VkPipelineBindPoint, VkPipelineLayout, uint32_t, uint32_t,
                                      const VkWriteDescriptorSet*) {}
static PFN_vkCmdPushDescriptorSetKHR vkCmdPushDescriptorSetKHR = &push_desc_stub;
static void vkCmdPushConstants(VkCommandBuffer, VkPipelineLayout, VkShaderStageFlags, uint32_t, uint32_t, const void*) {}
static void vkCmdDispatch(VkCommandBuffer, uint32_t, uint32_t, uint32_t) {}
static void full_barrier(VkCommandBuffer) {}
#define State TemporalState
#include "cut/fg_h2d_temporal.inc"
#include "cut/fg_h2d_fsr3.inc"
#include "cut/fg_h2d_dlss_holds.inc"
#undef State
enum class ViewUse { Sample, Storage };
struct DescInfo { uint32_t count = 1; int format = 0; };
struct StageInfo {
    bool uses_cooperative_matrix = false;
    std::vector<DescInfo> texture_descriptors;
    std::vector<DescInfo> image_descriptors;
};
struct Stage { StageInfo info; };
struct Program {
    uint64_t key = 0;
    std::vector<Stage> stages;
};
struct NvnState {
    Texture* in_tex = nullptr;
    Texture* out_tex = nullptr;
    uint32_t out_level = 0;
};
struct DescWriter { std::vector<VkDescriptorImageInfo> imgs; };
static DescWriter g_dw;
static DescWriter& dw() { return g_dw; }
struct Bound { void reset() {} };
static Bound g_bound;
static Bound& bound() { return g_bound; }
static uint32_t handle_of(const NvnState&, const Stage&, const DescInfo&, int idx) { return (uint32_t)(idx + 1); }
static VkFormat image_format(int) { return VK_FORMAT_B10G11R11_UFLOAT_PACK32; }
static NvnState* g_active_state = nullptr;
static VkImageView texture_view_of(uint32_t handle, VkImageViewType, ViewUse use, VkFormat, Texture** out_tex = nullptr,
                                   uint32_t* out_level = nullptr) {
    if (!g_active_state) return VK_NULL_HANDLE;
    if (use == ViewUse::Sample) {
        if (out_tex) *out_tex = g_active_state->in_tex;
        return (VkImageView)(uintptr_t)(100 + handle);
    }
    if (out_tex) *out_tex = g_active_state->out_tex;
    if (out_level) *out_level = g_active_state->out_level;
    return (VkImageView)(uintptr_t)(200 + handle);
}
static bool g_taau_active = false;
static bool taau_key(uint64_t k) { return g_taau_active && k == 0xfd029a317a9a4b94ull; }
static int g_taau_calls = 0;
static bool typed_upscale(VkCommandBuffer, VkImageView, VkImageView, Texture*, uint32_t, uint64_t, const char*, bool) {
    ++g_taau_calls;
    return true;
}
static void route_publish(upscale_route::Route, bool, const Texture*, const Texture*, uint32_t, int = 0, bool = false) {}
#include "cut/fg_h2d_draw.inc"
constexpr int kMaxMult = 8;
#include "cut/fg_h2d_state.inc"
static int64_t g_now_ns = 1000000000LL;
static int64_t now_ns() { return g_now_ns; }
static bool env_value_off(const char* v) { return v && v[0] == '0'; }
static int display_refresh_mhz() { return 60000; }
static int framegen_target_row() { return 0; }
static int64_t gpu_time_ns() { return 16000000LL; }
static bool auto_guard_enabled() { return true; }
struct AutoGuardState {
    framegen_auto::AutoGuard auto_guard;
    int64_t last_gpu_ns = 0;
    bool was_auto = false;
    std::atomic<uint32_t> pace_bad{0};
    std::atomic<int> log_max_made{-1}, log_cap_made{-1}, log_target_fps{0};
    std::atomic<uint32_t> log_downs{0}, log_ups{0}, log_hitches{0};
} fg_auto;
static int g_auto_slots_calls = 0;
static int auto_slots(int64_t before, int64_t now, int64_t period, int64_t& next, float* t, int64_t* at, int most) {
    ++g_auto_slots_calls;
    // Simulate 30 FPS game on 60 Hz display -> 1 interpolated frame at t=0.5 + 1 game frame at t=1.0
    if (most < 2 || now <= before) {
        t[0] = 1.0f; at[0] = now; next = now + period;
        return 1;
    }
    t[0] = 0.5f; at[0] = before + (now - before) / 2;
    t[1] = 1.0f; at[1] = now;
    next = now + period;
    return 2;
}
static bool init() { return true; }
static bool init_pq_framegen() { return true; }
static void drain_framegen_sets() {}
static int framegen_now() { return opts.framegen; }
static int multiplier() { return opts.framegen == 1 ? 2 : std::max(1, opts.framegen); }
static bool ensure_size(VkCommandBuffer, uint32_t w, uint32_t h, VkFormat format) {
    fg.w = w; fg.h = h; fg.mult = multiplier(); fg.color_format = format;
    fg.frame_ring = State::kFrameRing; fg.auto_slots = framegen_now() == 1;   // (every ring image made)
    return true;
}
static void display_main() { std::abort(); }
static uint64_t reflex_frame() { return 0; }
static uint64_t antilag_frame() { return 0; }
enum class FgMaker { None, BuiltIn, Dlss, Fsr3, DlssPaused, Fsr4 };
static FgMaker g_last_maker = FgMaker::None;
static void note_maker(FgMaker m) { g_last_maker = m; }
static bool hud_source(VkCommandBuffer, VkImageView, VkFormat, uint32_t, uint32_t, int, int, uint32_t, uint32_t, bool) {
    return false;
}
struct DlssFgHud {};
static const DlssFgHud* hud_for_dlss_fg(bool, DlssFgHud&) { return nullptr; }
static int dlss_fg_frames(VkCommandBuffer, VkImage, VkImageView, VkFormat, uint32_t, uint32_t, int count,
                          const VkImage*, const VkImageView*, bool blend, uint64_t, const DlssFgHud*) {
    if (!fg_asked()) return 0;
    if (!blend) return 0;
    if (!temporal_wanted() || !g_dlss_fg_inputs_ready) {
        fg_skip.store(FG_SKIP_INPUTS, std::memory_order_relaxed);
        return 0;
    }
    fg_skip.store(FG_SKIP_NONE, std::memory_order_relaxed);
    return count;
}
static int g_fsr4_calls = 0;
static bool fsr4_fg_run(VkCommandBuffer, const fsr3_inputs::Frame&, int, Img&, uint32_t, uint32_t, VkFormat, int ask,
                        bool blend, bool, uint64_t, bool* took = nullptr) {
    ++g_fsr4_calls;
    const bool ok = ask == 1 && blend;
    if (took) *took = ok;
    return ok;
}
static int g_fsr3fi_calls = 0;
static int g_fsr3fi_prime_calls = 0;
static int g_fsr3fi_interp_calls = 0;
static int fsr3fi_frames(VkCommandBuffer, OutSet&, int, uint32_t, uint32_t, uint64_t, bool, const float*, const int*,
                         int count, const fsr3_inputs::Frame* = nullptr) {
    ++g_fsr3fi_calls;
    if (count == 0) ++g_fsr3fi_prime_calls;
    else ++g_fsr3fi_interp_calls;
    return count;
}
static int g_flow_dispatches = 0;
static int g_synth_dispatches = 0;
static void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>>,
                 uint32_t, uint32_t, const void* = nullptr, uint32_t = 0) {
    if (&p == &fg.flow || &p == &fg.median) ++g_flow_dispatches;
    else if (&p == &fg.synth || &p == &fg.synth_pq) ++g_synth_dispatches;
}
static void vkCmdCopyImage(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t,
                           const VkImageCopy*) {}
#include "cut/fg_h2d_record.inc"
static void reset_all(int upscaler, bool fsr3_chain, int fg_mode, int maker_kind, bool rgba16f = false) {
    fg.~State();
    new (&fg) State;
    fg.thread_started = true;
    fg.have_prev = true;
    fg.prev_ring = 0;   // (the game's frame before, in the ring)
    fg.last_at = g_now_ns - 33333333LL; // 30 FPS steady game pacing -> blend=true, gap=false
    fg.game_ns = 33333333LL;
    fg_auto.auto_guard = {};
    fg_auto.was_auto = false;
    fg_auto.last_gpu_ns = 0;
    opts.dlss = upscaler;
    opts.framegen = fg_mode;
    g_fsr3_on_chain = fsr3_chain;
    g_fg_on = fg_mode >= 1;
    g_scene_rgba16f = rgba16f;
    // maker_kind: 0 = DLSS FG, 1 = FSR 3.1 FI, 2 = Built-in FG, 3 = FSR 4 FG
    g_fg_asked_dlss = (maker_kind == 0);
    fsr3fi::wanted_flag = (maker_kind == 1);
    g_fsr4_wanted = (maker_kind == 3);
    fg_skip.store(FG_SKIP_NONE, std::memory_order_relaxed);
    g_dlss_fg_inputs_ready = 0;
    g_ts.cam = {};
    g_ts.world_cam = {};
    g_ts.out_w.store(0, std::memory_order_relaxed);
    g_ts.out_h.store(0, std::memory_order_relaxed);
    g_ts.asked_frame.store(0, std::memory_order_relaxed);
    g_draw_engine_calls = g_stretch_calls = 0;
    fsr3::upscale_calls = g_taau_calls = 0;
    g_fsr4_calls = 0;
    g_fsr3fi_calls = g_fsr3fi_prime_calls = g_fsr3fi_interp_calls = 0;
    g_flow_dispatches = g_synth_dispatches = 0;
    g_auto_slots_calls = 0;
    g_last_maker = FgMaker::None;
    g_taau_active = false;
    fsr3_inputs::scene_match = true;
    g_cam_ubo_ok = false;
}
static bool record_one_present() {
    for (auto& s : fg.sets) s.busy = false;
    g_now_ns += 33333333LL;
    fg.last_at = g_now_ns - 33333333LL;
    return framegen_record(nullptr, (VkImageView)(uintptr_t)1, 1920, 1080, nullptr, false, 0, 0);
}
static Program make_upscale_prog(uint64_t key, bool coop_mat) {
    Program p;
    p.key = key;
    Stage stg;
    stg.info.uses_cooperative_matrix = coop_mat;
    stg.info.texture_descriptors.push_back({1, 0});
    stg.info.image_descriptors.push_back({1, 0});
    p.stages.push_back(stg);
    return p;
}
static void dispatch_gameplay_route(const NvnState& s, const Program& p, bool use_stub) {
    g_active_state = const_cast<NvnState*>(&s);
    g_dw.imgs.clear();
    g_dw.imgs.push_back({(VkSampler)(uintptr_t)1, (VkImageView)(uintptr_t)101, VK_IMAGE_LAYOUT_GENERAL});
    g_dw.imgs.push_back({VK_NULL_HANDLE, (VkImageView)(uintptr_t)201, VK_IMAGE_LAYOUT_GENERAL});
    if (use_stub) {
        // Mirrors vk_draw.cpp::dispatch upscale_stub branch
        const bool rejected_taken = (temporal_wanted() || temporal_spatial() || fsr3_inputs::wanted()) &&
                                    (fsr3_upscale(nullptr, p.key, false, s.in_tex, (VkImageView)(uintptr_t)101,
                                                  s.out_tex, (VkImageView)(uintptr_t)201, 0) ||
                                     ((temporal_wanted() || temporal_spatial() || temporal_fg_inputs()) &&
                                      temporal_upscale(nullptr, p.key, false, s.in_tex, (VkImageView)(uintptr_t)101,
                                                       s.out_tex, (VkImageView)(uintptr_t)201, 0)));
        (void)rejected_taken;
#ifdef HAS_SCENE_UPSCALE_HELPER
        if (s.in_tex && s.out_tex && s.in_tex->format == s.out_tex->format && framegen_on())
            temporal_note_scene_upscale(gameplay_network(p.key), s.in_tex, s.out_tex, 0);
#endif
        return;
    }
    // Mirrors vk_draw.cpp::dispatch translated path: scene_upscale_at -> fsr3_stand_in -> temporal_stand_in -> taau_stand_in -> native
#ifdef HAS_SCENE_UPSCALE_AT
    scene_upscale_at(s, p);
#endif
    if (fsr3_stand_in(nullptr, s, p)) return;
    if (temporal_stand_in(nullptr, s, p)) return;
    if (taau_stand_in(nullptr, s, p)) return;
    // Native game network dispatch runs here.
}
static void run_2d_matrix() {
    struct UpCfg { const char* name; int row; bool fsr3_chain; };
    const UpCfg upscalers[] = {
        {"Off", ur::OFF, true},
        {"Game's own", ur::GAME, true},
        {"FSR 3.1 (chain)", ur::FSR3, true},
        {"FSR 3.1 (off-chain)", ur::FSR3, false},
        {"FSR 4", ur::FSR4, true},
        {"DLSS", ur::DLSS, true},
    };
    const char* makers[] = {"DLSS FG", "FSR 3.1 FI", "Built-in FG", "FSR 4 FG"};
    const int modes[] = {1, 2}; // Auto, 2x
    char buf[160];
    for (int mk = 0; mk < 4; ++mk) {
        for (const auto& up : upscalers) {
            for (int fg_mode : modes) {
                std::snprintf(buf, sizeof buf, "2D|%s|%s|%s", makers[mk], up.name, fg_mode == 1 ? "Auto" : "2x");
                g_ctx = buf;
                reset_all(up.row, up.fsr3_chain, fg_mode, mk);
                ++g_frame_no;
                // No 3D gameplay upscale ran this frame -> 2D menu / loading screen.
                EXPECT(!temporal_scene_now());
                const bool ok = record_one_present();
                EXPECT(ok);
                EXPECT(fg.recorded->made == 0);
                EXPECT(g_fsr3fi_calls == 0 && g_fsr4_calls == 0);
                EXPECT(g_flow_dispatches == 0 && g_synth_dispatches == 0);
                if (fg_mode == 1) {
                    EXPECT(fg.recorded->shown == 1 && fg.recorded->game[0]);
                    EXPECT(g_auto_slots_calls == 0);
                    EXPECT(g_last_maker == FgMaker::None);
                } else {
                    const bool expect_dlss_paused = (mk == 0) && temporal_wanted();
                    EXPECT(g_last_maker == (expect_dlss_paused ? FgMaker::DlssPaused : FgMaker::None));
                }
            }
        }
    }
}
static void run_3d_gameplay_matrix() {
    struct UpCfg { const char* name; int row; bool fsr3_chain; bool taau; bool stub; bool known; bool rgba16f; };
    const UpCfg routes[] = {
        {"Off (known)", ur::OFF, true, false, false, true, false},
        {"Off (fixed-share)", ur::OFF, true, false, false, false, false},
        {"Off (RGBA16F)", ur::OFF, true, false, false, false, true},
        {"Game's own (native known)", ur::GAME, true, false, false, true, false},
        {"Game's own (native fixed-share)", ur::GAME, true, false, false, false, false},
        {"Game's own (native RGBA16F)", ur::GAME, true, false, false, false, true},
        {"Game's own (taau_stand_in)", ur::GAME, true, true, false, true, false},
        {"Game's own (upscale_stub known)", ur::GAME, true, false, true, true, false},
        {"Game's own (upscale_stub fixed-share)", ur::GAME, true, false, true, false, false},
        {"Game's own (upscale_stub RGBA16F)", ur::GAME, true, false, true, true, true},
        {"FSR 3.1 (on-chain)", ur::FSR3, true, false, false, true, false},
        {"FSR 3.1 (off-chain known)", ur::FSR3, false, false, false, true, false},
        {"FSR 3.1 (off-chain fixed-share)", ur::FSR3, false, false, false, false, false},
        {"FSR 4 (known)", ur::FSR4, true, false, false, true, false},
        {"FSR 4 (fixed-share)", ur::FSR4, true, false, false, false, false},
        {"DLSS (known)", ur::DLSS, true, false, false, true, false},
        {"DLSS (fixed-share)", ur::DLSS, true, false, false, false, false},
    };
    const char* makers[] = {"DLSS FG", "FSR 3.1 FI", "Built-in FG", "FSR 4 FG"};
    const int modes[] = {1, 2}; // Auto, 2x
    char buf[192];
    for (int mk = 0; mk < 4; ++mk) {
        for (const auto& rt : routes) {
            for (int fg_mode : modes) {
                std::snprintf(buf, sizeof buf, "3D|%s|%s|%s", makers[mk], rt.name, fg_mode == 1 ? "Auto" : "2x");
                g_ctx = buf;
                reset_all(rt.row, rt.fsr3_chain, fg_mode, mk, rt.rgba16f);
                g_taau_active = rt.taau;
                const VkFormat fmt = rt.rgba16f ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_B10G11R11_UFLOAT_PACK32;
                Texture in_tex{(VkImage)(uintptr_t)10, fmt, 1280, 720};
                Texture out_tex{(VkImage)(uintptr_t)11, fmt, 1920, 1080};
                Texture depth_tex{(VkImage)(uintptr_t)12, VK_FORMAT_D32_SFLOAT, 1280, 720};
                depth_tex.aspect = VK_IMAGE_ASPECT_DEPTH_BIT;
                NvnState ns{&in_tex, &out_tex, 0};
                const uint64_t key = rt.known ? 0xfd029a317a9a4b94ull : 0x6676619641320ba7ull;
                Program prog = make_upscale_prog(key, !rt.known);
                // Frame 1 seeds out_w/out_h (for !known fixed-share routes) just as real gameplay does; Frame 2 has full camera.
                for (int step = 0; step < 2; ++step) {
                    ++g_frame_no;
                    g_dlss_fg_inputs_ready = 0;
                    set_valid_camera_ubo(in_tex.width, in_tex.height);
                    temporal_note_scene_draw(&in_tex, in_tex.width, in_tex.height, &depth_tex, 0x1000, 0x230);
                    dispatch_gameplay_route(ns, prog, rt.stub);
                }
                EXPECT(temporal_scene_now());
                if (rt.row == ur::FSR3 && !rt.fsr3_chain) EXPECT(fsr3::upscale_calls > 0 && g_draw_engine_calls == 0);
                else if (rt.row == ur::OFF) EXPECT(g_stretch_calls > 0);
                else if (rt.taau) EXPECT(g_taau_calls > 0);
                else if (temporal_wanted()) EXPECT(g_draw_engine_calls > 0);
                // (Auto FSR 4 FG requires 2 consecutive 2:1 midpoint frames before entering)
                if (mk == 3 && fg_mode == 1) EXPECT(record_one_present() && fg.recorded->made >= 1);
                const bool ok = record_one_present();
                EXPECT(ok);
                EXPECT(fg.recorded->made >= 1);
                if (fg_mode == 1) {
                    if (mk == 3) EXPECT(g_last_maker == FgMaker::Fsr4 && g_fsr4_calls == 1);
                    else if (mk == 1) EXPECT(g_last_maker == FgMaker::Fsr3 && g_fsr3fi_calls == 1);
                    else EXPECT(g_last_maker == FgMaker::BuiltIn && g_flow_dispatches > 0 && g_synth_dispatches > 0);
                } else {
                    if (mk == 0 && temporal_wanted()) EXPECT(g_last_maker == FgMaker::Dlss);
                    else if (mk == 3) EXPECT(g_last_maker == FgMaker::Fsr4 && g_fsr4_calls == 1);
                    else if (mk == 1) EXPECT(g_last_maker == FgMaker::Fsr3 && g_fsr3fi_calls == 1);
                    else EXPECT(g_last_maker == FgMaker::BuiltIn && g_flow_dispatches > 0 && g_synth_dispatches > 0);
                }
            }
        }
    }
}
static void run_negative_and_transition_checks() {
    // 1. Pause-menu 3D equipment subscreen: small 3D model RT (256x256, 320x320) on 1920x1080 output MUST be ignored.
    g_ctx = "neg|pause-equipment-3d-model";
    reset_all(ur::GAME, true, 2, 2);
    g_ts.out_w.store(1920, std::memory_order_relaxed);
    g_ts.out_h.store(1080, std::memory_order_relaxed);
    ++g_frame_no;
    for (uint32_t sz : {256u, 320u}) {
        Texture link_col{(VkImage)(uintptr_t)20, VK_FORMAT_B10G11R11_UFLOAT_PACK32, sz, sz};
        Texture link_dep{(VkImage)(uintptr_t)21, VK_FORMAT_D32_SFLOAT, sz, sz};
        link_dep.aspect = VK_IMAGE_ASPECT_DEPTH_BIT;
        set_valid_camera_ubo(sz, sz);
        temporal_note_scene_draw(&link_col, sz, sz, &link_dep, 0x2000, 0x230);
    }
    EXPECT(!g_ts.cam.valid && !g_ts.world_cam.valid);
    EXPECT(!temporal_scene_now());
    EXPECT(record_one_present() && fg.recorded->made == 0 && g_flow_dispatches == 0);
    // 2. upscale_stub movie (RGBA8 -> RGBA8) and non-scene B10G11R11 without camera MUST NOT stamp.
#ifdef HAS_SCENE_UPSCALE_HELPER
    g_ctx = "neg|upscale-stub-movie-rgba8";
    reset_all(ur::GAME, true, 2, 2);
    ++g_frame_no;
    Texture mov_in{(VkImage)(uintptr_t)30, VK_FORMAT_R8G8B8A8_UNORM, 1280, 720};
    Texture mov_out{(VkImage)(uintptr_t)31, VK_FORMAT_R8G8B8A8_UNORM, 1920, 1080};
    EXPECT(!temporal_note_scene_upscale(false, &mov_in, &mov_out, 0));
    EXPECT(!temporal_scene_now());
    g_ctx = "neg|non-scene-compute-no-camera";
    Texture non_in{(VkImage)(uintptr_t)32, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1280, 720};
    Texture non_out{(VkImage)(uintptr_t)33, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1920, 1080};
    EXPECT(!temporal_note_scene_upscale(false, &non_in, &non_out, 0));
    EXPECT(!temporal_scene_now());
#endif
    // 3. 3D -> 2D -> 3D transition for Built-in FG, FSR 3.1 FI, and DLSS FG (Auto and 2x):
    //    - 2 consecutive 2D frames hold cleanly (DLSS FG keeps DlssPaused across both frames)
    //    - Frame T+1 (first 3D frame after 2D) does NOT blend the 2D menu into 3D (made == 0, zero Built-in flow/synth,
    //      AutoGuard/auto_slots skipped, FSR 3.1 FI primed with count == 0)
    //    - Frame T+2 (second 3D frame) resumes full 3D->3D interpolation (made >= 1)
    for (int mk : {0, 1, 2}) {
        for (int fg_mode : {1, 2}) {
            const int up_row = (mk == 0) ? ur::DLSS : ur::GAME;
            g_ctx = mk == 0 ? (fg_mode == 1 ? "trans|DLSS|Auto" : "trans|DLSS|2x")
                  : mk == 1 ? (fg_mode == 1 ? "trans|FSR3FI|Auto" : "trans|FSR3FI|2x")
                            : (fg_mode == 1 ? "trans|BuiltIn|Auto" : "trans|BuiltIn|2x");
            reset_all(up_row, true, fg_mode, mk);
            Texture in_tex{(VkImage)(uintptr_t)10, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1280, 720};
            Texture out_tex{(VkImage)(uintptr_t)11, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1920, 1080};
            NvnState ns{&in_tex, &out_tex, 0};
            Program prog = make_upscale_prog(0xfd029a317a9a4b94ull, false);
            // Active 3D gameplay
            ++g_frame_no;
            dispatch_gameplay_route(ns, prog, false);
            EXPECT(temporal_scene_now());
            EXPECT(record_one_present() && fg.recorded->made >= 1);
            // Enter 2D menu/load: 2 consecutive 2D frames -> FG pauses on both, zero FI/flow/synth, DlssPaused stays stable
            g_frame_no += 3;
            g_dlss_fg_inputs_ready = 0;
            for (int f2d = 0; f2d < 2; ++f2d) {
                if (f2d) ++g_frame_no;
                const int fi_before = g_fsr3fi_calls, flow_before = g_flow_dispatches, synth_before = g_synth_dispatches;
                const int slots_before = g_auto_slots_calls;
                EXPECT(!temporal_scene_now());
                EXPECT(record_one_present() && fg.recorded->made == 0);
                EXPECT(g_fsr3fi_calls == fi_before && g_flow_dispatches == flow_before && g_synth_dispatches == synth_before);
                EXPECT(g_auto_slots_calls == slots_before);
                if (mk == 0 && fg_mode == 2) EXPECT(g_last_maker == FgMaker::DlssPaused);
                else EXPECT(g_last_maker == FgMaker::None);
            }
            // Frame T+1 (first 3D frame after 2D): MUST NOT blend 2D menu into 3D frame T+1
            ++g_frame_no;
            g_dlss_fg_inputs_ready = 0;
            dispatch_gameplay_route(ns, prog, false);
            EXPECT(temporal_scene_now());
            const int prime_before = g_fsr3fi_prime_calls, interp_before = g_fsr3fi_interp_calls;
            const int flow_t1 = g_flow_dispatches, synth_t1 = g_synth_dispatches, slots_t1 = g_auto_slots_calls;
            EXPECT(record_one_present() && fg.recorded->made == 0);
            EXPECT(g_flow_dispatches == flow_t1 && g_synth_dispatches == synth_t1 && g_auto_slots_calls == slots_t1);
            if (mk == 1) {
                EXPECT(g_fsr3fi_prime_calls == prime_before + 1 && g_fsr3fi_interp_calls == interp_before);
            } else {
                EXPECT(g_fsr3fi_prime_calls == prime_before && g_fsr3fi_interp_calls == interp_before);
            }
            // Frame T+2 (second 3D frame): clean 3D->3D interpolation resumes for all makers
            ++g_frame_no;
            g_dlss_fg_inputs_ready = 0;
            dispatch_gameplay_route(ns, prog, false);
            EXPECT(temporal_scene_now());
            EXPECT(record_one_present() && fg.recorded->made >= 1);
            if (fg_mode == 1) {
                EXPECT(g_last_maker == (mk == 1 ? FgMaker::Fsr3 : FgMaker::BuiltIn));
            } else {
                EXPECT(g_last_maker == (mk == 0 ? FgMaker::Dlss : mk == 1 ? FgMaker::Fsr3 : FgMaker::BuiltIn));
            }
        }
    }
    // 4. Direct per-route stamp checks (isolated from scene_upscale_at):
    //    - fsr3_upscale (off-chain fixed-share frame 1 with out_w == 0 where scene_upscale_at cannot match s.cam yet)
    //    - temporal_upscale (mode == ur::GAME: Off spatial path)
    {
        g_ctx = "direct|fsr3_upscale-frame1-fixed-share";
        reset_all(ur::FSR3, false, 2, 1);
        ++g_frame_no;
        Texture in_t{(VkImage)(uintptr_t)40, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1280, 720};
        Texture out_t{(VkImage)(uintptr_t)41, VK_FORMAT_B10G11R11_UFLOAT_PACK32, 1920, 1080};
        fsr3_inputs::scene_match = true;
        EXPECT(fsr3_upscale(nullptr, 0x6676619641320ba7ull, false, &in_t, (VkImageView)(uintptr_t)101,
                           &out_t, (VkImageView)(uintptr_t)201, 0));
        EXPECT(temporal_scene_now());
        g_ctx = "direct|temporal_upscale-off-known";
        reset_all(ur::OFF, true, 2, 2);
        ++g_frame_no;
        EXPECT(temporal_upscale(nullptr, 0xfd029a317a9a4b94ull, true, &in_t, (VkImageView)(uintptr_t)101,
                               &out_t, (VkImageView)(uintptr_t)201, 0));
        EXPECT(temporal_scene_now());
    }
}
} // namespace mkwvk

TEST_CASE("frame generation holds on 2D menus and loads for every maker and mode, and runs on every 3D route") {
    mkwvk::run_2d_matrix();
    mkwvk::run_3d_gameplay_matrix();
    mkwvk::run_negative_and_transition_checks();
    CHECK(g_failures == 0);
}
