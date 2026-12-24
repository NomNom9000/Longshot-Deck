// DLSS Frame Generation is given the picture from before the HUD (#1075): the game draws its HUD into the picture after its
// gameplay upscale, so DLSS-G moved the hearts, the minimap and the prompts with the scene. framegen_hud_before, hud_source
// and framegen_record (vk_framegen.cpp) and dlss_fg_frames (vk_dlss.cpp) run together over spies for Vulkan and NGX: NGX is
// given pHudless, the mask pass's HUD-less output at the back buffer's size and format, only from this present's copy; in
// Native HDR encoded as the HDR10 output; not with RX_VK_DLSS_FG_HUDLESS=0; with RX_VK_DLSS_FG_UIR=1 the HUD alone as pUI;
// under Streamline (vk_dlssg.cpp) the HUD-less picture made in the swapchain image's form, none without a copy since, under
// the menu, with a mod's output effect or RX_VK_DLSSG_HUDLESS=0. Each mode a process of its own (switches read once).
#include "gpu/vk/thread_stack.h"   // (a cut of the renderer uses it)
#include "settings_stand_in.h"
#include "self_run.h"
#include "std_all.h"
#include <cfloat>
#include <climits>
#include <condition_variable>
#include <initializer_list>
#include <utility>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>
#include "vk_present_rect.h"
#include "framegen_auto.h"   // (the Auto Visual FPS target and overload guard, which framegen_record reads)
#include "framegen_route.h"  // (maker-routing boundary for HUD-less and heavy-maker checks)
using namespace mkwvk;
int64_t gpu_time_ns() { return 0; }   // (vk_replay.cpp's: no timed recordings here)
int framegen_target_row() { return 0; }   // (the Visual FPS target: the game's frame_generation_target, Auto)
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
#define FX_CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit(1); } } while (0)
// (a failure that says what a player sees)
#define EXPECT(x, why) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n  (%s)\n", __LINE__, why, #x); \
                                         std::exit(1); } } while (0)
