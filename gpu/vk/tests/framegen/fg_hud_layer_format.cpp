// Frame generation's HUD layer (vk_framegen.cpp, cut): RGBA8 in SDR, RGBA16F in HDR (hud.fit always RGBA16F), and a
// failed second pipeline drops the first; fg_hud_layer/fg_hud_composite.comp's pack_layer/unpack_layer (cut, as C++)
// keep the unknown, no-HUD, opaque, translucent and additive values through 8-bit quantization.
#include "check.h"
#include "std_all.h"
#include <condition_variable>
#include <initializer_list>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
#include "cut/fg_hud_structs.inc"
struct { int framegen = 2, hdr = 0; } opts;
struct LsSettings { int hdr_peak_brightness = 1000; } now_settings;
const LsSettings& settings_now() { return now_settings; }
struct { bool hdr = false; } dev;
constexpr uint32_t FG_HUD_COMP_SPV[] = {0};
[[maybe_unused]] constexpr uint32_t FG_HUD_PQ_COMP_SPV[] = {5}, FG_HUD_LAYER_COMP_SPV[] = {1}, FG_HUD_COMPOSITE_COMP_SPV[] = {2},
                                    FG_HUD_LAYER_RGBA8_COMP_SPV[] = {3}, FG_HUD_COMPOSITE_RGBA8_COMP_SPV[] = {4};
