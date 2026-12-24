// FSR 3.1 frame generation keeps the HUD where it is (#1310, #1420, #1565): vk_framegen.cpp's framegen_hud_before,
// hud_source and fsr3fi_frames over Vulkan and FSR spies: the HUD-less copy given as colour and present, the HUD layer fit
// and laid over each made frame, Native HDR's PQ mask, crops, and nothing taken from a stale, moved or wrong picture.
#include "check.h"
#include "settings_stand_in.h"
#define NEED(...) CHECK((__VA_ARGS__))
#include "std_all.h"
#include "gpu/vk/framegen_route.h"
namespace framegen_route = mkwvk::framegen_route;
#include <condition_variable>
#include <initializer_list>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
#include "cut/fg_hud_structs.inc"
struct { int framegen = 2, hdr = 0; } opts;
struct { bool hdr = false; } dev;
constexpr uint32_t FG_HUD_COMP_SPV[] = {0};
constexpr uint32_t FG_HUD_PQ_COMP_SPV[] = {0};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_COMP_SPV[] = {1};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_COMP_SPV[] = {2};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_RGBA8_COMP_SPV[] = {3};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_RGBA8_COMP_SPV[] = {4};
[[maybe_unused]] constexpr uint32_t FG_HUD_UI_COMP_SPV[] = {6};
bool dlss_fg_hudless_wanted() { return true; }
bool dlss_fg_uir() { return false; }
int dlss_fg_most() { return 0; }
bool dlssg_hudless_wanted() { return true; }
int dlssg_making() { return 0; }
bool ui_modal() { return false; }
VkSampler hud_nearest() { return fg.nearest; }   // (the HUD passes' sampler: frame generation's)
int framegen_now() { return 2; }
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
void logf(const char*, ...) {}
uint64_t next_handle = 0x1000;
template <class T> T handle() { return (T)(uintptr_t)(next_handle += 0x10); }
int made_images = 0, made_pipes = 0;
bool layer_pipes_fail = false;
bool make_pipe(Pipe& p, const uint32_t* code, size_t, std::initializer_list<VkDescriptorType> types, uint32_t push) {
    if (code[0] != 0 && layer_pipes_fail) return false;
    NEED((code[0] == 0 && types.size() == 5 && push == 20) ||
          ((code[0] == 1 || code[0] == 3) && types.size() == 6 && push == 20) ||
          ((code[0] == 2 || code[0] == 4) && types.size() == 3 && push == 12));
    p.pipe = handle<VkPipeline>(), p.layout = handle<VkPipelineLayout>(), p.set = handle<VkDescriptorSetLayout>();
    return ++made_pipes, true;
}
struct ImageAllocation { uint32_t w, h; VkFormat format; };
std::vector<ImageAllocation> image_allocations;
bool make_img(Img& i, uint32_t w, uint32_t h, VkFormat format, VkImageUsageFlags) {
    image_allocations.push_back({w, h, format});
    i.image = handle<VkImage>(), i.view = handle<VkImageView>();
    return ++made_images, true;
}
void drop_img(Img& i) { i = {}; }
void drop_pipe(Pipe& p) { p = {}; }
void to_general(VkCommandBuffer, VkImage) {}
void full_barrier(VkCommandBuffer) {}
struct Copy { VkImage src, dst; uint32_t w, h; };
std::vector<Copy> copies;
std::string order;
void vkCmdCopyImage(VkCommandBuffer, VkImage src, VkImageLayout, VkImage dst, VkImageLayout, uint32_t n, const VkImageCopy* c) {
    NEED(n == 1);
    if (src == (VkImage)(uintptr_t)0x77) return void(order += 'c');   // (fsr3fi_frames' made frames into the set)
    copies.push_back({src, dst, c->extent.width, c->extent.height});
}
struct Pass { VkPipeline pipe; std::vector<VkImageView> views; int32_t pc[5]; uint32_t w, h; };
std::vector<Pass> passes, fits, overs;
void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>> bindings, uint32_t w,
          uint32_t h, const void* push = nullptr, uint32_t push_bytes = 0) {
    Pass r{p.pipe, {}, {}, w, h};
    for (const auto& b : bindings) r.views.push_back(b.first);
    NEED(push && (push_bytes == sizeof r.pc || push_bytes == 12));
    std::memcpy(r.pc, push, push_bytes);
    (r.views.size() == 5 ? passes : r.views.size() == 6 ? fits : overs).push_back(r);
    if (r.views.size() == 3) order += 'o';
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
bool fg_on = true;
bool framegen_on() { return fg_on; }
namespace fsr3_math { struct Camera { float near_plane = 0, far_plane = 0, device_to_view_depth[4]{}, tan_half_fov_x = 0; }; }
namespace fsr3_inputs {
struct Frame {
    uint64_t frame = 0;
    VkImageView depth = handle<VkImageView>(), motion = handle<VkImageView>();
    uint32_t width = 1280, height = 720;
    float jitter[2]{};
    fsr3_math::Camera camera;
    float frame_ms = 16.667f;
    bool reset = false;
};
bool take_ok = true;   // (false: no inputs this present)
bool take(Frame& f) { f = Frame{}; f.frame = frame_no; return take_ok; }
uint64_t motions_taken() { return 0; }
}
bool fsr_given = false;
bool fsr4_fg_wanted() { return false; }
namespace fsr3fi {
bool wanted = true;
uint32_t frames_wanted() { return wanted ? 1u : 0u; }
struct Inputs {   // (vk_fsr3fi.h's)
    VkImageView color = VK_NULL_HANDLE;
    VkImage color_image = VK_NULL_HANDLE;
    VkFormat color_format = VK_FORMAT_UNDEFINED;
    bool native_pq = false;
    bool hud_mask = false;
    VkImageView present = VK_NULL_HANDLE;
    float max_luminance = 1.0f;
    uint32_t width = 0, height = 0;
    VkImageView depth = VK_NULL_HANDLE, motion = VK_NULL_HANDLE;
    uint32_t render_width = 0, render_height = 0;
    float jitter[2]{};
    fsr3_math::Camera camera;
    float frame_time_ms = 0;
    bool reset = false;
    uint64_t sequence = 0;
};
Inputs given;
int generated = 0;
uint32_t generate(VkCommandBuffer, const Inputs& in, const float*, uint32_t count) { given = in, generated++; return count; }
VkImage made_image(uint32_t) { return (VkImage)(uintptr_t)0x77; }
}
#include "cut/fg_hud_gate.inc"
#include "cut/fg_hud_state.inc"
#include "cut/fg_hud_functions.inc"
struct vec3 { float x, y, z; bool operator==(const vec3&) const = default; };
struct vec4 { vec3 rgb; float a; };
using FfxBoolean = bool;
using FfxFloat32 = float;
using FfxFloat32x3 = vec3;
struct FfxInt32x2 { int x; };
struct FfxFloat32x2 { float x, y; };
float length(FfxFloat32x2 value) { return std::hypot(value.x, value.y); }
bool KeepStaticPixels() { return true; }
bool HudMaskInAlpha() { return true; }
bool LongshotSame(FfxInt32x2) { return false; }
bool IsInRect(FfxInt32x2, FfxInt32x2, FfxInt32x2) { return true; }
FfxInt32x2 InterpolationRectBase() { return {0}; }
FfxInt32x2 InterpolationRectSize() { return {1}; }
FfxFloat32x2 DisplaySize() { return {1.0f, 1.0f}; }
vec4 mask_pixel;
float LoadPreviousBackbufferAlpha(FfxInt32x2) { return 1.0f; }
float LoadCurrentBackbufferAlpha(FfxInt32x2) { return mask_pixel.a; }
vec3 LoadCurrentBackbuffer(FfxInt32x2) { return mask_pixel.rgb; }
vec4 pack_mask(vec3 scene, vec3 drawn, vec3 shown) {
    return {shown, float(
#include "cut/fg_hud_alpha.inc"
    )};
}
#include "cut/fg_hud_pixel.inc"
void check_pq_hud_pixels() {
    const vec3 scene{0.08f, 0.30f, 0.52f};
    const vec3 shown_pq{0.47f, 0.56f, 0.60f}, generated_pq{0.36f, 0.42f, 0.53f};
    for (const float t : {0.0f, 0.6f, 1.0f}) {
        const vec3 drawn{(1 - t) * 0.7f + t * scene.x, (1 - t) * 0.1f + t * scene.y, t * scene.z};
        mask_pixel = pack_mask(scene, drawn, shown_pq);
        const bool marked = t < 1.0f;
        NEED(mask_pixel.a == (marked ? 0.0f : 1.0f) && mask_pixel.rgb == shown_pq);
        vec3 made = generated_pq;
        float weight = 1.0f;
        LongshotStaticPixel({0}, 1.0f, made, weight);
        NEED(made == (marked ? shown_pq : generated_pq));
        NEED(weight == (marked ? 0.0f : 1.0f));
    }
}template <class H> void forget_layer_pipes(H& h) {
    if constexpr (requires { h.fit_pipe; }) h.fit_pipe = {};
    if constexpr (requires { h.fit_pipe_rgba8; }) h.fit_pipe_rgba8 = {};
}
TEST_CASE("the HUD copies, the mask and the HUD layer through a session") {
    check_pq_hud_pixels();
    const VkCommandBuffer cmd = (VkCommandBuffer)(uintptr_t)1;
    fg.color_format = VK_FORMAT_R8G8B8A8_UNORM;
    fg.frames[0] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    fg.frames[1] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    OutSet set{};
    for (Img& f : set.frame) f.image = handle<VkImage>(), f.view = handle<VkImageView>();
    const float t[1] = {0.5f};
    const int slot[1] = {0};
    Texture picture;
    picture.image = handle<VkImage>(), picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    picture.width = 2560, picture.height = 1440, picture.gpu = 0x80000000;
    alive.push_back({picture.gpu, &picture});
    uint64_t sequence = 0;
    const auto present = [&](int cur) {
        hud_source(cmd, fg.frames[cur].view, fg.color_format, 2560, 1440, 0, 0, 2560, 1440, false);
        NEED(fsr3fi_frames(cmd, set, cur, 2560, 1440, ++sequence, false, t, slot, 1) == 1);
        return fsr3fi::given;
    };
    framegen_hud_before(cmd, &picture, 0);
    NEED(copies.size() == 1 && copies[0].src == picture.image && copies[0].w == 2560 && copies[0].h == 1440);
    const VkImage before = copies[0].dst;
    fsr3fi::Inputs in = present(0);
    NEED(!in.hud_mask && in.present);
    NEED(copies.size() == 2 && copies[1].src == picture.image && copies[1].dst != before);   // (the picture as presented)
    NEED(passes.size() == 1 && passes[0].views.size() == 5 && passes[0].views[0] == fg.frames[0].view);
    NEED(passes[0].views[1] != passes[0].views[2] && passes[0].w == 2560 && passes[0].h == 1440);
    NEED(in.color == passes[0].views[4] && in.color != passes[0].views[3] && in.color != fg.frames[0].view &&
          in.color_image != fg.frames[0].image);
    NEED(in.color_format == VK_FORMAT_R8G8B8A8_UNORM);
    NEED(in.present == in.color);
    NEED(fits.size() == 1 && fits[0].views[0] == passes[0].views[1] && fits[0].views[1] == passes[0].views[2]);
    NEED(fits[0].pc[4] == 0);   // (no frame before: the fit told so, nothing of it read)
    NEED(overs.size() == 1 && overs[0].views[0] == set.frame[0].view && overs[0].views[1] == fg.frames[0].view &&
          overs[0].views[2] == fits[0].views[5] && overs[0].pc[0] == 2560 && overs[0].pc[1] == 1440 && overs[0].pc[2] == 0);
    NEED(order == "co");   // (laid over the set's copy of the made frame, after it: a copy after would undo it)
    framegen_hud_before(cmd, &picture, 0);
    NEED(copies.size() == 3 && copies[2].dst != before);
    in = present(1);
    NEED(in.present == in.color && passes.size() == 2 && fits.size() == 2 && overs.size() == 2);
    NEED(fits[1].pc[4] == 1 && fits[1].views[2] == fits[0].views[0] && fits[1].views[3] == fits[0].views[1]);
    NEED(fits[1].views[0] != fits[0].views[0] && fits[1].views[1] != fits[0].views[1]);
    NEED(fits[1].views[4] == fits[0].views[4]);   // (the fit kept from frame to frame)
    NEED(overs[1].views[1] == fg.frames[1].view);
    in = present(0);
    NEED(!in.hud_mask && !in.present && in.color == fg.frames[0].view && in.color_image == fg.frames[0].image);
    NEED(passes.size() == 2 && fits.size() == 2 && overs.size() == 2);
    framegen_hud_before(cmd, &picture, 0);
    NEED(present(1).present && fits.size() == 3 && fits[2].pc[4] == 0);
    framegen_hud_before(cmd, &picture, 0);
    hud_source(cmd, fg.frames[0].view, fg.color_format, 2560, 1440, 320, 0, 1920, 1440, false);
    NEED(fsr3fi_frames(cmd, set, 0, 1920, 1440, ++sequence, false, t, slot, 1) == 1 && fsr3fi::given.present);
    NEED(passes.size() == 4 && passes[3].pc[0] == 320 && passes[3].pc[1] == 0 && passes[3].pc[2] == 1920 &&
          passes[3].pc[3] == 1440 && passes[3].pc[4] == 0 && passes[3].w == 1920);
    NEED(fits.back().pc[0] == 320 && fits.back().pc[2] == 1920 && fits.back().pc[4] == 0 && fits.back().w == 1920);
    NEED(overs.back().pc[0] == 1920 && overs.back().pc[1] == 1440);
    NEED(passes[0].pc[4] == 0);   // (SDR: the copy sRGB-encoded under the HUD, fg_hud.comp hudless_colour)
    const VkFormat original_format = picture.format;
    picture.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    fg.color_format = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    const size_t fits_before_pq = fits.size(), composites_before_pq = overs.size();
    framegen_hud_before(cmd, &picture, 0);
    NEED(hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 0, 0, 2560, 1440, true));
    NEED(fsr3fi_frames(cmd, set, 1, 2560, 1440, ++sequence, true, t, slot, 1) == 1);
    NEED(passes.size() == 5 && passes[4].pc[4] == 1);
    NEED(passes[4].pipe == hud.mask_pq.pipe && hud.mask_pq.pipe != hud.mask.pipe);
    NEED(fsr3fi::given.native_pq && fsr3fi::given.hud_mask && !fsr3fi::given.present);
    NEED(fsr3fi::given.color_format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
    NEED(fsr3fi::given.color == passes[4].views[3] && fsr3fi::given.color != passes[4].views[4]);
    NEED(fits.size() == fits_before_pq && overs.size() == composites_before_pq);
    fg.color_format = VK_FORMAT_R8G8B8A8_UNORM;
    framegen_hud_before(cmd, &picture, 0);
    NEED(present(0).present && fits.size() == fits_before_pq + 1 && fits.back().pc[4] == 0);
    NEED(fsr3fi::given.color_format == VK_FORMAT_R8G8B8A8_UNORM && passes.back().pipe == hud.mask.pipe);
    picture.format = original_format;
    framegen_hud_before(cmd, &picture, 0);
    alive.clear();
    const size_t n0 = copies.size();
    NEED(!present(0).present && copies.size() == n0);
    alive.push_back({picture.gpu, &picture});
    framegen_hud_before(cmd, &picture, 0);
    const VkImage moved_from = picture.image;
    picture.image = handle<VkImage>();
    NEED(!present(1).present);
    picture.image = moved_from;
    NEED(!present(0).present);   // (and that copy is not taken up a present later)
    framegen_hud_before(cmd, &picture, 0);
    hud_source(cmd, fg.frames[1].view, fg.color_format, 3840, 2160, 0, 0, 3840, 2160, false);
    NEED(fsr3fi_frames(cmd, set, 1, 3840, 2160, ++sequence, false, t, slot, 1) == 1 && !fsr3fi::given.present);
    {
        Texture reduced = picture;
        reduced.width = 2048, reduced.height = 1152, reduced.image = handle<VkImage>(), reduced.gpu = 0x90000000;
        alive.push_back({reduced.gpu, &reduced});
        const size_t first_copy = copies.size(), first_alloc = image_allocations.size();
        framegen_hud_before(cmd, &reduced, 0);
        NEED(hud_source(cmd, fg.frames[0].view, fg.color_format, 2560, 1440, 0, 0, 2048, 1152, false));
        NEED(copies.size() == first_copy + 2);
        for (size_t i = first_copy; i < copies.size(); ++i)
            NEED(copies[i].src == reduced.image && copies[i].w == 2048 && copies[i].h == 1152);
        for (size_t i = first_alloc; i < image_allocations.size(); ++i)
            NEED(image_allocations[i].w == 2048 && image_allocations[i].h == 1152);
        NEED(passes.back().pc[0] == 0 && passes.back().pc[1] == 0 && passes.back().w == 2048 && passes.back().h == 1152);
        NEED(fits.back().pc[4] == 0);
        NEED(fsr3fi_frames(cmd, set, 0, 2048, 1152, ++sequence, false, t, slot, 1) == 1);
        NEED(fsr3fi::given.present == fsr3fi::given.color && fsr3fi::given.color == passes.back().views[4]);
        framegen_hud_before(cmd, &reduced, 0);
        NEED(!hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 16, 0, 2048, 1152, false));
        NEED(!hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 0, 0, 2048, 1152, false));
        framegen_hud_before(cmd, &reduced, 0);
        NEED(!hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 0, 16, 2048, 1152, false));
        framegen_hud_before(cmd, &reduced, 0);
        NEED(!hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 0, 0, 2048, 1151, false));
        fg.color_format = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
        const size_t fits_before = fits.size();
        framegen_hud_before(cmd, &reduced, 0);
        NEED(hud_source(cmd, fg.frames[1].view, fg.color_format, 2560, 1440, 0, 0, 2048, 1152, true));
        NEED(fsr3fi_frames(cmd, set, 1, 2048, 1152, ++sequence, true, t, slot, 1) == 1);
        NEED(passes.back().pipe == hud.mask_pq.pipe);
        NEED(image_allocations.size() >= 2);
        NEED(image_allocations[image_allocations.size() - 2].format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        NEED(image_allocations.back().format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        NEED(fsr3fi::given.hud_mask && fsr3fi::given.color == passes.back().views[3] && fits.size() == fits_before);
        NEED(fsr3fi::given.color_format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        fg.color_format = VK_FORMAT_R8G8B8A8_UNORM;
        alive.pop_back();
    }
    size_t n = copies.size();
    Texture movie = picture;
    movie.format = VK_FORMAT_R8G8B8A8_UNORM;
    framegen_hud_before(cmd, &movie, 0);
    framegen_hud_before(cmd, &picture, 1);
    framegen_hud_before(cmd, nullptr, 0);
    NEED(copies.size() == n && !present(0).present);
    Texture hdr = picture;
    hdr.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    alive.push_back({hdr.gpu, &hdr});
    framegen_hud_before(cmd, &hdr, 0);
    NEED(copies.size() == n + 1 && present(1).present);
    n = copies.size();
    fsr3fi::wanted = false;
    framegen_hud_before(cmd, &picture, 0);
    fsr3fi::wanted = true;
    fg_on = false;
    framegen_hud_before(cmd, &picture, 0);
    fg_on = true;
    NEED(copies.size() == n && !present(0).present);
    {
        Texture fresh = picture;
        fresh.width = 1920, fresh.height = 1080, fresh.image = handle<VkImage>(), fresh.gpu = 0x90000000;
        alive.push_back({fresh.gpu, &fresh});
        forget_layer_pipes(hud);
        layer_pipes_fail = true;
        const size_t o = overs.size();
        framegen_hud_before(cmd, &fresh, 0);
        hud_source(cmd, fg.frames[0].view, fg.color_format, 1920, 1080, 0, 0, 1920, 1080, false);
        NEED(fsr3fi_frames(cmd, set, 0, 1920, 1080, ++sequence, false, t, slot, 1) == 1);
        NEED(fsr3fi::given.present == fg.frames[0].view && fsr3fi::given.color != fg.frames[0].view);
        NEED(overs.size() == o);
    }
    fsr_given = false;
    fsr3_inputs::take_ok = false;
    NEED(fsr3fi_frames(cmd, set, 0, 1920, 1080, ++sequence, false, t, slot, 1) == 0 && !fsr_given);
    fsr3_inputs::take_ok = true;
    NEED(fsr3fi_frames(cmd, set, 0, 1920, 1080, ++sequence, false, t, slot, 0) == 0 && fsr_given);
    fsr_given = false;
    NEED(fsr3fi_frames(cmd, set, 0, 1920, 1080, ++sequence, false, t, slot, 1) == 1 && fsr_given);
}
