// (longshot) A temporal upscaler in place of the game's gameplay upscale network: the frame chain (vk_temporal.h), shared by the
// engines that draw with it, NVIDIA DLSS (vk_dlss.cpp), AMD FSR 4 (vk_fsr4.cpp) and Intel XeSS (vk_xess.cpp).
// The chain was NVIDIA DLSS's: the camera, the inputs pass, the actor motion and the jitter's state, here so that DLSS and
// FSR share them.
//
// The game has no temporal upscaler of its own: its scene is drawn at a lower size and a network of its own (the program
// fd029a317a9a4b94 at 3/4, another for each other share; one dispatch, cooperative matrices) scales it up, from the
// square root of the scene's tonemapped colour, into the frame's B10G11R11 picture (before the HUD). Here that dispatch is replaced:
//  - the scene's camera is taken from the draws into the scene's colour target: their vertex stage's uniform buffer 3
//    holds the target's size at 0x120, this frame's view-projection at 0x30 (row major, clip = M * position; the projection's w row ends -1, 0 at 0xa8). The largest such target in a frame is
//    the scene (reflections and half-size passes have the same layout). The scene's depth is that draw's depth target.
//  - shaders/dlss_prep.comp makes the engine's inputs at the render size: the colour as the network samples it (LDR; with
//    the game's native HDR linear light past 1, for an engine made for that: TemporalEngine::hdr), the depth, and motion
//    vectors from the depth reprojected through the two cameras. The game has no motion vectors of its own (no velocity
//    target: the scene pass draws into one B10G11R11 target, and its upscale network samples the colour alone),
//    so that is the camera's motion, and what moves by itself would ghost. The scene camera's sub-pixel jitter
//    (the hook sites jitter.view*, while an engine draws) is read back from its projection, given to the engine and taken off the motion.
//  - actor motion (actor_motion, shaders/dlss_actor.vert): the skinned draws into the scene (vk_draw.cpp's skin_check:
//    Link, the other characters, the animals, what the game animates with bones) are drawn again over that motion, each
//    vertex skinned with this frame's bones and the frame before's, so their pixels get their own motion. Their poses are
//    copied on the GPU from where the game has them into two buffers that take turns; a pixel is the draw's where its depth is
//    the scene's (within RX_VK_DLSS_ACTOR_TOL steps, default 64). What moves without bones (particles, water, foliage moved in
//    its vertex shader, mesh-shader draws) keeps the camera's motion.
//  - hidden meshes (vk_draw.cpp hidden_depth_draw, hidden_mesh.h): the game goes on drawing a skinned mesh into the
//    scene's depth after it stops showing it (Link, with the camera pushed into him), so those depth draws are left out:
//    the depth and the actor motion then have no invisible body in front of the room. RX_VK_DLSS_FADED=0: drawn.
//  - the engine scales them to the output's size; shaders/dlss_out.comp squares that back to linear colour into the
//    network's output.
//  - (longshot) NVIDIA DLAA, the scene at the output's size, runs before the game's bloom and tone map instead
//    (temporal_pre_bloom; pre_bloom.h has the frame's passes and how the place is learned): on the scene's linear colour, a
//    feature made for HDR colour with its own exposure, its picture written back into the scene. The bloom, the tone map and
//    the passes after them then take the anti-aliased scene, and the network's dispatch becomes a copy, as with the Upscaler's
//    Off at 100%. A frame with no learned place runs it at the network as before. Only with the Upscaler's DLAA before the
//    bloom row on (off by default for a run).
// Anything unexpected (no camera this frame, other sizes, the engine not there or failing) leaves the network to run, the
// reason in the log when it changes.
// Also takes the RGBA16F scene's input/output (a mod's, settings/options.h scene_rgba16f) with the supported HDR engines
// (upscaler_rows.h takes_rgba16f_scene: the engines given linear light in an HDR context). The network's perceptual
// encoding is unchanged: the HDR prep still squares it to linear, and a typed RGBA16F output pass writes it back as is.
//
// The Insert menu's Upscaler row (opts.dlss, upscaler_rows.h) chooses the engine; RX_VK_DLSS=1 / 2 (DLSS, DLAA) or
// RX_VK_FSR4=1 / 2 (FSR 4, its native anti-aliasing) or RX_VK_XESS=1 / 2 (Intel XeSS, its Native AA) over it, and =0 takes
// that engine out for the run. AMD FSR 3.1
// (vk_fsr3.cpp, the row's value 3 or RX_VK_FSR=1) is an engine of this chain too (fsr3_engine, slot 2); with
// RX_VK_FSR3_CHAIN=0 it has inputs of its own (vk_fsr3_inputs.cpp), and while it upscales so, this chain stands aside.
// The row's Off (temporal_spatial) takes the same dispatches with no engine: the network's input, stretched to its output with
// a linear filter and squared back to linear colour (shaders/dlss_out.comp, at the same size a copy). No camera, depth, motion
// or jitter, nothing kept from frame to frame: the network's cost and its anti-aliasing both gone, the cheapest picture there is.
// MAKO Scaler is the other spatial choice: the same dispatches and the same rules, its shader (shaders/mako_scale.comp) in
// the linear stretch's place, sharpening by the Sharpness row itself.
// RX_VK_DLSS_DEBUG=motion: the motion vectors shown instead of the picture (|x|, |y| over 16 px as red and green, the actors'
// in it); =alternate: every other frame the game's own upscale (a test's reference beside the engine's). (The names are
// DLSS's from before FSR came: they apply to every engine of the chain, FSR 3.1 on it too.)
#include "vk_temporal.h"
#include "jitter_tie_bias.h"   // (scene_key: the jittered scene depth for vk_draw.cpp tie_bias_wanted)
#include "upscale_route.h"   // (the FPS counter footer's record of the gameplay upscale as drawn)

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "dlss_actor.h"
#include "longshot_env.h"
#include "dlss_checks.h"
#include "dlss_math.h"
#include "dlss_turf.h"   // (longshot, #1449: the simulated turf's motion)
#include "dlss_meshcap.h"   // (longshot, #1449: the mesh capture)
#include "mesh_capture_spirv.h"
#include "hidden_mesh.h"
#include "pre_bloom.h"
#include "temporal_jitter.h"
#include "span_xfer.h"   // (SegXfer: a skinned draw's reads across a segment's cut, per piece)
#include "vk_sgsr2.h"
#include "upscaler_rows.h"
#include "vk_dlss.h"
#include "vk_dlssg.h"   // (NVIDIA DLSS Frame Generation: the chain's depth and motion are its inputs; the Upscaler row as it runs)
#include "vk_draw.h"
#include "fsr3_math.h"   // (longshot: FSR 3.1's depth constants from the projection)
#include "vk_fsr3.h"   // (fsr3_wanted: AMD FSR 3.1 upscales with inputs of its own; fsr3_engine: on this chain)
#include "vk_fsr3_inputs.h"   // (longshot: take_motion, this chain's motion for FSR 3.1's frame interpolation)
#include "vk_fsr3fi.h"        // (frames_wanted: that interpolation is asked for)
#include "framegen_route.h"   // (fg_needs_scene_inputs: single framegen scene-inputs gate)
#include "vk_framegen.h"      // (framegen_on: keep the scene camera for 3D-vs-2D frame generation gating)
#include "vk_fsr4.h"
#include "vk_rt.h"      // (longshot, #1449: the motion capture's transform feedback, xfb_capture_begin)
#include "vk_fsr4_fg.h"
#include "vk_xess.h"
#include "xess_rules.h"
#include "settings/options.h"
#include "vk_texture.h"
#include "vk_world_depth.h"   // (longshot: the mods' World roots tested against the scene's depth, temporal_world_depth)
#include "vk_world_layer.h"   // (longshot: the mods' world layer, world_layer_any and temporal_world_scene)
#include "vk_sharpen.h"       // (longshot: sharpen_depth_wanted)
#include "vk_effects.h"       // (longshot: fx_depth_wanted, the mods' screen effects that sample the scene's depth)

#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/dlss_actor_frag_spv.h"
#include "shaders/dlss_actor_vert_spv.h"
#include "shaders/dlss_capture_frag_spv.h"
#include "shaders/dlss_capture_vert_spv.h"
#include "shaders/dlss_flow_frag_spv.h"
#include "shaders/dlss_flow_vert_spv.h"
#include "shaders/dlss_scroll_frag_spv.h"
#include "shaders/dlss_scroll_vert_spv.h"
#include "shaders/dlss_meshcap_count_comp_spv.h"
#include "shaders/dlss_meshcap_frag_spv.h"
#include "shaders/dlss_meshcap_vert_spv.h"
#include "shaders/dlss_turf_frag_spv.h"
#include "shaders/dlss_turf_keys_comp_spv.h"
#include "shaders/dlss_turf_vert_spv.h"
#include "shaders/dlss_out_comp_spv.h"
#include "shaders/dlss_out_rgba_comp_spv.h"
#include "shaders/dlss_prep_comp_spv.h"
#include "shaders/dlss_prep_packed_comp_spv.h"
#include "shaders/mako_scale_comp_spv.h"
#include "shaders/mako_scale_rgba_comp_spv.h"
#include "reshade/fx_runtime.h"
#include "vk_reactive.h"
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {

namespace ur = upscaler_rows;
void checkpoint_mark(VkCommandBuffer cmd, uint64_t key, char kind);   // (vk_draw.cpp, RX_VK_CHECKPOINTS)

namespace {
int env_switch(const char* name) {   // (-1: unset)
    const char* e = getenv(name);
    return e && *e ? atoi(e) : -1;
}
}  // namespace

namespace {
int env_dlss() { static const int v = env_switch("RX_VK_DLSS"); return v; }   // (read at the first ask, as the others)
int env_fsr4() { static const int v = env_switch("RX_VK_FSR4"); return v; }
int env_xess() { static const int v = xess_rules::env_mode(getenv("RX_VK_XESS")); return v; }
}  // namespace

bool temporal_env_chosen() {
    // (only where the engine asked for runs: else a saved FSR 3.1 stays, not the game's own. DLSS before FSR 4 before XeSS,
    // as below)
    if (env_dlss() > 0) return dlss_why() == DLSS_OK;
    if (env_fsr4() > 0) return fsr4_why() == FSR_OK;
    return env_xess() > 0 && xess_why() == XESS_OK;
}

// (longshot, dev.policy.game_row_fsr3: the row's "Game's own" is FSR 3.1. The fixed shares' upscale networks are left out where
// they would run as software multiplies or networks_left_out holds (vk_shader.cpp network_left_out, vk_draw.cpp
// fixed_share_network), and without them the game's own was a typed stand-in (upscale_stub),
// each frame on its own: the 50% scene's one-pixel highlights (sun glints in the water, leaf edges) stayed single white pixels
// stretched to the output, a sparkle over the picture that the console's temporal network smooths away. FSR 3.1 runs on any
// GPU and is temporal, as the console's is. The row keeps its value: a saved "Game's own" is still that on another PC)
int temporal_row() {
    const int v = dlssg_upscaler(opts.dlss);
    if (v == ur::GAME && dev.policy.game_row_fsr3) return ur::FSR3;
    return v;
}

ActiveUpscaler temporal_active() {
    const int dlss = env_dlss(), fsr4 = env_fsr4(), xess = env_xess();
    int v = temporal_row();
    bool force_aa = false;
    if (dlss > 0) v = ur::DLSS, force_aa = dlss >= 2;
    else if (fsr4 > 0) v = ur::FSR4, force_aa = fsr4 >= 2;
    else if (xess > 0) v = ur::XESS, force_aa = xess >= 2;
    // (longshot) FSR 3.1, the row's FSR3 or RX_VK_FSR=1, is an engine of this chain (vk_fsr3.h fsr3_on_chain): its inputs are the
    // chain's, the skinned draws' motion in them. A switch above goes over the row's FSR 3.1 (fsr3_chosen asks
    // temporal_env_chosen); RX_VK_FSR=1 goes over them
    if (fsr3_on_chain() && fsr3_chosen()) return {upscaler_spec::Upscaler::Fsr3, false};
    // (with RX_VK_FSR3_CHAIN=0 FSR 3.1 upscales with its own inputs, vk_fsr3_inputs.cpp: the game's own as far as this chain is
    // concerned. Nor anything while it upscales: one upscaler at a time, and one camera jitter)
    if (v != ur::DLSS && v != ur::FSR4 && v != ur::XESS && v != ur::SGSR2) return {upscaler_spec::Upscaler::Game, false};
    if (fsr3_wanted()) return {upscaler_spec::Upscaler::Game, false};
    if (v == ur::DLSS && dlss_why() != DLSS_OK) return {upscaler_spec::Upscaler::Game, false};
    if (v == ur::FSR4 && fsr4_why() != FSR_OK) return {upscaler_spec::Upscaler::Game, false};
    if (v == ur::XESS && xess_why() != XESS_OK) return {upscaler_spec::Upscaler::Game, false};
    if (v == ur::SGSR2 && !sgsr2_supported()) return {upscaler_spec::Upscaler::Game, false};
    return {static_cast<upscaler_spec::Upscaler>(v), force_aa};
}
int temporal_mode() { return static_cast<int>(temporal_active().engine); }
bool temporal_force_native_aa() { return temporal_active().force_native_aa; }
bool effective_fixed_native_aa() {
    const ActiveUpscaler active = temporal_active();
    return upscaler_spec::spec_of(active.engine).native_aa_label != nullptr &&
           (active.force_native_aa || opts.resolution == scale_twelfth::kMaxTwelfth);
}
bool temporal_wanted() { return temporal_mode() != ur::GAME; }
bool temporal_spatial() { return (temporal_row() == ur::OFF || temporal_row() == ur::MAKO) && temporal_mode() == ur::GAME; }

namespace {
/// (longshot) DLAA before the game's bloom and tone map (temporal_pre_bloom) now, at fixed 100% DLSS (DLAA):
/// the Upscaler's DLAA before the bloom row (opts.dlss_pre_bloom, off by default for a run, gpu/vk/settings/). Read at
/// each call, the row changing at once; a change is logged
bool pre_bloom_wanted(int mode) {
    const bool asked = opts.dlss_pre_bloom != 0;
    static std::atomic<int> told{-1};
    const int now = asked ? 1 : 0;
    if (told.exchange(now, std::memory_order_relaxed) != now)
        logf("vk: upscaler: NVIDIA DLAA %s", now == 0 ? "after the game's bloom and tone map (DLAA before the bloom: off)"
                                                      : "before the game's bloom and tone map (DLAA before the bloom: on)");
    return asked && mode == ur::DLSS && effective_fixed_native_aa();
}
}  // namespace

bool temporal_hdr_input() { return pre_bloom_wanted(temporal_mode()); }

namespace {

struct Image {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    VkImageView view = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t width = 0, height = 0;
    VkImageUsageFlags usage = 0;
    TemporalImage shown() const { return {image, view, format, width, height, usage}; }
};

void stage_barrier(VkCommandBuffer cmd, VkPipelineStageFlags2 src_stage, VkAccessFlags2 src_access,
                   VkPipelineStageFlags2 dst_stage, VkAccessFlags2 dst_access) {
    VkMemoryBarrier2 b{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
    b.srcStageMask = src_stage, b.srcAccessMask = src_access;
    b.dstStageMask = dst_stage, b.dstAccessMask = dst_access;
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.memoryBarrierCount = 1, di.pMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
}

struct Camera {
    float current[16]{};      // (its view-projection)
    float projection[16]{};   // (its projection, jittered: FSR 3.1's depth constants, and DLSS Frame Generation's camera, vk_dlss.cpp dlss_fg_inputs)
    float jitter[2]{};        // (the projection's offset of the picture's centre, in clip space: the hook sites jitter.view*)
    float near_z = 0, far_z = 0, fov_y = 0;   // (its projection's, 0 when it is not a plain perspective one)
    uint32_t width = 0, height = 0;
    Texture* depth = nullptr;
    uint64_t depth_gen = 0;   // (texture_destroy_generation when taken: a depth texture destroyed since is not used)
    uint64_t frame = 0;       // (texture_frame_no when taken)
    VkFormat scene_format = VK_FORMAT_UNDEFINED;
    const Texture* color = nullptr;   // (longshot: the scene's colour target, for DLAA before the bloom: temporal_pre_bloom)
    bool valid = false;
};

struct SceneDepth {
    Texture* texture = nullptr;
    uint32_t width = 0, height = 0;
    uint64_t generation = 0, frame = 0;
};

/// An engine as the chain keeps it: started once, failed for good once
struct Engine {
    const TemporalEngine* e = nullptr;
    bool started = false, ok = false;
    std::atomic<bool> failed{false};   // (atomic: temporal_jitter_size reads it on the game's thread, without the lock)
};

struct State {
    std::mutex mu;
    uint64_t cam_takes = 0, tie_seen = 0;   // (cameras taken; the take the tie key was last published for)
    std::atomic<uint64_t> jittered_scene{0};   // (jitter_tie::scene_key of this frame's jittered scene depth, 0 none: read without mu)
    Engine engines[5];               // (DLSS, FSR 4, FSR 3.1, XeSS, GSR 2: engine_of)
    const TemporalEngine* drawing = nullptr;   // (the engine that drew last: another one starts a new history)
    upscaler_spec::Upscaler drawn_engine = upscaler_spec::Upscaler::Game;
    bool drawn_native_aa = false;
    bool dlaa_waiting = false;
    uint64_t dlaa_wait_frame = 0;
    Image color, depth, motion, output;
    bool async_moved = false;        // (async DLSS: the frame before's DLSS ran on the compute queue)
    TemporalImage tail_depth;       // (async DLSS: this frame's scene depth as the prep copied it, the next frame's not over it)
    uint64_t tail_depth_frame = 0;
    Image alt_color, alt_depth, alt_motion, alt_output;   // (async DLSS: the other frame's, in turn)
    VkDescriptorSetLayout prep_set = VK_NULL_HANDLE, out_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_layout = VK_NULL_HANDLE, out_layout = VK_NULL_HANDLE;
    VkPipeline prep = VK_NULL_HANDLE, out = VK_NULL_HANDLE;
    // (dlss_prep.comp and dlss_out.comp again for an engine that takes HDR colour (TemporalEngine::hdr): linear light in,
    // not clamped to 1, and its linear picture out as it is)
    VkDescriptorSetLayout prep_hdr_set = VK_NULL_HANDLE, out_hdr_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_hdr_layout = VK_NULL_HANDLE, out_hdr_layout = VK_NULL_HANDLE;
    VkPipeline prep_hdr = VK_NULL_HANDLE, out_hdr = VK_NULL_HANDLE;
    // (longshot) dlss_prep.comp for the scene before its tone map (temporal_pre_bloom): linear light already, taken as it is
    VkDescriptorSetLayout prep_lin_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_lin_layout = VK_NULL_HANDLE;
    VkPipeline prep_lin = VK_NULL_HANDLE;
    VkDescriptorSetLayout prep_packed_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_packed_layout = VK_NULL_HANDLE;
    VkPipeline prep_packed = VK_NULL_HANDLE;
    bool prep_packed_tried = false;
    VkDescriptorSetLayout out_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout out_rgba_layout = VK_NULL_HANDLE;
    VkPipeline out_rgba = VK_NULL_HANDLE;
    VkDescriptorSetLayout stretch_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout stretch_rgba_layout = VK_NULL_HANDLE;
    VkPipeline stretch_rgba = VK_NULL_HANDLE;
    // (MAKO Scaler, [0] into B10G11R11, [1] into RGBA16F: made when a picture first comes in that format, tried once)
    VkDescriptorSetLayout mako_set[2]{};
    VkPipelineLayout mako_layout[2]{};
    VkPipeline mako[2]{};
    bool mako_tried[2]{};
    const Texture* mako_picture = nullptr;   // (what it wrote last, and the frame: temporal_mako_drew)
    uint64_t mako_frame = 0;
    VkSampler point = VK_NULL_HANDLE, linear = VK_NULL_HANDLE;
    bool rgba_last = false; // A scene format or input encoding change discards temporal history.
    VkFormat history_input = VK_FORMAT_UNDEFINED;
    Camera cam;               // (this frame's, since the last upscale)
    SceneDepth reshade_depth; // The upscale consumes the camera before the post-processing pass can use its depth.
    // (longshot) the frame's scene camera for the mods' world layer (temporal_world_scene), the largest of the frame as cam:
    // the world layer draws on the picture after the upscale wrote it, and every upscaler takes cam as it draws (valid
    // false), so it reads this one, which none of them takes
    Camera world_cam;
    // (the gameplay upscale's output, as last seen: the scene sizes the upscaler can take follow from it,
    // temporal_scene_size. Read on the game's draws without the lock)
    std::atomic<uint32_t> out_w{0}, out_h{0};
    std::atomic<uint64_t> last_frame{0};   // (the frame an engine last drew: read on the game's thread too)
    std::atomic<uint64_t> dlss_frame{0};   // (1 + the frame NVIDIA DLSS or DLAA last drew the game's upscale, 0 never: temporal_dlss_drawing)
    std::atomic<uint64_t> asked_frame{0};  // (longshot: the frame the game last asked for its gameplay upscale, temporal_scene_now)
    float last_jitter[2]{};   // (its camera's jitter: the frame before's, for the next one)
    float last_vp[16]{};      // (its camera's view-projection: the frame before's)
    TemporalJitter jitter;    // (one completed scene size, sequence and frame)
    std::unordered_map<VkImage, VkImageView> depth_views;
    uint64_t depth_views_gen = 0;
    // (longshot) DLAA before the bloom (temporal_pre_bloom, pre_bloom.h): this frame's passes, the place learned from the frame
    // before, the frame it last ran in (the network then copies), and the scene's colour views (sampled and stored in one)
    pre_bloom::Frame pre;
    uint64_t pre_frame = 0;            // (the frame `pre` lists)
    pre_bloom::Trigger pre_trigger;
    uint64_t pre_drawn = 0;
    bool pre_last = false;             // (the last evaluation was before the bloom: a change of place starts a new history)
    bool pre_last_told = false;        // (the place of the picture last logged: route_told)
    const char* pre_reason = nullptr;  // (why it ran at the network instead, as last logged)
    uint64_t status_pre = 0;           // (since the last status line: frames it drew before the bloom)
    std::unordered_map<VkImage, VkImageView> color_views;
    uint64_t color_views_gen = 0;
    // (read on every draw without the lock: the scene's colour target while DLAA before the bloom is wanted this frame)
    std::atomic<const Texture*> pre_scene{nullptr};
    std::atomic<uint64_t> pre_scene_frame{0};
    const char* reason = nullptr;
    int reason_repeats = 0;
    const TemporalEngine* told_first = nullptr;
    bool told_camera = false;
    // (longshot) frame generation's inputs with no engine drawing (fg_inputs, temporal_fg_inputs): their own camera history,
    // apart from the engine's, so neither takes the other's frame before for its own
    float fg_last_vp[16]{};
    float fg_last_jitter[2]{};
    uint64_t fg_last_frame = 0;
    bool fg_told = false;
    // (actor motion: the skinned draws into the scene since the last upscale; the poses the engine last drew, by draw: the
    // frame before's, where they were copied to in one of the two pose buffers (each frame's poses go to the other one))
    struct Skin {
        SkinnedDraw k;
        uint64_t key = 0;
        uint32_t nbones = 0;
        // (its pose as the draw saw it, read at the draw with ub_read: at this byte of pose_bytes, the origin (12 bytes, then
        // 4 of padding), then the nbones bones. kNoPose: not read, and the pose is copied from the game's memory at the upscale
        // as before)
        static constexpr uint32_t kNoPose = UINT32_MAX;
        uint32_t pose = kNoPose;
    };
    std::vector<Skin> skins;
    // (the poses of skins read at their draws, one after another: one buffer kept from frame to frame, its room reused, in
    // place of an allocation of up to 13 KB a draw. Emptied when the first of a frame's skins is noted)
    std::vector<uint8_t> pose_bytes;
    std::chrono::steady_clock::time_point poses_time{};   // (when poses (the frame before's, for the next) were taken)
    struct Pose {
        uint32_t at = 0, nbones = 0;   // (bytes into its buffer: the origin, then the bones from at + 16)
        uint64_t frame = 0;
        bool placed = false;           // (read at the draw: its place is known here, and the next frame pairs by place)
        float place[3]{};              // (dlss_actor::place_of)
    };
    std::unordered_map<uint64_t, Pose> poses;
    std::unordered_map<uint64_t, uint32_t> model_bones;   // (by model and influences taken, dlss_actor::bones_key: the bones its vertices use, 0 when unreadable)
    struct PoseBuffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        uint64_t address = 0;
    } pose_buffers[2];
    int pose_at = 0;            // (this frame's)
    VkPipelineLayout actor_layout = VK_NULL_HANDLE;
    VkPipeline actor = VK_NULL_HANDLE;
    bool actor_tried = false;
    struct Upload {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        void* map = nullptr;
    } uploads[6];               // (the cameras: a ring, one in use stays so for a few frames, as what later() frees)
    int upload_at = 0;
    Upload pose_stages[6];      // (the poses read at the draws, staged for their copy into the pose buffer: a ring as the cameras')
    Upload capture_uploads[6];  // (longshot, #1449: the motion capture's cameras, a ring of its own: one a frame, as actor motion's)
    int capture_upload_at = 0;
    int pose_stage_at = 0;
    uint64_t actor_draws = 0, actor_frames = 0, actor_skipped = 0;
    // (longshot, #1449) the motion capture (temporal_capture_take): this frame's captured draws, each a model key, its
    // corners' place in this frame's arena and its depth target; the frame before's kept with its arena and jitter, to pair
    struct Capture {
        uint64_t key = 0;              // (dlss_actor::key: the model and its n-th draw in the frame)
        uint32_t at = 0, corners = 0;  // (bytes into the arena; corners x stride bytes)
        uint32_t stride = 16;          // (64 for a flow-map water: the position, UV6, UV8, UV10; 32 for a scroll: the position, UV6)
        const Texture* depth = nullptr;
        bool flow = false;             // (a flow-map water's: CaptureFlow's values in fl)
        CaptureFlow fl;
        bool scroll = false;           // (a fragment-stage scroll's: CaptureScroll's values in sc)
        CaptureScroll sc;
    };
    std::vector<Capture> captures;
    uint64_t captures_frame = 0;   // (the frame `captures` were taken in: texture_frame_no)
    struct CaptureFrame {
        std::vector<Capture> captures;
        int arena = -1;
        uint64_t frame = 0;
        float jitter[2]{};
    } captures_then;
    struct Arena {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        uint64_t address = 0;
    } arenas[3];                // (this frame's, the frame before's, and the one before that: free for the next frame)
    int arena_at = 0;           // (this frame's)
    uint32_t arena_used = 0;
    bool arenas_tried = false;
    VkPipeline capture = VK_NULL_HANDLE;
    bool capture_tried = false;
    // (a flow-map water's motion: its own set layout (the cameras' block, the scene's depth, the flow map, the foam mask,
    // the light's two pictures) and pipeline)
    VkDescriptorSetLayout flow_set = VK_NULL_HANDLE;
    VkPipelineLayout flow_layout = VK_NULL_HANDLE;
    VkPipeline flow = VK_NULL_HANDLE;
    bool flow_tried = false;
    VkPipeline scroll = VK_NULL_HANDLE;   // (a fragment-stage scroll's motion: actor motion's layout)
    bool scroll_tried = false;
    // (a flow-map water's light, temporal_flow_under and temporal_flow_over: the scene's colour before the water's
    // draws and after them, a quarter of its size, the frame each was kept in, and the target they are of)
    Image flow_under, flow_over;
    uint64_t flow_under_frame = 0, flow_over_frame = 0;
    Texture* flow_tex = nullptr;
    uint32_t flow_level = 0, flow_layer = 0;
    uint64_t flow_gen = 0;
    uint64_t flow_failed_frame = 0;   // (the frame a picture could not be kept in: not tried again at its other draws)
    // (the status line's counts since its last one: the flow waters' draws, those that had their slide, and why the
    // others had none: no picture under the water of their frame, none over it, a draw into another target)
    uint64_t flow_drawn = 0, flow_slid = 0, flow_no_under = 0, flow_no_over = 0, flow_other = 0;
    uint64_t capture_taken = 0, capture_drawn = 0, capture_frames = 0;   // (counts for the log line every kCaptureTell frames)
    uint64_t capture_stale = 0;   // (... and the captures of frames with no upscale, dropped at the next frame's first)
    // (longshot, #1449) the simulated turf's motion (temporal_turf_note, turf_motion): this frame's noted turf draws; what
    // the frame before's blades went by, by kind of blade and the pool's order among that kind's (the game gives the pools
    // another address each frame); the two tables, this frame's and the frame before's in turn, and the frame the kept
    // one was made in; the work buffer (the counts and the draws' arguments) and where its counts are copied for the CPU
    // to read, a ring
    std::vector<TurfDraw> turf;
    uint64_t turf_frame = 0;         // (the frame `turf` was noted in)
    // (by dlss_turf::Type, then the pool's order among that kind's pools of its frame: the n-th pool of a kind is paired
    // with the n-th of the frame before, so a second pool of a kind with another turf block keeps its own block; no
    // pool: no draw of that kind and order in that frame)
    std::array<std::array<TurfDraw, dlss_turf::kPoolsMost>, 2> turf_then{};   // (kept whole: turf_then = kept)
    uint64_t turf_then_frame = 0;    // (the frame the kept table was made in; 0: none)
    struct TurfBuffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
    } turf_tables[2], turf_work;
    int turf_at = 0;                 // (this frame's table)
    uint32_t turf_slots = 0;         // (the tables' slots, as a power of two: dlss_turf::slots_for; 0: no tables yet)
    bool turf_tried = false;
    Upload turf_counts[6];
    int turf_counts_at = 0;
    // (RX_VK_VRS=adaptive) Latest frame's prep inputs (color, optional motion) for vrs_mask.comp.
    TemporalVrsInputs vrs_in{};
    uint32_t vrs_rw = 0, vrs_rh = 0;
    uint64_t vrs_frame = 0;
    Upload turf_uploads[6];          // (the cameras' block, a ring as actor motion's)
    int turf_upload_at = 0;
    VkDescriptorSetLayout turf_keys_set = VK_NULL_HANDLE, turf_set = VK_NULL_HANDLE;
    VkPipelineLayout turf_keys_layout = VK_NULL_HANDLE, turf_layout = VK_NULL_HANDLE;
    VkPipeline turf_keys = VK_NULL_HANDLE, turf_draw = VK_NULL_HANDLE;
    // (since the last status line: the frames the pass ran in, the pools it took and drew, the frames with no table of
    // the frame before to pair with, and the sums of the frames' counts as dlss_turf_keys.comp counts them)
    uint64_t turf_frames = 0, turf_pools = 0, turf_drawn = 0, turf_unpaired = 0, turf_off_scene = 0;
    uint64_t turf_two_of_a_kind = 0;   // (frames with two pools or more of one kind, since the status line)
    uint64_t turf_sum[7]{}, turf_read = 0;
    // (longshot, #1449) the mesh capture (dlss_meshcap.h; temporal_meshcap_runs, meshcap_motion): set 1 of the captured
    // programs' variants, two arenas (one a frame, by its parity: cleared at the upscale for their next frame), a ring of
    // dlss_meshcap::kRing frames' copies of c4 and c5 with the runs' parameters, two descriptor sets a ring slot (run A,
    // run B), the copies of the frame before (by program), and the upscale's pipeline
    VkDescriptorSetLayout meshcap_set = VK_NULL_HANDLE, meshcap_draw_set = VK_NULL_HANDLE;
    VkDescriptorPool meshcap_pool = VK_NULL_HANDLE;
    VkDescriptorSet meshcap_sets[dlss_meshcap::kRing][2]{};
    struct MeshcapArena {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        uint64_t address = 0;
    } meshcap_arenas[2];
    bool meshcap_clean[2]{};
    uint64_t meshcap_used[2]{};
    Upload meshcap_copies[dlss_meshcap::kRing];
    uint64_t meshcap_copies_frame[dlss_meshcap::kRing]{}, meshcap_copies_key[dlss_meshcap::kRing]{};
    Upload meshcap_uploads[6];
    int meshcap_upload_at = 0;
    VkPipelineLayout meshcap_layout = VK_NULL_HANDLE;
    VkPipeline meshcap_draw = VK_NULL_HANDLE;
    bool meshcap_tried = false, meshcap_ready = false;
    uint64_t meshcap_taken_frame = 0;   // (the frame a program's runs were last given: one program's draw a frame)
    uint64_t meshcap_frames = 0, meshcap_runs = 0, meshcap_drawn = 0, meshcap_unpaired = 0, meshcap_dirty = 0;
    uint64_t meshcap_later = 0;   // (a frame's later draws of a captured program: not captured, the camera's motion)
    // (its counts, shaders/dlss_meshcap_count.comp: the pipeline, a ring of host copies of the arena's first words, and
    // the sums since the status line)
    VkDescriptorSetLayout meshcap_count_set = VK_NULL_HANDLE;
    VkPipelineLayout meshcap_count_layout = VK_NULL_HANDLE;
    VkPipeline meshcap_count = VK_NULL_HANDLE;
    Upload meshcap_stats[6];
    int meshcap_stats_at = 0;
    uint64_t meshcap_sum[dlss_meshcap::kStatWords]{}, meshcap_sum_frames = 0;
    // (since the last status line: the poses taken as their draws read them, and those copied from the game's memory at the
    // upscale instead (not read at the draw, or RX_VK_DLSS_ACTOR_LIVE=1))
    uint64_t poses_read = 0, poses_copied = 0;
    int64_t actor_ns = 0;       // (the CPU's time in it, since the last status line)
    uint64_t status_draws = 0, status_frames = 0;   // (actor_draws and _frames at the last status line: temporal_status)
    uint64_t status_drawn = 0, status_passed = 0;   // (since the last status line: frames an engine drew, and frames a network
                                                    // of the upscale's shape ran without it (its scene not this frame's))
    uint64_t engines_made = 0;  // (prepare's new histories: a feature or context made again, each a stall in play)
    float status_jitter[2]{};   // (the last evaluation's jitter, in render pixels, and whether it had motion)
    bool status_motion = false;
    // (value: vk_retirement_value when let go. The frames counted are the replay's: with no window (HOS_HEADLESS, as test runs
    // use) nothing waits for the present ring, and only the 48-slot recording ring bounds how far behind the GPU is, many frames
    // when a frame has few recordings, so 4 frames on did not prove the GPU done with it. Freed once both have passed; never at 0)
    struct Dead { uint64_t frame; uint64_t value; std::function<void()> free; };
    std::vector<Dead> dead;   // (what work in flight may still use: freed a few frames on)
    uint64_t asked = 0;       // (the frame an upscale last asked for an engine: temporal_idle)
    std::atomic<bool> holding{false};   // (an engine's state, images or frees still to do: temporal_idle has something to let go)
};
State& st() {
    // (never destroyed: Longshot leaves through ExitProcess / exit() with the device alive, and `dead` may still hold an
    // engine's state then (an FSR context), whose destructor would call into a library already gone)
    static State& s = *new State;
    return s;
}

/// The gameplay upscale's output size, as it is seen: the scene sizes the upscaler can take (temporal_scene_size). Until the
/// first one, none: that frame keeps the game's upscale
void note_output(const Texture* out, uint32_t level) {
    State& s = st();
    s.out_w.store(std::max(1u, out->width >> level), std::memory_order_relaxed);
    s.out_h.store(std::max(1u, out->height >> level), std::memory_order_relaxed);
}

/// The chain's slot of an Upscaler value's engine (DLSS: 0; FSR 4: 1; FSR 3.1: 2; Intel XeSS: 3; Snapdragon GSR 2: 4),
/// which temporal_jitter_sample reads too
int slot_of(int mode) { return mode == ur::FSR4 ? 1 : mode == ur::FSR3 ? 2 : mode == ur::XESS ? 3 : mode == ur::SGSR2 ? 4 : 0; }
Engine& engine_of(int mode) {
    State& s = st();
    const int slot = slot_of(mode);
    Engine& k = s.engines[slot];
    if (!k.e) k.e = slot == 1 ? fsr4_engine() : slot == 2 ? fsr3_engine() : slot == 3 ? xess_engine() : slot == 4 ? sgsr2_engine() : dlss_engine();
    return k;
}
const char* name_of(int mode, bool native_aa = false) {
    const auto& sp = ur::spec_for(mode);
    if (native_aa && sp.native_aa_label) return sp.native_aa_label;
    return mode == ur::GAME ? "the game's own" : sp.label;
}

bool fail(const char* why) {   // (the network runs: why, when it changes and every 600th time)
    State& s = st();
    if (why != s.reason || ++s.reason_repeats % 600 == 0)
        logf("vk: %s: the game's upscale runs (%s)", name_of(temporal_mode()), why);
    if (why != s.reason) s.reason = why, s.reason_repeats = 0;
    return false;
}

void later(std::function<void()> f) { st().dead.push_back({texture_frame_no(), vk_retirement_value(), std::move(f)}); }
void free_dead(bool all) {
    State& s = st();
    const uint64_t now = texture_frame_no(), done = vk_timeline_completed();
    for (size_t i = 0; i < s.dead.size();) {
        if (all || (now - s.dead[i].frame > 4 && s.dead[i].value && done >= s.dead[i].value)) {
            s.dead[i].free();
            s.dead[i] = std::move(s.dead.back());
            s.dead.pop_back();
        } else {
            i++;
        }
    }
}

void drop_image(Image& im) {
    if (!im.image) return;
    const Image old = im;
    later([old] {
        vkDestroyImageView(dev.device, old.view, nullptr);
        destroy_image(old.image, old.memory);
    });
    im = {};
}

bool make_image(VkCommandBuffer cmd, Image& im, VkFormat format, uint32_t w, uint32_t h, VkImageUsageFlags extra = 0) {
    if (im.image && im.format == format && im.width == w && im.height == h) return true;
    drop_image(im);
    VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ic.imageType = VK_IMAGE_TYPE_2D, ic.format = format, ic.extent = {w, h, 1}, ic.mipLevels = 1, ic.arrayLayers = 1;
    ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
    ic.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | extra;
    const uint32_t both_families[2] = {dev.queue_family, g_dlss_async_family};   // (async DLSS: used on both queues)
    if (dlss_async_on())
        ic.sharingMode = VK_SHARING_MODE_CONCURRENT, ic.queueFamilyIndexCount = 2, ic.pQueueFamilyIndices = both_families;
    if (!create_image(ic, im.image, im.memory)) return im = {}, false;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = im.image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS) {
        destroy_image(im.image, im.memory);
        return im = {}, false;
    }
    im.format = format, im.width = w, im.height = h, im.usage = ic.usage;
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};   // (UNDEFINED -> GENERAL, once)
    b.srcStageMask = VK_PIPELINE_STAGE_2_NONE, b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = im.image, b.subresourceRange = vc.subresourceRange;
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = 1, di.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
    return true;
}