struct { int framegen = 2, framegen_by = 0, hdr = 0; } opts;   // (framegen_by 0: DLSS FG; the paper white: hdr_paper_white)
struct { bool hdr = false; std::mutex present_mu; VkDevice device = VK_NULL_HANDLE; } dev;
void logf(const char*, ...) {}
int env_switch(const char* name) {   // (vk_dlss.cpp's: -1 unset)
    const char* e = std::getenv(name);
    return e && *e ? std::atoi(e) : -1;
}
uint64_t next_handle = 0x1000;
template <class T> T handle() { return (T)(uintptr_t)(next_handle += 0x10); }
#include "cut/hl_fg_skip.inc"
;
#include "cut/hl_dlss_fg_hud.inc"
;
using NVSDK_NGX_Result = int;
constexpr NVSDK_NGX_Result NGX_OK = 1;
#define NVSDK_NGX_FAILED(r) ((r) != NGX_OK)
struct NVSDK_NGX_Parameter { std::map<std::string, unsigned long long> ui; };
struct NVSDK_NGX_Handle { int id; };
struct NVSDK_NGX_Resource_VK {
    VkImageView view = VK_NULL_HANDLE;
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t w = 0, h = 0;
    bool rw = false;
    VkBuffer buffer = VK_NULL_HANDLE;
};
NVSDK_NGX_Resource_VK NVSDK_NGX_Create_ImageView_Resource_VK(VkImageView view, VkImage image, VkImageSubresourceRange,
                                                             VkFormat format, unsigned w, unsigned h, bool rw) {
    NVSDK_NGX_Resource_VK r;
    r.view = view, r.image = image, r.format = format, r.w = w, r.h = h, r.rw = rw;
    return r;
}
NVSDK_NGX_Resource_VK NVSDK_NGX_Create_Buffer_Resource_VK(VkBuffer buffer, unsigned, bool rw) {
    NVSDK_NGX_Resource_VK r;
    r.buffer = buffer, r.rw = rw;
    return r;
}
struct NVSDK_NGX_DLSSG_Create_Params {
    unsigned int Width, Height, NativeBackbufferFormat, RenderWidth, RenderHeight;
    bool DynamicResolutionScaling;
};
struct NVSDK_NGX_DLSSG_Opt_Eval_Params {
    unsigned int multiFrameCount = 1, multiFrameIndex = 1;
    float cameraViewToClip[4][4], clipToCameraView[4][4], clipToLensClip[4][4], clipToPrevClip[4][4], prevClipToClip[4][4];
    float jitterOffset[2], mvecScale[2], cameraPinholeOffset[2], cameraPos[3], cameraUp[3], cameraRight[3], cameraFwd[3];
    float cameraNear, cameraFar, cameraFOV, cameraAspectRatio, motionVectorsInvalidValue;
    bool depthInverted, cameraMotionIncluded, reset, automodeOverrideReset, notRenderingGameFrames, orthoProjection,
        motionVectorsDilated, menuDetectionEnabled, colorBuffersHDR;
};
struct NVSDK_NGX_VK_DLSSG_Eval_Params {
    NVSDK_NGX_Resource_VK* pBackbuffer;
    NVSDK_NGX_Resource_VK* pDepth;
    NVSDK_NGX_Resource_VK* pMVecs;
    NVSDK_NGX_Resource_VK* pHudless;
    NVSDK_NGX_Resource_VK* pUI;
    NVSDK_NGX_Resource_VK* pUIAlpha;
    NVSDK_NGX_Resource_VK* pBidirectionalDistortionField;
    NVSDK_NGX_Resource_VK* pOutputInterpFrame;
    NVSDK_NGX_Resource_VK* pOutputRealFrame;
    NVSDK_NGX_Resource_VK* pOutputDisableInterpolation;
};
#define NVSDK_NGX_DLSSG_Parameter_Width "DLSSG.Width"
#define NVSDK_NGX_DLSSG_Parameter_Height "DLSSG.Height"
#define NVSDK_NGX_DLSSG_Parameter_InternalWidth "DLSSG.InternalWidth"
#define NVSDK_NGX_DLSSG_Parameter_InternalHeight "DLSSG.InternalHeight"
#define NVSDK_NGX_DLSSG_Parameter_DynamicResolution "DLSSG.DynamicResolution"
#define NVSDK_NGX_DLSSG_Parameter_BackbufferFrameID "DLSSG.BackbufferFrameID"
#define NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled "DLSSG.UserInterfaceRecompositionEnabled"
void NVSDK_NGX_Parameter_SetUI(NVSDK_NGX_Parameter* p, const char* name, unsigned v) { p->ui[name] = v; }
void NVSDK_NGX_Parameter_SetULL(NVSDK_NGX_Parameter* p, const char* name, unsigned long long v) { p->ui[name] = v; }
// (what NGX was asked: each feature made, with the parameters it was made with; each frame evaluated, with its inputs)
struct Made { unsigned w, h, format; std::map<std::string, unsigned long long> params; };
std::vector<Made> made_features;
struct Eval { NVSDK_NGX_Resource_VK back, hudless, ui, ui_alpha; bool has_hudless, has_ui, has_ui_alpha; uint64_t sequence; };
std::vector<Eval> evals;
NVSDK_NGX_Handle feature_store{1};
NVSDK_NGX_Result NGX_VK_CREATE_DLSSG(VkCommandBuffer, unsigned, unsigned, NVSDK_NGX_Handle** out, NVSDK_NGX_Parameter* p,
                                     NVSDK_NGX_DLSSG_Create_Params* cp) {
    made_features.push_back({cp->Width, cp->Height, cp->NativeBackbufferFormat, p->ui});
    *out = &feature_store;
    return NGX_OK;
}
NVSDK_NGX_Result NGX_VK_EVALUATE_DLSSG(VkCommandBuffer, NVSDK_NGX_Handle*, NVSDK_NGX_Parameter* p,
                                       NVSDK_NGX_VK_DLSSG_Eval_Params* ep, NVSDK_NGX_DLSSG_Opt_Eval_Params*) {
    FX_CHECK(ep->pBackbuffer && ep->pOutputInterpFrame);
    Eval e{*ep->pBackbuffer, {}, {}, {}, ep->pHudless != nullptr, ep->pUI != nullptr, ep->pUIAlpha != nullptr,
           p->ui[NVSDK_NGX_DLSSG_Parameter_BackbufferFrameID]};
    if (ep->pHudless) e.hudless = *ep->pHudless;
    if (ep->pUI) e.ui = *ep->pUI;
    if (ep->pUIAlpha) e.ui_alpha = *ep->pUIAlpha;
    evals.push_back(e);
    return NGX_OK;
}
namespace mkwvk::rec { enum Boundary { B_DIRECT }; inline void boundary(Boundary) {} }
inline void note_other_work() {}
enum DlssWhy { DLSS_OK, DLSS_NOT_BUILT };
DlssWhy dlss_why() { return DLSS_OK; }
bool dlssg_active() { return false; }   // (NVIDIA Streamline not making the frames: NGX's DLSS-G is)
bool temporal_wanted() { return true; }   // (DLSS or DLAA on the Upscaler row)
constexpr int kFgRefusalsOff = 3;
constexpr const char* kFgRuntime = "nvngx_dlssg.dll";
// (host-visible buffers, NGX's hint ring's: memory of their own, by their handle)
std::map<VkBuffer, std::vector<uint8_t>> buffers;
bool create_buffer_cached(uint64_t size, VkBufferUsageFlags, VkBuffer& b, VmaAllocation&, void** mapped, bool = false) {
    b = handle<VkBuffer>();
    auto& m = buffers[b];
    m.assign(size, 0);
    *mapped = m.data();
    return true;
}
void invalidate_mapped(VmaAllocation, uint64_t) {}
void vkCmdFillBuffer(VkCommandBuffer, VkBuffer, VkDeviceSize, VkDeviceSize, uint32_t) {}
std::atomic<int> fg_skip{0};
std::atomic<unsigned> fg_skip_most{0};
#include "cut/hl_dlss_state.inc"
NVSDK_NGX_Parameter params_store;
bool fg_start(Fg& g) {
    g.tried = g.ok = true, g.most = 3, g.params = &params_store;
    g.most_known.store(3), g.answered.store(true);
    return true;
}
int releases = 0;
void fg_release(Fg& g) { g.feature = nullptr, g.held = false, g.fw = g.fh = 0, releases++; }
void fg_barrier(VkCommandBuffer) {}
void fg_put(float out[4][4], const float* m) { std::memcpy(out, m, 16 * sizeof(float)); }
#include "cut/hl_dlss_frames.inc"
#include "cut/hl_fg_structs.inc"
[[maybe_unused]] constexpr uint32_t FG_HUD_COMP_SPV[] = {0};
[[maybe_unused]] constexpr uint32_t FG_HUD_PQ_COMP_SPV[] = {5};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_COMP_SPV[] = {1};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_COMP_SPV[] = {2};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_RGBA8_COMP_SPV[] = {3};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_RGBA8_COMP_SPV[] = {4};
[[maybe_unused]] constexpr uint32_t FG_HUD_UI_COMP_SPV[] = {6};
[[maybe_unused]] constexpr uint32_t FG_HUDLESS_PQ_COMP_SPV[] = {7};
#define BUILTIN_SPV_ARGS(words) words, sizeof words
struct Texture {   // (vk_texture.h's, the fields framegen_hud_before reads)
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkImageType type = VK_IMAGE_TYPE_2D;
    uint32_t width = 1, height = 1, levels = 1, layers = 1;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
    uint64_t gpu = 0;
};
bool make_pipe(Pipe& p, const uint32_t*, size_t, std::initializer_list<VkDescriptorType>, uint32_t,
               const VkSpecializationInfo* = nullptr) {
    p.pipe = handle<VkPipeline>(), p.layout = handle<VkPipelineLayout>(), p.set = handle<VkDescriptorSetLayout>();
    return true;
}
// (every image made: its size and format, by its view)
struct Made_img { VkImage image; VkImageView view; uint32_t w, h; VkFormat format; };
std::vector<Made_img> images;
bool make_img(Img& i, uint32_t w, uint32_t h, VkFormat f, VkImageUsageFlags) {
    i.image = handle<VkImage>(), i.view = handle<VkImageView>();
    images.push_back({i.image, i.view, w, h, f});
    return true;
}
const Made_img* image_of(VkImageView v) {
    for (const auto& m : images)
        if (m.view == v) return &m;
    return nullptr;
}
void drop_img(Img& i) { i = {}; }
void drop_pipe(Pipe& p) { p = {}; }
void to_general(VkCommandBuffer, VkImage) {}
void full_barrier(VkCommandBuffer) {}
// (the copies: from what, into what)
struct Copy { VkImage src, dst; };
std::vector<Copy> copies;
void vkCmdCopyImage(VkCommandBuffer, VkImage src, VkImageLayout, VkImage dst, VkImageLayout, uint32_t n, const VkImageCopy*) {
    FX_CHECK(n == 1);
    copies.push_back({src, dst});
}
// (the passes: the pipeline, the bindings, the push constants)
struct Pass { const Pipe* pipe; std::vector<VkImageView> views; int32_t pc[8]; uint32_t w, h; };
std::vector<Pass> passes;
void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>> bindings, uint32_t w,
          uint32_t h, const void* push = nullptr, uint32_t push_bytes = 0) {
    Pass r{&p, {}, {}, w, h};
    for (const auto& b : bindings) r.views.push_back(b.first);
    FX_CHECK(push_bytes <= sizeof r.pc);
    if (push) std::memcpy(r.pc, push, push_bytes);
    passes.push_back(r);
}
uint64_t frame_no = 100;
uint64_t texture_frame_no() { return frame_no; }
std::vector<std::pair<uint64_t, const Texture*>> alive;
bool texture_alive(uint64_t gpu, const Texture* t, VkImage image) {
    for (const auto& [g, a] : alive)
        if (g == gpu && a == t) return t->image == image;
    return false;
}
uint64_t vk_retirement_value() { return 1; }
uint64_t vk_timeline_completed() { return 1; }
bool fg_on = true;   // (false: NVIDIA Streamline makes the frames, and this file's frame generation is off)
bool framegen_on() { return fg_on; }
int framegen_running() { return opts.framegen; }
// (the multiplier as it runs: the row's, stopped at DLSS FG's most + 1; 0 while Streamline makes the frames)
int fg_now = 2;
int framegen_now() { return fg_now; }
// (vk_dlss.cpp dlss_fg_most: its runtime's most while DLSS-G makes the frames, 0 when it does not, or before NGX answers)
int fg_most = 3;
int dlss_fg_most() { return fg_most; }
namespace fsr3fi {
bool wanted = true;   // (DLSS FG on the row: FSR 3.1 is asked too, for the sets DLSS-G does not make)
uint32_t frames_wanted() { return wanted ? 1u : 0u; }
}
namespace fsr3_inputs {
struct Frame {};
bool take(Frame&) { return false; }
}
bool fsr4_wanted = false;
bool fsr4_fg_wanted() { return fsr4_wanted; }
bool dlss_fg_forced() { return false; }
bool fsr4_fg_forced() { return false; }
int fsr4_calls = 0;
bool fsr4_fg_run(VkCommandBuffer, const fsr3_inputs::Frame&, int, Img&, uint32_t, uint32_t, VkFormat, int, bool, bool,
                 uint64_t, bool* took = nullptr) {
    if (took) *took = false;
    return ++fsr4_calls, false;
}
int fsr_calls = 0;
int fsr3fi_frames(VkCommandBuffer, OutSet&, int, uint32_t, uint32_t, uint64_t, bool, const float*, const int*, int,
                  const fsr3_inputs::Frame* = nullptr) {
    return ++fsr_calls, 0;
}
int64_t clock_ns = 1000000000;
int64_t now_ns() { return clock_ns; }
bool init() { return true; }
bool init_pq_framegen() { return true; }
void drain_framegen_sets() {}
bool ensure_size(VkCommandBuffer, uint32_t, uint32_t, VkFormat format) {
    fg.mult = framegen_now(), fg.color_format = format;
    return true;
}
void display_main() { std::abort(); }   // (never started: thread_started is set)
bool env_value_off(const char* v) { return v && v[0] == '0'; }
int display_refresh_mhz() { return 60000; }
int auto_slots(int64_t, int64_t, int64_t, int64_t&, float*, int64_t*, int) { return 0; }
uint64_t reflex_frame() { return 0; }
uint64_t antilag_frame() { return 0; }
enum class FgMaker { None, BuiltIn, Dlss, Fsr3, DlssPaused, Fsr4 };
FgMaker last_maker = FgMaker::None;
void note_maker(FgMaker m) { last_maker = m; }
bool dlss_fg_holds() { return false; }
bool fg_holds() { return false; }
// (NVIDIA Streamline's DLSS-G, vk_dlssg.cpp: dlssg_making 1 while it makes the frames, 2 paused, 0 not asked; and its
// RX_VK_DLSSG_HUDLESS, read once as there)
int sl_making = 0;
int dlssg_making() { return sl_making; }
bool menu_open = false;   // (the Insert menu: DLSS-G off under it)
bool ui_modal() { return menu_open; }
bool dlssg_hudless_wanted() {
    static const bool on = env_switch("RX_VK_DLSSG_HUDLESS") != 0;
    return on;
}
[[maybe_unused]] constexpr uint32_t FG_COPY_COMP_SPV[] = {8};
#ifndef MKWVK_FX_STAGE_SDR
#define MKWVK_FX_STAGE_SDR 1
#define MKWVK_FX_STAGE_NITS 2
#endif
bool fx_on = false;   // (a mod's output effect on the picture: the CRT filter's, Colour vision's)
bool fx_output_any(int, int) { return fx_on; }
int fx_present(bool pq) { return pq ? 2 : dev.hdr ? 1 : 0; }
VkResult vkCreateSampler(VkDevice, const VkSamplerCreateInfo*, const VkAllocationCallbacks*, VkSampler* s) {
    *s = handle<VkSampler>();
    return VK_SUCCESS;
}
// (the present's passes into the swapchain image's form, vk_framegen.cpp framegen_scale and framegen_hdr: what each read, at
// what size, and its output)
struct Taken { VkImageView src; uint32_t sw, sh, dw, dh; bool pq; VkImage out; VkImageView out_view; };
std::vector<Taken> scales, hdrs;
bool scale_on = true;   // (the window's scale pass runs: a filter, the sides, a shrink)
VkImageView scaled_view = VK_NULL_HANDLE;
VkImage framegen_scale(VkCommandBuffer, VkImageView src, VkImage, uint32_t sw, uint32_t sh, const int*, uint32_t dw,
                       uint32_t dh, bool pq) {
    if (!scale_on) return VK_NULL_HANDLE;
    scales.push_back({src, sw, sh, dw, dh, pq, handle<VkImage>(), handle<VkImageView>()});
    scaled_view = scales.back().out_view;
    return scales.back().out;
}
VkImageView framegen_scaled_view() { return scaled_view; }
VkImage framegen_hdr(VkCommandBuffer, VkImageView src, uint32_t sw, uint32_t sh, const int*, uint32_t dw, uint32_t dh,
                     bool pq) {
    hdrs.push_back({src, sw, sh, dw, dh, pq, handle<VkImage>(), handle<VkImageView>()});
    return hdrs.back().out;
}
struct Blit { VkImage src, dst; VkImageBlit b; };
std::vector<Blit> blits;
void vkCmdBlitImage(VkCommandBuffer, VkImage src, VkImageLayout, VkImage dst, VkImageLayout, uint32_t n, const VkImageBlit* b,
                    VkFilter) {
    FX_CHECK(n == 1);
    blits.push_back({src, dst, *b});
}
std::vector<VkImage> clears;
void vkCmdClearColorImage(VkCommandBuffer, VkImage image, VkImageLayout, const VkClearColorValue*, uint32_t,
                          const VkImageSubresourceRange*) {
    clears.push_back(image);
}
#include "cut/hl_fg_gate.inc"
#include "cut/hl_fg_hud_state.inc"
#include "cut/hl_fg_hud.inc"
#include "cut/hl_fg_record.inc"
const VkCommandBuffer cmd = (VkCommandBuffer)(uintptr_t)1;
const VkImageView src = (VkImageView)(uintptr_t)0x9;   // (the window's picture the present scales from)
Texture picture;   // (the gameplay upscale's output, 2560x1440: the presented picture's size)