#define BUILTIN_SPV_ARGS(words) words, sizeof words
struct Texture {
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
std::vector<std::pair<void*, VkFormat>> img_allocs;
uint32_t fail_pipe_code = 0;
int dropped_pipes = 0;
void drop_pipe(Pipe& p) {
  if (p.pipe || p.layout || p.set) ++dropped_pipes;
  p = {};
}
bool make_pipe(Pipe& p, const uint32_t* code, size_t, std::initializer_list<VkDescriptorType>, uint32_t) {
  if (fail_pipe_code && code[0] == fail_pipe_code) return false;
  p.pipe = handle<VkPipeline>(), p.layout = handle<VkPipelineLayout>(), p.set = handle<VkDescriptorSetLayout>();
  return true;
}
bool make_img(Img& i, uint32_t, uint32_t, VkFormat f, VkImageUsageFlags) {
  i.image = handle<VkImage>(), i.view = handle<VkImageView>();
  img_allocs.push_back({&i, f});
  return true;
}
void drop_img(Img& i) { i = {}; }
void to_general(VkCommandBuffer, VkImage) {}
void full_barrier(VkCommandBuffer) {}
void vkCmdCopyImage(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t, const VkImageCopy*) {}
void pass(VkCommandBuffer, const Pipe&, std::initializer_list<std::pair<VkImageView, VkSampler>>, uint32_t, uint32_t, const void* = nullptr, uint32_t = 0) {}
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
bool framegen_on() { return true; }
bool fsr_given = false;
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
bool take(Frame& f) { f = Frame{}, f.frame = frame_no; return true; }
uint64_t motions_taken() { return 0; }
}  // namespace fsr3_inputs
bool fsr4_wanted = false;
bool fsr4_fg_wanted() { return fsr4_wanted; }
namespace fsr3fi {
bool wanted = true;
uint32_t frames_wanted() { return wanted ? 1u : 0u; }
struct Inputs {
  VkImageView color = VK_NULL_HANDLE;
  VkImage color_image = VK_NULL_HANDLE;
  VkFormat color_format = VK_FORMAT_UNDEFINED;
  bool native_pq = false, hud_mask = false;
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
uint32_t generate(VkCommandBuffer, const Inputs&, const float*, uint32_t count) { return count; }
VkImage made_image(uint32_t) { return (VkImage)(uintptr_t)0x77; }
}  // namespace fsr3fi
bool framegen_hud_wanted() { return fsr3fi::frames_wanted() || fsr4_fg_wanted(); }
bool dlss_fg_takes_hud() { return false; }
bool dlssg_takes_hud() { return false; }
VkSampler hud_nearest() { return fg.nearest; }
bool dlss_fg_uir() { return false; }
bool hud_ui(VkCommandBuffer, VkImageView, uint32_t, uint32_t, bool) { return false; }
bool hudless_pq(VkCommandBuffer, int, int, uint32_t, uint32_t) { return false; }
#include "cut/fg_hud_state.inc"
#include "cut/fgb_hud_functions.inc"
static VkFormat last_format_for(void* ptr) {
  for (auto it = img_allocs.rbegin(); it != img_allocs.rend(); ++it)
    if (it->first == ptr) return it->second;
  return VK_FORMAT_UNDEFINED;
}

TEST_CASE("the HUD layer is RGBA8 in SDR, RGBA16F in HDR; a failed pipeline pair leaks nothing") {
  const VkCommandBuffer cmd = (VkCommandBuffer)(uintptr_t)1;
  fg.frames[0] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
  fg.frames[1] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
  OutSet set{};
  for (Img& f : set.frame) f.image = handle<VkImage>(), f.view = handle<VkImageView>();
  const float t[1] = {0.5f};
  const int slot[1] = {0};
  Texture picture;
  picture.image = handle<VkImage>(), picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
  picture.width = 2880, picture.height = 1800, picture.gpu = 0x80000000;
  alive.push_back({picture.gpu, &picture});
  for (int i : {0, 1, 2}) {   // (SDR, HDR, SDR again)
    CAPTURE(i);
    const int hdr = i == 1;
    opts.hdr = hdr, dev.hdr = hdr;
    framegen_hud_before(cmd, &picture, 0);
    REQUIRE(hud_source(cmd, fg.frames[hdr].view, fg.color_format, 2880, 1800, 0, 0, 2880, 1800, false));
    if (i < 2) REQUIRE(fsr3fi_frames(cmd, set, hdr, 2880, 1800, 1 + hdr, false, t, slot, 1) == 1);
    CHECK(last_format_for(&hud.layer) == (hdr ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_R8G8B8A8_UNORM));
    if (i < 2) CHECK(last_format_for(&hud.fit) == VK_FORMAT_R16G16B16A16_SFLOAT);
  }
  hud.fit_pipe_rgba8 = {}, hud.over_pipe_rgba8 = {}, hud.layer_failed = false, dropped_pipes = 0;
  fail_pipe_code = FG_HUD_COMPOSITE_RGBA8_COMP_SPV[0];
  CHECK_FALSE(hud_layer(cmd, 0, 0, 2880, 1800, false));
  CHECK((hud.layer_failed && !hud.fit_pipe_rgba8.pipe && !hud.over_pipe_rgba8.pipe && dropped_pipes == 1));
  // (FSR 4 FG alone, with FSR 3.1 off: hud_source still builds the HUD layer for FSR 4 FG)
  hud.layer_failed = false, fail_pipe_code = 0, fsr3fi::wanted = false, fsr4_wanted = true, opts.hdr = 0, dev.hdr = false;
  framegen_hud_before(cmd, &picture, 0);
  REQUIRE(hud_source(cmd, fg.frames[0].view, fg.color_format, 2880, 1800, 0, 0, 2880, 1800, false));
  CHECK(hud.layered);
  fsr4_wanted = false, fsr3fi::wanted = true;
}
namespace glsl {   // (vec3/vec4 enough for pack_layer and unpack_layer)
struct vec3 {
  float r, g, b;
  vec3(float x, float y, float z) : r(x), g(y), b(z) {}
};
struct vec4 {
  vec3 rgb;
  float a;
  vec4(float x, float y, float z, float w) : rgb(x, y, z), a(w) {}
  vec4(vec3 v, float w) : rgb(v), a(w) {}
};
float clamp(float v, float lo, float hi) { return std::min(std::max(v, lo), hi); }
vec3 clamp(vec3 v, float lo, float hi) { return {clamp(v.r, lo, hi), clamp(v.g, lo, hi), clamp(v.b, lo, hi)}; }
vec3 sqrt(vec3 v) { return {std::sqrt(v.r), std::sqrt(v.g), std::sqrt(v.b)}; }
vec3 operator*(vec3 a, vec3 b) { return {a.r * b.r, a.g * b.g, a.b * b.b}; }
#include "cut/fgb_pack_layer.inc"
#include "cut/fgb_unpack_layer.inc"
float q8(float v) { return std::round(clamp(v, 0.0f, 1.0f) * 255.0f) / 255.0f; }
vec4 rgba8(vec4 v) { return {q8(v.rgb.r), q8(v.rgb.g), q8(v.rgb.b), q8(v.a)}; }
float srgb1(float v) {
  v = clamp(v, 0.0f, 1.0f);
  return v <= 0.0031308f ? 12.92f * v : 1.055f * std::pow(v, 1.0f / 2.4f) - 0.055f;
}
}  // namespace glsl

TEST_CASE("pack_layer/unpack_layer survive RGBA8") {
  using namespace glsl;
  CHECK(unpack_layer(rgba8(pack_layer(vec4(0.0f, 0.0f, 0.0f, -1.0f)))).a < 0.0f);   // (unknown)
  const vec4 none = rgba8(pack_layer(vec4(0.0f, 0.0f, 0.0f, 1.0f)));   // (no HUD: exact, for the early-out)
  CHECK((none.rgb.r == 0.0f && none.rgb.g == 0.0f && none.rgb.b == 0.0f && none.a == 1.0f));
  for (float t : {0.0f, 0.15f, 0.55f, 0.9f, 1.0f})
    for (float b : {0.0f, 0.005f, 0.05f, 0.30f, 0.80f, 1.0f}) {
      const vec4 raw(b, b * 0.5f, b * 0.25f, t), dec = unpack_layer(rgba8(pack_layer(raw)));
      INFO(t, " ", b);
      CHECK((dec.a >= 0.0f && std::fabs(dec.a - t) <= 0.5f / 254.0f + 1e-5f));
      CHECK(std::fabs(srgb1(dec.rgb.r) - srgb1(raw.rgb.r)) <= 2.0f / 255.0f);
      CHECK(std::fabs(srgb1(dec.rgb.g) - srgb1(raw.rgb.g)) <= 2.0f / 255.0f);
      CHECK(std::fabs(srgb1(dec.rgb.b) - srgb1(raw.rgb.b)) <= 2.0f / 255.0f);
    }
}