/// One compute pipeline with push descriptors (spec: its specialization constants, or none); what it made is destroyed
/// again when a step fails
bool make_pipeline(const uint32_t* code, size_t size, const VkDescriptorType* types, uint32_t n, uint32_t push,
                   VkDescriptorSetLayout& set, VkPipelineLayout& layout, VkPipeline& pipe,
                   const VkSpecializationInfo* spec = nullptr) {
    const auto undo = [&] {
        if (layout) vkDestroyPipelineLayout(dev.device, layout, nullptr);
        if (set) vkDestroyDescriptorSetLayout(dev.device, set, nullptr);
        set = VK_NULL_HANDLE, layout = VK_NULL_HANDLE, pipe = VK_NULL_HANDLE;
        return false;
    };
    VkDescriptorSetLayoutBinding b[8]{};
    for (uint32_t i = 0; i < n; i++) b[i] = {i, types[i], 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = n, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return set = VK_NULL_HANDLE, undo();
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, push};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &layout) != VK_SUCCESS) return layout = VK_NULL_HANDLE, undo();
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = size, mi.pCode = code;
    VkShaderModule m{};
    IntelDriverGate gate;
    if (extern_guarded_shader_module(&mi, &m) != VK_SUCCESS) return undo();
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", spec};
    ci.layout = layout;
    const bool ok = extern_guarded_compute(VK_NULL_HANDLE, &ci, &pipe) == VK_SUCCESS;
    vkDestroyShaderModule(dev.device, m, nullptr);
    return ok || undo();
}

/// The two passes' pipelines and the samplers, once (temporal_upscale stops trying when this fails)
bool make_pipelines() {
    State& s = st();
    if (s.prep && s.prep_hdr && s.prep_lin && s.out && s.out_hdr && s.point && s.linear) return true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkDescriptorType prep_types[5] = {S, S, I, I, I}, out_types[2] = {S, I};
    if (!s.prep && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_set, s.prep_layout, s.prep))
        return false;
    // (the HDR ones, for an engine that takes HDR colour. dlss_prep.comp squares the square-root encoded scene into linear
    // light (kSquare, its constant 1), what an HDR feature and its auto exposure are made for, and its ceiling (kColorMax,
    // constant 0) is 16384 in place of 1: the game's native HDR keeps its highlights, and a stray value stays well inside the
    // colour image's RGBA16F. dlss_out.comp then writes the engine's linear picture as it is (kSquare, its constant 0, off):
    // the same output as the LDR pair's)
    struct PrepSpec { float color_max; VkBool32 square; };
    static const PrepSpec prep_hdr_data{16384.0f, VK_TRUE};
    static const VkSpecializationMapEntry prep_hdr_entries[2] = {{0, 0, sizeof(float)}, {1, sizeof(float), sizeof(VkBool32)}};
    static const VkSpecializationInfo prep_hdr_spec{2, prep_hdr_entries, sizeof prep_hdr_data, &prep_hdr_data};
    static const VkBool32 out_hdr_square = VK_FALSE;
    static const VkSpecializationMapEntry out_hdr_entry{0, 0, sizeof(VkBool32)};
    static const VkSpecializationInfo out_hdr_spec{1, &out_hdr_entry, sizeof out_hdr_square, &out_hdr_square};
    static_assert(sizeof(PrepSpec) == sizeof(float) + sizeof(VkBool32), "dlss_prep.comp's constants, packed");
    if (!s.prep_hdr && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_hdr_set,
                                      s.prep_hdr_layout, s.prep_hdr, &prep_hdr_spec))
        return false;
    if (!s.out && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_COMP_SPV), out_types, 2, 8, s.out_set, s.out_layout, s.out))
        return false;
    if (!s.out_hdr && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_COMP_SPV), out_types, 2, 8, s.out_hdr_set,
                                     s.out_hdr_layout, s.out_hdr, &out_hdr_spec))
        return false;
    // (longshot) the scene before its tone map (temporal_pre_bloom): linear light, not squared (kSquare off), with the HDR
    // ceiling, for a feature made for HDR colour; its picture goes back by out_hdr, as it is
    static const PrepSpec prep_lin_data{16384.0f, VK_FALSE};
    static const VkSpecializationInfo prep_lin_spec{2, prep_hdr_entries, sizeof prep_lin_data, &prep_lin_data};
    if (!s.prep_lin && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_lin_set,
                                      s.prep_lin_layout, s.prep_lin, &prep_lin_spec))
        return false;
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (!s.point && vkCreateSampler(dev.device, &si, nullptr, &s.point) != VK_SUCCESS) return s.point = VK_NULL_HANDLE, false;
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    if (!s.linear && vkCreateSampler(dev.device, &si, nullptr, &s.linear) != VK_SUCCESS) return s.linear = VK_NULL_HANDLE, false;
    return true;
}

// Made only when the compatible RGBA16F route actually draws; no extra pipeline for SDR or Vanilla.
bool make_rgba_output() {
    State& s = st();
    if (s.out_rgba) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    static const VkBool32 square = VK_FALSE; // HDR prep already decoded the network colour to linear.
    static const VkSpecializationMapEntry entry{0, 0, sizeof square};
    static const VkSpecializationInfo spec{1, &entry, sizeof square, &square};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_RGBA_COMP_SPV), types, 2, 8,
                         s.out_rgba_set, s.out_rgba_layout, s.out_rgba, &spec);
}

// Off samples the network input directly, before HDR prep. Keep the shader's default square
// to decode that perceptual colour, unlike out_rgba, which receives an engine's linear output.
bool make_rgba_stretch() {
    State& s = st();
    if (s.stretch_rgba) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_RGBA_COMP_SPV), types, 2, 8,
                         s.stretch_rgba_set, s.stretch_rgba_layout, s.stretch_rgba);
}

/// MAKO Scaler's pipeline for a format of picture; false: it was not made (once tried, not again)
bool make_mako(bool rgba) {
    State& s = st();
    if (!s.mako_tried[rgba]) {
        s.mako_tried[rgba] = true;
        const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
        if (rgba) make_pipeline(BUILTIN_SPV_ARGS(MAKO_SCALE_RGBA_COMP_SPV), types, 2, 12, s.mako_set[1], s.mako_layout[1], s.mako[1]);
        else make_pipeline(BUILTIN_SPV_ARGS(MAKO_SCALE_COMP_SPV), types, 2, 12, s.mako_set[0], s.mako_layout[0], s.mako[0]);
        if (!s.mako[rgba]) logf("vk: upscaler: MAKO: its %s shader was not made: the input is stretched linearly",
                                rgba ? "RGBA16F" : "packed");
    }
    return s.mako[rgba] != VK_NULL_HANDLE;
}

// 32-bit B10G11R11 temporal targets for SDR FSR 3.1 (halves s.color / s.output VRAM & bandwidth).
bool packed_color_supported() {
    static const bool ok = [] {
        if (!dev.features.shaderStorageImageExtendedFormats) return false;
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(dev.physical, VK_FORMAT_B10G11R11_UFLOAT_PACK32, &props);
        constexpr VkFormatFeatureFlags need = VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT;
        return (props.optimalTilingFeatures & need) == need;
    }();
    return ok;
}

bool make_packed_prep() {
    State& s = st();
    if (s.prep_packed) return true;
    if (s.prep_packed_tried) return false;
    s.prep_packed_tried = true;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkDescriptorType prep_types[5] = {S, S, I, I, I};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_PACKED_COMP_SPV), prep_types, 5, 84,
                         s.prep_packed_set, s.prep_packed_layout, s.prep_packed);
}

VkFormat temporal_target_format(int mode, bool hdr, bool pre, bool rgba, int opt_hdr, bool packed_storage) {
    if (mode == ur::FSR3 && !hdr && !pre && !rgba && opt_hdr == 0 && packed_storage)
        return VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    return VK_FORMAT_R16G16B16A16_SFLOAT;
}

