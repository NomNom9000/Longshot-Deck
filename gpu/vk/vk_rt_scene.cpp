// The scene's geometry as acceleration structures (vk_rt.h): what the other parts trace against.
//
// The game's opaque world reaches the GPU as indexed triangle draws of the game's own vertex and index buffers, first into the
// scene's depth alone (the depth pre-pass), then again with the lighting. Each such draw is noted here before it is recorded
// (scene_note_draw), and the first scene_tlas of a frame turns the notes into a top level:
//  - a bottom level a geometry (Geo: the vertex stream, the index range, the base vertex), built once from the game's buffers
//    where they are (the imported pools and their VRAM mirrors are build inputs: vk_memory.cpp pool_usage) and kept; built
//    again only when the game wrote that memory since (the page write generations, vk_memory.cpp). At most 400000
//    triangles and the scratch buffer's size (RX_VK_RT_SCRATCH_MB) are built a frame: an area's first frames fill the
//    structure over a few frames instead of stalling one. What no frame used for 900 frames goes, and the least recently
//    used ones when they hold more than RX_VK_RT_BLAS_MB (default: an eighth of the video memory, 768 to 4096: rt_budget.h).
//  - an instance a draw, its transform the draw's own: the vertex stage's uniform buffer 4 (NVN binding 1) starts with the
//    object-to-world matrix, 3 x 4 row major (what VkTransformMatrixKHR is), for every static model, and at 0x40 an origin
//    the vertex stages add after it (world = M * position + origin; 0 for most static models). One top level, built again
//    each frame from the frame's instances (a few hundred: under 0.1 ms).
//  - the skinned draws (Link, the other characters, the animals: vk_draw.cpp skin_check's layouts) have no fixed geometry:
//    each frame shaders/rt_scene_skin.comp skins their vertices into a buffer of ours (the arena), in world space, from the
//    game's vertex stream by device address and its bone palette as the draw reads it (copied: the stream's uniform
//    updates are over it), and a bottom level of their own is built again from it (prefer fast build), the draw's
//    indices read where the game has them. Its instance has no transform.
//  - the ground where it is a height field (triangle strips over a shared grid of RG32F vertices, the height from a texture
//    in the vertex stage, morphed between levels of detail by the camera's distance: Hyrule Field's ground, parts of
//    Kokiri Forest's) is evaluated the same way by shaders/rt_scene_terrain.comp, a bottom level a patch, built again only
//    when what places its vertices changed; its strip is turned into a triangle list once, in a buffer of ours.
// An instance's mask says what it is, so a ray can choose (the AO, sun and GI rays each take their own): kOpaque 0x01 the solid world
// (static models, the terrain), kCascade 0x08 what only a sun cascade drew this frame (casters outside the camera's view, and
// the game's shadow-only blockers: a sheet over Hyrule Field's forest tunnel, invisible to the camera), kCutout 0x02 what the game draws with an alpha test (a fragment stage that discards, or alpha
// to coverage: leaves, grass cards, fences; in the structure as whole triangles), kSkinned 0x04 the skinned characters (those
// drawn with an alpha test are kCutout). Its front face is the game's, nothing is culled: a ray query's front face is the
// rasterizer's when TRIANGLE_FRONT_COUNTERCLOCKWISE is set for the draws whose NVN front face is clockwise (the game's clip
// space is OpenGL's, y up; seen with RX_VK_RT_DEBUG=tlasf: set the other way round, the whole world showed its back). Its custom index is its material's slot in a buffer of 16-byte records
// (rt::scene_materials: the mean albedo and alpha of its albedo texture, grey until known), found when the forward lighting
// draws the same geometry.
// The draws taken are those that write depth into the largest B10G11R11 + D32F target of the frame whose vertex stage's uniform
// buffer 3 is a camera of that size (vk_temporal.cpp's rule for the scene): the pre-pass, whatever its programs. And, once the
// frame has that scene, the draws into the sun's cascades (depth alone, D16): the game culls each pass to its own view, and
// what casts into the picture from outside the camera's is only drawn there.
// The same geometry at the same place is in the top level once, whichever pass drew it.
// The task/mesh draws (grass, flowers, ferns, the trees' foliage) have no vertex buffer. With the renderer's compute fallback
// for mesh shaders (RX_VK_MESH_SHADERS=compute) each one's mesh stage writes its primitives' corners into the fallback's
// records buffer; right after such a draw of the pre-pass shaders/rt_scene_mesh.comp turns them into world-space
// triangles in a buffer of ours (the next mesh draw takes the records again), and a bottom level of its own is built from
// them each frame, its instances kFoliage. Its size follows the draw's count, read back a few frames late. Natively
// (the default mode) they stay out: nothing can be read of a mesh stage's output.
// Their cards are cut as the game cuts them, in the structure itself: an opacity micromap (VK_EXT_opacity_micromap, two
// states, 64 micro-triangles a triangle) over each such bottom level, made each frame by shaders/rt_scene_omm.comp from the
// card's texture coordinates in its records and the alpha of the program's array texture. A ray passes where the game
// discards (RX_VK_RT_OMM=0: whole triangles). A ray's shader must declare the capability for it (GL_EXT_opacity_micromap
// and gl_RayFlagsForceOpacityMicromap2StateEXT among its flags): measured on NVIDIA's driver, without it the cards are taken whole,
// and with it Kokiri's agreement with the raster depth goes from 80.8 % to 89.4 %. No pipeline flag is needed.
// What writes the scene's depth after the frame's top level was built (the mask part asks for it at the light mask's
// combine, before the forward lighting) and was not in the pre-pass is carried into the next frame's (a skinned draw with
// its palette as it was, copied on the CPU: a frame late, but there).
// What is NOT in the structure is listed in docs/dev/reference/ray-tracing.md, and counted by reason in the status line.
//
// RX_VK_RT_DEBUG=tlas | tlasn | tlasd | tlasi | tlasf: shaders/rt_scene_debug.comp over the scene's colour (after the world's
// lighting composite), primary rays against the top level compared with the scene's depth; the shares of pixels
// that agree are logged every 120 presents; "build" builds the top level with no picture. RX_VK_RT_LOG=1 logs, once, at the
// 200th frame with a scene, every candidate draw with its vertex layout and object block.
// Nothing here runs unless ray tracing is on (RX_VK_RT, or the Graphics tab's Ray tracing rows). The device is made with the
// extensions and features where it has them whatever the rows say (a row turns on without a restart; RX_VK_RT=0 asks for
// none), and the game's memory pools get the build-input usage then (scene_buffer_usage, probed in scene_device_made).
#include "vk_builtin_spv.h"
#include "vk_rt.h"
#include "vk_program_hooks.h"   // (program_is_world_composite: the game side tells which program)
#include "settings/settings.h"   // (settings_start().rt_*: the Graphics tab's Ray tracing rows, rt::mode)

#include <climits>
#include <algorithm>
#include <atomic>
#include <deque>
#include <chrono>
#include <cmath>
#if defined(__SSE2__) || defined(_M_X64)
#include <emmintrin.h>
#endif
#include <cstdlib>
#include <cstring>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "dlss_actor.h"   // (the skinned draws' vertex layouts, as the upscalers' actor motion names them)
#include "vk_gprof.h"
#include "vk_jobs.h"
#include "settings/options.h"   // (scene_rgba16f: the scene buffer's format, rt::scene_format)
#include "rt_budget.h"
#include "rt_fetch_rule.h"
#include "rt_refit.h"
#include "rt_remember.h"
#include "vk_rt_emitters.h"
#include "vk_rt_hit.h"
#include "vk_rt_omm.h"
#include "vk_shader.h"
#include "vk_temporal.h"   // (longshot, #1449: temporal_capture_program, the motion capture's programs kept at their translation)
#include "vk_texture.h"
#include "gpu_clock.h"

#include "shaders/rt_scene_debug_comp_spv.h"
#include "shaders/rt_scene_debug_full_comp_spv.h"
#include "shaders/rt_scene_debug_full_rgba_comp_spv.h"
#include "shaders/rt_scene_debug_rgba_comp_spv.h"
#include "shaders/rt_scene_mean_array_comp_spv.h"
#include "shaders/rt_scene_mean_ground_comp_spv.h"
#include "shaders/rt_scene_mean_comp_spv.h"
#include "shaders/rt_scene_emission_comp_spv.h"
#include "shaders/rt_scene_mesh_comp_spv.h"
#include "shaders/rt_scene_cut_comp_spv.h"
#include "shaders/rt_scene_cut_holes_comp_spv.h"
#include "shaders/rt_scene_omm_comp_spv.h"
#include "shaders/rt_scene_omm_shape_comp_spv.h"
#include "shaders/rt_scene_skin_comp_spv.h"
#include "shaders/rt_scene_terrain_comp_spv.h"
#include "vk_rt_gpu_time.h"   // (RX_VK_RT_LOG: the passes' GPU time, by name)
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {
// (longshot, a stutter: built through the pipeline cache kept across runs, with the turn and Intel's gate the game's
// compute pipelines take. Made with none, each pass was compiled again at every start, on the render thread, inside the
// first frame that wanted it)
VkResult shared_compute_pipeline(const VkComputePipelineCreateInfo* ci, VkPipeline* out);   // (vk_draw.cpp)
} // namespace mkwvk

namespace mkwvk {
uint64_t fallback_records_now();   // (vk_draw.cpp: the mesh fallback's records buffer, the last fallback draw's on this thread)
uint32_t stage_cbuf_word(const NvnState& s, const Stage& st, uint32_t index, uint32_t offset);   // (vk_shader.cpp)
}

namespace mkwvk::rt {

// (vk_rt.h's makers' helpers: here, after vk_work.h, as no header calls vkDestroy*)
TempSetLayout::~TempSetLayout() {
    if (set) vkDestroyDescriptorSetLayout(dev.device, set, nullptr);
}
void unmake(VkPipeline& p) {
    if (p) vkDestroyPipeline(dev.device, p, nullptr), p = VK_NULL_HANDLE;
}
void unmake(VkPipelineLayout& l) {
    if (l) vkDestroyPipelineLayout(dev.device, l, nullptr), l = VK_NULL_HANDLE;
}
void unmake(VkSampler& s) {
    if (s) vkDestroySampler(dev.device, s, nullptr), s = VK_NULL_HANDLE;
}

namespace {
std::atomic<int> latched{-1};   // (the rows as the frame in progress took them: latch_mode, at each present)
std::atomic<uint64_t> mode_changes{0};
std::atomic<bool> ever_on{false};   // (a frame had a row on since the start or since scene_idle let everything go: scene_idle)
std::atomic<uint64_t> sent_at_present[64];   // (the timeline value sent when each present came, by frame number: retired_done)
/// RX_VK_RT over the Graphics tab's Ray tracing rows (the game's settings rt_*, as the game holds them now: the rows change while
/// the game runs). Before the game's first snapshot: 0. And 0, whatever either says, on a device without ray tracing
/// (scene_supported): no part of it does anything there
inline bool deck_ultra_wanted() {
    return dev.policy.deck_ultra ||
           (dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU &&
            gpu_clock::deck_apu(dev.props.deviceName));
}
int live_mode() {
    if (!scene_supported()) return 0;
    if (deck_ultra_wanted()) return 0;
    static const int env = getenv("RX_VK_RT") ? atoi(getenv("RX_VK_RT")) : -1;
    int m = env;
    if (env < 0) {
        if (!settings_start_ready()) return 0;
        const LsSettings& s = settings_now();
        m = (s.rt_ambient_occlusion ? kAO : 0) | (s.rt_sun_shadows ? kShadow : 0) | (s.rt_global_illumination ? kGI : 0) | (s.rt_reflections ? kRefl : 0) |
            (s.rt_lantern_lights ? kLanterns : 0) | (s.rt_lamp_shadows ? kLamps : 0);
    }
    static const bool killed = [] {
        const char* e = getenv("RX_VK_RT_LANTERNS");
        return e && *e == '0';
    }();
    if (killed) m &= ~kLanterns;
    return (m & kGI) ? m : m & ~kLanterns;   // (the lantern lights reach the picture through global illumination's term: without it they are nothing to look for)
}
}   // namespace

// (the rows are kept for the whole of a frame: they come from the game's thread at any time, and a part that took a draw in at
// the start of a frame must see it out)
int mode() {
    const int l = latched.load(std::memory_order_relaxed);
    return l >= 0 ? l : live_mode();
}

bool retired_done(uint64_t frame, uint64_t now) {
    if (now <= frame + 8) return false;
    if (now - frame >= 60) return true;   // (its place in the ring is taken: long gone)
    const uint64_t sent = sent_at_present[(frame + 1) & 63].load(std::memory_order_relaxed);
    return vk_timeline_completed() >= sent;
}

bool frame_finished(uint64_t frame, uint64_t now) {
    if (!frame) return true;
    if (now < frame + 2) return false;   // (the present after it has stored its timeline value by the frame after that)
    if (now - frame >= 60) return true;
    return vk_timeline_completed() >= sent_at_present[(frame + 1) & 63].load(std::memory_order_relaxed);
}

void rt_resample(VkCommandBuffer cmd, VkImage src, uint32_t src_w, uint32_t src_h, VkImage dst, uint32_t dst_w, uint32_t dst_h, VkFilter filter) {
    if (!src || !dst || !src_w || !src_h || !dst_w || !dst_h) return;
    VkMemoryBarrier2 m{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
    m.srcStageMask = m.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    m.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
    m.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    VkDependencyInfo d{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    d.memoryBarrierCount = 1, d.pMemoryBarriers = &m;
    vkCmdPipelineBarrier2(cmd, &d);   // (the old image's last writes, the new one's clear)
    VkImageBlit b{};
    b.srcSubresource = b.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    b.srcOffsets[1] = {(int32_t)src_w, (int32_t)src_h, 1};
    b.dstOffsets[1] = {(int32_t)dst_w, (int32_t)dst_h, 1};
    vkCmdBlitImage(cmd, src, VK_IMAGE_LAYOUT_GENERAL, dst, VK_IMAGE_LAYOUT_GENERAL, 1, &b, filter);
    vkCmdPipelineBarrier2(cmd, &d);   // (before the passes that read it)
}

void latch_mode() {
    sent_at_present[texture_frame_no() & 63].store(vk_timeline_sent(), std::memory_order_relaxed);
    const int m = live_mode();
    if (latched.exchange(m, std::memory_order_relaxed) != m) {
        mode_changes.fetch_add(1, std::memory_order_relaxed);
        logf("vk: rt: the Ray tracing rows now: bits %d (1 ambient occlusion, 2 sun shadows, 4 global illumination, 8 reflections, 16 lamp shadows, 32 lantern lights)", m);
    }
}

uint64_t mode_epoch() { return mode_changes.load(std::memory_order_relaxed); }
std::atomic<uint64_t> area_loads{0};   // (the static shadow map drawn again after a loading screen: let_statics_go)
uint64_t history_epoch() {
    return mode_changes.load(std::memory_order_relaxed) * 4 + area_loads.load(std::memory_order_relaxed) * 2 + (scene_rgba16f() ? 1 : 0);
}

const char* debug_view() {
    static const char* v = getenv("RX_VK_RT_DEBUG") ? getenv("RX_VK_RT_DEBUG") : "";
    return v;
}

namespace {
// (VK_EXT_transform_feedback: a draw whose vertex rule is not known here (particles, instanced models) is run once more with
// its own vertex stage, its clip positions captured: xfb_capture)
bool xfb_asked = false, xfb_ok = false;
/// The falling leaves (Kokiri's): the game draws them over the lit scene, depth tested and not written, and in none of its
/// sun cascades, so its own light gives them no shadow. The program whose scene draws are captured by transform feedback
/// for the sun's rays alone (kBlocker: no reflection, GI bounce or AO ray meets them), each frame, placed in the next
/// frame's top level (they are drawn after this frame's), and cut by their quad's texture alpha (leaf_note): an instanced
/// quad its vertex stage places from the game's particle buffers (found by per-draw readback at the Kokiri spawn;
/// 4a91d92f1b5a8d3e is the leaves lying on the path)
constexpr uint64_t kLeafProgram = 0x5bea5f63bbd3d665ull;
bool leaf_program(uint64_t key) { return key == kLeafProgram; }
VkPhysicalDeviceTransformFeedbackFeaturesEXT f_xfb{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TRANSFORM_FEEDBACK_FEATURES_EXT};
thread_local bool xfb_wanted = false;   // (this thread's last draw: its capture asked for, scene_xfb_wanted)
thread_local bool native_wanted = false;   // (this thread's last native mesh draw: its capture asked for, scene_mesh_capture_wanted)

// ---- the device ---------------------------------------------------------------------------------------------------------
bool asked = false;                 // (the extensions are in the device's list)
std::atomic<bool> traces{false};    // (and their features and functions are there: scene_supported)
VkPhysicalDeviceAccelerationStructureFeaturesKHR f_as{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_FEATURES_KHR};
VkPhysicalDeviceRayQueryFeaturesKHR f_rq{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_QUERY_FEATURES_KHR};
// (the extension's functions, loaded here and not in vk_loader.h: nothing else calls them)
PFN_vkCreateAccelerationStructureKHR as_create = nullptr;
PFN_vkDestroyAccelerationStructureKHR as_destroy = nullptr;
PFN_vkGetAccelerationStructureBuildSizesKHR as_sizes = nullptr;
PFN_vkCmdBuildAccelerationStructuresKHR as_build = nullptr;
PFN_vkGetAccelerationStructureDeviceAddressKHR as_address = nullptr;
bool omm_asked = false, omm_ok = false;   // (VK_EXT_opacity_micromap: listed and asked for; its feature and functions there)
VkPhysicalDeviceOpacityMicromapFeaturesEXT f_omm{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_OPACITY_MICROMAP_FEATURES_EXT};
PFN_vkCreateMicromapEXT mm_create = nullptr;
PFN_vkDestroyMicromapEXT mm_destroy = nullptr;
PFN_vkCmdBuildMicromapsEXT mm_build = nullptr;
PFN_vkGetMicromapBuildSizesEXT mm_sizes = nullptr;
// (VK_KHR_ray_tracing_position_fetch: a hit's triangle read from its bottom level, for a normal a hit. The bottom levels are
// then built with ALLOW_DATA_ACCESS)
bool fetch_asked = false, fetch_ok = false;
VkPhysicalDeviceRayTracingPositionFetchFeaturesKHR f_fetch{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_TRACING_POSITION_FETCH_FEATURES_KHR};
VkBuildAccelerationStructureFlagsKHR data_access() { return fetch_ok ? (VkBuildAccelerationStructureFlagsKHR)VK_BUILD_ACCELERATION_STRUCTURE_ALLOW_DATA_ACCESS_KHR : 0; }
uint32_t scratch_align = 256;       // (minAccelerationStructureScratchOffsetAlignment)

int env_int(const char* name, int unset) {
    const char* e = getenv(name);
    return e && *e ? atoi(e) : unset;
}

// ---- what is kept -------------------------------------------------------------------------------------------------------
/// A bottom level's identity: the triangles a draw takes from the game's buffers (GPU addresses)
struct Geo {
    uint64_t vbuf = 0, vsize = 0;   // (the position's vertex stream)
    uint64_t ibuf = 0;              // (the draw's first index)
    uint32_t stride = 0, pos = 0;   // (bytes: a vertex, the position in it)
    int32_t count = 0, base_vertex = 0;
    uint8_t itype = 0;              // (1: 16-bit indices, 2: 32-bit)
    uint8_t half = 0;               // (the position is RGBA16F, else RGB32F)
    bool operator==(const Geo& o) const {
        return vbuf == o.vbuf && vsize == o.vsize && ibuf == o.ibuf && stride == o.stride && pos == o.pos && count == o.count &&
               base_vertex == o.base_vertex && itype == o.itype && half == o.half;
    }
};
uint64_t mix(uint64_t h, uint64_t v) {
    h ^= v + 0x9e3779b97f4a7c15ull + (h << 6) + (h >> 2);
    return h * 0xff51afd7ed558ccdull;
}
/// A coordinate's step for a place's key: the nearest whole number (ties to even), one cvtsd2si where std::llround is a
/// call into libm, 21 of them an instance. Every key of a kind is made by this alone, so the keys still agree
inline int64_t key_round(double v) {
#if defined(__SSE2__) || defined(_M_X64)
    return _mm_cvtsd_si64(_mm_set_sd(v));
#else
    return std::llrint(v);
#endif
}
struct GeoHash {
    size_t operator()(const Geo& g) const {
        uint64_t h = 0x5bd1e995;
        for (uint64_t v : {g.vbuf, g.vsize, g.ibuf, (uint64_t)g.stride << 32 | g.pos, (uint64_t)(uint32_t)g.count << 32 | (uint32_t)g.base_vertex,
                           (uint64_t)g.itype << 8 | g.half})
            h = mix(h, v);
        return (size_t)h;
    }
};

struct Blas {
    VkAccelerationStructureKHR as = VK_NULL_HANDLE;
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    uint64_t address = 0, bytes = 0, scratch = 0;
    uint32_t vertices = 0;   // (a skinned draw's: the vertices it reaches from its base vertex, its largest index + 1)
    uint64_t vertices_gen = 0;   // (memory_generation when `vertices` was read: indices written since are read again)
    uint32_t gen = 0;        // (memory_generation when it was built: its buffers written since are built again)
    uint64_t params = 0;     // (a terrain patch's: what it was last built from, hashed)
    uint64_t used = 0;       // (the frame a draw last asked for it)
    uint64_t built = 0;      // (the frame it was last built; 0: never, it is in no top level)
    uint64_t queued = 0;     // (the frame its build was last recorded)
    uint64_t retry = 0;      // (not made: tried again from this frame)
    uint64_t clean = 0;      // (the frame its streams were last found not written since gen: asked once a frame, not once an instance)
    uint32_t rebuilds = 0;
    VkMicromapEXT mm = VK_NULL_HANDLE;   // (an alpha-tested model's: its triangles' opacity, built with it)
    VkBuffer mm_buffer = VK_NULL_HANDLE;
    VmaAllocation mm_memory = nullptr;
    uint64_t mm_scratch = 0;
    bool cut = false;        // (made for a build with a micromap)
    bool shown = false;      // (the scene's pre-pass has drawn this geometry)
    // (a skinned object's: the mean of its bones' positions in the world when last drawn, the frame it was, the frames it was
    // drawn on. Its draws are matched to it by that place, so the same object keeps its own bottom level whatever the game
    // draws or leaves out before it)
    float anchor[3]{};
    uint64_t drawn = 0;
    uint32_t seen = 0;
    // (a skinned object's refit, rt_refit.h: built with ALLOW_UPDATE, what its last full build was of and when, the memory
    // generation then (its index stream written since: built again in full), and an update's scratch)
    bool updatable = false;
    rt::refit::Shape full_shape;
    uint64_t full_at = 0, full_gen = 0, update_scratch = 0;
};

/// A skinned draw's vertex layout and palette (dlss_actor.h's names; vk_draw.cpp skin_check's rules)
struct Skin {
    uint64_t bones = 0;      // (the palette: 3 x 4 row-major matrices)
    uint32_t nbones = 0, formats = 0, sets = 0;
    uint32_t joints[2]{}, weights[2]{};
};

/// shaders/rt_scene_terrain.comp's push constants
struct TerrainPush {
    uint64_t vertices, result;
    float place[4], corners[4], uv[4], eye[4], morph[4], height[2];
    uint32_t stride, count;
};
static_assert(sizeof(TerrainPush) == 112, "rt_scene_terrain.comp's push constants");

/// An alpha-tested draw's cut (shaders/rt_scene_cut.comp): where its texture coordinates are, how the vertex stage passes
/// them, the texture whose alpha the fragment stage tests and against what
struct Cut {
    uint64_t buf = 0, size = 0;       // (the coordinates' vertex stream)
    uint32_t stride = 0, offset = 0;
    uint32_t format = 0;              // (NVN's; 0: no cut known, whole triangles)
    uint32_t tex = 0;                 // (the texture's handle)
    float m[6]{1, 0, 0, 1, 0, 0};
    float threshold = 0.5f;
};
/// shaders/rt_scene_cut.comp's push constants
struct CutPush {
    uint64_t vertices, indices, data, triangles;
    float m[6], threshold;
    uint32_t vskew, iskew, stride, vbytes, base_vertex, count, format, level, wide;
};
static_assert(sizeof(CutPush) == 96, "rt_scene_cut.comp's push constants");
struct CutJob {
    CutPush push;
    VkImageView view;
    bool holes = false;   // (a terrain patch's: its positions and the patch's map of holes, shaders/rt_scene_cut.comp's HOLES)
};
constexpr uint32_t kHoles = 0x100;   // (Cut::format of a terrain patch: no NVN format)

/// A draw of the frame's scene: its geometry and where it is
struct Note {
    uint32_t ground = 0;   // (a terrain patch's: its map's texture id, the key of its material, ground_map)
    Geo g;
    Cut c;
    float m[12];             // (object to world, 3 x 4 row major, its origin added; a skinned draw's: the origin alone)
    uint64_t program = 0;
    bool skinned = false, terrain = false;
    uint8_t mask = 0x01;     // (vk_rt.h's kOpaque, kCutout, kSkinned)
    bool ccw = false;        // (the draw's front face is counter-clockwise)
    bool cascade = false;    // (drawn into one of the sun's cascades, not the scene)
    bool late = false;       // (drawn after its frame's top level was built: carried)
    std::vector<uint8_t> palette;   // (a skinned draw carried from the frame before: its bones as they were then)
    Skin k;
    TerrainPush t;           // (a terrain patch's: all but the addresses)
    uint32_t tex = 0;        // (and its height texture's handle, its strip's restart index)
    uint32_t restart = 0;
    // (a note kept past its draw (the static shadow map's, carried): memory_generation and the frame when noted. Its streams
    // written since may hold other geometry (another area's, after a teleport): scene_tlas checks before it builds from them)
    bool checked = false;
    uint32_t noted = 0;
    uint64_t noted_frame = 0;
    uint64_t object = 0;     // (its object block's address: a tinted record's key with the geometry, material_note)
    // (scene_tlas's own, of a note kept from frame to frame (the static shadow map's 3400 at the Kokiri spawn): its place's keys
    // and cells, made once and held while the geometry's hash (k_geo) and the matrix (k_m) are what they were made from; and its
    // bottom level's entry in S.blas, held while no entry was erased since (S.blas_epoch). A copy of the note takes them along)
    mutable uint64_t k_geo = 0, k_place = 0, k_near = 0;
    mutable int64_t k_cell[3]{};
    mutable float k_m[12]{};
    mutable bool keyed = false;
    mutable Blas* k_blas = nullptr;
    mutable uint64_t k_blas_epoch = 0;
};

/// A static model the camera's pass drew, kept for the frames it does not: a caster out of view (scene_tlas)
struct Remembered {
    Note n;
    uint64_t seen = 0;     // (the frame the camera's pass last drew it at this place)
    uint32_t frames = 0;   // (how many it has: what moves is at a place for one)
};

/// A strip's triangles as a list, in a buffer of ours
struct Strip {
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    uint64_t address = 0, retry = 0;
    uint64_t used = 0;       // (the last frame a patch of it was built: prune_caches)
    uint32_t count = 0, vertices = 0;
};
struct TerrainJob {
    TerrainPush push;
    VkImageView view;
};

/// shaders/rt_scene_mesh.comp's push constants
struct MeshPush {
    float inv_vp[16];
    uint64_t records, result, count;
    uint32_t words, cap, pos, header;
    uint64_t pool;                   // (a static shadow map's draw: the area's pool, header bit 30)
    uint32_t pool_bytes;
    float most_edge;                 // (a triangle with a longer edge is left out, 2 m a falling leaf's; 0: none: mesh_edge)
};
static_assert(sizeof(MeshPush) == 120, "rt_scene_mesh.comp's push constants");
/// A mesh program's record words as the shaders that read its fallback records take them (rt_scene_mesh.comp, rt_scene_omm.comp,
/// rt_hit_uvhash.comp: record_word): the top bit set when the records lie line after line (soa, upstream
/// #906's default: RX_VK_MESH_FB_LAYOUT). Read as record after record, every mesh-shader draw's corners were the validity
/// words of other records: no foliage, no tree's leaves in the structure (Kokiri's agreement with the raster depth 56 %, 87 %
/// with RX_VK_MESH_FB_LAYOUT=aos)
uint32_t record_words(const Program& p) {
    return p.fallback_record_words | (mesh_fallback_layout() == 1 ? 0x80000000u : 0u);
}
/// A triangle rt_scene_mesh.comp builds (the mesh-shader foliage, a captured draw; not the static
/// shadow map's pool) with an edge longer than this (30 m; 2 m for a falling leaf's draw) is left out: a corner its stage
/// parks off the view makes one that spans the area. 0: no check
constexpr float kMeshEdge = 30.0f;
float mesh_edge() { return kMeshEdge; }
/// A mesh draw across frames (its program and which draw of it in the frame): its bottom level, the corners it is sized for
struct MeshEntry {
    Blas b;
    uint32_t slot = 0, cap = 0;
    uint32_t material = 0;           // (a card's: its array texture's record in the materials)
    bool ccw = false;                // (the draw's front face is counter-clockwise)
    uint64_t program = 0;
    bool cascade = false;            // (a draw of one of the sun's cascades: a caster as the sun sees it)
    uint32_t which = 0;              // (and which cascade: each culls the same programs apart)
    bool xfb = false;                // (captured by transform feedback: scene_xfb_end)
    bool pooled = false;             // (a mesh draw of the static shadow map: its triangles in the area's pool, capture_static_mesh)
    bool leaf = false;               // (a falling leaf's draw, leaf_note: kBlocker, cut by its quad's micromap)
    uint64_t leaf_cut = 0;           // (that micromap's key in State::leaf_cuts; 0: whole triangles)
    bool leaf_omm = false;           // (its bottom level was made with that micromap)
    uint64_t captured = 0;           // (the frame it was: its count is read back a few frames on)
    uint64_t noted = 0;              // (the last frame a draw of it was taken: what no frame took in a while is let go)
    bool cards = false;              // (its bottom level has an opacity micromap)
    hit::Region alpha;               // (or its cards' bits, rt::hit, where the device has none: made with the capture, kept as long as the bottom level)
    hit::Why alpha_why = hit::Why::kSolidMesh;   // (and why it has none: the census, RX_VK_RT_LOG)
    VkMicromapEXT mm = VK_NULL_HANDLE;
    VkBuffer mm_buffer = VK_NULL_HANDLE;
    VmaAllocation mm_memory = nullptr;
    uint64_t mm_scratch = 0;
};
struct MeshDraw {
    uint64_t key, offset;
    uint32_t cap;
    bool cards;
    uint64_t omm;                    // (in the micromaps' arena: its triangles' states, then their VkMicromapTriangleEXT)
    bool kept = false;               // (not captured this frame: its bottom level of a frame before stands)
    uint64_t vertices = 0, states = 0;   // (a pooled draw's: where its triangles and their opacity are; 0: in the frame's arenas)
};
/// shaders/rt_scene_omm.comp's push constants
struct OmmPush {
    uint64_t records, data, triangles;
    uint32_t words, count, uv, header;
    float threshold, lod;
};
static_assert(sizeof(OmmPush) == 48, "rt_scene_omm.comp's push constants");

constexpr uint32_t kMaterials = 4096;   // (records in the materials' buffer: 64 KB, one vkCmdUpdateBuffer)
struct Material {
    uint32_t slot = 0;       // (0: not known, grey)
    uint64_t used = 0;       // (the last frame a draw or an instance of it asked: prune_caches)
    // (the programs whose draw of it had no albedo, and the frame each is asked again: the pre-pass's program samples a
    // pattern to fade by and found nothing; held off as one, it kept the lighting's draw of the same frame from being asked)
    uint64_t prog[2]{}, retry[2]{};
};
struct MeanJob {
    uint32_t slot;
    nvn_tex tex;             // (the texture as the game registered it: its view is asked again when the mean is taken, a
    nvn_view view;           // frame on, since the cache's textures come and go between)
    bool has_view;
    bool array = false;      // (an array texture, every layer of it: the mesh draws' cards)
    float tint[3] = {1, 1, 1};   // (the draw's colour times the albedo: material_tint)
};
/// A glowing material's emission (shaders/rt_scene_emission.comp): its mask texture's mean times the colour the CPU found
struct EmissionJob {
    uint32_t slot;
    nvn_tex tex;
    nvn_view view;
    bool has_view;
    float scale[4];
};
/// A terrain patch's material: its map's ids through its layers' table to the means of the ground's albedo array
/// (shaders/rt_scene_mean_ground.comp)
struct GroundJob {
    uint32_t slot;
    nvn_tex albedo, map;
    nvn_view albedo_view, map_view;
    bool albedo_has_view, map_has_view;
    uint32_t table[31];
};

/// shaders/rt_scene_skin.comp's push constants
struct SkinPush {
    float origin[4];
    uint64_t vertices, bones, result;
    uint32_t nbones, stride, count, pos, sets, joints[2], weights[2], formats;
};
static_assert(sizeof(SkinPush) == 80, "rt_scene_skin.comp's push constants");

struct Camera {
    bool valid = false;
    float vp[16]{};          // (world to clip, row major: clip = M * position)
    float eye[3]{};
    uint32_t width = 0, height = 0;
};

enum Reason { R_TAKEN, R_MESH, R_INDIRECT, R_ARRAYS, R_PRIM, R_INSTANCED, R_INDEX8, R_FORMAT, R_LAYOUT, R_SKINNED, R_BLOCK, R_CAPTURE, R_COUNT };
const char* const reason_names[R_COUNT] = {"taken", "mesh shader", "indirect", "not indexed", "not triangles", "instanced",
                                           "8-bit indices", "position format", "vertex layout", "skinned", "no object block",
                                           "not captured"};

struct Dead {
    uint64_t frame;
    std::function<void()> free;
};

constexpr uint32_t kMeshSlots = 1024, kMeshSlotWords = 128;   // (a draw's count, then its first triangle's records)
/// The mesh draws' slots in the counts buffer (1 to kMeshSlots - 1; 0 is none). A slot let go is given again once the frames that
/// may still write or read it back are done (kMeshSlotQuiet), so a long session's areas never run out of them
struct MeshSlots {
    static constexpr uint64_t kMeshSlotQuiet = 8;
    uint32_t next = 1;
    std::vector<std::pair<uint64_t, uint32_t>> free;   // (the frame it was let go, the slot)
    /// A slot for a draw seen at this frame, 0 when every one is taken
    uint32_t take(uint64_t frame) {
        for (size_t i = 0; i < free.size(); i++)
            if (frame >= free[i].first + kMeshSlotQuiet) {
                const uint32_t slot = free[i].second;
                free[i] = free.back(), free.pop_back();
                return slot;
            }
        return next < kMeshSlots ? next++ : 0;
    }
    void give(uint32_t slot, uint64_t frame) {
        if (slot) free.push_back({frame, slot});
    }
};

struct State {
    std::recursive_mutex mu;
    // this frame's scene
    uint64_t frame = ~0ull;          // (texture_frame_no the notes are of)
    std::vector<Note> notes;
    std::vector<Note> late, carried;   // (drawn after this frame's top level was built; and those of the frame before, for this one's)
    std::unordered_set<uint64_t> geos; // (the geometries noted this frame, outside the cascades)
    uint64_t cam_block = 0;            // (the scene's camera block: a layer of the scene is drawn with the same)
    VkBuffer palettes = VK_NULL_HANDLE;   // (the carried skinned draws' palettes, written each frame they are used)
    VmaAllocation palettes_memory = nullptr;
    uint64_t palettes_address = 0;
    Texture* depth = nullptr;        // (the scene's depth target: the notes' draws wrote it)
    uint32_t depth_level = 0, depth_layer = 0;
    uint64_t area = 0;
    Camera cam;
    uint64_t cam_addr = 0, cam_gen = ~0ull;   // (the last camera block read, and ub_generation then: read once a change)
    uint32_t cam_w = 0, cam_h = 0;
    bool cam_ok = false;
    Camera cam_read;
    uint32_t reasons[R_COUNT]{};
    // the structures
    std::unordered_map<Geo, Blas, GeoHash> blas;
    std::unordered_map<uint64_t, Remembered> remembered;   // (by geometry and place, as `placed`)
    // (the casters of the game's static sun shadow map: what it draws into its 12288 x 12288 depth target when an area loads,
    // kept for the area: scene_note_draw)
    std::vector<Note> statics;
    std::vector<size_t> statics_gone;   // (statics whose memory was written since noted: erased before the next frame's pass)
    std::unordered_set<uint64_t> static_keys;
    uint64_t static_frame = 0;   // (the frame of the last such draw: a new batch after a pause and a loading screen is another area's)
    bool static_merge = false;   // (the batch now is the same area's map drawn again in part: joins the set, no mesh captures)
    uint64_t static_added = 0;   // (casters the batch now added to the set: its log line)
    uint64_t static_left[R_COUNT]{}, static_draws = 0, static_mesh = 0;   // (the batch's draws: all, mesh draws, left out by reason)
    // (the static shadow map's mesh draws: captured once when the area loads into a pool that lasts the area)
    VkBuffer pool = VK_NULL_HANDLE;
    VmaAllocation pool_memory = nullptr;
    uint64_t pool_address = 0, pool_bytes = 0;
    bool pool_tried = false, pool_reset = true;
    std::vector<uint64_t> static_mesh_keys;
    std::unordered_map<uint64_t, uint32_t> static_mesh_nth;
    bool mesh_static = false;   // (the mesh draw noted is one of the static shadow map's)
    uint64_t static_mesh_asked = 0, static_mesh_done = 0;
    float remembered_eye[3]{};                             // (the camera's place the frame before: a jump is another place)
    uint64_t st_remembered = 0;
    uint64_t st_remembered_unseen = 0;   // (remembered models let go: in the view and not drawn)
    std::unordered_map<uint64_t, Blas> skins;   // (the skinned draws' own, by geometry and which draw of it in the frame)
    // (a skinned geometry's objects, their keys in `skins`; and the draw each was last drawn by, to place it out of view)
    std::unordered_map<uint64_t, std::vector<uint64_t>> skin_keys;
    std::unordered_map<uint64_t, Note> skin_notes;
    uint64_t skin_serial = 0, st_skin_kept = 0;
    uint64_t blas_bytes = 0;
    VkBuffer arena = VK_NULL_HANDLE;            // (the frame's skinned vertices, three floats each)
    VmaAllocation arena_memory = nullptr;
    uint64_t arena_address = 0, arena_bytes = 0;
    VkPipeline skin = VK_NULL_HANDLE;
    VkPipelineLayout skin_layout = VK_NULL_HANDLE;
    bool skin_tried = false;
    std::unordered_map<Geo, Strip, GeoHash> strips;   // (the terrain's strips as triangle lists)
    VkPipeline terrain = VK_NULL_HANDLE;
    VkPipelineLayout terrain_layout = VK_NULL_HANDLE;
    bool terrain_tried = false;
    VkSampler linear = VK_NULL_HANDLE;
    std::unordered_map<uint64_t, Material> geo_material;   // (by geometry: its material's slot)
    // (by geometry and object block: a tinted draw's slot, the green rupee's apart from the blue one's of the same model)
    std::unordered_map<uint64_t, uint32_t> object_material;
    std::unordered_map<uint32_t, uint32_t> tex_slot;       // (by texture id: the slot its mean is in)
    std::unordered_map<uint64_t, uint32_t> tint_slot;      // (by texture id and tint: a tinted mean's slot)
    std::vector<MeanJob> mean_jobs;
    std::vector<EmissionJob> emission_jobs;
    struct EmissionLast {
        float scale[3];
        uint64_t frame;
    };
    std::unordered_map<uint32_t, EmissionLast> emission_last;   // (by material slot: what its record was last written from)
    std::unordered_map<uint32_t, uint64_t> emission_owner;      // (by material slot: the geometry whose glow it holds)
    struct Glow {
        float falloff;
        uint64_t used;
    };
    std::unordered_map<uint64_t, Glow> glow_falloff;            // (glow_falloff's, by geometry, point and radius)
    VkPipeline emission = VK_NULL_HANDLE;
    VkPipelineLayout emission_layout = VK_NULL_HANDLE;
    bool emission_tried = false;
    uint64_t st_emission = 0;
    std::unordered_map<uint32_t, MeanJob> slot_mean;            // (by material slot: the mean asked for it, its texture)
    std::vector<GroundJob> ground_jobs;
    GroundJob ground_known{};    // (the ground's albedo array and its ids' layers, one for every patch: from the first lit
    bool ground_seen = false;    // draw that samples the array, c47fca91e9571382's; most patches' programs sample the map alone)
    std::unordered_map<uint32_t, uint32_t> ground_slot;   // (by a terrain patch's map's texture id: its material's slot)
    VkPipeline ground = VK_NULL_HANDLE;
    VkPipelineLayout ground_layout = VK_NULL_HANDLE;
    bool ground_tried = false;
    uint32_t materials_next = 1;
    VkBuffer materials = VK_NULL_HANDLE;
    VmaAllocation materials_memory = nullptr;
    VkPipeline mean = VK_NULL_HANDLE, mean_array = VK_NULL_HANDLE;
    VkPipelineLayout mean_layout = VK_NULL_HANDLE;
    bool mean_tried = false;
    VkSampler mips = VK_NULL_HANDLE;
    std::unordered_map<uint64_t, MeshEntry> meshes;   // (the mesh draws' own)
    std::unordered_map<uint64_t, uint32_t> mesh_nth;
    uint64_t native_pk = 0;   // (a native mesh draw's key whose capture was asked for: its draw's number is counted when it ran or not)
    bool native_pending = false;
    std::vector<MeshDraw> mesh_draws;                 // (this frame's, captured)
    bool mesh_pending = false;                        // (the draw being recorded is one to capture: scene_after_draw does)
    uint32_t mesh_uv = 0, mesh_tex = 0;               // (and, a card's: its texture coordinates' word in a record, its alpha texture's handle)
    bool mesh_ccw = false;                            // (its front face is counter-clockwise)
    bool mesh_cascade = false;                        // (it is one of a sun's cascade: by that pass's camera, mesh_block)
    uint64_t mesh_block = 0;
    uint32_t mesh_which = 0;                          // (and which of the frame's cascades, by cascade_blocks' order)
    std::vector<uint64_t> cascade_blocks;             // (the frame's cascades' camera blocks, in their order)
    uint64_t st_mesh_cascade = 0;
    bool mesh_shape = false;                          // (or no texture: a leaf's shape from the coordinates alone, against mesh_threshold)
    float mesh_threshold = 0.5f;
    VkPipeline omm_shape = VK_NULL_HANDLE;
    VkBuffer omm_arena = VK_NULL_HANDLE, omm_scratch = VK_NULL_HANDLE;
    VmaAllocation omm_arena_memory = nullptr, omm_scratch_memory = nullptr;
    uint64_t omm_arena_address = 0, omm_arena_bytes = 0, omm_arena_used = 0, omm_scratch_address = 0, omm_scratch_bytes = 0;
    VkPipeline omm = VK_NULL_HANDLE;
    VkPipelineLayout omm_layout = VK_NULL_HANDLE;
    bool omm_tried = false;
    uint64_t st_cards = 0;
    VkPipeline cut = VK_NULL_HANDLE;                  // (the alpha-tested models' opacity: rt_scene_cut.comp)
    VkPipeline holes = VK_NULL_HANDLE;                // (the terrain's holes: the same built with HOLES)
    uint64_t st_holes = 0;
    VkPipelineLayout cut_layout = VK_NULL_HANDLE;
    VkSampler repeat = VK_NULL_HANDLE;
    struct Placed {                                   // (the last top level's instances, for the debug picture's "what covers this")
        uint64_t program;
        int32_t count;
        uint8_t mask;
        char kind;
        float m[12];
    };
    std::vector<Placed> placed_now;
    uint64_t st_cut = 0, st_cut_built = 0;            // (cutout instances whose bottom level has a micromap; micromaps built)
    VkBuffer mesh_arena = VK_NULL_HANDLE;
    VmaAllocation mesh_arena_memory = nullptr;
    uint64_t mesh_arena_address = 0, mesh_arena_bytes = 0, mesh_arena_used = 0;
    // (the transform feedback captures: a frame's clip positions, 16 bytes a corner after 32 of header a draw)
    VkBuffer xfb = VK_NULL_HANDLE;
    VmaAllocation xfb_memory = nullptr;
    uint64_t xfb_address = 0, xfb_bytes = 0, xfb_used = 0;
    bool xfb_tried = false;
    struct XfbPending {
        bool on = false, begun = false;
        uint64_t pk = 0, at = 0;   // (its draw's key; where its capture is in the buffer)
        uint32_t corners = 0;
        float vp[16]{};            // (its pass's view-projection, row major)
        bool ccw = false;
        bool leaf = false;         // (a falling leaf's, leaf_note)
        uint64_t leaf_cut = 0;
    };   // (one a thread: xfb_pending, before xfb_note)
    struct XfbModule {
        VkShaderModule module = VK_NULL_HANDLE;
        uint64_t retry = 0;        // (0: asked of the program cache, not answered yet; else the frame to ask again)
        uint8_t asked = 0;         // (the scans that did not find it in the program cache: kXfbAsks, then it is given up)
        bool done = false;         // (settled: its module, or null for good, the stage being missing or not patchable)
        uint64_t used = 0;         // (the last frame a capture asked for it: prune_caches)
        uint64_t base = 0;         // (longshot, #1449: its program's id, mix(key, variant), when the entry's id is another)
        uint8_t extra = 0;         // (xfb_patch's extra: what else the stage captures)
    };
    std::unordered_map<uint64_t, XfbModule> xfb_modules;   // (by program key and variant: its vertex stage with the position captured)
    std::mutex xfb_mu;
    bool xfb_scanning = false;
    std::unordered_set<uint64_t> xfb_told;   // (the programs taken this way, each said once)
    // (the vertex stages of programs translated in this run that may be captured, by program key and variant, until asked
    // for: scene_program_translated. At most kXfbFresh of them, the oldest let go)
    std::unordered_map<uint64_t, std::vector<uint32_t>> xfb_fresh;
    std::deque<uint64_t> xfb_fresh_order;
    uint64_t st_xfb = 0, st_xfb_dropped = 0;
    VkBuffer mesh_counts = VK_NULL_HANDLE;            // (each mesh draw's count, written by the GPU, read here)
    VmaAllocation mesh_counts_memory = nullptr;
    uint32_t* mesh_counts_map = nullptr;
    uint64_t mesh_counts_address = 0;
    MeshSlots mesh_slots;
    VkPipeline mesh = VK_NULL_HANDLE;
    VkPipelineLayout mesh_layout = VK_NULL_HANDLE;
    bool mesh_tried = false;
    uint64_t st_mesh = 0, st_mesh_tris = 0, st_mesh_cap = 0, st_foliage = 0, st_mesh_kept = 0;
    uint64_t st_native_asked = 0, st_native_dropped = 0;   // (native mesh draws whose fallback was asked to run, and those it did not)
    VkAccelerationStructureKHR tlas = VK_NULL_HANDLE;
    VkBuffer tlas_buffer = VK_NULL_HANDLE;
    VmaAllocation tlas_memory = nullptr;
    uint64_t tlas_bytes = 0, tlas_scratch = 0;
    uint32_t tlas_capacity = 0;      // (instances it was sized for)
    VkBuffer instances = VK_NULL_HANDLE;
    VmaAllocation instances_memory = nullptr;
    uint64_t instances_address = 0;
    uint32_t instances_capacity = 0;
    VkBuffer scratch = VK_NULL_HANDLE;
    VmaAllocation scratch_memory = nullptr;
    uint64_t scratch_address = 0, scratch_bytes = 0;
    uint64_t tlas_frame = ~0ull;     // (the frame the top level was last asked for)
    bool tlas_ok = false;
    bool tlas_built = false;   // (S.tlas holds a build: the next frame may keep it when nothing changed)
    uint64_t st_tlas_kept = 0;   // (frames the top level of the frame before stood)
    uint64_t idle_frames = 0;    // (presents since the rows were last on: scene_idle)
    bool idle_freed = false;     // (and the acceleration structures let go)
    uint32_t tlas_count = 0;
    std::vector<Dead> dead;          // (what work in flight may still use: freed a few frames on)
    // the debug picture
    VkPipeline debug[2] = {};        // (a build for each scene format, rt_scene_format.h: made when the scene first has it)
    VkPipelineLayout debug_layout = VK_NULL_HANDLE;
    bool debug_tried[2] = {}, debug_common_tried = false;
    VkSampler point = VK_NULL_HANDLE;
    std::unordered_map<uint64_t, VkImageView> views;   // (by image, level, layer: the depth to sample, the colour to store)
    uint64_t views_gen = 0;
    VkBuffer counters = VK_NULL_HANDLE;
    VmaAllocation counters_memory = nullptr;
    uint32_t* counters_map = nullptr;
    uint32_t counters_last[8]{};
    uint64_t debug_frames = 0;
    // statistics (since the last status line)
    uint64_t frames = 0;             // (frames a top level was built in, since the start)
    uint64_t st_frames = 0, st_notes = 0, st_instances = 0, st_built = 0, st_rebuilt = 0, st_evicted = 0, st_waiting = 0;
    uint64_t st_refits = 0;   // (skinned bottom levels updated in place, not built again: rt_refit.h)
    uint64_t st_tris = 0, st_skins = 0, st_skin_tris = 0, st_terrain = 0, st_terrain_tris = 0;
    uint64_t st_masks[3]{};   // (instances placed: opaque, cutout, skinned)
    uint64_t st_offview = 0;  // (and those only a sun cascade drew: outside the camera's view)
    uint64_t st_leaves = 0;   // (falling leaves' draws captured, leaf_note)
    // (the falling leaves: their captured triangles in an arena of their own, kept for the next frame's top level (they are
    // drawn after this frame's is built), and each leaf quad's opacity micromap, made once from the quad's coordinates and
    // its texture's alpha, every captured triangle pointing at its quad's own triangle (the cut's index stream: 0, 1, 0, 1 ...
    // for a quad, 0 to n - 1 over and over for a leaf of n triangles))
    VkBuffer leaf_arena = VK_NULL_HANDLE;
    VmaAllocation leaf_arena_memory = nullptr;
    uint64_t leaf_arena_address = 0, leaf_arena_bytes = 0, leaf_arena_used = 0;
    bool leaf_tried = false;
    std::vector<MeshDraw> leaf_late, leaf_now;   // (captured this frame, for the next; captured the frame before, for this one)
    struct LeafCut {
        Cut c;
        uint64_t ibuf = 0;
        uint32_t itype = 2, prims = 0, base_vertex = 0;
        VkMicromapEXT mm = VK_NULL_HANDLE;
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        uint64_t scratch = 0, retry = 0;
        bool built = false;
        VkBuffer index = VK_NULL_HANDLE;   // (16-bit: captured triangle t points at the leaf's triangle t % prims)
        VmaAllocation index_memory = nullptr;
        uint64_t index_address = 0;
        uint64_t used = 0;                 // (the last frame a leaf drew or was placed with it: prune_caches)
    };
    std::unordered_map<uint64_t, LeafCut> leaf_cuts;
    uint64_t st_carried = 0;  // (draws carried from the frame before)
    uint64_t st_stale = 0;    // (kept notes let go: their streams written since noted, since the start)
    uint32_t gone_last = 0;   // (and in the frame before)
    uint64_t gap_from = 0;    // (the camera's last scene before the latest frames with none (a loading screen; the static
                              // shadow map's draws may come in them): what was noted by then is the area before's)
    uint64_t scene_frame = 0; // (the last frame the camera's scene was drawn in)
    uint64_t gap_at = 0;      // (the first frame after the latest frames with none)
    uint64_t gap_stale = 0;   // (statics noted before them let go since, their streams written: another area loaded there)
    uint64_t st_mat[7]{};     // (materials: lit draws asked, known, no textures, held off, looked up, means asked, means taken)
    uint64_t st_reasons[R_COUNT]{};
    uint64_t st_cascade_left[R_COUNT]{};              // (draws of the sun's cascades left out, by reason: casters the rays lack)
    std::unordered_set<uint64_t> cascade_left_keys;   // (their programs, each said once)
    int64_t st_ns = 0, st_note_ns = 0;
    uint64_t blas_epoch = 1;   // (counts the entries erased from `blas`: a note's held entry stands while it is the same)
    uint64_t st_note_frames = 0;
    uint64_t presents = 0;
    // diagnostics
    bool log_frame = false;          // (this frame's candidates are logged: RX_VK_RT_LOG, once, at the 200th frame with a scene)
    bool log_done = false;
    int lit_logged = 0;
};
State& st() {
    static State& s = *new State;   // (never destroyed: the process leaves with the device alive, as vk_temporal.cpp's)
    return s;
}

void later(State& S, std::function<void()> f) { S.dead.push_back({texture_frame_no(), std::move(f)}); }
void free_dead(State& S) {
    const uint64_t now = texture_frame_no();
    for (size_t i = 0; i < S.dead.size();) {
        if (retired_done(S.dead[i].frame, now)) {
            S.dead[i].free();
            S.dead[i] = std::move(S.dead.back());
            S.dead.pop_back();
        } else {
            i++;
        }
    }
}

uint64_t address_of(VkBuffer b) {
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = b;
    return vkGetBufferDeviceAddress(dev.device, &da);
}
/// A range of guest memory as this recording binds it (the pool, or its mirror), by its device address; 0: in no pool
uint64_t guest_address(uint64_t gpu, uint64_t size) {
    const BufferRef r = gpu_buffer_bind(gpu, size, false, false);   // (never a stream copy: it has no device address)
    if (!r) return 0;
    const uint64_t base = address_of(r.buffer);
    return base ? base + r.offset : 0;
}
uint64_t guest_of(uint64_t gpu) { return gpu < (1ull << 40) ? gpu : host->gpu_guest(gpu); }

void drop_blas(State& S, Blas& b) {
    if (!b.as) return;
    const VkAccelerationStructureKHR as = b.as;
    const VkBuffer buffer = b.buffer;
    const VmaAllocation memory = b.memory;
    later(S, [as, buffer, memory] {
        as_destroy(dev.device, as, nullptr);
        destroy_buffer(buffer, memory);
    });
    S.blas_bytes -= b.bytes;
    b.as = VK_NULL_HANDLE, b.buffer = VK_NULL_HANDLE, b.memory = nullptr, b.address = 0, b.bytes = 0, b.built = 0;
    b.updatable = false;   // (a new one is built in full first)
    if (b.mm) {
        const VkMicromapEXT mm = b.mm;
        const VkBuffer mb = b.mm_buffer;
        const VmaAllocation mo = b.mm_memory;
        later(S, [mm, mb, mo] {
            mm_destroy(dev.device, mm, nullptr);
            destroy_buffer(mb, mo);
        });
        b.mm = VK_NULL_HANDLE, b.mm_buffer = VK_NULL_HANDLE, b.mm_memory = nullptr;
    }
}

/// An acceleration structure of that size in a buffer of its own
bool make_as(VkAccelerationStructureTypeKHR type, uint64_t size, VkAccelerationStructureKHR& as, VkBuffer& buffer, VmaAllocation& memory,
             uint64_t* address) {
    if (!create_device_buffer(size, VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_STORAGE_BIT_KHR | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                              buffer, memory))
        return buffer = VK_NULL_HANDLE, memory = nullptr, false;
    VkAccelerationStructureCreateInfoKHR ci{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_CREATE_INFO_KHR};
    ci.buffer = buffer, ci.size = size, ci.type = type;
    if (as_create(dev.device, &ci, nullptr, &as) != VK_SUCCESS) {
        destroy_buffer(buffer, memory);
        return as = VK_NULL_HANDLE, buffer = VK_NULL_HANDLE, memory = nullptr, false;
    }
    if (address) {
        VkAccelerationStructureDeviceAddressInfoKHR ai{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_DEVICE_ADDRESS_INFO_KHR};
        ai.accelerationStructure = as;
        *address = as_address(dev.device, &ai);
    }
    return true;
}

/// The triangles of g as a build's geometry (the addresses: 0 for the size query)
VkAccelerationStructureGeometryKHR geometry_of(const Geo& g, uint64_t vertices, uint64_t indices) {
    VkAccelerationStructureGeometryKHR geo{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR};
    geo.geometryType = VK_GEOMETRY_TYPE_TRIANGLES_KHR;
    geo.flags = VK_GEOMETRY_OPAQUE_BIT_KHR;
    auto& t = geo.geometry.triangles;
    t.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_TRIANGLES_DATA_KHR;
    t.vertexFormat = g.half ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_R32G32B32_SFLOAT;
    t.vertexData.deviceAddress = vertices ? vertices + g.pos : 0;
    t.vertexStride = g.stride;
    t.maxVertex = (uint32_t)std::min<uint64_t>(g.vsize / g.stride, UINT32_MAX) - 1;
    t.indexType = g.itype == 1 ? VK_INDEX_TYPE_UINT16 : VK_INDEX_TYPE_UINT32;
    t.indexData.deviceAddress = indices;
    return geo;
}

// ---- the opacity micromaps' layout --------------------------------------------------------------------------------------
/// An opacity micromap's data and its VkMicromapTriangleEXT array must each start at a multiple of 256 bytes
/// (VUID-vkCmdBuildMicromapsEXT-pInfos-07515). Every micromap's layout comes from these: its data (the states, `words` 32-bit
/// words a triangle) at a 256-aligned start, then its triangle array (8 bytes a triangle) at the next multiple of 256. The
/// pooled static mesh draws' reservation in shaders/rt_scene_mesh.comp and their array in shaders/rt_scene_omm.comp do the
/// same sums (gpu/vk/tests/rt/rt_scene_rules.cpp holds the three together). No field of MeshDraw carries any of it: a field put in
/// its middle took a brace list's next value as an address, and the device was lost
constexpr uint64_t kOmmAlign = 256;
constexpr uint64_t omm_align(uint64_t x) { return (x + kOmmAlign - 1) & ~(kOmmAlign - 1); }
/// a micromap's states, rounded up so its triangle array after them starts at a multiple of 256
constexpr uint64_t omm_states_bytes(uint64_t prims, uint32_t words) { return omm_align(prims * words * 4); }
/// where a micromap's triangle array starts, its data (states) at `data`
constexpr uint64_t omm_triangles_at(uint64_t data, uint64_t prims, uint32_t words) { return data + omm_states_bytes(prims, words); }
/// a micromap's room in an arena: its states and its triangle array, the whole rounded so the next one's start is aligned
constexpr uint64_t omm_bytes(uint64_t prims, uint32_t words) { return omm_align(omm_states_bytes(prims, words) + prims * 8); }
static_assert(omm_align(0) == 0 && omm_align(1) == 256 && omm_align(256) == 256 && omm_align(257) == 512);
static_assert(omm_triangles_at(256, 3, 2) == 512 && omm_bytes(3, 2) == 512 && omm_bytes(32, 2) == 512 && omm_bytes(40, 2) == 1024);
/// The CPU's last look before a micromap build is recorded: its data and triangle array non-zero and 256-aligned, its
/// stride 8. False: that draw's micromap and bottom level are not built this frame (said once; it stays as it was before)
bool omm_build_ok(const VkMicromapBuildInfoEXT& mb) {
    const uint64_t data = mb.data.deviceAddress, tri = mb.triangleArray.deviceAddress;
    const bool ok = data && tri && !(data % kOmmAlign) && !(tri % kOmmAlign) && tri > data && mb.triangleArrayStride == 8;
    if (!ok) {
        static std::atomic<int> told{0};
        if (told++ < 8)
            logf("vk: rt scene: a micromap's data %#llx or triangle array %#llx is not 256-aligned (or none): not built",
                 (unsigned long long)data, (unsigned long long)tri);
    }
    return ok;
}

// ---- the camera ---------------------------------------------------------------------------------------------------------
/// The draw's camera when its vertex stage's uniform buffer 3 is one for a target of that size (vk_temporal.cpp's rule: the
/// view at 0, 3 x 4; the view-projection at 0x30; the projection's w row (0, 0, -1, 0) at 0xa0; the target's size at 0x120)
bool camera_of(State& S, const NvnState& s, const DrawTargets& at) {
    const nvn_p_bind_buf& u = s.ubo[0][0];
    if (!u.addr || u.size < 0x230) return false;
    const uint64_t gen = ub_generation();
    if (u.addr == S.cam_addr && gen == S.cam_gen && at.width == S.cam_w && at.height == S.cam_h) return S.cam_ok;
    S.cam_addr = u.addr, S.cam_gen = gen, S.cam_w = at.width, S.cam_h = at.height, S.cam_ok = false;
    float c[0x128 / 4];
    if (!ub_read(u.addr, c, sizeof c)) return false;
    if (c[0x120 / 4] != (float)at.width || c[0x124 / 4] != (float)at.height || c[0xa0 / 4] != 0.0f || c[0xa4 / 4] != 0.0f ||
        c[0xa8 / 4] != -1.0f || c[0xac / 4] != 0.0f)
        return false;
    Camera& k = S.cam_read;
    std::memcpy(k.vp, c + 0x30 / 4, sizeof k.vp);
    for (int i = 0; i < 3; i++) k.eye[i] = -(c[i] * c[3] + c[4 + i] * c[7] + c[8 + i] * c[11]);   // (-R^T t of the view)
    k.width = at.width, k.height = at.height, k.valid = true;
    return S.cam_ok = true;
}

bool invert4(const float* m, float* out) {
    double a[4][8];
    for (int r = 0; r < 4; r++)
        for (int c = 0; c < 4; c++) a[r][c] = m[r * 4 + c], a[r][4 + c] = r == c ? 1.0 : 0.0;
    for (int i = 0; i < 4; i++) {
        int best = i;
        for (int r = i + 1; r < 4; r++)
            if (std::fabs(a[r][i]) > std::fabs(a[best][i])) best = r;
        if (std::fabs(a[best][i]) < 1e-30) return false;
        if (best != i)
            for (int c = 0; c < 8; c++) std::swap(a[i][c], a[best][c]);
        const double d = a[i][i];
        for (int c = 0; c < 8; c++) a[i][c] /= d;
        for (int r = 0; r < 4; r++) {
            if (r == i) continue;
            const double f = a[r][i];
            if (f != 0.0)
                for (int c = 0; c < 8; c++) a[r][c] -= f * a[i][c];
        }
    }
    for (int r = 0; r < 4; r++)
        for (int c = 0; c < 4; c++) out[r * 4 + c] = (float)a[r][4 + c];
    return true;
}

// ---- the draws ----------------------------------------------------------------------------------------------------------
nvn_va_st attr(const NvnState& s, int i) { return *reinterpret_cast<const nvn_va_st*>(&s.vattr[i]); }

/// vk_draw.cpp skin_check's test: a draw whose vertices are skinned with a bone palette (the vertex stage's uniform buffer 6,
/// 3 x 4 matrices; joints at attribute 6). Its object block's matrix is not used: the bones place it, and the origin
/// -1: not skinned; else the vertex stage's uniform buffer that is the palette: 3 (c6) for most, 4 (c7) for the programs with a
/// block more before it (a6d37b703547222a and its like: Link's hair and what the wind also moves, whose c6 is the wind's and
/// whose sway along the normal is not followed here: they are placed as their bones alone have them)
int skinned(const NvnState& s) {
    if (s.nvattr < 7) return -1;
    const uint32_t j = attr(s, 6).fmt;
    if (j != NVN_FORMAT_RGBA16UI && j != NVN_FORMAT_RGBA8UI && j != NVN_FORMAT_R8UI && j != NVN_FORMAT_R16UI && j != NVN_FORMAT_RG8UI) return -1;
    for (int slot : {3, 4}) {
        const nvn_p_bind_buf& bones = s.ubo[0][slot];
        if (bones.addr && bones.size >= 48 && bones.size % 48 == 0) return slot;
    }
    return -1;
}

/// Its layout as skin_check reads it (the weights at attributes 4 and 5, the joints at 6 and 7, all in stream 0): four
/// influences a set (RGBA8 weights, RGBA16UI or RGBA8UI joints), a second set of one (R8, R8UI or R16UI: Link's fifth
/// bone) or two (RG8, RG8UI), or one joint with no weight (a rigid model on one bone). False: a layout not known
bool skin_layout(const NvnState& s, int slot, Skin& k) {
    const nvn_va_st pos = attr(s, 0);
    if (pos.stream != 0) return false;
    const nvn_p_bind_buf& bones = s.ubo[0][slot];
    k.bones = bones.addr, k.nbones = (uint32_t)std::min<uint64_t>(bones.size / 48, 280);
    k.formats = pos.fmt == NVN_FORMAT_RGBA16F ? dlss_actor::kHalfPosition : 0;
    for (int set = 0; set < 2 && 6 + set < s.nvattr; set++) {
        const nvn_va_st w = attr(s, 4 + set), j = attr(s, 6 + set);
        if (set == 1 && w.fmt == NVN_FORMAT_R8 && (j.fmt == NVN_FORMAT_R8UI || j.fmt == NVN_FORMAT_R16UI) && !w.stream && !j.stream) {
            k.formats |= dlss_actor::kSingle << set;
            if (j.fmt == NVN_FORMAT_R8UI) k.formats |= dlss_actor::kByteJoints << set;
            k.weights[set] = w.offset, k.joints[set] = j.offset, k.sets = set + 1;
            break;
        }
        if (set == 0 && !w.fmt && (j.fmt == NVN_FORMAT_R8UI || j.fmt == NVN_FORMAT_R16UI) && !j.stream) {
            k.formats |= (dlss_actor::kSingle | dlss_actor::kNoWeight) << set;
            if (j.fmt == NVN_FORMAT_R8UI) k.formats |= dlss_actor::kByteJoints << set;
            k.weights[set] = 0, k.joints[set] = j.offset, k.sets = set + 1;
            break;
        }
        if (w.fmt == NVN_FORMAT_RG8 && j.fmt == NVN_FORMAT_RG8UI && !w.stream && !j.stream) {
            k.formats |= (dlss_actor::kPair | dlss_actor::kByteJoints) << set;
            k.weights[set] = w.offset, k.joints[set] = j.offset, k.sets = set + 1;
            continue;
        }
        if (w.fmt != NVN_FORMAT_RGBA8 || (j.fmt != NVN_FORMAT_RGBA16UI && j.fmt != NVN_FORMAT_RGBA8UI) || w.stream || j.stream ||
            w.offset % 4 || j.offset % 4)
            break;
        if (j.fmt == NVN_FORMAT_RGBA8UI) k.formats |= dlss_actor::kByteJoints << set;
        k.weights[set] = w.offset, k.joints[set] = j.offset, k.sets = set + 1;
    }
    return k.sets > 0 && k.nbones > 0;
}

/// The vertices a draw reaches from its base vertex: its largest index + 1, read from its indices as submitted (0: unreadable,
/// or past its vertex stream)
uint32_t vertices_of(const Geo& g) {
    if (g.count <= 0 || g.count > (1 << 22)) return 0;
    std::vector<uint8_t> idx((size_t)g.count << g.itype);
    if (!memory_read_as_submitted(g.ibuf, idx.data(), idx.size())) return 0;
    uint32_t hi = 0;
    if (g.itype == 1) {
        const uint16_t* q = (const uint16_t*)idx.data();
        for (int i = 0; i < g.count; i++) hi = std::max<uint32_t>(hi, q[i]);
    } else {
        const uint32_t* q = (const uint32_t*)idx.data();
        for (int i = 0; i < g.count; i++) hi = std::max(hi, q[i]);
    }
    if (((uint64_t)g.base_vertex + hi + 1) * g.stride > g.vsize) return 0;
    return hi + 1;
}

bool make_skin(State& S) {
    if (S.skin_tried) return S.skin != VK_NULL_HANDLE;
    S.skin_tried = true;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(SkinPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.skin_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_SKIN_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_SKIN_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.skin_layout;
    if (shared_compute_pipeline(&ci, &S.skin) != VK_SUCCESS) S.skin = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    constexpr uint64_t arena_want = 16ull << 20;   // (the arena the skinned draws' posed vertices are written to)
    if (S.skin && create_device_buffer(arena_want, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                                       VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR,
                                       S.arena, S.arena_memory, true))
        S.arena_address = address_of(S.arena), S.arena_bytes = arena_want;
    else
        S.skin = VK_NULL_HANDLE, S.arena = VK_NULL_HANDLE;
    logf("vk: rt scene: the skinned draws' pipeline and their %llu MB of vertices %s", (unsigned long long)(arena_want >> 20),
         S.skin ? "ready" : "not made: the characters are left out");
    return S.skin != VK_NULL_HANDLE;
}

// ---- the terrain --------------------------------------------------------------------------------------------------------
uint32_t stage_cbuf_word_of(const NvnState& s, const Stage& st, uint32_t index, uint32_t offset) {
    return stage_cbuf_word(s, st, index, offset);
}

/// A terrain patch's draw (shaders/rt_scene_terrain.comp has the vertex stage's rule): a triangle strip over the shared grid
/// of RG32F vertices, the base instance its level of detail; T, the terrain's block, and Q, the patch's, are the vertex
/// stage's two last uniform buffers (c7 and c8 in most programs, c6 and c7 in some: found from the stage's own list); the
/// height texture is its first 2D one. What the shader needs of them is read here, as the draw has them
bool terrain_note(const NvnState& s, const Program& p, const DrawArgs& d, Note& n) {
    if (d.instances != 1 || (d.itype != 1 && d.itype != 2) || d.count < 3 || d.count > (1 << 20) || d.base_vertex < 0 || !d.ibuf ||
        d.ibuf % ((uint64_t)1 << d.itype) || s.nvattr < 1 || d.base_instance < 0 || d.base_instance > 64)
        return false;
    const nvn_va_st pos = attr(s, 0);
    const uint32_t stream = pos.stream & 15, stride = s.vstream[stream].stride;
    const uint64_t vbuf = s.vbuf[stream].address, vsize = s.vbuf[stream].size;
    if (pos.fmt != NVN_FORMAT_RG32F || !vbuf || stride < 8 || stride % 4 || pos.offset % 4 || vbuf % 4 || s.vstream[stream].divisor ||
        vsize < stride)
        return false;
    const Stage* vs = nullptr;
    for (const Stage& st : p.stages)
        if (st.nvn_stage == 0) vs = &st;
    if (!vs) return false;
    uint32_t q = 0;
    for (const auto& cb : vs->info.constant_buffer_descriptors) q = std::max(q, cb.index);
    // (only the vertex stages that sample the height alone: the ones with more textures (cdb975dedeb23564, 07d2f27237e850db
    // and their like, a few small patches a frame) place their vertices by another rule, and taken by this one stood as walls
    // across Hyrule Field)
    const Shader::TextureDescriptor* td = vs->info.texture_descriptors.size() == 1 ? &vs->info.texture_descriptors[0] : nullptr;
    if (q < 5 || q > 18 || !td || td->type != Shader::TextureType::Color2D) return false;
    const nvn_p_bind_buf& T = s.ubo[0][q - 4];
    const nvn_p_bind_buf& Q = s.ubo[0][q - 3];
    const uint64_t level = ((uint64_t)d.base_instance + 16) << 4;
    float tf[11], lv[3], qf[28];
    if (!T.addr || T.size < level + 4272 || !Q.addr || Q.size < sizeof qf || !ub_read(T.addr, tf, sizeof tf) ||
        !ub_read(T.addr + level + 4260, lv, sizeof lv) || !ub_read(Q.addr, qf, sizeof qf))
        return false;
    for (float f : tf)
        if (!std::isfinite(f)) return false;
    for (float f : qf)
        if (!std::isfinite(f)) return false;
    if (!std::isfinite(lv[0]) || !std::isfinite(lv[2])) return false;
    const uint32_t handle = stage_cbuf_word_of(s, *vs, td->cbuf_index, td->cbuf_offset);
    if (!(handle & 0xFFFFF)) return false;
    TerrainPush& t = n.t;
    t = {};
    for (int i = 0; i < 4; i++) t.place[i] = qf[i], t.corners[i] = qf[12 + i];
    t.uv[0] = qf[24], t.uv[1] = qf[26], t.uv[2] = qf[27], t.uv[3] = qf[16] * 0.5f;
    t.eye[0] = tf[8], t.eye[1] = tf[9], t.eye[2] = tf[10];
    // (9be36373b6c47567's vertex stage, a layer drawn 5 cm under the ground, adds this to the height)
    t.eye[3] = p.codes[0] == 0xd1d1a84311b024bbull ? -0.05f : 0.0f;
    t.morph[0] = qf[6], t.morph[1] = qf[7], t.morph[2] = lv[0], t.morph[3] = lv[2];
    t.height[0] = tf[1], t.height[1] = tf[5];
    n.terrain = true, n.tex = handle, n.restart = s.restart ? s.restart_index : 0xffffffffu;
    n.g.vbuf = vbuf, n.g.vsize = vsize, n.g.ibuf = d.ibuf, n.g.stride = stride, n.g.pos = pos.offset;
    n.g.count = d.count, n.g.base_vertex = d.base_vertex, n.g.itype = (uint8_t)d.itype, n.g.half = 2;   // (2: a strip of the grid)
    static const float identity[12] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0};
    std::memcpy(n.m, identity, sizeof n.m);
    n.program = p.key;
    return true;
}

/// The strip's triangles as a list of 32-bit indices in a buffer of ours (a bottom level takes lists only), made once a
/// strip from its indices as submitted; the vertices it reaches from its base vertex
bool strip_make(const Geo& g, uint32_t restart, Strip& sp) {
    std::vector<uint8_t> raw((size_t)g.count << g.itype);
    if (!memory_read_as_submitted(g.ibuf, raw.data(), raw.size())) return false;
    if (g.itype == 1 && restart != 0xffffffffu) restart &= 0xffff;
    std::vector<uint32_t> list;
    list.reserve((size_t)g.count * 3);
    uint32_t a = 0, b = 0, run = 0, hi = 0;
    for (int i = 0; i < g.count; i++) {
        uint32_t v = 0;
        std::memcpy(&v, raw.data() + ((size_t)i << g.itype), (size_t)1 << g.itype);
        if (v == restart) {
            run = 0;
            continue;
        }
        if (run >= 2 && a != b && b != v && a != v) {
            if (run & 1) list.push_back(b), list.push_back(a), list.push_back(v);   // (every other one turned: the strip's winding)
            else list.push_back(a), list.push_back(b), list.push_back(v);
        }
        hi = std::max(hi, v);
        a = b, b = v, run++;
    }
    if (list.empty() || ((uint64_t)g.base_vertex + hi + 1) * g.stride > g.vsize) return false;
    void* map = nullptr;
    const uint64_t bytes = list.size() * 4;
    if (!create_buffer(bytes, VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                       true, sp.buffer, sp.memory, &map) || !map) {
        if (sp.buffer) destroy_buffer(sp.buffer, sp.memory);
        return sp.buffer = VK_NULL_HANDLE, false;
    }
    std::memcpy(map, list.data(), bytes);
    flush_mapped(sp.memory, bytes);
    sp.address = address_of(sp.buffer), sp.count = (uint32_t)list.size(), sp.vertices = hi + 1;
    return true;
}

bool make_terrain(State& S) {
    if (S.terrain_tried) return S.terrain != VK_NULL_HANDLE;
    S.terrain_tried = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorSetLayoutBinding b{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 1, li.pBindings = &b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(TerrainPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.terrain_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_TERRAIN_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_TERRAIN_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.terrain_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.terrain_layout;
    if (shared_compute_pipeline(&ci, &S.terrain) != VK_SUCCESS) S.terrain = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (vkCreateSampler(dev.device, &si, nullptr, &S.linear) != VK_SUCCESS) S.linear = VK_NULL_HANDLE, unmake(S.terrain);
    if (!S.terrain) unmake(S.terrain_layout), unmake(S.linear);
    logf("vk: rt scene: the terrain patches' pipeline %s", S.terrain ? "ready" : "not made: the height field ground is left out");
    return S.terrain != VK_NULL_HANDLE;
}

// ---- the materials ------------------------------------------------------------------------------------------------------
bool is_srgb(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8G8B8A8_SRGB: case VK_FORMAT_B8G8R8A8_SRGB: case VK_FORMAT_A8B8G8R8_SRGB_PACK32:
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK: case VK_FORMAT_BC1_RGBA_SRGB_BLOCK: case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_SRGB_BLOCK: case VK_FORMAT_BC7_SRGB_BLOCK:
        return true;
    default:
        return f >= VK_FORMAT_ASTC_4x4_SRGB_BLOCK && f <= VK_FORMAT_ASTC_12x12_SRGB_BLOCK && ((f - VK_FORMAT_ASTC_4x4_SRGB_BLOCK) % 2) == 0;
    }
}

/// A terrain patch's map: the fragment stage's first array texture with an R8G8B8A8_UNORM view (the lit stages' c2+0x40, the
/// pre-pass stage's one texture): red a material id a texel, 128 and over a hole. Its texture id (0: none), and as registered
uint32_t ground_map(const NvnState& s, const Stage& fs, nvn_tex* nt_out = nullptr, nvn_view* nv_out = nullptr, bool* has_out = nullptr) {
    for (const auto& td : fs.info.texture_descriptors) {
        if (td.type != Shader::TextureType::ColorArray2D) continue;
        const uint32_t handle = stage_cbuf_word(s, fs, td.cbuf_index, td.cbuf_offset);
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &nt, &nv, &has_view)) continue;
        Texture* t = texture_get(&nt, true);
        VkFormat vf = VK_FORMAT_UNDEFINED;
        if (!t || !texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample, &vf) ||
            vf != VK_FORMAT_R8G8B8A8_UNORM)
            continue;
        if (nt_out) *nt_out = nt, *nv_out = nv, *has_out = has_view;
        return t->id;
    }
    return 0;
}

/// A lit draw of the ground (shaders/rt_scene_mean_ground.comp has the rule its fragment stage follows): the patch's material,
/// once a map: the ground's albedo array (its first array texture with an sRGB view), the map, and the layer of each id read
/// from the stage's uniform buffer 8
void ground_material(State& S, const NvnState& s, const Stage& fs) {
    GroundJob j{};
    const uint32_t map = ground_map(s, fs, &j.map, &j.map_view, &j.map_has_view);
    if (!map || S.ground_slot.count(map)) return;
    bool found = false;
    for (const auto& td : fs.info.texture_descriptors) {
        if (td.type != Shader::TextureType::ColorArray2D) continue;
        const uint32_t handle = stage_cbuf_word(s, fs, td.cbuf_index, td.cbuf_offset);
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &nt, &nv, &has_view)) continue;
        Texture* t = texture_get(&nt, true);
        VkFormat vf = VK_FORMAT_UNDEFINED;
        if (!t || !texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample, &vf) || !is_srgb(vf))
            continue;
        j.albedo = nt, j.albedo_view = nv, j.albedo_has_view = has_view, found = true;
        break;
    }
    if (found && (fs.info.constant_buffer_mask & (1u << 8))) {
        const uint32_t used = fs.info.constant_buffer_used_sizes[8];
        std::memset(j.table, 0, sizeof j.table);
        for (uint32_t id = 0; id < 124; id++) {
            const uint32_t at = 168 + 16 * id;
            if (at + 4 > used) break;
            const uint32_t w = stage_cbuf_word(s, fs, 8, at);
            float f;
            std::memcpy(&f, &w, 4);
            const uint32_t layer = std::isfinite(f) ? (uint32_t)std::clamp(std::nearbyint(f), 0.0f, 255.0f) : 0;
            j.table[id >> 2] |= layer << ((id & 3) * 8);
        }
        if (!S.ground_seen) {
            S.ground_known = j, S.ground_seen = true;
            logf("vk: rt scene: the ground's albedo array and its layers found (program's map #%u)", map);
        }
    } else {
        if (!S.ground_seen) return;
        const GroundJob mine = j;
        j = S.ground_known;
        j.map = mine.map, j.map_view = mine.map_view, j.map_has_view = mine.map_has_view;
    }
    if (S.materials_next >= kMaterials) return;
    const uint32_t used = fs.info.constant_buffer_used_sizes[8];
    j.slot = S.materials_next++;
    if (S.ground_slot.size() < 4) {   // (what the first maps' ids are taken to be)
        char line[600];
        int n = snprintf(line, sizeof line, "vk: rt scene: ground material slot %u, map #%u, buffer 8 used %u bytes, layers of ids 0-31:", j.slot, map, used);
        for (uint32_t id = 0; id < 32 && n < 560; id++) n += snprintf(line + n, sizeof line - n, " %u", (j.table[id >> 2] >> ((id & 3) * 8)) & 0xff);
        logf("%s", line);
    }
    S.ground_slot[map] = j.slot;
    S.ground_jobs.push_back(j);
}

/// A lit draw's glow, as the lanterns' program family has it (read from c012b5595725b5f1's fragment stage): a light inside
/// the object, not lit by the scene, added last to the output:
///   E = c5[106] * M * G * C,  C = c5[4j+32..34], j = c5[78];  G = falloff * c5[75] / clamp(c5[72], 0.01, 1)^2;
///   M = the material's texture k = c5[79], its red channel: k 0-5 the texture at c2+0x20 + 8k, k 6 at c2+0x68 (read from
///   9357fdc112e91bf3, the door lanterns'; 700c26a16fa2a79d the same). Where the program binds a screen buffer there (one
///   level: c012's 0x40 and 0x48) the game's mask is 0, so the mask must have a mip chain.
/// The falloff is the mean over the geometry's vertices of min(1, (c5[72] / d)^2), d their distance to the light's point
/// c5[56..58], times 0.5 for N.L (glow_falloff).
/// The family is told by its fragment stage: constant buffer 5 indexed at run time (the colour's table: used size 65536) and four material textures at c2+0x20..0x38. A record is written again when its colour changes by a tenth (the lanterns
/// flicker), at most every 8 frames
float half_to_float(uint16_t h) {
    const uint32_t sign = (uint32_t)(h >> 15) << 31, e = (h >> 10) & 31, m = h & 1023;
    uint32_t u;
    if (e == 0) {
        const float f = (float)m / 16777216.0f;   // (a subnormal: m * 2^-24)
        std::memcpy(&u, &f, 4);
        u |= sign;
    } else if (e == 31) {
        u = sign | 0x7f800000u | (m << 13);
    } else {
        u = sign | ((e + 112) << 23) | (m << 13);
    }
    float f;
    std::memcpy(&f, &u, 4);
    return f;
}

/// The glow's falloff over a geometry: the mean over its vertices (up to 4096 of them, evenly) of min(1, (radius / d)^2), d
/// the vertex's distance to the glow's point (c5[56..58]), in the model's units (the object's scale cancels: the game scales
/// the radius by it). A lantern's glass is near its point (about 1); a long string or a large plant mostly far (small).
/// Read once a geometry and point; -1: its vertices could not be read
float glow_falloff(State& S, const Geo& g, float radius, const float point[3]) {
    uint64_t key = GeoHash{}(g);
    for (int i = 0; i < 3; i++) key = mix(key, (uint64_t)(int64_t)std::llround(point[i] * 1000.0f));
    key = mix(key, (uint64_t)(int64_t)std::llround(radius * 10000.0f));
    if (const auto it = S.glow_falloff.find(key); it != S.glow_falloff.end()) return it->second.used = texture_frame_no(), it->second.falloff;
    float result = -1;
    const uint32_t unit = g.half ? 2 : 4;
    if (g.stride >= 3 * unit && g.vsize >= g.stride && g.vsize <= (64ull << 20)) {
        const uint64_t count = g.vsize / g.stride, step = std::max<uint64_t>(1, count / 4096);
        std::vector<uint8_t> v(g.stride);
        double sum = 0;
        uint64_t n = 0;
        for (uint64_t i = 0; i < count; i += step) {
            if (!memory_read_as_submitted(g.vbuf + i * g.stride, v.data(), g.stride) || g.pos + 3 * unit > g.stride) break;
            float p[3];
            for (int k = 0; k < 3; k++) {
                if (g.half) {
                    uint16_t h;
                    std::memcpy(&h, &v[g.pos + 2 * k], 2);
                    p[k] = half_to_float(h);
                } else {
                    std::memcpy(&p[k], &v[g.pos + 4 * k], 4);
                }
            }
            const float d2 = (p[0] - point[0]) * (p[0] - point[0]) + (p[1] - point[1]) * (p[1] - point[1]) + (p[2] - point[2]) * (p[2] - point[2]);
            if (!std::isfinite(d2)) continue;
            sum += d2 <= radius * radius ? 1.0 : (double)radius * radius / d2;
            n++;
        }
        if (n) result = (float)(sum / n);
    }
    S.glow_falloff[key] = {result, texture_frame_no()};
    return result;
}

void emission_note(State& S, const NvnState& s, const Stage& fs, Material& material, uint64_t gh, const Geo& g) {
    uint32_t slot = material.slot;
    if (slot >= kMaterials || fs.info.constant_buffer_used_sizes[5] < 65536) return;
    const auto w = [&](uint32_t i) {
        const uint32_t u = stage_cbuf_word(s, fs, 5, i * 4);
        float f;
        std::memcpy(&f, &u, 4);
        return std::isfinite(f) ? f : 0.0f;
    };
    const float kf = w(79), jf = w(78), intensity = w(106), radius = std::clamp(w(72), 0.01f, 1.0f), power = w(75);
    if (!(kf >= 0 && kf < 7 && jf >= 0 && jf < 64 && intensity > 0 && power > 0)) return;
    const uint32_t k = (uint32_t)kf, j = (uint32_t)jf;
    const float c[3] = {w(4 * j + 32), w(4 * j + 33), w(4 * j + 34)};
    if (!(c[0] > 0 || c[1] > 0 || c[2] > 0)) return;
    // (a block whose glow words are all their defaults, intensity, power, radius and the colour exactly 1, is no light: Link
    // and the Know-It-All house's trunk carry one and glowed grey)
    if (intensity == 1 && power == 1 && w(72) == 1 && c[0] == 1 && c[1] == 1 && c[2] == 1) return;
    // (the falloff over the surface, from the geometry; the wrapped N.L taken as a half)
    const float point[3] = {w(56), w(57), w(58)};
    const float falloff = glow_falloff(S, g, radius, point);
    if (falloff <= 0) return;
    float scale[3];
    for (int i = 0; i < 3; i++) scale[i] = std::min(intensity * power / (radius * radius) * falloff * 0.5f * std::max(c[i], 0.0f), 1000.0f);
    // (the mask: the material's texture k)
    const Shader::TextureDescriptor* mask = nullptr;
    for (const auto& td : fs.info.texture_descriptors)
        if (td.cbuf_index == 2 && td.cbuf_offset == (k < 6 ? 0x20 + 8 * k : 0x68) && td.type == Shader::TextureType::Color2D) mask = &td;
    if (!mask) return;
    const uint64_t frame = texture_frame_no();
    // (a slot is an albedo texture's: two geometries with that albedo may glow apart, a lantern's frame not. The first
    // glowing geometry owns the slot's emission; another gets a slot of its own, the same albedo)
    if (const auto owner = S.emission_owner.find(slot); owner != S.emission_owner.end() && owner->second != gh) {
        const auto known = S.slot_mean.find(slot);
        if (S.materials_next >= kMaterials || known == S.slot_mean.end()) return;
        MeanJob t = known->second;
        const uint32_t own = S.materials_next++;
        t.slot = own;
        S.mean_jobs.push_back(t);
        S.slot_mean[own] = t;
        material.slot = slot = own;
    }
    S.emission_owner[slot] = gh;
    const auto last = S.emission_last.find(slot);
    if (last != S.emission_last.end()) {
        float change = 0, size = 1e-6f, now = 0;
        for (int i = 0; i < 3; i++) change += std::fabs(scale[i] - last->second.scale[i]), size += last->second.scale[i], now += scale[i];
        if (change < 0.1f * size || frame - last->second.frame < 8) return;
        // (the same geometry drawn with a much weaker glow too, two lanterns from one buffer: the stronger stands a while)
        if (now < 0.5f * size && frame - last->second.frame < 120) return;
    }
    const uint32_t handle = stage_cbuf_word(s, fs, mask->cbuf_index, mask->cbuf_offset);
    EmissionJob job{};
    if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &job.tex, &job.view, &job.has_view)) return;
    if (const Texture* t = texture_get(&job.tex, true); !t || t->levels < 2) return;   // (a screen buffer: no glow)
    job.slot = slot;
    std::memcpy(job.scale, scale, sizeof scale);
    S.emission_jobs.push_back(job);
    S.emission_last[slot] = {{scale[0], scale[1], scale[2]}, frame};
    static std::atomic<int> told{0};
    if (told++ < 40)
        logf("vk: rt scene: material slot %u glows: colour %.4g %.4g %.4g (c5: intensity %g, power %g, radius %g, colour %u, mask texture %u; "
             "falloff %.4g, point %g %g %g)", slot, scale[0], scale[1], scale[2], intensity, power, radius, j, k, falloff, point[0], point[1], point[2]);
}

/// A lit draw of the scene (the forward lighting's: it tests the depth and leaves it): its geometry's material, once. The
/// albedo is taken to be the fragment stage's first 2D texture sampled through an sRGB view (the normal maps, masks and
/// lookup tables are linear); its mean is asked of the GPU (shaders/rt_scene_mean.comp) into the materials' buffer, a slot a
/// texture, and the geometry's instances carry that slot as their custom index. Not found: asked again 600 frames on
/// The colour a lit draw multiplies its albedo by: its material block's first colour (c5 words 32-34), for the programs
/// whose fragment stage takes its albedo as saturate(texture x c5[32..34]) (the Eden IR, RX_VK_IR). A rupee's gem texture
/// is pale, its green or blue that colour (program a5ab9e9efb5f0553, the Kokiri stream: c5[32..34] 0.014 0.05 1 on the
/// blue one), and its record, the texture's mean alone, was grey-white in a reflection. Not every program's block means
/// that there: in ab82811383b384b5 the same words are added (fma(x, a, c5[32])), some read them as integers, and many
/// hold 0 0 0 or pure 1 0 0 there, so a tint taken from every draw would recolour them (1 0 0, 1 0 1 and 0 0 0 were seen).
/// The programs that take it: the rupees' (a5ab9e9efb5f0553). Each part a fraction (0 to 1); false: no tint
bool material_tint(const NvnState& s, const Stage& fs, uint64_t program, float tint[3]) {
    constexpr uint64_t kTintProgram = 0xa5ab9e9efb5f0553ull;
    if (program != kTintProgram || fs.info.constant_buffer_used_sizes[5] < 35 * 4) return false;
    bool any = false;
    for (int i = 0; i < 3; i++) {
        const uint32_t u = stage_cbuf_word(s, fs, 5, (32 + i) * 4);
        float f;
        std::memcpy(&f, &u, 4);
        if (!std::isfinite(f) || f < 0 || f > 1) return false;
        tint[i] = f;
        any |= f < 0.98f;
    }
    return any;
}

/// A tinted program's own light, its emission record (the materials' second block, shaders/rt_scene_emission.comp with
/// scale.w 2): the rupees' program (a5ab9e9efb5f0553, its Eden IR) adds c5[106] x (30 x S + M x G x c5[32..34]) to its lit
/// sum, S a sphere map's colour (sampled where the view-space normal points, turned by c5[79]), M x G a glow mask's red channel
/// times a falloff about a point (the lanterns' kind, small on a rupee). The record is c5[106] x 30 x the sphere map's mean,
/// so a reflection's ray that hits a rupee off the screen finds it about as bright as the screen shows it, not its albedo lit
/// flat (dark green). The sphere map is the program's second sRGB colour texture in the material block's textures (c2: the
/// first is the albedo; the normal, height and mask maps are linear)
void tinted_sheen(State& S, const NvnState& s, const Stage& fs, const Program& p, uint32_t slot, uint32_t albedo_cbuf, uint32_t albedo_offset) {
    if (fs.info.constant_buffer_used_sizes[5] < 107 * 4) return;
    uint32_t c5w = stage_cbuf_word(s, fs, 5, 106 * 4);
    float intensity;
    std::memcpy(&intensity, &c5w, 4);
    if (!std::isfinite(intensity) || intensity <= 0 || intensity > 10) return;
    for (const auto& td : fs.info.texture_descriptors) {
        if (td.type != Shader::TextureType::Color2D || td.cbuf_index != 2 || (td.cbuf_index == albedo_cbuf && td.cbuf_offset == albedo_offset))
            continue;
        if (td.cbuf_offset < 0x20 || td.cbuf_offset > 0x68) continue;
        const uint32_t handle = stage_cbuf_word(s, fs, td.cbuf_index, td.cbuf_offset);
        EmissionJob job{};
        if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &job.tex, &job.view, &job.has_view)) continue;
        Texture* t = texture_get(&job.tex, true);
        if (!t || t->type != VK_IMAGE_TYPE_2D) continue;
        VkFormat vf = VK_FORMAT_UNDEFINED;
        if (!texture_view(t, &job.tex, job.has_view ? &job.view : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample, &vf) || !is_srgb(vf))
            continue;
        job.slot = slot;
        for (int i = 0; i < 3; i++) job.scale[i] = 30.0f * intensity;
        job.scale[3] = 2.0f;   // (its colour's mean, and the record marked as the program's own light)
        S.emission_jobs.push_back(job);
        static std::atomic<int> told{0};
        if (told++ < 16)
            logf("vk: rt scene: material slot %u's own light: c5[106] %g x 30 x texture #%u's mean (c2+%#x, %ux%u, program %016llx)", slot,
                 intensity, t->id, td.cbuf_offset, t->width, t->height, (unsigned long long)p.key);
        return;
    }
}

/// A tinted lit draw's record: its albedo's mean times the tint, a slot a texture and tint, kept for its geometry and object
/// block (scene_tlas places the instance with it ahead of the geometry's own)
void tinted_material(State& S, const NvnState& s, const Stage& fs, const Program& p, uint64_t gh, const float tint[3]) {
    const uint64_t okey = mix(gh, s.ubo[0][1].addr);
    if (S.object_material.count(okey)) return;
    int tries = 0;
    for (const auto& td : fs.info.texture_descriptors) {
        if (td.type != Shader::TextureType::Color2D || tries++ >= 8) continue;
        const uint32_t handle = stage_cbuf_word(s, fs, td.cbuf_index, td.cbuf_offset);
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &nt, &nv, &has_view)) continue;
        Texture* t = texture_get(&nt, true);
        if (!t || t->type != VK_IMAGE_TYPE_2D) continue;
        VkFormat vf = VK_FORMAT_UNDEFINED;
        const VkImageView view = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample, &vf);
        if (!view || !is_srgb(vf)) continue;
        uint64_t tkey = t->id;
        for (int i = 0; i < 3; i++) tkey = mix(tkey, (uint64_t)std::lround(tint[i] * 1000.0f));
        if (const auto known = S.tint_slot.find(tkey); known != S.tint_slot.end()) {
            S.object_material[okey] = known->second;
            return;
        }
        if (S.materials_next >= kMaterials || S.object_material.size() >= 65536) return;
        const uint32_t slot = S.materials_next++;
        S.tint_slot[tkey] = slot, S.object_material[okey] = slot;
        MeanJob job{slot, nt, nv, has_view};
        std::memcpy(job.tint, tint, sizeof job.tint);
        S.mean_jobs.push_back(job);
        S.slot_mean[slot] = S.mean_jobs.back();
        static std::atomic<int> told{0};
        if (told++ < 16)
            logf("vk: rt scene: material slot %u: texture #%u's mean times the draw's colour %.3g %.3g %.3g (program %016llx)", slot, t->id,
                 tint[0], tint[1], tint[2], (unsigned long long)p.key);
        tinted_sheen(S, s, fs, p, slot, td.cbuf_index, td.cbuf_offset);
        return;
    }
}

void material_note(State& S, const NvnState& s, const Program& p, const Geo& g, bool ground = false) {
    const uint64_t gh = GeoHash{}(g), frame = texture_frame_no();
    Material& m = S.geo_material[gh];
    m.used = texture_frame_no();
    const Stage* fs = nullptr;
    for (const Stage& st : p.stages)
        if (st.nvn_stage == 1) fs = &st;
    if (S.log_frame && fs && (S.lit_logged < 60 || ground)) {   // (RX_VK_RT_LOG: what a lit draw's fragment stage samples)
        S.lit_logged++;
        char line[1900];
        int n = snprintf(line, sizeof line, "vk: rt scene log: lit%s prog %016llx slot %u:", ground ? " ground" : "", (unsigned long long)p.key, m.slot);
        for (const auto& td : fs->info.texture_descriptors) {
            if (n > 1700) break;
            const uint32_t handle = stage_cbuf_word(s, *fs, td.cbuf_index, td.cbuf_offset);
            nvn_tex nt;
            nvn_view nv;
            bool has_view = false;
            VkFormat vf = VK_FORMAT_UNDEFINED;
            Texture* t = (handle & 0xFFFFF) && texture_of((int)(handle & 0xFFFFF), &nt, &nv, &has_view) ? texture_get(&nt, true) : nullptr;
            if (t) texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample, &vf);
            n += snprintf(line + n, sizeof line - n, " [c%u+%#x type %d: #%u nvn %d image %d view %d %ux%u/%u]", td.cbuf_index, td.cbuf_offset,
                          (int)td.type, t ? t->id : 0, t ? t->nvn_format : 0, t ? (int)t->format : 0, (int)vf, t ? t->width : 0,
                          t ? t->height : 0, t ? t->levels : 0);
        }
        logf("%s", line);
    }
    if (ground && fs) return ground_material(S, s, *fs);   // (the patches share their grid: a material a map)
    S.st_mat[0]++;
    // (a tinted draw: its slot by its geometry and object block, the geometry's own record left as it is)
    if (float t[3]; fs && s.ubo[0][1].addr && material_tint(s, *fs, p.key, t)) return tinted_material(S, s, *fs, p, gh, t);
    if (m.slot && fs) emission_note(S, s, *fs, m, gh, g);
    if (m.slot) return void(S.st_mat[1]++);
    if (!fs || fs->info.texture_descriptors.empty()) return void(S.st_mat[2]++);   // (no textures: a depth-only draw of it)
    int mine = m.prog[0] == p.key ? 0 : m.prog[1] == p.key ? 1 : -1;
    if (mine >= 0 && frame < m.retry[mine]) return void(S.st_mat[3]++);
    S.st_mat[4]++;
    if (mine < 0) mine = m.prog[0] ? 1 : 0;
    m.prog[mine] = p.key, m.retry[mine] = frame + 600;
    int tries = 0;
    for (const auto& td : fs->info.texture_descriptors) {
        if (td.type != Shader::TextureType::Color2D || tries++ >= 8) continue;
        const uint32_t handle = stage_cbuf_word(s, *fs, td.cbuf_index, td.cbuf_offset);
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (!(handle & 0xFFFFF) || !texture_of((int)(handle & 0xFFFFF), &nt, &nv, &has_view)) continue;
        Texture* t = texture_get(&nt, true);
        if (!t || t->type != VK_IMAGE_TYPE_2D) continue;
        VkFormat vf = VK_FORMAT_UNDEFINED;
        const VkImageView view = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample, &vf);
        if (!view || !is_srgb(vf)) continue;
        const auto known = S.tex_slot.find(t->id);
        if (known != S.tex_slot.end()) {
            m.slot = known->second;
            return;
        }
        if (S.materials_next >= kMaterials) return;   // (full: grey from here on)
        m.slot = S.materials_next++;
        S.tex_slot[t->id] = m.slot;
        S.mean_jobs.push_back({m.slot, nt, nv, has_view});
        S.slot_mean[m.slot] = S.mean_jobs.back();
        S.st_mat[5]++;
        return;
    }
}

bool make_mean(State& S) {
    if (S.mean_tried) return S.mean != VK_NULL_HANDLE;
    S.mean_tried = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorSetLayoutBinding b[2] = {{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr}};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 2, li.pBindings = b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 32};   // (the slot, and rt_scene_mean.comp's tint at 16)
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.mean_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_MEAN_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_MEAN_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.mean_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.mean_layout;
    if (shared_compute_pipeline(&ci, &S.mean) != VK_SUCCESS) S.mean = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    mi.codeSize = BUILTIN_SPV(RT_SCENE_MEAN_ARRAY_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_MEAN_ARRAY_COMP_SPV).code;
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) == VK_SUCCESS) {   // (without it the cards' records stay grey)
        ci.stage.module = m;
        if (shared_compute_pipeline(&ci, &S.mean_array) != VK_SUCCESS) S.mean_array = VK_NULL_HANDLE;
        vkDestroyShaderModule(dev.device, m, nullptr);
    }
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_LINEAR, si.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST, si.maxLod = VK_LOD_CLAMP_NONE;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (vkCreateSampler(dev.device, &si, nullptr, &S.mips) != VK_SUCCESS) S.mips = VK_NULL_HANDLE, unmake(S.mean);
    if (!S.mean) unmake(S.mean_array), unmake(S.mean_layout);   // (the means are off: nothing of them kept)
    return S.mean != VK_NULL_HANDLE;
}

/// shaders/rt_scene_emission.comp's pipeline: the mask, the materials (both blocks); the slot and the colour
bool make_emission(State& S) {
    if (S.emission_tried) return S.emission != VK_NULL_HANDLE;
    S.emission_tried = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR || !S.mips) return false;
    const VkDescriptorSetLayoutBinding b[2] = {{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr}};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 2, li.pBindings = b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 32};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.emission_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_EMISSION_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_EMISSION_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.emission_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.emission_layout;
    if (shared_compute_pipeline(&ci, &S.emission) != VK_SUCCESS) S.emission = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    if (!S.emission) unmake(S.emission_layout);
    logf("vk: rt scene: the materials' emissions %s", S.emission ? "ready" : "not made");
    return S.emission != VK_NULL_HANDLE;
}

/// shaders/rt_scene_mean_ground.comp's pipeline: the albedo array, the materials, the map; the slot and the layers' table
bool make_ground(State& S) {
    if (S.ground_tried) return S.ground != VK_NULL_HANDLE;
    S.ground_tried = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR || !S.mips) return false;
    const VkDescriptorSetLayoutBinding b[3] = {{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {2, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr}};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 3, li.pBindings = b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 128};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.ground_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_MEAN_GROUND_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_MEAN_GROUND_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.ground_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.ground_layout;
    if (shared_compute_pipeline(&ci, &S.ground) != VK_SUCCESS) S.ground = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    if (!S.ground) unmake(S.ground_layout);
    logf("vk: rt scene: the ground's materials' pipeline %s", S.ground ? "ready" : "not made: the ground stays grey");
    return S.ground != VK_NULL_HANDLE;
}

/// The materials' buffer, every record grey until its texture's mean is in (made at the first top level, in cmd). Two blocks
/// of kMaterials records: the albedos' means, then the emissions (zero: none), rt::scene_materials
bool make_materials(State& S, VkCommandBuffer cmd) {
    if (S.materials) return true;
    if (!create_device_buffer((uint64_t)kMaterials * 32, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT, S.materials,
                              S.materials_memory))
        return S.materials = VK_NULL_HANDLE, false;
    std::vector<float> grey((size_t)kMaterials * 4);
    for (size_t i = 0; i < grey.size(); i++) grey[i] = (i & 3) == 3 ? 1.0f : 0.5f;
    vkCmdUpdateBuffer(cmd, S.materials, 0, (uint64_t)kMaterials * 16, grey.data());   // (65536 bytes: one update's most)
    vkCmdFillBuffer(cmd, S.materials, (uint64_t)kMaterials * 16, (uint64_t)kMaterials * 16, 0);   // (the emissions: none known)
    return true;
}

// ---- the mesh draws ------------------------------------------------------------------------------------------------------
bool make_mesh(State& S) {
    if (S.mesh_tried) return S.mesh != VK_NULL_HANDLE;
    S.mesh_tried = true;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(MeshPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.mesh_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_MESH_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_MESH_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.mesh_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.mesh_layout;
    if (shared_compute_pipeline(&ci, &S.mesh) != VK_SUCCESS) S.mesh = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    constexpr uint64_t want = 96ull << 20;   // (the arena the captured mesh draws' triangles are written to)
    void* map = nullptr;
    if (S.mesh &&
        create_device_buffer(want, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                       VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR,
                             S.mesh_arena, S.mesh_arena_memory, true) &&
        create_buffer(kMeshSlots * kMeshSlotWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, true, S.mesh_counts,
                      S.mesh_counts_memory, &map) &&
        map) {
        S.mesh_arena_address = address_of(S.mesh_arena), S.mesh_arena_bytes = want;
        S.mesh_counts_map = (uint32_t*)map, S.mesh_counts_address = address_of(S.mesh_counts);
        std::memset(map, 0, kMeshSlots * kMeshSlotWords * 4);
        flush_mapped(S.mesh_counts_memory, kMeshSlots * kMeshSlotWords * 4);
    } else {   // (what was made goes: the 96 MB arena too, when only the counts failed)
        unmake(S.mesh), unmake(S.mesh_layout), unmake(S.mesh_arena, S.mesh_arena_memory), unmake(S.mesh_counts, S.mesh_counts_memory);
    }
    logf("vk: rt scene: the mesh draws' pipeline and their %llu MB of triangles %s (the compute fallback's records are read)",
         (unsigned long long)(want >> 20), S.mesh ? "ready" : "not made: grass and foliage are left out");
    return S.mesh != VK_NULL_HANDLE;
}

bool make_omm(State& S) {
    if (S.omm_tried) return S.omm != VK_NULL_HANDLE;
    S.omm_tried = true;
    if (!omm_ok || !dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorSetLayoutBinding b{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 1, li.pBindings = &b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(OmmPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.omm_layout) != VK_SUCCESS) return false;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = BUILTIN_SPV(RT_SCENE_OMM_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_OMM_COMP_SPV).code;
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return unmake(S.omm_layout), false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.omm_layout;
    if (shared_compute_pipeline(&ci, &S.omm) != VK_SUCCESS) S.omm = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    if (!S.mips) {
        VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
        si.magFilter = si.minFilter = VK_FILTER_LINEAR, si.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST, si.maxLod = VK_LOD_CLAMP_NONE;
        si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        if (vkCreateSampler(dev.device, &si, nullptr, &S.mips) != VK_SUCCESS) S.mips = VK_NULL_HANDLE;
    }
    mi.codeSize = BUILTIN_SPV(RT_SCENE_OMM_SHAPE_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_OMM_SHAPE_COMP_SPV).code;
    if (VkShaderModule sm{}; vkCreateShaderModule(dev.device, &mi, nullptr, &sm) == VK_SUCCESS) {   // (without it those leaves are whole)
        ci.stage.module = sm;
        if (shared_compute_pipeline(&ci, &S.omm_shape) != VK_SUCCESS) S.omm_shape = VK_NULL_HANDLE;
        vkDestroyShaderModule(dev.device, sm, nullptr);
    }
    {   // (the models with vertex buffers: the same set layout, their own push constants; a model's coordinates may tile)
        const VkPushConstantRange cr{VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(CutPush)};
        pi.pPushConstantRanges = &cr;
        mi.codeSize = BUILTIN_SPV(RT_SCENE_CUT_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_CUT_COMP_SPV).code;
        VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
        si.magFilter = si.minFilter = VK_FILTER_LINEAR, si.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST, si.maxLod = VK_LOD_CLAMP_NONE;
        si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_REPEAT;
        VkShaderModule cm{};
        if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.cut_layout) == VK_SUCCESS &&
            vkCreateSampler(dev.device, &si, nullptr, &S.repeat) == VK_SUCCESS &&
            vkCreateShaderModule(dev.device, &mi, nullptr, &cm) == VK_SUCCESS) {
            ci.stage.module = cm, ci.layout = S.cut_layout;
            if (shared_compute_pipeline(&ci, &S.cut) != VK_SUCCESS) S.cut = VK_NULL_HANDLE;
            vkDestroyShaderModule(dev.device, cm, nullptr);
            mi.codeSize = BUILTIN_SPV(RT_SCENE_CUT_HOLES_COMP_SPV).size, mi.pCode = BUILTIN_SPV(RT_SCENE_CUT_HOLES_COMP_SPV).code;
            if (vkCreateShaderModule(dev.device, &mi, nullptr, &cm) == VK_SUCCESS) {
                ci.stage.module = cm;
                if (shared_compute_pipeline(&ci, &S.holes) != VK_SUCCESS) S.holes = VK_NULL_HANDLE;
                vkDestroyShaderModule(dev.device, cm, nullptr);
            }
        }
        if (!S.point) {
            VkSamplerCreateInfo ni{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
            ni.magFilter = ni.minFilter = VK_FILTER_NEAREST, ni.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST;
            ni.addressModeU = ni.addressModeV = ni.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
            if (vkCreateSampler(dev.device, &ni, nullptr, &S.point) != VK_SUCCESS) S.point = VK_NULL_HANDLE;
        }
    }
    constexpr uint64_t kArena = 32 << 20, kScratch = 64 << 20;
    if (S.omm && S.mips &&
        create_device_buffer(kArena, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                         VK_BUFFER_USAGE_MICROMAP_BUILD_INPUT_READ_ONLY_BIT_EXT,
                             S.omm_arena, S.omm_arena_memory, true) &&
        create_device_buffer(kScratch, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, S.omm_scratch,
                             S.omm_scratch_memory, true)) {
        S.omm_arena_address = address_of(S.omm_arena), S.omm_arena_bytes = kArena;
        S.omm_scratch_address = address_of(S.omm_scratch), S.omm_scratch_bytes = kScratch;
        if (S.omm_arena_address % kOmmAlign) {   // (every micromap's place is the arena's start plus multiples of 256)
            logf("vk: rt scene: the micromaps' arena is not 256-aligned (%#llx)", (unsigned long long)S.omm_arena_address);
            unmake(S.omm);
        }
    } else {
        unmake(S.omm);
    }
    if (!S.omm) {   // (no micromaps: their pipelines, layouts and buffers go; the samplers stay, others share them)
        unmake(S.omm_shape), unmake(S.omm_layout), unmake(S.cut), unmake(S.holes), unmake(S.cut_layout);
        unmake(S.omm_arena, S.omm_arena_memory), unmake(S.omm_scratch, S.omm_scratch_memory);
    }
    logf("vk: rt scene: the cards' opacity micromaps %s", S.omm ? "ready" : "not made: the cards are whole triangles");
    return S.omm != VK_NULL_HANDLE;
}
void drop_micromap(State& S, MeshEntry& e) {
    if (!e.mm) return;
    const VkMicromapEXT mm = e.mm;
    const VkBuffer buffer = e.mm_buffer;
    const VmaAllocation memory = e.mm_memory;
    later(S, [mm, buffer, memory] {
        mm_destroy(dev.device, mm, nullptr);
        destroy_buffer(buffer, memory);
    });
    e.mm = VK_NULL_HANDLE, e.mm_buffer = VK_NULL_HANDLE, e.mm_memory = nullptr;
}
/// A mesh draw's entry let go (its caller erases it): its bottom level, its micromap, and its count slot, given again later
void let_mesh_go(State& S, MeshEntry& e) {
    drop_blas(S, e.b), drop_micromap(S, e);
    S.mesh_slots.give(e.slot, texture_frame_no()), e.slot = 0;
}

/// The cards' micro-triangles a triangle, as a subdivision level: 3 (64)
constexpr uint32_t kMeshOmmLevel = 3;
uint32_t mesh_omm_level() { return kMeshOmmLevel; }
/// Alpha under which a mesh card's micro-triangle is see-through
constexpr float kOmmAlpha = 0.5f;
/// The subdivision level (3 to 5) of the alpha-tested models' and the ground holes' micromaps (256 micro-triangles a triangle),
/// and of the falling leaves' (1024)
constexpr uint32_t kCutLevel = 4, kLeafCutLevel = 5;

/// Right after a fallback mesh draw of the pre-pass was recorded: its records, still the draw's, into world-space triangles
/// A mesh draw's bottom level is kept from an earlier frame this frame: built again every 4th frame only, each
/// draw in its own frame of them (built every frame Kokiri's 24 draws, 116k triangles, cost 2.2 ms of GPU a frame, the scene
/// part's largest cost, and the grass a frame or three old is the same grass but for the wind's sway)
/// A cascade's mesh draw's key: by its program and the cascade, its place among the frame's cascade blocks. Each cascade culls
/// the same programs apart, so keyed by program alone the nth draw was another cascade's triangles as soon as a cascade drew more
/// or fewer of them (after a reload, the Hyrule Field turf), and a kept bottom level held another cascade's draw: the shadows
/// came and went frame to frame
uint64_t cascade_pk(uint64_t program, uint32_t which) { return mix(mix(program, 0xca5cadeull), 0x5eed0000ull + which); }
/// The entry was made for this draw: what its bottom level holds and how it is placed are this draw's
bool mesh_same(const MeshEntry& e, bool cascade, uint32_t which, bool ccw, uint64_t program) {
    return e.cascade == cascade && (!cascade || e.which == which) && e.ccw == ccw && e.program == program;
}
bool mesh_kept(const State& S, const MeshEntry& e, uint64_t frame) {
    constexpr uint32_t every = 4;   // (the frames between a draw's bottom level's builds)
    return e.b.as && e.b.built && (frame + e.slot) % every != 0 && frame - e.b.built < 2 * every && !S.log_frame;
}

/// A mesh draw of the game's static shadow map (drawn once, while its area loads: scene_note_draw): its triangles for the
/// area. No top level is built in a loading frame and the draw's count is not known to the CPU, so they do not go to the
/// frame's arena: rt_scene_mesh.comp reserves their place in a pool itself (and their opacity states', a card's), says it in
/// the draw's count slot, and the bottom level is built from there once the slot is read back (scene_tlas). By the map's own
/// camera, as a cascade's draw. kStaticCorners: the most corners a draw may have
constexpr uint32_t kStaticCorners = 3 * 600000;
bool make_pool(State& S) {
    if (S.pool_tried) return S.pool != VK_NULL_HANDLE;
    S.pool_tried = true;
    constexpr uint64_t want = 192ull << 20;   // (the pool for the static shadow map's mesh draws' triangles)
    if (!create_device_buffer(want, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                        VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR |
                                        (omm_ok ? VK_BUFFER_USAGE_MICROMAP_BUILD_INPUT_READ_ONLY_BIT_EXT : 0),
                              S.pool, S.pool_memory))
        return S.pool = VK_NULL_HANDLE, false;
    S.pool_address = address_of(S.pool), S.pool_bytes = want;
    if (S.pool_address % kOmmAlign)   // (rt_scene_mesh.comp aligns its reservations from the pool's start: capture_static_mesh)
        logf("vk: rt scene: the static mesh pool is not 256-aligned (%#llx): its cards' micromaps are left out", (unsigned long long)S.pool_address);
    logf("vk: rt scene: the static shadow map's mesh draws are kept in a pool of %llu MB", (unsigned long long)(want >> 20));
    return true;
}

void capture_static_mesh(State& S, VkCommandBuffer cmd, const Program& p) {
    const uint64_t records = fallback_records_now();
    if (!records || !p.fallback_record_words || p.fallback_topology != VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST || !make_mesh(S) || !make_pool(S)) return;
    float c[0xb0 / 4], vp[16];
    if (!S.mesh_block || !ub_read(S.mesh_block, c, sizeof c)) return;
    const float* proj = c + 0x70 / 4;
    const float view[16] = {c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9], c[10], c[11], 0, 0, 0, 1};
    for (int r = 0; r < 4; r++)
        for (int k = 0; k < 4; k++) {
            float sum = 0;
            for (int i = 0; i < 4; i++) sum += proj[r * 4 + i] * view[i * 4 + k];
            if (!std::isfinite(sum)) return;
            vp[r * 4 + k] = sum;
        }
    MeshPush mp{};
    mp.most_edge = mesh_edge();
    if (!invert4(vp, mp.inv_vp)) return;
    const uint64_t pk = mix(p.key, 0x57a71c57ull), key = mix(pk, S.static_mesh_nth[pk]++);
    const uint64_t frame = texture_frame_no();
    MeshEntry& e = S.meshes[key];
    if (e.pooled) return;   // (taken already)
    if (!e.slot && !(e.slot = S.mesh_slots.take(frame))) return void(S.meshes.erase(key));   // (every slot taken: not kept)
    e.noted = texture_frame_no();
    e.cascade = true, e.pooled = true, e.captured = frame, e.ccw = S.mesh_ccw, e.program = p.key, e.cap = 0;
    e.alpha_why = hit::Why::kPooled;   // (its cards, where it has any, are cut by micromaps alone: the pool's states are not the arena's bits)
    // (a card: as capture_mesh has it)
    VkImageView alpha = VK_NULL_HANDLE;
    if (S.mesh_uv && S.mesh_tex && make_omm(S)) {
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (texture_of((int)(S.mesh_tex & 0xFFFFF), &nt, &nv, &has_view))
            if (Texture* t = texture_get(&nt, true)) alpha = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample);
    }
    const bool shape = !alpha && S.mesh_shape && S.mesh_uv && make_omm(S) && S.omm_shape;
    // (its micromap's data and triangle array are 256-aligned from the pool's start, rt_scene_mesh.comp's reservation: an
    // unaligned pool has none)
    e.cards = (alpha != VK_NULL_HANDLE || shape) && !(S.pool_address % kOmmAlign);
    const uint32_t omm_words = (1u << (2 * mesh_omm_level())) / 32;
    const uint64_t slot = S.mesh_counts_address + (uint64_t)e.slot * kMeshSlotWords * 4;
    mp.records = records, mp.count = slot, mp.words = record_words(p), mp.pos = 1;
    mp.pool = S.pool_address, mp.pool_bytes = (uint32_t)std::min<uint64_t>(S.pool_bytes, 0xffffffffull);
    end_pass(cmd);
    if (S.pool_reset) vkCmdFillBuffer(cmd, S.pool, 0, 16, 16), S.pool_reset = false;   // (the bytes used: after this word and its row)
    full_barrier(cmd, "barrier (rt scene: before a static mesh draw's records are read)");
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.mesh);
    mp.header = hit::kMeshRecordsHeader | 0x40000000u | 0x20000000u, mp.cap = e.cards ? omm_words * 4 + 8 : 0;   // (the reservation)
    vkCmdPushConstants(cmd, S.mesh_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof mp, &mp);
    checkpoint_mark(cmd, p.key, 'M');   // (RX_VK_CHECKPOINTS: the static shadow map's draw, by its program)
    vkCmdDispatch(cmd, 1, 1, 1);
    full_barrier(cmd, "barrier (rt scene: a static mesh draw's place taken)");
    mp.header = hit::kMeshRecordsHeader | 0x40000000u, mp.cap = kStaticCorners;
    vkCmdPushConstants(cmd, S.mesh_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof mp, &mp);
    rt_mark(cmd, "rt scene: a static mesh draw's triangles");
    vkCmdDispatch(cmd, (kStaticCorners + 63) / 64, 1, 1);
    full_barrier(cmd, "barrier (rt scene: a static mesh draw's triangles written)");
    if (e.cards) {
        constexpr float threshold = kOmmAlpha;
        OmmPush op{};
        op.records = records, op.data = S.pool_address, op.triangles = slot;
        op.words = record_words(p), op.count = kStaticCorners / 3, op.uv = S.mesh_uv, op.header = hit::kMeshRecordsHeader | 0x8000u | mesh_omm_level() << 16;
        op.lod = 0.0f, op.threshold = shape ? S.mesh_threshold : threshold;
        if (shape) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm_shape);
        } else {
            const VkDescriptorImageInfo ii{S.mips, alpha, VK_IMAGE_LAYOUT_GENERAL};
            VkWriteDescriptorSet w{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w.dstBinding = 0, w.descriptorCount = 1, w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w.pImageInfo = &ii;
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm_layout, 0, 1, &w);
        }
        vkCmdPushConstants(cmd, S.omm_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof op, &op);
        rt_mark(cmd, "rt scene: a static mesh draw's opacity");
        vkCmdDispatch(cmd, (op.count + 63) / 64, 1, 1);
        full_barrier(cmd, "barrier (rt scene: a static mesh draw's opacity written)");
    }
    descriptors_disturbed();
    S.static_mesh_keys.push_back(key);
    S.static_mesh_done++;
}

void capture_mesh(State& S, VkCommandBuffer cmd, const Program& p) {
    S.native_pending = false;   // (its draw is counted here)
    if (S.mesh_static) return capture_static_mesh(S, cmd, p);
    const uint64_t records = fallback_records_now();
    if (!records || !p.fallback_record_words || p.fallback_topology != VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST || !S.cam.valid || !make_mesh(S)) return;
    // (a cascade's draw: by that pass's camera, the projection at 0x70 of its block times the view at its head, as the vertex
    // stages of the cascades' models multiply them. Counted apart from the scene's draws of the same program: those come and
    // go with the camera's culling)
    float vp[16];
    const uint64_t pk = S.mesh_cascade ? cascade_pk(p.key, S.mesh_which) : p.key;
    if (S.mesh_cascade) {
        float c[0xb0 / 4];
        if (!S.mesh_block || !ub_read(S.mesh_block, c, sizeof c)) return;
        const float* proj = c + 0x70 / 4;
        if (S.log_frame) {
            char line[1400];
            int n = snprintf(line, sizeof line, "vk: rt scene log: cascade block %#llx for %016llx:", (unsigned long long)S.mesh_block, (unsigned long long)p.key);
            for (int i = 0; i < 0xb0 / 4 && n < 1300; i++) n += snprintf(line + n, sizeof line - n, "%s%.5g", i % 4 ? " " : " | ", c[i]);
            logf("%s", line);
        }
        const float view[16] = {c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9], c[10], c[11], 0, 0, 0, 1};
        for (int r = 0; r < 4; r++)
            for (int k = 0; k < 4; k++) {
                float sum = 0;
                for (int i = 0; i < 4; i++) sum += proj[r * 4 + i] * view[i * 4 + k];
                if (!std::isfinite(sum)) return;
                vp[r * 4 + k] = sum;
            }
    } else {
        std::memcpy(vp, S.cam.vp, sizeof vp);
    }
    const uint64_t key = mix(pk, S.mesh_nth[pk]++);
    MeshEntry& e = S.meshes[key];
    if (!e.slot && !(e.slot = S.mesh_slots.take(texture_frame_no()))) return void(S.meshes.erase(key));   // (every slot taken: not kept)
    e.noted = texture_frame_no();
    // (a draw's bottom level is built again every few frames only, each draw in its own frame of them: built every frame
    // Kokiri's 24 draws (116k triangles) cost 2.2 ms of GPU a frame, the scene part's largest cost by far, and the grass a
    // frame or three old is the same grass but for the wind's sway. Kept only when it is the same draw, the same program,
    // cascade and winding, compared before they are written; else built again now)
    const bool same = mesh_same(e, S.mesh_cascade, S.mesh_which, S.mesh_ccw, p.key);
    e.cascade = S.mesh_cascade, e.which = S.mesh_which, e.ccw = S.mesh_ccw, e.program = p.key;
    const uint64_t frame = texture_frame_no();
    if (same && mesh_kept(S, e, frame)) {
        MeshDraw kept{mix(pk, S.mesh_nth[pk] - 1), 0, e.cap, e.cards, 0, true};
        S.mesh_draws.push_back(kept);
        S.st_mesh_kept++;
        return;
    }
    // (the corners it is sized for: a quarter more than the draw's last count known, by steps, so it is not made again each frame)
    invalidate_mapped(S.mesh_counts_memory, kMeshSlots * kMeshSlotWords * 4);
    const uint32_t* slot = S.mesh_counts_map + (size_t)e.slot * kMeshSlotWords;
    const uint32_t seen = std::min<uint32_t>(slot[0], 3u << 20);
    if (S.log_frame) {   // (the draw's records as last read back, to find what its lines are)
        char line[1800];
        int n = snprintf(line, sizeof line, "vk: rt scene log: mesh %016llx: %u words a record, %u corners, uv word %u, alpha texture %x;",
                         (unsigned long long)p.key, p.fallback_record_words, seen, S.mesh_uv, S.mesh_tex);
        for (const Stage& st : p.stages) {
            n += snprintf(line + n, sizeof line - n, " stage %d/%x stores", st.nvn_stage, (unsigned)st.vk_stage);
            for (size_t a = 0; a < 512 && n < 600; a++)
                if (st.info.stores.mask[a]) n += snprintf(line + n, sizeof line - n, " %zu", a);
            n += snprintf(line + n, sizeof line - n, "; loads");
            for (size_t a = 0; a < 512 && n < 900; a++)
                if (st.info.loads.mask[a]) n += snprintf(line + n, sizeof line - n, " %zu", a);
            n += snprintf(line + n, sizeof line - n, "; tex");
            for (const auto& td : st.info.texture_descriptors) n += snprintf(line + n, sizeof line - n, " %d", (int)td.type);
            n += snprintf(line + n, sizeof line - n, ";");
        }
        for (uint32_t c = 0; c < 3; c++) {
            n += snprintf(line + n, sizeof line - n, " | corner %u:", c);
            for (uint32_t i = 0; i < std::min<uint32_t>(p.fallback_record_words, 40) && n < 1700; i++) {
                float f;
                std::memcpy(&f, &slot[1 + c * 40 + i], 4);
                n += snprintf(line + n, sizeof line - n, " %.4g", f);
            }
        }
        logf("%s", line);
    }
    uint32_t want = seen + seen / 4 + 3 * 256;
    want = (want + 3 * 1024 - 1) / (3 * 1024) * (3 * 1024);
    if (!e.cap) want = std::max<uint32_t>(want, 3 * 16384);   // (not known yet)
    // (a card: the texture coordinates' word and the alpha texture were found when the draw was noted)
    VkImageView alpha = VK_NULL_HANDLE;
    uint32_t alpha_texture = 0;   // (its texture's creation number, and the pack generation it was resolved at: mesh_bake)
    uint64_t alpha_pack = 0;
    if (S.mesh_uv && S.mesh_tex && (make_omm(S) || scene_alpha())) {
        nvn_tex nt;
        nvn_view nv;
        bool has_view = false;
        if (texture_of((int)(S.mesh_tex & 0xFFFFF), &nt, &nv, &has_view))
            if (Texture* t = texture_get(&nt, true)) {
                VkFormat vf = VK_FORMAT_UNDEFINED;
                alpha = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample, &vf);
                alpha_texture = t->id, alpha_pack = texture_pack_generation();
                // (its material: the array whose alpha cuts the cards is their albedo, when its view is an sRGB one)
                if (alpha && !e.material && is_srgb(vf)) {
                    const auto known = S.tex_slot.find(t->id);
                    if (known != S.tex_slot.end()) {
                        e.material = known->second;
                    } else if (S.materials_next < kMaterials) {
                        e.material = S.materials_next++;
                        S.tex_slot[t->id] = e.material;
                        S.mean_jobs.push_back({e.material, nt, nv, has_view, true});
                        S.st_mat[5]++;
                    }
                }
            }
    }
    const bool shape = !alpha && S.mesh_shape && S.mesh_uv && (make_omm(S) || scene_alpha()) && (S.omm_shape || scene_alpha());
    const bool cards = alpha != VK_NULL_HANDLE || shape;
    if (want > e.cap || want * 2 < e.cap || cards != e.cards) {
        drop_blas(S, e.b);
        drop_micromap(S, e);
        e.cap = want, e.cards = cards;
    }
    const uint64_t bytes = ((uint64_t)e.cap * 12 + 15) & ~15ull;
    MeshPush mp{};
    mp.most_edge = mesh_edge();
    if (S.mesh_arena_used + bytes > S.mesh_arena_bytes || !invert4(vp, mp.inv_vp)) return;
    e.alpha = {};   // (made again below with this capture's triangles)
    e.alpha_why = cards ? hit::Why::kNotBaked : S.mesh_uv ? hit::Why::kNoTexture : hit::Why::kSolidMesh;
    mp.records = records, mp.result = S.mesh_arena_address + S.mesh_arena_used, mp.count = S.mesh_counts_address + (uint64_t)e.slot * kMeshSlotWords * 4;
    mp.words = record_words(p), mp.cap = e.cap, mp.header = hit::kMeshRecordsHeader;
    mp.pos = 1;   // (the lines are in attribute order, the position's first: after the validity word)
    // (called from scene_fallback_recorded: outside any pass, right after the barrier that follows the fallback's stages, so
    // the records are written and visible. No barrier after: what this writes (its range of the mesh arena, its count slot, the
    // micromap states below) is read only by scene_tlas's builds, behind their own barriers, and by the CPU frames later; the
    // game's draw after it only reads the records, as this does; the thread's next fallback draw resets them behind a barrier)
    end_pass(cmd);   // (none open: nothing)
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.mesh);
    vkCmdPushConstants(cmd, S.mesh_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof mp, &mp);
    checkpoint_mark(cmd, p.key, 'M');   // (RX_VK_CHECKPOINTS: named in a lost device's report, by its program)
    vkCmdDispatch(cmd, (e.cap + 63) / 64, 1, 1);
    descriptors_disturbed();
    MeshDraw md{mix(pk, S.mesh_nth[pk] - 1), S.mesh_arena_used, e.cap, false, 0};
    if (e.cascade) S.st_mesh_cascade++;
    const uint32_t omm_words = (1u << (2 * mesh_omm_level())) / 32;
    const uint64_t ostart = omm_align(S.omm_arena_used), obytes = omm_bytes((uint64_t)e.cap / 3, omm_words);
    constexpr float alpha_threshold = kOmmAlpha;
    if (cards && scene_alpha()) {   // (no micromaps: the same states, into the arena of bits that lasts as long as the bottom level)
        hit::MeshBake mb;
        mb.records = records, mb.words = record_words(p), mb.uv = S.mesh_uv, mb.level = hit::mesh_level(), mb.prims = e.cap / 3;
        mb.threshold = shape ? S.mesh_threshold : alpha_threshold, mb.shape = shape, mb.alpha = alpha;
        mb.texture = alpha_texture, mb.pack = alpha_pack;
        e.alpha = hit::mesh_bake(cmd, md.key, mb, frame, &e.alpha_why);
        if (!e.alpha) {
            // (refused: no bits for these cards. Its bottom level of before goes too, so no frame places it whole as a solid
            // block (FORCE_OPAQUE, no bits) nor drops it for disagreeing with the entry: left out until a bake is had)
            drop_blas(S, e.b);
            return;
        }
        md.cards = true;
        S.st_cards++;
    } else if (cards && ostart + obytes <= S.omm_arena_bytes) {
        // (the same records once more: each triangle's 64 states and its VkMicromapTriangleEXT)
        constexpr float threshold = kOmmAlpha;
        OmmPush op{};
        op.records = records, op.data = S.omm_arena_address + ostart, op.triangles = omm_triangles_at(op.data, (uint64_t)e.cap / 3, omm_words);
        op.words = record_words(p), op.count = e.cap / 3, op.uv = S.mesh_uv, op.header = hit::kMeshRecordsHeader | mesh_omm_level() << 16, op.lod = 0.0f;
        op.threshold = shape ? S.mesh_threshold : threshold;
        if (shape) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm_shape);
        } else {
            const VkDescriptorImageInfo ii{S.mips, alpha, VK_IMAGE_LAYOUT_GENERAL};
            VkWriteDescriptorSet w{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w.dstBinding = 0, w.descriptorCount = 1, w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w.pImageInfo = &ii;
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.omm_layout, 0, 1, &w);
        }
        vkCmdPushConstants(cmd, S.omm_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof op, &op);
        rt_mark(cmd, "rt scene: a mesh draw's opacity");
        vkCmdDispatch(cmd, (op.count + 63) / 64, 1, 1);   // (the records alone read, as the dispatch above: no barrier between; the micromaps' build has its own)
        descriptors_disturbed();
        md.cards = true, md.omm = ostart;   // (the build finds its triangle array with omm_triangles_at, as op.triangles here)
        S.omm_arena_used = ostart + obytes;
        S.st_cards++;
    }
    S.mesh_draws.push_back(md);
    S.mesh_arena_used += bytes;
    S.st_mesh++, S.st_mesh_tris += seen / 3, S.st_mesh_cap += e.cap / 3;
}

// ---- draws captured by transform feedback ------------------------------------------------------------------------------
/// A vertex stage's SPIR-V with its position captured: the TransformFeedback capability, the Xfb execution mode, and the
/// position (a variable or a block's member decorated BuiltIn Position) at offset 0 of buffer 0, 16 bytes a vertex.
/// (longshot, #1449) extra 1: also the stage's vec4 outputs at Locations 6, 8 and 10 (a flow-map water's three UVs, the
/// temporal chain's motion capture: vk_temporal.h CaptureFlow) at offsets 16, 32 and 48, 64 bytes a vertex; extra 2: its output at
/// Location 6 (a fragment-stage scroll's UV: vk_temporal.h CaptureScroll) at offset 16, 32 bytes a vertex; false if one is
/// missing
bool xfb_patch(std::vector<uint32_t>& w, int extra) {
    if (w.size() < 6 || w[0] != 0x07230203) return false;
    size_t caps_end = 5, modes_at = 0, pos_at = 0;
    uint32_t entry = 0, pos_id = 0, pos_member = 0;
    bool has_cap = false, member = false;
    std::unordered_map<uint32_t, uint32_t> location_of;   // (id -> its Location decoration)
    std::unordered_set<uint32_t> outputs;                 // (the Output variables)
    for (size_t i = 5; i < w.size();) {
        const uint32_t op = w[i] & 0xffff, n = w[i] >> 16;
        if (!n || i + n > w.size()) return false;
        if (op == 17) {   // (OpCapability)
            has_cap |= w[i + 1] == 53;
            caps_end = i + n;
        } else if (op == 15) {   // (OpEntryPoint: the vertex stage's)
            if (w[i + 1] == 0) entry = w[i + 2];
            modes_at = i + n;
        } else if (op == 16 || op == 331) {   // (OpExecutionMode, OpExecutionModeId)
            modes_at = i + n;
        } else if (op == 71 && n >= 4 && w[i + 2] == 11 && w[i + 3] == 0) {   // (OpDecorate id BuiltIn Position)
            pos_at = i + n, pos_id = w[i + 1], member = false;
        } else if (op == 72 && n >= 5 && w[i + 3] == 11 && w[i + 4] == 0) {   // (OpMemberDecorate type member BuiltIn Position)
            pos_at = i + n, pos_id = w[i + 1], pos_member = w[i + 2], member = true;
        } else if (op == 71 && n >= 4 && w[i + 2] == 30) {   // (OpDecorate id Location n)
            location_of[w[i + 1]] = w[i + 3];
        } else if (op == 59 && n >= 4 && w[i + 3] == 3) {   // (OpVariable type id Output)
            outputs.insert(w[i + 2]);
        } else if (op == 54) {   // (OpFunction: the declarations are over)
            break;
        }
        i += n;
    }
    if (!entry || !pos_at || !modes_at || pos_at < modes_at) return false;
    std::vector<uint32_t> also;   // (extra 1: the Output variables at Locations 6, 8 and 10, in that order; extra 2: at Location 6)
    const std::vector<uint32_t> wanted = extra == 1 ? std::vector<uint32_t>{6u, 8u, 10u} : extra == 2 ? std::vector<uint32_t>{6u}
                                                                                                      : std::vector<uint32_t>{};
    if (extra && wanted.empty()) return false;
    for (const uint32_t want : wanted) {
        uint32_t found = 0;
        for (const auto& [id, loc] : location_of)
            if (loc == want && outputs.count(id)) found = id;
        if (!found) return false;
        also.push_back(found);
    }
    const uint32_t stride = 16u * (uint32_t)(1 + also.size());
    std::vector<uint32_t> dec;
    for (const uint32_t d : {35u, 36u, 37u}) {   // (Offset 0, XfbBuffer 0, XfbStride)
        const uint32_t value = d == 37 ? stride : 0u;
        if (member) dec.insert(dec.end(), {(5u << 16) | 72u, pos_id, pos_member, d, value});
        else dec.insert(dec.end(), {(4u << 16) | 71u, pos_id, d, value});
    }
    for (size_t k = 0; k < also.size(); k++)   // (Offset 16 x (k + 1), XfbBuffer 0, XfbStride)
        for (const uint32_t d : {35u, 36u, 37u})
            dec.insert(dec.end(), {(4u << 16) | 71u, also[k], d, d == 35 ? 16u * (uint32_t)(k + 1) : d == 37 ? stride : 0u});
    w.insert(w.begin() + (ptrdiff_t)pos_at, dec.begin(), dec.end());   // (from the back: the places before stay)
    const uint32_t mode[3] = {(3u << 16) | 16u, entry, 11u};         // (OpExecutionMode entry Xfb)
    w.insert(w.begin() + (ptrdiff_t)modes_at, mode, mode + 3);
    if (!has_cap) {
        const uint32_t cap[2] = {(2u << 16) | 17u, 53u};             // (OpCapability TransformFeedback)
        w.insert(w.begin() + (ptrdiff_t)caps_end, cap, cap + 2);
    }
    return true;
}

/// The asked programs' vertex stages read from the program cache, patched and made modules: on a worker, behind the game's own
/// builds (jobs_push_late: the cache is read whole). A stage found that cannot be patched or made, or a program with none, is
/// settled for good (its draws are left out of the cascades); one not kept yet is asked again 180, 360 and 720 frames on, and
/// then given up: asked forever, every 180 frames a thread walked the whole program cache again
constexpr uint8_t kXfbAsks = 4;
/// RX_VK_RT_XFB: 0 no capture of the cascades' draws; 1 (the default) the capture
int xfb_mode() {
    static const int m = env_int("RX_VK_RT_XFB", 1);
    return m;
}
void xfb_scan(State& S) {
    jobs_push_late([&S] {
        // (by the program's id, mix(key, variant): the entries that want its vertex stage, each with xfb_patch's extra.
        // (longshot, #1449) an entry of the motion capture's flow class has an id of its own: its base is the program's)
        std::unordered_map<uint64_t, std::vector<std::pair<uint64_t, uint8_t>>> want;
        size_t wanted = 0;
        {
            std::lock_guard lk(S.xfb_mu);
            for (const auto& [k, m] : S.xfb_modules)
                if (!m.done && !m.retry)   // (one waiting for its next ask is not counted asked again)
                    want[m.base ? m.base : k].push_back({k, m.extra}), wanted++;
        }
        std::unordered_map<uint64_t, VkShaderModule> made;
        std::unordered_map<uint64_t, const char*> why;   // (a wanted stage found and not made: what stopped it)
        std::mutex mu;
        program_cache_each([&](const KeptProgram& k) {
            const auto wa = want.find(mix(k.key, k.variant));
            if (wa == want.end()) return;
            for (const auto& [id, extra] : wa->second) {
                const auto stopped = [&, id = id](const char* what) {
                    std::lock_guard lk(mu);
                    why[id] = what;
                };
                bool vertex = false;
                for (const auto& st : k.stages) {
                    if (st.first != VK_SHADER_STAGE_VERTEX_BIT) continue;
                    vertex = true;
                    std::vector<uint32_t> spv = st.second;
                    if (!xfb_patch(spv, extra)) {
                        stopped(extra ? "its vertex stage's position or captured outputs were not found in the SPIR-V"
                                      : "its vertex stage's position was not found in the SPIR-V");
                        break;
                    }
                    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
                    mi.codeSize = spv.size() * 4, mi.pCode = spv.data();
                    VkShaderModule m{};
                    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) {
                        stopped("the patched module was refused");
                        break;
                    }
                    std::lock_guard lk(mu);
                    VkShaderModule& slot = made[id];
                    if (slot) vkDestroyShaderModule(dev.device, slot, nullptr);   // (two records of one variant: the later one)
                    slot = m;
                    break;
                }
                if (!vertex) stopped("the kept program has no vertex stage");
            }
        });
        const uint64_t frame = texture_frame_no();
        size_t got = 0;
        std::lock_guard lk(S.xfb_mu);
        std::vector<uint64_t> ids;
        for (const auto& [base, list] : want)
            for (const auto& [id, extra] : list) ids.push_back(id);
        for (const uint64_t id : ids) {
            State::XfbModule& m = S.xfb_modules[id];
            m.used = frame;
            const auto it = made.find(id);
            if (it != made.end()) {
                m.module = it->second, m.done = true, got++;
                continue;
            }
            const auto w = why.find(id);
            const bool give_up = w != why.end() || ++m.asked >= kXfbAsks;
            if (give_up) m.done = true, m.module = VK_NULL_HANDLE;
            else m.retry = frame + (180ull << (m.asked - 1));
            static std::atomic<int> told{0};
            if (told++ < 24)
                logf("vk: rt scene: no capturing vertex stage for program id %016llx: %s%s", (unsigned long long)id,
                     w != why.end() ? w->second : "not in the program cache (this key and variant)",
                     w != why.end() ? "" : give_up ? ", given up" : ", asked again later");
        }
        S.xfb_scanning = false;
        logf("vk: rt scene: %zu of %zu vertex stages made to capture their positions (transform feedback)", got, wanted);
    });
}

bool make_xfb(State& S) {
    if (S.xfb_tried) return S.xfb != VK_NULL_HANDLE;
    S.xfb_tried = true;
    constexpr uint64_t want = 16ull << 20;   // (the transform feedback capture buffer)
    if (!xfb_ok || !make_mesh(S) ||
        !create_device_buffer(want, VK_BUFFER_USAGE_TRANSFORM_FEEDBACK_BUFFER_BIT_EXT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                        VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                              S.xfb, S.xfb_memory))
        return S.xfb = VK_NULL_HANDLE, false;
    S.xfb_address = address_of(S.xfb), S.xfb_bytes = want;
    logf("vk: rt scene: draws of unknown vertex rules are captured by transform feedback (%llu MB)", (unsigned long long)(want >> 20));
    return true;
}

/// A draw the notes cannot place (instanced, a layout of another family): taken by transform feedback when its vertex stage is
/// of the particles' family: its uniform buffer 13 holds the pass's view (floats 16 to 31) and projection (32 to 47), both
/// column major, read from the stages of the Lost Woods' falling leaves (e5d0b50dac040b67, 962f21bb3f31cb13). On the frames
/// its bottom level is kept nothing is asked. True: taken (kept, or its capture asked for)
void log_candidate(const NvnState& s, const Program& p, const DrawArgs& d, Reason why);
/// The capture this thread's last draw asked for (xfb_note), taken by the same thread's draw (scene_xfb_wanted, then
/// rt_xfb_capture into that draw's own cmd): one a thread, as xfb_wanted, so a note is only ever taken by the draw of the
/// thread that made it
thread_local State::XfbPending xfb_pending;
bool xfb_note(State& S, const NvnState& s, const Program& p, const DrawArgs& d, uint64_t frame) {
    static const bool on = xfb_mode() != 0;
    if (!on || !xfb_ok || d.mesh || !d.indexed || d.indirect || d.prim != NVN_DRAW_PRIMITIVE_TRIANGLES || d.count < 3 ||
        d.instances < 1 || d.instances > 4096 || (uint64_t)d.count * (uint64_t)d.instances > 300000)
        return false;
    const Stage* vs = nullptr;
    for (const Stage& st : p.stages) {
        // (the Xfb mode is the last stage before the rasterizer's: with a tessellation or geometry stage after the vertex
        // stage, the patched vertex stage would not be)
        if (st.vk_stage & (VK_SHADER_STAGE_TESSELLATION_CONTROL_BIT | VK_SHADER_STAGE_TESSELLATION_EVALUATION_BIT | VK_SHADER_STAGE_GEOMETRY_BIT))
            return false;
        if (st.nvn_stage == 0) vs = &st;
    }
    if (!vs || !(vs->info.constant_buffer_mask & (1u << 13)) || vs->info.constant_buffer_used_sizes[13] < 192) return false;
    const nvn_p_bind_buf& block = s.ubo[0][10];
    float c[48];
    if (!block.addr || block.size < sizeof c || !ub_read(block.addr, c, sizeof c)) return false;
    State::XfbPending x;
    for (int r = 0; r < 4; r++)
        for (int k = 0; k < 4; k++) {
            float sum = 0;
            for (int i = 0; i < 4; i++) sum += c[32 + i * 4 + r] * c[16 + k * 4 + i];   // (P(r, i) V(i, k))
            if (!std::isfinite(sum)) return false;
            x.vp[r * 4 + k] = sum;
        }
    float inv[16];
    if (!invert4(x.vp, inv) || !make_xfb(S)) return false;
    const uint64_t pk = mix(p.key, 0xfeedbacc0ull);
    const auto it = S.meshes.find(mix(pk, S.mesh_nth[pk]));
    if (it != S.meshes.end() && it->second.slot && mesh_kept(S, it->second, frame)) {
        const MeshEntry& e = it->second;
        MeshDraw kept{mix(pk, S.mesh_nth[pk]++), 0, e.cap, e.cards, 0, true};
        S.mesh_draws.push_back(kept);
        S.st_mesh_kept++;
        return true;
    }
    x.on = true, x.pk = pk, x.corners = (uint32_t)d.count / 3 * 3 * (uint32_t)d.instances, x.ccw = s.poly.front == NVN_FRONT_FACE_CCW;
    xfb_pending = x;
    xfb_wanted = true;
    if (S.xfb_told.size() < 24 && S.xfb_told.insert(p.key).second)
        logf("vk: rt scene: a draw of a sun cascade taken by transform feedback (program id %016llx), next line:",
             (unsigned long long)mix(p.key, p.variant)),
            log_candidate(s, p, d, R_CAPTURE);
    return true;
}

constexpr uint64_t kLeafCorners = 3 * 100000;           // (the most corners a leaf draw may have)
constexpr uint64_t kLeafIndexBytes = kLeafCorners / 3 * 2;  // (16-bit micromap indices, one a triangle)
constexpr uint32_t kLeafPrims = 64;                          // (the most triangles a leaf (one instance) may have to be cut)
/// The falling leaves' arena (32 MB), once
bool make_leaf(State& S) {
    if (S.leaf_tried) return S.leaf_arena != VK_NULL_HANDLE;
    S.leaf_tried = true;
    constexpr uint64_t want = 32ull << 20;
    if (!create_device_buffer(want, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                        VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR,
                              S.leaf_arena, S.leaf_arena_memory, true))
        return S.leaf_arena = VK_NULL_HANDLE, false;
    S.leaf_arena_address = address_of(S.leaf_arena), S.leaf_arena_bytes = want;
    logf("vk: rt scene: the falling leaves are captured for the sun's rays (%llu MB)", (unsigned long long)(want >> 20));
    return true;
}

/// A falling leaf's draw (leaf_program): an instanced quad the vertex stage places from the game's particle buffers, so taken
/// by transform feedback (xfb_note's family: the camera in uniform buffer 13), every frame. Its quad's cut: the draw's
/// coordinates (its first two-component attribute of a known format, not per instance), its index stream and its
/// fragment stage's first 2D texture (the leaf, its alpha). Needs transform feedback
void leaf_note(State& S, const NvnState& s, const Program& p, const DrawArgs& d, uint64_t frame) {
    if (!xfb_ok || d.mesh || !d.indexed || d.indirect || d.prim != NVN_DRAW_PRIMITIVE_TRIANGLES || d.count < 3 || d.instances < 1 ||
        (uint64_t)d.count * (uint64_t)d.instances > kLeafCorners)
        return;
    const Stage* vs = nullptr;
    const Stage* fs = nullptr;
    for (const Stage& st : p.stages) {
        if (st.vk_stage & (VK_SHADER_STAGE_TESSELLATION_CONTROL_BIT | VK_SHADER_STAGE_TESSELLATION_EVALUATION_BIT | VK_SHADER_STAGE_GEOMETRY_BIT))
            return;
        if (st.nvn_stage == 0) vs = &st;
        if (st.nvn_stage == 1) fs = &st;
    }
    static std::atomic<int> refused{0};
    if (!vs || !(vs->info.constant_buffer_mask & (1u << 13)) || vs->info.constant_buffer_used_sizes[13] < 192) {
        if (refused++ < 4)
            logf("vk: rt scene: a falling leaf's draw not taken: its vertex stage has no camera block (uniform buffer 13: %u bytes)",
                 vs ? vs->info.constant_buffer_used_sizes[13] : 0u);
        return;
    }
    const nvn_p_bind_buf& block = s.ubo[0][10];
    float c[48];
    if (!block.addr || block.size < sizeof c || !ub_read(block.addr, c, sizeof c)) return;
    State::XfbPending x;
    for (int r = 0; r < 4; r++)
        for (int k = 0; k < 4; k++) {
            float sum = 0;
            for (int i = 0; i < 4; i++) sum += c[32 + i * 4 + r] * c[16 + k * 4 + i];
            if (!std::isfinite(sum)) return;
            x.vp[r * 4 + k] = sum;
        }
    float inv[16];
    if (!invert4(x.vp, inv) || !make_xfb(S) || !make_leaf(S)) return;
    // (the quad's cut, keyed by its coordinates, indices and texture; made once in scene_tlas)
    uint64_t cut_key = 0;
    if (omm_ok && fs && d.count <= 3 * (int)kLeafPrims) {
        Cut k;
        for (int i = 0; i < s.nvattr && i < 16 && !k.format; i++) {
            const nvn_va_st a = attr(s, i);
            if (a.fmt != NVN_FORMAT_RG16F && a.fmt != NVN_FORMAT_RG16 && a.fmt != NVN_FORMAT_RG16SN && a.fmt != NVN_FORMAT_RG32F && a.fmt != NVN_FORMAT_RG8)
                continue;
            const uint32_t stream = a.stream & 15;
            if (!s.vbuf[stream].address || !s.vstream[stream].stride || s.vstream[stream].divisor || s.vbuf[stream].size < (uint64_t)a.offset + 8)
                continue;
            k.buf = s.vbuf[stream].address, k.size = s.vbuf[stream].size, k.stride = s.vstream[stream].stride, k.offset = a.offset;
            k.format = a.fmt;
        }
        const Shader::TextureDescriptor* td = nullptr;
        for (const auto& t : fs->info.texture_descriptors)
            if (t.type == Shader::TextureType::Color2D && (!td || t.cbuf_offset < td->cbuf_offset)) td = &t;
        if (td) k.tex = stage_cbuf_word(s, *fs, td->cbuf_index, td->cbuf_offset);
        if (k.format && (k.tex & 0xFFFFF) && d.ibuf) {
            cut_key = mix(mix(mix(mix(k.buf, k.offset), d.ibuf), k.tex), (uint64_t)d.count);
            State::LeafCut& lc = S.leaf_cuts[cut_key];
            lc.used = texture_frame_no();
            if (!lc.prims) lc.c = k, lc.ibuf = d.ibuf, lc.itype = (uint32_t)d.itype, lc.prims = (uint32_t)d.count / 3, lc.base_vertex = (uint32_t)std::max(0, d.base_vertex);
        }
    }
    x.on = true, x.pk = mix(p.key, 0x1eaf1eafull), x.corners = (uint32_t)d.count / 3 * 3 * (uint32_t)d.instances;
    x.ccw = s.poly.front == NVN_FRONT_FACE_CCW, x.leaf = true, x.leaf_cut = cut_key;
    xfb_pending = x;
    xfb_wanted = true;
    S.st_leaves++;
    if (S.xfb_told.size() < 24 && S.xfb_told.insert(mix(p.key, 0x1eaf)).second)
        logf("vk: rt scene: a falling leaf's draw taken by transform feedback (program id %016llx, its quad's cut %s), next line:",
             (unsigned long long)mix(p.key, p.variant), cut_key ? "known" : "not known: whole quads"),
            log_candidate(s, p, d, R_CAPTURE);
    (void)frame;
}

/// The skinned cut-outs (hair, straps) get bits where the rays test them. A skinned draw's triangles and their coordinates are the model's,
/// whatever the pose, and its bottom level is built from the draw's own index buffer: the bits made for the draw are the bits of every pose
bool skinned_bits() { return scene_alpha(); }

/// An alpha-tested draw's cut, when its program is of the family rt_scene_cut.comp's header tells of
void cut_note(const NvnState& s, const Program& p, Cut& c) {
    if (!(omm_ok || scene_alpha()) || s.nvattr <= 8) return;   // (micromaps, or baked bits in the rays: vk_rt_hit.h)
    const nvn_va_st uv = attr(s, 8);
    if (uv.fmt != NVN_FORMAT_RG16F && uv.fmt != NVN_FORMAT_RG16 && uv.fmt != NVN_FORMAT_RG16SN && uv.fmt != NVN_FORMAT_RG32F &&
        uv.fmt != NVN_FORMAT_RG8)
        return;
    const uint32_t stream = uv.stream & 15;
    if (!s.vbuf[stream].address || !s.vstream[stream].stride || s.vstream[stream].divisor || s.vbuf[stream].size < (uint64_t)uv.offset + 8)
        return;
    Cut k;
    for (const Stage& st : p.stages) {
        const bool block = (st.info.constant_buffer_mask & (1u << 5)) != 0;
        if (st.nvn_stage == 0 && block && st.info.constant_buffer_used_sizes[5] >= 24) {
            // (the material block's head, the coordinates' 2 x 3 matrix. The programs that pass the coordinates as they are
            // and read the block for something else were seen only with the identity there)
            float m[6];
            for (uint32_t i = 0; i < 6; i++) {
                const uint32_t w = stage_cbuf_word(s, st, 5, i * 4);
                std::memcpy(&m[i], &w, 4);
            }
            bool fine = (m[0] != 0.0f || m[2] != 0.0f) && (m[1] != 0.0f || m[3] != 0.0f);
            for (float f : m) fine = fine && std::isfinite(f);
            if (fine) std::memcpy(k.m, m, sizeof m);
        } else if (st.nvn_stage == 1) {
            const Shader::TextureDescriptor* td = nullptr;
            for (const auto& t : st.info.texture_descriptors)
                if (t.type == Shader::TextureType::Color2D && (!td || t.cbuf_offset < td->cbuf_offset)) td = &t;
            if (td) k.tex = stage_cbuf_word(s, st, td->cbuf_index, td->cbuf_offset);
            if (block && st.info.constant_buffer_used_sizes[5] >= 0x1b4) {   // (the threshold: `alpha < c5[108]` discards)
                const uint32_t w = stage_cbuf_word(s, st, 5, 0x1b0);
                float f;
                std::memcpy(&f, &w, 4);
                if (f > 0.0f && f <= 1.0f) k.threshold = f;
            }
        }
    }
    if (!(k.tex & 0xFFFFF)) return;
    k.buf = s.vbuf[stream].address, k.size = s.vbuf[stream].size, k.stride = s.vstream[stream].stride, k.offset = uv.offset;
    k.format = uv.fmt;
    c = k;
}

/// A terrain patch's holes. The ground's fragment stages (9be36373b6c47567, 58ad8db34a72f9ec, read from their SPIR-V)
/// discard where the patch's map (an array texture, its first layer, the nearest texel) has red or green over 128 / 255:
/// the mouth of a cave, the floor over an inside (in the Deku Tree the patch lay as a lid across the hall, for every ray).
/// The map's coordinates are the world's x and z through two scales and offsets of the fragment stage's uniform buffer 9
/// (floats 20, 22, 23 and 32, 34, 35). As a Cut: format kHoles, m the world's (x, z) to the map
void holes_note(const NvnState& s, const Program& p, Cut& c) {
    if (!omm_ok) return;
    for (const Stage& st : p.stages) {
        if (st.nvn_stage != 1 || !st.info.uses_demote_to_helper_invocation) continue;
        if (!(st.info.constant_buffer_mask & (1u << 9)) || st.info.constant_buffer_used_sizes[9] < 36 * 4) return;
        const Shader::TextureDescriptor* td = nullptr;
        for (const auto& t : st.info.texture_descriptors)
            if (t.type == Shader::TextureType::ColorArray2D && (!td || t.cbuf_offset < td->cbuf_offset)) td = &t;
        if (!td || st.info.texture_descriptors.size() != 1) return;   // (the pre-pass's stage: the map alone)
        float f[36];
        for (uint32_t i : {20u, 22u, 23u, 32u, 34u, 35u}) {
            const uint32_t w = stage_cbuf_word(s, st, 9, i * 4);
            std::memcpy(&f[i], &w, 4);
            if (!std::isfinite(f[i])) return;
        }
        Cut k;
        k.tex = stage_cbuf_word(s, st, td->cbuf_index, td->cbuf_offset);
        if (!(k.tex & 0xFFFFF) || f[20] * f[32] == 0.0f) return;
        k.m[0] = f[20] * f[32], k.m[1] = 0, k.m[2] = 0, k.m[3] = f[20] * f[32];
        k.m[4] = f[22] * f[32] + f[34], k.m[5] = f[23] * f[32] + f[35];
        k.threshold = 0.501860797405242919921875f;
        k.format = kHoles;
        c = k;
        return;
    }
}

void log_candidate(const NvnState& s, const Program& p, const DrawArgs& d, Reason why) {
    char line[1600];
    int n = snprintf(line, sizeof line, "vk: rt scene log: %-14s prog %016llx vs %016llx prim %d count %d inst %d bv %d it %d mesh %d ind %d",
                     reason_names[why], (unsigned long long)p.key, (unsigned long long)p.codes[0], d.prim, d.count, d.instances,
                     d.base_vertex, d.itype, (int)d.mesh, d.indirect ? 1 : 0);
    for (const Stage& st : p.stages) {
        if (st.nvn_stage != 1) continue;
        n += snprintf(line + n, sizeof line - n, " | fs %016llx a2c %d discard %d tex", (unsigned long long)p.codes[1], (int)s.ms.a2c,
                      (int)st.info.uses_demote_to_helper_invocation);
        for (const auto& td : st.info.texture_descriptors) n += snprintf(line + n, sizeof line - n, " %d", (int)td.type);
    }
    n += snprintf(line + n, sizeof line - n, " | cull %d front %d | %d attrs:", (int)s.poly.cull, (int)s.poly.front, s.nvattr);
    for (int i = 0; i < s.nvattr && i < 10; i++) {
        const nvn_va_st a = attr(s, i);
        n += snprintf(line + n, sizeof line - n, " %x+%u/s%u", (unsigned)a.fmt, (unsigned)a.offset, (unsigned)a.stream);
    }
    for (int i = 0; i < 4; i++)
        if (s.vbuf[i].address)
            n += snprintf(line + n, sizeof line - n, " | vb%d %#llx+%#llx stride %u div %u", i, (unsigned long long)s.vbuf[i].address,
                          (unsigned long long)s.vbuf[i].size, s.vstream[i].stride, s.vstream[i].divisor);
    for (int u = 1; u <= 3; u++) {   // (the object block whole, the first words of the material's and the bones')
        const nvn_p_bind_buf& b = s.ubo[0][u];
        if (!b.addr) continue;
        float f[48] = {};
        const int words = u == 1 ? 48 : 16;
        ub_read(b.addr, f, std::min<uint64_t>(b.size, (uint64_t)words * 4));
        n += snprintf(line + n, sizeof line - n, " | c%d+%#llx [", u + 3, (unsigned long long)b.size);
        for (int k = 0; k < words && n < 1500; k++) n += snprintf(line + n, sizeof line - n, k ? " %.5g" : "%.5g", f[k]);
        n += snprintf(line + n, sizeof line - n, "]");
    }
    logf("%s", line);
}

// The static shadow map's whole set let go, its mesh draws' bottom levels and micromaps with it (another area's batch, or
// an area that has none)
void let_statics_go(State& S) {
    area_loads.fetch_add(1, std::memory_order_relaxed);   // (the histories of the place before end: history_epoch)
    S.statics.clear(), S.static_keys.clear(), S.statics_gone.clear();
    std::memset(S.static_left, 0, sizeof S.static_left), S.static_draws = S.static_mesh = 0, S.static_added = 0;
    for (const uint64_t key : S.static_mesh_keys) {
        const auto it = S.meshes.find(key);
        if (it == S.meshes.end()) continue;
        let_mesh_go(S, it->second);
        S.meshes.erase(it);
    }
    S.static_mesh_keys.clear(), S.static_mesh_nth.clear(), S.pool_reset = true;
    S.static_mesh_asked = S.static_mesh_done = 0;
}

// Past a loading screen into an area that draws no static shadow map of its own (walking out of the Market: of its 1586
// casters, 1528 were let go by their streams' writes, the 58 others kept in a scene of 206 draws a frame that never drew a
// batch: the Market's geometry where that area stands, stray shadows), the area before's casters left.
// Another area loaded is known by its writes: a static noted before the gap let go since (gap_stale). A pause with no
// scene writes nothing and keeps the set; an area whose batch comes (during the loading screen or after) is past it
constexpr uint64_t kStaticWait = 30;   // (frames after the gap for a batch to start)
constexpr bool statics_orphaned(uint64_t frame, uint64_t gap_at, uint64_t gap_from, uint64_t static_frame, uint64_t gap_stale,
                                uint64_t statics) {
    return statics && gap_stale && static_frame <= gap_from && frame >= gap_at + kStaticWait;
}

void begin_frame(State& S, uint64_t frame) {
    // (what the frame before drew too late for its own top level is this frame's to place)
    if (frame == S.frame + 1) S.carried = std::move(S.late);
    else S.carried.clear();
    // (frames with no scene between: a loading screen, another area, whose models stand at the same coordinates)
    if (frame != S.frame + 1)
        S.remembered.clear(), S.skin_notes.clear(), S.gap_from = S.scene_frame, S.gap_at = frame, S.gap_stale = 0;
    S.late.clear(), S.geos.clear(), S.cam_block = 0, S.cascade_blocks.clear();
    S.mesh_draws.clear(), S.mesh_nth.clear(), S.mesh_arena_used = 0, S.mesh_pending = false, S.omm_arena_used = 0;
    S.xfb_used = 0;
    // (the falling leaves captured after the frame before's top level: this frame's to place. Their arena is written again
    // only after this frame's top level is recorded)
    if (frame == S.frame + 1) S.leaf_now = std::move(S.leaf_late);
    else S.leaf_now.clear();
    S.leaf_late.clear(), S.leaf_arena_used = 0;
    S.frame = frame;
    if ((frame & 15) == 0) S.st_note_frames++;
    S.notes.clear();
    S.depth = nullptr, S.area = 0, S.cam.valid = false;
    std::memset(S.reasons, 0, sizeof S.reasons);
    constexpr uint64_t kLogAt = 200;   // (the frame with a scene whose candidates RX_VK_RT_LOG logs)
    S.log_frame = log_on() && !S.log_done && S.frames >= kLogAt;
    if (S.log_frame) S.lit_logged = 0;
}

// ---- the debug picture --------------------------------------------------------------------------------------------------
int debug_mode_of(const char* v) {   // (0: none; 100: the top level built, no picture)
    return !strcmp(v, "tlas") ? 1 : !strcmp(v, "tlasn") ? 2 : !strcmp(v, "tlasd") ? 3 : !strcmp(v, "tlasi") ? 4 : !strcmp(v, "tlasf") ? 5
           : !strcmp(v, "tlasm") ? 6 : !strcmp(v, "tlasg") ? 7 : !strcmp(v, "tlasu") ? 8 : !strcmp(v, "tlass") ? 9 : !strcmp(v, "tlase") ? 11 : !strcmp(v, "build") ? 100 : 0;
}
int debug_mode() {
    static const int m = debug_mode_of(debug_view());
    return m;
}
bool make_debug_common(State& S);
/// The debug picture's layout, sampler and counters (once), and its build for the scene's format `f` (once a format)
bool make_debug(State& S, SceneFormat f) {
    if (f == kSceneNone) return false;
    if (!S.debug_common_tried) {
        S.debug_common_tried = true;
        if (!make_debug_common(S)) return false;
    }
    if (!S.debug_layout) return false;
    if (S.debug_tried[f]) return S.debug[f] != VK_NULL_HANDLE;
    S.debug_tried[f] = true;
    const bool rgba = f == kSceneRGBA16F;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = rgba ? BUILTIN_SPV(RT_SCENE_DEBUG_RGBA_COMP_SPV).size : BUILTIN_SPV(RT_SCENE_DEBUG_COMP_SPV).size;
    mi.pCode = rgba ? BUILTIN_SPV(RT_SCENE_DEBUG_RGBA_COMP_SPV).code : BUILTIN_SPV(RT_SCENE_DEBUG_COMP_SPV).code;
    // (with the cuts and a hit's triangle: a module that declares their capabilities, which a device without them must not see)
    if (omm_ok && fetch_ok) {
        mi.codeSize = rgba ? BUILTIN_SPV(RT_SCENE_DEBUG_FULL_RGBA_COMP_SPV).size : BUILTIN_SPV(RT_SCENE_DEBUG_FULL_COMP_SPV).size;
        mi.pCode = rgba ? BUILTIN_SPV(RT_SCENE_DEBUG_FULL_RGBA_COMP_SPV).code : BUILTIN_SPV(RT_SCENE_DEBUG_FULL_COMP_SPV).code;
    }
    if (scene_alpha()) {   // (no micromaps and RX_VK_RT_ALPHA: the cut-outs' bits are tested in the rays)
        size_t words = 0;
        mi.pCode = hit::debug_shader(fetch_ok, rgba, &words), mi.codeSize = words * 4;
    }
    VkShaderModule m{};
    if (vkCreateShaderModule(dev.device, &mi, nullptr, &m) != VK_SUCCESS) return false;
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = S.debug_layout;
    if (shared_compute_pipeline(&ci, &S.debug[f]) != VK_SUCCESS) S.debug[f] = VK_NULL_HANDLE;
    vkDestroyShaderModule(dev.device, m, nullptr);
    logf("vk: rt scene: the debug picture (RX_VK_RT_DEBUG=%s) over a %s scene %s", debug_view(), rgba ? "RGBA16F" : "B10G11R11",
         S.debug[f] ? "ready" : "not made");
    return S.debug[f] != VK_NULL_HANDLE;
}
bool make_debug_common(State& S) {
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorSetLayoutBinding b[7] = {{0, VK_DESCRIPTOR_TYPE_ACCELERATION_STRUCTURE_KHR, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {2, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {3, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {4, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},
                                               {5, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr},   // (5 and 6: rt::hit's table and bits,
                                               {6, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr}};  // with scene_alpha() only)
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = scene_alpha() ? 7 : 5, li.pBindings = b;
    TempSetLayout held;   // (gone when this returns: the pipeline layouts keep what they need of it)
    VkDescriptorSetLayout& set = held.set;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 128};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &S.debug_layout) != VK_SUCCESS) return false;
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    // (the point sampler may be the micromaps' already: one, shared)
    if (!S.point && vkCreateSampler(dev.device, &si, nullptr, &S.point) != VK_SUCCESS) S.point = VK_NULL_HANDLE;
    void* map = nullptr;
    if (create_buffer(64, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, true, S.counters, S.counters_memory, &map) && map) {
        S.counters_map = (uint32_t*)map;
        std::memset(map, 0, 64);
        flush_mapped(S.counters_memory, 64);
    }
    const bool ok = S.point && S.counters_map;
    if (!ok) {
        logf("vk: rt scene: the debug picture (RX_VK_RT_DEBUG=%s) not made", debug_view());
        unmake(S.debug_layout), unmake(S.counters, S.counters_memory), S.counters_map = nullptr;
    }
    return ok;
}

/// A view of one level and layer of a texture's image (the depth alone of a depth texture), made once an image
VkImageView view_of(State& S, const Texture* t, uint32_t level, uint32_t layer) {
    const uint64_t gen = texture_destroy_generation();
    if (gen != S.views_gen) {   // (a texture was destroyed: its image's views may be stale)
        auto old = std::move(S.views);
        S.views.clear();
        later(S, [old] {
            for (const auto& kv : old) vkDestroyImageView(dev.device, kv.second, nullptr);
        });
        S.views_gen = gen;
    }
    const uint64_t key = mix(mix((uint64_t)(uintptr_t)t->image, level), layer);
    if (auto it = S.views.find(key); it != S.views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {(VkImageAspectFlags)(is_depth_format(t->format) ? VK_IMAGE_ASPECT_DEPTH_BIT : VK_IMAGE_ASPECT_COLOR_BIT), level, 1,
                           layer, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) return VK_NULL_HANDLE;
    S.views[key] = v;
    return v;
}

void debug_counters_log(State& S) {
    if (!S.counters_map) return;
    invalidate_mapped(S.counters_memory, 64);
    uint32_t now[8], d[8];
    std::memcpy(now, S.counters_map, sizeof now);
    for (int i = 0; i < 8; i++) d[i] = now[i] - S.counters_last[i];   // (sums since the start, modulo 2^32: 120 frames of 4K stay under it)
    std::memcpy(S.counters_last, now, sizeof now);
    if (now[7] && now[7] - 1 < S.placed_now.size()) {   // (tlasu / tlass: what covers the point at the picture's (0.5, 0.85))
        const State::Placed& c = S.placed_now[now[7] - 1];
        logf("vk: rt scene: the hit or cover at the debug point is instance %u of %zu: program %016llx, %d indices, mask %#x, kind %c, "
             "matrix [%.3f %.3f %.3f %.2f | %.3f %.3f %.3f %.2f | %.3f %.3f %.3f %.2f]",
             now[7] - 1, S.placed_now.size(), (unsigned long long)c.program, c.count, c.mask, c.kind, c.m[0], c.m[1], c.m[2], c.m[3], c.m[4],
             c.m[5], c.m[6], c.m[7], c.m[8], c.m[9], c.m[10], c.m[11]);
    }
    if (!d[0]) return;
    const double all = d[0], drawn = (double)d[1] + d[2] + d[3] + d[4];
    logf("vk: rt scene: the top level against the scene's depth, %.1f M pixels: agree %.2f%%, the ray nearer %.2f%%, farther %.2f%%, "
         "nothing hit %.2f%%, a hit in the sky %.2f%%, sky in both %.2f%%; of the pixels the game drew, %.2f%% agree",
         all / 1e6, 100.0 * d[1] / all, 100.0 * d[2] / all, 100.0 * d[3] / all, 100.0 * d[4] / all, 100.0 * d[5] / all, 100.0 * d[6] / all,
         drawn > 0 ? 100.0 * d[1] / drawn : 0.0);
}

}  // namespace

// ---- vk_main.cpp's hooks ------------------------------------------------------------------------------------------------
void scene_device_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& all) {
    // (transform feedback first, apart from ray tracing: the cascades' capture, RX_VK_RT_XFB, and the falling leaves',
    // leaf_program, want it with ray tracing, and (longshot, #1449) the temporal chain's motion capture wants it on a
    // device with no ray tracing and with RX_VK_RT=0 as well: vk_temporal.h temporal_capture_take)
    for (const auto& e : all)
        if (!strcmp(e.extensionName, VK_EXT_TRANSFORM_FEEDBACK_EXTENSION_NAME)) {
            bool listed = false;
            for (const char* w : want) listed |= !strcmp(w, VK_EXT_TRANSFORM_FEEDBACK_EXTENSION_NAME);
            if (!listed) want.push_back(VK_EXT_TRANSFORM_FEEDBACK_EXTENSION_NAME);
            xfb_asked = true;
            break;
        }
    // (asked whenever the device has them and RX_VK_RT does not say 0: the rows change while the game runs, and the extensions
    // are chosen once, with the device)
    if (deck_ultra_wanted()) {
        logf("vk: rt: disabled for Steam Deck Ultra Performance");
        return;
    }
    if (const char* e = getenv("RX_VK_RT"); e && atoi(e) == 0) return;
    const char* const names[3] = {VK_KHR_ACCELERATION_STRUCTURE_EXTENSION_NAME, VK_KHR_RAY_QUERY_EXTENSION_NAME,
                                  VK_KHR_DEFERRED_HOST_OPERATIONS_EXTENSION_NAME};
    for (const char* name : names) {
        bool has = false;
        for (const auto& e : all) has |= !strcmp(e.extensionName, name);
        if (!has) {
            logf("vk: rt: this device has no %s: no ray tracing", name);
            return;
        }
    }
    for (const char* name : names) {
        bool listed = false;
        for (const char* w : want) listed |= !strcmp(w, name);
        if (!listed) want.push_back(name);
    }
    asked = true;
    if (env_int("RX_VK_RT_OMM", 1) != 0)
        for (const auto& e : all)
            if (!strcmp(e.extensionName, VK_EXT_OPACITY_MICROMAP_EXTENSION_NAME)) {
                want.push_back(VK_EXT_OPACITY_MICROMAP_EXTENSION_NAME);
                omm_asked = true;
                break;
            }
    if (env_int("RX_VK_RT_FETCH", 1) != 0)
        for (const auto& e : all)
            if (!strcmp(e.extensionName, VK_KHR_RAY_TRACING_POSITION_FETCH_EXTENSION_NAME)) {
                want.push_back(VK_KHR_RAY_TRACING_POSITION_FETCH_EXTENSION_NAME);
                fetch_asked = true;
                break;
            }
}

void scene_device_features(void**& tail) {
    if (xfb_asked) *tail = &f_xfb, tail = (void**)&f_xfb.pNext;   // (apart from ray tracing: scene_device_extensions)
    if (!asked) return;
    *tail = &f_as, tail = &f_as.pNext;
    *tail = &f_rq, tail = &f_rq.pNext;
    if (omm_asked) *tail = &f_omm, tail = (void**)&f_omm.pNext;
    if (fetch_asked) *tail = &f_fetch, tail = (void**)&f_fetch.pNext;
}

void scene_device_features_checked() {
    f_xfb.geometryStreams = VK_FALSE;   // (apart from ray tracing; only the one stream is used)
    if (!asked) return;
    // (only the builds on the device and the queries are used)
    f_as.accelerationStructureCaptureReplay = VK_FALSE;
    f_as.accelerationStructureIndirectBuild = VK_FALSE;
    f_as.accelerationStructureHostCommands = VK_FALSE;
    f_as.descriptorBindingAccelerationStructureUpdateAfterBind = VK_FALSE;
    f_omm.micromapCaptureReplay = VK_FALSE, f_omm.micromapHostCommands = VK_FALSE;
}

void scene_device_made() {
#define RT_LOAD(var, name) var = (PFN_##name)vkGetDeviceProcAddr(dev.device, #name)
    // (transform feedback apart from ray tracing: scene_device_extensions. The captures are read by their buffer's
    // address, so it is counted as there only with bufferDeviceAddress)
    if (xfb_asked && f_xfb.transformFeedback && dev.vk12.bufferDeviceAddress)
        xfb_ok = vkCmdBindTransformFeedbackBuffersEXT && vkCmdBeginTransformFeedbackEXT && vkCmdEndTransformFeedbackEXT;
    if (!asked) return;
    RT_LOAD(as_create, vkCreateAccelerationStructureKHR);
    RT_LOAD(as_destroy, vkDestroyAccelerationStructureKHR);
    RT_LOAD(as_sizes, vkGetAccelerationStructureBuildSizesKHR);
    RT_LOAD(as_build, vkCmdBuildAccelerationStructuresKHR);
    RT_LOAD(as_address, vkGetAccelerationStructureDeviceAddressKHR);
    if (omm_asked && f_omm.micromap) {
        RT_LOAD(mm_create, vkCreateMicromapEXT);
        RT_LOAD(mm_destroy, vkDestroyMicromapEXT);
        RT_LOAD(mm_build, vkCmdBuildMicromapsEXT);
        RT_LOAD(mm_sizes, vkGetMicromapBuildSizesEXT);
        omm_ok = mm_create && mm_destroy && mm_build && mm_sizes;
    }
    {
        // (#3625: AMD's Windows driver with the proprietary shader compiler loses the device in the fetch shaders: off by
        // default there, in the device policy; RX_VK_RT_FETCH=1 forces it)
        // (read through env_int, as the extension request is: one parse, so a value is on or off the same in both)
        const int env = env_int("RX_VK_RT_FETCH", INT_MIN);
        const bool env_set = env != INT_MIN;
        fetch_ok = rt_fetch_rule::wanted(fetch_asked && f_fetch.rayTracingPositionFetch, env_set, env_set ? env : 0,
                                         dev.policy.rt_fetch_default_off);
        if (fetch_asked && f_fetch.rayTracingPositionFetch && !env_set && !fetch_ok)
            logf("vk: rt: position fetch off by default on this driver (%s). RX_VK_RT_FETCH=1 forces it", dev.facts.driver_info);
        else if (fetch_asked && f_fetch.rayTracingPositionFetch && env_set && fetch_ok && dev.policy.rt_fetch_default_off)
            logf("vk: rt: position fetch forced on by RX_VK_RT_FETCH=%d over the default for this driver (%s)", env, dev.facts.driver_info);
    }
#undef RT_LOAD
    VkPhysicalDeviceAccelerationStructurePropertiesKHR ap{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_PROPERTIES_KHR};
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    p2.pNext = &ap;
    vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    scratch_align = std::max<uint32_t>(ap.minAccelerationStructureScratchOffsetAlignment, 16);
    bool ok = f_as.accelerationStructure && f_rq.rayQuery && dev.vk12.bufferDeviceAddress && as_create && as_destroy && as_sizes && as_build &&
              as_address;
    // (the passes write R16F, RG16F and RGBA16F storage images, and read the scene's B10G11R11: formats past the core set)
    if (ok && !dev.features.shaderStorageImageExtendedFormats)
        logf("vk: rt: the device has no shaderStorageImageExtendedFormats: no ray tracing"), ok = false;
    // (the game's memory pools and their mirrors are made with the build-input usage too, whatever the rows say, and bottom
    // levels are built from them in place (vk_memory.cpp pool_usage): whether the driver takes that usage on each kind of
    // buffer the pools are made as here is asked once, with no memory behind it. One refused: no ray tracing on this device,
    // and the pools keep the usage they had without it (scene_buffer_usage is 0))
    if (ok) {
        const auto probe = [&](const char* kind, VkExternalMemoryHandleTypeFlags handles, VkBufferCreateFlags flags) {
            VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
            eb.handleTypes = handles;
            VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
            bi.pNext = handles ? &eb : nullptr;
            bi.flags = flags;
            bi.size = 1 << 20;
            bi.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                       VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                       VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT | VK_BUFFER_USAGE_UNIFORM_TEXEL_BUFFER_BIT |
                       VK_BUFFER_USAGE_STORAGE_TEXEL_BUFFER_BIT | VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR;
            VkBuffer buffer = VK_NULL_HANDLE;
            const VkResult r = vkCreateBuffer(dev.device, &bi, nullptr, &buffer);
            if (r != VK_SUCCESS) {
                logf("vk: rt: the driver refuses acceleration structure build inputs in %s (VkResult %d): no ray tracing", kind, (int)r);
                return false;
            }
            vkDestroyBuffer(dev.device, buffer, nullptr);
            return true;
        };
        ok = probe("a device buffer (the pools' mirrors)", 0, 0);
        if (ok && dev.external_memory_host) ok = probe("imported host memory", VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, 0);
        if (ok && dev.sparse_buffers) ok = probe("a sparse buffer (the mirrors')", 0, VK_BUFFER_CREATE_SPARSE_BINDING_BIT);
#ifdef __linux__
        if (ok && dev.dma_buf_import) {
            ok = probe("a dma-buf import", VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, 0);
            if (ok && dev.sparse_buffers)
                ok = probe("a sparse buffer of dma-bufs", VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, VK_BUFFER_CREATE_SPARSE_BINDING_BIT);
        }
#endif
    }
    traces.store(ok, std::memory_order_relaxed);
    logf("vk: rt: RX_VK_RT=%d%s%s: acceleration structures %d, ray queries %d (%u instances, %llu triangles a geometry at most, scratch "
         "aligned to %u): %s",
         mode(), *debug_view() ? ", RX_VK_RT_DEBUG=" : "", debug_view(), (int)f_as.accelerationStructure, (int)f_rq.rayQuery,
         (unsigned)ap.maxInstanceCount, (unsigned long long)ap.maxPrimitiveCount, scratch_align,
         ok ? "the scene is kept as acceleration structures" : "no ray tracing on this device");
    if (ok) logf("vk: rt: opacity micromaps (VK_EXT_opacity_micromap) %s", omm_ok ? "on: the cards are cut in the structure" : "not there or off");
}

bool scene_supported() { return traces.load(std::memory_order_relaxed); }
bool scene_position_fetch() { return scene_supported() && fetch_ok; }
bool scene_cuts() { return scene_supported() && omm_ok; }
bool scene_alpha() { return scene_supported() && !omm_ok && dev.null_descriptor && dev.push_descriptor && hit::wanted(); }


VkBuffer scene_materials(VkDeviceSize* bytes) {
    if (bytes) *bytes = (VkDeviceSize)kMaterials * 32;
    return st().materials;
}

SceneFormat scene_format(VkFormat format) {
    return scene_format_of((uint32_t)format, scene_rgba16f());
}

VkBufferUsageFlags scene_buffer_usage() {
    return scene_supported() ? VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR : 0;
}

// ---- the frame's draws --------------------------------------------------------------------------------------------------

void scene_note_draw(const NvnState& s, const Program& p, const DrawArgs& d, const DrawTargets& at) {
    if (!scene_supported()) return;
    // (the scene's depth pre-pass and whatever else writes its depth: the forward lighting's draws test it and leave it)
    if (!at.depth || !s.ds.dt || s.raster_discard) return;
    const bool color = at.n >= 1 && at.color[0] && scene_color(at.color_format[0]);   // (B10G11R11, or Native HDR's RGBA16F)
    const bool d32 = at.depth_format == VK_FORMAT_D32_SFLOAT;
    const bool scene = color && d32;
    // (the forward lighting's draws write the scene's colour: their textures say what the geometry's material is. They write
    // the depth again too, equal to the pre-pass's: the same geometry at the same place, in the top level once)
    // (any draw into the scene's colour is asked: the channel mask did not tell the lighting's draws from the pre-pass's, and
    // with the mask part running most of the lighting's were not asked at all; a draw whose fragment stage has no textures
    // answers at once)
    const bool lit = scene;
    if (scene && emitters::wanted()) emitters::draw(s, p, d);   // (a lantern's bulb is a light: vk_rt_emitters.cpp)
    if (!s.ds.dw && !lit) return;
    const bool cascade = !scene && at.n == 0 && at.depth_format == VK_FORMAT_D16_UNORM;   // (one of the sun's)
    // (the depth-only draws into targets of 4096 and more, counted for the log: the game's static sun shadow map is 12288 x
    // 12288. Whether its draws are among the cascades' (D16) or apart, and how often they come)
    if (at.n == 0 && (at.width >= 4096 || at.depth->width >= 4096) && s.ds.dw) {
        static std::atomic<uint64_t> big[4], frames{0}, last_frame{0}, first_frame{0};
        const int k = at.depth_format == VK_FORMAT_D16_UNORM ? 0 : at.depth_format == VK_FORMAT_D32_SFLOAT ? 1 : 2;
        const uint64_t f = texture_frame_no();
        big[k]++;
        if (last_frame.exchange(f) != f) frames++;
        if (!first_frame.load()) first_frame = f;
        static std::atomic<uint64_t> next{0};
        if (f >= next.load()) {
            next = f + 120;
            logf("vk: rt scene: depth-only draws into large targets so far: %llu D16, %llu D32F, %llu other, in %llu frames (the first %llu, "
                 "now %llu); this one: texture #%u %ux%u, the pass %ux%u, format %u, viewport %.0f %.0f %.0f %.0f, program %016llx%s, %d indices x %d",
                 (unsigned long long)big[0].load(), (unsigned long long)big[1].load(), (unsigned long long)big[2].load(),
                 (unsigned long long)frames.load(), (unsigned long long)first_frame.load(), (unsigned long long)f, at.depth->id,
                 at.depth->width, at.depth->height, at.width, at.height, (unsigned)at.depth_format, s.viewport[0][0], s.viewport[0][1],
                 s.viewport[0][2], s.viewport[0][3], (unsigned long long)p.key, d.mesh ? " (mesh)" : "", d.count, d.instances);
        }
    }
    if (!scene && !cascade) return;
    State& S = st();
    std::lock_guard lk(S.mu);
    const uint64_t frame = texture_frame_no();
    if (S.frame != frame) begin_frame(S, frame);
    if (scene) S.scene_frame = frame;
    // (the notes' own CPU time, for the status line: one frame in sixteen is timed, with the replay's cheap clock)
    struct NoteTimed {
        State& S;
        int64_t t0;
        ~NoteTimed() {
            if (t0) S.st_note_ns += prof_now() - t0;
        }
    } note_timed{S, (frame & 15) == 0 ? prof_now() : 0};
    const uint64_t area = (uint64_t)at.width * at.height;
    // (another target of the scene's size is not the scene, even drawn with its camera: the depth-only layer the game draws
    // after the light mask holds flat sheets over the paths that the scene's own depth never gets; taken, rays stopped on them)
    const bool layer = false;
    const bool static_map = cascade && at.depth->width >= 8192;
    const bool built = !static_map && S.tlas_frame == frame;   // (this frame's top level is made: what writes depth now is carried to the next)
    // (a static caster once: by its geometry, its place and, a terrain patch, what places its vertices)
    const auto keep_static = [&](const Note& x) {
        uint64_t h = GeoHash{}(x.g);
        for (int i = 0; i < 12; i++) h = mix(h, (uint64_t)key_round((double)x.m[i] * 1024.0));
        if (x.terrain) {
            uint32_t w[sizeof(TerrainPush) / 4];
            std::memcpy(w, &x.t, sizeof w);
            for (uint32_t v : w) h = mix(h, v);
            h = mix(h, x.tex);
        }
        if (S.statics.size() < 30000 && S.static_keys.insert(h).second) {
            S.statics.push_back(x), S.static_added++;
            S.statics.back().checked = true, S.statics.back().noted = memory_generation(), S.statics.back().noted_frame = frame;
        }
    };
    // (what is blended over the scene is not the solid world, though it writes depth: the water's surface (6aec94b96e0e8953),
    // drawn after the lighting, would be carried as a lid over what lies under it)
    const bool blended = scene && (s.color.blend_en & 1) != 0;
    const bool late = built && s.ds.dw && !cascade && !blended;
    const bool solid = s.ds.dw && !blended && (!built || late);
    // (a falling leaf: captured by transform feedback for the sun's rays alone, leaf_note)
    if (scene && !cascade && area == S.area && S.area && leaf_program(p.key)) return void(leaf_note(S, s, p, d, frame));
    // (a draw into another target of the scene's size is asked for its material only: with the mask part running the
    // lighting's draws did not have the pre-pass's depth texture, and none of them was asked)
    bool material_only = false;
    if (!solid) {
        if (!lit || area != S.area) return;
        material_only = true;
    } else if (static_map) {
        // (the static shadow map's draws come while the area loads, thousands in a frame or two and no scene yet: the area's
        // whole static world as the sun sees it, what the camera never shows and no cascade reaches (a mound's shade by
        // Link's house, a cliff's across Kakariko's terraces). Kept until another area's batch.
        // A batch after a pause is another area's only past a loading screen (gap_from: the last scene before frames with
        // none, after the batch before). Without one it is the same area's map drawn again in part (the Market: 1572 casters,
        // then 3, 3 and 33 at a time; Kakariko: 1830, then 289): its casters join the set (static_keys: the same caster
        // once), and its mesh draws are not captured again (their keys are counted, not their geometry: twice in the pool).
        // Past 30000 casters the set starts again as before
        // (decided again at each batch's first draw, an empty set included: a new area's batch after a set let go whole by its
        // streams' writes is no part)
        if (frame > S.static_frame + 30)
            S.static_merge = !S.statics.empty() && S.gap_from <= S.static_frame && S.statics.size() < 25000;
        if (frame > S.static_frame + 30 && S.static_merge) {
            static std::atomic<int> told{0};
            if (told++ < 24)
                logf("vk: rt scene: the static shadow map is drawn again in part (no loading screen since): its casters join the "
                     "%zu kept", S.statics.size());
            std::memset(S.static_left, 0, sizeof S.static_left), S.static_draws = S.static_mesh = 0, S.static_added = 0;
        } else if (frame > S.static_frame + 30 && (!S.statics.empty() || !S.static_mesh_keys.empty())) {
            logf("vk: rt scene: the static shadow map is drawn again: %zu casters of the area before let go", S.statics.size());
            let_statics_go(S);
        }
        S.static_frame = frame;
        S.static_draws++;
    } else if (cascade) {
        if (!S.area || built) return;   // (no scene yet this frame: a cascade of nothing we trace)
    } else if (built) {
        if (at.depth != S.depth) {
            if (!lit || area != S.area) return;
            material_only = true;
        }
    } else if (!layer) {
        // (a smaller view: a reflection, a model's portrait. And nothing under 320 x 180 is a scene at all: the game draws a
        // 128 x 128 environment probe before the scene, some frames, with cameras of its own. Taken for the frame's first
        // "scene", its mesh draws were captured and, the notes cleared when the real scene began, stayed: geometry by the
        // wrong camera, in no view, that stood between the ground and the sun (program 6ea0c171f1a7b6d8, found with tlass))
        if (area < S.area || area < kSceneMinArea || !camera_of(S, s, at)) return;
        if (area > S.area || at.depth != S.depth) {
            if (area == S.area) return;   // (another target of the scene's size: the first one with a camera is the scene)
            S.notes.clear(), S.geos.clear();
            S.mesh_draws.clear(), S.mesh_nth.clear(), S.mesh_arena_used = 0, S.omm_arena_used = 0, S.mesh_pending = false;
            S.xfb_used = 0;
            std::memset(S.reasons, 0, sizeof S.reasons);
            S.area = area, S.depth = at.depth, S.depth_level = at.depth_level, S.depth_layer = at.depth_layer, S.cam = S.cam_read;
            S.cam_block = s.ubo[0][0].addr;
        }
    }
    const auto leave = [&](Reason why) {
        // (a caster of a cascade with a vertex rule not known here: by transform feedback, when its stage is of the family)
        if (static_map) return void(S.static_left[why]++);   // (not counted with the cascades': a batch of thousands, once an area)
        if (cascade && solid && !material_only && !late && (why == R_INSTANCED || why == R_FORMAT || why == R_LAYOUT) &&
            xfb_note(S, s, p, d, frame))
            return;
        if (cascade && why != R_TAKEN && solid && !material_only) {   // (a caster the sun's rays will not meet: counted apart)
            S.st_cascade_left[why]++;
            if (S.cascade_left_keys.size() < 24 && S.cascade_left_keys.insert(p.key).second)
                logf("vk: rt scene: a draw of a sun cascade is left out, next line:"), log_candidate(s, p, d, why);
        }
        if (!solid || material_only || (cascade && why != R_TAKEN)) return;   // (counted by reason once, in the pre-pass)
        if (late) {   // (not counted: said in a logged frame)
            if (S.log_frame) logf("vk: rt scene log: late, next line:"), log_candidate(s, p, d, why);
            return;
        }
        S.reasons[why]++;
        if (S.log_frame) log_candidate(s, p, d, why);
    };
    if (d.mesh && static_map && !p.fallback) S.static_mesh++;   // (counted once: the capture's own pass is the fallback's)
    if (d.mesh) {
        // (through the compute fallback its records can be read once it is recorded: scene_after_draw)
        static const bool meshes = env_int("RX_VK_RT_MESH", 1) != 0;
        // (and by the scene's own camera: the block its pre-pass's first draw had)
        // (a cascade's mesh draws are the foliage and the trunks as the sun sees them, whatever the camera's culling leaves
        // of them: taken as kCascade)
        // (the camera block is the mesh stage's own: the vertex stage's binding is what the last draw with a vertex stage left,
        // in a cascade the cascade before's, and by it the cascades' foliage stood in the air before the camera)
        const uint64_t block = s.ubo[7][0].addr ? s.ubo[7][0].addr : s.ubo[0][0].addr;
        // (natively drawn, RX_VK_RT_NATIVE_MESH=0: not taken): its triangles through its compute fallback, run for them alone
        // after the draw (vk_draw.cpp) on the frames its bottom level is built again; kept from before on the others
        static const bool native_meshes = env_int("RX_VK_RT_NATIVE_MESH", 1) != 0;
        bool take = meshes && (p.fallback || native_meshes) && solid && !late && !material_only;
        size_t which = 0;   // (a cascade's place among the frame's cascade blocks: cascade_pk)
        if (take && static_map) {
            // (one of the static shadow map's: captured once, for the area: capture_static_mesh)
            take = block != 0 && !S.static_merge;   // (a part drawn again: its mesh draws are in the pool already)
        } else if (take && cascade) {
            while (which < S.cascade_blocks.size() && S.cascade_blocks[which] != block) which++;
            if (which == S.cascade_blocks.size()) S.cascade_blocks.push_back(block);
            take = block != 0;
            if (S.log_frame)
                logf("vk: rt scene log: cascade mesh %016llx: cascade %zu, block %#llx (vertex stage's %#llx)", (unsigned long long)p.key, which,
                     (unsigned long long)block, (unsigned long long)s.ubo[0][0].addr);
        } else if (take) {
            take = block == S.cam_block;
        }
        if (take && !p.fallback && static_map) {   // (natively drawn: its fallback run for the capture, this once)
            native_wanted = true, S.native_pk = mix(p.key, 0x57a71c57ull), S.native_pending = true;
            S.static_mesh_asked++;
            return;
        }
        if (take && !p.fallback) {
            const uint64_t pk = cascade ? cascade_pk(p.key, (uint32_t)which) : p.key;
            const auto it = S.meshes.find(mix(pk, S.mesh_nth[pk]));
            if (it != S.meshes.end() && it->second.slot &&
                mesh_same(it->second, cascade, (uint32_t)which, s.poly.front == NVN_FRONT_FACE_CCW, p.key) && mesh_kept(S, it->second, frame)) {
                const MeshEntry& e = it->second;
                MeshDraw kept{mix(pk, S.mesh_nth[pk]++), 0, e.cap, e.cards, 0, true};
                S.mesh_draws.push_back(kept);
                S.st_mesh_kept++;
                return;
            }
            native_wanted = true, S.native_pk = pk, S.native_pending = true;
            S.st_native_asked++;
            return;
        }
        if (take) {
            S.mesh_cascade = cascade, S.mesh_block = block, S.mesh_which = (uint32_t)which, S.mesh_static = static_map;
            // (a card, as the game's foliage programs have them: the mesh stage's last three lines one generic's x, y and z
            // (the texture coordinates and the layer), and an array texture in the fragment stage, its first the alpha's)
            // (or, the large leaves: its last two lines a generic's x and y, and a fragment stage that discards with no
            // texture at all, by a shape of the coordinates against the material block's threshold: rt_scene_omm.comp's SHAPE)
            S.mesh_pending = true, S.mesh_uv = 0, S.mesh_tex = 0, S.mesh_shape = false, S.mesh_threshold = 0.5f;
            S.mesh_ccw = s.poly.front == NVN_FRONT_FACE_CCW;
            bool two = false, bare = false;
            for (const Stage& st : p.stages) {
                if (st.nvn_stage == 7) {
                    uint32_t lines = 0, last[3] = {0, 0, 0};
                    for (uint32_t a = 0; a < 512; a++)
                        if (st.info.stores.mask[a]) last[0] = last[1], last[1] = last[2], last[2] = a, lines++;
                    if (lines >= 7 && last[0] >= 32 && (last[0] - 32) % 4 == 0 && last[1] == last[0] + 1 && last[2] == last[0] + 2)
                        S.mesh_uv = 1 + lines - 3;
                    else if (lines >= 6 && last[1] >= 32 && (last[1] - 32) % 4 == 0 && last[2] == last[1] + 1)
                        S.mesh_uv = 1 + lines - 2, two = true;
                } else if (st.nvn_stage == 1 && st.info.uses_demote_to_helper_invocation) {
                    const Shader::TextureDescriptor* td = nullptr;
                    for (const auto& t : st.info.texture_descriptors)
                        if (t.type == Shader::TextureType::ColorArray2D && (!td || t.cbuf_offset < td->cbuf_offset)) td = &t;
                    if (td) S.mesh_tex = stage_cbuf_word(s, st, td->cbuf_index, td->cbuf_offset);
                    bare = st.info.texture_descriptors.empty();
                    if (bare && (st.info.constant_buffer_mask & (1u << 5)) && st.info.constant_buffer_used_sizes[5] >= 0x1b4) {
                        const uint32_t w = stage_cbuf_word(s, st, 5, 0x1b0);
                        float f;
                        std::memcpy(&f, &w, 4);
                        if (f > 0.0f && f <= 1.0f) S.mesh_threshold = f;
                    }
                }
            }
            S.mesh_shape = two && bare;
            if (two && !bare) S.mesh_uv = 0;   // (two coordinates and a texture: not a layout known here)
            return;
        }
        return leave(R_MESH);
    }
    if (d.indirect) return leave(R_INDIRECT);
    if (!d.indexed) return leave(R_ARRAYS);
    // (what the game draws with an alpha test: its coverage is its alpha, or its fragment stage discards by a 2D texture it
    // samples. A discard alone is not one: the solid world's programs discard too, to fade a model in or out by a pattern)
    bool cutout = s.ms.a2c != 0;
    for (const Stage& st : p.stages) {
        if (st.nvn_stage != 1 || !st.info.uses_demote_to_helper_invocation) continue;
        for (const auto& td : st.info.texture_descriptors)
            if (td.type == Shader::TextureType::Color2D) cutout = true;
    }
    const bool ccw = s.poly.front == NVN_FRONT_FACE_CCW;
    if (d.prim == NVN_DRAW_PRIMITIVE_TRIANGLE_STRIP) {   // (the height field ground)
        Note t;
        if (S.notes.size() >= 32768 || !terrain_note(s, p, d, t)) return leave(R_PRIM);
        if (lit) material_note(S, s, p, t.g, true);
        if (!solid || late || material_only) return;   // (the ground is in the pre-pass)
        t.mask = kOpaque, t.ccw = ccw, t.cascade = cascade;   // (the ground is solid, whatever its fragment stage fades)
        holes_note(s, p, t.c);
        for (const Stage& st : p.stages)
            if (st.nvn_stage == 1) {
                t.ground = ground_map(s, st);
                if (!lit) ground_material(S, s, st);   // (its record, once the array is known: by the map alone)
            }
        if (static_map) keep_static(t);
        else S.notes.push_back(t);
        return leave(R_TAKEN);
    }
    if (d.prim != NVN_DRAW_PRIMITIVE_TRIANGLES || d.count < 3) return leave(R_PRIM);
    if (d.instances != 1) return leave(R_INSTANCED);
    if (d.itype != 1 && d.itype != 2) return leave(R_INDEX8);
    if (s.nvattr < 1) return leave(R_FORMAT);
    const nvn_va_st pos = attr(s, 0);
    if (pos.fmt != NVN_FORMAT_RGB32F && pos.fmt != NVN_FORMAT_RGBA16F) return leave(R_FORMAT);
    const bool half = pos.fmt == NVN_FORMAT_RGBA16F;
    const uint32_t stream = pos.stream & 15, stride = s.vstream[stream].stride, unit = half ? 2 : 4;
    const uint64_t vbuf = s.vbuf[stream].address, vsize = s.vbuf[stream].size;
    if (!vbuf || !stride || stride % unit || pos.offset % unit || vbuf % unit || s.vstream[stream].divisor || vsize < stride ||
        d.base_vertex < 0 || !d.ibuf || d.ibuf % ((uint64_t)1 << d.itype) || S.notes.size() >= 32768)
        return leave(R_LAYOUT);
    Note n;
    n.g.vbuf = vbuf, n.g.vsize = vsize, n.g.ibuf = d.ibuf, n.g.stride = stride, n.g.pos = pos.offset;
    n.g.count = d.count - d.count % 3, n.g.base_vertex = d.base_vertex, n.g.itype = (uint8_t)d.itype, n.g.half = half;
    n.object = s.ubo[0][1].addr;
    if (lit) material_note(S, s, p, n.g);
    if (!solid || material_only) return;
    const uint64_t gh = GeoHash{}(n.g);
    if (late) {
        if (S.geos.count(gh) || S.late.size() >= 4096) return;   // (in this frame's already: the lighting's draw of it)
    } else if (!cascade) {
        S.geos.insert(gh);
    }
    if (const int palette = skinned(s); palette >= 0) {
        // (in a cascade the same character is drawn again with a palette and an origin of that pass's own: it would be in the
        // top level twice. The ones the camera sees are enough: the game gives the characters shadow maps of their own)
        if (cascade) return;
        if (stride % 4 || pos.offset % 4 || vbuf % 4 || !skin_layout(s, palette, n.k)) return leave(R_SKINNED);
        n.skinned = true;
    }
    // (the object block: its matrix, 3 x 4, and at 0x40 the origin the vertex stage adds after it. A skinned draw's vertices
    // are placed by its bones and that origin, the matrix not read)
    const nvn_p_bind_buf& object = s.ubo[0][1];
    float block[19];
    if (!object.addr || object.size < sizeof block || !ub_read(object.addr, block, sizeof block)) return leave(R_BLOCK);
    for (float f : block)
        if (!std::isfinite(f)) return leave(R_BLOCK);
    static const float identity[12] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0};
    std::memcpy(n.m, n.skinned ? identity : block, sizeof n.m);
    if (n.skinned) {
        // (the influences the vertex stage takes of a vertex, the block's word at 0x30: 6 for Link's tunic, 7 for his skin,
        // whose layout has room for 8 and whose eighth weight and joint are not weights: skinned with it, his arms and legs
        // were flung out of the picture)
        uint32_t influences;
        std::memcpy(&influences, &block[12], 4);
        if (influences >= 1 && influences <= 8) n.k.formats |= influences << 16;
    }
    n.m[3] += block[16], n.m[7] += block[17], n.m[11] += block[18];
    n.program = p.key;
    n.mask = cutout ? kCutout : n.skinned ? kSkinned : kOpaque, n.ccw = ccw, n.cascade = cascade;
    if (cutout && (!n.skinned || skinned_bits())) cut_note(s, p, n.c);
    if (late) {
        // (a skinned one's palette as it is now: the game may write that memory again before the next frame's top level)
        if (n.skinned) {
            n.palette.resize((size_t)n.k.nbones * 48);
            if (!ub_read(n.k.bones, n.palette.data(), n.palette.size())) return;
        }
        n.late = true;
        n.checked = true, n.noted = memory_generation(), n.noted_frame = frame;
        S.late.push_back(std::move(n));
        return leave(R_TAKEN);
    }
    if (static_map) keep_static(n);
    else S.notes.push_back(std::move(n));
    leave(R_TAKEN);
}

// ---- the top level ------------------------------------------------------------------------------------------------------
/// An alpha-tested model's bits for the rays, where the device has no micromaps (vk_rt_hit.h): none for any other draw
hit::Region cut_bits(const Note& n, uint64_t frame, hit::Why* why = nullptr) {
    if (why) *why = hit::Why::kNone;   // (a draw that is not a cut-out needs none)
    if (n.mask != kCutout || !scene_alpha()) return {};
    if (why) *why = hit::Why::kNotInFamily;
    if (!n.c.format || n.c.format == kHoles || (n.skinned && !skinned_bits()) || n.terrain) return {};
    hit::Source s;
    s.geometry = GeoHash{}(n.g), s.vbuf = n.g.vbuf, s.vsize = n.g.vsize, s.ibuf = n.g.ibuf, s.count = n.g.count, s.base_vertex = n.g.base_vertex;
    s.itype = n.g.itype, s.cbuf = n.c.buf, s.csize = n.c.size, s.cstride = n.c.stride, s.coffset = n.c.offset, s.cformat = n.c.format;
    s.ctexture = n.c.tex, s.threshold = n.c.threshold;
    std::memcpy(s.m, n.c.m, sizeof s.m);
    return hit::cut(s, frame, why);
}

namespace {
/// A set of 64-bit keys for a frame: open addressing in a table kept from frame to frame, emptied by its stamp (begin).
/// The keys are mix()'s results, well spread: the top bits pick the slot.
struct FlatSet {
    struct Slot {
        uint64_t key;
        uint32_t stamp;
    };
    std::vector<Slot> slots;   // (a slot is the frame's while its stamp is `now`: one cache line a probe)
    uint32_t now = 0, shift = 54;
    size_t used = 0;
    void size_for(size_t want) {
        size_t n = 1024;
        while (n < want * 2) n <<= 1;
        slots.assign(n, Slot{0, 0}), now = 1, used = 0;
        shift = 64;
        for (size_t v = n; v > 1; v >>= 1) shift--;
    }
    void begin(size_t expect) {
        if (slots.size() < expect * 2 || slots.empty()) return size_for(expect);
        used = 0;
        if (++now == 0) {
            for (Slot& s : slots) s.stamp = 0;
            now = 1;
        }
    }
    size_t slot(uint64_t k) const { return (size_t)((k * 0x9e3779b97f4a7c15ull) >> shift); }
    bool has(uint64_t k) const {
        const size_t mask = slots.size() - 1;
        for (size_t i = slot(k);; i = (i + 1) & mask) {
            if (slots[i].stamp != now) return false;
            if (slots[i].key == k) return true;
        }
    }
    /// true when the key was not in the set (as std::unordered_set's insert(...).second)
    bool insert(uint64_t k) {
        if ((used + 1) * 2 > slots.size()) {   // (more than the frame's guess: a table twice the size, the frame's keys put again)
            std::vector<uint64_t> live;
            live.reserve(used);
            for (const Slot& s : slots)
                if (s.stamp == now) live.push_back(s.key);
            size_for(slots.size());
            for (const uint64_t v : live) insert(v);
        }
        const size_t mask = slots.size() - 1;
        for (size_t i = slot(k);; i = (i + 1) & mask) {
            if (slots[i].stamp != now) {
                slots[i].stamp = now, slots[i].key = k, used++;
                return true;
            }
            if (slots[i].key == k) return false;
        }
    }
};
/// The rotations (3x3, as nine floats) placed in a cell this frame, by the cell's key: several a key, in a chain.
struct FlatLoose {
    struct Entry {
        std::array<float, 9> r;
        uint32_t next;   // (the entry before it of the same slot's key + 1; 0: none)
        uint64_t key;
    };
    std::vector<uint32_t> head;    // (a slot's last entry + 1, while its stamp is the frame's)
    std::vector<uint32_t> stamp;
    std::vector<Entry> entries;
    uint32_t now = 0, shift = 54;
    void begin(size_t expect) {
        size_t n = 1024;
        while (n < expect * 4) n <<= 1;
        if (head.size() < n) {
            head.assign(n, 0), stamp.assign(n, 0), now = 0;
            shift = 64;
            for (size_t v = n; v > 1; v >>= 1) shift--;
        }
        entries.clear();
        if (++now == 0) std::fill(stamp.begin(), stamp.end(), 0u), now = 1;
    }
    size_t slot(uint64_t k) const { return (size_t)((k * 0x9e3779b97f4a7c15ull) >> shift); }
    /// whether a rotation less than `within` apart (the largest of the nine differences) was added under this key
    bool close_to(uint64_t k, const std::array<float, 9>& r, float within) const {
        const size_t s = slot(k);   // (keys that share a slot share its chain: told apart by the entry's key)
        if (stamp[s] != now) return false;
        for (uint32_t e = head[s]; e; e = entries[e - 1].next) {
            const Entry& en = entries[e - 1];
            if (en.key != k) continue;
            float d = 0;
            for (int i = 0; i < 9; i++) d = std::max(d, std::fabs(en.r[i] - r[i]));
            if (d < within) return true;
        }
        return false;
    }
    void add(uint64_t k, const std::array<float, 9>& r) {
        const size_t s = slot(k);
        const uint32_t before = stamp[s] == now ? head[s] : 0;
        entries.push_back({r, before, k});
        head[s] = (uint32_t)entries.size(), stamp[s] = now;
    }
};
}   // namespace

VkAccelerationStructureKHR scene_tlas(VkCommandBuffer cmd) {
    if (!scene_supported()) return VK_NULL_HANDLE;
    State& S = st();
    std::lock_guard lk(S.mu);
    const uint64_t frame = texture_frame_no();
    if (S.tlas_frame == frame) return S.tlas_ok ? S.tlas : VK_NULL_HANDLE;
    if (S.frame != frame || S.notes.empty()) return VK_NULL_HANDLE;   // (nothing noted yet: a later call of the frame may have it)
    S.tlas_frame = frame, S.tlas_ok = false;
    if (scene_alpha()) hit::begin(frame);
    const auto t0 = std::chrono::steady_clock::now();
    struct Timed {
        State& S;
        std::chrono::steady_clock::time_point t0;
        ~Timed() {
            const int64_t ns = (std::chrono::steady_clock::now() - t0).count();
            S.st_ns += ns;
            gpu_time::cpu_add("scene_tlas (whole)", ns);
        }
    } timed{S, t0};
    end_pass(cmd);
    GprofSpan gp(cmd, "rt scene: bottom levels built, the top level");

    static const uint64_t scratch_want = (uint64_t)std::clamp(env_int("RX_VK_RT_SCRATCH_MB", dev.mesh_shader ? 64 : 192), 8, 1024) << 20;
    constexpr uint64_t tris_a_frame = 400000;   // (most triangles built into bottom levels in one frame: a new area fills over a few frames)
    if (!S.scratch) {
        if (!create_device_buffer(scratch_want, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, S.scratch,
                                  S.scratch_memory, true))
            return S.scratch = VK_NULL_HANDLE, VK_NULL_HANDLE;
        S.scratch_address = address_of(S.scratch), S.scratch_bytes = scratch_want;
    }

    // (the bottom levels: found, or made and built within the frame's budget; an instance for each draw whose one is built)
    struct Build {
        Blas* b;
        bool cards = false;   // (an opacity micromap over it)
        VkMicromapUsageEXT usage;
        VkAccelerationStructureTrianglesOpacityMicromapEXT omm;
        VkAccelerationStructureGeometryKHR geo;
        VkAccelerationStructureBuildGeometryInfoKHR info;
        VkAccelerationStructureBuildRangeInfoKHR range;
    };
    std::vector<Build> builds;
    // (kept from frame to frame, under S.mu as the rest: a fresh 280 KB array every frame was new pages every frame, a tenth of
    // this function in the sampler's profile)
    static std::vector<VkAccelerationStructureInstanceKHR> instances;
    instances.clear();
    S.placed_now.clear();
    instances.reserve(S.notes.size());
    // (the frame's sets as flat tables kept from frame to frame, emptied by a stamp: as std::unordered_set and multimap,
    // made again every frame, their 54 lookups an instance (27 cells, two tables) and a node allocated for each were most of
    // the top level's 4.4 ms of CPU at the Kokiri spawn, 4400 instances. The same keys, the same answers)
    static FlatSet placed, placed_near;   // (placed: a geometry at a place once: the pre-pass and a later pass may both draw it)
    static FlatLoose placed_loose;
    static FlatSet clean_notes;   // (the kept notes' geometry and generation found not written since, this frame)
    static FlatSet placed_coarse;   // (a geometry's instances by blocks of four cells: asked before the 27 cells, near_first)
    {
        const size_t expect = S.notes.size() + S.carried.size() + S.statics.size() + S.remembered.size() + S.skin_notes.size() + 64;
        placed.begin(expect), placed_near.begin(expect), placed_loose.begin(expect), clean_notes.begin(expect), placed_coarse.begin(expect);
    }
    // (and once within 2 cm: the exact hash above splits a cascade's copy from the camera's when their rounding falls on two
    // sides of a step. The rotation and scale to 1/256, the place in 2 cm cells, the 27 cells around looked at)
    // (kept: an instance not drawn this frame (of the static shadow map, remembered). It is also left out where the same
    // geometry stands within 2 cm with a rotation less than 0.05 apart: a card the wind turns (0.002 to 0.024 at the Kokiri
    // spawn, 30 a frame) was placed twice, as captured while the area loaded and as drawn now. Crossed cards of one geometry
    // stay apart. The frame's own draws come first)
    // (the near table's key of a geometry at a matrix, before its cell: the rotation and scale to 1/256)
    const auto near_key = [](uint64_t gh, const float* m) {
        uint64_t h = gh ^ 0x6e3aull;
        for (int i : {0, 1, 2, 4, 5, 6, 8, 9, 10}) h = mix(h, (uint64_t)key_round((double)m[i] * 256.0));
        return h;
    };
    const auto near_first = [&](const Geo& g, const float* m, bool kept = false, const Note* held = nullptr) {
        const uint64_t gh = held ? held->k_geo : GeoHash{}(g);
        const uint64_t h = held ? held->k_near : near_key(gh, m);
        int64_t c[3];
        for (int i = 0; i < 3; i++) c[i] = held ? held->k_cell[i] : (int64_t)std::floor((double)m[i * 4 + 3] / 0.02);
        // (a cell's key is mix(mix(mix(k, x), y), z): the x and y steps shared by the cells of a row)
        const uint64_t loose = gh ^ 0x51c7ull;
        std::array<float, 9> r;
        for (int i = 0; i < 9; i++) r[i] = m[i + i / 3];
        // (first the blocks of four cells the 27 lie in, one or two an axis, 3.4 lookups on average: every instance placed is in
        // the coarse set by its geometry and its block, so where none of these blocks holds one of this geometry, no cell of the
        // 27 does, in either table, and the answer is the same without asking them. Most instances stand alone)
        const uint64_t coarse = gh ^ 0x3b9dull;
        const auto block = [](int64_t v) { return v >> 2; };   // (floor(v / 4), below 0 too)
        bool any = false;
        for (int64_t bx = block(c[0] - 1); bx <= block(c[0] + 1) && !any; bx++) {
            const uint64_t kx = mix(coarse, (uint64_t)bx);
            for (int64_t by = block(c[1] - 1); by <= block(c[1] + 1) && !any; by++) {
                const uint64_t ky = mix(kx, (uint64_t)by);
                for (int64_t bz = block(c[2] - 1); bz <= block(c[2] + 1) && !any; bz++) any = placed_coarse.has(mix(ky, (uint64_t)bz));
            }
        }
        const auto key = [&](uint64_t k) { return mix(mix(mix(k, (uint64_t)c[0]), (uint64_t)c[1]), (uint64_t)c[2]); };
        const auto put = [&] {
            placed_coarse.insert(mix(mix(mix(coarse, (uint64_t)block(c[0])), (uint64_t)block(c[1])), (uint64_t)block(c[2])));
            // (the near table is asked only for the frame's own draws, and they all come before the first kept instance (the
            // loop's order: own, carried, the static map's, then the remembered): a kept one need not be put in it)
            if (!kept) placed_near.insert(key(h));
            placed_loose.add(key(loose), r);
        };
        if (!any) return put(), true;
        for (int dx = -1; dx <= 1; dx++) {
            const uint64_t hx = kept ? 0 : mix(h, (uint64_t)(c[0] + dx)), lx = kept ? mix(loose, (uint64_t)(c[0] + dx)) : 0;
            for (int dy = -1; dy <= 1; dy++) {
                const uint64_t hy = kept ? 0 : mix(hx, (uint64_t)(c[1] + dy)), ly = kept ? mix(lx, (uint64_t)(c[1] + dy)) : 0;
                for (int dz = -1; dz <= 1; dz++) {
                    // (a kept one asks the loose table alone: both are filled together, cell by cell, and a rotation
                    // that is the same once rounded to 1/256 is less than 0.05 apart, so what the near table holds for it
                    // the loose one answers too)
                    if (kept ? placed_loose.close_to(mix(ly, (uint64_t)(c[2] + dz)), r, 0.05f) : placed_near.has(mix(hy, (uint64_t)(c[2] + dz))))
                        return false;
                }
            }
        }
        return put(), true;
    };
    static const bool remember = env_int("RX_VK_RT_REMEMBER", 1) != 0;
    const uint32_t gen = memory_generation();
    uint64_t scratch_used = 0, tris = 0, waiting = 0, arena_used = 0, skin_tris = 0, terrain_tris = 0, omm_scratch_used = 0;
    std::vector<VkMicromapBuildInfoEXT> micromaps;
    std::vector<VkMicromapUsageEXT> micromap_usage;
    std::vector<SkinPush> skin_jobs;
    std::vector<TerrainJob> terrain_jobs;
    std::unordered_map<uint64_t, uint32_t> nth;   // (the same model drawn twice with other bones: the n-th draw of it keeps its own bottom level)
    std::vector<CutJob> cut_jobs;
    // (kept_gen: not 0 for an instance not drawn this frame (remembered, of the static shadow map, carried, a skinned object
    // out of view); the logged frame names it)
    const auto place = [&](const Note& n, const float* m, uint64_t reference, bool cut = false, bool shown = false, uint32_t kept_gen = 0,
                           const hit::Region& alpha = {}, hit::Why why = hit::Why::kNone) {
        VkAccelerationStructureInstanceKHR in{};
        const uint64_t ngh = GeoHash{}(n.g);   // (once: the materials, the big list, the hit records and the logged frame ask it)
        std::memcpy(in.transform.matrix, m, 48);
        const auto material = S.geo_material.find(ngh);
        if (material != S.geo_material.end()) material->second.used = frame;
        const auto tinted = n.object ? S.object_material.find(mix(GeoHash{}(n.g), n.object)) : S.object_material.end();
        in.instanceCustomIndex = tinted != S.object_material.end() ? tinted->second : material != S.geo_material.end() ? material->second.slot : 0;
        if (n.terrain) {   // (a terrain patch: its map's material)
            const auto g = S.ground_slot.find(n.ground);
            in.instanceCustomIndex = n.ground && g != S.ground_slot.end() ? g->second : 0;
        }
        // (what the game draws over the lit scene with depth, carried from the frame before, is its own kind unless it is a
        // character: sheets over the paths and the like, which a sun or AO ray must not stop on)
        in.mask = n.late && n.mask == kOpaque ? (uint8_t)kLate : n.cascade && n.mask != kCutout ? (uint8_t)kBlocker : n.mask;
        // (a cascade's draw of what the scene's pre-pass has drawn before is a thing of the world out of view now: a caster a
        // reflection may show. What only the cascades ever draw is the game's shadow blocker, to no eye)
        if (in.mask == kBlocker && shown) in.mask = kCaster;

        // (an instance with baked bits is not opaque: the rays that test them are offered its triangles, vk_rt_hit.h. One the
        // instances' table cannot hold has none this frame, and stays opaque)
        const bool bits = hit::place(static_cast<uint32_t>(instances.size()), alpha);
        in.flags = VK_GEOMETRY_INSTANCE_TRIANGLE_FACING_CULL_DISABLE_BIT_KHR |
                   (bits ? VK_GEOMETRY_INSTANCE_FORCE_NO_OPAQUE_BIT_KHR : VK_GEOMETRY_INSTANCE_FORCE_OPAQUE_BIT_KHR) |
                   (n.ccw ? 0 : VK_GEOMETRY_INSTANCE_TRIANGLE_FRONT_COUNTERCLOCKWISE_BIT_KHR);
        in.accelerationStructureReference = reference;
        instances.push_back(in);
        hit::tally(in.mask, alpha, why);
        if (S.log_frame)   // (a logged frame: every instance, to see what stays out of view)
            logf("vk: rt scene placed: prog %016llx %u idx mask %#x %s%s%s%s%s kept %u at %.2f %.2f %.2f geo %016llx vb %llx ib %llx bv %d rot %.4f %.4f %.4f %.4f %.4f %.4f %.4f %.4f %.4f",
                 (unsigned long long)n.program, n.g.count, in.mask, n.skinned ? "skinned " : "", n.terrain ? "terrain " : "",
                 n.cascade ? "cascade " : "", n.late ? "late " : "", shown ? "shown" : "", kept_gen, m[3], m[7], m[11],
                 (unsigned long long)ngh, (unsigned long long)n.g.vbuf, (unsigned long long)n.g.ibuf, n.g.base_vertex,
                 m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]);
        if (debug_mode()) {
            State::Placed pl{n.program, n.g.count, in.mask, n.skinned ? 's' : n.terrain ? 't' : n.cascade ? 'c' : n.late ? 'l' : 'm', {}};
            std::memcpy(pl.m, m, 48);
            S.placed_now.push_back(pl);
        }
        S.st_masks[n.mask == kCutout ? 1 : n.mask == kSkinned ? 2 : 0]++;
        if (cut) S.st_cut++;
        if (n.cascade) S.st_offview++;
    };
    constexpr uint64_t kPalettes = 4 << 20;
    uint64_t palettes_used = 0;
    std::unordered_map<uint64_t, std::pair<uint64_t, uint64_t>> palette_at;   // (by the palette's address: where it is in ours, its bytes)
    std::vector<uint8_t> palette_now;
    const size_t own = S.notes.size();
    const size_t carried = S.carried.size();
    if (S.gone_last) {
        static std::atomic<int> told{0};
        if (told++ < 20)
            logf("vk: rt scene: %u kept notes let go in a frame, their streams written since noted (%llu since the start; %zu statics left)",
                 S.gone_last, (unsigned long long)S.st_stale, S.statics.size() - S.statics_gone.size());
        S.gone_last = 0;
    }
    if (statics_orphaned(S.frame, S.gap_at, S.gap_from, S.static_frame, S.gap_stale, S.statics.size() - S.statics_gone.size())) {
        logf("vk: rt scene: no static shadow map batch %llu frames after a loading screen that wrote %llu of the area before's "
             "casters: its %zu others let go", (unsigned long long)kStaticWait, (unsigned long long)S.gap_stale,
             S.statics.size() - S.statics_gone.size());
        let_statics_go(S);
        S.gap_stale = 0;
    }
    if (!S.statics_gone.empty()) {   // (found last frame; statics are only added after, so their places stand)
        std::sort(S.statics_gone.begin(), S.statics_gone.end());
        S.statics_gone.erase(std::unique(S.statics_gone.begin(), S.statics_gone.end()), S.statics_gone.end());
        for (size_t i = S.statics_gone.size(); i-- > 0;)
            if (S.statics_gone[i] < S.statics.size()) S.statics.erase(S.statics.begin() + (ptrdiff_t)S.statics_gone[i]);
        S.statics_gone.clear();
    }
    for (size_t at = 0; at < own + carried + S.statics.size(); at++) {
        const Note& n = at < own ? S.notes[at] : at < own + carried ? S.carried[at - own] : S.statics[at - own - carried];
        const Geo& g = n.g;
        const uint64_t ngeo = GeoHash{}(g);
        if (n.k_geo != ngeo) n.k_geo = ngeo, n.keyed = false, n.k_blas = nullptr;   // (what the note holds is of this geometry)
        const uint64_t unit = (uint64_t)1 << g.itype, ibytes = (uint64_t)g.count * unit;
        // (a note not drawn this frame whose vertex or index stream was written since it was noted may hold other geometry
        // there now (after a teleport, the next area's). Built from it, the index stream's words would be read as indices past
        // the vertices: a GPU fault (the device was lost with Kokiri's static shadow map's 3560 casters in the Market's first frame).
        // Noted before a loading screen: let go. Noted since (the area's own, its streams written as it streams in): its
        // indices read here first, and let go when one reaches past its vertices or they do not read. A static one is erased)
        const uint64_t clean_key = at >= own && n.checked ? mix(mix(ngeo, n.noted), 0x77c1ull) : 0;
        if (at >= own && n.checked && !clean_notes.has(clean_key) &&
            !(memory_written_since(guest_of(g.vbuf), g.vsize, n.noted) || memory_written_since(guest_of(g.ibuf), ibytes, n.noted)))
            clean_notes.insert(clean_key);
        if (at >= own && n.checked && !clean_notes.has(clean_key)) {
            const bool before_gap = n.noted_frame <= S.gap_from;
            bool bad = before_gap || n.terrain || n.skinned || !g.stride || g.count <= 0;
            uint64_t top = 0, verts = g.stride ? g.vsize / g.stride : 0;
            bool read = false;
            if (!bad) {
                std::vector<uint8_t> words((size_t)g.count << g.itype);
                read = ub_read(g.ibuf, words.data(), words.size());
                for (int32_t i = 0; read && i < g.count; i++) {
                    uint32_t v = 0;
                    std::memcpy(&v, words.data() + ((size_t)i << g.itype), (size_t)1 << g.itype);
                    top = std::max<uint64_t>(top, (uint64_t)v + (uint64_t)(int64_t)g.base_vertex);
                }
                bad = !read || top >= verts;
            }
            if (bad) {
                if (at >= own + carried) S.statics_gone.push_back(at - own - carried), S.gap_stale += before_gap;
                S.st_stale++, S.gone_last++;
                static std::atomic<int> told{0};
                if (told++ < 8)
                    logf("vk: rt scene: a %s note's streams were written since it was noted: let go (program %016llx, %d indices; %s)",
                         at >= own + carried ? "static shadow map" : "carried", (unsigned long long)n.program, g.count,
                         before_gap ? "noted before a loading screen"
                         : !read    ? "they do not read"
                                    : "the largest index there now past its vertices");
                if (!before_gap && read && told <= 8)
                    logf("vk: rt scene:   (the largest index %llu, the vertices %llu)", (unsigned long long)top, (unsigned long long)verts);
                continue;
            }
            // (its indices stand within its vertices: it may be built again from them; not read again until written again)
            if (at >= own + carried) S.statics[at - own - carried].noted = memory_generation();
        }
        if (at >= own && at < own + carried) {
            if (S.geos.count(GeoHash{}(g))) continue;   // (drawn in time this frame)
            S.st_carried++;
        }
        if (n.skinned) {
            // (a skinned draw: a bottom level of its own, built again this frame from its vertices as its bones have them now)
            const uint64_t gh = GeoHash{}(g);
            uint64_t h = mix(gh, n.k.bones);
            for (int i : {3, 7, 11}) {
                uint32_t w;
                std::memcpy(&w, &n.m[i], 4);
                h = mix(h, w);
            }
            if (!placed.insert(h) || !make_skin(S)) continue;   // (the same character drawn again by a later pass)
            // (which object of this geometry it is: the one not drawn yet this frame whose bones were nearest, within 4 m. By
            // the order of the draws instead, an object the game culls gives its bottom level to the next one)
            float anchor[3]{};
            bool anchored = false;
            if (n.k.nbones && n.k.nbones <= 1024) {
                const uint64_t pbytes = (uint64_t)n.k.nbones * 48;
                const float* bone = nullptr;
                if (n.palette.size() >= pbytes) {
                    bone = (const float*)n.palette.data();
                } else {
                    palette_now.resize(pbytes);
                    if (ub_read(n.k.bones, palette_now.data(), pbytes)) bone = (const float*)palette_now.data();
                }
                if (bone) {
                    double sum[3]{};
                    for (uint32_t j = 0; j < n.k.nbones; j++)
                        for (int i = 0; i < 3; i++) sum[i] += bone[j * 12 + i * 4 + 3];
                    for (int i = 0; i < 3; i++) anchor[i] = (float)(sum[i] / n.k.nbones) + n.m[i * 4 + 3];
                    anchored = std::isfinite(anchor[0]) && std::isfinite(anchor[1]) && std::isfinite(anchor[2]);
                }
            }
            uint64_t skey = 0;
            if (anchored) {
                auto& keys = S.skin_keys[gh];
                float best = 4.0f * 4.0f;
                bool again = false;   // (the same object drawn again this frame by another pass, its palette elsewhere: one is enough)
                for (size_t i = 0; i < keys.size();) {
                    const auto f = S.skins.find(keys[i]);
                    if (f == S.skins.end()) {   // (let go of: no more its)
                        keys[i] = keys.back(), keys.pop_back();
                        continue;
                    }
                    float d = 0;
                    for (int j = 0; j < 3; j++) d += (f->second.anchor[j] - anchor[j]) * (f->second.anchor[j] - anchor[j]);
                    if (f->second.drawn == frame) again |= d < 0.25f * 0.25f;
                    else if (d < best) best = d, skey = keys[i];
                    i++;
                }
                if (again) continue;
                if (!skey) keys.push_back(skey = mix(gh ^ 0x5ce1ull, ++S.skin_serial));
            } else {
                skey = mix(gh, nth[gh]++);
            }
            Blas& b = S.skins[skey];
            b.used = frame;
            if (anchored) {
                std::memcpy(b.anchor, anchor, sizeof anchor);
                if (b.drawn != frame) b.seen++;
                b.drawn = frame;
                Note& kept = S.skin_notes[skey];
                kept = n;
                kept.palette.clear();
                if (S.log_frame)
                    logf("vk: rt scene skin object: drawn prog %016llx %u idx key %016llx seen %u at %.2f %.2f %.2f", (unsigned long long)n.program,
                         g.count, (unsigned long long)skey, b.seen, anchor[0], anchor[1], anchor[2]);
            }
            if (frame < b.retry) continue;
            // (its indices written since they were read, another model on the same buffers: read again, and a bottom level made
            // for another count of vertices made again, so no build reads past maxVertex or the arena's range for them)
            if (b.vertices && memory_written_since(guest_of(g.ibuf), (uint64_t)g.count << g.itype, b.vertices_gen)) {
                const uint64_t gen = memory_generation();
                const uint32_t now_vertices = vertices_of(g);
                if (now_vertices != b.vertices) drop_blas(S, b), b.vertices = 0;
                else b.vertices_gen = gen;
            }
            if (!b.vertices) b.vertices_gen = memory_generation();
            if (!b.vertices && !(b.vertices = vertices_of(g))) {
                b.retry = frame + 300;
                if (S.log_frame)
                    logf("vk: rt scene log: a skinned draw of program %016llx left out: its %d indices at %#llx reach past its vertices "
                         "(%#llx + %#llx, stride %u, base %d) or do not read",
                         (unsigned long long)n.program, g.count, (unsigned long long)g.ibuf, (unsigned long long)g.vbuf,
                         (unsigned long long)g.vsize, g.stride, g.base_vertex);
                continue;
            }
            if (S.log_frame)
                logf("vk: rt scene log: skinned %016llx: %d indices, %u vertices from %d, %u bones, sets %u formats %#x, origin %.2f %.2f %.2f, "
                     "mask %u",
                     (unsigned long long)n.program, g.count, b.vertices, g.base_vertex, n.k.nbones, n.k.sets, n.k.formats, n.m[3], n.m[7],
                     n.m[11], n.mask);
            const uint32_t prims = (uint32_t)g.count / 3;
            Build k{};
            k.b = nullptr;
            k.geo.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR;
            k.geo.geometryType = VK_GEOMETRY_TYPE_TRIANGLES_KHR;
            k.geo.flags = VK_GEOMETRY_OPAQUE_BIT_KHR;
            auto& t = k.geo.geometry.triangles;
            t.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_TRIANGLES_DATA_KHR;
            t.vertexFormat = VK_FORMAT_R32G32B32_SFLOAT, t.vertexStride = 12, t.maxVertex = b.vertices - 1;
            t.indexType = g.itype == 1 ? VK_INDEX_TYPE_UINT16 : VK_INDEX_TYPE_UINT32;
            k.info.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
            k.info.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
            // (refits between full builds, rt_refit.h: the flag on every build of it, as an update's source must have it)
            static const bool refit_on = env_int("RX_VK_RT_REFIT", 1) != 0;
            k.info.flags = VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_BUILD_BIT_KHR | data_access() |
                           (refit_on ? (VkBuildAccelerationStructureFlagsKHR)VK_BUILD_ACCELERATION_STRUCTURE_ALLOW_UPDATE_BIT_KHR : 0);
            k.info.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
            k.info.geometryCount = 1, k.info.pGeometries = &k.geo;
            if (!b.as) {
                VkAccelerationStructureBuildSizesInfoKHR sz{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR};
                as_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &k.info, &prims, &sz);
                b.scratch = (sz.buildScratchSize + scratch_align - 1) / scratch_align * scratch_align;
                b.update_scratch = (sz.updateScratchSize + scratch_align - 1) / scratch_align * scratch_align;
                if (b.scratch > S.scratch_bytes ||
                    !make_as(VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR, sz.accelerationStructureSize, b.as, b.buffer, b.memory, &b.address)) {
                    b.retry = frame + 600;
                    continue;
                }
                b.bytes = sz.accelerationStructureSize;
                S.blas_bytes += b.bytes;
            }
            const uint64_t bytes = ((uint64_t)b.vertices * 12 + 15) & ~15ull;
            bool fresh = false;
            if (arena_used + bytes <= S.arena_bytes && scratch_used + b.scratch <= S.scratch_bytes) {
                const uint64_t va = guest_address(g.vbuf, g.vsize), ia = guest_address(g.ibuf, ibytes);
                // (the palette as the draw reads it: guest memory with the stream's uniform updates over it (ub_read), written
                // into a buffer of ours, once a palette a frame. Read where the game has it, by its address, a palette the
                // stream updates after the submit would not be there yet. A carried draw's is the copy taken when it was drawn)
                uint64_t ba = 0;
                const uint64_t pbytes = (uint64_t)n.k.nbones * 48;
                if (const auto had = n.palette.empty() ? palette_at.find(n.k.bones) : palette_at.end();
                    had != palette_at.end() && had->second.second >= pbytes) {
                    ba = S.palettes_address + had->second.first;
                } else if (palettes_used + pbytes <= kPalettes) {
                    if (!S.palettes && create_device_buffer(kPalettes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT |
                                                                           VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                                            S.palettes, S.palettes_memory))
                        S.palettes_address = address_of(S.palettes);
                    const uint8_t* data = n.palette.data();
                    if (n.palette.empty()) {
                        palette_now.resize(pbytes);
                        data = ub_read(n.k.bones, palette_now.data(), pbytes) ? palette_now.data() : nullptr;
                    }
                    if (S.palettes_address && data) {
                        vkCmdUpdateBuffer(cmd, S.palettes, palettes_used, pbytes, data);
                        ba = S.palettes_address + palettes_used;
                        if (n.palette.empty()) palette_at[n.k.bones] = {palettes_used, pbytes};
                        palettes_used += (pbytes + 15) & ~15ull;
                    }
                }
                if (va && ia && ba && !(va % 4) && !(ba % 4) && !(ia % unit)) {
                    SkinPush sp{};
                    sp.origin[0] = n.m[3], sp.origin[1] = n.m[7], sp.origin[2] = n.m[11];
                    sp.vertices = va + (uint64_t)g.base_vertex * g.stride, sp.bones = ba, sp.result = S.arena_address + arena_used;
                    sp.nbones = n.k.nbones, sp.stride = g.stride / 4, sp.count = b.vertices, sp.pos = g.pos, sp.sets = n.k.sets;
                    for (int i = 0; i < 2; i++) sp.joints[i] = n.k.joints[i], sp.weights[i] = n.k.weights[i];
                    sp.formats = n.k.formats;
                    skin_jobs.push_back(sp);
                    t.vertexData.deviceAddress = S.arena_address + arena_used;
                    t.indexData.deviceAddress = ia;
                    k.info.dstAccelerationStructure = b.as;
                    k.info.scratchData.deviceAddress = S.scratch_address + scratch_used;
                    k.range.primitiveCount = prims;
                    // (the same triangles as its last full build, only the pose moved: an update of it in place, its tree
                    // kept and its boxes moved; built in full again every rt::refit::kFullEvery frames, rt_refit.h)
                    const rt::refit::Shape shape{prims, b.vertices - 1, ia, (uint32_t)t.indexType};
                    const rt::refit::Held held{b.as && b.built, b.updatable, b.full_shape, b.full_at};
                    const bool update = rt::refit::may_update(held, shape, memory_written_since(guest_of(g.ibuf), ibytes, b.full_gen),
                                                              false, frame, refit_on && b.update_scratch);
                    if (update) {
                        k.info.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR, k.info.srcAccelerationStructure = b.as;
                        S.st_refits++;
                    } else {
                        b.updatable = refit_on, b.full_shape = shape, b.full_at = frame, b.full_gen = memory_generation();
                    }
                    arena_used += bytes, scratch_used += update ? b.update_scratch : b.scratch, skin_tris += prims;
                    builds.push_back(k);
                    b.built = frame;
                    fresh = true;
                } else {
                    b.retry = frame + 120;   // (its memory is in no pool now)
                }
            } else {
                waiting++;
            }
            if (S.log_frame)
                logf("vk: rt scene log:   -> %s, its bottom level %#llx (%llu KB, scratch %llu KB), arena at %llu KB, instance %zu%s",
                     fresh ? "skinned and built" : b.built ? "kept as last built" : "not built", (unsigned long long)b.address,
                     (unsigned long long)(b.bytes >> 10), (unsigned long long)(b.scratch >> 10), (unsigned long long)(arena_used >> 10),
                     instances.size(), at >= own + carried ? " (static map)" : at >= own ? " (carried)" : "");
            if (!fresh && !b.built) continue;   // (one not skinned this frame keeps the pose it was last built with)
            static const float identity[12] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0};
            // (a skinned cut-out's triangles and their coordinates do not change with the pose: the bits made for the draw serve every pose)
            hit::Why why;
            const hit::Region bits = cut_bits(n, frame, &why);
            place(n, identity, b.address, false, false, 0, bits, why);
            continue;
        }
        if (n.terrain) {
            // (a terrain patch: a bottom level of its own, built again when what places its vertices changed: the camera's
            // distance morphs them between levels of detail)
            const uint64_t gh = GeoHash{}(g);
            uint64_t ph = mix(mix(gh, n.tex), n.c.tex);
            for (size_t i = 0; i < offsetof(TerrainPush, stride) - offsetof(TerrainPush, place); i += 8) {
                uint64_t w;
                std::memcpy(&w, (const uint8_t*)n.t.place + i, 8);
                ph = mix(ph, w);
            }
            if (!placed.insert(ph) || !make_terrain(S) || !make_skin(S)) continue;   // (the arena is the skinning's)
            Strip& sp = S.strips[g];
            sp.used = frame;
            if (!sp.buffer) {
                if (frame < sp.retry) continue;
                if (!strip_make(g, n.restart, sp)) {
                    sp.retry = frame + 600;
                    continue;
                }
            }
            Blas& b = S.skins[mix(gh ^ 0x7e44a1ull, nth[gh]++)];
            b.used = frame, b.vertices = sp.vertices;
            if (frame < b.retry) continue;
            const uint32_t prims = sp.count / 3;
            static const float identity[12] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0};
            if (b.built && b.params == ph) {   // (nothing moved it)
                place(n, identity, b.address, false, false, 0, {}, n.c.format == kHoles ? hit::Why::kHoles : hit::Why::kNone);
                continue;
            }
            Build k{};
            k.b = nullptr;
            k.geo.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR;
            k.geo.geometryType = VK_GEOMETRY_TYPE_TRIANGLES_KHR;
            k.geo.flags = VK_GEOMETRY_OPAQUE_BIT_KHR;
            auto& t = k.geo.geometry.triangles;
            t.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_TRIANGLES_DATA_KHR;
            t.vertexFormat = VK_FORMAT_R32G32B32_SFLOAT, t.vertexStride = 12, t.maxVertex = b.vertices - 1;
            t.indexType = VK_INDEX_TYPE_UINT32;
            k.info.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
            k.info.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
            k.info.flags = VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_BUILD_BIT_KHR | data_access();
            k.info.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
            k.info.geometryCount = 1, k.info.pGeometries = &k.geo;
            // (its holes: a micromap from the patch's map, built with it. holes_note says why)
            constexpr uint32_t hole_level = kCutLevel;
            const uint32_t hole_words = (1u << (2 * hole_level)) / 32;
            const uint64_t hole_bytes = omm_bytes(prims, hole_words);
            VkImageView hole_view = VK_NULL_HANDLE;
            if (n.c.format == kHoles && make_omm(S) && S.holes && S.point && hole_bytes <= S.omm_arena_bytes) {
                nvn_tex nt;
                nvn_view nv;
                bool has_view = false;
                if (texture_of((int)(n.c.tex & 0xFFFFF), &nt, &nv, &has_view))
                    if (Texture* mt = texture_get(&nt, true))
                        hole_view = texture_view(mt, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample);
            }
            if ((hole_view != VK_NULL_HANDLE) != b.cut) drop_blas(S, b), b.cut = hole_view != VK_NULL_HANDLE;
            VkMicromapBuildInfoEXT mb{VK_STRUCTURE_TYPE_MICROMAP_BUILD_INFO_EXT};
            if (b.cut) {
                k.usage = {prims, hole_level, VK_OPACITY_MICROMAP_FORMAT_2_STATE_EXT};
                mb.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT, mb.flags = VK_BUILD_MICROMAP_PREFER_FAST_BUILD_BIT_EXT;
                mb.mode = VK_BUILD_MICROMAP_MODE_BUILD_EXT, mb.usageCountsCount = 1, mb.pUsageCounts = &k.usage;
                if (!b.mm) {
                    VkMicromapBuildSizesInfoEXT ms{VK_STRUCTURE_TYPE_MICROMAP_BUILD_SIZES_INFO_EXT};
                    mm_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &mb, &ms);
                    b.mm_scratch = (ms.buildScratchSize + 255) & ~255ull;
                    VkMicromapCreateInfoEXT mc{VK_STRUCTURE_TYPE_MICROMAP_CREATE_INFO_EXT};
                    mc.size = ms.micromapSize, mc.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT;
                    if (b.mm_scratch > S.omm_scratch_bytes ||
                        !create_device_buffer(std::max<uint64_t>(ms.micromapSize, 256),
                                              VK_BUFFER_USAGE_MICROMAP_STORAGE_BIT_EXT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, b.mm_buffer,
                                              b.mm_memory)) {
                        b.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                        continue;
                    }
                    mc.buffer = b.mm_buffer;
                    if (mm_create(dev.device, &mc, nullptr, &b.mm) != VK_SUCCESS) {
                        destroy_buffer(b.mm_buffer, b.mm_memory);
                        b.mm = VK_NULL_HANDLE, b.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                        continue;
                    }
                }
                k.cards = true;
                k.omm = {VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_TRIANGLES_OPACITY_MICROMAP_EXT};
                k.omm.indexType = VK_INDEX_TYPE_NONE_KHR, k.omm.usageCountsCount = 1, k.omm.pUsageCounts = &k.usage, k.omm.micromap = b.mm;
                t.pNext = &k.omm;   // (for the size's query; set again where the builds are recorded)
            }
            if (!b.as) {
                VkAccelerationStructureBuildSizesInfoKHR sz{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR};
                as_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &k.info, &prims, &sz);
                b.scratch = (sz.buildScratchSize + scratch_align - 1) / scratch_align * scratch_align;
                if (b.scratch > S.scratch_bytes ||
                    !make_as(VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR, sz.accelerationStructureSize, b.as, b.buffer, b.memory, &b.address)) {
                    b.retry = frame + 600;
                    continue;
                }
                b.bytes = sz.accelerationStructureSize;
                S.blas_bytes += b.bytes;
            }
            const uint64_t bytes = ((uint64_t)b.vertices * 12 + 15) & ~15ull;
            bool fresh = false;
            if (arena_used + bytes <= S.arena_bytes && scratch_used + b.scratch <= S.scratch_bytes &&
                (!b.cut || (omm_align(S.omm_arena_used) + hole_bytes <= S.omm_arena_bytes && omm_scratch_used + b.mm_scratch <= S.omm_scratch_bytes))) {
                // (the height texture as the vertex stage samples it: its first level, linear)
                VkImageView hv = VK_NULL_HANDLE;
                nvn_tex nt;
                nvn_view nv;
                bool has_view = false;
                if (texture_of((int)(n.tex & 0xFFFFF), &nt, &nv, &has_view))
                    if (Texture* ht = texture_get(&nt, true))
                        hv = texture_view(ht, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample);
                const uint64_t va = guest_address(g.vbuf, g.vsize);
                if (b.cut) {   // (its micromap's place, looked at before anything of the patch is recorded: omm_build_ok)
                    mb.data.deviceAddress = S.omm_arena_address + omm_align(S.omm_arena_used);
                    mb.triangleArray.deviceAddress = omm_triangles_at(mb.data.deviceAddress, prims, hole_words);
                    mb.triangleArrayStride = 8;
                }
                if (va && hv && !(va % 4) && (!b.cut || omm_build_ok(mb))) {
                    TerrainJob j;
                    j.push = n.t, j.view = hv;
                    j.push.vertices = va + (uint64_t)g.base_vertex * g.stride + g.pos, j.push.result = S.arena_address + arena_used;
                    j.push.stride = g.stride / 4, j.push.count = b.vertices;
                    terrain_jobs.push_back(j);
                    t.vertexData.deviceAddress = S.arena_address + arena_used;
                    t.indexData.deviceAddress = sp.address;
                    k.info.dstAccelerationStructure = b.as;
                    k.info.scratchData.deviceAddress = S.scratch_address + scratch_used;
                    k.range.primitiveCount = prims;
                    if (b.cut) {   // (after the patch's vertices are placed: the map read at each micro-triangle's place)
                        CutJob cj{};
                        cj.push.vertices = S.arena_address + arena_used, cj.push.indices = sp.address;
                        cj.push.data = mb.data.deviceAddress, cj.push.triangles = mb.triangleArray.deviceAddress;
                        std::memcpy(cj.push.m, n.c.m, sizeof cj.push.m);
                        cj.push.threshold = n.c.threshold, cj.push.stride = 12, cj.push.vbytes = b.vertices * 12;
                        cj.push.count = prims, cj.push.format = kHoles, cj.push.level = hole_level, cj.push.wide = 1;
                        cj.view = hole_view, cj.holes = true;
                        cut_jobs.push_back(cj);
                        mb.dstMicromap = b.mm;
                        mb.scratchData.deviceAddress = S.omm_scratch_address + omm_scratch_used;
                        micromaps.push_back(mb);
                        micromap_usage.push_back(k.usage);
                        S.omm_arena_used = omm_align(S.omm_arena_used) + hole_bytes, omm_scratch_used += b.mm_scratch;
                        S.st_holes++;
                    }
                    arena_used += bytes, scratch_used += b.scratch, terrain_tris += prims;
                    builds.push_back(k);
                    b.built = frame, b.params = ph;
                    fresh = true;
                } else {
                    b.retry = frame + 120;
                }
            } else {
                waiting++;
            }
            if (!fresh && !b.built) continue;
            place(n, identity, b.address, false, false, 0, {}, n.c.format == kHoles ? hit::Why::kHoles : hit::Why::kNone);
            continue;
        }
        if (!n.k_blas || n.k_blas_epoch != S.blas_epoch) n.k_blas = &S.blas[g], n.k_blas_epoch = S.blas_epoch;   // (entries stay where they are until one is erased)
        Blas& b = *n.k_blas;
        b.used = frame;
        bool stale = !b.built;
        if (b.built && b.queued != frame && b.clean != frame) {
            if (memory_written_since(guest_of(g.vbuf), g.vsize, b.gen) || memory_written_since(guest_of(g.ibuf), ibytes, b.gen))
                stale = true, b.shown = false;   // (other geometry in that memory now)
            else
                b.clean = frame;
        }
        // (drawn by the scene's own pre-pass: when later only a cascade draws it, it is the world out of view, no blocker.
        // Kept with the bottom level, so it goes when the geometry does: a set of addresses outlived the area they were of)
        if (!n.cascade && !n.late) b.shown = true;
        if (stale && b.queued != frame && frame >= b.retry) {
            const uint32_t prims = (uint32_t)g.count / 3;
            Build k{};
            k.b = &b;
            k.geo = geometry_of(g, 0, 0);
            k.info.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
            k.info.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
            k.info.flags = VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_TRACE_BIT_KHR | data_access();
            k.info.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
            k.info.geometryCount = 1, k.info.pGeometries = &k.geo;
            // (an alpha-tested model: a micromap of its triangles' opacity, made with the bottom level and built again with
            // it. Its texture is the one the draw samples now; without it, or the extension, whole triangles as before)
            constexpr uint32_t cut_level = kCutLevel;
            const uint32_t cut_words = (1u << (2 * cut_level)) / 32;
            const uint64_t cut_bytes = omm_bytes(prims, cut_words);
            VkImageView cut_view = VK_NULL_HANDLE;
            uint64_t cut_vertices = 0;
            if (n.c.format && make_omm(S) && S.cut && S.repeat && cut_bytes <= S.omm_arena_bytes) {
                nvn_tex nt;
                nvn_view nv;
                bool has_view = false;
                if ((cut_vertices = guest_address(n.c.buf, n.c.size)) && texture_of((int)(n.c.tex & 0xFFFFF), &nt, &nv, &has_view))
                    if (Texture* t = texture_get(&nt, true))
                        cut_view = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample);
            }
            if ((cut_view != VK_NULL_HANDLE) != b.cut) drop_blas(S, b), b.cut = cut_view != VK_NULL_HANDLE;
            VkMicromapBuildInfoEXT mb{VK_STRUCTURE_TYPE_MICROMAP_BUILD_INFO_EXT};
            if (b.cut) {
                k.usage = {prims, cut_level, VK_OPACITY_MICROMAP_FORMAT_2_STATE_EXT};
                mb.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT, mb.flags = VK_BUILD_MICROMAP_PREFER_FAST_TRACE_BIT_EXT;
                mb.mode = VK_BUILD_MICROMAP_MODE_BUILD_EXT, mb.usageCountsCount = 1, mb.pUsageCounts = &k.usage;
                if (!b.mm) {
                    VkMicromapBuildSizesInfoEXT ms{VK_STRUCTURE_TYPE_MICROMAP_BUILD_SIZES_INFO_EXT};
                    mm_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &mb, &ms);
                    b.mm_scratch = (ms.buildScratchSize + 255) & ~255ull;
                    VkMicromapCreateInfoEXT mc{VK_STRUCTURE_TYPE_MICROMAP_CREATE_INFO_EXT};
                    mc.size = ms.micromapSize, mc.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT;
                    if (b.mm_scratch > S.omm_scratch_bytes ||
                        !create_device_buffer(std::max<uint64_t>(ms.micromapSize, 256),
                                              VK_BUFFER_USAGE_MICROMAP_STORAGE_BIT_EXT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, b.mm_buffer,
                                              b.mm_memory)) {
                        b.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                        continue;
                    }
                    mc.buffer = b.mm_buffer;
                    if (mm_create(dev.device, &mc, nullptr, &b.mm) != VK_SUCCESS) {
                        destroy_buffer(b.mm_buffer, b.mm_memory);
                        b.mm = VK_NULL_HANDLE, b.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                        continue;
                    }
                }
                k.cards = true;
                k.omm = {VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_TRIANGLES_OPACITY_MICROMAP_EXT};
                k.omm.indexType = VK_INDEX_TYPE_NONE_KHR, k.omm.usageCountsCount = 1, k.omm.pUsageCounts = &k.usage, k.omm.micromap = b.mm;
                k.geo.geometry.triangles.pNext = &k.omm;   // (for the size's query; set again where the builds are recorded)
            }
            if (!b.as) {
                VkAccelerationStructureBuildSizesInfoKHR sz{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR};
                as_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &k.info, &prims, &sz);
                b.scratch = (sz.buildScratchSize + scratch_align - 1) / scratch_align * scratch_align;
                if (b.scratch > S.scratch_bytes ||
                    !make_as(VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR, sz.accelerationStructureSize, b.as, b.buffer, b.memory, &b.address)) {
                    b.retry = frame + 600;   // (too large for the scratch buffer, or no memory now)
                    static std::atomic<int> told{0};
                    if (told++ < 8)
                        logf("vk: rt scene: a bottom level of %u triangles was not made (%llu KB, scratch %llu KB of %llu)", prims,
                             (unsigned long long)(sz.accelerationStructureSize >> 10), (unsigned long long)(b.scratch >> 10),
                             (unsigned long long)(S.scratch_bytes >> 10));
                    continue;
                }
                b.bytes = sz.accelerationStructureSize;
                S.blas_bytes += b.bytes;
            }
            // (within the frame's budget; one over it waits for a later frame, its draw left out of this top level unless an
            // earlier build of it stands)
            if (scratch_used + b.scratch <= S.scratch_bytes && (tris + prims <= tris_a_frame || builds.empty()) &&
                (!b.cut || (omm_align(S.omm_arena_used) + cut_bytes <= S.omm_arena_bytes && omm_scratch_used + b.mm_scratch <= S.omm_scratch_bytes))) {
                const uint64_t va = guest_address(g.vbuf, g.vsize), ia = guest_address(g.ibuf, ibytes);
                if (b.cut) {   // (its micromap's place, looked at before anything of the draw is recorded: omm_build_ok)
                    mb.data.deviceAddress = S.omm_arena_address + omm_align(S.omm_arena_used);
                    mb.triangleArray.deviceAddress = omm_triangles_at(mb.data.deviceAddress, prims, cut_words);
                    mb.triangleArrayStride = 8;
                }
                if (va && ia && !(va % 2) && !(ia % unit) && (!b.cut || omm_build_ok(mb))) {
                    k.geo = geometry_of(g, va, ia);
                    k.info.dstAccelerationStructure = b.as;
                    k.info.scratchData.deviceAddress = S.scratch_address + scratch_used;
                    k.range.primitiveCount = prims, k.range.firstVertex = (uint32_t)g.base_vertex;
                    scratch_used += b.scratch, tris += prims;
                    b.queued = frame;
                    if (b.cut) {
                        CutJob j{};
                        const uint64_t ua = cut_vertices + n.c.offset;
                        j.push.vertices = ua & ~3ull, j.push.vskew = (uint32_t)(ua & 3), j.push.indices = ia & ~3ull, j.push.iskew = (uint32_t)(ia & 3);
                        j.push.data = mb.data.deviceAddress, j.push.triangles = mb.triangleArray.deviceAddress;
                        std::memcpy(j.push.m, n.c.m, sizeof j.push.m);
                        j.push.threshold = n.c.threshold, j.push.stride = n.c.stride;
                        j.push.vbytes = (uint32_t)std::min<uint64_t>(n.c.size - n.c.offset + j.push.vskew, UINT32_MAX);
                        j.push.base_vertex = (uint32_t)g.base_vertex, j.push.count = prims, j.push.format = n.c.format;
                        j.push.level = cut_level, j.push.wide = g.itype == 2;
                        j.view = cut_view;
                        cut_jobs.push_back(j);
                        mb.dstMicromap = b.mm;
                        mb.scratchData.deviceAddress = S.omm_scratch_address + omm_scratch_used;
                        micromaps.push_back(mb);
                        micromap_usage.push_back(k.usage);
                        S.omm_arena_used = omm_align(S.omm_arena_used) + cut_bytes, omm_scratch_used += b.mm_scratch;
                        S.st_cut_built++;
                    }
                    builds.push_back(k);
                } else {
                    b.retry = frame + 120;   // (its memory is in no pool now)
                }
            } else {
                waiting++;
            }
        }
        if (!b.built && b.queued != frame) continue;
        // (once at a place, to about a millimetre: a cascade's draw of what the pre-pass drew has another origin and a matrix
        // moved by it, the same place but for the rounding)
        if (!n.keyed || std::memcmp(n.k_m, n.m, sizeof n.m) != 0) {   // (made once for a kept note: 21 roundings and hash steps)
            uint64_t hp = ngeo;
            for (int i = 0; i < 12; i++) hp = mix(hp, (uint64_t)key_round((double)n.m[i] * 1024.0));
            n.k_place = hp, n.k_near = near_key(ngeo, n.m);
            for (int i = 0; i < 3; i++) n.k_cell[i] = (int64_t)std::floor((double)n.m[i * 4 + 3] / 0.02);
            std::memcpy(n.k_m, n.m, sizeof n.m), n.keyed = true;
        }
        const uint64_t h = n.k_place;
        // (the camera's draw is remembered also when a cascade's placed it at this place first: the cascades draw before it)
        if (remember && at < own && !n.cascade && !n.late && !n.skinned && !n.terrain) {
            Remembered& r = S.remembered[h];
            if (r.seen != frame) r.frames++, r.seen = frame;
            if (r.frames == 1) r.n = n;
        }
        if (!placed.insert(h) || !near_first(g, n.m, at >= own, &n)) continue;
        hit::Why why;
        const hit::Region bits = cut_bits(n, frame, &why);
        place(n, n.m, b.address, b.mm != VK_NULL_HANDLE && b.cut, b.shown, at >= own ? std::max<uint32_t>(b.gen, 1) : 0, bits, why);
    }
    if (emitters::wanted()) emitters::camera(S.cam.eye, frame);   // (another area lets the lantern lights go)
    // (the static models the camera's pass has drawn and does not now: out of its view, they still stand and cast. The game
    // culls each pass to its own view, and indoors no cascade draws what is over the camera: inside the Temple of Time the
    // vault was in the top level only while looked at, and the sun's rays reached the floor. Kept at their place as casters
    // (kCaster; a cutout stays one) until their memory is written again, their bottom level is gone, frames pass with no
    // scene (a loading screen: the next area's models stand at the same coordinates) or the camera jumps. What
    // moves is at a place for a frame and is not kept: eight frames at one place make it a thing of the world.
    // RX_VK_RT_REMEMBER=0: only what is drawn this frame)
    if (remember) {
        // (the camera 30 m away from a frame to the next: a cut or a warp within the area. What was seen from the other
        // place is let go rather than trusted)
        float jump = 0;
        for (int i = 0; i < 3; i++) jump += (S.cam.eye[i] - S.remembered_eye[i]) * (S.cam.eye[i] - S.remembered_eye[i]);
        std::memcpy(S.remembered_eye, S.cam.eye, sizeof S.remembered_eye);
        if (!(jump <= 30.0f * 30.0f)) S.remembered.clear(), S.skin_notes.clear();
        const bool check = frame % 16 == 0;
        for (auto it = S.remembered.begin(); it != S.remembered.end();) {
            Remembered& r = it->second;
            if (S.log_frame)
                logf("vk: rt scene remembered: prog %016llx %u idx frames %u unseen %llu at %.2f %.2f %.2f", (unsigned long long)r.n.program,
                     r.n.g.count, r.frames, (unsigned long long)(frame - r.seen), r.n.m[3], r.n.m[7], r.n.m[11]);
            if (r.seen == frame) {
                ++it;
                continue;
            }
            const Geo& g = r.n.g;
            const auto b = S.blas.find(g);
            bool gone = b == S.blas.end() || !b->second.as || !b->second.built || (r.frames < 8 && frame - r.seen > 2);
            if (!gone && check)
                gone = memory_written_since(guest_of(g.vbuf), g.vsize, b->second.gen) ||
                       memory_written_since(guest_of(g.ibuf), (uint64_t)g.count << g.itype, b->second.gen);
            // (in the camera's view and not drawn for `unseen` frames: the game no longer draws it there. Kokiri's houses are
            // rooms of the forest's map, entered with no loading screen and no jump: the forest's models stayed in the top level
            // inside them, 5175 of 9310 instances in the shop after two houses, and its rays took 23 ms of GPU a frame against 12.
            // Out of the view it is kept as before)
            if (!gone && S.cam.valid && frame - r.seen > rt::kUnseen) {
                const float at[3] = {r.n.m[3], r.n.m[7], r.n.m[11]};
                gone = rt::in_view(S.cam.vp, at);
                if (gone) S.st_remembered_unseen++;
            }
            if (gone) {
                it = S.remembered.erase(it);
                continue;
            }
            if (r.frames >= 8 && instances.size() < 60000) {
                b->second.used = frame;   // (its bottom level is in use: not let go)
                if (placed.insert(it->first) && near_first(g, r.n.m, true)) {
                    Note c = r.n;
                    c.cascade = true;   // (placed as what only a cascade drew, and the camera has shown: a caster)
                    hit::Why why;
                    const hit::Region bits = cut_bits(c, frame, &why);
                    place(c, c.m, b->second.address, b->second.mm != VK_NULL_HANDLE && b->second.cut, true, std::max<uint32_t>(b->second.gen, 1), bits, why);
                    S.st_remembered++;
                }
            }
            ++it;
        }
        // (the skinned objects out of view: lanterns on their chains, a sign, a character standing by. Each drawn on 8 frames
        // or more stays where and as it was last drawn: its bottom level is ours and holds that pose. Let go of when its
        // place is in the camera's view, within 40 m, and the game has not drawn it for 3 frames (it is gone: picked up,
        // killed, walked off), when its bottom level is gone, or as the remembered models are)
        static const float identity[12] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0};
        for (auto it = S.skin_notes.begin(); it != S.skin_notes.end();) {
            const auto f = S.skins.find(it->first);
            if (f == S.skins.end() || !f->second.as || !f->second.built) {
                it = S.skin_notes.erase(it);
                continue;
            }
            Blas& b = f->second;
            if (b.drawn == frame || b.seen < 8) {
                ++it;
                continue;
            }
            bool gone = false;
            if (S.cam.valid && frame - b.drawn > 2) {
                const float* v = S.cam.vp;
                const float x = v[0] * b.anchor[0] + v[1] * b.anchor[1] + v[2] * b.anchor[2] + v[3];
                const float y = v[4] * b.anchor[0] + v[5] * b.anchor[1] + v[6] * b.anchor[2] + v[7];
                const float w = v[12] * b.anchor[0] + v[13] * b.anchor[1] + v[14] * b.anchor[2] + v[15];
                float d = 0;
                for (int i = 0; i < 3; i++) d += (b.anchor[i] - S.cam.eye[i]) * (b.anchor[i] - S.cam.eye[i]);
                gone = w > 0.3f && std::fabs(x) < 0.85f * w && std::fabs(y) < 0.85f * w && d < 40.0f * 40.0f;
            }
            // (another object of its geometry drawn this frame within 0.5 m: the same one, drawn by another pass with a pose a
            // little other than the one it was matched by. Not placed twice)
            if (!gone) {
                const auto keys = S.skin_keys.find(GeoHash{}(it->second.g));
                for (size_t i = 0; keys != S.skin_keys.end() && i < keys->second.size() && !gone; i++) {
                    const auto o = keys->second[i] != it->first ? S.skins.find(keys->second[i]) : S.skins.end();
                    if (o == S.skins.end() || o->second.drawn != frame) continue;
                    float d = 0;
                    for (int j = 0; j < 3; j++) d += (o->second.anchor[j] - b.anchor[j]) * (o->second.anchor[j] - b.anchor[j]);
                    gone = d < 0.5f * 0.5f;
                }
            }
            if (gone) {
                b.seen = 0;
                it = S.skin_notes.erase(it);
                continue;
            }
            if (instances.size() < 60000) {
                b.used = frame;   // (in use: not let go)
                hit::Why why;
                const hit::Region bits = cut_bits(it->second, frame, &why);
                place(it->second, identity, b.address, false, false, UINT32_MAX, bits, why);
                S.st_skin_kept++;
                if (S.log_frame)
                    logf("vk: rt scene skin object: kept prog %016llx %u idx key %016llx seen %u unseen %llu at %.2f %.2f %.2f",
                         (unsigned long long)it->second.program, it->second.g.count, (unsigned long long)it->first, b.seen,
                         (unsigned long long)(frame - b.drawn), b.anchor[0], b.anchor[1], b.anchor[2]);
            }
            ++it;
        }
    }
    make_materials(S, cmd);
    if (!S.mean_jobs.empty() && S.materials && make_mean(S)) {
        const size_t n = std::min<size_t>(S.mean_jobs.size(), 64);   // (a frame's most: an area's first frames spread them)
        std::vector<VkImageView> views(n, VK_NULL_HANDLE);
        for (size_t i = 0; i < n; i++) {   // (before anything is recorded: a texture uploaded here goes to the upload commands)
            const MeanJob& j = S.mean_jobs[i];
            if (j.array && !S.mean_array) continue;
            if (Texture* t = texture_get(&j.tex, true))
                views[i] = texture_view(t, &j.tex, j.has_view ? &j.view : nullptr, j.array ? VK_IMAGE_VIEW_TYPE_2D_ARRAY : VK_IMAGE_VIEW_TYPE_2D,
                                        ViewUse::Sample);
        }
        full_barrier(cmd, "barrier (rt scene: before the materials)");
        for (size_t i = 0; i < n; i++) {
            const MeanJob& j = S.mean_jobs[i];
            if (!views[i]) continue;   // (its texture is gone: the record stays grey)
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, j.array ? S.mean_array : S.mean);
            S.st_mat[6]++;
            const VkDescriptorImageInfo ii{S.mips, views[i], VK_IMAGE_LAYOUT_GENERAL};
            // (both blocks: a tinted record marks its emission's record as its program's own light, see rt_scene_mean.comp)
            const VkDescriptorBufferInfo bi{S.materials, 0, (uint64_t)kMaterials * 32};
            VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
            w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[0].pImageInfo = &ii;
            w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[1].pBufferInfo = &bi;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.mean_layout, 0, 2, w);
            const bool tinted = j.tint[0] != 1.0f || j.tint[1] != 1.0f || j.tint[2] != 1.0f;
            const struct { uint32_t slot, pad[3]; float tint[4]; } pc{j.slot, {}, {j.tint[0], j.tint[1], j.tint[2], tinted ? 2.0f : 1.0f}};
            vkCmdPushConstants(cmd, S.mean_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
            rt_mark(cmd, "rt scene: a material's mean colour");   // (RX_VK_CHECKPOINTS: named in a lost device's report)
            vkCmdDispatch(cmd, 1, 1, 1);
        }
        S.mean_jobs.erase(S.mean_jobs.begin(), S.mean_jobs.begin() + n);
        descriptors_disturbed();
    }
    if (!S.emission_jobs.empty() && S.materials && make_mean(S) && make_emission(S)) {
        const size_t n = std::min<size_t>(S.emission_jobs.size(), 64);
        std::vector<VkImageView> views(n, VK_NULL_HANDLE);
        for (size_t i = 0; i < n; i++) {
            const EmissionJob& j = S.emission_jobs[i];
            if (Texture* t = texture_get(&j.tex, true))
                views[i] = texture_view(t, &j.tex, j.has_view ? &j.view : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample);
        }
        full_barrier(cmd, "barrier (rt scene: before the emissions)");
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.emission);
        for (size_t i = 0; i < n; i++) {
            const EmissionJob& j = S.emission_jobs[i];
            if (!views[i]) continue;   // (its mask is gone: the record stays as it was)
            S.st_emission++;
            const VkDescriptorImageInfo ii{S.mips, views[i], VK_IMAGE_LAYOUT_GENERAL};
            const VkDescriptorBufferInfo bi{S.materials, 0, (uint64_t)kMaterials * 32};
            VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
            w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[0].pImageInfo = &ii;
            w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[1].pBufferInfo = &bi;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.emission_layout, 0, 2, w);
            uint32_t pc[8]{j.slot, 0, 0, 0};
            std::memcpy(pc + 4, j.scale, 16);
            vkCmdPushConstants(cmd, S.emission_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, pc);
            rt_mark(cmd, "rt scene: a material's emission");
            vkCmdDispatch(cmd, 1, 1, 1);
        }
        S.emission_jobs.erase(S.emission_jobs.begin(), S.emission_jobs.begin() + n);
        descriptors_disturbed();
    }
    if (!S.ground_jobs.empty() && S.materials && make_mean(S) && make_ground(S)) {
        const size_t n = std::min<size_t>(S.ground_jobs.size(), 64);
        std::vector<VkImageView> views(2 * n, VK_NULL_HANDLE);
        for (size_t i = 0; i < n; i++) {
            GroundJob& j = S.ground_jobs[i];
            Texture* a = texture_get(&j.albedo, true);
            Texture* m = texture_get(&j.map, true);
            if (!a || !m) continue;
            views[2 * i] = texture_view(a, &j.albedo, j.albedo_has_view ? &j.albedo_view : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample);
            views[2 * i + 1] = texture_view(m, &j.map, j.map_has_view ? &j.map_view : nullptr, VK_IMAGE_VIEW_TYPE_2D_ARRAY, ViewUse::Sample);
        }
        full_barrier(cmd, "barrier (rt scene: before the ground's materials)");
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.ground);
        for (size_t i = 0; i < n; i++) {
            const GroundJob& j = S.ground_jobs[i];
            if (!views[2 * i] || !views[2 * i + 1]) continue;   // (a texture is gone: the record stays grey)
            S.st_mat[6]++;
            const VkDescriptorImageInfo ii[2]{{S.mips, views[2 * i], VK_IMAGE_LAYOUT_GENERAL}, {S.mips, views[2 * i + 1], VK_IMAGE_LAYOUT_GENERAL}};
            const VkDescriptorBufferInfo bi{S.materials, 0, (uint64_t)kMaterials * 16};
            VkWriteDescriptorSet w[3]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
            w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[0].pImageInfo = &ii[0];
            w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[1].pBufferInfo = &bi;
            w[2].dstBinding = 2, w[2].descriptorCount = 1, w[2].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[2].pImageInfo = &ii[1];
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.ground_layout, 0, 3, w);
            uint32_t pc[32];
            pc[0] = j.slot;
            std::memcpy(pc + 1, j.table, sizeof j.table);
            vkCmdPushConstants(cmd, S.ground_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, pc);
            rt_mark(cmd, "rt scene: the ground's material");
            vkCmdDispatch(cmd, 1, 1, 1);
        }
        S.ground_jobs.erase(S.ground_jobs.begin(), S.ground_jobs.begin() + n);
        descriptors_disturbed();
    }
    // (the static shadow map's mesh draws: built once their count is read back, then kept like a draw of a frame before)
    std::vector<MeshDraw> pooled;
    if (!S.static_mesh_keys.empty()) invalidate_mapped(S.mesh_counts_memory, kMeshSlots * kMeshSlotWords * 4);
    for (const uint64_t key : S.static_mesh_keys) {
        const auto it = S.meshes.find(key);
        if (it == S.meshes.end()) continue;
        MeshEntry& e = it->second;
        MeshDraw md{key, 0, e.cap, e.cards, 0, e.b.as && e.b.built};
        if (!md.kept) {
            if (frame < e.captured + 4) continue;   // (its slot is not read back yet)
            const uint32_t* slot = S.mesh_counts_map + (size_t)e.slot * kMeshSlotWords;
            const uint32_t tris = slot[126];
            static std::atomic<int> told{0};
            if (frame == e.captured + 4 && told++ < 80)
                logf("vk: rt scene: a static mesh draw's slot: program %016llx, %u corners in its records, taken %u triangles at %u (states at %u), cards %d, the pool at %u of %llu",
                     (unsigned long long)e.program, slot[0], tris, slot[124], slot[125], (int)e.cards, slot[123], (unsigned long long)S.pool_bytes);
            // (nothing drawn, or no room in the pool for its states and triangle array as the reservation laid them out)
            const uint64_t states_end = e.cards ? omm_triangles_at(slot[125], tris, (1u << (2 * mesh_omm_level())) / 32) + tris * 8ull : slot[125];
            if (!tris || states_end > S.pool_bytes) continue;
            e.cap = md.cap = tris * 3;
            md.vertices = S.pool_address + slot[124], md.states = S.pool_address + slot[125];
        }
        pooled.push_back(md);
    }
    // (the falling leaves captured the frame before: their quads' micromaps first, once each, then placed with the frame's)
    constexpr uint32_t leaf_level = kLeafCutLevel;
    if (!S.leaf_now.empty()) {
        const uint32_t words = (1u << (2 * leaf_level)) / 32;
        for (auto& [key, lc] : S.leaf_cuts) {
            if (lc.built || frame < lc.retry || lc.prims < 1 || lc.prims > kLeafPrims || !make_omm(S) || !S.cut || !S.repeat) continue;
            lc.retry = frame + 120;
            // (its data and its triangle array each at a multiple of 256 bytes, VUID-vkCmdBuildMicromapsEXT-pInfos-07515: the
            // layout of every micromap here, omm_align, omm_bytes and omm_triangles_at)
            const uint64_t ostart = omm_align(S.omm_arena_used), bytes = omm_bytes(lc.prims, words);
            if (S.omm_arena_address % 256) continue;
            const uint32_t unit = lc.itype == 2 ? 4 : 2;
            const uint64_t ua0 = guest_address(lc.c.buf, lc.c.size), ia = guest_address(lc.ibuf, (uint64_t)lc.prims * 3 * unit);
            nvn_tex nt;
            nvn_view nv;
            bool has_view = false;
            VkImageView view = VK_NULL_HANDLE;
            if (ua0 && ia && texture_of((int)(lc.c.tex & 0xFFFFF), &nt, &nv, &has_view))
                if (Texture* t = texture_get(&nt, true)) view = texture_view(t, &nt, has_view ? &nv : nullptr, VK_IMAGE_VIEW_TYPE_2D, ViewUse::Sample);
            if (!view || ostart + bytes > S.omm_arena_bytes) continue;
            VkMicromapUsageEXT usage{lc.prims, leaf_level, VK_OPACITY_MICROMAP_FORMAT_2_STATE_EXT};
            VkMicromapBuildInfoEXT mb{VK_STRUCTURE_TYPE_MICROMAP_BUILD_INFO_EXT};
            mb.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT, mb.flags = VK_BUILD_MICROMAP_PREFER_FAST_TRACE_BIT_EXT;
            mb.mode = VK_BUILD_MICROMAP_MODE_BUILD_EXT, mb.usageCountsCount = 1, mb.pUsageCounts = &usage;
            if (!lc.mm) {
                VkMicromapBuildSizesInfoEXT ms{VK_STRUCTURE_TYPE_MICROMAP_BUILD_SIZES_INFO_EXT};
                mm_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &mb, &ms);
                lc.scratch = (ms.buildScratchSize + 255) & ~255ull;
                VkMicromapCreateInfoEXT mc{VK_STRUCTURE_TYPE_MICROMAP_CREATE_INFO_EXT};
                mc.size = ms.micromapSize, mc.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT;
                if (lc.scratch > S.omm_scratch_bytes ||
                    !create_device_buffer(std::max<uint64_t>(ms.micromapSize, 256), VK_BUFFER_USAGE_MICROMAP_STORAGE_BIT_EXT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                          lc.buffer, lc.memory)) {
                    lc.buffer = VK_NULL_HANDLE, lc.retry = frame + 600;
                    continue;
                }
                mc.buffer = lc.buffer;
                if (mm_create(dev.device, &mc, nullptr, &lc.mm) != VK_SUCCESS) {
                    destroy_buffer(lc.buffer, lc.memory);
                    lc.mm = VK_NULL_HANDLE, lc.buffer = VK_NULL_HANDLE, lc.retry = frame + 600;
                    continue;
                }
            }
            if (omm_scratch_used + lc.scratch > S.omm_scratch_bytes) continue;
            // (its index stream: captured triangle t is the leaf's triangle t % prims, as the capture keeps the draw's order,
            // instance after instance. Written once, 64 KB at a time; the barriers before the cuts and the builds cover it)
            if (!lc.index) {
                if (!create_device_buffer(kLeafIndexBytes, VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR |
                                                               VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                                          lc.index, lc.index_memory)) {
                    lc.index = VK_NULL_HANDLE, lc.retry = frame + 600;
                    continue;
                }
                lc.index_address = address_of(lc.index);
                std::vector<uint16_t> pattern(kLeafIndexBytes / 2);
                for (size_t t = 0; t < pattern.size(); t++) pattern[t] = (uint16_t)(t % lc.prims);
                for (uint64_t at = 0; at < kLeafIndexBytes; at += 65536)
                    vkCmdUpdateBuffer(cmd, lc.index, at, std::min<uint64_t>(65536, kLeafIndexBytes - at), (const uint8_t*)pattern.data() + at);
            }
            CutJob j{};
            const uint64_t ua = ua0 + lc.c.offset;
            j.push.vertices = ua & ~3ull, j.push.vskew = (uint32_t)(ua & 3), j.push.indices = ia & ~3ull, j.push.iskew = (uint32_t)(ia & 3);
            j.push.data = S.omm_arena_address + ostart, j.push.triangles = omm_triangles_at(j.push.data, lc.prims, words);
            mb.data.deviceAddress = j.push.data;
            mb.triangleArray.deviceAddress = omm_triangles_at(mb.data.deviceAddress, lc.prims, words), mb.triangleArrayStride = 8;
            if (!omm_build_ok(mb)) continue;   // (the CPU's last look, before anything of the leaf's build is recorded)
            std::memcpy(j.push.m, lc.c.m, sizeof j.push.m);
            j.push.threshold = lc.c.threshold, j.push.stride = lc.c.stride;
            j.push.vbytes = (uint32_t)std::min<uint64_t>(lc.c.size - lc.c.offset + j.push.vskew, UINT32_MAX);
            j.push.base_vertex = lc.base_vertex, j.push.count = lc.prims, j.push.format = lc.c.format;
            j.push.level = leaf_level, j.push.wide = lc.itype == 2;
            j.view = view;
            cut_jobs.push_back(j);
            mb.dstMicromap = lc.mm;
            mb.scratchData.deviceAddress = S.omm_scratch_address + omm_scratch_used;
            micromaps.push_back(mb);
            micromap_usage.push_back(usage);
            S.omm_arena_used = ostart + bytes, omm_scratch_used += lc.scratch;
            lc.built = true;
            static std::atomic<int> told{0};
            if (told++ < 8)
                logf("vk: rt scene: a falling leaf's quad cut by its texture's alpha (texture #%u, coordinates format %#x, level %u; data %#llx, "
                     "triangles %#llx)", lc.c.tex & 0xFFFFF, lc.c.format, leaf_level, (unsigned long long)j.push.data, (unsigned long long)j.push.triangles);
        }
        S.mesh_draws.insert(S.mesh_draws.end(), S.leaf_now.begin(), S.leaf_now.end());
        S.leaf_now.clear();
    }
    const size_t frame_draws = S.mesh_draws.size();
    for (size_t mi = 0; mi < frame_draws + pooled.size(); mi++) {   // (the frame's mesh draws: their triangles are in the mesh arena already)
        const MeshDraw& md = mi < frame_draws ? S.mesh_draws[mi] : pooled[mi - frame_draws];
        MeshEntry& e = S.meshes[md.key];
        Blas& b = e.b;
        b.used = frame;
        if (md.kept) {
            if (!b.as || !b.built) continue;
            VkAccelerationStructureInstanceKHR in{};
            in.transform.matrix[0][0] = in.transform.matrix[1][1] = in.transform.matrix[2][2] = 1.0f;
            // (a cascade's foliage is the world out of view, never a shadow blocker: a caster a reflection may show)
            // (the scene's: cards, or the solid world (the tree house's trunk, rocks). A cascade's: its cards, or solid casters)
            in.mask = e.leaf ? kBlocker : e.cascade ? (e.cards ? kCascade | kCaster : kCaster) : e.cards ? kFoliage : kOpaque;
            in.instanceCustomIndex = e.material;
            const bool bits = hit::place(static_cast<uint32_t>(instances.size()), e.alpha);   // (none past the instances' table)
            in.flags = VK_GEOMETRY_INSTANCE_TRIANGLE_FACING_CULL_DISABLE_BIT_KHR |
                       (bits ? VK_GEOMETRY_INSTANCE_FORCE_NO_OPAQUE_BIT_KHR : VK_GEOMETRY_INSTANCE_FORCE_OPAQUE_BIT_KHR) |
                       (e.ccw ? 0 : VK_GEOMETRY_INSTANCE_TRIANGLE_FRONT_COUNTERCLOCKWISE_BIT_KHR);
            in.accelerationStructureReference = b.address;
            instances.push_back(in);
            hit::tally(in.mask, e.alpha, e.alpha_why);
            if (debug_mode()) S.placed_now.push_back({e.program, (int32_t)md.cap, in.mask, 'g', {}});
            S.st_foliage++;
            continue;
        }
        // (captured this frame: its bits (rt::hit, baked in place) and its triangles are this capture's from here on, so the
        // bottom level of before no longer matches them. Not kept on a later frame until this build is recorded (b.built
        // again below): a build left out here (retry, budget, no room) captures it again next frame)
        b.built = 0;
        if (frame < b.retry || md.cap != e.cap || md.cards != e.cards) continue;
        const uint32_t prims = md.cap / 3;
        Build k{};
        k.b = nullptr;
        // (a falling leaf's: its micromap, built before, each triangle pointing at its leaf's own (LeafCut::index))
        const auto lc = e.leaf && e.leaf_cut ? S.leaf_cuts.find(e.leaf_cut) : S.leaf_cuts.end();
        if (lc != S.leaf_cuts.end()) lc->second.used = frame;
        const bool leaf_omm = lc != S.leaf_cuts.end() && lc->second.built && lc->second.mm && lc->second.index && prims <= kLeafIndexBytes / 2;
        if (e.leaf && leaf_omm != e.leaf_omm) drop_blas(S, b), e.leaf_omm = leaf_omm;
        if (leaf_omm) {
            k.usage = {prims, leaf_level, VK_OPACITY_MICROMAP_FORMAT_2_STATE_EXT};
            k.cards = true;
            k.omm = {VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_TRIANGLES_OPACITY_MICROMAP_EXT};
            k.omm.indexType = VK_INDEX_TYPE_UINT16, k.omm.indexBuffer.deviceAddress = lc->second.index_address, k.omm.indexStride = 2;
            k.omm.usageCountsCount = 1, k.omm.pUsageCounts = &k.usage, k.omm.micromap = lc->second.mm;
        }
        if (md.cards && !e.alpha) {   // (its micromap: made for that many triangles once, built again each frame from this frame's states)
            k.usage = {prims, mesh_omm_level(), VK_OPACITY_MICROMAP_FORMAT_2_STATE_EXT};
            VkMicromapBuildInfoEXT mb{VK_STRUCTURE_TYPE_MICROMAP_BUILD_INFO_EXT};
            mb.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT, mb.flags = VK_BUILD_MICROMAP_PREFER_FAST_BUILD_BIT_EXT;
            mb.mode = VK_BUILD_MICROMAP_MODE_BUILD_EXT, mb.usageCountsCount = 1, mb.pUsageCounts = &k.usage;
            if (!e.mm) {
                VkMicromapBuildSizesInfoEXT ms{VK_STRUCTURE_TYPE_MICROMAP_BUILD_SIZES_INFO_EXT};
                mm_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &mb, &ms);
                e.mm_scratch = (ms.buildScratchSize + 255) & ~255ull;
                VkMicromapCreateInfoEXT mc{VK_STRUCTURE_TYPE_MICROMAP_CREATE_INFO_EXT};
                mc.size = ms.micromapSize, mc.type = VK_MICROMAP_TYPE_OPACITY_MICROMAP_EXT;
                if (!create_device_buffer(std::max<uint64_t>(ms.micromapSize, 256), VK_BUFFER_USAGE_MICROMAP_STORAGE_BIT_EXT |
                                                                                             VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                          e.mm_buffer, e.mm_memory)) {
                    e.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                    continue;
                }
                mc.buffer = e.mm_buffer;
                if (mm_create(dev.device, &mc, nullptr, &e.mm) != VK_SUCCESS) {
                    destroy_buffer(e.mm_buffer, e.mm_memory);
                    e.mm = VK_NULL_HANDLE, e.mm_buffer = VK_NULL_HANDLE, b.retry = frame + 600;
                    continue;
                }
            }
            if (omm_scratch_used + e.mm_scratch > S.omm_scratch_bytes) {
                waiting++;
                continue;
            }
            mb.dstMicromap = e.mm;
            mb.data.deviceAddress = md.states ? md.states : S.omm_arena_address + md.omm;
            mb.triangleArray.deviceAddress = omm_triangles_at(mb.data.deviceAddress, prims, (1u << (2 * mesh_omm_level())) / 32);
            mb.triangleArrayStride = 8;
            if (!omm_build_ok(mb)) {   // (nothing of this draw recorded yet: left out this frame)
                b.retry = frame + 600;
                continue;
            }
            mb.scratchData.deviceAddress = S.omm_scratch_address + omm_scratch_used;
            omm_scratch_used += e.mm_scratch;
            micromaps.push_back(mb);
            micromap_usage.push_back(k.usage);
            k.cards = true;
            k.omm = {VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_TRIANGLES_OPACITY_MICROMAP_EXT};
            k.omm.indexType = VK_INDEX_TYPE_NONE_KHR, k.omm.usageCountsCount = 1, k.omm.pUsageCounts = &k.usage, k.omm.micromap = e.mm;
        }
        k.geo.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR;
        k.geo.geometryType = VK_GEOMETRY_TYPE_TRIANGLES_KHR;
        k.geo.flags = VK_GEOMETRY_OPAQUE_BIT_KHR;
        auto& t = k.geo.geometry.triangles;
        t.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_TRIANGLES_DATA_KHR;
        t.vertexFormat = VK_FORMAT_R32G32B32_SFLOAT, t.vertexStride = 12, t.maxVertex = md.cap - 1;
        t.indexType = VK_INDEX_TYPE_NONE_KHR;
        if (k.cards) t.pNext = &k.omm;   // (for the size's query here; set again where the builds are recorded)
        k.info.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR;
        k.info.type = VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR;
        k.info.flags = VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_BUILD_BIT_KHR | data_access();
        k.info.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
        k.info.geometryCount = 1, k.info.pGeometries = &k.geo;
        if (!b.as) {
            VkAccelerationStructureBuildSizesInfoKHR sz{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR};
            as_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &k.info, &prims, &sz);
            b.scratch = (sz.buildScratchSize + scratch_align - 1) / scratch_align * scratch_align;
            if (b.scratch > S.scratch_bytes ||
                !make_as(VK_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL_KHR, sz.accelerationStructureSize, b.as, b.buffer, b.memory, &b.address)) {
                b.retry = frame + 600;
                continue;
            }
            b.bytes = sz.accelerationStructureSize;
            S.blas_bytes += b.bytes;
        }
        if (scratch_used + b.scratch > S.scratch_bytes) {
            waiting++;
            continue;
        }
        t.vertexData.deviceAddress = md.vertices ? md.vertices : S.mesh_arena_address + md.offset;
        k.info.dstAccelerationStructure = b.as;
        k.info.scratchData.deviceAddress = S.scratch_address + scratch_used;
        k.range.primitiveCount = prims;
        scratch_used += b.scratch;
        builds.push_back(k);
        b.built = frame;
        VkAccelerationStructureInstanceKHR in{};
        in.transform.matrix[0][0] = in.transform.matrix[1][1] = in.transform.matrix[2][2] = 1.0f;
        // (a falling leaf: the sun's rays alone)
        in.mask = e.leaf ? kBlocker : e.cascade ? (md.cards ? kCascade | kCaster : kCaster) : md.cards ? kFoliage : kOpaque;
        in.instanceCustomIndex = e.material;
        const bool bits = hit::place(static_cast<uint32_t>(instances.size()), e.alpha);   // (none past the instances' table)
        in.flags = VK_GEOMETRY_INSTANCE_TRIANGLE_FACING_CULL_DISABLE_BIT_KHR |
                   (bits ? VK_GEOMETRY_INSTANCE_FORCE_NO_OPAQUE_BIT_KHR : VK_GEOMETRY_INSTANCE_FORCE_OPAQUE_BIT_KHR) |
                   (e.ccw ? 0 : VK_GEOMETRY_INSTANCE_TRIANGLE_FRONT_COUNTERCLOCKWISE_BIT_KHR);
        in.accelerationStructureReference = b.address;
        instances.push_back(in);
        hit::tally(in.mask, e.alpha, e.alpha_why);
        if (debug_mode()) S.placed_now.push_back({e.program, (int32_t)md.cap, in.mask, 'g', {}});
        S.st_foliage++;
    }
    if (!skin_jobs.empty()) {
        gpu_time::Span skin_span(cmd, "rt scene: skinning");
        full_barrier(cmd, "barrier (rt scene: before the skinning)");   // (the game's vertex streams and palettes, as this frame has them)
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.skin);
        for (const SkinPush& sp : skin_jobs) {
            vkCmdPushConstants(cmd, S.skin_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof sp, &sp);
            rt_mark(cmd, "rt scene: skinning");   // (RX_VK_CHECKPOINTS: named in a lost device's report)
            vkCmdDispatch(cmd, (sp.count + 63) / 64, 1, 1);
        }
        descriptors_disturbed();   // (the push constants are ours now: the next dispatch pushes all of its own again)
        S.st_skins += skin_jobs.size(), S.st_skin_tris += skin_tris;
    }
    if (!terrain_jobs.empty()) {
        gpu_time::Span terrain_span(cmd, "rt scene: terrain");
        full_barrier(cmd, "barrier (rt scene: before the terrain)");
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.terrain);
        for (const TerrainJob& j : terrain_jobs) {
            const VkDescriptorImageInfo ii{S.linear, j.view, VK_IMAGE_LAYOUT_GENERAL};
            VkWriteDescriptorSet w{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w.dstBinding = 0, w.descriptorCount = 1, w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w.pImageInfo = &ii;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.terrain_layout, 0, 1, &w);
            vkCmdPushConstants(cmd, S.terrain_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof j.push, &j.push);
            rt_mark(cmd, "rt scene: terrain");
            vkCmdDispatch(cmd, (j.push.count + 63) / 64, 1, 1);
        }
        descriptors_disturbed();
        S.st_terrain += terrain_jobs.size(), S.st_terrain_tris += terrain_tris;
    }
    if (!cut_jobs.empty()) {
        gpu_time::Span cut_span(cmd, "rt scene: cutouts' opacity");
        full_barrier(cmd, "barrier (rt scene: before the cutouts' opacity)");   // (the game's vertex streams as this frame has them)
        for (const CutJob& j : cut_jobs) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, j.holes ? S.holes : S.cut);
            const VkDescriptorImageInfo ii{j.holes ? S.point : S.repeat, j.view, VK_IMAGE_LAYOUT_GENERAL};
            VkWriteDescriptorSet w{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w.dstBinding = 0, w.descriptorCount = 1, w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w.pImageInfo = &ii;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.cut_layout, 0, 1, &w);
            vkCmdPushConstants(cmd, S.cut_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof j.push, &j.push);
            rt_mark(cmd, "rt scene: cutouts' opacity");
            vkCmdDispatch(cmd, (j.push.count + 63) / 64, 1, 1);
        }
        descriptors_disturbed();
    }
    // (the micromaps are built whenever one was queued, with or without a bottom level's build that frame: `built` was set when
    // it was queued, and a later bottom level that names it must find it made)
    if (!micromaps.empty()) {
        for (size_t i = 0; i < micromaps.size(); i++) micromaps[i].pUsageCounts = &micromap_usage[i];
        gpu_time::Span micromap_span(cmd, "rt scene: micromaps");
        full_barrier(cmd, "barrier (rt scene: before the micromaps)");
        checkpoint_mark(cmd, micromaps.size(), 'O');   // (RX_VK_CHECKPOINTS; through vk_work.h: before the boundary, as the build reads it)
        ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);   // (the build records into cmd itself, not through vk_work.h: what this thread recorded reaches cmd first)
        mm_build(cmd, (uint32_t)micromaps.size(), micromaps.data());
        note_other_work();   // (not a draw pass's: the next pass starts with the full barrier)
    }
    if (!builds.empty()) {
        std::vector<VkAccelerationStructureBuildGeometryInfoKHR> infos(builds.size());
        std::vector<const VkAccelerationStructureBuildRangeInfoKHR*> ranges(builds.size());
        for (size_t i = 0; i < builds.size(); i++) {
            builds[i].info.pGeometries = &builds[i].geo;   // (the vector's elements moved while it grew)
            if (builds[i].cards) {
                builds[i].omm.pUsageCounts = &builds[i].usage;
                builds[i].geo.geometry.triangles.pNext = &builds[i].omm;
            }
            infos[i] = builds[i].info, ranges[i] = &builds[i].range;
            if (!builds[i].b) continue;   // (a skinned draw's: counted with the skinning)
            Blas& b = *builds[i].b;
            if (b.built) b.rebuilds++, S.st_rebuilt++;
            else S.st_built++;
            b.built = frame, b.gen = gen;
        }
        full_barrier(cmd, "barrier (rt scene: before the bottom levels)");   // (the mirrors' syncs, the game's own writes of its buffers)
        gpu_time::Span blas_span(cmd, "rt scene: bottom levels built");
        const auto b0 = std::chrono::steady_clock::now();
        checkpoint_mark(cmd, infos.size(), 'L');   // (RX_VK_CHECKPOINTS; through vk_work.h: before the boundary, as the build reads it)
        ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);   // (the build records into cmd itself, not through vk_work.h: what this thread recorded reaches cmd first)
        as_build(cmd, (uint32_t)infos.size(), infos.data(), ranges.data());
        note_other_work();   // (not a draw pass's)
        gpu_time::cpu_add("blas build (recording)", (std::chrono::steady_clock::now() - b0).count());
        S.st_tris += tris;
    }
    S.st_waiting += waiting;
    S.st_notes += S.notes.size();
    for (int i = 0; i < R_COUNT; i++) S.st_reasons[i] += S.reasons[i];
    if (instances.empty()) return VK_NULL_HANDLE;

    // (the instances: written into their buffer in the command buffer's own order, so no frame in flight reads another's)
    const uint32_t count = (uint32_t)instances.size();
    if (count > S.instances_capacity) {
        if (S.instances) {
            const VkBuffer b = S.instances;
            const VmaAllocation m = S.instances_memory;
            later(S, [b, m] { destroy_buffer(b, m); });
        }
        const uint32_t cap = std::max<uint32_t>(1024, count + count / 2);
        if (!create_device_buffer((uint64_t)cap * sizeof(VkAccelerationStructureInstanceKHR),
                                  VK_BUFFER_USAGE_ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_BIT_KHR | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
                                      VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                                  S.instances, S.instances_memory))
            return S.instances = VK_NULL_HANDLE, S.instances_capacity = 0, VK_NULL_HANDLE;
        S.instances_address = address_of(S.instances), S.instances_capacity = cap;
    }
    VkAccelerationStructureGeometryKHR tg{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_KHR};
    tg.geometryType = VK_GEOMETRY_TYPE_INSTANCES_KHR;
    tg.geometry.instances.sType = VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_GEOMETRY_INSTANCES_DATA_KHR;
    tg.geometry.instances.data.deviceAddress = S.instances_address;
    VkAccelerationStructureBuildGeometryInfoKHR ti{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_GEOMETRY_INFO_KHR};
    ti.type = VK_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL_KHR;
    ti.flags = VK_BUILD_ACCELERATION_STRUCTURE_PREFER_FAST_TRACE_BIT_KHR;
    ti.mode = VK_BUILD_ACCELERATION_STRUCTURE_MODE_BUILD_KHR;
    ti.geometryCount = 1, ti.pGeometries = &tg;
    if (S.instances_capacity != S.tlas_capacity || !S.tlas) {
        VkAccelerationStructureBuildSizesInfoKHR sz{VK_STRUCTURE_TYPE_ACCELERATION_STRUCTURE_BUILD_SIZES_INFO_KHR};
        as_sizes(dev.device, VK_ACCELERATION_STRUCTURE_BUILD_TYPE_DEVICE_KHR, &ti, &S.instances_capacity, &sz);
        if (S.tlas) {
            const VkAccelerationStructureKHR as = S.tlas;
            const VkBuffer b = S.tlas_buffer;
            const VmaAllocation m = S.tlas_memory;
            later(S, [as, b, m] {
                as_destroy(dev.device, as, nullptr);
                destroy_buffer(b, m);
            });
            S.tlas = VK_NULL_HANDLE;
        }
        S.tlas_built = false;   // (the new one holds nothing yet)
        if (sz.buildScratchSize > S.scratch_bytes ||
            !make_as(VK_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL_KHR, sz.accelerationStructureSize, S.tlas, S.tlas_buffer, S.tlas_memory, nullptr))
            return S.tlas = VK_NULL_HANDLE, S.tlas_capacity = 0, VK_NULL_HANDLE;
        S.tlas_capacity = S.instances_capacity, S.tlas_bytes = sz.accelerationStructureSize, S.tlas_scratch = sz.buildScratchSize;
    }
    // (the top level of the frame before stands when nothing in it can have changed: the same instances byte for byte, no bottom
    // level built or built again (its bounds are in the top level's tree), none let go, no job that writes geometry: a paused or
    // still scene. RX_VK_RT_TLAS_REUSE=0 builds it every frame)
    static std::vector<VkAccelerationStructureInstanceKHR> previous;   // (the instances of the build S.tlas holds; under S.mu)
    static uint64_t previous_epoch = 0;
    static const bool reuse_on = env_int("RX_VK_RT_TLAS_REUSE", 1) != 0;
    const bool reuse = reuse_on && builds.empty() && micromaps.empty() && skin_jobs.empty() && terrain_jobs.empty() && cut_jobs.empty() &&
                       !S.log_frame && S.tlas_built && previous_epoch == S.blas_epoch && previous.size() == count &&
                       !std::memcmp(previous.data(), instances.data(), (size_t)count * sizeof instances[0]);
    gpu_time::Span top_span(cmd, reuse ? "rt scene: top level (kept)" : "rt scene: top level");
    if (reuse) {
        hit::flush(cmd, count);
        full_barrier(cmd, "barrier (rt scene: the top level kept)");   // (the instances' table written, as it was)
        S.tlas_ok = true, S.tlas_count = count;
        S.frames++, S.st_frames++, S.st_instances += count, S.st_tlas_kept++;
        return S.tlas;
    }
    for (uint32_t at = 0; at < count; at += 1024) {   // (65536 bytes an update at most)
        const uint32_t n = std::min<uint32_t>(1024, count - at);
        vkCmdUpdateBuffer(cmd, S.instances, (uint64_t)at * sizeof instances[0], (uint64_t)n * sizeof instances[0], &instances[at]);
    }
    hit::flush(cmd, count);   // (the cut-outs' bits made, and the instances' table written, as the instances were)
    full_barrier(cmd, "barrier (rt scene: before the top level)");   // (the bottom levels built, the instances written; the scratch free again)
    ti.dstAccelerationStructure = S.tlas;
    ti.scratchData.deviceAddress = S.scratch_address;
    VkAccelerationStructureBuildRangeInfoKHR tr{};
    tr.primitiveCount = count;
    const VkAccelerationStructureBuildRangeInfoKHR* trp = &tr;
    checkpoint_mark(cmd, count, 'T');   // (RX_VK_CHECKPOINTS; through vk_work.h: before the boundary, as the build reads it)
    ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);   // (the build records into cmd itself, not through vk_work.h: what this thread recorded reaches cmd first)
    as_build(cmd, 1, &ti, &trp);
    note_other_work();   // (not a draw pass's)
    full_barrier(cmd, "barrier (rt scene: the top level built)");
    previous.swap(instances), previous_epoch = S.blas_epoch, S.tlas_built = true;   // (instances: emptied at the next frame's start)
    S.tlas_ok = true, S.tlas_count = count;
    S.frames++, S.st_frames++, S.st_instances += count;
    if (S.frames == 1)
        logf("vk: rt scene: the first top level: %u instances of %zu draws noted (%zu bottom levels built in it, %llu waiting), the scene "
             "%ux%u, the camera at %.2f %.2f %.2f",
             count, S.notes.size(), builds.size(), (unsigned long long)waiting, S.cam.width, S.cam.height, S.cam.eye[0], S.cam.eye[1],
             S.cam.eye[2]);
    return S.tlas;
}

// ---- the debug picture --------------------------------------------------------------------------------------------------
bool scene_xfb_wanted(const Program& p) {
    if (!xfb_wanted) return false;
    xfb_wanted = false;
    State& M = st();
    std::lock_guard mk(M.mu);
    // (asked for by this program's note: a draw left out between its note and its record leaves the asking behind)
    if (xfb_pending.on && xfb_pending.pk == mix(p.key, xfb_pending.leaf ? 0x1eaf1eafull : 0xfeedbacc0ull)) return true;
    xfb_pending = {};
    return false;
}

void scene_program_translated(const Program& p, const std::vector<std::vector<uint32_t>>& spirv) {
    // (longshot, #1449: a mesh program the mesh capture lists keeps its task and mesh stages: vk_temporal.h)
    if (p.mesh && !p.fallback && spirv.size() == p.stages.size()) temporal_meshcap_translated(p.key, p.variant, spirv);
    if (!xfb_ok || p.mesh || p.fallback || p.compute || spirv.size() != p.stages.size()) return;
    // (called for every translated program, with ray tracing off too: then only the motion capture's programs are kept)
    const bool tracing = on(), listed = temporal_capture_program(p.key);
    if (!tracing && !listed) return;
    for (size_t k = 0; k < p.stages.size(); k++) {
        const Stage& stage = p.stages[k];
        // (the family xfb_note takes: a vertex stage with the particles' camera block; and (longshot, #1449) the programs the
        // temporal chain's motion capture lists: a program translated in this run is not in the program cache's file, so
        // without its stage kept here its capture never had a module)
        if (stage.nvn_stage != 0) continue;
        const bool particles = tracing && (stage.info.constant_buffer_mask & (1u << 13)) && stage.info.constant_buffer_used_sizes[13] >= 192;
        if (!particles && !listed) continue;
        constexpr size_t kXfbFresh = 512;
        State& S = st();
        std::lock_guard lk(S.xfb_mu);
        const uint64_t id = mix(p.key, p.variant);
        if (S.xfb_fresh.emplace(id, spirv[k]).second) S.xfb_fresh_order.push_back(id);
        while (S.xfb_fresh_order.size() > kXfbFresh) S.xfb_fresh.erase(S.xfb_fresh_order.front()), S.xfb_fresh_order.pop_front();
        return;
    }
}

VkShaderModule scene_xfb_module(const Program& p) { return scene_xfb_module_of(p.key, p.variant); }

VkShaderModule scene_xfb_module_of(uint64_t key, uint64_t variant, int extra) {
    State& S = st();
    // (longshot, #1449: an extra capture of the program has an entry of its own, its base the program's id)
    const uint64_t base = mix(key, variant), id = extra ? mix(base, 0xf10f0000ull + (uint64_t)extra) : base;
    const uint64_t frame = texture_frame_no();
    std::lock_guard lk(S.xfb_mu);
    State::XfbModule& m = S.xfb_modules[id];
    m.used = frame;
    if (extra) m.base = base, m.extra = (uint8_t)extra;
    if (m.done) return m.module;
    if (const auto fresh = S.xfb_fresh.find(base); fresh != S.xfb_fresh.end()) {   // (translated in this run: made here, at once)
        // (copied, not taken: the program's other captures may ask for the same stage. The fresh list's bound lets it go)
        std::vector<uint32_t> spv = fresh->second;
        if (xfb_patch(spv, extra)) {
            VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
            mi.codeSize = spv.size() * 4, mi.pCode = spv.data();
            if (vkCreateShaderModule(dev.device, &mi, nullptr, &m.module) == VK_SUCCESS) {
                m.done = true;
                static std::atomic<int> told{0};
                if (told++ < 24)
                    logf("vk: rt scene: a capturing vertex stage made from the SPIR-V in memory (program id %016llx, translated in this run)",
                         (unsigned long long)id);
                return m.module;
            }
        }
        m.module = VK_NULL_HANDLE, m.done = true;   // (not patchable or refused: settled, as xfb_scan settles it)
        return VK_NULL_HANDLE;
    }
    if (m.retry && frame >= m.retry) m.retry = 0;
    if (!m.retry && !S.xfb_scanning) S.xfb_scanning = true, xfb_scan(S);
    return VK_NULL_HANDLE;
}

void scene_xfb_drop() {
    State& M = st();
    std::lock_guard mk(M.mu);
    // (its draw's number taken all the same; a caster of a cascade the top level lacks this time: counted with those left out)
    if (xfb_pending.on) M.mesh_nth[xfb_pending.pk]++, M.st_xfb_dropped++, M.st_cascade_left[R_CAPTURE] += xfb_pending.leaf ? 0 : 1;
    xfb_pending = {};
}

bool scene_xfb_begin(VkCommandBuffer cmd) {
    State& M = st();
    std::lock_guard mk(M.mu);
    State::XfbPending& x = xfb_pending;
    const uint64_t bytes = (32 + (uint64_t)x.corners * 16 + 63) & ~63ull;
    if (!x.on || !M.xfb || M.xfb_used + bytes > M.xfb_bytes) return false;
    x.at = M.xfb_used, x.begun = true;
    M.xfb_used += bytes;
    const VkDeviceSize offset = x.at + 32, size = (VkDeviceSize)x.corners * 16;
    xfb_capture_begin(cmd, M.xfb, offset, size);
    return true;
}

bool xfb_available() { return xfb_ok; }

// (longshot, #1449) the calls around a captured draw: the scene's captures above, and the temporal chain's motion capture into
// its own buffer, the pass left open. They go through vk_work.h, as the pass's begin, the capture pipeline's bind and the draw
// do: with RX_VK_RECORDER=thread the recorder makes them all in this order. Made straight into cmd they reached it ahead of
// those packets, outside the pass, from this thread while the recorder thread used its pool: the device was lost in the
// Market, VUID-vkCmdBeginTransformFeedbackEXT-None-04128 and -renderpass
void xfb_capture_begin(VkCommandBuffer cmd, VkBuffer buffer, VkDeviceSize offset, VkDeviceSize size) {
    vkCmdBindTransformFeedbackBuffersEXT(cmd, 0, 1, &buffer, &offset, &size);
    vkCmdBeginTransformFeedbackEXT(cmd, 0, 0, nullptr, nullptr);
}

void xfb_capture_end(VkCommandBuffer cmd) {
    vkCmdEndTransformFeedbackEXT(cmd, 0, 0, nullptr, nullptr);
}

void scene_xfb_end(VkCommandBuffer cmd) {
    xfb_capture_end(cmd);
    State& M = st();
    std::lock_guard mk(M.mu);
    const State::XfbPending x = xfb_pending;
    xfb_pending = {};
    if (!x.on || !x.begun) return;
    const uint64_t key = mix(x.pk, M.mesh_nth[x.pk]++);
    MeshEntry& e = M.meshes[key];
    e.cascade = !x.leaf, e.ccw = x.ccw, e.program = x.pk, e.xfb = true, e.leaf = x.leaf, e.leaf_cut = x.leaf_cut;
    if (!e.slot && !(e.slot = M.mesh_slots.take(texture_frame_no()))) return void(M.meshes.erase(key));   // (every slot taken: not kept)
    e.noted = texture_frame_no();
    // (the corners it is sized for: the draw's own count, by steps, so a few particles more or less keep the bottom level's room)
    const uint32_t want = (x.corners + 3 * 256 - 1) / (3 * 256) * (3 * 256);
    if (want > e.cap || want * 2 < e.cap || e.cards) {
        drop_blas(M, e.b);
        drop_micromap(M, e);
        e.cap = want, e.cards = false;
    }
    const uint64_t bytes = ((uint64_t)e.cap * 12 + 15) & ~15ull;
    MeshPush mp{};
    mp.most_edge = mesh_edge();
    // (a falling leaf's triangles: into the leaves' arena, for the next frame's top level)
    if (x.leaf ? M.leaf_arena_used + bytes > M.leaf_arena_bytes : M.mesh_arena_used + bytes > M.mesh_arena_bytes) return;
    if (!invert4(x.vp, mp.inv_vp)) return;
    if (M.log_frame) {   // (the draw's first triangle as last read back: its clip positions, and where they are in the world)
        invalidate_mapped(M.mesh_counts_memory, kMeshSlots * kMeshSlotWords * 4);
        const uint32_t* slot = M.mesh_counts_map + (size_t)e.slot * kMeshSlotWords;
        char line[700];
        int n = snprintf(line, sizeof line, "vk: rt scene log: captured %016llx: %u corners now, %u read back;", (unsigned long long)x.pk, x.corners, slot[0]);
        for (uint32_t c = 0; c < 3; c++) {
            float q[4];
            std::memcpy(q, &slot[1 + c * 40], 16);
            q[2] = 2.0f * q[2] - q[3];
            float w[4];
            for (int r = 0; r < 4; r++) w[r] = mp.inv_vp[r * 4] * q[0] + mp.inv_vp[r * 4 + 1] * q[1] + mp.inv_vp[r * 4 + 2] * q[2] + mp.inv_vp[r * 4 + 3] * q[3];
            n += snprintf(line + n, sizeof line - n, " clip %.3f %.3f %.3f %.3f -> world %.2f %.2f %.2f |", q[0], q[1], q[2], q[3], w[0] / w[3], w[1] / w[3], w[2] / w[3]);
        }
        logf("%s", line);
    }
    mp.records = M.xfb_address + x.at, mp.result = x.leaf ? M.leaf_arena_address + M.leaf_arena_used : M.mesh_arena_address + M.mesh_arena_used;
    mp.count = M.mesh_counts_address + (uint64_t)e.slot * kMeshSlotWords * 4;
    mp.words = 4, mp.cap = e.cap, mp.pos = 0, mp.header = 8 | 0x80000000u | (x.leaf ? 0x10000000u : 0u);   // (no validity word; the depth as Vulkan's; bit 28: a leaf's, its triangles' edges 2 m at most)
    end_pass(cmd);
    vkCmdFillBuffer(cmd, M.xfb, x.at, 4, x.corners);   // (the header's count)
    full_barrier(cmd, "barrier (rt scene: before a captured draw's positions are read)");
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, M.mesh);
    vkCmdPushConstants(cmd, M.mesh_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof mp, &mp);
    checkpoint_mark(cmd, x.pk, 'X');   // (RX_VK_CHECKPOINTS: named in a lost device's report, by the draw's key)
    vkCmdDispatch(cmd, (e.cap + 63) / 64, 1, 1);
    full_barrier(cmd, "barrier (rt scene: a captured draw's triangles written)");
    descriptors_disturbed();
    if (x.leaf) {
        MeshDraw md{mix(x.pk, M.mesh_nth[x.pk] - 1), 0, e.cap, false, 0};
        md.vertices = M.leaf_arena_address + M.leaf_arena_used;
        M.leaf_late.push_back(md);
        M.leaf_arena_used += bytes;
        M.st_xfb++;
        return;
    }
    MeshDraw md{mix(x.pk, M.mesh_nth[x.pk] - 1), M.mesh_arena_used, e.cap, false, 0};
    M.mesh_draws.push_back(md);
    M.mesh_arena_used += bytes;
    M.st_mesh++, M.st_mesh_cascade++, M.st_xfb++, M.st_mesh_tris += x.corners / 3, M.st_mesh_cap += e.cap / 3;
}

bool scene_mesh_capture_wanted() {
    const bool w = native_wanted;
    native_wanted = false;
    return w;
}

void scene_mesh_drop() {
    if (!scene_supported()) return;
    State& M = st();
    std::lock_guard mk(M.mu);
    M.mesh_pending = false;
    if (M.native_pending) M.mesh_nth[M.native_pk]++, M.native_pending = false, M.st_native_dropped++;   // (its draw's number taken all the same)
}

void scene_fallback_recorded(VkCommandBuffer cmd, const Program& p) {
    if (!scene_supported()) return;
    State& M = st();
    std::lock_guard mk(M.mu);
    if (M.mesh_pending && M.frame == texture_frame_no()) capture_mesh(M, cmd, p);
    M.mesh_pending = false;
}

void scene_after_draw(VkCommandBuffer cmd, const NvnState&, const Program& p, const DrawArgs& d, const DrawTargets& at) {
    if (d.mesh && p.fallback && scene_supported()) {
        // (captured when its records were written, scene_fallback_recorded. Still asked for here: the fallback did not run, and
        // the records buffer is another draw's (it was read as this draw's before): nothing captured, its draw's number taken
        // all the same, so the frame's later draws of the program keep their entries)
        State& M = st();
        std::lock_guard mk(M.mu);
        if (M.mesh_pending && M.frame == texture_frame_no()) {
            M.native_pending = false;
            if (M.mesh_static) M.static_mesh_nth[mix(p.key, 0x57a71c57ull)]++;
            else M.mesh_nth[M.mesh_cascade ? cascade_pk(p.key, M.mesh_which) : p.key]++;
        }
        M.mesh_pending = false;
    }
    const int dm = debug_mode();
    if (!dm || !program_is_world_composite(p.key) || !scene_supported()) return;   // (the world's lighting composite: the opaque scene is whole)
    State& S = st();
    std::lock_guard lk(S.mu);
    Texture* color = at.n > 0 ? at.color[0] : nullptr;
    const SceneFormat cf = color ? scene_format(color->format) : kSceneNone;
    if (!color || S.frame != texture_frame_no() || !S.cam.valid || !S.depth || at.width != S.cam.width || at.height != S.cam.height ||
        cf == kSceneNone || !(color->usage & VK_IMAGE_USAGE_STORAGE_BIT) || !make_debug(S, cf))
        return;
    const VkAccelerationStructureKHR tlas = scene_tlas(cmd);
    if (!tlas || dm == 100 || !S.materials) return;   // ("build": the structure alone, for its cost)
    // (the camera read here from the scene's own draws, as each draw reads its block (ub_read: the stream's uniform updates
    // over guest memory), not the mask part's rt::view(): that one, taken with memory_read_as_submitted, was not this frame's
    // camera, and 13% of the rays stopped short of the ground)
    const View& v = view();
    const VkImageView dv = view_of(S, S.depth, S.depth_level, S.depth_layer);
    const VkImageView cv = view_of(S, color, at.color_level[0], at.color_layer[0]);
    struct {
        float inv_vp[16], eye[4];
        int32_t size[2], mode;
        float t_max, gain, tol;
        uint32_t mask, point;
        float sun[4];
    } pc{};
    static_assert(sizeof pc == 128, "rt_scene_debug.comp's push constants");
    if (v.sun_known) std::memcpy(pc.sun, v.sun, 12), pc.sun[3] = 1.0f;
    // (the point (x, y of the picture, 0 to 1) whose hit or cover the log names: 0.5, 0.85)
    pc.point = (uint32_t)(0.5f * 65535.0f) | (uint32_t)(0.85f * 65535.0f) << 16;
    if (!dv || !cv) return;
    if (invert4(S.cam.vp, pc.inv_vp)) std::memcpy(pc.eye, S.cam.eye, 12);
    else return;
    pc.size[0] = (int32_t)at.width, pc.size[1] = (int32_t)at.height, pc.mode = dm - 1;
    pc.t_max = 100000.0f, pc.gain = 1.0f, pc.tol = 0.005f;
    pc.mask = 0xff;   // (every instance)
    end_pass(cmd);
    GprofSpan gp(cmd, "rt scene: the debug picture");
    VkWriteDescriptorSetAccelerationStructureKHR wa{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET_ACCELERATION_STRUCTURE_KHR};
    wa.accelerationStructureCount = 1, wa.pAccelerationStructures = &tlas;
    const VkDescriptorImageInfo di{S.point, dv, VK_IMAGE_LAYOUT_GENERAL}, ci{VK_NULL_HANDLE, cv, VK_IMAGE_LAYOUT_GENERAL};
    const VkDescriptorBufferInfo bi{S.counters, 0, 64}, mi{S.materials, 0, (uint64_t)kMaterials * 32};
    const VkDescriptorBufferInfo ai[2] = {{hit::table(), 0, VK_WHOLE_SIZE}, {hit::bits(), 0, VK_WHOLE_SIZE}};
    VkWriteDescriptorSet w[7]{};
    for (uint32_t i = 0; i < 7; i++) w[i].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, w[i].dstBinding = i, w[i].descriptorCount = 1;
    w[4].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[4].pBufferInfo = &mi;
    w[0].descriptorType = VK_DESCRIPTOR_TYPE_ACCELERATION_STRUCTURE_KHR, w[0].pNext = &wa;
    w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[1].pImageInfo = &di;
    w[2].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, w[2].pImageInfo = &ci;
    w[3].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[3].pBufferInfo = &bi;
    w[5].descriptorType = w[6].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[5].pBufferInfo = &ai[0], w[6].pBufferInfo = &ai[1];
    full_barrier(cmd, "barrier (rt scene: before the debug picture)");   // (the scene's colour and depth, drawn before)
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.debug[cf]);
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, S.debug_layout, 0, scene_alpha() ? 7 : 5, w);
    descriptors_disturbed();   // (the next dispatch pushes all of its own again)
    vkCmdPushConstants(cmd, S.debug_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
    rt_mark(cmd, "rt scene: the debug picture");
    vkCmdDispatch(cmd, (at.width + 7) / 8, (at.height + 7) / 8, 1);
    full_barrier(cmd, "barrier (rt scene: the debug picture drawn)");
    if (S.debug_frames++ == 0)
        logf("vk: rt scene: the debug picture over #%u %ux%u (depth #%u), %u instances, the view read from the scene's draws", color->id, at.width,
             at.height, S.depth->id, S.tlas_count);
}

// ---- the frame's end ----------------------------------------------------------------------------------------------------
/// What no frame asked for in `keep` frames goes (S.mu held, every 64 presents), as the bottom levels do: the terrain's strips,
/// the materials by geometry, the glows' falloffs, the leaves' cuts, the capture's vertex modules (twice as long: vk_draw.cpp's
/// rt_xfb_pipeline lets its pipelines go first, so a module's handle is not made again while a pipeline is keyed by it), and the
/// skinned objects' keys of skins let go
void prune_caches(State& S, uint64_t now, uint64_t keep) {
    for (auto it = S.strips.begin(); it != S.strips.end();) {
        if (now - it->second.used <= keep) {
            ++it;
            continue;
        }
        if (it->second.buffer) {
            const VkBuffer buffer = it->second.buffer;
            const VmaAllocation memory = it->second.memory;
            later(S, [buffer, memory] { destroy_buffer(buffer, memory); });
        }
        it = S.strips.erase(it);
    }
    for (auto it = S.geo_material.begin(); it != S.geo_material.end();)
        it = now - it->second.used > keep ? S.geo_material.erase(it) : std::next(it);
    for (auto it = S.glow_falloff.begin(); it != S.glow_falloff.end();)
        it = now - it->second.used > keep ? S.glow_falloff.erase(it) : std::next(it);
    for (auto it = S.leaf_cuts.begin(); it != S.leaf_cuts.end();) {
        State::LeafCut& lc = it->second;
        if (now - lc.used <= keep) {
            ++it;
            continue;
        }
        const VkMicromapEXT mm = lc.mm;
        const VkBuffer buffer = lc.buffer, index = lc.index;
        const VmaAllocation memory = lc.memory, index_memory = lc.index_memory;
        if (mm || buffer || index)
            later(S, [mm, buffer, memory, index, index_memory] {
                if (mm) mm_destroy(dev.device, mm, nullptr);
                if (buffer) destroy_buffer(buffer, memory);
                if (index) destroy_buffer(index, index_memory);
            });
        it = S.leaf_cuts.erase(it);
    }
    {
        std::lock_guard xl(S.xfb_mu);
        for (auto it = S.xfb_modules.begin(); it != S.xfb_modules.end();) {
            if (now - it->second.used <= 2 * keep) {
                ++it;
                continue;
            }
            if (it->second.module) vkDestroyShaderModule(dev.device, it->second.module, nullptr);
            it = S.xfb_modules.erase(it);
        }
    }
    for (auto it = S.skin_keys.begin(); it != S.skin_keys.end();) {
        auto& keys = it->second;
        for (size_t i = 0; i < keys.size();)
            if (!S.skins.count(keys[i])) keys[i] = keys.back(), keys.pop_back();
            else i++;
        it = keys.empty() ? S.skin_keys.erase(it) : std::next(it);
    }
}

// Every present with all the rows off (vk_replay.cpp): after kIdleFrames of them the bottom levels, the top level, its instances and the
// build scratch are let go (a game left with the rows off kept them for good: up to the bottom levels' budget, a quarter of the video
// memory). Turning a row on builds them again within the frame's budget (the scene's notes come back with the draws)
void scene_idle() {
    // (nothing was ever made: no lock, no sweep and no line each present for a player who never turned a row on)
    if (!scene_supported() || !ever_on.load(std::memory_order_relaxed)) return;
    constexpr uint64_t kIdleFrames = 900;   // (about ten seconds: a row toggled in the menu and back finds its structures)
    State& S = st();
    std::lock_guard lk(S.mu);
    free_dead(S);
    if (S.idle_freed && S.dead.empty()) ever_on.store(false, std::memory_order_relaxed);   // (all let go: nothing more to sweep)
    if (S.idle_freed || ++S.idle_frames < kIdleFrames) return;
    S.idle_freed = true;
    const uint64_t now = texture_frame_no();
    const uint64_t before = S.blas_bytes + S.tlas_bytes;
    prune_caches(S, now, 300);
    for (auto& kv : S.blas) drop_blas(S, kv.second);
    S.blas.clear(), S.blas_epoch++;
    for (auto& kv : S.skins) drop_blas(S, kv.second);
    S.skins.clear();
    for (auto it = S.meshes.begin(); it != S.meshes.end();) {   // (as scene_present lets them go: the static shadow map's pooled ones keep their entry)
        MeshEntry& e = it->second;
        if (e.pooled) {
            if (e.b.as) drop_blas(S, e.b), drop_micromap(S, e);
            ++it;
        } else {
            let_mesh_go(S, e);
            it = S.meshes.erase(it);
        }
    }
    if (S.tlas) {
        const VkAccelerationStructureKHR as = S.tlas;
        const VkBuffer b = S.tlas_buffer;
        const VmaAllocation m = S.tlas_memory;
        later(S, [as, b, m] {
            as_destroy(dev.device, as, nullptr);
            destroy_buffer(b, m);
        });
        S.tlas = VK_NULL_HANDLE, S.tlas_buffer = VK_NULL_HANDLE, S.tlas_memory = nullptr;
    }
    S.tlas_capacity = 0, S.tlas_bytes = 0, S.tlas_built = false, S.tlas_ok = false, S.tlas_frame = ~0ull;
    if (S.instances) {
        const VkBuffer b = S.instances;
        const VmaAllocation m = S.instances_memory;
        later(S, [b, m] { destroy_buffer(b, m); });
        S.instances = VK_NULL_HANDLE, S.instances_memory = nullptr, S.instances_capacity = 0, S.instances_address = 0;
    }
    if (S.scratch) {
        const VkBuffer b = S.scratch;
        const VmaAllocation m = S.scratch_memory;
        later(S, [b, m] { destroy_buffer(b, m); });
        S.scratch = VK_NULL_HANDLE, S.scratch_memory = nullptr, S.scratch_address = 0, S.scratch_bytes = 0;
    }
    logf("vk: rt scene: the rows were off for %llu frames: %llu MB of acceleration structures let go (rebuilt when a row goes on)",
         (unsigned long long)kIdleFrames, (unsigned long long)(before >> 20));
}

void scene_present() {
    if (!scene_supported()) return;
    State& S = st();
    std::lock_guard lk(S.mu);
    S.presents++;
    S.idle_frames = 0, S.idle_freed = false;
    ever_on.store(true, std::memory_order_relaxed);
    if (S.log_frame && S.frame == texture_frame_no()) {   // (the logged frame is over)
        S.log_frame = false, S.log_done = true;
        logf("vk: rt scene log: frame %llu, %zu draws taken", (unsigned long long)S.frame, S.notes.size());
    }
    free_dead(S);
    // (what no frame asked for in a while goes; over the budget, the least recently used first)
    if (S.presents % 64 == 0 && (!S.blas.empty() || !S.skins.empty() || !S.meshes.empty())) {
        constexpr uint64_t keep = 900;   // (frames an unused bottom level, and the scene's caches with it, is kept)
        static const uint64_t budget = [] {
            const uint64_t vram_mb = device_vram_bytes() >> 20;
            const uint64_t mb = static_cast<uint64_t>(std::clamp(env_int("RX_VK_RT_BLAS_MB", static_cast<int>(rt::default_blas_mb(vram_mb))), 16, 16384));
            logf("vk: rt scene: bottom levels kept under %llu MB (the card's %llu MB of video memory; RX_VK_RT_BLAS_MB sets it)",
                 static_cast<unsigned long long>(mb), static_cast<unsigned long long>(vram_mb));
            return mb << 20;
        }();
        const uint64_t now = texture_frame_no();
        prune_caches(S, now, keep);
        for (auto it = S.blas.begin(); it != S.blas.end();) {
            if (now - it->second.used > keep) {
                drop_blas(S, it->second);
                it = S.blas.erase(it);
                S.blas_epoch++;
                S.st_evicted++;
            } else {
                ++it;
            }
        }
        for (auto it = S.skins.begin(); it != S.skins.end();) {   // (a character gone from the view: its own goes sooner)
            if (now - it->second.used > 120) {
                drop_blas(S, it->second);
                it = S.skins.erase(it);
            } else {
                ++it;
            }
        }
        // (a mesh draw no frame took or placed in a while: its entry and count slot go too, a static shadow map's own only
        // its bottom level, kept by the batch until let_statics_go)
        for (auto it = S.meshes.begin(); it != S.meshes.end();) {
            MeshEntry& e = it->second;
            if (now - std::max(e.b.used, e.noted) <= 120) {
                ++it;
            } else if (e.pooled) {
                if (e.b.as) drop_blas(S, e.b), drop_micromap(S, e);
                ++it;
            } else {
                let_mesh_go(S, e);
                it = S.meshes.erase(it);
            }
        }
        if (S.blas_bytes > budget) {
            std::vector<std::pair<uint64_t, const Geo*>> by_age;
            for (auto& kv : S.blas)
                if (kv.second.as && now - kv.second.used > 2) by_age.push_back({kv.second.used, &kv.first});
            std::sort(by_age.begin(), by_age.end());
            for (const auto& [used, geo] : by_age) {
                if (S.blas_bytes <= budget) break;
                const Geo g = *geo;
                drop_blas(S, S.blas[g]);
                S.blas.erase(g);
                S.blas_epoch++;
                S.st_evicted++;
            }
        }
    }
    if (debug_mode() && S.presents % 120 == 0) debug_counters_log(S);
    if (S.presents % 600 == 0 && S.st_frames) {
        const double f = (double)S.st_frames;
        char left[400] = "";
        int n = 0;
        for (int i = 1; i < R_COUNT && n < 360; i++)
            if (S.st_reasons[i]) n += snprintf(left + n, sizeof left - n, "%s%s %.1f", n ? ", " : "", reason_names[i], S.st_reasons[i] / f);
        logf("vk: rt scene: %zu bottom levels and %zu skinned or terrain ones (%llu MB in all; %llu built, %llu built again, %llu let go "
             "since the last line), the top level %u KB; a frame: %.1f instances (%.1f opaque, %.1f cutout, %.1f skinned; %.1f only in the "
             "sun's cascades; %.1f carried from the frame before) of %.1f draws "
             "taken, %.0f triangles built, %.1f skinned draws "
             "(%.0f triangles) skinned and built, %.1f terrain patches (%.0f triangles) placed and built, %.1f builds waiting, %.3f "
             "ms CPU in the top level and %.3f in the draws' notes; %u materials (a frame: %.1f lit draws asked, %.1f known, %.1f "
             "without textures, %.1f held off, %.1f looked up; %llu means asked, %llu taken); mesh draws: %.1f captured a frame (%.1f of them a cascade's; %.1f kept from a frame before; %.1f drawn natively run through their fallback, %.1f not run; %.1f captured by transform feedback, %.1f not), %.0f "
             "triangles in room for %.0f, %.1f in the top level, %.1f cut by a micromap; cutouts: %.1f cut by a micromap a frame, %llu "
             "micromaps built, %llu terrain patches' holes; left out: %s",
             S.blas.size(), S.skins.size(), (unsigned long long)(S.blas_bytes >> 20), (unsigned long long)S.st_built,
             (unsigned long long)S.st_rebuilt, (unsigned long long)S.st_evicted, (unsigned)(S.tlas_bytes >> 10), S.st_instances / f,
             S.st_masks[0] / f, S.st_masks[1] / f, S.st_masks[2] / f, S.st_offview / f, S.st_carried / f, S.st_reasons[R_TAKEN] / f, S.st_tris / f, S.st_skins / f, S.st_skin_tris / f, S.st_terrain / f, S.st_terrain_tris / f,
             S.st_waiting / f, S.st_ns / 1e6 / f, S.st_note_frames ? S.st_note_ns / 1e6 / (double)S.st_note_frames : 0.0, S.materials_next - 1,
             S.st_mat[0] / f, S.st_mat[1] / f, S.st_mat[2] / f, S.st_mat[3] / f, S.st_mat[4] / f, (unsigned long long)S.st_mat[5],
             (unsigned long long)S.st_mat[6], S.st_mesh / f, S.st_mesh_cascade / f, S.st_mesh_kept / f, S.st_native_asked / f, S.st_native_dropped / f, S.st_xfb / f, S.st_xfb_dropped / f, S.st_mesh_tris / f, S.st_mesh_cap / f, S.st_foliage / f, S.st_cards / f,
             S.st_cut / f, (unsigned long long)S.st_cut_built, (unsigned long long)S.st_holes, *left ? left : "nothing");
        if (log_on()) logf("vk: rt scene: the top level of the frame before stood in %.1f %% of the frames (RX_VK_RT_TLAS_REUSE=0 builds it every frame)", 100.0 * S.st_tlas_kept / f);
        S.st_tlas_kept = 0;
        if (S.st_leaves) logf("vk: rt scene: falling leaves: %.1f draws a frame captured for the sun's rays", S.st_leaves / f);
        S.st_leaves = 0;
        if (S.st_skins)
            logf("vk: rt scene: skinned bottom levels: %.1f a frame refitted of %.1f skinned (RX_VK_RT_REFIT=0 builds each in full)",
                 S.st_refits / f, S.st_skins / f);
        S.st_refits = 0;
        S.st_frames = S.st_notes = S.st_instances = S.st_built = S.st_rebuilt = S.st_evicted = S.st_waiting = S.st_tris = 0;
        S.st_skins = S.st_skin_tris = S.st_terrain = S.st_terrain_tris = 0;
        std::memset(S.st_masks, 0, sizeof S.st_masks);
        S.st_offview = S.st_carried = 0;
        std::memset(S.st_mat, 0, sizeof S.st_mat);
        S.st_mesh = S.st_mesh_tris = S.st_mesh_cap = S.st_foliage = S.st_cards = S.st_cut = S.st_cut_built = S.st_mesh_kept = S.st_mesh_cascade = S.st_holes = 0;
        S.st_native_asked = S.st_native_dropped = S.st_xfb = S.st_xfb_dropped = 0;
        S.st_ns = S.st_note_ns = 0, S.st_note_frames = 0;
        {
            char casc[400] = "";
            int cn = 0;
            for (int i = 1; i < R_COUNT; i++)
                if (S.st_cascade_left[i]) cn += snprintf(casc + cn, sizeof casc - cn, "%s%s %.1f", cn ? ", " : "", reason_names[i], S.st_cascade_left[i] / f);
            logf("vk: rt scene: a frame, draws of the sun's cascades left out: %s; %.1f instances kept from when the camera drew them (%llu let go: in the view and not drawn), "
                 "%.1f skinned objects out of view; %zu casters of the static shadow map kept",
                 *casc ? casc : "none", S.st_remembered / f, (unsigned long long)S.st_remembered_unseen, S.st_skin_kept / f, S.statics.size());
            if (S.static_draws) {
                char left[400] = "";
                int ln = 0;
                size_t terrain = 0;
                for (const Note& x : S.statics) terrain += x.terrain;
                for (int i = 0; i < R_COUNT; i++)
                    if (S.static_left[i]) ln += snprintf(left + ln, sizeof left - ln, "%s%s %llu", ln ? ", " : "", reason_names[i], (unsigned long long)S.static_left[i]);
                size_t mesh_built = 0, mesh_tris = 0;
                for (const uint64_t key : S.static_mesh_keys)
                    if (const auto it = S.meshes.find(key); it != S.meshes.end() && it->second.b.built) mesh_built++, mesh_tris += it->second.cap / 3;
                if (S.static_merge)   // (a part drawn again: no mesh draw of it captured; the pool's are the area's first batch's)
                    logf("vk: rt scene: the static shadow map's last batch, drawn again in part: %llu draws (%llu mesh draws, not captured "
                         "again), %llu casters added; the area's: %zu mesh draws built (%zu triangles), %zu casters kept (%zu terrain "
                         "patches); by reason: %s",
                         (unsigned long long)S.static_draws, (unsigned long long)S.static_mesh, (unsigned long long)S.static_added,
                         mesh_built, mesh_tris, S.statics.size(), terrain, left);
                else
                logf("vk: rt scene: the static shadow map's last batch: %llu draws, %llu of them mesh draws (%llu asked to run their "
                     "fallback, %llu captured, %zu built: %zu triangles), %zu casters kept (%zu terrain patches); by reason: %s",
                     (unsigned long long)S.static_draws, (unsigned long long)S.static_mesh, (unsigned long long)S.static_mesh_asked,
                     (unsigned long long)S.static_mesh_done, mesh_built, mesh_tris, S.statics.size(), terrain, left);
            }
            S.st_remembered = 0, S.st_remembered_unseen = 0, S.st_skin_kept = 0;
        }
        std::memset(S.st_cascade_left, 0, sizeof S.st_cascade_left);
        std::memset(S.st_reasons, 0, sizeof S.st_reasons);
    }
}

} // namespace mkwvk::rt