// (one present: the gameplay upscale's picture copied first unless with_copy is false (a menu, a movie), then the present;
// DLSS-G's inputs for it taken (vk_temporal.cpp dlss_fg_inputs); the three sets free again, no display thread here)
bool present(bool with_copy = true, bool pq = false) {
    if (with_copy) framegen_hud_before(cmd, &picture, 0);
    fgs().inputs++;
    clock_ns += 16666667;
    frame_no++;
    const bool ok = framegen_record(cmd, src, 2560, 1440, nullptr, pq, 0, 0);
    for (auto& set : fg.sets) set.busy = false;
    return ok;
}
// (the mask pass of the last present: hud_source's, its fifth binding the HUD-less copy)
const Pass* last_mask() {
    for (auto it = passes.rbegin(); it != passes.rend(); ++it)
        if (it->pipe == &hud.mask || it->pipe == &hud.mask_pq) return &*it;
    return nullptr;
}
const Pass* last_of(const Pipe& p) {
    for (auto it = passes.rbegin(); it != passes.rend(); ++it)
        if (it->pipe == &p) return &*it;
    return nullptr;
}
// (the UI pass's pipeline, where the source has one: main has none, and fails before it is asked for)
template <class H> const Pass* last_ui(H& h) {
    if constexpr (requires { h.ui_pipe; }) return last_of(h.ui_pipe);
    else return nullptr;
}
// (Native HDR's pass, the scene under the HUD encoded as the frame is: likewise)
template <class H> const Pass* last_pq(H& h) {
    if constexpr (requires { h.pq_pipe; }) return last_of(h.pq_pipe);
    else return nullptr;
}
// (the UI pass's pipeline or image not made (on: hud_ui makes none from then on), and back (off))
template <class H> void refuse_ui(H& h, bool on) {
    if constexpr (requires { h.ui_failed; }) h.ui_failed = on;
}
template <class G> void reset_uir_changes(G& g) {
    if constexpr (requires { g.uir_changes; }) g.uir_changes = 0;
}
template <class H> size_t ui_passes(H& h) {
    if constexpr (requires { h.ui_pipe; })
        return (size_t)std::count_if(passes.begin(), passes.end(), [&](const Pass& p) { return p.pipe == &h.ui_pipe; });
    else return 0;
}
bool uir_of(const Made& f) {
    const auto it = f.params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
    return it != f.params.end() && it->second != 0;
}
// (its pass's pipeline refused by the driver: hudless_pq makes none from then on; on false, made again)
template <class H> void refuse_pq(H& h, bool on = true) {
    if constexpr (requires { h.pq_failed; }) h.pq_failed = on;
}
// (hud_source of the frame at fg.frames[cur]: given as its view and format where the source takes the frame so)
template <class C> bool hud_source_at(C c, int cur, uint32_t sw, uint32_t sh, int x0, int y0, uint32_t w, uint32_t h,
                                      bool pq) {
    if constexpr (requires { hud_source(c, fg.frames[cur].view, fg.color_format, sw, sh, x0, y0, w, h, pq); })
        return hud_source(c, fg.frames[cur].view, fg.color_format, sw, sh, x0, y0, w, h, pq);
    else
        return hud_source(c, cur, sw, sh, x0, y0, w, h, pq);
}
// (Streamline's HUD-less picture of a present of the 2560x1440 picture into rect of a full_w x full_h swapchain image, where
// the source makes one: framegen_hudless_for_dlssg. Main has none: never made)
struct SlOut { bool made = false; VkImage image = VK_NULL_HANDLE; VkImageView view = VK_NULL_HANDLE; };
template <class C> SlOut sl_hudless(C c, bool pq, bool allow_scale, PresentRect rect, uint32_t full_w, uint32_t full_h,
                                    VkFormat full_format, VkImageView view = src, const int* crop = nullptr,
                                    uint32_t sw = 2560, uint32_t sh = 1440) {
    SlOut o;
    if constexpr (requires { framegen_hudless_for_dlssg(c, view, sw, sh, crop, pq, allow_scale, rect, full_w, full_h,
                                                        full_format, &o.image, &o.view); })
        o.made = framegen_hudless_for_dlssg(c, view, sw, sh, crop, pq, allow_scale, rect, full_w, full_h, full_format,
                                            &o.image, &o.view);
    return o;
}
float pc_float(const Pass* p, int i) {
    float f;
    std::memcpy(&f, &p->pc[i], sizeof f);
    return f;
}
static int run_case(const char* name) {
    mkwvk::test_settings().hdr_paper_white = 203;   // (the paper white the HUD-less copy is encoded at)
    const std::string mode = name;   // (default, off: RX_VK_DLSS_FG_HUDLESS=0, uir: _UIR=1)
    fg.thread_started = true;
    fg.frames[0] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    fg.frames[1] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    for (auto& set : fg.sets)
        for (Img& f : set.frame) f.image = handle<VkImage>(), f.view = handle<VkImageView>();
    Fg& g = fgs();
    g.depth = {handle<VkImage>(), nullptr, handle<VkImageView>(), 1280, 720, VK_FORMAT_R32_SFLOAT};
    g.motion = {handle<VkImage>(), nullptr, handle<VkImageView>(), 1280, 720, VK_FORMAT_R16G16_SFLOAT};
    g.rw = 1280, g.rh = 720;
    picture.image = handle<VkImage>(), picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    picture.width = 2560, picture.height = 1440, picture.gpu = 0x80000000;
    alive.push_back({picture.gpu, &picture});
    // (the first present: nothing to blend from, no set made; the second: DLSS-G makes the set's frame)
    FX_CHECK(present() && evals.empty());
    const int fsr_first = fsr_calls;   // (FSR 3.1 given the first present, its history alone: DLSS-G had nothing to blend)
    FX_CHECK(present() && evals.size() == 1 && last_maker == FgMaker::Dlss && fsr_calls == fsr_first);
    const Pass* mask = last_mask();
    FX_CHECK(made_features.size() == 1 && made_features[0].w == 2560 && made_features[0].h == 1440);
    FX_CHECK(made_features[0].format == VK_FORMAT_R8G8B8A8_UNORM);
    const auto uir = made_features[0].params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
    const bool uir_asked = uir != made_features[0].params.end() && uir->second != 0;
    const Eval& e = evals.back();
    FX_CHECK(e.back.image != VK_NULL_HANDLE && e.back.format == VK_FORMAT_R8G8B8A8_UNORM && e.back.w == 2560);
    if (mode == "off") {
        EXPECT(!e.has_hudless && !e.has_ui && !uir_asked,
               "RX_VK_DLSS_FG_HUDLESS=0 still gives DLSS-G a HUD-less picture or asks UI recomposition");
    } else {
        EXPECT(mask, "no HUD-less picture made this present with DLSS FG making the frames");
        EXPECT(e.has_hudless, "DLSS-G is given no HUD-less picture (pHudless) though hud_source made one this present: "
                              "DLSS-G can move the hearts, the minimap and the prompts with the scene (#1075)");
        EXPECT(e.hudless.view == mask->views[4] && e.hudless.image != e.back.image,
               "DLSS-G's HUD-less picture is not the mask pass's HUD-less copy");
        const Made_img* m = image_of(e.hudless.view);
        FX_CHECK(m && m->image == e.hudless.image);
        EXPECT(e.hudless.w == e.back.w && e.hudless.h == e.back.h && m->w == 2560 && m->h == 1440 &&
                   e.hudless.format == e.back.format && m->format == e.back.format && !e.hudless.rw,
               "DLSS-G's HUD-less picture is not the back buffer's size and format (NGX's HUDLess)");
        if (mode == "uir") {
            EXPECT(uir_asked, "RX_VK_DLSS_FG_UIR=1: NGX's UI recomposition is not asked at the feature's creation");
            EXPECT(e.has_ui && !e.has_ui_alpha, "RX_VK_DLSS_FG_UIR=1: DLSS-G is given no UI (the HUD alone, pUI)");
            const Pass* ui = last_ui(hud);
            FX_CHECK(ui && ui->views.size() == 5);
            EXPECT(e.ui.view == ui->views[4] && e.ui.w == 2560 && e.ui.h == 1440 &&
                       e.ui.format == VK_FORMAT_R8G8B8A8_UNORM && !e.ui.rw,
                   "DLSS-G's UI is not the UI pass's output at the back buffer's size, RGBA8");
            // (the UI pass reads this frame as presented, its HUD-less copy, the mask and the HUD layer)
            FX_CHECK(ui->views[0] == mask->views[0] && ui->views[1] == mask->views[4] && ui->views[2] == mask->views[3]);
            const Pass* fit = last_of(hud.fit_pipe_rgba8);
            FX_CHECK(fit && ui->views[3] == fit->views[5] && ui->pc[2] == 2);   // (SDR: the packed RGBA8 layer)
            FX_CHECK(ui->pc[0] == 2560 && ui->pc[1] == 1440 && ui->w == 2560 && ui->h == 1440);
            // (the UI pass's pipeline or image not made: the set is given the HUD-less picture by a feature made again
            // without UI recomposition, not by the one that wants the HUD alone with it (NGX); the HUD alone back: with it)
            refuse_ui(hud, true);
            size_t made = made_features.size();
            FX_CHECK(present());
            EXPECT(evals.back().has_hudless && !evals.back().has_ui && made_features.size() == made + 1 &&
                       !uir_of(made_features.back()),
                   "RX_VK_DLSS_FG_UIR=1, the UI pass failed: the HUD-less picture goes without the HUD alone to a "
                   "feature made with UI recomposition (NGX wants both)");
            refuse_ui(hud, false);
            FX_CHECK(present());
            EXPECT(evals.back().has_ui && uir_of(made_features.back()),
                   "RX_VK_DLSS_FG_UIR=1: UI recomposition not asked again once the HUD alone is back");
            // (the HUD alone coming and going: after kFgUirChangesOff features made again, UI recomposition stays off)
            for (int i = 0; i < 8; i++) {
                refuse_ui(hud, i % 2 == 0);
                FX_CHECK(present());
            }
            made = made_features.size();
            FX_CHECK(present() && present());
            EXPECT(made_features.size() == made && !uir_of(made_features.back()) && !evals.back().has_ui &&
                       evals.back().has_hudless,
                   "RX_VK_DLSS_FG_UIR=1: the HUD alone coming and going makes a feature again and again");
            reset_uir_changes(g);   // (the cap reached on purpose: the cases below with UI recomposition back)
        } else {
            EXPECT(!uir_asked && !e.has_ui && !e.has_ui_alpha,
                   "UI recomposition asked, or a UI given, without RX_VK_DLSS_FG_UIR=1");
        }
    }
    // (a present with no gameplay upscale since (a menu, a movie): no HUD-less picture, not last frame's)
    const size_t evals_before = evals.size();
    FX_CHECK(present(false) && evals.size() == evals_before + 1);
    EXPECT(!evals.back().has_hudless && !evals.back().has_ui, "a present with no copy since is given last frame's HUD-less picture");
    // (FSR 3.1 not asked (RX_VK_FSR_FG=0, a GPU it does not run on): the copies are made for DLSS-G itself)
    fsr3fi::wanted = false;
    const auto picture_copies = [] {
        return std::count_if(copies.begin(), copies.end(), [](const Copy& c) { return c.src == picture.image; });
    };
    const auto copies_before = picture_copies();
    FX_CHECK(present() && evals.size() == evals_before + 2);
    if (mode == "off") {
        EXPECT(picture_copies() == copies_before && !evals.back().has_hudless,
               "RX_VK_DLSS_FG_HUDLESS=0 still copies the picture for DLSS-G, or gives it a HUD-less picture");
    } else {
        EXPECT(evals.back().has_hudless && evals.back().hudless.view == last_mask()->views[4],
               "with AMD FSR 3.1 not asked, DLSS-G is given no HUD-less picture: the copies are made only for FSR 3.1");
    }
    // (the renderer's own Auto, or DLSS FG not making the sets (another maker, before NGX's answer), FSR 3.1 not asked:
    // nothing copied for anyone, as before)
    for (const auto& [now, most] : {std::pair{1, 3}, std::pair{2, 0}}) {
        fg_now = now, fg_most = most;
        const size_t c = copies.size(), p = passes.size();
        framegen_hud_before(cmd, &picture, 0);
        hud_source_at(cmd, 0, 2560, 1440, 0, 0, 2560, 1440, false);
        EXPECT(copies.size() == c && passes.size() == p,
               "the HUD copies are made with neither FSR 3.1 nor DLSS FG making the frames: memory and GPU time for none");
    }
    // (FSR 4 FG alone: HUD-less copy and layer are still made for FSR 4 FG with FSR 3.1 and DLSS FG off)
    fg_now = 2, fg_most = 0, fsr3fi::wanted = false, fsr4_wanted = true;
    {
        const size_t c = copies.size(), p = passes.size();
        framegen_hud_before(cmd, &picture, 0);
        EXPECT(hud_source_at(cmd, 0, 2560, 1440, 0, 0, 2560, 1440, false) && copies.size() > c && passes.size() > p &&
                   hud.layered,
               "with FSR 4 FG alone (FSR 3.1 and DLSS FG off), no HUD-less copy/layer was made for FSR 4 FG");
    }
    fsr4_wanted = false;
    fg_now = 2, fg_most = 3;
    // (Native HDR, PQ: the copy is the game's linear picture, not the presented PQ frame. Under the HUD it is encoded again
    // as HDR10 (hudless_pq: PQ of Rec. 2020 at the paper white, as hdr_encode.comp), and given so)
    fsr3fi::wanted = true;
    picture.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    const size_t ui_before = ui_passes(hud);
    FX_CHECK(present(true, true));
    FX_CHECK(present(true, true));
    EXPECT(ui_passes(hud) == ui_before,
           "Native HDR makes the HUD alone (the UI pass would read the HUD-less copy before it is encoded)");
    {
        const Eval& p = evals.back();
        FX_CHECK(p.back.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        if (mode != "off") {
            const Pass* mask = last_mask();
            const Pass* pq = last_pq(hud);
            EXPECT(pq, "Native HDR: no pass encodes the scene under the HUD as the frame is (hudless_pq)");
            EXPECT(p.has_hudless && p.hudless.view == mask->views[4] &&
                       p.hudless.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 && p.hudless.w == p.back.w &&
                       p.hudless.h == p.back.h,
                   "Native HDR: DLSS-G is given no HUD-less picture in the back buffer's format");
            EXPECT(pq->views.size() == 3 && pq->views[0] == mask->views[1] && pq->views[1] == mask->views[2] &&
                       pq->views[2] == mask->views[4] && pc_float(pq, 4) == 203.0f && pq->w == 2560 && pq->h == 1440,
                   "Native HDR: the HUD-less copy is not encoded from this frame's pictures at the paper white");
            EXPECT(!p.has_ui, "Native HDR gives DLSS-G the HUD alone (its UI recomposition is SDR's and Expanded HDR's)");
            {   // (the feature made again for the RGB10A2 back buffer: no UI recomposition asked, no HUD alone comes)
                const Made& f = made_features.back();
                const auto it = f.params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
                EXPECT(f.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 && it != f.params.end() && it->second == 0,
                       "Native HDR: NGX's UI recomposition is asked at the feature's creation, but no HUD alone is "
                       "given there (NGX wants one with each HUD-less picture)");
            }
            // (a present with no copy since: none, not last frame's)
            FX_CHECK(present(false, true));
            EXPECT(!evals.back().has_hudless, "Native HDR: a present with no copy since is given last frame's HUD-less picture");
            // (the encode's pass not made: none, not the linear copy)
            refuse_pq(hud);
            FX_CHECK(present(true, true));
            EXPECT(!evals.back().has_hudless, "Native HDR: the linear copy is given as HUD-less when its encode was not made");
        } else {
            EXPECT(!p.has_hudless && !last_pq(hud),
                   "RX_VK_DLSS_FG_HUDLESS=0 still encodes or gives a HUD-less picture for DLSS-G in Native HDR");
        }
    }
    picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    // (NVIDIA Streamline makes DLSS FG's frames instead (vk_dlssg.cpp): frame generation here off, its multiplier 0, NGX not
    // asked. DLSS-G makes its frames from the swapchain image at its present, so it is given the picture from before the HUD
    // there, in the swapchain image's form: framegen_hudless_for_dlssg, from vk_replay.cpp present_image_with_trial)
    {
        fg_on = false, fg_now = 0, fg_most = 0, fsr3fi::wanted = false, sl_making = 1, dev.hdr = false;
        refuse_pq(hud, false);
        const bool sl_off = env_switch("RX_VK_DLSSG_HUDLESS") == 0;
        const auto picture_copies = [] {
            return std::count_if(copies.begin(), copies.end(), [](const Copy& c) { return c.src == picture.image; });
        };
        const PresentRect full{0, 0, 2560, 1440};
        const VkFormat swap = VK_FORMAT_B8G8R8A8_UNORM, swap10 = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
        // (a frame of play: the gameplay upscale's picture, then its present)
        auto before = picture_copies();
        frame_no++;
        framegen_hud_before(cmd, &picture, 0);
        const auto after_copy = picture_copies();
        const size_t p0 = passes.size(), s0 = scales.size(), h0 = hdrs.size(), b0 = blits.size();
        const SlOut o = sl_hudless(cmd, false, true, full, 2560, 1440, swap);
        if (sl_off) {
            EXPECT(after_copy == before && !o.made,
                   "RX_VK_DLSSG_HUDLESS=0 still copies the picture, or makes a HUD-less picture, for Streamline's DLSS-G");
        } else {
            EXPECT(after_copy == before + 1,
                   "Streamline's DLSS-G making the frames: the picture is not copied before the game draws its HUD, so DLSS-G "
                   "can only be given the frame, the hearts, the minimap and the prompts in it moved with the scene (#1075)");
            EXPECT(o.made, "Streamline's DLSS-G making the frames: no HUD-less picture for its present (#1075)");
            const Pass* mask = last_mask();
            FX_CHECK(mask && mask->views.size() == 5);
            const Made_img* frame = image_of(mask->views[0]);
            EXPECT(frame && frame->w == 2560 && frame->h == 1440 && frame->format == VK_FORMAT_R8G8B8A8_UNORM &&
                       mask->views[0] != fg.frames[0].view && mask->views[0] != fg.frames[1].view,
                   "Streamline: the HUD mask does not read a copy of this present's frame of its own (frame generation's "
                   "frames are not made while Streamline makes the frames)");
            bool copied = false;
            for (size_t i = p0; i < passes.size(); i++)
                copied |= passes[i].views.size() == 2 && passes[i].views[0] == src && passes[i].views[1] == mask->views[0] &&
                          passes[i].pc[0] == 0 && passes[i].pc[1] == 0 && passes[i].pc[2] == 2560 && passes[i].pc[3] == 1440;
            EXPECT(copied, "Streamline: this present's picture is not copied into the frame the HUD mask reads");
            EXPECT(scales.size() == s0 + 1 && scales.back().src == mask->views[4] && scales.back().sw == 2560 &&
                       scales.back().sh == 1440 && scales.back().dw == 2560 && scales.back().dh == 1440 && !scales.back().pq,
                   "Streamline: the HUD-less copy does not go through the window's scale pass as the picture does");
            EXPECT(hdrs.size() == h0, "SDR: the HUD-less picture goes through an HDR pass the picture does not");
            const Made_img* bb = image_of(o.view);
            EXPECT(bb && bb->image == o.image && bb->w == 2560 && bb->h == 1440 && bb->format == swap,
                   "Streamline: the HUD-less picture is not in an image of the swapchain's size and format");
            EXPECT(blits.size() == b0 + 1 && blits.back().src == scales.back().out && blits.back().dst == o.image &&
                       blits.back().b.srcOffsets[1].x == 2560 && blits.back().b.srcOffsets[1].y == 1440 &&
                       blits.back().b.dstOffsets[0].x == 0 && blits.back().b.dstOffsets[1].x == 2560 &&
                       blits.back().b.dstOffsets[1].y == 1440,
                   "Streamline: the scaled HUD-less picture is not put where the picture is in the swapchain image");
        }
        // (a present with no copy since: a menu, a movie. None, not last frame's)
        frame_no++;
        EXPECT(!sl_hudless(cmd, false, true, full, 2560, 1440, swap).made,
               "Streamline: a present with no copy since is given last frame's HUD-less picture");
        // (DLSS-G paused (no inputs) or not asked: nothing copied, none made)
        for (const int making : {0, 2}) {
            sl_making = making, before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(picture_copies() == before && !sl_hudless(cmd, false, true, full, 2560, 1440, swap).made,
                   "Streamline's DLSS-G not making the frames: the picture still copied for a HUD-less picture");
        }
        sl_making = 1;
        if (!sl_off) {
            // (bars beside the picture: the image black there and the picture at its place, as the swapchain image)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const size_t c0 = clears.size();
            const SlOut b = sl_hudless(cmd, false, true, PresentRect{320, 0, 1920, 1080}, 2560, 1080, swap);
            const Made_img* bb = image_of(b.view);
            EXPECT(b.made && bb && bb->w == 2560 && bb->h == 1080 && clears.size() == c0 + 1 && clears.back() == b.image &&
                       scales.back().dw == 1920 && scales.back().dh == 1080 && blits.back().dst == b.image &&
                       blits.back().b.dstOffsets[0].x == 320 && blits.back().b.dstOffsets[1].x == 2240 &&
                       blits.back().b.dstOffsets[1].y == 1080,
                   "Streamline, bars beside the picture: the HUD-less picture is not black there, or not at the picture's place");
            // (no scale pass (allow_scale false: SDR at the window's size, the filter Off, the usual case): the HUD-less
            // copy blitted into place as the picture is)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const size_t sc = scales.size();
            const SlOut d = sl_hudless(cmd, false, false, full, 2560, 1440, swap);
            const Made_img* copy = image_of(last_mask()->views[4]);
            EXPECT(d.made && copy && scales.size() == sc && blits.back().src == copy->image && blits.back().dst == d.image &&
                       blits.back().b.srcOffsets[1].x == 2560 && blits.back().b.srcOffsets[1].y == 1440,
                   "Streamline, no scale pass: the HUD-less copy is not blitted into place as the picture is");
            // (a mod's output effect on: none, as the effect would run twice a frame)
            fx_on = true, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const size_t pp = passes.size();
            EXPECT(!sl_hudless(cmd, false, true, full, 2560, 1440, swap).made && passes.size() == pp,
                   "Streamline: a HUD-less picture made while a mod's output effect is on (it would run twice a frame)");
            fx_on = false;
            // (the effect off again: that present's copy not made (it could not use one), nor taken by the next present)
            before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(picture_copies() == before && !sl_hudless(cmd, false, true, full, 2560, 1440, swap).made,
                   "Streamline: the picture copied before the HUD for a present with a mod's output effect on (it cannot use "
                   "it), or that copy taken by a later present");
            // (Expanded HDR: the HDR pass after the scale pass, as the picture's, into the HDR10 swapchain's format)
            dev.hdr = true, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const SlOut x = sl_hudless(cmd, false, true, full, 2560, 1440, swap10);
            const Made_img* xb = image_of(x.view);
            EXPECT(x.made && hdrs.back().src == scales.back().out_view && !hdrs.back().pq && hdrs.back().dw == 2560 &&
                       blits.back().src == hdrs.back().out && blits.back().dst == x.image && xb && xb->format == swap10,
                   "Streamline, Expanded HDR: the HUD-less picture does not go through the HDR pass after the scale pass "
                   "as the picture does");
            // (Expanded HDR without the scale pass: the HDR pass reads the HUD-less copy itself)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const SlOut xn = sl_hudless(cmd, false, false, full, 2560, 1440, swap10);
            EXPECT(xn.made && hdrs.back().src == last_mask()->views[4] && hdrs.back().sw == 2560 && hdrs.back().sh == 1440 &&
                       hdrs.back().dw == 2560 && blits.back().src == hdrs.back().out && blits.back().dst == xn.image,
                   "Streamline, Expanded HDR without the scale pass: the HUD-less copy does not go through the HDR pass as "
                   "the picture does");
            // (Native HDR: a 10-bit copy of the frame, the scene under the HUD encoded as HDR10 (hudless_pq), then the
            // 10-bit scale pass and the HDR pass, as the picture's)
            picture.format = VK_FORMAT_R16G16B16A16_SFLOAT, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const SlOut n = sl_hudless(cmd, true, true, full, 2560, 1440, swap10);
            const Pass* nmask = last_mask();
            const Pass* pq = last_pq(hud);
            const Made_img* nframe = nmask ? image_of(nmask->views[0]) : nullptr;
            EXPECT(n.made && pq && nframe && nframe->format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 &&
                       pq->views[2] == nmask->views[4] && pc_float(pq, 4) == 203.0f && scales.back().pq &&
                       scales.back().src == nmask->views[4] && hdrs.back().pq && hdrs.back().src == scales.back().out_view &&
                       blits.back().src == hdrs.back().out && blits.back().dst == n.image,
                   "Streamline, Native HDR: the HUD-less picture is not the 10-bit copy encoded under the HUD as HDR10, then "
                   "scaled and through the HDR pass as the picture is");
            // (the encode's pass not made: none, not the linear copy)
            refuse_pq(hud), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(!sl_hudless(cmd, true, true, full, 2560, 1440, swap10).made,
                   "Streamline, Native HDR: the linear copy is given as HUD-less when its encode was not made");
            dev.hdr = false, picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
            refuse_pq(hud, false);
            frame_no++;   // (that present's re-evaluation: SDR can use a copy again)
            (void)sl_hudless(cmd, false, true, full, 2560, 1440, swap);
            // (no view of the picture (an sRGB one, present_image_with_trial): none; no copy made then for the presents
            // that cannot use it, and the copy from before not taken by a later present; then back)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(!sl_hudless(cmd, false, false, full, 2560, 1440, swap, VK_NULL_HANDLE).made,
                   "Streamline: a HUD-less picture made with no view of the picture");
            before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(picture_copies() == before && !sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: the picture copied before the HUD while the present cannot use it, or that copy taken later");
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: no HUD-less picture once the present can use the copy again");
            // (a crop of the picture at an offset: the frame copy and the HUD mask at the crop's place)
            const int crop_box[4] = {16, 8, 2528, 1424};
            const PresentSourceRect cs = present_source_rect(2560, 1440, crop_box);
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const size_t pc0 = passes.size();
            const SlOut cr = sl_hudless(cmd, false, false, PresentRect{0, 0, cs.w, cs.h}, cs.w, cs.h, swap, src, crop_box);
            bool at_crop = false;
            for (size_t i = pc0; i < passes.size(); i++)
                at_crop |= passes[i].views.size() == 2 && passes[i].views[0] == src && passes[i].pc[0] == (int32_t)cs.x &&
                           passes[i].pc[1] == (int32_t)cs.y && passes[i].pc[2] == (int32_t)cs.w && passes[i].pc[3] == (int32_t)cs.h;
            const Pass* cm = last_mask();
            EXPECT(cr.made && cs.x == 16 && cs.y == 8 && at_crop && cm && cm->pc[0] == 16 && cm->pc[1] == 8 &&
                       cm->pc[2] == (int32_t)cs.w && cm->pc[3] == (int32_t)cs.h,
                   "Streamline, a crop of the picture: the frame copy or the HUD mask is not at the crop's place");
            // (the Insert menu open: DLSS-G off under it, so nothing copied and none made)
            menu_open = true, before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(picture_copies() == before && !sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: the picture copied before the HUD, or a HUD-less picture made, with the Insert menu open");
            menu_open = false;
            // (the menu opened between a frame's copy and its present, then closed on a frame with no copy (a movie): the
            // copy from before the menu is not taken as that frame's)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            menu_open = true;
            EXPECT(!sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: a HUD-less picture made with the Insert menu open");
            menu_open = false, frame_no++;
            EXPECT(!sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: the copy from before the Insert menu opened taken as a later frame's, after it closed");
            // (a reduced Output resolution: the copy is not the presented picture's size, so none, and no copies made for
            // the presents that cannot use them, as for NGX)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(!sl_hudless(cmd, false, false, PresentRect{0, 0, 2560, 1440}, 2560, 1440, swap, src, nullptr, 3840, 2160)
                        .made,
                   "Streamline: a HUD-less picture made from a copy that is not the presented picture's size");
            before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(picture_copies() == before,
                   "Streamline, a reduced Output resolution: the picture still copied before the HUD, never used");
            (void)sl_hudless(cmd, false, false, full, 2560, 1440, swap);   // (back at the picture's size: copies again)
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: no HUD-less picture once the copy is the presented picture's size again");
            // (the picture's size changed while nothing was copied (a mod's output effect on), then the effect off: the new
            // size is seen, and the copies and the HUD-less picture come again)
            fx_on = true, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            (void)sl_hudless(cmd, false, false, full, 2560, 1440, swap);
            picture.width = 3840, picture.height = 2160;
            const PresentRect big{0, 0, 3840, 2160};
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(!sl_hudless(cmd, false, false, big, 3840, 2160, swap, src, nullptr, 3840, 2160).made,
                   "Streamline: a HUD-less picture made while a mod's output effect is on (it would run twice a frame)");
            fx_on = false, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            (void)sl_hudless(cmd, false, false, big, 3840, 2160, swap, src, nullptr, 3840, 2160);   // (no copy since)
            before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const bool copied_big = picture_copies() == before + 1;
            const SlOut g = sl_hudless(cmd, false, false, big, 3840, 2160, swap, src, nullptr, 3840, 2160);
            const Made_img* gb = image_of(g.view);
            const Made_img* gcopy = g.made ? image_of(last_mask()->views[1]) : nullptr;   // (the copy before the HUD)
            EXPECT(copied_big && g.made && gb && gb->w == 3840 && gb->h == 2160 && gcopy && gcopy->w == 3840 &&
                       gcopy->h == 2160,
                   "Streamline: the picture's size changed while a mod's output effect was on, and no HUD-less picture "
                   "ever again once it is off (the copy's old size is taken as a reduced Output resolution)");
            picture.width = 2560, picture.height = 1440;
            frame_no++;   // (that size's present: copies again)
            framegen_hud_before(cmd, &picture, 0);
            (void)sl_hudless(cmd, false, false, full, 2560, 1440, swap);
            frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            FX_CHECK(sl_hudless(cmd, false, false, full, 2560, 1440, swap).made);
            // (a reduced Output resolution: the gameplay upscale's picture smaller than the presented one, so none; then the
            // setting back: the picture's own size again, and the copies and the HUD-less picture come again)
            picture.width = 2048, picture.height = 1152, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            EXPECT(!sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: a HUD-less picture made from a copy that is not the presented picture's size");
            picture.width = 2560, picture.height = 1440, frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            (void)sl_hudless(cmd, false, false, full, 2560, 1440, swap);   // (no copy since)
            before = picture_copies(), frame_no++;
            framegen_hud_before(cmd, &picture, 0);
            const bool copied_back = picture_copies() == before + 1;
            EXPECT(copied_back && sl_hudless(cmd, false, false, full, 2560, 1440, swap).made,
                   "Streamline: a reduced Output resolution turned off, and no HUD-less picture ever again (the copy's "
                   "reduced size kept)");
        }
    }
    picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    std::printf("dlssg hudless (%s): ok\n", mode.c_str());
    return 0;
}
LS_SELF_MAIN(run_case)

TEST_CASE("DLSS-G is given the picture from before the HUD") {
    // (the switches the modes set, unset in the others)
    const char* switches[] = {"RX_VK_DLSS_FG_HUDLESS", "RX_VK_DLSS_FG_UIR", "RX_VK_DLSSG_HUDLESS", "RX_VK_DLSS_FG", "RX_VK_DLSS",
                              "RX_VK_FSR_FG", "RX_VK_FSR_FG_HUDLESS", "RX_VK_FSR_FG_HUD_LAYER", "RX_VK_FG_GAME_CLOCK", "RX_VK_SHOT_MADE"};
    struct Mode { const char* name; const char* sw; const char* value; };
    for (const Mode& m : {Mode{"default", nullptr, nullptr}, Mode{"off", "RX_VK_DLSS_FG_HUDLESS", "0"}, Mode{"uir", "RX_VK_DLSS_FG_UIR", "1"},
                          Mode{"sl-off", "RX_VK_DLSSG_HUDLESS", "0"}}) {
        CAPTURE(m.name);
        std::vector<std::unique_ptr<ScopedEnv>> env;
        for (const char* s : switches) env.push_back(std::make_unique<ScopedEnv>(s, m.sw && std::string(m.sw) == s ? m.value : nullptr));
        const SelfRun r = run_self(m.name);
        CAPTURE(r.out);
        CHECK(r.status == 0);
    }
}