/// A view of a depth texture's depth alone, for sampling (made once per image)
VkImageView depth_view(Texture* t) {
    State& s = st();
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.depth_views_gen) {   // (a texture was destroyed: its image's view may be stale)
        auto old = std::move(s.depth_views);
        s.depth_views.clear();
        later([old] {
            for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.depth_views_gen = gen;
    }
    if (auto it = s.depth_views.find(t->image); it != s.depth_views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.depth_views[t->image] = v;
    return v;
}

/// (longshot) A view of the scene's colour target in its own format, level 0, to sample and to store into (temporal_pre_bloom:
/// the engine's picture written back into it). Made once per image, as depth_view's
VkImageView color_view(const Texture* t) {
    State& s = st();
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.color_views_gen) {   // (a texture was destroyed: its image's view may be stale)
        auto old = std::move(s.color_views);
        s.color_views.clear();
        later([old] {
            for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.color_views_gen = gen;
    }
    if (auto it = s.color_views.find(t->image); it != s.color_views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.color_views[t->image] = v;
    return v;
}

// ---- actor motion: the skinned draws drawn again into the motion, each pixel they show moved by its own bones ----

using ActorPush = dlss_actor::Push;

bool make_motion_redraw(const BuiltinSpv& vert, const BuiltinSpv& frag, VkPipelineLayout layout, VkPipeline* out);

/// Its pipeline, once (false: none, the motion stays the camera's)
bool make_actor_pipeline() {
    State& s = st();
    if (s.actor) return true;
    if (s.actor_tried) return false;
    s.actor_tried = true;
    VkPhysicalDeviceFeatures2 f{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    vkGetPhysicalDeviceFeatures2(dev.physical, &f);
    if (!dev.vk12.bufferDeviceAddress || !f.features.shaderInt64) {   // (its shaders read the game's buffers by their addresses)
        logf("vk: upscaler: no buffer device addresses or 64-bit integers in shaders: camera motion alone");
        return false;
    }
    VkDescriptorSetLayoutBinding b[2]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 2, li.pBindings = b;
    VkDescriptorSetLayout set{};
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(ActorPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.actor_layout) != VK_SUCCESS) return false;
    const bool ok = make_motion_redraw(BUILTIN_SPV(DLSS_ACTOR_VERT_SPV), BUILTIN_SPV(DLSS_ACTOR_FRAG_SPV), s.actor_layout, &s.actor);
    if (!ok) s.actor = VK_NULL_HANDLE, logf("vk: upscaler: the actor motion's pipeline was not made: camera motion alone");
    return ok;
}

/// A pipeline of the motion's redraws in the layout given (actor motion's, s.actor_layout, or the flow's): the vertex and
/// fragment stages given, triangles into the RG16F motion image, no blending, no culling, the viewport and scissor dynamic.
/// False: not made
bool make_motion_redraw(const BuiltinSpv& vert, const BuiltinSpv& frag, VkPipelineLayout layout, VkPipeline* out) {
    IntelDriverGate gate;
    VkShaderModule m[2]{};
    const uint32_t* code[2] = {vert.code, frag.code};
    const size_t size[2] = {vert.size, frag.size};
    for (int i = 0; i < 2; i++) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = size[i], mi.pCode = code[i];
        if (extern_guarded_shader_module(&mi, &m[i]) != VK_SUCCESS) return false;
    }
    VkPipelineShaderStageCreateInfo stages[2]{};
    for (int i = 0; i < 2; i++) {
        stages[i] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO};
        stages[i].stage = i ? VK_SHADER_STAGE_FRAGMENT_BIT : VK_SHADER_STAGE_VERTEX_BIT;
        stages[i].module = m[i], stages[i].pName = "main";
    }
    VkPipelineVertexInputStateCreateInfo vi{VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo ia{VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    VkPipelineViewportStateCreateInfo vp{VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    vp.viewportCount = vp.scissorCount = 1;
    VkPipelineRasterizationStateCreateInfo rs{VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    rs.polygonMode = VK_POLYGON_MODE_FILL, rs.cullMode = VK_CULL_MODE_NONE, rs.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo ms{VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineColorBlendAttachmentState ba{};
    ba.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT;
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = 1, cb.pAttachments = &ba;
    const VkDynamicState dyn[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo ds{VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
    ds.dynamicStateCount = 2, ds.pDynamicStates = dyn;
    const VkFormat format = VK_FORMAT_R16G16_SFLOAT;
    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = 1, ri.pColorAttachmentFormats = &format;
    VkGraphicsPipelineCreateInfo gi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    gi.pNext = &ri;
    gi.stageCount = 2, gi.pStages = stages;
    gi.pVertexInputState = &vi, gi.pInputAssemblyState = &ia, gi.pViewportState = &vp, gi.pRasterizationState = &rs;
    gi.pMultisampleState = &ms, gi.pColorBlendState = &cb, gi.pDynamicState = &ds, gi.layout = layout;
    const bool ok = extern_guarded_graphics(VK_NULL_HANDLE, &gi, out) == VK_SUCCESS;
    for (VkShaderModule x : m) vkDestroyShaderModule(dev.device, x, nullptr);
    return ok;
}

/// A range of guest memory as this recording binds it, by its device address (the pools and their mirrors have them)
uint64_t device_address(const BufferRef& r) {
    if (!r) return 0;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = r.buffer;
    const VkDeviceAddress base = vkGetBufferDeviceAddress(dev.device, &da);
    return base ? base + r.offset : 0;
}

constexpr uint64_t kPoseBytes = 4 << 20;   // (a pose buffer: 280 bones of 48 bytes are 13 KB a draw, 300 of them)

/// (longshot) What actor_motion binds of guest memory for one skinned draw, in its order: its bones, its origin (at the object's
/// 0x40), its vertices and its indices. The first two only when it copies the pose from the game's memory (pose_read_at_draw
/// false). actor_motion's, and the operation resolver's (temporal_actor_demands, admitted with the dispatch whose stand-in
/// runs it)
struct ActorReads { uint64_t gpu[4], size[4]; };
ActorReads actor_reads(const State::Skin& k) {
    return {{k.k.bones, k.k.object + 0x40, k.k.vbuf, k.k.ibuf},
            {(uint64_t)k.nbones * 48, 12, k.k.vsize, (uint64_t)k.k.count << k.k.itype}};
}
/// (longshot) Whether actor_motion takes a draw's pose as the draw read it (temporal_note_skinned_draw), through the stage, in
/// place of a copy from the game's memory: read at the draw, kept in pose_bytes, and a stage to put it in (staged).
/// actor_motion's, and the operation resolver's
bool pose_read_at_draw(const State& s, const State::Skin& k, bool staged) {
    return k.pose != State::Skin::kNoPose && staged && (size_t)k.pose + 16 + (size_t)k.nbones * 48 <= s.pose_bytes.size();
}

// ---- (longshot) SegXfer: a skinned draw's reads across a segment's cut (docs/dev/reference/segmented-binding.md). gpu_buffer_bind returns such
// a range empty; actor_motion's failure branches bind it piece by piece (gpu_span_bind, after the dispatch's admission, which
// demanded it: temporal_actor_demands). Only where a domain exists (gpu_span_any: macOS) ----
// (a refused read: seg_xfer_refused, vk_internal.h)
/// The pose's bytes of s (its bones, or its origin) into the pose buffer at at: one copy per piece, in order
void pose_pieces(VkCommandBuffer cmd, const SpanRef& s, VkBuffer pose, uint64_t at) {
    span_xfer::split(s, 0, s.size, [&](uint32_t, const SpanPiece& q, uint64_t offset, uint64_t from, uint64_t bytes) {
        const VkBufferCopy c{offset, at + from, bytes};
        vkCmdCopyBuffer(cmd, q.buffer, pose, 1, &c);
    });
}
/// A skinned draw's vertices or indices across a cut: gathered into the recording's arena (outside any pass: the actor's opens
/// after the poses' barrier, which orders this copy before its vertex shader), and the address they are read at there. 0 (the
/// draw is skipped): no pieces (a piece in no live import), or no room in the arena (refused, loudly)
uint64_t actor_gather(VkCommandBuffer cmd, const SpanRef& s, const char* what) {
    if (!s.count) return 0;
    const SegArenaRef r = seg_arena_take(s.size, 16);
    if (!r || !r.address) {
        seg_xfer_refused(what, s.guest, s.size, r ? "the arena has no device address" : "no room in the arena");
        return 0;
    }
    seg_gather(cmd, s, r, 0);
    return r.address;
}

/// The skinned draws into the scene (cam's depth) with a pose of the frame before (the engine's last), drawn into the motion
/// image over the camera's motion. Each one's pose (bones and origin), as its draw read it (temporal_note_skinned_draw),
/// else copied on the GPU from where the game has it, goes into this frame's pose buffer, for this frame and the next.
/// before: the frame before's camera without its jitter. history:
/// the engine has the frame before. last: the frame the poses to pair with were kept at (the engine's last frame, or frame
/// generation's inputs' last: fg_inputs), a pose of any other frame not paired. Returns the draws drawn
int actor_motion(VkCommandBuffer cmd, const Camera& cam, const float* before, uint32_t rw, uint32_t rh, VkImageView dview,
                 bool history, uint64_t last) {
    State& s = st();
    struct Timed {
        State& s;
        std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
        ~Timed() { s.actor_ns += (std::chrono::steady_clock::now() - t0).count(); }
    } timed{s};
    std::vector<State::Skin> skins = std::move(s.skins);
    s.skins.clear();
    std::unordered_map<uint64_t, State::Pose> old = std::move(s.poses);
    s.poses.clear();
    if (skins.empty() || !make_actor_pipeline()) return 0;
    for (auto& b : s.pose_buffers)
        if (!b.buffer) {
            if (!create_device_buffer(kPoseBytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                      b.buffer, b.memory))
                return b = {}, 0;
            b.address = device_address({b.buffer, 0, kPoseBytes, 0});
        }
    const uint64_t now = texture_frame_no();
    const State::PoseBuffer& here = s.pose_buffers[s.pose_at];
    const State::PoseBuffer& there = s.pose_buffers[s.pose_at ^ 1];
    // (the dlss_actor_tolerance setting, RX_VK_DLSS_ACTOR_TOL: 0 Auto, 64; else the steps plus one)
    static const uint32_t tolerance =
        settings_start().dlss_actor_tolerance > 0 ? (uint32_t)(settings_start().dlss_actor_tolerance - 1) : 64u;
    std::vector<ActorPush> draws;
    std::vector<uint32_t> counts;
    // (the poses read at the draws go through a host-visible stage, copied into the pose buffer in one go after the loop: the
    // GPU's order as the copies from the game's memory had it, and no write into a buffer a frame in flight still reads)
    State::Upload& stage = s.pose_stages[s.pose_stage_at];
    s.pose_stage_at = (s.pose_stage_at + 1) % (int)(sizeof s.pose_stages / sizeof s.pose_stages[0]);
    const bool any_read =
        std::any_of(skins.begin(), skins.end(), [](const State::Skin& k) { return k.pose != State::Skin::kNoPose; });
    if (any_read && !stage.buffer &&
        !create_buffer_cached(kPoseBytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, stage.buffer, stage.memory, &stage.map))
        stage = {};
    std::vector<VkBufferCopy> staged;
    // (which of the frame before's draws each of this frame's is. A draw with its pose read at the draw pairs by place (its
    // origin plus its bones' mean translation: dlss_actor::place_of): all copies of its model at once, the nearest pairs
    // first, or by draw order where that is as good, never further apart than the reach: dlss_actor::pair_by_place. Else
    // the same n-th draw of the model as before.
    // The reach is a speed, RX_VK_DLSS_ACTOR_REACH world units a second (default 60), times the time between the two poses,
    // that time taken as 1/60 s at the least and 1/30 s at the most. It holds for a model drawn once (Link, Epona, a boss) too,
    // since a lone copy can be another one (a Gossip Stone drawn by the other model the frame before: this model's only
    // copy then is the next stone, 2.3 away), so it must not refuse an actor that really moved: as a distance a frame, a
    // hitch or a low base frame rate (frame generation from 30 fps) took actors past it and they lost their motion for that
    // frame, ghosting the ones that move most. 60 a second is 1 a frame at 60 fps, and some ten times a running Link (about
    // 6 a second). The 1/30 s keeps the reach (2 at the default) under the stones' 2.3 after any gap: past it, draw order,
    // which wins whenever it pairs more copies, pairs a whole row with its neighbours (each stone's frame before the next
    // one's, once a stone changes model), and a lone stone takes its neighbour. The cost: across a gap longer than 1/30 s (a
    // hitch, a base under 30 fps) an actor that moved more than 2 units keeps only the camera's motion for that frame)
    // (the dlss_actor_reach setting, RX_VK_DLSS_ACTOR_REACH in whole units: 0 Auto, 60; else the units plus one)
    static const float speed = [] {
        const int set = settings_start().dlss_actor_reach;
        if (set <= 0) return 60.0f;
        logf("vk: actor motion: copies of a model pair within %d world units a second (dlss_actor_reach)", set - 1);
        return (float)(set - 1);
    }();
    const std::chrono::steady_clock::time_point taken = std::chrono::steady_clock::now();
    const double between = s.poses_time == std::chrono::steady_clock::time_point{}
                               ? 1.0 / 60.0
                               : std::chrono::duration<double>(taken - s.poses_time).count();
    s.poses_time = taken;
    const float reach = speed * (float)std::clamp(between, 1.0 / 60.0, 1.0 / 30.0);
    const auto read_at_draw = [&](const State::Skin& k) { return pose_read_at_draw(s, k, stage.map != nullptr); };
    struct Copies {
        std::vector<dlss_actor::Placed> now, then;
        std::vector<size_t> skin;    // (now's: its index in skins)
        std::vector<uint64_t> key;   // (then's: its key)
    };
    std::unordered_map<uint64_t, Copies> models;
    for (const auto& [key, p] : old)
        if (p.placed) {
            Copies& c = models[key >> 8];
            c.then.push_back({{p.place[0], p.place[1], p.place[2]}, (int)(key & 0xff)});
            c.key.push_back(key);
        }
    std::vector<float> places(skins.size() * 3, 0.0f);
    for (size_t i = 0; i < skins.size(); i++) {
        const State::Skin& k = skins[i];
        if (k.k.depth != cam.depth || !read_at_draw(k)) continue;
        float* place = &places[i * 3];
        dlss_actor::place_of(s.pose_bytes.data() + k.pose, k.nbones, place);
        Copies& c = models[k.key >> 8];
        c.now.push_back({{place[0], place[1], place[2]}, (int)(k.key & 0xff)});
        c.skin.push_back(i);
    }
    std::vector<uint64_t> pair_key(skins.size(), 0);
    std::vector<char> paired(skins.size(), 0);
    std::unordered_set<uint64_t> taken_by_place;   // (the frame before's draws paired by place: not a fallback's by n-th too)
    for (const auto& [model, c] : models) {
        if (c.now.empty() || c.then.empty()) continue;
        const std::vector<int> pairs = dlss_actor::pair_by_place(c.now, c.then, reach);
        for (size_t a = 0; a < pairs.size(); a++)
            if (pairs[a] >= 0)
                pair_key[c.skin[a]] = c.key[pairs[a]], paired[c.skin[a]] = 1, taken_by_place.insert(c.key[pairs[a]]);
    }
    uint32_t at = 0;
    for (size_t i = 0; i < skins.size(); i++) {
        const State::Skin& k = skins[i];
        if (k.k.depth != cam.depth) continue;
        const uint32_t bytes = 16 + k.nbones * 48;
        if (at + bytes > kPoseBytes) break;
        const bool placed = read_at_draw(k);
        const float* place = &places[i * 3];
        const ActorReads reads = actor_reads(k);
        if (placed) {
            std::memcpy((uint8_t*)stage.map + at, s.pose_bytes.data() + k.pose, bytes);
            staged.push_back({at, at, bytes});
            s.poses_read++;
        } else {
            // (this frame's pose, from where the game has it now: its bones, then its origin at the object's 0x40)
            const BufferRef bones = gpu_buffer_bind(reads.gpu[0], reads.size[0], false, false);   // (by address: no copy)
            const BufferRef origin = gpu_buffer_bind(reads.gpu[1], reads.size[1], false, false);
            if (!bones || !origin) {   // (longshot, SegXfer: one across a segment's cut is copied piece by piece, the other whole)
                bool copied = false;
                if (gpu_span_any()) {
                    const SpanRef b = bones ? span_xfer::whole<SpanRef>(bones, reads.gpu[0], reads.size[0])
                                            : gpu_span_bind(reads.gpu[0], reads.size[0], false);
                    const SpanRef o = origin ? span_xfer::whole<SpanRef>(origin, reads.gpu[1], reads.size[1])
                                             : gpu_span_bind(reads.gpu[1], reads.size[1], false);
                    if (b.count && o.count) {
                        pose_pieces(cmd, o, here.buffer, at);
                        pose_pieces(cmd, b, here.buffer, at + 16);
                        copied = true;
                    }
                }
                if (!copied) {
                    s.actor_skipped++;
                    continue;
                }
            } else {
                const VkBufferCopy c0{origin.offset, at, 12}, c1{bones.offset, at + 16, (uint64_t)k.nbones * 48};
                vkCmdCopyBuffer(cmd, origin.buffer, here.buffer, 1, &c0);
                vkCmdCopyBuffer(cmd, bones.buffer, here.buffer, 1, &c1);
            }
            s.poses_copied++;
        }
        State::Pose& kept = s.poses[k.key];
        kept = {at, k.nbones, now, placed, {place[0], place[1], place[2]}};
        const uint32_t mine = at;
        at += (bytes + 15) & ~15u;
        // (the frame before's draw it pairs with: by place (above) when that frame's copies of its model were read at their
        // draws too, else its n-th, as before, unless that one is already another draw's by place)
        auto it = old.end();
        const auto m = placed ? models.find(k.key >> 8) : models.end();
        if (m == models.end() || m->second.then.empty()) {
            if (!taken_by_place.count(k.key)) it = old.find(k.key);
        } else if (paired[i]) {
            it = old.find(pair_key[i]);
        }
        if (!history || it == old.end() || it->second.frame != last || it->second.nbones != k.nbones) {
            s.actor_skipped++;
            continue;
        }
        // (the vertices and indices where the game has them: its buffers as this recording binds them)
        const BufferRef vb = gpu_buffer_bind(reads.gpu[2], reads.size[2], false, false);   // (by address: no copy)
        uint64_t va = device_address(vb);
        const BufferRef ib = gpu_buffer_bind(reads.gpu[3], reads.size[3], false, false);
        uint64_t ia = device_address(ib);
        // (longshot, SegXfer) either across a segment's cut: gathered into the recording's arena, and read there by address
        if ((!vb || !ib) && gpu_span_any() && k.k.count > 0 && k.k.itype >= 0 && k.k.itype <= 2) {
            if (!vb && reads.size[2] && !(reads.gpu[2] & 3))   // (a vertex buffer not 4-aligned is skipped, bound whole or not)
                va = actor_gather(cmd, gpu_span_bind(reads.gpu[2], reads.size[2], false), "a skinned draw's vertices");
            if (!ib && reads.size[3]) ia = actor_gather(cmd, gpu_span_bind(reads.gpu[3], reads.size[3], false), "a skinned draw's indices");
        }
        if (!va || !ia || va % 4 || k.k.count <= 0 || k.k.itype < 0 || k.k.itype > 2) {
            s.actor_skipped++;
            continue;
        }
        ActorPush a{};
        a.vertices = va, a.count = (uint32_t)std::min<uint64_t>(k.k.vsize / k.k.stride, UINT32_MAX);
        dlss_actor::index_start(ia, k.k.itype, &a.indices, &a.first);
        a.origins[0] = here.address + mine, a.origins[1] = there.address + it->second.at;
        a.bones[0] = a.origins[0] + 16, a.bones[1] = a.origins[1] + 16;
        a.nbones = k.nbones;
        a.itype = (uint32_t)k.k.itype, a.base_vertex = k.k.base_vertex;
        a.stride = k.k.stride / 4, a.pos = k.k.pos, a.sets = (uint32_t)k.k.sets;
        for (int n = 0; n < 2; n++) a.joints[n] = k.k.joints[n], a.weights[n] = k.k.weights[n];
        a.formats = k.k.formats;
        a.tolerance = tolerance;
        draws.push_back(a);
        counts.push_back((uint32_t)k.k.count);
    }
    if (!staged.empty()) {
        flush_mapped(stage.memory, at);
        vkCmdCopyBuffer(cmd, stage.buffer, here.buffer, (uint32_t)staged.size(), staged.data());
    }
    s.pose_at ^= 1;
    if (draws.empty()) return 0;
    // (the cameras: this frame's as drawn, the frame before's without its jitter, the jitter, the render size)
    State::Upload& u = s.uploads[s.upload_at];
    s.upload_at = (s.upload_at + 1) % (int)(sizeof s.uploads / sizeof s.uploads[0]);
    if (!u.buffer && !create_buffer_cached(dlss_actor::kHeadWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, u.buffer, u.memory, &u.map))
        return u = {}, 0;
    float* head = (float*)u.map;
    std::memcpy(head, cam.current, 64);
    std::memcpy(head + 16, before, 64);
    head[32] = cam.jitter[0], head[33] = cam.jitter[1], head[34] = (float)rw, head[35] = (float)rh;
    flush_mapped(u.memory, dlss_actor::kHeadWords * 4);
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT);   // (the poses copied)
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = s.motion.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {rw, rh}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
    vkCmdBeginRendering(cmd, &ri);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor);
    const VkViewport viewport{0, 0, (float)rw, (float)rh, 0.0f, 1.0f};
    const VkRect2D scissor{{0, 0}, {rw, rh}};
    vkCmdSetViewport(cmd, 0, 1, &viewport);
    vkCmdSetScissor(cmd, 0, 1, &scissor);
    const VkDescriptorBufferInfo bi{u.buffer, 0, dlss_actor::kHeadWords * 4};
    const VkDescriptorImageInfo ii{s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL};
    VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[0].pBufferInfo = &bi;
    w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    w[1].pImageInfo = &ii;
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor_layout, 0, 2, w);
    for (size_t i = 0; i < draws.size(); i++) {   // (vertex i of a draw is its i-th index)
        vkCmdPushConstants(cmd, s.actor_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof draws[i], &draws[i]);
        vkCmdDraw(cmd, counts[i], 1, 0, 0);
    }
    vkCmdEndRendering(cmd);
    s.actor_draws += draws.size(), s.actor_frames++;
    return (int)draws.size();
}

// ---- (longshot, #1449) the motion capture: draws whose own vertex stage moves them, captured and paired with the frame before ----

constexpr uint64_t kCaptureArena = 16ull << 20;   // (a frame's captured corners: 16 bytes each, a million)
constexpr uint64_t kCaptureTell = 600;            // (frames between the log lines that count the captures)
/// (longshot, #1449) a ring slot of the mesh capture's copies: c4, c5 (dlss_meshcap::kCopyBytes each), the runs' parameters
constexpr uint64_t kMeshcapCopyBytes = 2 * dlss_meshcap::kCopyBytes + 2 * 256;

/// The capture's push constants (shaders/dlss_capture.vert and .frag)
struct CapturePush {
    uint64_t now = 0, then = 0;   // (the two frames' clip positions)
    float jitter_then[2]{};
    uint32_t tolerance = 0;
    uint32_t pad = 0;
};
static_assert(sizeof(CapturePush) == 32 && sizeof(CapturePush) <= sizeof(ActorPush), "dlss_capture.vert's push constants");

/// Its pipeline (actor motion's layout), once; false: none, captured draws keep the motion under them
bool make_capture_pipeline() {
    State& s = st();
    if (s.capture) return true;
    if (s.capture_tried || !make_actor_pipeline()) return false;
    s.capture_tried = true;
    if (!make_motion_redraw(BUILTIN_SPV(DLSS_CAPTURE_VERT_SPV), BUILTIN_SPV(DLSS_CAPTURE_FRAG_SPV), s.actor_layout, &s.capture)) {
        s.capture = VK_NULL_HANDLE;
        logf("vk: upscaler: the motion capture's pipeline was not made: captured draws keep the motion under them");
        return false;
    }
    return true;
}

/// A flow-map water's push constants (shaders/dlss_flow.vert and .frag)
struct FlowPush {
    uint64_t now = 0, then = 0;   // (the two frames' corners: 64 bytes each, the position, UV6, UV8, UV10)
    float jitter_then[2]{};
    uint32_t tolerance = 0;       // (the steps the surface may be behind the scene's depth and still be drawn)
    float k = 0;                  // (the ripples' step in UV6 a frame per unit of flow: -strength x its phase's step)
    float foam_k = 0;             // (the foam's step in UV10 a frame per unit of flow, the same way)
    float foam_phase = 0;         // (the foam's phase now, fract(its rate x the time): where its mask is looked up)
    float foam_reach = 0;         // (its strength x its scale: the mask's offset per unit of flow and of phase)
    float foam_scale = 0;         // (its scale; 0: no foam layer, every pixel has the ripples' motion)
    uint32_t face = 0;            // (CaptureFlow's face: the game's front face and what it culls)
    float share_lo = 0;           // (the slide's ramp over the surface's share of the pixel's light: none at share_lo,
    float share_hi = 0;           // all of it at share_hi; share_hi 0: the two pictures are not read, no ramp)
};
static_assert(sizeof(FlowPush) == 64, "dlss_flow.vert's push constants");

/// The light rule's ramp (vk_temporal.h temporal_flow_under; shaders/dlss_flow.frag): the surface's share of a pixel's
/// light under which its slide is not written, and from which all of it is. Measured at Zora's River with frame
/// generation (2026-12-13, made frames against their game frames): the plants under the water in the sun, where the
/// bed gives most of the light, are as sharp as with no slide from 0.45; the dark ripples in the shade, where the
/// surface gives it, keep their slide up to 0.75
constexpr float kFlowShareLo = 0.45f, kFlowShareHi = 0.55f;

/// Whether a flow-map water's two light pictures can be read for the frame `frame`: both made, and each kept in that
/// frame. A picture of an earlier frame is another view of the water (the river left the view, or was not drawn after
/// its first draw): the share from it would be of something else
static bool flow_light_ready(bool made, uint64_t under_frame, uint64_t over_frame, uint64_t frame) {
    return made && frame != 0 && under_frame == frame && over_frame == frame;
}

/// A flow-map layer's phase step from the frame before to this one. The game shows fract(rate x time): the phase moves on
/// by rate x (the time's step), and a whole cycle is the cross-fade back where it was, so the step is taken modulo one
/// cycle, the nearer way round (-0.5 to 0.5). The rate is a whole number, so a time that starts again (a cycle of 1)
/// gives the same step as every frame; a time that stands gives 0
static float flow_phase_step(float rate, float time_now, float time_then) {
    const double turns = (double)rate * ((double)time_now - (double)time_then);
    const double d = turns - std::nearbyint(turns);
    return std::isfinite(d) ? (float)d : 0.0f;
}

/// The flow-map water's pipeline, once: its own set (the cameras' block, the scene's depth, the flow map, the foam mask,
/// the light's two pictures) pushed per draw
bool make_flow_pipeline() {
    State& s = st();
    if (s.flow) return true;
    if (s.flow_tried || !make_actor_pipeline()) return false;
    s.flow_tried = true;
    VkDescriptorSetLayoutBinding b[6]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[2] = {2, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[3] = {3, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[4] = {4, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[5] = {5, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 6, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.flow_set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(FlowPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s.flow_set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.flow_layout) != VK_SUCCESS) return false;
    if (!make_motion_redraw(BUILTIN_SPV(DLSS_FLOW_VERT_SPV), BUILTIN_SPV(DLSS_FLOW_FRAG_SPV), s.flow_layout, &s.flow)) {
        s.flow = VK_NULL_HANDLE;
        logf("vk: upscaler: the flow-map water's motion pipeline was not made: its surface keeps the motion under it");
        return false;
    }
    return true;
}

/// A fragment-stage scroll's push constants (shaders/dlss_scroll.vert and .frag)
struct ScrollPush {
    uint64_t now = 0, then = 0;   // (the two frames' corners: 32 bytes each, the position and the UV)
    float jitter_then[2]{};
    uint32_t tolerance = 0;       // (the steps the surface may be behind the scene's depth and still be drawn)
    uint32_t pad = 0;
    float step[2]{};              // (the texture's step in UV since the frame before: scroll_step)
    float pad2[2]{};
};
static_assert(sizeof(ScrollPush) == 48 && sizeof(ScrollPush) <= sizeof(ActorPush), "dlss_scroll.vert's push constants");

/// Its pipeline (actor motion's layout), once; false: none, its draws keep the motion under them
bool make_scroll_pipeline() {
    State& s = st();
    if (s.scroll) return true;
    if (s.scroll_tried || !make_actor_pipeline()) return false;
    s.scroll_tried = true;
    if (!make_motion_redraw(BUILTIN_SPV(DLSS_SCROLL_VERT_SPV), BUILTIN_SPV(DLSS_SCROLL_FRAG_SPV), s.actor_layout, &s.scroll)) {
        s.scroll = VK_NULL_HANDLE;
        logf("vk: upscaler: the fragment-stage scroll's motion pipeline was not made: its surface keeps the motion under it");
        return false;
    }
    return true;
}

/// A scrolled texture's step in UV from the frame before (`then`) to this one: the clock's step x the speed. The clock is a
/// cycle of 1, so its step is taken the nearer way round FIRST: when the clock starts again the step is the same small one
/// as every frame. (Multiplied first, a speed that is no whole number, as the mean of two layers' speeds, gave a step of up
/// to half a texture repeat in that one frame: one made frame smeared about every 10 s.) True: it slides
static bool scroll_step(const CaptureScroll& now, const CaptureScroll& then, float step[2]) {
    double d = (double)now.clock - (double)then.clock;
    d -= std::nearbyint(d);
    if (!std::isfinite(d)) d = 0;
    step[0] = (float)(d * now.speed[0]), step[1] = (float)(d * now.speed[1]);
    return step[0] != 0 || step[1] != 0;
}

/// The three arenas the captures go into, once (false: none, nothing is captured)
bool make_capture_arenas(State& s) {
    if (s.arenas_tried) return s.arenas[0].buffer != VK_NULL_HANDLE;
    s.arenas_tried = true;
    for (auto& a : s.arenas) {
        if (!create_device_buffer(kCaptureArena, VK_BUFFER_USAGE_TRANSFORM_FEEDBACK_BUFFER_BIT_EXT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                                     VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                  a.buffer, a.memory)) {
            for (auto& b : s.arenas)
                if (b.buffer) destroy_buffer(b.buffer, b.memory), b = {};
            logf("vk: upscaler: no memory for the motion capture: nothing is captured");
            return false;
        }
        a.address = device_address({a.buffer, 0, kCaptureArena, 0});
    }
    logf("vk: upscaler: the motion capture's buffers made (3 x %llu MB)", (unsigned long long)(kCaptureArena >> 20));
    return true;
}

/// Whether the captures that wait were taken in another frame than `frame` (its upscale did not run): not this frame's
static bool capture_stale(bool waiting, uint64_t taken_frame, uint64_t frame) {
    return waiting && taken_frame != frame;
}

/// Whether the frame's captures were moved to the kept frame already (a second upscale in the frame `frame`): none are
/// waiting, and the kept ones are this frame's
static bool capture_taken_already(bool none_waiting, int kept_arena, uint64_t kept_frame, uint64_t frame) {
    return none_waiting && kept_arena >= 0 && kept_frame == frame;
}

/// The frame's captured draws (temporal_capture_take) paired with the frame before's (the same model key and n-th draw, the
/// same corners, captured at the frame `last`; history: the engine has that frame) and drawn into the motion image over the
/// camera's and the actors' motion: each pixel where the draw is what the scene shows (cam's depth) gets the move of its
/// corners from the frame before's clip positions to this frame's, each frame's own jitter taken off. This frame's captures
/// are kept for the next. With the chain's lock held, after actor_motion. Returns the draws drawn
int capture_motion(VkCommandBuffer cmd, const Camera& cam, uint32_t rw, uint32_t rh, VkImageView dview, bool history, uint64_t last) {
    State& s = st();
    // (captures of an earlier frame that no upscale took: temporal_capture_take drops them at the frame's first listed
    // draw, and a frame with no listed draw has none. Kept, they would be drawn as this frame's)
    if (capture_stale(!s.captures.empty(), s.captures_frame, texture_frame_no()))
        s.capture_stale += s.captures.size(), s.captures.clear(), s.arena_used = 0;
    if (s.captures.empty() && s.captures_then.arena < 0) return 0;
    // (the engine's second evaluation of one frame, after one that failed: the frame's captures were taken at the first.
    // They stay what the next frame pairs with; taken again here they would be an empty frame, and two frames would
    // have no captured motion)
    if (capture_taken_already(s.captures.empty(), s.captures_then.arena, s.captures_then.frame, texture_frame_no())) return 0;
    State::CaptureFrame now;
    now.captures = std::move(s.captures);
    s.captures.clear();
    now.arena = s.arena_at, now.frame = texture_frame_no();
    now.jitter[0] = cam.jitter[0], now.jitter[1] = cam.jitter[1];
    s.arena_at = (s.arena_at + 1) % 3, s.arena_used = 0;
    State::CaptureFrame then = std::move(s.captures_then);
    s.captures_then = now;
    s.capture_frames++;
    if (s.capture_frames % kCaptureTell == 0)
        logf("vk: upscaler: motion capture: %llu draws captured in the last %llu frames, %llu drawn with the frame before's, "
             "%llu of frames with no upscale dropped",
             (unsigned long long)s.capture_taken, (unsigned long long)kCaptureTell, (unsigned long long)s.capture_drawn,
             (unsigned long long)s.capture_stale),
            s.capture_taken = s.capture_drawn = s.capture_stale = 0;
    if (s.capture_frames % kCaptureTell == 0 && s.flow_drawn)
        logf("vk: upscaler: motion capture: flow-map waters in the last %llu frames: %llu draws, %llu with their slide; without: "
             "%llu no picture under the water of their frame, %llu none over it, %llu drawn into another target",
             (unsigned long long)kCaptureTell, (unsigned long long)s.flow_drawn, (unsigned long long)s.flow_slid,
             (unsigned long long)s.flow_no_under, (unsigned long long)s.flow_no_over, (unsigned long long)s.flow_other),
            s.flow_drawn = s.flow_slid = s.flow_no_under = s.flow_no_over = s.flow_other = 0;
    if (!history || then.arena < 0 || then.frame != last || now.captures.empty() || !make_capture_pipeline()) return 0;
    std::unordered_map<uint64_t, const State::Capture*> before;
    for (const auto& c : then.captures) before[c.key] = &c;
    // (the gate: the same positions the game drew, so its depth is the scene's but for rounding; actor motion's steps)
    static const uint32_t tolerance =
        settings_start().dlss_actor_tolerance > 0 ? (uint32_t)(settings_start().dlss_actor_tolerance - 1) : 64u;
    std::vector<CapturePush> draws;
    std::vector<uint32_t> counts;
    struct FlowDraw {
        FlowPush push;
        VkDescriptorImageInfo map, foam;
        uint32_t count;
    };
    std::vector<FlowDraw> flows;
    struct ScrollDraw {
        ScrollPush push;
        uint32_t count;
    };
    std::vector<ScrollDraw> scrolls;
    // (a flow-map water's light: its two pictures, temporal_flow_under's and temporal_flow_over's)
    const bool light = flow_light_ready(s.flow_under.view && s.flow_over.view, s.flow_under_frame, s.flow_over_frame, now.frame);
    for (const auto& c : now.captures) {
        // (a capture into another depth target than the scene's is another view's, but for a scroll's: the game's lit pass
        // draws the scene again into a depth target object of its own, and a scrolled surface drawn there (the falls' sheet)
        // is tested against the scene's depth like one drawn after the solid scene)
        if (c.depth != cam.depth && !c.scroll) continue;
        const auto it = before.find(c.key);
        if (it == before.end() || it->second->corners != c.corners || it->second->stride != c.stride) continue;
        const uint64_t at_now = s.arenas[now.arena].address + c.at, at_then = s.arenas[then.arena].address + it->second->at;
        if (c.scroll) {   // (a fragment-stage scroll: the surface's motion and its texture's slide, shaders/dlss_scroll.frag)
            ScrollDraw sd{};
            sd.push.now = at_now, sd.push.then = at_then;
            sd.push.jitter_then[0] = then.jitter[0], sd.push.jitter_then[1] = then.jitter[1];
            sd.push.tolerance = tolerance;
            if (it->second->scroll) scroll_step(c.sc, it->second->sc, sd.push.step);
            sd.count = c.corners;
            scrolls.push_back(sd);
            continue;
        }
        if (c.flow) {   // (a flow-map water: the surface's motion and its ripples' slide, shaders/dlss_flow.frag)
            FlowDraw f{};
            f.push.now = at_now, f.push.then = at_then;
            f.push.jitter_then[0] = then.jitter[0], f.push.jitter_then[1] = then.jitter[1];
            f.push.tolerance = tolerance;
            // (each layer's phase step since the frame before: flow_phase_step)
            const float then_time = it->second->fl.time;
            const float dphase = flow_phase_step(c.fl.rate, c.fl.time, then_time);
            f.push.k = -c.fl.strength * dphase;
            f.push.face = c.fl.face;
            float dfoam = 0.0f;
            if (c.fl.foam.imageView) {   // (the foam layer: its own step, and where its mask is looked up now)
                dfoam = flow_phase_step(c.fl.foam_rate, c.fl.time, then_time);
                f.push.foam_k = -c.fl.foam_strength * dfoam;
                const double turns = (double)c.fl.foam_rate * (double)c.fl.time;
                f.push.foam_phase = (float)(turns - std::floor(turns));
                f.push.foam_reach = c.fl.foam_strength * c.fl.foam_scale, f.push.foam_scale = c.fl.foam_scale;
            }
            static std::atomic<int> said{0};   // (each flow draw's step in every kCaptureTell-th frame, 8 lines a run)
            if (s.capture_frames % kCaptureTell == 1 && said++ < 8)
                logf("vk: upscaler: motion capture: flow-map water: time step %.7f, rate %.0f, phase step %.4f a frame, k %.5f; "
                     "its foam: rate %.0f, phase step %.4f, k %.5f",
                     c.fl.time - then_time, c.fl.rate, dphase, f.push.k, c.fl.foam_rate, dfoam, f.push.foam_k);
            // (no foam layer: the flow map stands in at its binding, and the shader gives it no weight)
            f.map = c.fl.map, f.foam = c.fl.foam.imageView ? c.fl.foam : c.fl.map, f.count = c.corners;
            // (the light rule: the slide by the surface's share of the pixel's light, over the ramp. Without both pictures
            // of this frame the slide is not written; the shader then reads neither)
            f.push.share_lo = kFlowShareLo, f.push.share_hi = kFlowShareHi;
            if (!light || !c.fl.lit) f.push.k = f.push.foam_k = 0.0f, f.push.share_lo = f.push.share_hi = 0.0f;
            s.flow_drawn++;
            if (light && c.fl.lit) s.flow_slid++;
            else if (light) s.flow_other++;
            else if (s.flow_under_frame != now.frame) s.flow_no_under++;
            else s.flow_no_over++;
            flows.push_back(f);
            continue;
        }
        CapturePush p;
        p.now = at_now, p.then = at_then;
        p.jitter_then[0] = then.jitter[0], p.jitter_then[1] = then.jitter[1];
        p.tolerance = tolerance;
        draws.push_back(p);
        counts.push_back(c.corners);
    }
    if (!flows.empty() && !make_flow_pipeline()) flows.clear();
    if (!scrolls.empty() && !make_scroll_pipeline()) scrolls.clear();
    if (draws.empty() && flows.empty() && scrolls.empty()) return 0;
    // (the cameras' block, as actor motion's: this frame's jitter and the render size for the fragment stage)
    State::Upload& u = s.capture_uploads[s.capture_upload_at];
    s.capture_upload_at = (s.capture_upload_at + 1) % (int)(sizeof s.capture_uploads / sizeof s.capture_uploads[0]);
    if (!u.buffer && !create_buffer_cached(dlss_actor::kHeadWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, u.buffer, u.memory, &u.map))
        return u = {}, 0;
    float* head = (float*)u.map;
    std::memset(head, 0, dlss_actor::kHeadWords * 4);
    head[32] = cam.jitter[0], head[33] = cam.jitter[1], head[34] = (float)rw, head[35] = (float)rh;
    flush_mapped(u.memory, dlss_actor::kHeadWords * 4);
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFORM_FEEDBACK_BIT_EXT, VK_ACCESS_2_TRANSFORM_FEEDBACK_WRITE_BIT_EXT,
                  VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT, VK_ACCESS_2_SHADER_READ_BIT);   // (the captures written)
    // (the motion image: actor motion's pass drew into it just before, and this pass loads it and draws over it)
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                  VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = s.motion.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {rw, rh}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
    vkCmdBeginRendering(cmd, &ri);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.capture);
    const VkViewport viewport{0, 0, (float)rw, (float)rh, 0.0f, 1.0f};
    const VkRect2D scissor{{0, 0}, {rw, rh}};
    vkCmdSetViewport(cmd, 0, 1, &viewport);
    vkCmdSetScissor(cmd, 0, 1, &scissor);
    const VkDescriptorBufferInfo bi{u.buffer, 0, dlss_actor::kHeadWords * 4};
    const VkDescriptorImageInfo ii{s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL};
    VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[0].pBufferInfo = &bi;
    w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    w[1].pImageInfo = &ii;
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor_layout, 0, 2, w);
    for (size_t i = 0; i < draws.size(); i++) {   // (vertex i is corner i of both captures)
        vkCmdPushConstants(cmd, s.actor_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof draws[i], &draws[i]);
        vkCmdDraw(cmd, counts[i], 1, 0, 0);
    }
    if (!flows.empty()) {   // (after the others: a flow-map water's own pipeline, its flow map pushed with each draw)
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.flow);
        VkWriteDescriptorSet fw[6]{w[0], w[1], {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET},
                                   {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        for (const auto& f : flows) {
            fw[2].dstBinding = 2, fw[2].descriptorCount = 1, fw[2].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            fw[2].pImageInfo = &f.map;
            fw[3].dstBinding = 3, fw[3].descriptorCount = 1, fw[3].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            fw[3].pImageInfo = &f.foam;
            // (the light's two pictures; not this frame's: the flow map stands in at their bindings, unread)
            const bool read = f.push.share_hi > 0.0f;   // (this frame's pictures, of this draw's target)
            const VkDescriptorImageInfo under = read ? VkDescriptorImageInfo{s.linear, s.flow_under.view, VK_IMAGE_LAYOUT_GENERAL} : f.map;
            const VkDescriptorImageInfo over = read ? VkDescriptorImageInfo{s.linear, s.flow_over.view, VK_IMAGE_LAYOUT_GENERAL} : f.map;
            fw[4].dstBinding = 4, fw[4].descriptorCount = 1, fw[4].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            fw[4].pImageInfo = &under;
            fw[5].dstBinding = 5, fw[5].descriptorCount = 1, fw[5].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            fw[5].pImageInfo = &over;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.flow_layout, 0, 6, fw);
            vkCmdPushConstants(cmd, s.flow_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof f.push, &f.push);
            vkCmdDraw(cmd, f.count, 1, 0, 0);
        }
    }
    if (!scrolls.empty()) {   // (a scroll's own pipeline, actor motion's layout: its set pushed again after the flow's)
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.scroll);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor_layout, 0, 2, w);
        for (const auto& m : scrolls) {
            vkCmdPushConstants(cmd, s.actor_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof m.push, &m.push);
            vkCmdDraw(cmd, m.count, 1, 0, 0);
        }
    }
    vkCmdEndRendering(cmd);
    // (the arenas read here are written again by later captures, two frames on: those wait for these reads)
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT, VK_ACCESS_2_SHADER_READ_BIT,
                  VK_PIPELINE_STAGE_2_TRANSFORM_FEEDBACK_BIT_EXT, VK_ACCESS_2_TRANSFORM_FEEDBACK_WRITE_BIT_EXT);
    s.capture_drawn += draws.size() + flows.size() + scrolls.size();
    return (int)(draws.size() + flows.size() + scrolls.size());
}

// ---- (longshot, #1449) the simulated turf's motion: the grass around Link, each blade paired by its root (dlss_turf.h) ----

using TurfPush = dlss_turf::Push;

/// RX_VK_DLSS_TURF (dlss_turf::parse_switch), read once; the first call says what it is
const dlss_turf::Switch& turf_switch() {
    static const dlss_turf::Switch sw = [] {
        const char* env = getenv("RX_VK_DLSS_TURF");
        const dlss_turf::Switch v = dlss_turf::parse_switch(env);
        if (!v.on) logf("vk: upscaler: turf motion: off (RX_VK_DLSS_TURF=%s)", env);
        else if (v.show) logf("vk: upscaler: turf motion: every pixel it draws gets one fixed motion (RX_VK_DLSS_TURF=show)");
        else if (v.reach > 0)
            logf("vk: upscaler: turf motion: blades within %.1f units of the camera (%s)", v.reach,
                 v.reach == dlss_turf::kDefaultReach ? "the default; RX_VK_DLSS_TURF=all: every blade" : "RX_VK_DLSS_TURF");
        else logf("vk: upscaler: turf motion: every blade (RX_VK_DLSS_TURF=all)");
        return v;
    }();
    return sw;
}

/// The turf pass's work buffer and its two pipelines, once (false: none, the turf keeps the motion under it)
bool make_turf(State& s) {
    if (s.turf_tried) return s.turf_draw != VK_NULL_HANDLE;
    s.turf_tried = true;
    const auto undo = [&](const char* why) {
        if (s.turf_work.buffer) destroy_buffer(s.turf_work.buffer, s.turf_work.memory), s.turf_work = {};
        s.turf_draw = VK_NULL_HANDLE;
        logf("vk: upscaler: turf motion: %s: the turf keeps the camera's motion", why);
        return false;
    };
    if (!create_device_buffer(dlss_turf::kWorkBytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                                                         VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                              s.turf_work.buffer, s.turf_work.memory))
        return undo("no memory for its work buffer");
    const VkDescriptorType types[5] = {VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                                       VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER};
    if (!make_pipeline(BUILTIN_SPV_ARGS(DLSS_TURF_KEYS_COMP_SPV), types, 5, sizeof(TurfPush), s.turf_keys_set, s.turf_keys_layout,
                       s.turf_keys))
        return undo("its table pass was not made");
    // (the draw's set: the cameras' block, the scene's depth, the pool's records, its header, the frame before's table)
    VkDescriptorSetLayoutBinding b[5]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[2] = {2, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    b[3] = {3, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    b[4] = {4, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 5, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.turf_set) != VK_SUCCESS) return undo("its draw's set was not made");
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(TurfPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s.turf_set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.turf_layout) != VK_SUCCESS) return undo("its draw's layout was not made");
    if (!make_motion_redraw(BUILTIN_SPV(DLSS_TURF_VERT_SPV), BUILTIN_SPV(DLSS_TURF_FRAG_SPV), s.turf_layout, &s.turf_draw))
        return undo("its draw's pipeline was not made");
    return true;
}

/// The two tables with 2^want slots or more (dlss_turf::slots_for of the frame's pools; never made smaller). False:
/// none. Tables made anew hold nothing of the frame before: the next frame pairs with none. When there is no memory
/// for larger ones the smaller stay, and the blades that find no room in them keep the camera's motion
bool turf_tables_fit(State& s, uint32_t want) {
    if (s.turf_tables[0].buffer && s.turf_slots >= want) return true;
    State::TurfBuffer made[2];
    for (auto& t : made)
        if (!create_device_buffer(dlss_turf::table_bytes(want), VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                                  t.buffer, t.memory)) {
            for (auto& x : made)
                if (x.buffer) destroy_buffer(x.buffer, x.memory);
            static std::atomic<int> said{0};
            if (said++ < 4)
                logf("vk: upscaler: turf motion: no memory for 2 tables of %llu MB: %s", (unsigned long long)(dlss_turf::table_bytes(want) >> 20),
                     s.turf_tables[0].buffer ? "the smaller ones stay" : "the turf keeps the camera's motion");
            return s.turf_tables[0].buffer != VK_NULL_HANDLE;
        }
    for (int i = 0; i < 2; i++) {
        const State::TurfBuffer gone = s.turf_tables[i];
        if (gone.buffer) later([gone] { destroy_buffer(gone.buffer, gone.memory); });
        s.turf_tables[i] = made[i];
    }
    s.turf_slots = want, s.turf_then_frame = 0;
    logf("vk: upscaler: turf motion: 2 tables of %llu MB made (2^%u slots)", (unsigned long long)(dlss_turf::table_bytes(want) >> 20), want);
    return true;
}

/// What a noted turf draw's blades go by (dlss_turf::Frame)
static dlss_turf::Frame turf_frame_of(const TurfDraw& t) {
    dlss_turf::Frame f;
    std::memcpy(f.eye, t.eye, sizeof f.eye), std::memcpy(f.origin, t.origin, sizeof f.origin);
    std::memcpy(f.shape, t.shape, sizeof f.shape);
    f.unfaded = t.unfaded;
    return f;
}

/// The frame's noted turf draws (temporal_turf_note), one a pool (dlss_turf::pick). Each pool's blades put their
/// directions into this frame's table by their roots (shaders/dlss_turf_keys.comp), and are then drawn into the motion
/// image over the camera's, the actors' and the captures' motion, each blade's corners made for this frame and, with
/// the direction the frame before's table has for its root, for that frame (shaders/dlss_turf.vert): a pixel where a
/// blade is what the scene shows (cam's depth) gets the move of its corners. This frame's table is kept for the next
/// (made at the frame `last`: that is the one paired with; history: the engine has that frame). before: the frame
/// before's camera without its jitter. With the chain's lock held, after capture_motion. Returns the pools drawn
int turf_motion(VkCommandBuffer cmd, const Camera& cam, const float* before, uint32_t rw, uint32_t rh, VkImageView dview, bool history,
                uint64_t last) {
    State& s = st();
    const uint64_t frame = texture_frame_no();
    // (draws noted in an earlier frame, whose upscale did not run: not this frame's)
    if (s.turf_frame != frame) s.turf.clear();
    if (s.turf.empty()) return 0;
    std::vector<TurfDraw> noted = std::move(s.turf);
    s.turf.clear();
    // (the engine's second evaluation of one frame: its table is made, and stays what the next frame pairs with)
    if (s.turf_then_frame == frame) return 0;
    const dlss_turf::Switch& sw = turf_switch();
    if (!sw.on || !make_turf(s)) return 0;
    std::vector<uint64_t> pools;
    std::vector<bool> scene;
    for (const TurfDraw& t : noted) pools.push_back(t.pool), scene.push_back(t.depth == cam.depth);
    const std::vector<size_t> picked = dlss_turf::pick(pools, scene);
    uint64_t room = 0;   // (the records the frame's pools can hold: the tables are twice that or more)
    for (const size_t i : picked) room += noted[i].capacity;
    if (!turf_tables_fit(s, dlss_turf::slots_for(room))) return 0;
    const uint64_t table_bytes = dlss_turf::table_bytes(s.turf_slots);
    const bool pair = dlss_turf::paired(history, s.turf_then_frame, last);
    // (the gate: actor motion's steps; the corners are made again here, not read as the game drew them)
    static const uint32_t tolerance =
        settings_start().dlss_actor_tolerance > 0 ? (uint32_t)(settings_start().dlss_actor_tolerance - 1) : 64u;
    const State::TurfBuffer& table_now = s.turf_tables[s.turf_at];
    const State::TurfBuffer& table_then = s.turf_tables[s.turf_at ^ 1];
    vkCmdFillBuffer(cmd, table_now.buffer, 0, table_bytes, 0);
    vkCmdFillBuffer(cmd, s.turf_work.buffer, 0, dlss_turf::kWorkBytes, 0);
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.turf_keys);
    std::vector<TurfPush> pushes;
    std::array<std::array<TurfDraw, dlss_turf::kPoolsMost>, 2> kept{};
    uint32_t of_kind[2] = {0, 0};   // (each kind's pools so far this frame: the next one's order; kPoolsMost at most)
    size_t to_draw = 0;
    for (size_t n = 0; n < picked.size(); n++) {
        const TurfDraw& t = noted[picked[n]];
        const uint32_t kind = t.type & 1, order = of_kind[kind]++;
        const TurfDraw& was = s.turf_then[kind][order];
        const dlss_turf::Frame goes = turf_frame_of(t), went = turf_frame_of(was);
        TurfPush p = dlss_turf::push(goes, pair && was.pool ? &went : nullptr, (uint32_t)n, s.turf_slots, sw);
        p.records_at = t.records_at, p.count_at = t.count_at, p.capacity = t.capacity, p.type = t.type;
        p.cut = t.cut, p.tolerance = tolerance;
        to_draw += (p.mode & dlss_turf::kPaired) != 0;
        if (!scene[picked[n]]) s.turf_off_scene++;
        const VkDescriptorBufferInfo bi[5] = {{t.records, t.records_offset, t.records_range},
                                              {t.header, t.header_offset, t.header_range},
                                              {table_now.buffer, 0, table_bytes},
                                              {table_then.buffer, 0, table_bytes},
                                              {s.turf_work.buffer, 0, dlss_turf::kWorkBytes}};
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[i].pBufferInfo = &bi[i];
        }
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.turf_keys_layout, 0, 5, w);
        vkCmdPushConstants(cmd, s.turf_keys_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof p, &p);
        vkCmdDispatch(cmd, (t.capacity + 63) / 64, 1, 1);
        kept[kind][order] = t;
        pushes.push_back(p);
    }
    // (the table, the counts and the draws' arguments written: the draw reads them, and the counts are copied out)
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT | VK_ACCESS_2_TRANSFER_READ_BIT);
    {   // (the counts, for the log: read back from the ring's oldest copy, six frames on, then this frame's copied into it)
        State::Upload& c = s.turf_counts[s.turf_counts_at];
        s.turf_counts_at = (s.turf_counts_at + 1) % (int)(sizeof s.turf_counts / sizeof s.turf_counts[0]);
        if (c.buffer) {
            invalidate_mapped(c.memory, dlss_turf::kCountWords * 4);
            const uint32_t* w = (const uint32_t*)c.map;
            for (int k = 0; k < 7; k++) s.turf_sum[k] += w[k];
            s.turf_read++;
        } else if (!create_buffer_cached(dlss_turf::kCountWords * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, c.buffer, c.memory, &c.map)) {
            c = {};
        }
        if (c.buffer) {
            const VkBufferCopy region{0, 0, dlss_turf::kCountWords * 4};
            vkCmdCopyBuffer(cmd, s.turf_work.buffer, c.buffer, 1, &region);
        }
    }
    s.turf_frames++, s.turf_pools += picked.size();
    if (!to_draw) s.turf_unpaired++;
    if (of_kind[0] > 1 || of_kind[1] > 1) s.turf_two_of_a_kind++;
    if (s.turf_frames % kCaptureTell == 0) {
        const double n = s.turf_read ? (double)s.turf_read : 1.0;
        logf("vk: upscaler: turf motion: in the last %llu frames %llu pools taken, %llu drawn, %llu frames with no frame before to "
             "pair with, %llu pools drawn into another depth target than the scene's, %llu frames with two pools of one kind (each "
             "paired by its order among them); a frame's blades: %.0f in the pools, %.0f in "
             "reach, %.0f kept (%.0f had no room in the table, %.0f shared a slot's tag with another and are not paired), %.0f "
             "found in the frame before's table, %.0f of those leaning another way",
             (unsigned long long)kCaptureTell, (unsigned long long)s.turf_pools, (unsigned long long)s.turf_drawn,
             (unsigned long long)s.turf_unpaired, (unsigned long long)s.turf_off_scene, (unsigned long long)s.turf_two_of_a_kind,
             s.turf_sum[0] / n, s.turf_sum[1] / n, s.turf_sum[2] / n, s.turf_sum[3] / n, s.turf_sum[6] / n, s.turf_sum[4] / n,
             s.turf_sum[5] / n);
        s.turf_pools = s.turf_drawn = s.turf_unpaired = s.turf_off_scene = s.turf_read = s.turf_two_of_a_kind = 0;
        for (auto& v : s.turf_sum) v = 0;
    }
    // (this frame's table and what its blades went by are the next frame's "before")
    s.turf_then = kept;
    s.turf_then_frame = frame, s.turf_at ^= 1;
    int drawn = 0;
    State::Upload& u = s.turf_uploads[s.turf_upload_at];
    if (to_draw) {
        s.turf_upload_at = (s.turf_upload_at + 1) % (int)(sizeof s.turf_uploads / sizeof s.turf_uploads[0]);
        if (!u.buffer && !create_buffer_cached(dlss_actor::kHeadWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, u.buffer, u.memory, &u.map))
            u = {}, to_draw = 0;
    }
    if (to_draw) {
        // (the cameras' block, as actor motion's: this frame's camera with its jitter, the frame before's without)
        float* head = (float*)u.map;
        std::memcpy(head, cam.current, 64);
        std::memcpy(head + 16, before, 64);
        head[32] = cam.jitter[0], head[33] = cam.jitter[1], head[34] = (float)rw, head[35] = (float)rh;
        flush_mapped(u.memory, dlss_actor::kHeadWords * 4);
        // (the motion image: the passes before drew into it, and this one loads it and draws over it)
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                      VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
        VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
        ca.imageView = s.motion.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
        ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
        ri.renderArea = {{0, 0}, {rw, rh}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
        vkCmdBeginRendering(cmd, &ri);
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.turf_draw);
        const VkViewport viewport{0, 0, (float)rw, (float)rh, 0.0f, 1.0f};
        const VkRect2D scissor{{0, 0}, {rw, rh}};
        vkCmdSetViewport(cmd, 0, 1, &viewport);
        vkCmdSetScissor(cmd, 0, 1, &scissor);
        const VkDescriptorBufferInfo hi{u.buffer, 0, dlss_actor::kHeadWords * 4};
        const VkDescriptorImageInfo ii{s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL};
        for (size_t n = 0; n < picked.size(); n++) {
            if (!(pushes[n].mode & dlss_turf::kPaired)) continue;   // (no blade of its kind in the frame before: nothing to pair)
            const TurfDraw& t = noted[picked[n]];
            const VkDescriptorBufferInfo bi[3] = {{t.records, t.records_offset, t.records_range},
                                                  {t.header, t.header_offset, t.header_range},
                                                  {table_then.buffer, 0, table_bytes}};
            VkWriteDescriptorSet w[5]{};
            for (uint32_t i = 0; i < 5; i++) {
                w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
                w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            }
            w[0].pBufferInfo = &hi;
            w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, w[1].pImageInfo = &ii;
            w[2].pBufferInfo = &bi[0], w[3].pBufferInfo = &bi[1], w[4].pBufferInfo = &bi[2];
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.turf_layout, 0, 5, w);
            vkCmdPushConstants(cmd, s.turf_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof pushes[n], &pushes[n]);
            // (its vertices: the pool's count x the kind's, as dlss_turf_keys.comp wrote them for this pool)
            vkCmdDrawIndirect(cmd, s.turf_work.buffer, (dlss_turf::kCountWords + (VkDeviceSize)n * 4) * 4, 1, sizeof(VkDrawIndirectCommand));
            drawn++;
        }
        vkCmdEndRendering(cmd);
        s.turf_drawn += (uint64_t)drawn;
    }
    // (the tables and the work buffer read here are filled again by the next frame's pass: that waits for these reads)
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT | VK_ACCESS_2_TRANSFER_READ_BIT,
                  VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT);
    return drawn;
}

// ---- (longshot, #1449) the mesh capture: a mesh program's corners of two runs, paired by its mesh workgroups (dlss_meshcap.h) ----

/// RX_VK_DLSS_MESHCAP (dlss_meshcap.h kDefault): the mesh programs captured, as key prefixes; read once
struct MeshcapList {
    std::vector<std::pair<uint64_t, uint64_t>> keys;   // (value, mask) of each prefix
};
const MeshcapList& meshcap_list() {
    static const MeshcapList l = [] {
        MeshcapList c;
        const char* env = getenv("RX_VK_DLSS_MESHCAP");
        const std::string list = env ? env : dlss_meshcap::kDefault;
        if (list == "0" || list == "-") {
            logf("vk: upscaler: mesh capture: off (RX_VK_DLSS_MESHCAP=%s)", list.c_str());
            return c;
        }
        for (size_t q = 0; q <= list.size();) {
            size_t e = list.find(',', q);
            if (e == std::string::npos) e = list.size();
            const std::string part = list.substr(q, std::min<size_t>(e - q, 16));
            q = e + 1;
            if (part.empty() || part.find_first_not_of("0123456789abcdefABCDEF") != std::string::npos) continue;
            const size_t n = part.size();
            c.keys.push_back({strtoull(part.c_str(), nullptr, 16) << (4 * (16 - n)), n == 16 ? ~0ull : ~(~0ull >> (4 * n))});
        }
        logf("vk: upscaler: mesh capture: %zu program key prefixes%s", c.keys.size(),
             env ? " (RX_VK_DLSS_MESHCAP)" : " (the decorative short blades; RX_VK_DLSS_MESHCAP names others)");
        return c;
    }();
    return l;
}

/// Its set 1 (mesh_capture_spirv.h), its arenas, the copies of c4 and c5 and the runs' parameters (a ring of
/// dlss_meshcap::kRing frames, host visible), the descriptor sets (two a frame), and the upscale's pipeline, once (false:
/// none)
bool make_meshcap(State& s) {
    if (s.meshcap_tried) return s.meshcap_ready;
    s.meshcap_tried = true;
    // (a failure part way lets go of what was made before it: the capture is off for good then, and holds nothing)
    const auto no = [&](const char* why) {
        const auto pipe = [](VkPipeline& p) { if (p) vkDestroyPipeline(dev.device, p, nullptr), p = VK_NULL_HANDLE; };
        const auto layout = [](VkPipelineLayout& l) { if (l) vkDestroyPipelineLayout(dev.device, l, nullptr), l = VK_NULL_HANDLE; };
        const auto set = [](VkDescriptorSetLayout& l) { if (l) vkDestroyDescriptorSetLayout(dev.device, l, nullptr), l = VK_NULL_HANDLE; };
        pipe(s.meshcap_count), layout(s.meshcap_count_layout), set(s.meshcap_count_set);
        pipe(s.meshcap_draw), layout(s.meshcap_layout), set(s.meshcap_draw_set);
        for (auto& c : s.meshcap_copies)
            if (c.buffer) destroy_buffer(c.buffer, c.memory), c = {};
        for (auto& a : s.meshcap_arenas)
            if (a.buffer) destroy_buffer(a.buffer, a.memory), a = {};
        if (s.meshcap_pool) vkDestroyDescriptorPool(dev.device, s.meshcap_pool, nullptr), s.meshcap_pool = VK_NULL_HANDLE;   // (its sets with it)
        for (auto& r : s.meshcap_sets) r[0] = r[1] = VK_NULL_HANDLE;
        set(s.meshcap_set);
        logf("vk: upscaler: mesh capture: %s: the captured programs keep the motion under them", why);
        return false;
    };
    if (!dev.vk12.bufferDeviceAddress || !dev.features.shaderInt64) return no("no buffer device addresses or 64-bit integers");
    // (c4's and c5's copies are bound as uniform blocks of dlss_meshcap::kCopyBytes: a device that binds less has no
    // capture (every GPU with mesh shaders binds 64 KB or more; the fresh review 2 on #4044 asked that it be checked))
    if (dev.props.limits.maxUniformBufferRange < dlss_meshcap::kCopyBytes) return no("its uniform blocks are smaller than c4's copy");
    VkDescriptorSetLayoutBinding b[4]{};
    const VkShaderStageFlags stages = VK_SHADER_STAGE_TASK_BIT_EXT | VK_SHADER_STAGE_MESH_BIT_EXT;
    b[0] = {mesh_capture_spirv::kArena, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, stages, nullptr};
    b[1] = {mesh_capture_spirv::kC4, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1, stages, nullptr};
    b[2] = {mesh_capture_spirv::kC5, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1, stages, nullptr};
    b[3] = {mesh_capture_spirv::kParams, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1, stages, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.bindingCount = 4, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.meshcap_set) != VK_SUCCESS) return no("its set layout was not made");
    // (two sets a ring slot, each with the arena and three uniform blocks)
    constexpr uint32_t kSets = dlss_meshcap::kRing * 2;
    const VkDescriptorPoolSize sizes[2] = {{VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, kSets}, {VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, kSets * 3}};
    VkDescriptorPoolCreateInfo pi{VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
    pi.maxSets = kSets, pi.poolSizeCount = 2, pi.pPoolSizes = sizes;
    if (vkCreateDescriptorPool(dev.device, &pi, nullptr, &s.meshcap_pool) != VK_SUCCESS) return no("its descriptor pool was not made");
    VkDescriptorSetLayout layouts[kSets];
    for (auto& l : layouts) l = s.meshcap_set;
    VkDescriptorSetAllocateInfo ai{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
    ai.descriptorPool = s.meshcap_pool, ai.descriptorSetCount = kSets, ai.pSetLayouts = layouts;
    if (vkAllocateDescriptorSets(dev.device, &ai, &s.meshcap_sets[0][0]) != VK_SUCCESS) return no("its descriptor sets were not made");
    const uint64_t bytes = dlss_meshcap::kLayout.words * 4;
    for (auto& a : s.meshcap_arenas) {
        // (transfer source: its first words are copied out for the status line, meshcap_motion)
        if (!create_device_buffer(bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT |
                                             VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT |
                                             VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                  a.buffer, a.memory))
            return no("no memory for its arenas");
        a.address = device_address({a.buffer, 0, bytes, 0});
    }
    for (auto& c : s.meshcap_copies)
        if (!create_buffer_cached(kMeshcapCopyBytes, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, c.buffer, c.memory, &c.map))
            return no("no memory for its copies");
    // (the upscale's pipeline: the cameras' block and the scene's depth, as actor motion's, with push constants of its own)
    VkDescriptorSetLayoutBinding d[2]{};
    d[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    d[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo dl{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    dl.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    dl.bindingCount = 2, dl.pBindings = d;
    if (vkCreateDescriptorSetLayout(dev.device, &dl, nullptr, &s.meshcap_draw_set) != VK_SUCCESS) return no("its draw's set was not made");
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(dlss_meshcap::Push)};
    VkPipelineLayoutCreateInfo pl{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pl.setLayoutCount = 1, pl.pSetLayouts = &s.meshcap_draw_set, pl.pushConstantRangeCount = 1, pl.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pl, nullptr, &s.meshcap_layout) != VK_SUCCESS) return no("its draw's layout was not made");
    if (!make_motion_redraw(BUILTIN_SPV(DLSS_MESHCAP_VERT_SPV), BUILTIN_SPV(DLSS_MESHCAP_FRAG_SPV), s.meshcap_layout, &s.meshcap_draw))
        return no("its draw's pipeline was not made");
    if (!make_pipeline(BUILTIN_SPV_ARGS(DLSS_MESHCAP_COUNT_COMP_SPV), nullptr, 0, sizeof(dlss_meshcap::CountPush), s.meshcap_count_set,
                       s.meshcap_count_layout, s.meshcap_count))
        return no("its counts' pipeline was not made");
    s.meshcap_clean[0] = s.meshcap_clean[1] = false;   // (cleared at the first upscale, before any capture runs)
    s.meshcap_ready = true;
    logf("vk: upscaler: mesh capture: 2 arenas of %llu MB made (%u task workgroups, %u slots a run)",
         (unsigned long long)(bytes >> 20), dlss_meshcap::kLayout.max_tasks, dlss_meshcap::kLayout.max_slots);
    return true;
}

/// An arena cleared for its next frame: its counters and its map at zero, its draw arguments' vertex count set. Outside
/// a pass, after every read of it
static void meshcap_clear(VkCommandBuffer cmd, State& s, int i) {
    const dlss_meshcap::Layout& l = dlss_meshcap::kLayout;
    vkCmdFillBuffer(cmd, s.meshcap_arenas[i].buffer, 0, (VkDeviceSize)l.slots_a * 4, 0);
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                  VK_ACCESS_2_TRANSFER_WRITE_BIT);
    const uint32_t vertices = dlss_meshcap::kVerticesPerSlot;
    vkCmdUpdateBuffer(cmd, s.meshcap_arenas[i].buffer, dlss_meshcap::kDrawArgs * 4, 4, &vertices);
    s.meshcap_clean[i] = true;
}

/// The frame's captured runs drawn into the motion image over the passes before (dlss_meshcap.vert): run A's slots with
/// run B's of the same key, B's corners through the reprojection (cam: this frame's camera; before: the frame before's
/// without its jitter). Then every arena used is cleared for its next frame. history: the engine has the frame before;
/// last: the frame it is from (run B's constants are the frame just before's: dlss_meshcap::history_fits).
/// With the chain's lock held, after turf_motion. Returns the arenas drawn
int meshcap_motion(VkCommandBuffer cmd, const Camera& cam, const float* before, uint32_t rw, uint32_t rh, VkImageView dview, bool history,
                   uint64_t last) {
    State& s = st();
    if (!s.meshcap_ready) return 0;
    const uint64_t frame = texture_frame_no();
    int drawn = 0;
    const int at = (int)(frame & 1);
    float reproject[16];
    const bool used = !s.meshcap_clean[at] && s.meshcap_used[at] == frame;
    if (used && dlss_meshcap::history_fits(history, last, frame) && dlss_math::reprojection(cam.current, before, reproject)) {
        State::Upload& u = s.meshcap_uploads[s.meshcap_upload_at];
        s.meshcap_upload_at = (s.meshcap_upload_at + 1) % (int)(sizeof s.meshcap_uploads / sizeof s.meshcap_uploads[0]);
        if (u.buffer || create_buffer_cached(dlss_actor::kHeadWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, u.buffer, u.memory, &u.map)) {
            float* head = (float*)u.map;
            std::memset(head, 0, dlss_actor::kHeadWords * 4);
            head[32] = cam.jitter[0], head[33] = cam.jitter[1], head[34] = (float)rw, head[35] = (float)rh;
            flush_mapped(u.memory, dlss_actor::kHeadWords * 4);
            static const uint32_t tolerance =
                settings_start().dlss_actor_tolerance > 0 ? (uint32_t)(settings_start().dlss_actor_tolerance - 1) : 64u;
            static const bool show = getenv("RX_VK_DLSS_MESHCAP_SHOW") && *getenv("RX_VK_DLSS_MESHCAP_SHOW") == '1';
            dlss_meshcap::Push p;
            std::memcpy(p.reproject, reproject, sizeof p.reproject);
            p.arena = s.meshcap_arenas[at].address;
            p.slots_a = dlss_meshcap::kLayout.slots_a, p.slots_b = dlss_meshcap::kLayout.slots_b, p.map = dlss_meshcap::kLayout.map;
            p.tolerance = tolerance, p.show = show ? 1u : 0u;
            static const float limit = dlss_meshcap::limit_of(getenv("RX_VK_DLSS_MESHCAP_LIMIT"));
            p.limit = limit;
            // (the runs' writes, in the scene's mesh stages: read by the counts, this draw's vertex stage and its indirect
            // arguments)
            stage_barrier(cmd, VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                          VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT |
                              VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                          VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT);
            {   // (the counts for the status line: into the arena's words kStats.., then a host copy of its first words;
                // the ring's oldest copy, six frames old, is summed first)
                dlss_meshcap::CountPush c;
                c.arena = p.arena, c.slots_a = p.slots_a, c.slots_b = p.slots_b, c.map = p.map;
                c.max_slots = dlss_meshcap::kLayout.max_slots, c.half_w = 0.5f * (float)rw, c.half_h = 0.5f * (float)rh, c.limit = limit;
                vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.meshcap_count);
                vkCmdPushConstants(cmd, s.meshcap_count_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof c, &c);
                vkCmdDispatch(cmd, (dlss_meshcap::kLayout.max_slots + 63) / 64, 1, 1);
                // (its counts, copied out next, and the draw's instance count, read by the draw below)
                stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                              VK_PIPELINE_STAGE_2_TRANSFER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
                              VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT);
                State::Upload& h = s.meshcap_stats[s.meshcap_stats_at];
                s.meshcap_stats_at = (s.meshcap_stats_at + 1) % (int)(sizeof s.meshcap_stats / sizeof s.meshcap_stats[0]);
                if (h.buffer) {
                    invalidate_mapped(h.memory, dlss_meshcap::kTrash * 4);
                    const uint32_t* w = (const uint32_t*)h.map;
                    for (uint32_t k = 0; k < dlss_meshcap::kStatWords; k++)
                        s.meshcap_sum[k] = k + 1 == dlss_meshcap::kStatWords ? std::max<uint64_t>(s.meshcap_sum[k], w[dlss_meshcap::kStats + k])
                                                                               : s.meshcap_sum[k] + w[dlss_meshcap::kStats + k];
                    s.meshcap_sum_frames++;
                } else if (!create_buffer_cached(dlss_meshcap::kTrash * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, h.buffer, h.memory, &h.map)) {
                    h = {};
                }
                if (h.buffer) {
                    const VkBufferCopy region{0, 0, dlss_meshcap::kTrash * 4};
                    vkCmdCopyBuffer(cmd, s.meshcap_arenas[at].buffer, h.buffer, 1, &region);
                }
            }
            stage_barrier(cmd, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
                          VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                          VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
            VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
            ca.imageView = s.motion.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
            ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
            VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
            ri.renderArea = {{0, 0}, {rw, rh}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
            vkCmdBeginRendering(cmd, &ri);
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.meshcap_draw);
            const VkViewport viewport{0, 0, (float)rw, (float)rh, 0.0f, 1.0f};
            const VkRect2D scissor{{0, 0}, {rw, rh}};
            vkCmdSetViewport(cmd, 0, 1, &viewport);
            vkCmdSetScissor(cmd, 0, 1, &scissor);
            const VkDescriptorBufferInfo bi{u.buffer, 0, dlss_actor::kHeadWords * 4};
            const VkDescriptorImageInfo ii{s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL};
            VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
            w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[0].pBufferInfo = &bi;
            w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            w[1].pImageInfo = &ii;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.meshcap_layout, 0, 2, w);
            vkCmdPushConstants(cmd, s.meshcap_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof p, &p);
            // (instances: run A's slots, the count pass's dlss_meshcap::instances of run A's counter)
            vkCmdDrawIndirect(cmd, s.meshcap_arenas[at].buffer, dlss_meshcap::kDrawArgs * 4, 1, sizeof(VkDrawIndirectCommand));
            vkCmdEndRendering(cmd);
            drawn = 1;
            s.meshcap_drawn++;
        }
    }
    // (every arena with runs in it is cleared for its next frame: this frame's, and one an earlier frame left, whose
    // upscale did not run)
    bool clears = false;
    for (int i = 0; i < 2; i++) clears |= !s.meshcap_clean[i] && (i == at || s.meshcap_used[i] != frame);
    if (clears) {
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT);
        for (int i = 0; i < 2; i++)
            if (!s.meshcap_clean[i] && (i == at || s.meshcap_used[i] != frame)) meshcap_clear(cmd, s, i);
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
                      VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT);
    }
    if (++s.meshcap_frames % kCaptureTell == 0) {
        const double f = s.meshcap_sum_frames ? (double)s.meshcap_sum_frames : 1.0;
        const uint64_t* m = s.meshcap_sum;
        logf("vk: upscaler: mesh capture: in the last %llu frames %llu programs' draws captured twice, %llu frames drawn, %llu "
             "draws without the frame before's constants, %llu without a clean arena, %llu later draws of a frame not captured "
             "(the camera's motion); a frame's slots: %.0f, %.0f with no partner, "
             "%.0f whose counts differ, %.0f paired; their corners' own moves: %.0f under 1 px, %.0f under 4, %.0f under 16, %.0f "
             "more (the largest %.1f px; the guard drops triangles past %.1f)",
             (unsigned long long)kCaptureTell, (unsigned long long)s.meshcap_runs, (unsigned long long)s.meshcap_drawn,
             (unsigned long long)s.meshcap_unpaired, (unsigned long long)s.meshcap_dirty, (unsigned long long)s.meshcap_later,
             m[0] / f, m[1] / f, m[2] / f, m[3] / f, m[4] / f, m[5] / f, m[6] / f, m[7] / f, m[8] / 16.0,
             dlss_meshcap::limit_of(getenv("RX_VK_DLSS_MESHCAP_LIMIT")));
        s.meshcap_runs = s.meshcap_drawn = s.meshcap_unpaired = s.meshcap_dirty = s.meshcap_later = 0;
        for (auto& v : s.meshcap_sum) v = 0;
        s.meshcap_sum_frames = 0;
    }
    return drawn;
}

/// The bones a skinned draw's vertices use (the largest joint with a weight, plus one), read once a model; 0 when its
/// buffers cannot be read
uint32_t bones_used(const SkinnedDraw& k) {
    if (k.count <= 0 || k.count > (1 << 20) || k.itype < 0 || k.itype > 2 || !k.stride) return 0;
    std::vector<uint8_t> idx((size_t)k.count << k.itype);
    if (!memory_read_as_submitted(k.ibuf, idx.data(), idx.size())) return 0;
    uint32_t lo = UINT32_MAX, hi = 0;
    for (int i = 0; i < k.count; i++) {
        uint32_t v = 0;
        std::memcpy(&v, idx.data() + ((size_t)i << k.itype), (size_t)1 << k.itype);
        lo = std::min(lo, v), hi = std::max(hi, v);
    }
    const int64_t first = (int64_t)k.base_vertex + lo, n = (int64_t)hi - lo + 1;
    if (first < 0 || n > (1 << 20) || (uint64_t)(first + n) * k.stride > k.vsize) return 0;
    std::vector<uint8_t> v((size_t)n * k.stride);
    if (!memory_read_as_submitted(k.vbuf + (uint64_t)first * k.stride, v.data(), v.size())) return 0;
    uint32_t most = 0;
    for (int64_t i = 0; i < n; i++) {
        const uint8_t* q = v.data() + (size_t)i * k.stride;
        for (int set = 0; set < k.sets; set++)
            // (one in a single set, two in a pair, less the slots past the influences the game takes; a set without
            // weights weighs 1)
            for (int j = 0; j < (int)dlss_actor::slots_taken(k.formats, k.sets, set); j++) {
                if (!(k.formats & (dlss_actor::kNoWeight << set)) && !q[k.weights[set] + j]) continue;
                uint32_t joint = 0;
                if (k.formats & (dlss_actor::kByteJoints << set)) joint = q[k.joints[set] + j];
                else std::memcpy(&joint, q + k.joints[set] + 2 * j, 2);
                most = std::max(most, joint + 1);
            }
    }
    return most;
}

/// The chain's images and buffers let go (the engine's own: its release)
void drop_all() {
    State& s = st();
    for (Image* im : {&s.color, &s.depth, &s.motion, &s.output, &s.flow_under, &s.flow_over,
                      &s.alt_color, &s.alt_depth, &s.alt_motion, &s.alt_output}) drop_image(*im);
    s.tail_depth = {}, s.tail_depth_frame = 0;
    s.vrs_in = {}, s.vrs_rw = 0, s.vrs_rh = 0, s.vrs_frame = 0;
    for (auto& pb : s.pose_buffers)   // (the actor motion's poses and cameras)
        if (pb.buffer) {
            const State::PoseBuffer gone = pb;
            later([gone] { destroy_buffer(gone.buffer, gone.memory); });
            pb = {};
        }
    for (auto* ring : {&s.uploads, &s.pose_stages, &s.capture_uploads})
        for (auto& u : *ring)
            if (u.buffer) {
                const State::Upload gone = u;
                later([gone] { destroy_buffer(gone.buffer, gone.memory); });
                u = {};
            }
    s.poses.clear(), s.skins.clear(), s.model_bones.clear();
    s.captures.clear(), s.captures_then = {}, s.arena_used = 0;   // (longshot, #1449: no pair across a new chain; the arenas stay)
    s.pose_bytes = {}, s.poses_time = {};
    for (auto* views : {&s.depth_views, &s.color_views})   // (longshot: the scene's colour views too)
        if (!views->empty()) {
            auto old = std::move(*views);
            views->clear();
            later([old] {
                for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
            });
        }
}

}  // namespace

void temporal_later(std::function<void()> f) { later(std::move(f)); }
void temporal_later_unheld(std::function<void()> f) {
    State& s = st();
    std::lock_guard lk(s.mu);
    later(std::move(f));
    s.holding = true;   // (temporal_idle frees it once its frames are done, with no upscale running too)
}

bool temporal_scene_format(VkFormat format) {
    if (format == VK_FORMAT_B10G11R11_UFLOAT_PACK32) return true;
    return format == VK_FORMAT_R16G16B16A16_SFLOAT && scene_rgba16f() &&
           (temporal_spatial() || ur::takes_rgba16f_scene(temporal_mode()));
}

bool temporal_colour_pair(VkFormat input, VkFormat output) {
    if (input == VK_FORMAT_B10G11R11_UFLOAT_PACK32 && output == VK_FORMAT_B10G11R11_UFLOAT_PACK32) return true;
    return input == VK_FORMAT_R16G16B16A16_SFLOAT && output == VK_FORMAT_R16G16B16A16_SFLOAT &&
           temporal_scene_format(input);
}

bool temporal_sharpen_pair(VkFormat input, VkFormat output) {
    return temporal_colour_pair(input, output) ||
           (input == VK_FORMAT_R16G16B16A16_SFLOAT && output == VK_FORMAT_R16G16B16A16_SFLOAT && scene_rgba16f());
}

void temporal_note_scene_draw(const Texture* color0, uint32_t width, uint32_t height, Texture* depth, uint64_t camera,
                              uint64_t camera_size) {
    // (only a size the gameplay upscale's output can come from: 1 to 3 times smaller. A smaller target with a camera (the
    // pause screen's model views, a reflection) is never the scene; one this size that is not either is left by the checks
    // below: the format, the camera's own size and perspective, the largest in the frame, and the upscale's input)
    if (!color0 || !depth || !camera || camera_size < 0x230 || !temporal_scene_size(width, height)) return;
    // (with the Upscaler Off too: its stretch takes the fixed shares' networks only with the frame's scene as their input)
    // (and with no engine, for frame generation's inputs: temporal_fg_inputs)
    // (and for the mods' World roots' depth test: temporal_world_depth; and their world layer: temporal_world_scene)
    // (and for the mods' screen effects that sample the depth: temporal_scene_depth)
    // (and for the Sharpness row and the world layer alone: a scene only they take (the RGBA16F scene with the game's own
    //  upscaler), whose camera nothing else is given)
    const bool sharpen_only = !temporal_scene_format(color0->format);
    if (sharpen_only && ((!sharpen_depth_wanted() && !world_layer_any() && !framegen_on()) ||
                         !temporal_sharpen_pair(color0->format, color0->format)))
        return;
    if (!sharpen_only && !temporal_wanted() && !temporal_spatial() && !temporal_fg_inputs() && !framegen_on() &&
        !world_depth_wanted() && !world_layer_any() && !fx_depth_wanted() && !sharpen_depth_wanted() &&
        !reshade::depth_requested.load(std::memory_order_relaxed))
        return;
    State& s = st();
    std::lock_guard lk(s.mu);
    const uint64_t now = texture_frame_no();
    if (!sharpen_only && s.cam.valid && s.cam.frame == now &&
        (uint64_t)width * height <= (uint64_t)s.cam.width * s.cam.height)
        return;   // (the largest one of the frame wins)
    // (and the world layer's: the largest of the frame too, a smaller one after the upscale took cam left out)
    const bool world = !(s.world_cam.valid && s.world_cam.frame == now &&
                         (uint64_t)width * height <= (uint64_t)s.world_cam.width * s.world_cam.height);
    if (sharpen_only && !world) return;
    float c[0x230 / 4];
    if (!memory_read_as_submitted(camera, c, sizeof c)) return;
    // (the target's size at 0x120; the projection at 0x70, its w row (0, 0, -1, 0) at 0xa0)
    if (c[0x120 / 4] != (float)width || c[0x124 / 4] != (float)height || c[0xa0 / 4] != 0.0f || c[0xa4 / 4] != 0.0f ||
        c[0xa8 / 4] != -1.0f || c[0xac / 4] != 0.0f)
        return;
    Camera& k = sharpen_only ? s.world_cam : s.cam;
    std::memcpy(k.current, c + 0x30 / 4, sizeof k.current);
    std::memcpy(k.projection, c + 0x70 / 4, sizeof k.projection);   // (the block's projection, after the view-projection)
    // (the offset sead's projection gave the frustum, in its third column: 2 * offset, which moves the picture by -that)
    k.jitter[0] = -c[0x78 / 4], k.jitter[1] = -c[0x88 / 4];
    // (its planes and field of view, for an engine that wants them (FSR's depth heuristics): an OpenGL-style projection, depth
    // -1 to 1, P[2][2] = -(f + n) / (f - n) and P[2][3] = -2fn / (f - n); 0 when they do not read as one)
    const float p11 = c[0x84 / 4], p22 = c[0x98 / 4], p23 = c[0x9c / 4];
    const float n = p23 / (p22 - 1.0f), f = p23 / (p22 + 1.0f);
    const bool plain = std::isfinite(n) && n > 0.0f && p11 > 0.0f && (!std::isfinite(f) || f > n);
    k.near_z = plain ? n : 0.0f, k.far_z = plain ? (std::isfinite(f) ? f : 1e9f) : 0.0f;
    k.fov_y = plain ? 2.0f * std::atan(1.0f / p11) : 0.0f;
    k.width = width, k.height = height, k.depth = depth, k.depth_gen = texture_destroy_generation(), k.frame = now;
    k.scene_format = color0->format;
    k.color = color0;
    k.valid = true;
    if (sharpen_only) return;
    s.cam_takes++;   // (longshot: the tie bias's publish asks whether this draw took it, temporal_note_tie_scene)
    if (world) s.world_cam = k;
    if (reshade::depth_requested.load(std::memory_order_relaxed))
        s.reshade_depth = {depth, width, height, k.depth_gen, now};
    // (longshot) DLAA before the bloom: the scene at the output's size (as last seen: a frame that changed it runs DLAA at the
    // network), and this frame's pass list started (temporal_pre_bloom)
    const bool pre = pre_bloom_wanted(temporal_mode()) && width == s.out_w.load(std::memory_order_relaxed) &&
                     height == s.out_h.load(std::memory_order_relaxed);
    if (s.pre_frame != now) s.pre = {}, s.pre_frame = now;
    s.pre_scene_frame.store(pre ? now : 0, std::memory_order_relaxed);
    s.pre_scene.store(pre ? color0 : nullptr, std::memory_order_relaxed);
}

bool temporal_dlss_drawing() {
    // (this frame's upscale comes after the passes that ask, so the frame before's is the newest there is)
    const uint64_t at = st().dlss_frame.load(std::memory_order_relaxed);
    return at && temporal_mode() == ur::DLSS && texture_frame_no() + 1 - at <= 2;
}

bool temporal_scene_size(uint32_t width, uint32_t height) {
    const State& s = st();
    return dlss_checks::scene_size_fits(width, height, s.out_w.load(std::memory_order_relaxed),
                                        s.out_h.load(std::memory_order_relaxed));
}

MkwVkJitter temporal_jitter_sample() {
    static const bool off = env_switch("RX_VK_DLSS_JITTER") == 0;
    static const bool fsr3_off = env_switch("RX_VK_FSR_JITTER") == 0;   // (longshot: FSR 3.1's own switch, on the chain too)
    State& s = st();
    const int mode = temporal_mode();
    if (off || mode == ur::GAME || (mode == ur::FSR3 && fsr3_off)) return {};
    const uint64_t last = s.last_frame.load(std::memory_order_relaxed);
    if (s.engines[slot_of(mode)].failed.load(std::memory_order_relaxed) || !last) return {};
    return s.jitter.read(texture_frame_no());
}

uint32_t temporal_jitter_size(int axis) {
    const MkwVkJitter sample = temporal_jitter_sample();
    return axis == 2 ? sample.phases : axis ? sample.height : sample.width;
}

int temporal_status(char* b, size_t n) {
    State& s = st();
    const uint64_t last = s.last_frame.load(std::memory_order_relaxed);
    const int mode = temporal_mode();
    if (mode == ur::GAME || !last || texture_frame_no() - last > 30) return 0;
    std::lock_guard lk(s.mu);
    const Engine& k = engine_of(mode);
    if (k.failed || !k.e) return 0;
    // (the chain's own video memory: the images and buffers it made here, and what the engine says it holds, when it says)
    uint64_t own = 0;
    for (const Image* im : {&s.color, &s.depth, &s.motion, &s.output})
        if (im->image) own += allocation_size(im->memory);
    for (const auto& pb : s.pose_buffers)
        if (pb.buffer) own += allocation_size(pb.memory);
    for (const auto& u : s.uploads)
        if (u.buffer) own += allocation_size(u.memory);
    const uint64_t engine = k.e->memory();
    const uint64_t draws = s.actor_draws - s.status_draws, frames = s.actor_frames - s.status_frames;
    char feature[48] = "";
    if (engine) snprintf(feature, sizeof feature, ", its own %llu MB", (unsigned long long)(engine >> 20));
    char passed[64] = "";
    if (s.status_passed) snprintf(passed, sizeof passed, ", %llu left to the game's network", (unsigned long long)s.status_passed);
    char pre[64] = "";   // (longshot: DLAA before the game's bloom and tone map, temporal_pre_bloom)
    if (s.status_pre) snprintf(pre, sizeof pre, " (%llu before the bloom)", (unsigned long long)s.status_pre);
    snprintf(b, n, "; %s: %llu frames drawn%s%s, %llu made, jitter %+.3f %+.3f px%s, actor motion %llu draws in %llu "
             "frames (%.3f ms CPU a frame; poses %llu read at the draw, %llu copied later), its images %llu MB%s",
             name_of(mode, s.drawn_native_aa), (unsigned long long)s.status_drawn, pre, passed, (unsigned long long)s.engines_made,
             s.status_jitter[0], s.status_jitter[1], s.status_motion ? "" : " (no motion)",
             (unsigned long long)draws, (unsigned long long)frames, frames ? s.actor_ns / 1e6 / (double)frames : 0.0,
             (unsigned long long)s.poses_read, (unsigned long long)s.poses_copied, (unsigned long long)(own >> 20), feature);
    s.status_draws = s.actor_draws, s.status_frames = s.actor_frames, s.actor_ns = 0, s.status_drawn = s.status_passed = s.status_pre = 0;
    s.poses_read = s.poses_copied = 0;
    return mode;
}

bool temporal_scene_now() {
    const uint64_t asked = st().asked_frame.load(std::memory_order_relaxed);
    const uint64_t now = texture_frame_no();
    return asked && now >= asked && now - asked <= 2;
}

void temporal_note_scene() {
    st().asked_frame.store(texture_frame_no(), std::memory_order_relaxed);
}

bool temporal_note_scene_upscale(bool known, const Texture* in, const Texture* out, uint32_t out_level) {
    if (!in || !out || !temporal_sharpen_pair(in->format, out->format)) return false;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (ow < in->width || oh < in->height) return false;
    if (!known && ow <= in->width) return false;
    note_output(out, out_level);
    if (!known) {
        State& s = st();
        std::lock_guard lk(s.mu);
        const uint64_t now = texture_frame_no();
        const auto match = [&](const Camera& c) {
            return c.valid && now >= c.frame && now - c.frame <= 1 && in->width == c.width && in->height == c.height;
        };
        if (!match(s.cam) && !match(s.world_cam)) return false;
    }
    temporal_note_scene();
    return true;
}

bool temporal_camera_cut(const float reproject[16], const float projection[16]) {
    static const bool on = env_switch("RX_VK_DLSS_CUT") != 0;
    int seen = 0;
    if (!on || !dlss_math::camera_cut(reproject, projection, &seen)) return false;
    // (the chain and FSR 3.1's own inputs ask in the same frame: one line for both)
    static std::atomic<uint64_t> told{0}, cuts{0};
    const uint64_t now = texture_frame_no();
    if (told.exchange(now, std::memory_order_relaxed) != now) {
        const uint64_t n = cuts.fetch_add(1, std::memory_order_relaxed) + 1;
        if (n <= 20 || n % 100 == 0)
            logf("vk: upscaler: a camera cut at frame %llu (%llu so far): %d of 75 points of the picture were in the frame "
                 "before's: every history starts again, with no motion", (unsigned long long)now, (unsigned long long)n, seen);
    }
    return true;
}

void temporal_reset_failure() {
    State& s = st();
    std::lock_guard lk(s.mu);
    for (auto& k : s.engines) {
        k.failed.store(false, std::memory_order_relaxed);
    }
    s.reason = nullptr;
    s.reason_repeats = 0;
    s.last_frame = 0;
    dlss_retry();   // (and a DLSS feature that was not made, which is held off there, not by `failed`)
}

void temporal_idle() {
    State& s = st();
    const bool closing = dlss_nr_closing();
    if (!s.holding.load(std::memory_order_relaxed) && !dlss_nr_pending() && !closing) return;
    std::lock_guard lk(s.mu);
    dlss_nr_idle();
    if (closing) {   // (the exit, dlss_nr_close: what DLSS 5 and DLSS FG let go freed once its frames are done, also with no upscale now)
        dlss_fg_let_go();
        free_dead(false);
        return;
    }
    if (!s.holding.load(std::memory_order_relaxed)) return;
    free_dead(false);   // (what the GPU is done with, at each present: DLSS-G's feature let go at Off or Auto with no upscale)
    const uint64_t now = texture_frame_no();
    if (now - s.asked <= 120) return;   // (in use, or off for under 120 frames (2 s): kept, a row stepped through comes back at once)
    // (longshot, a stutter: kept too while DLSS or FSR 4 is still the Upscaler's choice. Each area change's loading screen has no
    // gameplay upscale for 2 s and more, and DLSS's feature let go then would be made again at the next area's first frame:
    // 44-78 ms of the replay thread at every area entry. Let go once the row leaves them)
    if (temporal_wanted()) return;
    if (s.drawing) {
        logf("vk: %s: not used for 120 frames (the last at frame %llu, now %llu): what it made and its images let go; "
             "the next upscale with it makes them again", s.drawing->name, (unsigned long long)s.asked, (unsigned long long)now);
        s.drawing->release();
        s.drawing = nullptr;
    }
    drop_all();
    s.last_frame = 0;   // (a new history when it comes back)
    free_dead(false);
    s.holding = !s.dead.empty();
}

// ---- (longshot, smoothness) DLSS's feature made before the game's first 3D frame (vk_temporal.h temporal_prewarm_on) ----
namespace {
std::atomic<int64_t> prewarm_draws{1 << 30};   // (the last frame's draws: none known yet, not light)
std::atomic<uint64_t> prewarm_present{0};      // (the game's last picture, width << 32 | height)
}  // namespace

bool temporal_prewarm_on() {   // (on unless RX_VK_DLSS_PREWARM is 0, off, false or no: the switches' one rule)
    static const bool on = env_on_or("RX_VK_DLSS_PREWARM", 1);
    return on;
}
void temporal_note_frame(int64_t draws) { prewarm_draws.store(draws, std::memory_order_relaxed); }
void temporal_note_present(uint32_t width, uint32_t height) {
    prewarm_present.store((uint64_t)width << 32 | height, std::memory_order_relaxed);
}

void temporal_prewarm(VkCommandBuffer cmd) {
    static bool probed = false;   // (the replay thread's alone)
    if (!probed) {
        probed = true;
        if (dev.offscreen && env_switch("RX_VK_PROBE_HEADLESS") != 0) {
            logf("vk: upscaler: no window: the upscalers asked in the background as the start-up screen does "
                 "(RX_VK_PROBE_HEADLESS=0: at the first upscale)");
            upscalers_probe_start();
        }
    }
    // (made again when the Upscaler row or the presented size changes before the game's first 3D frame: a player who picks
    // DLSS over DLAA at the title gets DLSS's feature, not a DLAA one made for nothing. The row held for 30 frames first, so
    // stepping through it makes none; four at the most)
    static bool done = false, warmed_any = false, warmed_native = false, seen_native = false;
    static ActiveUpscaler warmed_active{}, seen_active{};
    static int warmed_n = 0;
    static uint64_t warmed_pic = 0, seen_since = 0, warmed_size = 0, seen_size = 0;
    if (done || !cmd || !temporal_prewarm_on()) return;
    State& s = st();
    // (a gameplay upscale asked for already: too late, it makes its own)
    if (s.asked_frame.load(std::memory_order_relaxed)) {
        done = true;
        return;
    }
    const ActiveUpscaler active = temporal_active();
    const int mode = static_cast<int>(active.engine);
    const uint64_t frame = texture_frame_no();
    const uint64_t pic = prewarm_present.load(std::memory_order_relaxed);
    const uint32_t ow = (uint32_t)(pic >> 32), oh = (uint32_t)pic;
    // (the size the feature is made for and first evaluated at: the largest the game will bring (upscale_input_largest: a
    // fixed Render resolution step's size, the host's dynamic resolution's top under Auto, the output's for DLAA), the same
    // rule vk_dlss.cpp prepare makes its features by; the full size for the game's own dynamic size, whose areas start there.
    // NGX keeps a feature's largest evaluation's buffers, and presets L and M cost what those hold: a full-size first evaluation
    // kept M at 7.3 ms of GPU an evaluation at 3840x2160 from 2560x1440, 4.1 ms first evaluated at 2560x1440)
    const bool native = effective_fixed_native_aa();
    uint32_t rw = ow, rh = oh;
    upscale_input_largest(ow, oh, native, rw, rh);
    if (!rw || !rh) rw = ow, rh = oh;
    const uint64_t size = (uint64_t)rw << 32 | rh;
    if (!(active == seen_active) || native != seen_native || size != seen_size)
        seen_active = active, seen_native = native, seen_size = size, seen_since = frame;
    // (a light frame: the title, the file select, a loading screen, as texture_ahead.h's kLightDraws)
    if (prewarm_draws.load(std::memory_order_relaxed) >= 200) return;
    // (another Upscaler or Render resolution now, or the row just changed)
    if (active.engine != upscaler_spec::Upscaler::Dlss || frame - seen_since < 30) return;
    if (warmed_any && active == warmed_active && native == warmed_native && pic == warmed_pic && size == warmed_size) return;   // (made for this already)
    const int ngx = dlss_ngx_ready();
    if (ngx < 0) return;   // (NGX not started yet: the probe's thread starts it)
    if (ngx == 0 || !ow || !oh) {
        if (ngx == 0) done = true;
        return;
    }
    std::lock_guard lk(s.mu);
    if (s.asked || (s.drawing && !warmed_any)) return void(done = true);
    // (made again for a change before play: the feature made for the old setting let go first, so prepare makes the new one at
    // once; the row has held the new one 30 frames already)
    if (warmed_any && s.drawing) s.drawing->release();
    warmed_any = true, warmed_active = active, warmed_native = native, warmed_pic = pic, warmed_size = size;
    if (++warmed_n >= 4) done = true;
    const auto t0 = std::chrono::steady_clock::now();
    Engine& engine = engine_of(mode);
    if (!engine.e || engine.failed) return;
    if (!engine.started) engine.started = true, engine.ok = engine.e->start();
    if (!engine.ok) return;
    if (!make_pipelines()) return;
    (void)make_actor_pipeline();
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    full_barrier(cmd);
    uint32_t iw = rw, ih = rh;
    const char* why = nullptr;
    const int ready = engine.e->prepare(cmd, rw, rh, ow, oh, native, &iw, &ih, &why);
    if (ready <= 0) {
        logf("vk: %s: not made ahead (%s)", name_of(mode, native), why ? why : "not now");
        return;
    }
    s.drawing = engine.e;   // (temporal_idle lets it go if the row leaves DLSS before the game draws)
    s.holding = true;
    s.last_frame = 0;       // (the first gameplay frame starts a new history)
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    if (!make_image(cmd, s.color, VK_FORMAT_R16G16B16A16_SFLOAT, iw, ih, VK_IMAGE_USAGE_TRANSFER_DST_BIT) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, iw, ih, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, iw, ih, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied) ||
        !make_image(cmd, s.output, VK_FORMAT_R16G16B16A16_SFLOAT, native ? rw : ow, native ? rh : oh,
                    VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
        logf("vk: %s: made ahead, its images were not", name_of(mode, native));
        return;
    }
    // (one evaluation, a new history, on cleared images: NGX's first-evaluation work and the driver's for its kernels done
    // here too. Its picture goes nowhere; the first gameplay frame's is a new history again)
    full_barrier(cmd);
    const VkClearColorValue zero{};
    const VkImageSubresourceRange range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    for (const Image* im : {&s.color, &s.depth, &s.motion, &s.output})
        vkCmdClearColorImage(cmd, im->image, VK_IMAGE_LAYOUT_GENERAL, &zero, 1, &range);
    full_barrier(cmd);
    // (not named f: gpu/vk/tests/upscale/temporal_history.cpp takes the first `f.reset =` in this file as draw_engine's)
    TemporalFrame warm;
    warm.color = s.color.shown(), warm.depth = s.depth.shown(), warm.motion = s.motion.shown(), warm.output = s.output.shown();
    warm.render_w = rw, warm.render_h = rh;
    warm.reset = true;
    warm.jitter_phases = (uint32_t)dlss_jitter_phases(rw, rh, native ? rw : ow, native ? rh : oh);
    const bool evaluated = engine.e->evaluate(cmd, warm);
    full_barrier(cmd);
    logf("vk: %s: its feature made ahead of the game's first 3D frame for %ux%u, evaluated at %ux%u (%.1f ms of the replay's, a "
         "light frame%s; RX_VK_DLSS_PREWARM)",
         name_of(mode, native), ow, oh, rw, rh, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count(),
         evaluated ? ", one evaluation" : ", its evaluation failed");
}

// ---- (longshot) the depth draws of hidden meshes (vk_draw.cpp hidden_depth_draw has the why) ----
int temporal_hidden_mesh_mode() {
    static const int mode = [] {
        const bool rule = env_switch("RX_VK_DLSS_FADED") != 0;          // (unset: on)
        const bool detail = env_switch("RX_VK_DLSS_FADED_LOG") == 1;   // (unset: off)
        if (rule)
            logf("vk: upscaler: faded: while a temporal upscaler or frame generation draws, the depth draws of a skinned mesh "
                 "that had colour and has had none for %u frames are left out until its colour is back (RX_VK_DLSS_FADED=0 "
                 "draws them)", hidden_mesh::kHiddenAfter);
        else
            logf("vk: upscaler: faded: RX_VK_DLSS_FADED=0: hidden meshes' depth draws are drawn");
        return (rule ? 1 : 0) | (detail ? 2 : 0);
    }();
    return mode;
}

bool temporal_scene_depth_is(const Texture* depth) {
    State& s = st();
    std::lock_guard lk(s.mu);
    return depth && s.cam.valid && s.cam.depth == depth && s.cam.frame == texture_frame_no();
}

void temporal_note_tie_scene(const Texture* depth, uint32_t level, uint32_t layer, float wide) {
    const MkwVkJitter j = temporal_jitter_sample();   // (its own lock, not mu)
    State& s = st();
    std::lock_guard lk(s.mu);
    if (s.cam_takes == s.tie_seen) return;   // (this draw did not take the scene camera: the key stays as the draw that did left it)
    s.tie_seen = s.cam_takes;
    const uint64_t now = texture_frame_no();
    const bool ours = depth && s.cam.valid && s.cam.depth == depth && s.cam.frame == now && level == 0 && layer == 0 &&
                      jitter_tie::engine_jitter(s.cam.projection, s.cam.jitter, wide, j.width, j.height, j.phases);
    s.jittered_scene.store(ours ? jitter_tie::scene_key(now, depth->id) : 0, std::memory_order_release);
}

bool temporal_scene_depth_jittered(const Texture* depth) {
    return depth && st().jittered_scene.load(std::memory_order_acquire) == jitter_tie::scene_key(texture_frame_no(), depth->id);
}

VkImageView temporal_reshade_depth(VkCommandBuffer cmd, uint32_t width, uint32_t height) {
    State& s = st();
    std::lock_guard lk(s.mu);
    const auto& scene = s.reshade_depth;
    static const char* previous = nullptr;
    const auto missing = [](const char* reason) -> VkImageView {
        if (reason != previous) {
            previous = reason;
            logf("vk: ReShade: waiting for gameplay depth (%s)", reason);
        }
        return {};
    };
    // As in temporal_upscale, a present between replay batches can advance the frame counter here.
    if (!scene.texture || texture_frame_no() - scene.frame > 1) return missing("no current camera");
    if (scene.generation != texture_destroy_generation()) return missing("texture generation changed");
    auto* depth = scene.texture;
    if (!depth->image || !(depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        !(depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT) || depth->samples != VK_SAMPLE_COUNT_1_BIT ||
        depth->width != scene.width || depth->height != scene.height) return missing("depth attachment not sampleable");
    if (!dlss_checks::scene_size_fits(scene.width, scene.height, width, height) ||
        std::abs(double(scene.width) / width - double(scene.height) / height) > 0.02)
        return missing("depth does not cover the output");
    const auto view = depth_view(depth);
    if (!view) return missing("cannot make a depth-only view");
    texture_transition_layout(cmd, depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
    depth->last_frame = texture_frame_no();
    depth->last_value = std::max(depth->last_value, vk_retirement_value());
    return view;
}

void temporal_note_skinned_draw(const SkinnedDraw& k) {
    if ((!temporal_wanted() && !temporal_fg_inputs()) || !k.depth || !k.bones || k.bones_size < 48 || !k.object ||
        k.object_size < 0x4c)
        return;
    State& s = st();
    const std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
    // (the time this draw's actor motion costs, less the time it waited for the lock: another thread's work there is counted
    // by that thread, and the wait would count it twice. Added under the lock)
    int64_t waited = 0;
    const auto take = [&] {
        const std::chrono::steady_clock::time_point w = std::chrono::steady_clock::now();
        s.mu.lock();
        waited += (std::chrono::steady_clock::now() - w).count();
    };
    const auto spent = [&] { s.actor_ns += (std::chrono::steady_clock::now() - t0).count() - waited; };
    // (the draw's object block from 0x30, as this draw sees it (ub_read, below): the influences the game's vertex stage takes of
    // a vertex, then at 0x40 the origin it adds. The layout can hold a slot more than the game takes, 8 for 7 and 4 for 3, and
    // that slot is not a weight: dlss_actor.h kTakenShift. Without the count, Link's arms, hands and legs were drawn again in
    // the wrong place and kept the camera's motion. A block that cannot be read: every slot of the layout, as before)
    uint8_t block[0x1c];
    const bool have_block = ub_read(k.object + 0x30, block, sizeof block);
    SkinnedDraw taken = k;
    if (have_block) {
        uint32_t influences = 0;
        std::memcpy(&influences, block, sizeof influences);
        taken.formats = dlss_actor::with_taken(k.formats, influences);
    }
    const uint64_t model = dlss_actor::key(k.vbuf, k.ibuf, k.count, k.base_vertex, k.program, 0);
    uint32_t nbones = 0;
    {
        take();
        std::lock_guard lk(s.mu, std::adopt_lock);
        // (only the bones its vertices use are taken: a palette holds up to 280, a model uses a few dozen)
        // (by the model and the influences this draw takes: bones_used counts those slots, and another draw of the
        // model that takes more of them, or one whose block was not read, uses more bones)
        const uint64_t counted = dlss_actor::bones_key(model, taken.formats);
        auto mb = s.model_bones.find(counted);
        if (mb == s.model_bones.end()) {
            if (s.model_bones.size() > 4096) s.model_bones.clear();
            mb = s.model_bones.emplace(counted, bones_used(taken)).first;
        }
        nbones = (uint32_t)std::min<uint64_t>(mb->second, std::min<uint64_t>(k.bones_size / 48, 280));
        if (!nbones) return spent();
    }
    // (its pose as this draw sees it: the origin and bones at the stream's place (ub_read: the submission's memory with the
    // uniform updates before here over it). Copied from the game's memory at the upscale instead, a draw's pose could be another
    // frame's or another draw's (the place pair_by_place needs, too). RX_VK_DLSS_ACTOR_LIVE=1: as before, for an A/B.
    // Read without the lock, into this thread's own buffer (its room kept from draw to draw); the lock is taken only to add it
    // to the frame's poses. ub_read is this recording thread's view of the stream, as the draw's own reads of its uniforms.
    // A limit: this reads what the CPU wrote, the submission's memory and the stream's inline uniform updates, so it holds for
    // bone palettes and object blocks the game writes on the CPU. Nothing here checks that no palette is written on the GPU
    // (a buffer copy or a compute pass earlier in the stream): one that is would read stale and still count as read at the
    // draw, where the copy at the upscale, from the GPU's buffer, has it right. RX_VK_DLSS_ACTOR_LIVE=1 takes that copy for
    // every draw)
    static const bool live = env_switch("RX_VK_DLSS_ACTOR_LIVE") == 1;
    thread_local std::vector<uint8_t> pose;
    bool read = false;
    if (!live) {
        pose.resize(16 + (size_t)nbones * 48);
        read = have_block && ub_read(k.bones, pose.data() + 16, (uint64_t)nbones * 48);
        if (read) std::memcpy(pose.data(), block + 0x10, 12);   // (the origin, at the block's 0x40)
    }
    take();
    std::lock_guard lk(s.mu, std::adopt_lock);
    if (s.skins.size() >= 512) s.skins.clear();   // (no upscale for a while: what was kept is stale)
    if (s.skins.empty()) s.pose_bytes.clear();    // (a frame's first: the poses read before are gone with their skins)
    State::Skin d;
    d.k = taken;
    d.nbones = nbones;
    if (read) {
        d.pose = (uint32_t)s.pose_bytes.size();
        s.pose_bytes.insert(s.pose_bytes.end(), pose.begin(), pose.end());
    }
    int nth = 0;   // (the same model drawn twice in a frame: the n-th draw of it is the n-th the frame before)
    for (const auto& o : s.skins) nth += dlss_actor::same_model(o.key, model);
    d.key = dlss_actor::key(k.vbuf, k.ibuf, k.count, k.base_vertex, k.program, nth);
    s.skins.push_back(std::move(d));
    spent();
}

void temporal_actor_demands(DemandList& out) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!s.cam.valid) return;   // (temporal_upscale stops before its actor motion without this frame's camera)
    // (the stage actor_motion takes next. When it has none yet, actor_motion makes it, so a pose read at its draw may still
    // be copied from the game's memory if that fails: its bones and origin are demanded then)
    const bool staged = s.pose_stages[s.pose_stage_at].map != nullptr;
    for (const State::Skin& k : s.skins) {
        if (k.k.depth != s.cam.depth) continue;   // (actor_motion's own: the skinned draws into the scene's depth)
        const ActorReads r = actor_reads(k);
        // (its bones and origin only when actor_motion copies the pose from the game's memory: #59 takes a pose read at its
        // draw through the stage, and binds only the vertices and indices for it)
        for (int i = pose_read_at_draw(s, k, staged) ? 2 : 0; i < 4; i++)
            out.push_back({r.gpu[i], r.size[i], DemandClass::Gather, false});
    }
}

// ---- (longshot, #1449) the motion capture: which draws, and their room in the frame's arena (vk_draw.cpp asks) ----
namespace {
/// RX_VK_DLSS_CAPTURE: the programs whose draws are captured, as key prefixes in hex, a comma between (as RX_VK_SKIP_PROG's).
/// 0 or -: none. Unset, kCaptureDefault:
/// - Link's hair in the depth pre-pass (e56b2a466be24f0f: skinned, the bones in binding 4, binding 3 the wind's:
///   vk_rt_scene.cpp skinned(); its sway along the normal is in its vertex stage alone). Its lit program
///   (22412f4b555c8582) is not in the list: the lit pass's depth target is not the scene's, so its capture was never
///   drawn, and the pre-pass draw has the same positions;
/// - an alpha-tested shape of the depth pre-pass at Zora's River's falls whose vertices wave (5c1aa67aea93a84f);
/// - Zora's River's water: the river's surface, drawn after the fog, a flow map (CaptureFlow): its two sides are two
///   programs with the same meshes (ffbbbce750243eb1 and f308ffc6713fa5ea, the corners in the other order), each
///   culled to its side; the foam at the falls' base and on the rapids (5bad2b2d41c3107b), drawn after the fog, and
///   the falling sheet (6826f8fcd217aed9), drawn in the lit pass: fragment-stage scrolls (CaptureScroll, vk_draw.cpp
///   kUvScrolls).
/// A list by key is what a first set of surfaces needs; most of the game's programs that move by its clock are effects
/// (the mist over the falls), which no list can hold
struct CaptureList {
    std::vector<std::pair<uint64_t, uint64_t>> keys;   // (value, mask) of each prefix
};
constexpr const char* kCaptureDefault =
    "e56b2a466be24f0f,5c1aa67aea93a84f,5bad2b2d41c3107b,6826f8fcd217aed9,ffbbbce750243eb1,f308ffc6713fa5ea";
const CaptureList& capture_list() {
    static const CaptureList l = [] {
        CaptureList c;
        const char* env = getenv("RX_VK_DLSS_CAPTURE");
        const std::string list = env ? env : kCaptureDefault;
        if (list == "0" || list == "-") {
            logf("vk: upscaler: motion capture: off (RX_VK_DLSS_CAPTURE=%s)", list.c_str());
            return c;
        }
        for (size_t q = 0; q <= list.size();) {
            size_t e = list.find(',', q);
            if (e == std::string::npos) e = list.size();
            const std::string part = list.substr(q, std::min<size_t>(e - q, 16));
            q = e + 1;
            if (part.empty() || part.find_first_not_of("0123456789abcdefABCDEF") != std::string::npos) continue;
            const size_t n = part.size();
            const uint64_t value = strtoull(part.c_str(), nullptr, 16) << (4 * (16 - n));
            const uint64_t mask = n == 16 ? ~0ull : ~(~0ull >> (4 * n));
            c.keys.push_back({value, mask});
        }
        logf("vk: upscaler: motion capture: %zu program key prefixes%s", c.keys.size(),
             env ? " (RX_VK_DLSS_CAPTURE)" : " (Link's hair and Zora's River's water; RX_VK_DLSS_CAPTURE names others)");
        return c;
    }();
    return l;
}
State::Capture capture_taken;   // (the last take's, for temporal_capture_drop: under the lock, one draw at a time)
bool capture_open = false;
} // namespace

/// Whether this device can draw a capture again, so that one is recorded at all: transform feedback for the record
/// (rt::xfb_available), and for the shaders that draw it the buffers' addresses and 64-bit integers (dlss_capture.vert
/// reads the corners by their address; make_actor_pipeline, which each capture pipeline asks first, refuses without
/// them). A capture that nothing can draw is one more draw of the game's geometry for nothing
static bool capture_device_fit(bool xfb, bool addresses, bool int64) {
    return xfb && addresses && int64;
}

bool temporal_capture_on() {
    return !capture_list().keys.empty() && (temporal_wanted() || temporal_fg_inputs()) &&
           capture_device_fit(rt::xfb_available(), dev.vk12.bufferDeviceAddress, dev.features.shaderInt64);
}

bool temporal_capture_program(uint64_t program) {
    for (const auto& [value, mask] : capture_list().keys)
        if ((program & mask) == value) return true;
    return false;
}

/// Whether the device blits `from` into the light's pictures (RGBA16F) with a linear filter: asked once a format
static bool flow_light_blit(VkFormat from) {
    static std::mutex mu;
    static std::unordered_map<int, bool> known;
    std::lock_guard lk(mu);
    if (const auto it = known.find((int)from); it != known.end()) return it->second;
    VkFormatProperties fs{}, fd{};
    vkGetPhysicalDeviceFormatProperties(dev.physical, from, &fs);
    vkGetPhysicalDeviceFormatProperties(dev.physical, VK_FORMAT_R16G16B16A16_SFLOAT, &fd);
    const bool ok = (fs.optimalTilingFeatures & VK_FORMAT_FEATURE_BLIT_SRC_BIT) &&
                    (fs.optimalTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT) &&
                    (fd.optimalTilingFeatures & VK_FORMAT_FEATURE_BLIT_DST_BIT);
    return known[(int)from] = ok;
}

/// A flow-map water's light: the scene's colour (a level and layer of the game's target) into one of the two pictures, a
/// quarter of its size (s.mu held; outside a pass). False: not kept (said once a reason)
static bool flow_light_keep(VkCommandBuffer cmd, Image& to, Texture* color, uint32_t level, uint32_t layer) {
    const char* why = !color || !color->image ? "no colour target" : !temporal_scene_format(color->format) ? "not the scene's colour format"
                    : color->samples != VK_SAMPLE_COUNT_1_BIT ? "a multisampled target"
                    : !(color->usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) ? "its target cannot be copied from"
                    : !flow_light_blit(color->format) ? "the device does not blit its target's format with a linear filter"
                    : level >= color->levels || layer >= color->layers ? "no such level or layer" : nullptr;
    const uint32_t w = why ? 1u : std::max(1u, color->width >> level), h = why ? 1u : std::max(1u, color->height >> level);
    const uint32_t tw = std::max(1u, w / 4), th = std::max(1u, h / 4);
    if (!why && !make_image(cmd, to, VK_FORMAT_R16G16B16A16_SFLOAT, tw, th, VK_IMAGE_USAGE_TRANSFER_DST_BIT)) why = "its picture was not made";
    if (why) {
        static std::unordered_set<const char*> told;
        if (told.size() < 8 && told.insert(why).second)
            logf("vk: upscaler: motion capture: a flow-map water's light is not kept: %s; its slide is not written", why);
        return false;
    }
    full_barrier(cmd, "barrier (motion capture: before the water's light is kept)");   // (the draws before)
    VkImageBlit b{};
    b.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, level, layer, 1};
    b.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    b.srcOffsets[1] = {(int32_t)w, (int32_t)h, 1};
    b.dstOffsets[1] = {(int32_t)tw, (int32_t)th, 1};
    vkCmdBlitImage(cmd, color->image, color->layout, to.image, VK_IMAGE_LAYOUT_GENERAL, 1, &b, VK_FILTER_LINEAR);
    full_barrier(cmd, "barrier (motion capture: the water's light kept)");
    return true;
}

bool temporal_flow_under(VkCommandBuffer cmd, Texture* color, uint32_t level, uint32_t layer) {
    State& s = st();
    std::lock_guard lk(s.mu);
    const uint64_t frame = texture_frame_no();
    if (s.flow_under_frame == frame) return true;   // (kept at an earlier draw of this frame)
    if (s.flow_failed_frame == frame) return false;   // (could not be kept at an earlier draw: the pass is not ended again)
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    end_pass(cmd);
    if (!flow_light_keep(cmd, s.flow_under, color, level, layer)) return s.flow_failed_frame = frame, false;
    s.flow_under_frame = frame, s.flow_tex = color, s.flow_level = level, s.flow_layer = layer;
    s.flow_gen = texture_destroy_generation();
    static bool said = false;
    if (!said)
        said = true, logf("vk: upscaler: motion capture: a flow-map water's light is kept (%ux%u of the scene's %ux%u)",
                          s.flow_under.width, s.flow_under.height, color->width, color->height);
    return true;
}

bool temporal_flow_lit(const Texture* color, uint32_t level, uint32_t layer) {
    State& s = st();
    std::lock_guard lk(s.mu);
    return s.flow_under_frame == texture_frame_no() && s.flow_tex == color && s.flow_level == level && s.flow_layer == layer;
}

void temporal_flow_over(VkCommandBuffer cmd) {
    State& s = st();
    std::lock_guard lk(s.mu);
    // (the same target as the picture under the water, in the same frame, and no texture destroyed since: its pointer holds)
    if (s.flow_under_frame != texture_frame_no() || !s.flow_tex || s.flow_gen != texture_destroy_generation()) return;
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    end_pass(cmd);
    if (flow_light_keep(cmd, s.flow_over, s.flow_tex, s.flow_level, s.flow_layer)) s.flow_over_frame = s.flow_under_frame;
}

bool temporal_capture_take(uint64_t model, uint32_t corners, const Texture* depth, VkBuffer* buffer, VkDeviceSize* offset,
                           uint32_t stride, const CaptureFlow* flow, const CaptureScroll* scroll) {
    if (!corners || !depth || (stride != 16 && stride != 32 && stride != 64)) return false;
    State& s = st();
    const uint64_t bytes = ((uint64_t)corners * stride + 255) & ~255ull;   // (each capture on 256 bytes)
    std::lock_guard lk(s.mu);
    if (!make_capture_arenas(s)) return false;
    // (captures still here from an earlier frame: no upscale took them, the chain did not run in that frame. Kept, they
    // would be paired as this frame's draws, and the first upscale after a pause would move those surfaces by all that
    // passed since. A frame's captures are that frame's alone)
    if (const uint64_t frame = texture_frame_no(); s.captures_frame != frame) {
        s.capture_stale += s.captures.size();
        s.captures.clear(), s.arena_used = 0, s.captures_frame = frame;
    }
    if (s.captures.size() >= 4096 || s.arena_used + bytes > kCaptureArena) return false;
    int nth = 0;   // (the same model drawn twice in a frame: the n-th draw of it is the n-th the frame before)
    for (const auto& c : s.captures) nth += dlss_actor::same_model(c.key, model);
    State::Capture c;
    c.key = (model & ~0xffull) | (uint64_t)std::min(nth, 255);
    c.at = s.arena_used, c.corners = corners, c.depth = depth, c.stride = stride;
    if (flow) c.flow = true, c.fl = *flow;
    if (scroll) c.scroll = true, c.sc = *scroll;
    s.arena_used += (uint32_t)bytes;
    s.captures.push_back(c);
    s.capture_taken++;
    capture_taken = c, capture_open = true;
    *buffer = s.arenas[s.arena_at].buffer, *offset = c.at;
    return true;
}

void temporal_capture_drop() {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!capture_open) return;
    capture_open = false;
    // (the last one taken: its room given back when nothing was taken after it)
    if (!s.captures.empty() && s.captures.back().key == capture_taken.key && s.captures.back().at == capture_taken.at) {
        s.captures.pop_back();
        s.capture_taken--;
        if (s.arena_used >= capture_taken.at) s.arena_used = capture_taken.at;
    }
}

// ---- (longshot, #1449) the mesh capture: what vk_draw.cpp asks at a captured program's draw ----

bool temporal_meshcap_on() { return !meshcap_list().keys.empty() && (temporal_wanted() || temporal_fg_inputs()); }

bool temporal_meshcap_program(uint64_t program) {
    for (const auto& [value, mask] : meshcap_list().keys)
        if ((program & mask) == value) return true;
    return false;
}

namespace {
// (the listed mesh programs translated in this run, by key and variant: their stages' SPIR-V. A few at most: the list
// names few programs, and a program is translated once a variant)
std::mutex meshcap_fresh_mu;
std::unordered_map<uint64_t, std::vector<std::vector<uint32_t>>> meshcap_fresh;
constexpr size_t kMeshcapFresh = 16;
uint64_t meshcap_fresh_id(uint64_t key, uint64_t variant) { return (key * 0x9e3779b97f4a7c15ull) ^ (variant + 0x6d65736863617031ull); }
}   // namespace

void temporal_meshcap_translated(uint64_t key, uint64_t variant, const std::vector<std::vector<uint32_t>>& spirv) {
    if (!temporal_meshcap_program(key)) return;
    const uint64_t id = meshcap_fresh_id(key, variant);
    std::lock_guard lk(meshcap_fresh_mu);
    if (meshcap_fresh.size() >= kMeshcapFresh && !meshcap_fresh.count(id)) return;
    meshcap_fresh[id] = spirv;
}

bool temporal_meshcap_stage_code(uint64_t key, uint64_t variant, size_t stage, std::vector<uint32_t>& spirv) {
    std::lock_guard lk(meshcap_fresh_mu);
    const auto it = meshcap_fresh.find(meshcap_fresh_id(key, variant));
    if (it == meshcap_fresh.end() || stage >= it->second.size() || it->second[stage].empty()) return false;
    spirv = it->second[stage];
    return true;
}

VkDescriptorSetLayout temporal_meshcap_set_layout() {
    State& s = st();
    std::lock_guard lk(s.mu);
    return make_meshcap(s) ? s.meshcap_set : VK_NULL_HANDLE;
}

bool temporal_meshcap_runs(uint64_t key, const void* c4, uint32_t c4_bytes, const void* c5, uint32_t c5_bytes, VkDescriptorSet* a,
                           VkDescriptorSet* b) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!make_meshcap(s)) return false;
    const uint64_t frame = texture_frame_no();
    if (s.meshcap_taken_frame == frame) return s.meshcap_later++, false;   // (one program's draw a frame: the later ones counted)
    // (this frame's slot of the ring and the frame before's: dlss_meshcap::kRing frames, so that no slot is written again
    // while a frame that reads it may still be to run)
    const int ring = (int)dlss_meshcap::ring_of(frame), was = (int)dlss_meshcap::ring_before(frame), at = (int)(frame & 1);
    // (this frame's copies, for its run A and the next frame's run B)
    State::Upload& c = s.meshcap_copies[ring];
    const uint32_t n4 = std::min<uint32_t>(c4_bytes, dlss_meshcap::kCopyBytes), n5 = std::min<uint32_t>(c5_bytes, dlss_meshcap::kCopyBytes);
    uint8_t* m = (uint8_t*)c.map;
    std::memset(m, 0, kMeshcapCopyBytes);
    std::memcpy(m, c4, n4);
    std::memcpy(m + dlss_meshcap::kCopyBytes, c5, n5);
    const dlss_meshcap::Params pa = dlss_meshcap::params(dlss_meshcap::kLayout, false), pb = dlss_meshcap::params(dlss_meshcap::kLayout, true);
    std::memcpy(m + 2 * dlss_meshcap::kCopyBytes, &pa, sizeof pa);
    std::memcpy(m + 2 * dlss_meshcap::kCopyBytes + 256, &pb, sizeof pb);
    flush_mapped(c.memory, kMeshcapCopyBytes);
    s.meshcap_copies_frame[ring] = frame, s.meshcap_copies_key[ring] = key;
    s.meshcap_taken_frame = frame;
    if (s.meshcap_copies_frame[was] != frame - 1 || s.meshcap_copies_key[was] != key) return s.meshcap_unpaired++, false;
    if (!s.meshcap_clean[at]) return s.meshcap_dirty++, false;
    const State::Upload& p = s.meshcap_copies[was];
    const VkDescriptorBufferInfo arena{s.meshcap_arenas[at].buffer, 0, dlss_meshcap::kLayout.words * 4};
    for (int run = 0; run < 2; run++) {
        const State::Upload& k = run ? p : c;   // (run A: this frame's c4 and c5; run B: the frame before's)
        const VkDescriptorBufferInfo bi[4] = {arena,
                                              {k.buffer, 0, dlss_meshcap::kCopyBytes},
                                              {k.buffer, dlss_meshcap::kCopyBytes, dlss_meshcap::kCopyBytes},
                                              {c.buffer, 2 * dlss_meshcap::kCopyBytes + (VkDeviceSize)run * 256, sizeof(dlss_meshcap::Params)}};
        VkWriteDescriptorSet w[4]{};
        for (uint32_t i = 0; i < 4; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstSet = s.meshcap_sets[ring][run], w[i].dstBinding = i, w[i].descriptorCount = 1;
            w[i].descriptorType = i ? VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER : VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[i].pBufferInfo = &bi[i];
        }
        vkUpdateDescriptorSets(dev.device, 4, w, 0, nullptr);
    }
    *a = s.meshcap_sets[ring][0], *b = s.meshcap_sets[ring][1];
    s.meshcap_clean[at] = false, s.meshcap_used[at] = frame;
    s.meshcap_runs++;
    return true;
}

// ---- (longshot, #1449) the simulated turf's motion: the draws vk_draw.cpp notes (turf_motion draws them) ----

bool temporal_turf_on() { return turf_switch().on && (temporal_wanted() || temporal_fg_inputs()); }

void temporal_turf_note(const TurfDraw& t) {
    if (!t.pool || !t.records || !t.header || !t.depth || !t.capacity || t.type > 1) return;
    State& s = st();
    std::lock_guard lk(s.mu);
    // (draws still here from an earlier frame: no upscale took them. A frame's draws are that frame's alone)
    if (const uint64_t frame = texture_frame_no(); s.turf_frame != frame) s.turf.clear(), s.turf_frame = frame;
    if (s.turf.size() < 64) s.turf.push_back(t);
}

namespace {
/// The network's input (in_view: square-root encoded) into its output (out, ow x oh), squared back to linear colour and
/// stretched with a linear filter, at the same size a copy (shaders/dlss_out.comp). The Upscaler's Off (stretch), and the network
/// after DLAA ran before the bloom (temporal_upscale). mako (the row's MAKO Scaler): its shader in the linear filter's place,
/// set false when it was not made and the linear one drew. With the chain's lock held; false: no shader was made
bool stretch_record(VkCommandBuffer cmd, VkImageView in_view, const Texture* out, VkImageView out_view, uint32_t ow, uint32_t oh,
                    bool* mako = nullptr) {
    State& s = st();
    const bool rgba = out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    if (!make_pipelines()) return false;
    const bool scaler = mako && *mako && make_mako(rgba);
    if (mako) *mako = scaler;
    if (!scaler && rgba && !make_rgba_stretch()) return false;
    struct Disturbed {   // (the program's descriptor pushes are gone from the bind point and are pushed again)
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    full_barrier(cmd);   // (the scene's colour, written before)
    struct {
        int32_t size[2];
        float sharpness;
    } pc{{(int32_t)ow, (int32_t)oh}, scaler ? (float)std::clamp(settings_now().sharpness, 0, 100) / 100.0f : 0.0f};
    const VkDescriptorImageInfo info[2] = {{s.linear, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                           {VK_NULL_HANDLE, out_view, VK_IMAGE_LAYOUT_GENERAL}};
    VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    w[0].pImageInfo = &info[0];
    w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    w[1].pImageInfo = &info[1];
    const VkPipeline pipe = scaler ? s.mako[rgba] : rgba ? s.stretch_rgba : s.out;
    const VkPipelineLayout layout = scaler ? s.mako_layout[rgba] : rgba ? s.stretch_rgba_layout : s.out_layout;
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 2, w);
    vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, scaler ? sizeof pc : sizeof pc.size, &pc);
    vkCmdDispatch(cmd, (ow + 7) / 8, (oh + 7) / 8, 1);
    full_barrier(cmd);
    return true;
}

/// (the FPS counter's footer, upscale_route.h) An engine or Off's stretch recorded the picture: rw x rh of the 3D into ow x oh
static void route_drawn(upscale_route::Route route, int engine, uint32_t rw, uint32_t rh, uint32_t ow, uint32_t oh,
                        bool native_aa = false) {
    if (!upscale_route::wanted()) return;
    upscale_route::Sample r;
    r.route = route, r.engine = engine, r.native_aa = native_aa, r.in_w = rw, r.in_h = rh, r.out_w = ow, r.out_h = oh;
    upscale_route::publish(r);
}

/// The Upscaler's Off or MAKO Scaler (temporal_spatial): the gameplay upscale's input scaled into its output, in place of the network (temporal_upscale's
/// dispatches, found the same way). known: one of the gameplay networks by its key; else a network of that shape, taken only
/// when its input is this frame's scene (the camera temporal_note_scene_draw took) and its output the picture. true: written
bool stretch(VkCommandBuffer cmd, uint64_t key, bool known, Texture* in, VkImageView in_view, Texture* out, VkImageView out_view,
             uint32_t out_level) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!in || !in_view || !out || !out_view || !temporal_colour_pair(in->format, out->format)) return false;
    const bool rgba = out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (ow < in->width || oh < in->height) return false;   // (never a network that makes its picture smaller)
    if (!known) {
        // (the gameplay networks' formats, a picture larger than the input, and the input this frame's scene: as above)
        if (ow <= in->width) return false;
        note_output(out, out_level);
        const Camera& c = s.cam;
        if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height) return false;
    } else {
        note_output(out, out_level);
    }
    s.cam.valid = false;   // (each frame's own camera)
    bool mako = temporal_row() == ur::MAKO;
    const char* const name = mako ? "MAKO" : "Off";
    if (!stretch_record(cmd, in_view, out, out_view, ow, oh, &mako)) {
        static bool told = false;
        if (!told) told = true, logf("vk: upscaler: %s: its shader was not made: the game's upscale runs", name);
        return false;
    }
    s.mako_picture = mako ? out : nullptr, s.mako_frame = texture_frame_no();
    // (the log: once, and again at another size, as the dynamic resolution or the Render resolution row moves it)
    static uint64_t told = 0;
    static VkFormat told_format = VK_FORMAT_UNDEFINED;
    static bool told_mako = false;
    const uint64_t sizes = (uint64_t)in->width << 48 | (uint64_t)in->height << 32 | (uint64_t)ow << 16 | oh;
    if (told != sizes || told_format != out->format || told_mako != mako) {
        told = sizes, told_format = out->format, told_mako = mako;
        logf("vk: upscaler: %s: network %016llx left out, its input %s (%ux%u -> %ux%u), %s output",
             temporal_row() == ur::MAKO ? "MAKO" : "Off", (unsigned long long)key,
             mako ? "scaled by MAKO's shader" : "stretched linearly", in->width, in->height, ow, oh, rgba ? "RGBA16F" : "packed");
    }
    route_drawn(upscale_route::Route::Stretch, mako ? ur::MAKO : ur::OFF, in->width, in->height, ow, oh);
    return true;
}

/// (longshot) Frame generation's inputs with no engine drawing (temporal_fg_inputs: the game's own upscaler, or the Upscaler's
/// Off, with AMD FSR 3.1's frame interpolation asked for): the chain's motion, the camera's and the skinned draws' own
/// (actor_motion), made as an engine's would be and handed to FSR's (vk_fsr3_inputs.h take_motion), whose own is the
/// camera's alone. Nothing is upscaled: the network runs (or Off's stretch, after this), and no jitter is asked of the host
/// (s.jitter is not published), so the scene is drawn as the game draws it. The same dispatches as temporal_upscale, found
/// the same way: known, one of the gameplay networks; else one of that shape whose input is this frame's scene
void fg_inputs(VkCommandBuffer cmd, bool known, Texture* in, VkImageView in_view, Texture* out, uint32_t out_level) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!in || !in_view || !out || !temporal_colour_pair(in->format, out->format)) return;
    if (!known && (out->width >> out_level) <= in->width) return;
    note_output(out, out_level);   // (the scene sizes the camera and the skinned draws are taken at follow from it)
    const Camera cam = s.cam;
    if (!temporal_spatial()) s.cam.valid = false;   // (each frame's own camera; with Off, the stretch after this takes it)
    struct SkinsDone {   // (the skinned draws, each frame's own: actor_motion takes them, or they go here)
        State& s;
        ~SkinsDone() { s.skins.clear(); }
    } skins_done{s};
    const uint64_t now = texture_frame_no();
    if (!cam.valid || now - cam.frame > 1 || in->width != cam.width || in->height != cam.height) return;
    if (cam.depth_gen != texture_destroy_generation() || !temporal_scene_format(cam.scene_format)) return;
    const uint32_t rw = in->width, rh = in->height;
    if (cam.depth->width != rw || cam.depth->height != rh || !(cam.depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        cam.depth->samples != VK_SAMPLE_COUNT_1_BIT || !(cam.depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT))
        return;
    if (!make_pipelines()) return;
    const VkImageView dview = depth_view(cam.depth);
    if (!dview) return;
    free_dead(false);
    s.asked = now, s.holding = true;   // (temporal_idle lets them go 120 frames after the last)
    struct Disturbed {   // (from here commands are recorded: the program's descriptor pushes are pushed again after)
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    const bool packed_fg = opts.hdr == 0 && packed_color_supported() && make_packed_prep();
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!make_image(cmd, s.color, packed_fg ? VK_FORMAT_B10G11R11_UFLOAT_PACK32 : VK_FORMAT_R16G16B16A16_SFLOAT, rw, rh) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, rw, rh, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, rw, rh, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied))
        return;
    // (the motion as temporal_upscale makes it: from this frame's jittered clip space to the frame before's without its
    // jitter, the depth plain. The camera has no jitter here, none being asked of the host, but one is taken off if it has)
    float previous[16];
    std::memcpy(previous, s.fg_last_vp, sizeof previous);
    dlss_math::unjitter(previous, s.fg_last_jitter);
    struct {
        float reproject[16];
        float jitter[2];
        int32_t size[2];
        int32_t flags;
    } pc{};
    const bool history = s.fg_last_frame && now - s.fg_last_frame <= 2;
    // (and not across a camera cut: FSR's own inputs then start again too, the same test)
    const bool motion = history && dlss_math::reprojection(cam.current, previous, pc.reproject) &&
                        !temporal_camera_cut(pc.reproject, cam.projection);
    pc.jitter[0] = cam.jitter[0], pc.jitter[1] = cam.jitter[1];
    pc.size[0] = (int32_t)rw, pc.size[1] = (int32_t)rh;
    pc.flags = motion ? 1 : 0;
    const uint64_t fg_last = s.fg_last_frame;   // (the poses actor_motion pairs with were kept at that frame)
    s.fg_last_frame = now;
    std::memcpy(s.fg_last_vp, cam.current, sizeof s.fg_last_vp);
    s.fg_last_jitter[0] = cam.jitter[0], s.fg_last_jitter[1] = cam.jitter[1];
    // (without a frame before to move from the motion is zero and not handed over, FSR's own inputs this frame; the skinned
    // draws are drawn all the same, as their poses are the next frame's frame before)
    full_barrier(cmd);   // (the scene's colour and depth, written before)
    texture_transition_layout(cmd, cam.depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
    {
        const VkDescriptorImageInfo info[5] = {{s.point, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                               {s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL},
                                               {VK_NULL_HANDLE, s.color.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.depth.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.motion.view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 2 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        const VkPipeline fg_prep = packed_fg ? s.prep_packed : s.prep;
        const VkPipelineLayout fg_prep_layout = packed_fg ? s.prep_packed_layout : s.prep_layout;
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, fg_prep);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, fg_prep_layout, 0, 5, w);
        vkCmdPushConstants(cmd, fg_prep_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        vkCmdDispatch(cmd, (rw + 7) / 8, (rh + 7) / 8, 1);
    }
    full_barrier(cmd);
    const int actors = actor_motion(cmd, cam, previous, rw, rh, dview, motion, fg_last);
    const int captured = capture_motion(cmd, cam, rw, rh, dview, motion, fg_last);   // (longshot, #1449)
    const int turfed = turf_motion(cmd, cam, previous, rw, rh, dview, motion, fg_last);   // (longshot, #1449: the turf's blades)
    const int meshed = meshcap_motion(cmd, cam, previous, rw, rh, dview, motion, fg_last);   // (longshot, #1449: the short blades)
    if (actors || captured || turfed || meshed) full_barrier(cmd);
    const bool taken = motion && fsr3_inputs::take_motion(cmd, s.motion.image, rw, rh);
    s.vrs_in = {s.color.view, motion ? s.motion.view : VK_NULL_HANDLE, s.color.width, s.color.height, true, !motion};
    s.vrs_rw = rw, s.vrs_rh = rh, s.vrs_frame = now;
    if (!s.fg_told && taken) {
        s.fg_told = true;
        logf("vk: frame generation: the chain's motion (the skinned draws' own in it: %d this frame) for AMD FSR 3.1, "
             "%ux%u, with no engine drawing", actors, rw, rh);
    }
}
/// (longshot) DLAA before the bloom did not run this frame, so it runs at the network, after the bloom and the tone map: why,
/// when it changes and every 600th time
bool pre_fail(const char* why) {
    State& s = st();
    static uint64_t repeats = 0;
    if (why != s.pre_reason || ++repeats % 600 == 0)
        logf("vk: NVIDIA DLAA: not before the bloom this frame (%s): it runs at the game's upscale", why);
    if (why != s.pre_reason) s.pre_reason = why, repeats = 0;
    return false;
}

/// (longshot) At the frame's end (its gameplay upscale): the place of the next frame's DLAA before the bloom (pre_bloom.h learn),
/// logged when it changes (the first 20 times, then every 600th)
void pre_learn(State& s) {
    const pre_bloom::Trigger t = pre_bloom::learn(s.pre);
    static uint64_t changes = 0;
    if (!(t == s.pre_trigger) && (changes++ < 20 || changes % 600 == 0)) {
        if (s.pre.late)
            logf("vk: NVIDIA DLAA: the scene was drawn into after it ran before the bloom (frame %llu): the next frame runs it "
                 "at the game's upscale", (unsigned long long)texture_frame_no());
        else if (t.valid)
            logf("vk: NVIDIA DLAA: the first pass to read the scene after its last draw is program %016llx, the scene's "
                 "reader %u of %u (in play, the bloom's first): DLAA runs before it",
                 (unsigned long long)t.key, t.place + 1, s.pre.samplers);
        else
            logf("vk: NVIDIA DLAA: no pass read the scene after its last draw this frame (%u readers): DLAA runs at the game's "
                 "upscale", s.pre.samplers);
    }
    s.pre_trigger = t;
}

/// Whether to log the engine's first picture: another engine, or (longshot) the other place, before the bloom or at the network
/// (the first 20 changes, then every 600th: a scene that moves it back and forth says so without filling the log)
bool route_told(State& s, const TemporalEngine* e, bool pre) {
    static uint64_t changes = 0;
    const bool changed = s.told_first != e || s.pre_last_told != pre;
    s.told_first = e, s.pre_last_told = pre;
    return changed && (changes++ < 20 || changes % 600 == 0);
}

/// (longshot) A change of place, before the bloom or at the network, in the log: whether that frame's motion was kept from the
/// engine's frame at the other place (moved, draw_engine), the actors drawn over it, and whether AMD FSR 3.1's frame
/// interpolation took it (vk_fsr3_inputs.h take_motion: its inputs are made at the game's upscale, so DLAA run before the
/// bloom comes ahead of them, and FSR keeps its own, the camera's). The first 20 changes, then every 600th, as route_told
void place_told(const char* name, bool pre, uint64_t now, bool made, uint64_t moved, bool motion, int actors,
                bool fsr_wanted, bool fsr_took) {
    static uint64_t changes = 0;
    if (!(changes++ < 20 || changes % 600 == 0)) return;
    char kept[128];
    if (made) snprintf(kept, sizeof kept, "a new feature: no motion");
    else if (motion) snprintf(kept, sizeof kept, "the motion kept from frame %llu, %d actors drawn over it",
                              (unsigned long long)moved, actors);
    else if (!moved || now - moved > 2) snprintf(kept, sizeof kept, "no motion: no frame before within 2");
    else snprintf(kept, sizeof kept, "no motion: no reprojection to the frame before");
    logf("vk: %s changed place, %s the game's bloom (frame %llu): a new history, %s; FSR 3.1's frame interpolation %s",
         name, pre ? "before" : "after", (unsigned long long)now, kept,
         !fsr_wanted ? "not on" : fsr_took ? "took it" : motion ? "did not take it" : "keeps its own");
}

/// The engine's evaluation of this frame, with the chain's lock held: at the gameplay upscale (pre false: in, the network's input
/// as it samples it, square-root encoded; out, its output), or before the game's bloom (pre true, temporal_pre_bloom: in and
/// out the scene's colour, linear light, the picture written back into it). key: the program it runs at, for the log. false:
/// not this frame, the reason logged (fail: the network runs; pre_fail: it runs at the network instead)
/// (longshot) For temporal_dlss_drawing: DLSS or DLAA drew this frame's upscale, the input of which the game's own
/// anti-aliasing makes. Not DLAA before the bloom (pre): that runs before the tone map and the game's pass, which stays
void dlss_drew_upscale(std::atomic<uint64_t>& frame, int mode, bool pre, uint64_t now) {
    if (!pre && mode == ur::DLSS) frame.store(now + 1, std::memory_order_relaxed);
}

bool draw_engine(VkCommandBuffer cmd, State& s, int mode, const Camera& cam, uint64_t key, bool pre, const Texture* in,
                 VkImageView in_view, const Texture* out, VkImageView out_view, uint32_t out_level) {
    const auto no = [pre](const char* why) { return pre ? pre_fail(why) : fail(why); };
    Engine& engine = engine_of(mode);
    if (!engine.e || engine.failed) return no("it failed earlier");
    s.asked = texture_frame_no(), s.holding = true;   // (not after a failure: what it holds is let go, temporal_idle)
    if (!in || !in_view || !out || !out_view) return no("no input or output view");
    if (!cam.valid || texture_frame_no() - cam.frame > 1) return no("no scene camera this frame");
    if (!temporal_scene_format(cam.scene_format) || !temporal_scene_format(in->format))
        return no("unexpected scene colour format");
    // (before the bloom the scene is linear light whatever its format: the RGBA16F scene's route is the network's)
    const bool rgba_scene = !pre && scene_rgba16f() && ur::takes_rgba16f_scene(mode) &&
                        temporal_scene_format(VK_FORMAT_R16G16B16A16_SFLOAT);
    if (cam.depth_gen != texture_destroy_generation()) return no("the scene depth may be gone");
    const uint32_t rw = in->width, rh = in->height;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (rw != cam.width || rh != cam.height) return no("the input is not the scene's size");
    if (cam.depth->width != rw || cam.depth->height != rh || !(cam.depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        cam.depth->samples != VK_SAMPLE_COUNT_1_BIT || !(cam.depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT))
        return no("unexpected scene depth");
    if (!temporal_colour_pair(in->format, out->format) || !dlss_checks::scene_size_fits(rw, rh, ow, oh))
        return no("unexpected output");
    if (!engine.started) engine.started = true, engine.ok = engine.e->start();
    if (!engine.ok) {
        engine.failed = true;
        return no("not available");
    }
    if (!make_pipelines()) {
        engine.failed = true;
        return no("its shaders were not made");
    }
    const VkImageView dview = depth_view(cam.depth);
    if (!dview) return no("no view of the scene depth");
    // Give queued small scenes three frames to reach the requested native size.
    // Some games keep a smaller scene even at full scale: then use native AA at that size.
    // Creating DLAA for that queued scene would replace the feature twice in successive frames.
    // (longshot) The same for FSR 4's and XeSS's native AA entered from their scaled mode: the queued frames are drawn by the
    // scaled engine. Made at a queued size, FSR 4's native context can fail at the VRAM limit, and the engine then stays off
    // until the player changes the upscaler
    const ActiveUpscaler active = temporal_active();
    const bool fixed_native_aa = effective_fixed_native_aa();
    const bool entering_native =
        fixed_native_aa && s.drawing == engine.e && s.drawn_engine == active.engine && !s.drawn_native_aa;
    const bool queued_native = entering_native && (rw != ow || rh != oh);
    const uint64_t frame = texture_frame_no();
    if (queued_native && !s.dlaa_waiting) s.dlaa_waiting = true, s.dlaa_wait_frame = frame;
    const bool wait_expired = queued_native && (frame < s.dlaa_wait_frame || frame - s.dlaa_wait_frame >= 3);
    if (wait_expired)
        logf("vk: %s native scene still %ux%u after three frames; using it for output %ux%u",
             name_of(mode, true), rw, rh, ow, oh);
    const bool waiting_for_native = queued_native && !wait_expired;
    if (!waiting_for_native) s.dlaa_waiting = false;
    if (s.drawing != engine.e) {   // (another engine than the one before: that one's state let go, and a new history)
        if (s.drawing) {
            logf("vk: upscaler: %s in place of %s (frame %llu)", engine.e->name, s.drawing->name,
                 (unsigned long long)texture_frame_no());
            s.drawing->release();
        }
        s.drawing = engine.e;
        s.last_frame = 0;
    }
    // (Fixed 100% Native AA: the engine at the render size, anti-aliasing alone; its picture then scaled to the output's by
    // dlss_out.comp)
    const bool native = fixed_native_aa && !waiting_for_native;
    const uint32_t dw = native ? rw : ow, dh = native ? rh : oh;
    // (from here commands are recorded, the engine's own too: whichever way this returns, the program's descriptor pushes are
    // gone from the bind point and are pushed again)
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    uint32_t iw = rw, ih = rh;
    const char* why = nullptr;
    const int ready = engine.e->prepare(cmd, rw, rh, dw, dh, native, &iw, &ih, &why);
    if (ready < 0) {
        engine.failed = true;
        return no(why ? why : "it could not be made");
    }
    if (ready == 0) return no(why ? why : "not this frame");
    {   // (the first gameplay upscale: its render size, and whether the feature made ahead (RX_VK_DLSS_PREWARM) took it)
        static bool first = true;
        if (first) {
            first = false;
            logf("vk: %s: the first gameplay upscale, %ux%u -> %ux%u: %s", engine.e->name, rw, rh, dw, dh,
                 ready == 1 ? "the feature already made took it" : "its feature made in this frame");
        }
    }
    if (rgba_scene && (!engine.e->hdr || !engine.e->hdr()))
        return fail(mode == ur::FSR4   ? "the RGBA16F scene waits for the native HDR FSR 4 context"
                    : mode == ur::XESS ? "the RGBA16F scene waits for the native HDR XeSS context"
                    : mode == ur::FSR3 ? "the RGBA16F scene waits for the native HDR FSR 3.1 path"
                                       : "the RGBA16F scene waits for the native HDR DLSS feature");
    // (longshot) the scene before its tone map goes past 1 at every highlight: only a feature made for HDR colour takes it
    // (vk_dlss.cpp prepare, temporal_hdr_input)
    if (pre && (!engine.e->hdr || !engine.e->hdr())) return no("its feature is not made for HDR colour");
    // (the pair of formats: the RGBA16F scene's network RGBA16F, or the scene's own RGBA16F before the bloom,
    // written back by the typed output pass)
    const bool rgba = pre ? in->format == VK_FORMAT_R16G16B16A16_SFLOAT
                          : rgba_scene && in->format == VK_FORMAT_R16G16B16A16_SFLOAT &&
                                out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    const uint64_t drawn = s.last_frame;   // (longshot: the engine's frame before, ahead of this frame's changes: moved)
    if (s.rgba_last != rgba_scene || s.history_input != in->format) {
        if (rgba_scene || s.rgba_last || s.history_input == VK_FORMAT_R16G16B16A16_SFLOAT)
            logf("vk: RGBA16F scene %s: %s route; scene format %u, network input %u, output %u",
                 ur::spec_for(mode).short_name,
                 rgba ? "RGBA16F linear" : "packed", (unsigned)cam.scene_format, (unsigned)in->format, (unsigned)out->format);
        s.rgba_last = rgba_scene;
        s.history_input = in->format;
        s.last_frame = 0;
    }
    // (longshot) before the bloom or at the network: the scene's linear light or the tone-mapped picture, a history of each
    // of its own. A frame that moves it from one to the other starts a new one: the engine's, not the motion's. The
    // camera and the actors' poses are the same either side of the bloom: moved keeps the engine's frame before for the
    // motion: that frame's motion vectors are the camera's and the actors', not zeros. NGX's frame generation still
    // starts a new one with the engine's (vk_dlss.cpp dlss_fg_inputs: f.reset); DLSS Frame Generation through Streamline
    // keeps its own (vk_dlssg.cpp dlssg_inputs: told to reset, it makes no frame, and the game's frame presented alone
    // upsets the driver's pacing of the frames after it)
    uint64_t moved = 0;
    const bool placed = s.pre_last != pre;   // (for the log: place_told)
    if (s.pre_last != pre) s.pre_last = pre, s.last_frame = 0, moved = drawn;
    if (ready == 2) s.engines_made++, s.last_frame = 0, moved = 0;   // (made just now: a new history)
    // (an engine made for HDR colour, as prepare made it this frame: the game's native HDR goes past 1, and the LDR pass's
    // clamp cut every highlight at the paper white, a flat picture. It is given linear light and gives it back: the HDR pair)
    const bool hdr = engine.e->hdr && engine.e->hdr();
    const bool packed_storage = packed_color_supported();
    VkFormat color_fmt = temporal_target_format(mode, hdr, pre, rgba, opts.hdr, packed_storage);
    const bool packed_color = color_fmt == VK_FORMAT_B10G11R11_UFLOAT_PACK32 && make_packed_prep();
    if (!packed_color) color_fmt = VK_FORMAT_R16G16B16A16_SFLOAT;
    // (NVIDIA DLSS Frame Generation through NGX copies the depth and the motion each frame, vk_dlss.cpp dlss_fg_inputs: a
    // transfer's source too, always, so the Frame generation by row can turn it on at any time)
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!make_image(cmd, s.color, color_fmt, iw, ih) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, iw, ih, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, iw, ih, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied) ||
        !make_image(cmd, s.output, color_fmt, dw, dh, VK_IMAGE_USAGE_TRANSFER_DST_BIT))   // (FSR 3.1 copies in)
        return no("its images were not made");

    // (longshot) the projection without this frame's jitter, for an engine that makes its depth constants from it (FSR 3.1), and
    // its depth reversed for FSR's passes where the near plane is at 0 (fsr3_math.h): bit 3 of the prep's flags
    float projection[16];
    std::memcpy(projection, cam.projection, sizeof projection);
    dlss_math::unjitter(projection, cam.jitter);
    bool fsr_flip = false;
    if (engine.e->fsr_depth) {
        fsr3_math::Camera fc;
        if (!fsr3_math::camera_from_projection(projection, fc)) return no("the scene's projection is not one FSR takes");
        fsr_flip = fc.flip_depth;
    }
    const uint64_t now = texture_frame_no();
    const uint64_t last = s.last_frame;
    bool reset = !last || now - last > 2;
    struct {
        float reproject[16];
        float jitter[2];
        int32_t size[2];
        int32_t flags;
    } pc{};
    static const bool show_motion = getenv("RX_VK_DLSS_DEBUG") && !strcmp(getenv("RX_VK_DLSS_DEBUG"), "motion");
    // (the motion without the jitter: from this frame's jittered clip space to the frame before's without its jitter.
    // A jitter moves clip x by jitter * w: taken off the previous matrix's first two rows)
    // (the frame before's camera as the engine last drew it: the buffer's own slot for it, 0x180, holds zeros in this version)
    float previous[16];
    std::memcpy(previous, s.last_vp, sizeof previous);
    dlss_math::unjitter(previous, s.last_jitter);
    // (the frame the camera before was drawn at: the engine's last, or across a change of place its frame before, moved)
    const uint64_t seen = last ? last : moved;
    // (across a camera cut, temporal_camera_cut, the frame before's picture is another shot: no motion either, so DLSS Frame
    // Generation through Streamline, which learns a reset from the motion alone, starts again with the engines and NGX's)
    const bool motion = seen && now - seen <= 2 && dlss_math::reprojection(cam.current, previous, pc.reproject) &&
                        !temporal_camera_cut(pc.reproject, projection);
    if (!motion) reset = true;   // (without a valid reprojection, prior history has no mapping to this camera)
    pc.jitter[0] = cam.jitter[0], pc.jitter[1] = cam.jitter[1];
    pc.size[0] = (int32_t)rw, pc.size[1] = (int32_t)rh;
    pc.flags = (motion ? 1 : 0) | (show_motion ? 2 : 0) | (fsr_flip ? 8 : 0);
    // The network receives perceptual colour after the scene pass: decode it even when its storage is RGBA16F.
    if (rgba && !make_rgba_output()) return no("the RGBA16F output shader was not made");
    // (longshot) the scene before its tone map is linear light already: taken as it is (prep_lin), and given back as it is
    const VkPipeline prep_pipe = pre ? s.prep_lin : hdr ? s.prep_hdr : s.prep;
    const VkPipeline out_pipe = rgba ? s.out_rgba : hdr ? s.out_hdr : s.out;
    const VkPipelineLayout prep_layout = pre ? s.prep_lin_layout : hdr ? s.prep_hdr_layout : s.prep_layout;
    const VkPipelineLayout out_layout = rgba ? s.out_rgba_layout : hdr ? s.out_hdr_layout : s.out_layout;

    const auto prep = [&] {
        const VkDescriptorImageInfo info[5] = {{s.point, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                               {s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL},
                                               {VK_NULL_HANDLE, s.color.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.depth.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.motion.view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 2 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        if (packed_color) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.prep_packed);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.prep_packed_layout, 0, 5, w);
            vkCmdPushConstants(cmd, s.prep_packed_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        } else {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, prep_pipe);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, prep_layout, 0, 5, w);
            vkCmdPushConstants(cmd, prep_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        }
        vkCmdDispatch(cmd, (rw + 7) / 8, (rh + 7) / 8, 1);
    };
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_ACCESS_2_MEMORY_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT |
                      VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT |
                      VK_ACCESS_2_TRANSFER_READ_BIT);   // (the scene's colour, depth, and actor buffers, written before)
    texture_transition_layout(cmd, cam.depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
    // (longshot, issue 2205) markers of their own for the chain's passes, the evaluate and the output: in a device-lost
    // report they read as the network's draw (key) otherwise, its marker the last one before them
    checkpoint_mark(cmd, key, 'p');
    prep();
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT |
                      VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT |
                      VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT |
                      VK_ACCESS_2_TRANSFER_READ_BIT);
    // (what moves by itself: the skinned draws drawn again over the camera's motion, with their own)
    const int actors = actor_motion(cmd, cam, previous, rw, rh, dview, motion, seen);
    // (longshot, #1449: the captured draws over both, their motion from their own vertex stage's positions)
    const int captured = capture_motion(cmd, cam, rw, rh, dview, motion, seen);
    // (longshot, #1449: the simulated turf's blades over all three, each paired with itself by its root)
    const int turfed = turf_motion(cmd, cam, previous, rw, rh, dview, motion, seen);
    // (longshot, #1449: the captured mesh programs' runs, the short blades' wind)
    const int meshed = meshcap_motion(cmd, cam, previous, rw, rh, dview, motion, seen);
    if (actors || captured || turfed || meshed)
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                      VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT);
    if (show_motion && (actors || captured || turfed || meshed)) {   // (RX_VK_DLSS_DEBUG=motion: the motion as it is now, the actors' and the captures' in it)
        pc.flags = 4;
        prep();
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                      VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT);
    }
    TemporalFrame f;
    f.color = s.color.shown(), f.depth = s.depth.shown(), f.motion = s.motion.shown();
    f.output = s.output.shown();
    f.render_w = rw, f.render_h = rh;
    // (the jitter in render pixels, x right and y down)
    dlss_math::jitter_to_pixels(cam.jitter, rw, rh, f.jitter);
    f.reset = reset;
    if (cam.near_z > 0.0f) f.near_z = cam.near_z, f.far_z = cam.far_z, f.fov_y = cam.fov_y;
    std::memcpy(f.projection, projection, sizeof f.projection);
    f.jitter_phases = (uint32_t)dlss_jitter_phases(rw, rh, dw, dh);
    f.depth_reversed = fsr_flip;   // (the prep wrote 1 - d: bit 3 of its flags)
    if (!s.told_camera && cam.near_z > 0.0f) {
        s.told_camera = true;
        logf("vk: upscaler: the scene's camera: near %.3f, far %.1f, vertical field of view %.1f degrees", cam.near_z,
             cam.far_z, cam.fov_y * 57.29578f);
    }
    checkpoint_mark(cmd, key, 'e');
    // (async DLSS, vk_dlss.h: on the graphics queue as always where what follows DLSS is not held, or takes its picture or the scene's
    // depth at once)
    TemporalImage async_show;
    bool async_moved = false;
    const bool dlss = !strcmp(engine.e->short_name, "DLSS");
    if (dlss_async_on() && (dlss || dlss_async_sent())) {   // (another engine: behind the jobs so far, DLSS 5's images are shared with them)
        const char* why = !dlss ? "another upscaler draws" : pre ? "DLAA before the bloom" : framegen_on() || dlssg_loaded() ? "frame generation" : reactive::wanted() ? "the reactive mask"
                        : world_layer_any() ? "a mod's world layer" : fx_any() ? "a mod's screen effects"
                        : reshade::enabled.load(std::memory_order_relaxed) ? "ReShade" : !dlss_async_can_split() ? "the recording cannot be split here" : nullptr;
        async_moved = dlss_async_move(f, async_show, why, hdr);
    }
    if (!async_moved && s.async_moved) f.reset = true;   // (this queue's DLSS did not see the frames before)
    s.async_moved = async_moved;
    if (async_moved) {
        s.tail_depth = f.depth, s.tail_depth_frame = now;
        std::swap(s.color, s.alt_color), std::swap(s.depth, s.alt_depth);
        std::swap(s.motion, s.alt_motion), std::swap(s.output, s.alt_output);
    }
    const bool evaluated = async_moved || engine.e->evaluate(cmd, f);
    if (!evaluated) {
        if (engine.e->retry || (engine.e->retry_evaluation && engine.e->retry_evaluation())) {
            s.last_frame = 0;
            return no("its evaluation failed this frame");
        }
        logf("vk: %s: its evaluation failed: the game's upscale from now on", engine.e->name);
        engine.failed = true;
        return false;   // (the network writes its output over whatever the evaluation did)
    }
    const bool vrs_sqrt = packed_color || (!pre && !hdr);
    s.vrs_in = {f.color.view, motion ? f.motion.view : VK_NULL_HANDLE, f.color.width, f.color.height, vrs_sqrt, f.reset};
    s.vrs_rw = rw, s.vrs_rh = rh, s.vrs_frame = now;
    // (longshot) DLSS 5 over the upscaler's picture, before the HUD (vk_dlss.cpp dlss_nr_chain, its own barriers): its picture
    // shown instead
    f.nr_scale = dlss_nr_scale();
    TemporalImage final_picture = async_moved ? async_show : f.output, nr_picture;
    checkpoint_mark(cmd, key, 'n');
    if (!async_moved && dlss_nr_chain(cmd, f, hdr, nr_picture)) final_picture = nr_picture;   // (else on the compute queue, behind DLSS)
    checkpoint_mark(cmd, key, 'o');
    const auto output_pass = [ow, oh, sampler = native ? s.linear : s.point, final_picture, out_view = out_view, out_pipe, out_layout](VkCommandBuffer cmd) {
        const int32_t opc[2] = {(int32_t)ow, (int32_t)oh};
        const VkDescriptorImageInfo info[2] = {{sampler, final_picture.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, out_view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        w[0].pImageInfo = &info[0];
        w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        w[1].pImageInfo = &info[1];
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, out_pipe);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, out_layout, 0, 2, w);
        vkCmdPushConstants(cmd, out_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof opc, opc);
        vkCmdDispatch(cmd, (ow + 7) / 8, (oh + 7) / 8, 1);
    };
    if (async_moved) dlss_async_tail_add(output_pass);   // (in the frame's tail)
    else output_pass(cmd);
    // (NVIDIA DLSS Frame Generation through NGX, vk_dlss.cpp: this frame's depth, motion and camera for the present's made
    // frames. Nothing unless the run asked for it)
    dlss_fg_inputs(cmd, f, cam.projection, cam.current, cam.jitter, motion);
    // (longshot) and AMD FSR 3.1's frame interpolation: this motion, the skinned draws' own in it, over the camera's alone that
    // its own inputs made at this dispatch (vk_fsr3_inputs.h take_motion). Nothing unless it is asked for
    const bool fsr_wanted = framegen_route::fg_needs_scene_inputs([] { return fsr3fi::frames_wanted() != 0; }, fsr4_fg_wanted);
    const bool fsr_took = motion && fsr_wanted && fsr3_inputs::take_motion(cmd, f.motion.image, rw, rh);
    if (placed) place_told(name_of(mode, native), pre, now, ready == 2, moved, motion, actors, fsr_wanted, fsr_took);
    // (longshot) and NVIDIA DLSS Frame Generation through Streamline (vk_dlssg.cpp): the same inputs. Nothing without it
    dlssg_inputs(cmd, f, cam.projection, cam.current, cam.jitter, motion);
    s.last_frame = now;
    s.drawn_engine = active.engine;
    s.drawn_native_aa = native;
    dlss_drew_upscale(s.dlss_frame, mode, pre, now);
    s.last_jitter[0] = cam.jitter[0], s.last_jitter[1] = cam.jitter[1];
    // (for the status line, temporal_status: the jitter the engine was given, in render pixels)
    s.status_jitter[0] = f.jitter[0], s.status_jitter[1] = f.jitter[1], s.status_motion = motion;
    s.status_drawn++;

    std::memcpy(s.last_vp, cam.current, sizeof s.last_vp);
    s.jitter.publish(rw, rh, (uint32_t)dlss_jitter_phases(rw, rh, dw, dh), now);
    if (pre) {   // (longshot: the network copies its input this frame, temporal_upscale)
        s.pre_drawn = now, s.status_pre++;
        if (s.pre_reason) logf("vk: NVIDIA DLAA runs before the bloom again (frame %llu)", (unsigned long long)now);
        s.pre_reason = nullptr;
        if (route_told(s, engine.e, true))
            logf("vk: NVIDIA DLAA draws before the game's bloom and tone map: %ux%u, at program %016llx", rw, rh,
                 (unsigned long long)key);
        route_drawn(upscale_route::Route::Engine, mode, rw, rh, rw, rh, true);
        return true;
    }
    if (s.reason) logf("vk: %s draws the upscale again (frame %llu)", engine.e->name, (unsigned long long)now);
    s.reason = nullptr;
    // (RX_VK_DLSS_DEBUG=alternate, a test's reference: every other frame the game's own upscale over the engine's, which still
    // draws and keeps its history. A frame of it then has the game's picture of the frames either side to be measured against)
    static const bool alternate = getenv("RX_VK_DLSS_DEBUG") && !strcmp(getenv("RX_VK_DLSS_DEBUG"), "alternate");
    if (alternate && (now & 1)) return false;
    if (route_told(s, engine.e, false))
        logf("vk: %s draws the game's upscale: %ux%u -> %ux%u%s", name_of(mode, native), rw, rh, ow, oh,
             show_motion ? " (its motion shown)" : "");
    route_drawn(upscale_route::Route::Engine, mode, rw, rh, ow, oh, native);
    return true;
}
}  // namespace

bool temporal_fg_inputs() {
    return temporal_mode() == ur::GAME &&
           framegen_route::fg_needs_scene_inputs([] { return fsr3fi::frames_wanted() != 0; }, fsr4_fg_wanted);
}

void temporal_world_depth(VkCommandBuffer cmd, bool known, const Texture* in, const Texture* out, uint32_t out_level) {
    if (!world_depth_wanted() || !in || !out) return;
    State& s = st();
    std::lock_guard lk(s.mu);
    // (the gameplay networks' formats, a picture larger than the input unless the network is a known one: as temporal_upscale)
    if (!temporal_colour_pair(in->format, out->format) || (!known && (out->width >> out_level) <= in->width)) return;
    note_output(out, out_level);   // (the scene sizes temporal_note_scene_draw takes follow from it, with no engine too)
    const Camera& c = s.cam;
    if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height || !c.depth ||
        c.depth_gen != texture_destroy_generation())
        return;
    world_depth_record(cmd, c.depth->image, c.depth->format, c.depth->aspect, c.depth->samples, c.depth->width,
                       c.depth->height, c.width, c.height, c.projection);
}

void temporal_note_picture(const Texture* picture, uint32_t level) {
    if (picture) note_output(picture, level);
}

bool temporal_world_scene(TemporalScene& out) {
    if (!world_layer_any() && !sharpen_depth_wanted()) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const Camera& c = s.world_cam;   // (not cam: the upscaler that drew this frame's upscale took it, before the world layer)
    if (!c.valid || texture_frame_no() - c.frame > 1 || !c.depth || c.depth_gen != texture_destroy_generation() || !c.width ||
        !c.height)
        return false;
    std::memcpy(out.view_projection, c.current, sizeof out.view_projection);
    std::memcpy(out.projection, c.projection, sizeof out.projection);
    out.jitter[0] = c.jitter[0], out.jitter[1] = c.jitter[1];
    out.depth = c.depth, out.width = c.width, out.height = c.height;
    return true;
}

bool temporal_scene_depth(const Texture* in, TemporalScene& out) {
    if (!in) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const Camera& c = s.cam;   // (the camera of the scene the upscale is about to take: as temporal_world_depth's)
    if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height || !c.depth ||
        c.depth_gen != texture_destroy_generation())
        return false;
    std::memcpy(out.view_projection, c.current, sizeof out.view_projection);
    std::memcpy(out.projection, c.projection, sizeof out.projection);
    out.jitter[0] = c.jitter[0], out.jitter[1] = c.jitter[1];
    out.depth = c.depth, out.width = c.width, out.height = c.height;
    return true;
}

bool temporal_mako_drew(const Texture* picture) {
    State& s = st();
    std::lock_guard lk(s.mu);
    const bool drew = picture && s.mako_picture == picture && s.mako_frame == texture_frame_no();
    if (drew) s.mako_picture = nullptr;
    return drew;
}

VkImageView temporal_scene_depth_view(VkCommandBuffer cmd, Texture* depth) {
    if (!depth || !depth->image) return VK_NULL_HANDLE;
    State& s = st();
    std::lock_guard lk(s.mu);
    const VkImageView view = depth_view(depth);   // (its cache let go whenever a texture is destroyed)
    if (!view) return VK_NULL_HANDLE;
    // (as the upscalers and ReShade sample it: read-only, so a compressed depth is made readable first)
    texture_transition_layout(cmd, depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
    depth->last_frame = texture_frame_no();
    depth->last_value = std::max(depth->last_value, vk_retirement_value());
    return view;
}

VkImageView temporal_tail_depth(uint32_t width, uint32_t height) {
    State& s = st();
    std::lock_guard lk(s.mu);
    const TemporalImage& d = s.tail_depth;
    return d.view && s.tail_depth_frame == texture_frame_no() && d.width >= width && d.height >= height ? d.view : VK_NULL_HANDLE;
}

bool temporal_upscale(VkCommandBuffer cmd, uint64_t key, bool known, Texture* in, VkImageView in_view, Texture* out,
                      VkImageView out_view, uint32_t out_level) {
    const int mode = temporal_mode();
    // (longshot) no engine, and AMD FSR 3.1's frame interpolation asked for: the chain's motion for it all the same, the
    // network (or Off's stretch) drawing the picture as before
    if (temporal_fg_inputs()) fg_inputs(cmd, known, in, in_view, out, out_level);
    if (mode == ur::GAME) temporal_note_scene_upscale(known, in, out, out_level);
    if (mode == ur::GAME) return temporal_spatial() && stretch(cmd, key, known, in, in_view, out, out_view, out_level);
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!known) {   // (another network of the upscale's shape: only the scene into the picture, the rest untouched and unsaid)
        const Camera& c = s.cam;
        // (the gameplay networks' own formats: they sample the scene's B10G11R11 colour and write the B10G11R11 picture.
        // Other cooperative-matrix networks of the same shape (one RGBA8 into A2B10G10R10, RGB9E5 into B10G11R11) are not it)
        if (!in || !out || !temporal_colour_pair(in->format, out->format) ||
            (out->width >> out_level) <= in->width)
            return false;
        note_output(out, out_level);
        // (one in the gameplay networks' formats whose input is not this frame's scene: counted for the status line)
        if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height)
            return s.status_passed++, false;
        static std::atomic<uint64_t> told{0};
        if (told.exchange(key) != key) logf("vk: upscaler: network %016llx is the gameplay upscale (%ux%u -> %ux%u)",
                                            (unsigned long long)key, in->width, in->height, out->width >> out_level,
                                            out->height >> out_level);
    }
    // (the game's gameplay upscale, asked for: a 3D scene this frame, whether or not an engine then draws it)
    s.asked_frame.store(texture_frame_no(), std::memory_order_relaxed);
    free_dead(false);
    if (known && in && out && temporal_colour_pair(in->format, out->format)) note_output(out, out_level);
    const Camera cam = s.cam;
    s.cam.valid = false;   // (each frame's own camera)
    struct SkinsDone {     // (the skinned draws, each frame's own too: actor_motion takes them, or they go here)
        State& s;
        ~SkinsDone() { s.skins.clear(); }
    } skins_done{s};
    // (longshot) DLAA before the bloom (temporal_pre_bloom): this frame's passes teach the next where it runs (pre_bloom.h).
    // Where it ran in this frame, the network's input is its picture through the game's bloom, tone map and the passes after
    // them: copied in place of the network (its own anti-aliasing would go over DLAA's), as the Upscaler's Off copies it
    const uint64_t now = texture_frame_no();
    if (s.pre_frame == now && s.pre_scene_frame.load(std::memory_order_relaxed) == now) pre_learn(s);
    if (s.pre_drawn == now) {
        const uint32_t ow = out ? std::max(1u, out->width >> out_level) : 0, oh = out ? std::max(1u, out->height >> out_level) : 0;
        if (!in || !in_view || !out || !out_view || !temporal_colour_pair(in->format, out->format) || ow != in->width ||
            oh != in->height || !stretch_record(cmd, in_view, out, out_view, ow, oh))
            return fail("DLAA ran before the bloom, and the network's input could not be copied");
        static std::atomic<uint64_t> told{0};
        if (told.exchange(key) != key)
            logf("vk: NVIDIA DLAA ran before the bloom: network %016llx left out, its input copied (%ux%u)",
                 (unsigned long long)key, ow, oh);
        return true;
    }
    return draw_engine(cmd, s, mode, cam, key, false, in, in_view, out, out_view, out_level);
}

bool temporal_pre_bloom(VkCommandBuffer cmd, uint64_t key, const std::vector<const Texture*>& sampled, Texture* const* colors,
                        int n) {
    State& s = st();
    const uint64_t now = texture_frame_no();
    const Texture* scene = s.pre_scene.load(std::memory_order_relaxed);
    if (!scene || s.pre_scene_frame.load(std::memory_order_relaxed) != now) return false;
    bool writes = false;
    for (int i = 0; i < n && !writes; i++) writes = colors[i] == scene;
    if (!writes && std::find(sampled.begin(), sampled.end(), scene) == sampled.end()) return false;
    std::lock_guard lk(s.mu);
    if (s.pre_frame != now) s.pre = {}, s.pre_frame = now;
    if (writes) return s.pre.scene_draw(), false;   // (a draw into the scene, reading it too or not: the scene's own)
    if (!s.pre.sampler(key, s.pre_trigger)) return false;
    // (the learned place: DLAA on the scene as it is now, its picture written back before this draw reads it)
    const int mode = temporal_mode();
    const Camera cam = s.cam;
    const auto not_here = [&](const char* why) { return s.pre.ran = false, pre_fail(why); };
    if (!pre_bloom_wanted(mode)) return not_here("DLAA is not the upscaler now");
    if (!cam.valid || cam.frame != now || cam.color != scene) return not_here("not this frame's scene");
    if (!(scene->usage & VK_IMAGE_USAGE_STORAGE_BIT) || !(scene->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        scene->samples != VK_SAMPLE_COUNT_1_BIT)
        return not_here("the scene's colour target cannot be sampled and stored into");
    const VkImageView view = color_view(scene);
    if (!view) return not_here("no view of the scene's colour");
    end_pass(cmd);   // (compute from here: outside the open pass)
    // (from here commands of its own are recorded, whether DLAA then draws or not: true, and the draw binds all of its
    // own again, vk_draw.cpp. Not this frame: the skinned draws stay for the engine at the network)
    if (!draw_engine(cmd, s, mode, cam, key, true, scene, view, scene, view, 0)) return s.pre.ran = false, true;
    s.skins.clear();     // (actor_motion took them: the frame's own)
    full_barrier(cmd);   // (the draw then reads the scene as DLAA wrote it)
    return true;
}

bool temporal_vrs_inputs(uint64_t frame, uint32_t rw, uint32_t rh, TemporalVrsInputs& out) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!s.vrs_frame || s.vrs_frame != frame || s.vrs_rw != rw || s.vrs_rh != rh || !s.vrs_in.color) return false;
    out = s.vrs_in;
    return true;
}

} // namespace mkwvk
