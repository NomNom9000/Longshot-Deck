// The Vulkan back end's shared state (gpu/vk).
#pragma once

#include <cstdint>
#include <array>
#include <atomic>
#include <chrono>
#include <mutex>
#include <string>
#include <vector>

#include "vk_loader.h"
#include "vk_api.h"
#ifndef LONGSHOT_ENV_H   // (env_on: the switches' one rule)
#include "compat/longshot_env.h"
#endif
#include "device_policy.h"
#include "mac_paths.h"
#include "gpu_choice.h"
#include "tex_move.h"   // (RX_VK_TEX_MOVES: memory_move_close)

#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
#include <intrin.h>
#define LONGSHOT_RDTSC() ((uint64_t)__rdtsc())
#define LONGSHOT_PAUSE() _mm_pause()
#elif defined(__x86_64__) || defined(__i386__)
#include <x86intrin.h>
#define LONGSHOT_RDTSC() ((uint64_t)__rdtsc())
#define LONGSHOT_PAUSE() _mm_pause()
#endif

typedef struct VmaAllocation_T* VmaAllocation;   // (vk_mem_alloc.h's handle)

namespace mkwvk {

extern std::vector<std::string> gpu_device_names;
extern std::vector<gpu_choice::Card> gpu_device_cards;   // (the same GPUs' models, for the row's saved card: gpu_choice.h)
extern const MkwVkHost* host;
void logf(const char* fmt, ...);
// (longshot) A line at another level than info, as host/hos.h's hos_log_at: "[trace] " leads its text, after the host's thread tag
enum LogLevel : int { log_error, log_warn, log_info, log_debug, log_trace };
void logf_at(LogLevel level, const char* fmt, ...);
void new_refused();                       // (vk_main.cpp: the renderer's new_handler)
void new_refuse_test(int64_t presents);   // (vk_main.cpp: HOS_TEST_ALLOC_REFUSE's allocation, at the replay's present)
void queue_flush_locked();   // (vk_replay.cpp, batch_submits: held submits out; dev.present_mu held)
void queue_flush();          // (the same, taking dev.present_mu)
bool replay_flush_upload(VkCommandBuffer& cur);   // (vk_replay.cpp: submits the recording's upload command buffer chunk and advances cur)
void replay_upload_begin();                       // (vk_replay.cpp: lazily begins the recording's upload command buffer before its first command)
int part_adaptive_mode();                         // (vk_main.cpp, RX_VK_PART_ADAPTIVE: 0 off, 1 on, 2 check, 5 feedback; HOS_AB-wired)
void part_adaptive_close();                       // (vk_replay.cpp: logs RX_VK_PART_ADAPTIVE=check summary at window close)
// (longshot) held submits out, then the renderer's queues idle with the present queue's lock taken too (dev.present_mu held):
// the whole device, or with the headset session on a queue of its own each of the renderer's queues, the session's left to the
// OpenXR runtime (vk_replay.cpp renderer_queues_wait_idle)
void device_wait_idle_locked();
bool device_idle_for_probe_locked();
// (longshot) why the swapchain is SDR though the Insert menu's HDR is on (Device::hdr_sdr_why): no VK_EXT_swapchain_colorspace;
// HDR off in Windows' display settings; HDR on there but the driver lists no HDR10 surface
// (docs/user/common-issues.md); the display lists none and the system's setting is not known (Linux, or a Windows that doesn't say);
// the Headset row on (vk_headset.h on: its picture is the SDR one).
// hdr_sdr_count: how many, for the log's and the menu's line for each
enum HdrSdrWhy : int { hdr_sdr_none, hdr_sdr_no_extension, hdr_sdr_os_off, hdr_sdr_driver, hdr_sdr_unknown, hdr_sdr_headset, hdr_sdr_count };

/// (longshot) A call that may wait, made with a queue's lock held: an idle wait, a present, an OpenXR runtime's call. Named, so a
/// long hold of dev.present_mu says what it spent its time in (vk_replay.cpp queue_hold_watch), and the headset's calls are
/// timed (vk_headset.cpp held). Two clock reads a call; the longest of the thread's current hold is kept
inline constinit thread_local const char* t_queue_call = nullptr;   // (the longest named call since this thread took dev.present_mu)
inline constinit thread_local int64_t t_queue_call_ns = 0;
struct QueueCall {
    const char* const name;
    const std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
    explicit QueueCall(const char* n) : name(n) {}
    int64_t ns() const { return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count(); }
    ~QueueCall() {
        const int64_t d = ns();
        if (d > t_queue_call_ns) t_queue_call_ns = d, t_queue_call = name;
    }
    QueueCall(const QueueCall&) = delete;
    QueueCall& operator=(const QueueCall&) = delete;
};
/// (longshot) What a queue's lock tells the recorder thread (vk_recorder.h queue_lock_event, installed by vk_replay.cpp; null:
/// nothing, as in the checks): 0 before the lock is taken (lock(), not try_lock()), 3 when it is held by another and the thread
/// blocks for it, 1 once it is taken, 2 before it is let go, 4 once it is let go
inline void (*queue_lock_hook)(int phase, bool settles) = nullptr;
/// (longshot) A queue's lock: a std::mutex that says when it is taken and let go (queue_lock_hook). With RX_VK_RECORDER_PARTS the
/// recorder thread makes a part's submit under dev.present_mu itself: a thread about to take that lock first waits until the parts
/// handed to the recorder are submitted (settles: the queue's order), and a thread holding any queue lock never waits for a
/// recorder that waits for it (docs/dev/reference/threads.md, The hand-off by part)
struct QueueMutex {
    std::mutex m;
    const bool settles = true;
    QueueMutex() = default;
    explicit QueueMutex(bool s) : settles(s) {}
    void lock() {
        if (queue_lock_hook) queue_lock_hook(0, settles);
        if (!m.try_lock()) {
            if (queue_lock_hook) queue_lock_hook(3, settles);
            m.lock();
        }
        if (queue_lock_hook) queue_lock_hook(1, settles);
    }
    /// (no wait for the parts: a try is not to block. Its caller waits for them itself where the queue's order needs it:
    /// vk_dlssg.cpp dlssg_shutdown, before its tries)
    bool try_lock() {
        if (!m.try_lock()) return false;
        if (queue_lock_hook) queue_lock_hook(1, settles);
        return true;
    }
    void unlock() {
        if (queue_lock_hook) queue_lock_hook(2, settles);
        m.unlock();
        if (queue_lock_hook) queue_lock_hook(4, settles);
    }
};

/// (vk_draw.cpp) this thread is running a native mesh draw's compute fallback for the ray tracing scene's capture alone
/// (vk_rt.h scene_mesh_capture_wanted): the program pick takes the fallback variant whatever the run's mode
extern thread_local bool mesh_fallback_forced;
struct Device {
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physical = VK_NULL_HANDLE;
    bool gpu_clock_supported = false;
    VkPhysicalDeviceProperties props{};
    VkPhysicalDeviceMemoryProperties memory{};
    VkPhysicalDeviceFeatures features{};
    VkDevice device = VK_NULL_HANDLE;
    uint32_t queue_family = 0;
    VkQueue queue = VK_NULL_HANDLE;
    // extensions in use
    bool mesh_shader = false, mesh_queries = false, external_memory_host = false, external_memory_fd = false, dma_buf_import = false, pipeline_library = false,
         graphics_pipeline_library = false, custom_border_color = false, dynamic_state3 = false,
         depth_clip_control = false, null_descriptor = false, index_uint8 = false, push_descriptor = false,
         conditional_rendering = false, occlusion_precise = false, host_query_reset = false, provoking_vertex = false, vertex_divisor = false, stencil_export = false, memory_budget = false,
         checkpoints = false,   // (RX_VK_CHECKPOINTS: VK_NV_device_diagnostic_checkpoints)
         buffer_marker = false, // (RX_VK_CHECKPOINTS=1 without the NV extension: VK_AMD_buffer_marker, AMD and Intel)
         device_fault = false,  // (VK_EXT_device_fault: what a lost device faulted on)
         sparse_images = false, // (sparse resident 2D images on the queue: the terrain's huge arrays)
         sparse_buffers = false, // (sparse-bound buffers on the queue: the sparse mirrors)
         view_2d_of_3d = false, // (VK_EXT_image_2d_view_of_3d: a 3D texture a 2D sample instruction reads)
         memory_priority = false, // (VK_EXT_memory_priority with its feature, asked for by RX_VK_MEMORY_PRIORITY: vk_vma.cpp)
         coop_matrix = false,   // (VK_KHR_cooperative_matrix with its feature)
         native_mma = false,    // (HMMA on it: the cooperative matrix test passed, vk_coopmat.cpp)
         // (longshot) VK_VALVE_shader_mixed_float_dot_product with shaderMixedFloatDotProductFloat16AccFloat32: the software
         // multiplies' Dot2 form (mma_software.h; v_dot2_f32_f16 on RADV, RDNA 2 and later)
         mixed_dot_f16 = false,
         index8_size = false,   // (VK_KHR_maintenance5 on for vendor fix index8_size: a direct draw's 8-bit indices bound with their size)
         index8_raw = false,    // (vendor fix index8_raw with push descriptors: restart-off 8-bit draws fetch 0xFF as vertex 255, widen8.h)
         maintenance5 = false;  // (VK_KHR_maintenance5 with A1B5G5R5 sampled and rendered to: NVN's RGB5A1 as is)
    std::atomic<bool> coopmat_ready{false};   // (coopmat_init finished: mma_* and left_out_path are final)
    bool float_atomic_add = false;   // (longshot) VK_EXT_shader_atomic_float's shaderBufferFloat32AtomicAdd: the translator's float adds
    bool eds3_polygon = false, eds3_clamp = false, eds3_blend = false, eds3_a2c = false;
    bool vrs = false;   // (VK_KHR_fragment_shading_rate pipelineFragmentShadingRate, kept out of vk_state.h)
    bool vrs_capable = false;   // (physical device supports attachment VRS + R8_UINT storage, even when off)
    bool vrs_attach = false;   // (attachmentFragmentShadingRate + R8_UINT attachment support)
    bool vrs_attach_storage = false;   // (R8_UINT optimal tiling supports STORAGE_IMAGE + FRAGMENT_SHADING_RATE_ATTACHMENT)
    VkExtent2D vrs_tile{0, 0};   // (minFragmentShadingRateAttachmentTexelSize when vrs_attach is true)
    bool swapchain_colorspace = false;   // (longshot) VK_EXT_swapchain_colorspace: HDR10 surfaces are listed
    bool hdr = false;                    // (longshot) the swapchain is HDR10 (ST 2084, Rec. 2020): framegen_hdr writes it
    // (longshot) why it is SDR with HDR on, for the log and the menu's hint: written by create_swapchain and read by the menu on
    // the presenting thread both (record_overlays), as hdr is
    HdrSdrWhy hdr_sdr_why = hdr_sdr_none;
    bool mesh_fallback = false;   // (longshot) no VK_EXT_mesh_shader: task and mesh programs as compute shaders (vk_shader.cpp)
    bool task_mesh_fallback = false;
    bool mesh_only_fallback = false;   // (the Windows RDNA 2 workaround includes mesh-only programs)
    bool mesh_capable = false;    // (longshot) the card has task and mesh shaders, whatever the Mesh shaders mode this run uses
                                  // (mesh_shader): the Quality preset Auto (this PC)'s tier, vk_main.cpp auto_profile
    bool uses_mesh_fallback(bool has_task) const {
        return mesh_fallback || (task_mesh_fallback && (has_task || mesh_only_fallback)) || mesh_fallback_forced;
    }
    VkPhysicalDeviceVulkan12Features vk12{};
    VkPhysicalDeviceVulkan13Features vk13{};
    VkPhysicalDeviceFloatControlsProperties float_controls{};   // (the float execution modes shaders may declare: make_profile)
    VkShaderStageFlags subgroup_stages = 0;   // (subgroupSupportedStages: the stages subgroup operations may be used in)
    VkSubgroupFeatureFlags subgroup_ops = 0;  // (subgroupSupportedOperations: the classes of them those stages may use)
    VkShaderStageFlags sg32_stages = 0;   // (stages that run at 32 lanes when asked: the size the translated programs assume)
    uint32_t subgroup_min = 0;            // (the fewest lanes a stage can be held to: fallback_lanes.h)
    uint32_t subgroup_size = 32, subgroup_max = 32;   // (the lanes a stage not pinned runs at, and the most it can have)
    uint32_t max_workgroup_subgroups = 0;   // (maxComputeWorkgroupSubgroups: a workgroup held to 32 lanes has at most 32 times this)
    uint32_t max_mesh_groups = UINT32_MAX;   // (the workgroups {x, 1, 1} a native mesh draw may ask for: sim_turf_max_records)
    VkDriverId driver_id{};
    bool radv_gcn = false;   // (longshot) RADV on a GCN 1-4 card (GFX6-8: RX 400/500, R9 2xx/3xx/Fury): fallback_size_policy.h
    // (longshot) what create_device learnt of this PC and the defaults it gets by it (device_policy.h); driver is what facts'
    // driver_info points into. Here and not in vk_state.h, which is part of the translator's stamp
    VkPhysicalDeviceDriverProperties driver{};
    DeviceFacts facts{};
    DevicePolicy policy{};
    uint32_t max_push_descriptors = 0;
    uint32_t max_vertex_divisor = 0;   // (maxVertexAttribDivisor, with dev.vertex_divisor)
    // no window (HOS_HEADLESS): presents go to an image of their own, which RX_VK_SHOTS can write out
    bool offscreen = false;
    // the window
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    uint64_t swapchain_generation = 0;   // (under the presentation lock)
    VkFormat swap_format = VK_FORMAT_UNDEFINED;
    VkExtent2D swap_extent{};
    std::vector<VkImage> swap_images;
    // (longshot) how many of its images may be held acquired at once with no acquire timeout: the count less the surface's
    // minImageCount (the Vulkan spec's limit). vk_framegen.cpp's present ahead holds two
    std::atomic<uint32_t> swap_spare{0};
    // (longshot) present_image's frame slots while frame generation runs, as create_swapchain made the chain for frame
    // generation's sets (present_slots_for: 3, or a slot per frame of two sets where the chain is made for two)
    std::atomic<uint32_t> swap_slots{3};
    std::vector<VkImageView> swap_views;   // (longshot) a view of each, for the painter's overlays (VK_NULL_HANDLE: none)
    VkFormat swap_view_format = VK_FORMAT_UNDEFINED;   // (their format: the UNORM one of an sRGB swapchain when it can be)
    bool swap_mutable = false;   // (VK_KHR_swapchain_mutable_format: an sRGB swapchain's images viewed as UNORM)
    std::vector<VkSemaphore> swap_rendered;   // present waits belong to acquired images, not frame slots
    QueueMutex present_mu;   // (the swapchain: presents and resizes; the replay's queue's submits)
    std::atomic<uint64_t> swap_resize{0};   // (a new window size, width << 32 | height: the next present makes the swapchain)
    // (longshot) the window is closing (mkwvk_close_asked, host/display.c, host/posix/display_sdl.c): the close retires the
    // swapchain itself and drains every presenter, so after that there is nothing to present to and present_image must not
    // make a new chain. Only a close sets this (a window closed by the compositor's own death takes the lost-surface path)
    std::atomic<bool> closing{false};
    // (longshot) a queue of a compute family for vkQueuePresentKHR alone (vk_main.cpp create_device).
    // VK_NULL_HANDLE: presents go on `queue` under present_mu. Its own lock: taken after present_mu, never before it
    VkQueue present_queue = VK_NULL_HANDLE;
    bool present_queue_supported = false;
    QueueMutex present_queue_mu{false};
    uint32_t present_family = 0;   // (present_queue's family, the swapchain's images shared with it)
    // (longshot) binds a guest pool imported as several dma-bufs (dma_buf_queue.h): `queue` where it binds sparse memory, else a
    // queue of another family, which may be present_queue. VK_NULL_HANDLE: no queue does. Used under present_mu, whichever it is
    VkQueue dma_buf_sparse_queue = VK_NULL_HANDLE;
    // (longshot) the presenter thread's use of the swapchain (vk_replay.cpp presenter_loop): held over its present call, which it
    // makes on the presents' own queue under that queue's lock (present_mu or present_queue_mu), so taken after both, never before
    QueueMutex presenter_queue_mu{false};
    // (longshot) the headset session's own queue (vk_headset.cpp): the replay family's next one, made only with the Headset row on
    // and a queue to spare in the family. The OpenXR runtime's calls that may use it, and the headset's copy, are made under its
    // own lock: a runtime that stalls in one holds the headset's screen, never the replay's submits. VK_NULL_HANDLE: the session
    // is on `queue` under present_mu (vk_headset_picture.cpp queue_hold). Its lock is the headset's alone (its thread's, and the
    // start's before that thread is made): no other lock is taken under it, and it is taken under one only there, under the
    // headset's `life` when a close comes before the thread (let_go)
    VkQueue headset_queue = VK_NULL_HANDLE;
    uint32_t headset_queue_index = 0;
    QueueMutex headset_queue_mu{false};
    bool present_wait = false;   // (VK_KHR_present_id + VK_KHR_present_wait enabled: the presenter waits for each present to be shown)
    VkPresentModeKHR swap_mode = VK_PRESENT_MODE_FIFO_KHR;   // (the swapchain's present mode, as made)
};
extern Device dev;
bool vrs_attach_overlay_ready();
int vrs_effective_mode();
int vrs_base_mode();
int vrs_ab_target();
bool vrs_focal_capture_wanted();
const char* vrs_mode_name(int mode);
int vrs_base_preset();
const char* vrs_preset_name(int preset);
void vrs_close();

/// (longshot) Windows Intel's compiler (igvk64, UHD and Arc) faults when two threads hand it shaders at once (four compute
/// pipelines can freeze the PC; on a UHD, a read of address 0x170 inside igvk64 during the first scene's compiles, outside
/// guarded_graphics). One thread enters vkCreateShaderModule and vkCreate*Pipelines.
/// Other vendors, and Intel on other systems, are not held. The Intel shader compiles row's Side by side, its Auto on
/// the Arc B-series (intel_compiles.h: where side by side was measured): side by side.
/// ask: a create that compiles nothing (VK_PIPELINE_CREATE_FAIL_ON_PIPELINE_COMPILE_REQUIRED_BIT), on the replay thread so a
/// draw or dispatch never waits for a compile. It never waits here either: while a worker holds the gate, busy is set and
/// the caller answers VK_PIPELINE_COMPILE_REQUIRED (cold) without asking the driver.
/// (The UHD's 0x170 read was the pipeline cache's data fetched beside builds, #252, which pcache_fetch_lock keeps apart
/// on its own: the preparation's graphics builds pass the gate on Auto from driver 101.9175, IntelPrepareLane below.)
bool intel_compiles_side_by_side();   // (gpu/vk/settings/: the row as this run started with it)
bool intel_quick_compute();   // (gpu/vk/settings/: the Intel quick compute builds row, as it is now: vk_draw.cpp compute_optimize)
inline bool intel_gate_on() {
#ifdef _WIN32
    static const bool on = [] {
        if (dev.props.vendorID == 0x8086 && intel_compiles_side_by_side())   // (said once: which it is shows in every log)
            logf("vk: Intel's compiler is entered side by side (Intel shader compiles row: Side by side, its Auto on the Arc "
                 "B-series)");
        return !intel_compiles_side_by_side() && dev.props.vendorID == 0x8086;
    }();
    return on;
#else
    return false;
#endif
}
/// (longshot) The shader preparation's threads (vk_draw.cpp prepare_run, precompile_warm, precompile_run) while they build:
/// where intel_prepare_open, their graphics pipelines and shader modules pass the gate side by side (intel_compiles.h
/// intel_prepare_side_by_side_chosen: on Auto from driver 101.9175, #1706, #2011). Their compute pipelines still take it
inline thread_local bool intel_prepare_lane_on = false;
struct IntelPrepareLane {
    bool was = intel_prepare_lane_on;
    explicit IntelPrepareLane(bool on = true) { intel_prepare_lane_on = was || on; }   // (on false: as it was)
    ~IntelPrepareLane() { intel_prepare_lane_on = was; }
    IntelPrepareLane(const IntelPrepareLane&) = delete;
    IntelPrepareLane& operator=(const IntelPrepareLane&) = delete;
};
bool intel_prepare_side_by_side();   // (settings/intel.cpp: the row as this run started with it, the GPU and its driver)
/// Whether the preparation's graphics builds pass a gate that is on (said once)
inline bool intel_prepare_open() {
    static const bool open = [] {
        const bool o = intel_gate_on() && intel_prepare_side_by_side();
        if (o)
            logf("vk: Intel's compiler is given the shader preparation's graphics pipelines side by side (Intel shader "
                 "compiles row: Auto, driver 101.9175 or newer); its compute pipelines and play one at a time");
        return o;
    }();
    return open;
}
struct IntelDriverGate {
    std::unique_lock<std::mutex> hold;
    bool busy = false;
    /// prepare_ok: a graphics pipeline or a shader module, which a preparation thread builds side by side where
    /// intel_prepare_open (never a compute pipeline)
    explicit IntelDriverGate(bool ask = false, bool prepare_ok = false) {
        if (!intel_gate_on()) return;
        if (prepare_ok && intel_prepare_lane_on && intel_prepare_open()) return;
        static std::mutex mu;
        static std::once_flag once;
        std::call_once(once, [] {
            logf("vk: Intel's compiler is entered by one thread (the Intel shader compiles row: Side by side)");
        });
        if (ask) {
            hold = std::unique_lock<std::mutex>(mu, std::try_to_lock);
            busy = !hold.owns_lock();
        } else {
            hold = std::unique_lock<std::mutex>(mu);
        }
    }
};

/// (longshot) Whether a stage of this many invocations runs at 32 lanes (pin_subgroup, profile_pinned, profile_graphics): one
/// the GPU pins, and for a stage with a workgroup (compute, task, mesh) 32-lane subgroups that cover it, at most
/// requiredSubgroupSize * maxComputeWorkgroupSubgroups invocations (VUID-VkPipelineShaderStageCreateInfo-pNext-02756), a
/// limit the spec sets no minimum for. The default, 64: a task or mesh workgroup has 63 threads at most (a 6-bit count), and
/// the mesh fallback runs the same workgroups as compute shaders
inline bool pins_32(VkShaderStageFlags stage, uint64_t invocations = 64) {
    if (!(dev.sg32_stages & stage)) return false;
    const VkShaderStageFlags workgroup = VK_SHADER_STAGE_COMPUTE_BIT | VK_SHADER_STAGE_TASK_BIT_EXT | VK_SHADER_STAGE_MESH_BIT_EXT;
    return !(stage & workgroup) || invocations <= 32ull * dev.max_workgroup_subgroups;
}

/// (longshot) Where a storage buffer binding starts: the address rounded down to this, the shaders' offsets counted from there
/// (vk_shader.cpp make_profile / host_info, the translator's ssbo_align_mask; vk_draw.cpp's descriptor writer). At least 16
/// bytes, whatever the device allows: the translator reads 8- and 16-byte accesses through vector views (offset >> 3, >> 4),
/// exact only while a binding starts on a 16-byte boundary. At AMD's 4 bytes an aligned access could start at any word of the
/// binding and the view read the vector before it: the game's light colours shifted (green lighting, cyan sky). Found for Lichii
/// (zortos293/Lichii#295, Fritchii 57ed438cd, from Matt Artist and sharkiix); NVIDIA's own alignment is 16 already
inline uint64_t storage_binding_align() {
    return dev.props.limits.minStorageBufferOffsetAlignment > 16 ? dev.props.limits.minStorageBufferOffsetAlignment : 16;
}

/// A range of guest memory as the GPU sees it: a buffer (an imported pool), the offset in it, and its device address
struct BufferRef {
    VkBuffer buffer = VK_NULL_HANDLE;
    uint64_t offset = 0, size = 0;
    VkDeviceAddress address = 0;
    explicit operator bool() const {
        return buffer != VK_NULL_HANDLE;
    }
};
bool memory_init();                                   // vk_memory.cpp
/// (vk_memory.cpp memory_table_cover, RX_VK_GP_TABLE) a storage buffer's pages in the guest page table: they already gave its memory,
/// were made to, were made to over another binding's this submission, or cannot be: outside the table's windows (or no address),
/// or the binding reads a copy rather than a pool's memory or its mirror's
enum class TableCover : uint8_t { Held, Written, Conflict, Outside, Copy };
TableCover memory_table_cover(uint64_t gpu, uint64_t n, uint64_t address);
void page_table_check_close();   // (vk_draw.cpp: RX_VK_GP_TABLE's last line, the GPU waited for with =2)
void present_probe_close();   // (vk_replay.cpp: RX_VK_PRESENT_PROBE's lines queued written, its file closed; at the window's close)
bool present_probe_has_resources();  // (present_image_mu held, after close)
void present_probe_retire();  // (after probe close, with present_image_mu held and the device successfully idle)
void memory_cpu_owned(uint64_t guest, uint64_t size);   // (longshot: words the replay writes on the CPU, left out of write-backs)
int wb_cpu_words_fast_mode();                            // (vk_main.cpp: RX_VK_WB_CPU_WORDS_FAST, live via host->ab_value)
void cpu_words_fast_close();                             // (vk_memory.cpp: RX_VK_WB_CPU_WORDS_FAST=check close summary)
// (longshot) The replay's own CPU writes of guest memory, by GPU address: every one goes through guest_cpu_write (or, for a
// write made in pieces, host->gpu_write and then guest_cpu_wrote over the whole range), so that the write-back diff's shadows
// hear of it before this submission's write-back (vk_memory.cpp, "the write-back's diff"). gpu/vk/tests/writeback/wb_source.cpp
int guest_cpu_write(uint64_t gpu, const void* src, uint64_t n);
void guest_cpu_wrote(uint64_t gpu, uint64_t n);
/// (vk_memory.cpp) A texture's texels into guest memory the game may be using again: `to` over `was` (n bytes, read from there
/// just before) at GPU address gpu, only where `was` still is. A page the game has written after generation gen keeps the game's
/// bytes: one stamped since, and, of the pages wholly in [marks_lo, marks_hi), one with a write mark or in a capture whose pages
/// have no stamp yet. A page the game is about to read (`read`) is asked for its stores' marks alone, not for one that may be
/// older than the texture's drawing (MkwVkHost.mark_older) and was not found after it. The bytes of the pages kept are added to
/// `kept`, the ranges written to `back`. false: some of it is not mapped
using GuestRanges = std::vector<std::pair<uint64_t, uint64_t>>;   // (GPU addresses, [first, second))
/// What the write-backs of one pass wrote: marked as written (a texture over it uploads) when this goes, after all of them. Not as
/// each one writes: two textures can share a page, and the second would take the first's mark for the game's
struct WrittenBack {
    GuestRanges wrote;
    WrittenBack() = default;
    WrittenBack(const WrittenBack&) = delete;
    WrittenBack& operator=(const WrittenBack&) = delete;
    ~WrittenBack();
};
bool memory_publish(uint64_t gpu, const uint8_t* was, const uint8_t* to, uint64_t n, uint64_t gen, uint64_t marks_lo,
                    uint64_t marks_hi, bool read, uint64_t& kept, WrittenBack& back);
bool memory_marked(uint64_t gpu, uint64_t n);   // (a page wholly in [gpu, gpu + n) has such a mark, or is in such a capture)
void memory_table_begin();                         // (longshot: a recording's page table changes held back for its upload commands)
bool memory_table_flush();
uint64_t memory_guest_pages();                        // (longshot: the device address of guest memory's page table, 0: none)
void page_table_census_log(const char* when);         // (longshot: the guest pools outside the page table's windows, page_table_census.h)
void import_stats_log(const char* when);              // (longshot, #859: guest-memory imports made, refused by the driver, held)
void memory_sync();                                   // (at each submit: pools the game made or let go)
extern std::atomic<int> native_zstd_default;          // (LsRendererStatus.native_zstd: 1 or 2 once the device's policy is made, 0 before)
extern std::atomic<int64_t> memsync_lock_wait_ns;     // (longshot, diagnostics: time memory_sync waited for its two locks; the slow-submit line)
extern std::atomic<int64_t> memsync_part_ns[3];       // (longshot, diagnostics: submit_memory_work's memory_sync, memory_take_capture, memory_collect_written)
BufferRef gpu_buffer(uint64_t gpu, uint64_t size, bool written = false);   // (empty when no pool holds the range)
/// A range as a binding of the replay sees it: the pool's VRAM mirror when it has one (vk_memory.cpp), else the
/// imported pool. written: the GPU may write it (copied back to guest memory at the submission's end). may_copy: it may be
/// served from a copy in the recording's stream (RX_VK_ASYNC_IMPORT): false where the GPU may write it all the same (a bare
/// storage binding) or where its device address is taken (the stream has none): those wait for the import (#3412's F2, F3)
BufferRef gpu_buffer_bind(uint64_t gpu, uint64_t size, bool written, bool may_copy = true);
/// (Widen8: widen8.h) gpu_buffer_bind's read binding of a range an imported pool already holds, bound in place, and nothing else: no
/// import, mirror or sync (widen8_before_draw: an indirect draw's extent to its buffer's end). *to_end: the buffer's bytes from the
/// offset to its end
BufferRef gpu_buffer_bind_imported(uint64_t gpu, uint64_t size, uint64_t* to_end);
// ---- (longshot) Admission: the guest buffers one operation binds, planned before it binds the first ----
// Two host imports of the same bytes read stale data within one submission on MoltenVK (reports/2026-11-13-vk-import-probe.md);
// one memory with several buffer views, and a growth after an explicit device-to-host handoff, read right (AliasDiscriminator).
// Where that holds (memory_admission_on: macOS), no import is replaced while recorded work may still reach it: the replay asks
// memory_admit for each operation's buffers before the operation binds any (vk_replay.cpp replay_admit, under replay_mu, no
// parallel worker), and a growth over an import recorded work may reach ends the recording, hands its writes to the host and
// waits for it first. Elsewhere memory_admission_on() is false: nothing of this runs, and every binding path is as it was.
enum class DemandClass : uint8_t { Gather, Uniform, Texel, Storage };   // (span_segments.h ConsumerClass's order: heaviest cut first)
struct BufferDemand {
    uint64_t gpu = 0, size = 0;   // as the binding path passes them to gpu_buffer_bind / gpu_buffer (a guest address below 1 TB)
    DemandClass cls = DemandClass::Gather;
    bool written = false;
};
using DemandList = std::vector<BufferDemand>;
#if LS_MAC_PATHS
bool memory_admission_on();
#else
constexpr bool memory_admission_on() { return false; }   // (mac_paths.h: alias isolation is Apple's alone, so nothing of this is built)
#endif
enum class Admit : uint8_t {
    Ready,     // every demand is bound from the memories as they are now (planned imports made): bind them
    Handoff,   // a planned import replaces one recorded work may reach: replay_admit hands off, then memory_admit_after_handoff
    Split,     // (vk_replay.cpp replay_handle's own) a parallel replay's batch its dry pass could not know: recorded in order
};
/// (replay_mu held, no parallel worker) The buffers one operation binds (or every operation of a parallel replay's batch), before
/// it binds the first. Plans each range not covered by a live import as pool_lookup would import it, grown over the operation's
/// other ranges; a connected span past the device's import cap (or over a segmented domain) as that domain's segments (SegMem,
/// below); makes the plans at once when no recorded work may reach what they replace
Admit memory_admit(const BufferDemand* d, size_t n);
/// After the handoff (the recording ended with a device-to-host barrier, submitted, and waited for: every earlier submission is
/// done): the planned imports made, what they replace retired (kept until their submissions are done), and the epoch fresh
void memory_admit_after_handoff();
/// (vk_replay.cpp) An operation's buffers admitted on the replay thread before it binds them: cmd, or the command buffer of the
/// recording a handoff began, which the caller records into from then on. Off memory_admission_on, or on a worker: cmd as it is
/// (vk_replay.cpp) After an inner call that may have handed off (a mesh fallback's task batches): the command buffer to go on with
#if LS_MAC_PATHS
VkCommandBuffer replay_admit(VkCommandBuffer cmd, const BufferDemand* d, size_t n);
VkCommandBuffer replay_handoff_cmd(VkCommandBuffer cmd);
#else
// (mac_paths.h: off Apple nothing is admitted, so no handoff: cmd as it is)
inline VkCommandBuffer replay_admit(VkCommandBuffer cmd, const BufferDemand*, size_t) { return cmd; }
inline VkCommandBuffer replay_handoff_cmd(VkCommandBuffer cmd) { return cmd; }
#endif
/// (vk_temporal.cpp) What the temporal upscaler's actor motion binds of guest memory when a dispatch's stand-in runs it now (each
/// skinned draw's bones, origin, vertices and indices, as actor_motion binds them), appended to out; nothing binds. The resolver's
void temporal_actor_demands(DemandList& out);
struct AdmissionStats {
    int64_t ops = 0, planned = 0, handoffs = 0, reused = 0, guarded = 0, debts_settled = 0, wait_ns = 0;
};
void memory_admission_stats(AdmissionStats* out);
// ---- (longshot) SegMem: a guest span past one device allocation, as segments (reports/2026-11-14-full-range-design.md 2.1) ----
// A connected span one operation needs that is larger than max_import_size is imported as disjoint, adjacent segments, each an
// ordinary pool of at most the cap, cut where span_segments.h's planner puts them (memory_admit). A view inside one segment binds
// as any other (gpu_buffer_bind). A view across a cut is never one memory: gpu_buffer_bind returns it empty (logged, counted),
// and the consumer's failure branch binds it piece by piece with gpu_span_bind (gpu_span for a gpu_buffer reader). SegMem keeps no
// arena and records nothing: the pieces are the segments' own buffers; gathering pieces into a renderer buffer (vertex, index,
// indirect, uniform, B2T/T2B: SegArena, below) and piece-array descriptors are the consumers' (SegBind, SegXfer, TexelDesc). Only
// under alias isolation (memory_admission_on: macOS) is a domain ever made: elsewhere gpu_span_any() is false for the whole run and
// every consumer stays on its single path, byte for byte as before (docs/dev/reference/segmented-binding.md). The consumer contract:
//  - test gpu_span_any() first: false means no domain, no cut, nothing of the below to do;
//  - call gpu_span_bind only where gpu_buffer_bind for the same (gpu, size, written) came back empty, gpu_span only where gpu_buffer
//    for the same (gpu, size) did, after the operation's admission (the span is admitted with its operation: its resolver demands
//    the same bytes); tests/test_resolver_coverage.py lists every such call with the demand that admits it;
//  - pieces come in ascending guest order, adjacent, covering [guest, guest + size) exactly, one per segment, each bound as a
//    binding of its segment's pool (gpu_span_bind: mirror sync, write-back, written marks; gpu_span: the import as gpu_buffer gives
//    it, none of those): all of them or none (count 0);
//  - a piece's offset is where its bytes start in the buffer of the pool holding it: after the operation's admission that is its
//    segment's own pool, so piece 0 sits at the view's offset in the first segment and every later piece at offset 0 (a later
//    piece starts at a cut: a multiple of max(minImportedHostPointerAlignment, 16 KiB));
//    a storage piece array rounds piece 0's descriptor offset down to the storage alignment itself, as build_descriptors does;
//  - the layout (gpu_span_layout: the domain and its cuts, cut_gen) is stable within an operation and changes only at an
//    admission; cut_gen changes whenever the cuts do, so a remembered piece count (a SegSig, a descriptor count) is stale then;
//  - the pieces themselves (their buffers, offsets and addresses) can change with the cuts kept: a segment retired and imported
//    again (given back while idle and admitted later, a growth that remakes the last segment), or a mirror made or given back.
//    Each of those bumps pools_gen, which gpu_bind_stamp() folds in with the submission (mirror_epoch). So a remembered piece
//    list, piece view or descriptor set over pieces is stale when cut_gen OR gpu_bind_stamp() differs from the pair it was made
//    with (SpanLayout::cut_gen and SpanLayout::bind_stamp, read together under the lock), as every remembered binding is
//    (vk_memory.cpp bind_memo, vk_draw.cpp's descriptor reuse). cut_gen alone is never a sufficient key for buffers.
struct SpanPiece {
    VkBuffer buffer = VK_NULL_HANDLE;   // the segment's buffer: gpu_span_bind's binding (its mirror when it binds one), gpu_span's import
    uint64_t offset = 0, size = 0;      // the piece's bytes in that buffer
    // that buffer's device address plus offset (every import and mirror is made with SHADER_DEVICE_ADDRESS usage): 0 only where
    // dev.vk12.bufferDeviceAddress is off
    VkDeviceAddress address = 0;
    // the guest address the piece starts at, always translated: a virtual pool's GPU address (1 TB and up) as the host maps it,
    // which is how gpu_buffer_bind / gpu_buffer find the pool; below 1 TB the GPU address is the guest address. Never the
    // caller's untranslated address, in the one-piece path as in the per-segment one
    uint64_t guest = 0;
};
struct SpanRef {
    static constexpr uint32_t kInline = 4;   // (design 2.1: small_vector<SpanPiece, 4>; a storage buffer of at most 4 GiB is 2)
    uint64_t guest = 0, size = 0;            // the range asked for, as asked (a virtual address stays virtual here)
    uint32_t count = 0;                      // 0: nothing bound; 1: the ordinary binding (one memory); more: one per segment
    SpanPiece inline_piece[kInline];
    std::vector<SpanPiece> more;             // (the pieces past the fourth)
    explicit operator bool() const { return count != 0; }
    const SpanPiece& at(uint32_t i) const { return i < kInline ? inline_piece[i] : more[i - kInline]; }
    void push(const SpanPiece& p) {
        if (count < kInline) inline_piece[count] = p;
        else more.push_back(p);
        count++;
    }
    void clear() { count = 0, more.clear(); }
};
/// (C0) Whether any segmented domain is live: a relaxed atomic count of SegMem's domains (vk_memory.cpp seg_domains), stored where
/// the domain set changes (seg_commit: in an admission, on the replay thread, never while a parallel replay's workers run). The
/// common path's only per-operation cost: every consumer tests it before it asks gpu_span_pieces / gpu_span_layout (which take
/// pools_mu) or takes any span path. False: no domain exists, so no range is across a cut; gpu_span_pieces would say 1,
/// gpu_span_layout false, and gpu_span / gpu_span_bind would be the single binding, so the consumer goes on exactly as before
/// SegMem. Always false off alias isolation (memory_admission_on(): Windows, Linux): nothing new runs there. True is conservative:
/// some domain exists, not that this range is in one. Exact for the operation being recorded: the count changes only in an
/// admission, and a consumer reads it after its own operation's admission (on the replay thread in program order; on a parallel
/// worker after its batch's admission, which the worker's start is ordered after). Lifetime: a domain retires only when a later
/// admission's domain takes it in (seg_commit replaces the domains a new one overlaps, so the count can go down); otherwise SegMem
/// keeps a domain, and its cuts, for the rest of the run. Once true it normally stays true, and from then on the consumers'
/// per-draw SegSig building takes the span-layout lock per descriptor (consumer plan R1e; caching it is a measured follow-up).
/// Any thread, no lock. Off Apple (mac_paths.h) a constant false: no domain is ever made there, and the consumers' span paths are
/// left out of the build
#if LS_MAC_PATHS
bool gpu_span_any();
#else
constexpr bool gpu_span_any() { return false; }
#endif
/// A read across a segment's cut that cannot be recorded (no room in the recording's arena): logged at error level and counted
/// (the first 16, then every 1000th); the caller leaves its draw out (vk_draw.cpp)
void seg_xfer_refused(const char* what, uint64_t gpu, uint64_t size, const char* why);
/// [gpu, gpu + size) bound: one piece when one memory holds it (the ordinary binding), else one piece per segment it spans. gpu as
/// gpu_buffer_bind takes it (a virtual pool's address is translated first). Only from a consumer's failure branch (above). Each
/// piece's address is its buffer's (the import's, or the mirror's when the binding is the mirror) plus offset, 0 only where
/// bufferDeviceAddress is off. Empty (count 0): a piece is in no live import (not admitted), and nothing of the view is bound: the
/// consumer reports it as it reports gpu_buffer_bind's empty result. Any recording thread; takes pools_mu itself (per
/// piece, and once more for the addresses), so never under pools_mu
SpanRef gpu_span_bind(uint64_t gpu, uint64_t size, bool written);
/// (C0) gpu_buffer's flavour of gpu_span_bind, for the readers that take guest memory through gpu_buffer, not gpu_buffer_bind
/// (vk_texture.cpp texel_buffer_view, upload_unswizzle_gpu): [gpu, gpu + size) as one piece when one memory holds it (exactly
/// gpu_buffer's result), else one piece per segment it spans, all or none. Per piece, gpu_buffer's semantics and nothing more: the
/// segment's import itself (never its mirror), no mirror sync, no write-back, no written marks (texture_gpu_wrote,
/// note_direct_write), no bind memo; so a per-piece path adds no effect the single path does not have. address: the import's
/// device address plus offset. Otherwise gpu_span_bind's contract: only where gpu_buffer for the same (gpu, size) came back empty,
/// after the operation's admission; ascending, adjacent, exact cover, piece 0 at the view's offset and later ones at 0; empty
/// (count 0) when a piece is in no live import, which the consumer reports loudly. Any recording thread; never under pools_mu
SpanRef gpu_span(uint64_t gpu, uint64_t size);
/// How many pieces gpu_span_bind would give a guest range now, binding nothing: 1 unless it spans a segment's cut (SegSig counts)
uint32_t gpu_span_pieces(uint64_t gpu, uint64_t size);
struct SpanLayout {
    uint64_t lo = 0, hi = 0;      // the segmented domain holding the range
    uint64_t cut_gen = 0;         // (changes whenever the cuts do: a remembered piece count is stale)
    uint64_t bind_stamp = 0;      // (gpu_bind_stamp() as the layout was read: a remembered piece buffer is stale once it differs)
    std::vector<uint64_t> cuts;   // its interior cuts, ascending: span_segments::pieces / texel_pieces take (lo, hi, cuts)
};
/// The segmented domain holding a guest range whole, binding nothing; false: none holds it (one memory, or not imported)
bool gpu_span_layout(uint64_t gpu, uint64_t size, SpanLayout* out);
/// (NullDesc hook; reports/2026-11-14-null-descriptors-design.md 3.2-3.3) The descriptor an unused piece slot of a segmented storage
/// array takes: in a table, entry k's slots j >= m when it needs m < P pieces (entry k's piece j is element k*P + j, P the most
/// pieces any entry needs); every slot of an unbound entry; and every slot after the first piece whose bind failed (the prefix
/// rule: bind the longest run of real pieces from piece 0, since a real piece after a hole would shift every later one). It returns
/// {null_storage, 0, 1}: a real, STORAGE-only buffer of zeros bound with a 1-byte range (any 1-3 bytes would do), so OpArrayLength
/// is 0 in each of the U32, F32, U32x2 and U32x4 views the emitter measures (strides 4, 8 and 16). The shader's global-memory
/// search and table search then add nothing for that slot and go on to the page table, exactly as with a null descriptor, and no
/// shader writes it (direct accesses are dropped by NullShader's storage guard). address and guest are 0. It is neither a null
/// buffer nor a zero range, because MoltenVK 1.4.2 has no nullDescriptor. piece_align: the storage offset alignment the array's
/// descriptors use (offset 0 meets any). SegBind (L1) makes null_storage and sets this pointer once, in draw_begin_recording, before
/// any recording reads it (read without a lock). Until then it is null, and SegBind refuses such an array loudly (a log line, a
/// counter, a report to Main): never a null or invented descriptor. Segmented arrays exist only where domains do (macOS). Whether
/// 1-3 bytes really read as length 0 on MoltenVK is SegBindProbe's arm SB0; if not, NullShader adds storage present bits (plan R4b)
using SpanUnusedPieceFn = SpanPiece (*)(uint64_t piece_align);
extern SpanUnusedPieceFn span_unused_piece;
// ---- (longshot) SegArena: the current recording's gather buffer (C0 contract; SegBind, L1, owns the bodies in vk_draw.cpp) ----
// A consumer whose reader needs a span's bytes in one buffer copies the span's pieces into the arena (seg_gather) and binds or
// addresses them there. That covers a vertex, index or indirect stream, a uniform range, a B2T source, a T2B destination, the
// temporal actor's vertex/index addresses, the GPU unswizzle's source, the mesh fallback's indirect input, and both texel kinds.
// A GPU write into the arena goes back to the pieces with seg_scatter. The arena is per recording slot (RecordingRes, vk_draw.cpp
// cur), device-local, grown on demand, and reset when the slot is reused (draw_begin_recording; its last submission is already
// fenced: vk_replay.cpp recording_wait). Its usage: storage, uniform, vertex, index, indirect, uniform and storage texel, transfer
// source and destination, and shader device address when dev.vk12.bufferDeviceAddress. The recording stream's kStreamUse stays as
// it is. Each recording thread's own (the replay thread's, or a parallel worker's), with no lock: a ref is used only in the
// recording that took it (its command buffer, or that thread's upload_cmd(), submitted with it and ahead of it). It is never kept
// past that recording, and never in a cache that outlives it (kept_vb, vertex_set, last_ib, a reused descriptor set).
struct SegArenaRef {
    VkBuffer buffer = VK_NULL_HANDLE;   // the arena buffer the bytes are in
    uint64_t offset = 0, size = 0;      // the bytes taken: [offset, offset + size) of buffer
    VkDeviceAddress address = 0;        // buffer's device address plus offset (0 where bufferDeviceAddress is off)
    explicit operator bool() const { return buffer != VK_NULL_HANDLE; }
};
/// n bytes at align (a power of two: the reader's minUniformBufferOffsetAlignment, minStorageBufferOffsetAlignment or
/// minTexelBufferOffsetAlignment, the index size, 4 for indirect arguments) in the current recording's arena. Empty: no room (no
/// recording on this thread, n of 0, or the arena could not grow). The caller then reports it loudly (a log line and a counter;
/// the draw, dispatch or copy is skipped and counted), never binds anything else in its place, and never retries with less
SegArenaRef seg_arena_take(uint64_t n, uint64_t align);
/// Records into cmd the copies of src's pieces into dst: piece i lands at dst.offset + at + the sizes of pieces 0..i-1, one
/// vkCmdCopyBuffer per piece. src: a span bound for reading (gpu_span_bind with written false, or gpu_span); at + src.size <= dst.size.
/// The caller guarantees that no render pass is open on cmd, and records the barriers: before, the source bytes' earlier writes
/// and the destination's earlier reads against the transfer; after, the transfer write against the reader. A call it cannot record
/// (src or dst empty, a range past dst, no recording) records nothing and is logged and counted, never a partial copy
void seg_gather(VkCommandBuffer cmd, const SpanRef& src, const SegArenaRef& dst, uint64_t at);
/// The reverse: records the copies of src's bytes [src.offset + at, src.offset + at + dst.size) back into dst's pieces, in the same
/// order. dst must be bound for writing (gpu_span_bind with written true: its write-back and written marks are what make the
/// scattered bytes reach guest memory), and the caller stamps what it wrote (memory_stamp_gpu, texture_gpu_wrote) as for a single
/// buffer. Barriers, render pass and failures as seg_gather
void seg_scatter(VkCommandBuffer cmd, const SegArenaRef& src, uint64_t at, const SpanRef& dst);
BufferRef stream_copy(const void* src, uint64_t n);   // vk_draw.cpp: bytes in the recording's stream, as a binding
uint64_t recording_number();   // vk_draw.cpp: the recording's own number, never reused (0: none)
/// Authored constants in the recording's stream: never recycled until its recording completes.
/// Fill mapped, then flush memory through binding.offset + binding.size before GPU use.
struct UniformUpload {
    BufferRef binding;
    uint8_t* mapped = nullptr;
    VmaAllocation memory = nullptr;
};
UniformUpload uniform_upload(uint64_t size);   // empty: no recording or no room; no history consumed
/// vkCmdUpdateBuffer as the renderer records it (vk_draw.cpp): on MoltenVK a copy of the bytes from the recording's stream (MoltenVK's
/// own staging of an update can lose its first word to a direct draw encoded after it: reports/2026-11-14-copy-race.md); elsewhere
/// vkCmdUpdateBuffer
void cmd_update_buffer(VkCommandBuffer cmd, VkBuffer dst, uint64_t offset, uint64_t n, const void* data);
/// Changes when a read binding remembered earlier must be looked up again (a pool left, a mirror was made, a new submission)
uint64_t gpu_bind_stamp();
/// RX_VK_DESC_SPAN_FAST: per-recording toggle for 8-entry pool-span cache, non-wiping tex_desc_memo, and unchanged-UBO skip.
bool desc_span_fast_on();
/// Around each submission's recording: mirrors wanted since the last one are made (begin), what the GPU wrote into
/// mirrors goes back to guest memory (end, outside any pass, before the closing barrier)
void memory_begin_submission();
/// (#1879) The driver refused a submit for want of memory (vk_replay.cpp submit_give_back and submit_or_retry, the
/// queue's lock held): for a while the import valves count the system heap as past its watermark (retired_give_back.h
/// kRefusedHoldMs)
void memory_submit_refused();
/// (#1879) At the next present after such a refusal (texture_frame's thread): the capture spares down to 32 MB, wherever
/// they are (a card with a system heap keeps them there, where the imports are), once a run of refusals. Returns the
/// bytes let go
uint64_t memory_refused_spares();
/// (issue 3851) The game's own pause (the pause menu, game over) is up or gone: the host's HOS_OPT_GAME_PAUSED notice.
/// Its submissions are not counted toward an unbound mirror's long idle (vk_memory.cpp mirror_epoch_advance)
void memory_game_paused(bool paused);
bool probe_on();                                // (longshot: vk_draw.cpp, RX_VK_PROBE)
void probe_dump_all(const char* why);
void probe_log(uint64_t frame);
void memory_end_submission(VkCommandBuffer cmd, uint64_t part = 0);   // (part: the recording cmd is, for the pages it writes back)
/// The game made a memory pool (gpu address, bytes): imported in the background, before it is used
/// RX_VK_CHECKPOINTS: the draws the GPU reached, logged once the device is lost (vk_draw.cpp)
void checkpoints_report();
/// The device is lost: that report once, then the process ends (vk_replay.cpp). why: the FATAL line, when it is not that the
/// driver returned VK_ERROR_DEVICE_LOST (a hang it never reported: gpu_hang_watch_start)
[[noreturn]] void device_lost(const char* why = nullptr);
/// The renderer cannot go on for a reason that is not the device's (vk_main.cpp: a C++ exception out of it): the FATAL
/// line why, the log written out and the process ended with exit code 3, as vk_replay.cpp's replay_fatal, which this is
[[noreturn]] void fatal_end(const char* why);
/// VK_AMD_buffer_marker's buffer, for RX_VK_CHECKPOINTS on a device without the NV checkpoints (vk_draw.cpp)
void buffer_markers_init();
void coopmat_init();   // vk_coopmat.cpp (once the device is made)
/// Whether create_device asks for VK_VALVE_shader_mixed_float_dot_product: where the software multiplies' Dot2 form can be tried,
/// by the same rules choose_software_form uses (vk_coopmat.cpp software_unroll_wanted, software_dot2_wanted: RX_VK_MMA_UNROLL,
/// RX_VK_MMA_DOT2), as whether they run in software is known only once the device is made
bool software_dot2_extension_wanted(VkDriverId driver, const VkPhysicalDeviceProperties& props);
/// A marker of another kind of GPU work (m: mirror sync, b: write-back, u: texture upload, g: GPU unswizzle; key: its
/// pool or texture; p, e, n, o: a temporal upscaler's input passes, evaluate, neural rendering and output pass, key the
/// network's program),
/// RX_VK_CHECKPOINTS
void checkpoint_mark(VkCommandBuffer cmd, uint64_t key, char kind);
/// A marker of a ray tracing pass, by its name (kind R: the report prints the name), RX_VK_CHECKPOINTS. `name` is a
/// string literal (rt_mark, vk_rt.h): it is kept, and printed after the frame that set it
void checkpoint_name_mark(VkCommandBuffer cmd, const char* name);

void memory_pool_created(uint64_t gpu, uint64_t size);
/// Whether guest memory in [lo, hi) is in an imported pool, live or retired (the GPU may read or write it)
int memory_guest_imported(uint64_t lo, uint64_t hi);
void memory_stats(int64_t* mirrors, uint64_t* mirror_mb, int64_t* sync_bytes, int64_t* sync_copies, int64_t* wb_bytes);
void memory_import_refusal_report(double frames);   // (macOS: refused imports, with the frame statistics; nothing elsewhere)
// Page write generations (vk_memory.cpp, after totk-pc-recomp's vk_memory.c): at each submit the guest pages the CPU
// wrote since the last one (the soft write watch) are stamped with a new generation; a texture uploaded at
// generation g is stale when a page of its storage carries a newer one. GPU writes into guest memory that textures
// may be read from (storage buffers, buffer copies) are stamped the same way.
void memory_collect_written();
/// RX_VK_CAPTURE (on with the mirrors; =0 off): at a submit, on the submitting thread, the pages the CPU wrote since the
/// last one, and a copy of them as they are then; the replay stamps them and fills the mirrors from that copy
void memory_capture_submit();
void memory_capture_moves();   // (RX_VK_TEX_MOVES: the same for the pages of the textures the game moved alone)
/// (longshot, RX_VK_TEX_MOVES: tex_move.h) A texture the game moves: before its copy, as it gets its new address, at the replay's turn
void memory_move_copying(uint64_t from, uint64_t to, uint64_t size);
void memory_moves_take();
void memory_moves_stamp();
uint64_t memory_move_open(uint64_t from, uint64_t to, uint64_t size);
tex_move::Watches::Written memory_move_close(uint64_t watch);
void memory_capture_buffers_log();   // (longshot, RX_VK_CAP_READY: every 600 presents, the render thread)
/// The replay of the next submit: its capture (false: none, the pages are collected now as before)
bool memory_take_capture(uint64_t value, uint64_t completed);
int64_t memory_late_wait_ns();   // (longshot: RX_VK_FRAME_TRACE's late_wait_ms)
void take_shown_samples(double& sum_ms, int64_t& count);   // (present-to-shown confirmations since the last summary)
bool memory_capture_now(uint64_t value, uint64_t completed);   // (longshot: made and taken at once)
uint64_t memory_captures_begun();   // (longshot: how many captures have been begun so far; any thread)
// (RX_VK_MEM_CHECK=1, mem_check.h: off, each returns at once) the number of the capture this thread's last
// memory_capture_submit queued; the replay, before a take: the capture the submission's own submit made; a submission's
// memory work done
uint64_t memory_check_capture_seq();
void memory_check_expect_capture(uint64_t seq);
void memory_check_submit(uint64_t value);
void memory_check_writer(int kind, uint64_t key);   // (before a memory_stamp_gpu: what writes, mem_check::Writer, and a program's key)
/// The submission the replay records next (bindings note it: a pool's mirror is in use until it is done)
void memory_recording_value(uint64_t value, uint64_t completed);
/// (longshot) Every submission up to `value` is replayed whole: none older is stopped at a wait (vk_replay.cpp's signaled; the
/// imports no game pool covers wait for it, import_dead.h)
void memory_replayed_through(uint64_t value);
// (longshot) The recording being made, as vk_replay.cpp numbers them (Recording::part), and the newest of them in which
// the GPU reads guest memory in place (a pool bound with no mirror, a mirror's dirty pages copied from guest memory, a
// mirror made): a CPU read of GPU results that returned before such a part let the game write what that part still reads
void memory_recording_part(uint64_t part);
uint64_t memory_in_place_part();
/// (longshot) The buffer pools have VRAM mirrors (vk_memory.cpp mirror_on): the GPU reads the copies the replay makes of guest
/// memory, not guest memory itself (but for a pool bound in place: memory_in_place_part)
bool memory_mirrors_on();
/// (longshot, async DLSS) What the GPU would read of guest memory itself in a frame's tail (after the gameplay upscale) is copied into
/// the recording's stream as the submission had it: the next frame's work goes before it. memory_tail_copies: whether it is on.
/// memory_tail_begin / _end: around the tail, on the recording thread; _end true where every read of it was copied.
/// memory_tail_in_place: a read that was not (why: TailMiss)
enum TailMiss { TAIL_BIG, TAIL_GPU_WRITTEN, TAIL_NO_ROOM, TAIL_POOL, TAIL_POINTERS, TAIL_MISS_COUNT };
bool memory_tail_copies();
void memory_tail_begin();
bool memory_tail_end();
bool memory_tail_open();
void memory_tail_in_place(TailMiss why, uint64_t at, uint64_t size);
/// RX_VK_TEX_CAPTURE (on with the capture; =0 off): the storage of a texture uploaded from guest memory joins the
/// capture (its pool up to 256 MB, else its 2 MB regions), and what the capture took of it is kept for the uploads
void memory_note_texture_upload(uint64_t guest, uint64_t size);
/// Whether [guest, guest + n) has pages kept as a capture took them
bool memory_has_shadow(uint64_t guest, uint64_t n);
/// A read of guest memory by the replay as the submission being recorded had it: the pages a kept capture holds from
/// there (the game writes several submits ahead of the replay), the rest from guest memory. False when unreadable
bool memory_read_as_submitted(uint64_t gpu, void* dst, uint64_t n);
struct SubmittedRead { uint64_t gpu; void* dst; uint64_t n; };
void memory_read_as_submitted_many(const SubmittedRead* reads, size_t count);   // (pools_mu once for all of them)
bool pools_mirrored();   // (vk_memory.cpp mirror_on: the buffer pools have VRAM mirrors)
bool deck_render_thread_ok();   // (vk_memory.cpp: Steam Deck APU on Linux, measured safe and fast with Auto render thread)
bool memory_sparse_wait(VkSemaphoreSubmitInfo* w);   // (vk_memory.cpp, RX_VK_MIRROR_SPARSE: a submission's wait for the sparse binds; dev.present_mu held)
VkResult memory_sparse_bind(const VkBindSparseInfo& si, bool idle, uint64_t* signaled);   // (vk_memory.cpp: a sparse texture's binds on that timeline; takes dev.present_mu)
void memory_sparse_done(uint64_t value);   // (vk_memory.cpp: the CPU waits until the binds' timeline reaches it)
uint64_t memory_capture_view();          // (bumped when a capture is published or any page is stamped)
uint64_t memory_page_stamp(uint64_t gpu); // (that address's page only)
bool memory_part_copies(uint64_t gpu, uint64_t size, uint64_t* mirror);   // (what a part's start copies over a mirror's bytes: vk_memory.cpp)
uint64_t gpu_pool_end(uint64_t gpu);   // (longshot) where the memory pool holding that address ends, 0: in none (vk_memory.cpp)
uint64_t gpu_pool_start(uint64_t gpu); // (EvilOOT) and where it begins
uint64_t gpu_pool_piece(uint64_t gpu, uint64_t n, bool& in_pool);   // (longshot) how much of a range from gpu one import can hold (vk_memory.cpp)
bool create_buffer_cached(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VmaAllocation& allocation,
                          void** mapped, bool dedicated = false, bool require_coherent_cached = false);
void flush_mapped(VmaAllocation allocation, uint64_t size);
bool host_cached(VmaAllocation allocation);   // (its memory type has VK_MEMORY_PROPERTY_HOST_CACHED_BIT)
bool host_coherent(VmaAllocation allocation);   // (its memory type has VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)
void flush_mapped_range(VmaAllocation allocation, uint64_t offset, uint64_t size);
void invalidate_mapped(VmaAllocation allocation, uint64_t size);   // (the CPU is to read what the GPU wrote: a no-op in coherent memory)
bool flush_mapped_checked(VmaAllocation allocation, uint64_t size);
bool invalidate_mapped_checked(VmaAllocation allocation, uint64_t size);
void memory_stamp_gpu(uint64_t guest, uint64_t size);   // (a GPU write: memory_stamp, and the pages noted)
void memory_protect_gpu(uint64_t guest, uint64_t size);  // (RX_VK_PROTECT_BARE=1: pages a shader writes through a table pointer)
/// (vk_replay.cpp) guest memory as the stream's place sees it: as submitted, the stream's uniform updates before it over it
bool ub_read(uint64_t addr, void* dst, uint64_t n);
/// [guest, guest + n) as of the submit being replayed: live itself, or scratch holding it with the kept pages over it
const uint8_t* memory_as_submitted(uint64_t guest, const uint8_t* live, uint64_t n, std::vector<uint8_t>& scratch);
void memory_drop_shadow(uint64_t guest, uint64_t size);   // (a write the capture did not take: the copies go)
/// (EvilBoyce) the newest submission value whose write-back reaches into [guest, guest + size) (0: none ever); *ever set
/// when any write-back ever did
uint64_t memory_writeback_value(uint64_t guest, uint64_t size, bool* ever, uint64_t* part = nullptr, uint64_t* whole = nullptr);
bool memory_writeback_ever(uint64_t guest, uint64_t size);   // (longshot) its *ever without a lock: invalidate_quick
void memory_note_readback(uint64_t guest, uint64_t size);   // a CPU read of GPU results: see memory_rb_refresh
bool texture_storage_any(uint64_t gpu, uint64_t size);   // (vk_replay.cpp) a texture the game made has its storage there
bool replay_render_thread_on();   // (vk_replay.cpp) the replay runs on the render thread (RX_VK_ASYNC, Threaded rendering)
// (longshot, diagnostics) RX_VK_LOG_RB_WRITERS=1: what wrote the pages a readback waits for. The replay says what it is recording
// (memory_writer_note: the op, kRbWriterUb for the uniform updates written at a recording's end, a program's key for a storage
// buffer it writes) and counts its draws and dispatches (memory_count_work); every page a write-back is noted for keeps the
// first and the last such writer of its newest submission. memory_rb_writers: those of a range (false: none known)
constexpr uint32_t kRbWriterUb = 0x10000, kRbWriterWb = 0x10001;
struct RbWriter {
    uint64_t value = 0, part = 0, work = 0, key = 0;
    uint32_t what = 0;
};
bool rb_writers_on();
void memory_writer_note(uint32_t what, uint64_t key);
void memory_writer_key(uint64_t key);   // (the program of the draw or dispatch noted: its key)
void memory_count_work();
uint64_t memory_work_count();
bool memory_rb_writers(uint64_t guest, uint64_t size, RbWriter& first, RbWriter& last, int* pages);
// (longshot) RX_VK_READBACK_EARLY=1 (opt-in): a CPU read of pages the GPU wrote in place (no mirror: the Steam Deck) waits for the
// part their last writer was recorded in, not for the whole submission. The ranges whose reads waited are noted
// (memory_rb_waited); a GPU write in place to them keeps its part (early_in_place_write, note_direct_write's) and asks for that
// part to end right after it (memory_split_wanted; memory_rb_waited_range for a uniform update the stream makes).
// memory_in_place_writer_part: that part, when the newest write in place it knows is the range's newest (whole), else 0
bool readback_early_on();
/// (RX_VK_LOG_EARLY_CHECK, vk_replay.cpp: log only) a GPU write in place the replay records now (kind 0 a binding, a copy or clear;
/// 1 over 1 MiB; 2 a bare or wide storage range); the pages the soft write watch reported (full: memory_collect_written's, begun as
/// collection gen, from early_check_collect_begin: 0 when the check is off)
void early_check_gpu_write(uint64_t lo, uint64_t hi, uint64_t value, uint64_t part, int kind);
/// (longshot, vk_replay.cpp: frame overlap) a draw or a dispatch is recorded now (vk_draw.cpp push_constants); follows: a
/// dispatch, or a draw whose program follows pointers into the game's memory: its recording reads it at the GPU's time
void frame_overlap_op(bool follows);
/// (longshot, vk_memory.cpp, for vk_replay.cpp's frame ahead counters) the mirror syncs' dirty pages so far from the capture
/// taken last and from guest memory as it was at the replay; and the next capture to be taken, looked at: its pages and pools
void memory_sync_sources(int64_t* capture, int64_t* live);
void memory_capture_peek(int64_t* pages, int64_t* pools);
void early_check_cpu_pages(const uint32_t* pages, int64_t n, bool full, uint32_t gen);
uint32_t early_check_collect_begin();
void early_in_place_write(uint64_t lo, uint64_t hi, uint64_t value);
uint64_t memory_in_place_writer_part(uint64_t guest, uint64_t size, uint64_t whole);
void memory_rb_waited(uint64_t guest, uint64_t size);
bool memory_rb_waited_range(uint64_t guest, uint64_t size);
bool memory_split_wanted();
bool memory_readback_early_active();   // (a read of pages written in place has waited: the tracking is in use)
void memory_note_cpu_read(uint64_t guest, uint64_t size);   // (invalidate) a CPU read: a large binding over it keeps its write-back
void memory_note_cpu_access(uint64_t guest, uint64_t size, bool write);   // (and a CPU write a mirror sync copies: wb_learn.h)
bool memory_wb_followed(uint64_t lo, uint64_t hi);   // (whether a large binding wb_learn.h follows overlaps [lo, hi))
bool memory_rb_refresh(VkCommandBuffer up);
void memory_rb_recording_begun();   // (longshot) at a recording's start, on its thread: the submission it joins (memory_rb_refresh)
/// (longshot) a range a program may write in the mirror that is not bound as written (not copied back): memory_rb_refresh
void memory_note_gpu_write(uint64_t gpu, uint64_t size);
/// (longshot, ub_snapshot's guard, vk_memory.cpp) the GPU writes this thread's recordings have noted that guest memory
/// may not have yet: the submission being recorded's, in all its parts, and earlier submissions' until the GPU has done them.
/// Begun at a submission's start (not at a part's); asked by uniform_range for a uniform range (0 none, 1 in the submission
/// being recorded, 2 in an earlier one the GPU has not done)
void memory_gpu_writes_begin();
int memory_gpu_written(uint64_t guest, uint64_t size);
bool memory_gpu_writes_any();
/// (longshot, vk_memory.cpp) the GPU writes guest memory may not have yet, on a card without 8-bit index buffers, for every
/// recording thread at once: noted with ub_snapshot's guard's and at gpu_write, each until the GPU has done its recording;
/// asked by vk_draw.cpp's u8_gpu_written before 8-bit indices or indirect records are widened from guest memory
void memory_u8_patch(uint64_t gpu, const void* src, uint64_t n);
bool memory_u8_available(uint64_t gpu, uint64_t n);
bool memory_u8_read(uint64_t gpu, void* dst, uint64_t n);
void memory_u8_writes_note(uint64_t guest, uint64_t size);
bool memory_u8_written(uint64_t guest, uint64_t size);
/// (vk_draw.cpp) whether uniform buffers are copied into the stream as submitted (ub_snapshot; every Intel GPU)
bool uniform_snapshot_on();
/// (vk_replay.cpp) The GPU's progress on the recordings' timeline, and a wait for it to reach v
uint64_t vk_timeline_completed();
/// The recordings' timeline itself: a submit on another queue that reads what a recording made waits on it (vk_headset.cpp)
VkSemaphore vk_timeline();
/// The highest timeline value a submission already sent signals (what the GPU is, at most, to finish)
uint64_t vk_timeline_sent();
/// A future submission completion covering images retired during replay; zero: no safe value.
uint64_t vk_retirement_value();
void vk_timeline_wait(uint64_t v);
/// (longshot) The newest value the game has been handed on that timeline: what the replay records once it reaches every
/// submission and present queued so far (any thread; an atomic load)
uint64_t vk_values_handed();
/// (vk_replay.cpp) Waits (at most timeout_ns) for one part of a submission recorded so far (Recording::part, as memory_recording_part
/// gives it) to be done on the GPU: 1 when it is, 0 when the wait ran out, -1 when that part cannot be waited for (the recordings
/// have no timeline of their own, RX_VK_PER_QUEUE_FENCES=0, no part number, or the part is not known)
int vk_part_wait(uint64_t part, uint64_t timeout_ns);
/// (longshot) As vk_part_wait, but a part with no entry of its own (it wrote nothing back at its end) is waited for through the
/// first part submitted after it: the recordings run in order on the GPU, so that one's end is past it
int vk_part_or_next_wait(uint64_t part, uint64_t timeout_ns);
/// (longshot, RX_VK_LATE_BY_PART) The recordings' timeline's counter now, and a part's place on it (part_rec): the part is done
/// on the GPU once the counter is at or past its place. 0 from either: not known (no timeline of their own,
/// RX_VK_PER_QUEUE_FENCES=0, no part number, a part not submitted yet or older than the map keeps). vk_part_seq takes
/// rec_map_mu, which nothing that holds it waits on another lock but skip_tail_mu: it may be called with wb_pages_mu held
uint64_t vk_parts_reached();
uint64_t vk_part_seq(uint64_t part);
/// (longshot) HOS_FRAME_SKIP_TAIL=1 on a card with VRAM mirrors: the game's frame limiter waits for the frame before only up to its
/// gameplay upscale (vk_replay.cpp skip_tail_wait), and a capture's late pages for their writer's part (vk_memory.cpp)
bool skip_tail_on();
/// (vk_replay.cpp) the Skip Upscaler Wait row as the menu last applied it (settings/upscaler.cpp), for the threads that wait and
/// record: opts is the menu's own
extern std::atomic<int> skip_tail_want;
/// (vk_draw.cpp, a gameplay upscale's dispatch) Its program, as the game binds it: the replay ends a part right before the next
/// dispatch of it (vk_replay.cpp)
void skip_tail_note_upscale(uint64_t serial, uint64_t code);
/// (vk_replay.cpp, MkwVkRenderer::nvn_skip_tail_wait) the game's frame limiter's wait for the frame of fence f up to its upscale: 1
/// done, 0 not yet or out of time, -1 not for this frame (the old wait)
int skip_tail_wait(uint64_t f, uint64_t timeout_ns);
uint64_t memory_generation();
/// 1: a page of [guest, guest + size) was written after generation gen; 0: none was
bool memory_written_since(uint64_t guest, uint64_t size, uint64_t gen);
void memory_stamp(uint64_t guest, uint64_t size);   // a write the watch does not see (GPU writes, host writes)
/// The page runs of [guest, guest + size) written after gen, as byte ranges from guest (appended to out)
void memory_written_runs(uint64_t guest, uint64_t size, uint64_t gen, std::vector<std::pair<uint64_t, uint64_t>>& out);
uint64_t memory_pages_collected();                  // (statistics)

/// An NVN format as Vulkan stores it (vk_formats.cpp): ASTC is decoded to RGBA8, block_w x block_h
/// Bytes per block and block size of an NVN format (ASTC blocks are 16 bytes)
int nvn_block_size(int format, int* bw, int* bh);

struct VkFormatInfo {
    VkFormat format;
    bool astc;
    int block_w, block_h;
};
VkFormatInfo vk_format(int nvn_format);
bool is_depth_format(VkFormat f);
bool has_stencil(VkFormat f);

// device memory (vk_vma.cpp, Vulkan Memory Allocator)
bool vma_init(PFN_vkGetInstanceProcAddr gipa);
void vma_startup_rollback();   // Only after failed replay_start, before images or buffers have been allocated.
/// What an image of this create info needs (size, alignment, memory types), without making one; false where the driver
/// cannot say (vkGetDeviceImageMemoryRequirements, Vulkan 1.3) or the image must have memory of its own
bool image_requirements(const VkImageCreateInfo& ci, VkMemoryRequirements* mr);
/// An image's requirements, asked of the driver once however often they are read (create: the take by size, the size class and
/// create_image's check of the targets' pool's memory type)
struct ImageNeed {
    const VkImageCreateInfo* ci;
    VkMemoryRequirements mr{};
    int8_t asked = -1;
    const VkMemoryRequirements* get() {
        if (asked < 0) asked = image_requirements(*ci, &mr) ? 1 : 0;
        return asked > 0 ? &mr : nullptr;
    }
};
/// (textures: from the textures' own pool, the one image_compact_* moves allocations in: vk_texture.cpp's compaction; need: the
/// image's requirements where the caller asked already, read for the targets' pool's memory type)
bool create_image(const VkImageCreateInfo& ci, VkImage& image, VmaAllocation& allocation, bool dedicated = false, bool target = false,
                  bool textures = false, ImageNeed* need = nullptr);
// (longshot) the textures' pool compacted: VMA's defragmentation, a pass at a time (vk_texture.cpp's compact_step)
struct ImageMove {
    VmaAllocation src;   // (the allocation to move: it stays the texture's, and points at the new place once the pass ends)
};
/// The free space inside the textures' pool's blocks, what the blocks hold in all, and the size of those made at the start
/// (kept whatever is in them; reserved: those blocks alone, the small pool's textures not counted, for
/// vram_compact::kept_only); false without the pool
bool textures_pool_usage(uint64_t* block_bytes, uint64_t* free_bytes, uint64_t* kept_bytes = nullptr,
                         uint64_t* reserved_bytes = nullptr);
bool image_compact_begin(uint64_t max_bytes_a_pass, uint32_t max_moves_a_pass);
bool image_compact_active();
/// A pass begun: the moves VMA asks for. False: nothing left to move, the compaction is over (then *freed_bytes and
/// *freed_blocks say what went back to the driver in all)
bool image_compact_pass(std::vector<ImageMove>& moves, uint64_t* freed_bytes, uint32_t* freed_blocks);
/// The new image of move i bound at its new place; false: not bound (the caller destroys the image and ignores the move)
bool image_compact_bind(size_t i, VkImage image);
void image_compact_ignore(size_t i);
/// The pass ended (its old images destroyed by the caller, nothing of the pool freed since it began). False: that was
/// the last one; then *freed_bytes and *freed_blocks say what went back to the driver in all
bool image_compact_pass_end(uint64_t* freed_bytes, uint32_t* freed_blocks);
void destroy_image(VkImage image, VmaAllocation allocation);
/// (longshot) An image nothing can use again destroyed on the reaper's thread (vk_vma.cpp), with its views, a buffer and memory
/// objects that go with it: a vmaDestroyImage is a kernel call of a millisecond and more on NVIDIA's Windows driver. Never while
/// the textures' compaction has a pass open. RX_VK_REAPER=0: at once, here
void destroy_image_later(VkImage image, VmaAllocation allocation, std::vector<VkImageView> views = {}, VkBuffer buffer = VK_NULL_HANDLE,
                         VmaAllocation buffer_alloc = nullptr, std::vector<VkDeviceMemory> memory = {}, uint64_t ring = UINT64_MAX);
size_t images_to_reap();    // (how many it has yet to: queued, and the frees in flight; 0 with RX_VK_REAPER=0)
/// (mem_account.h) What the reaper's queue and its frees in flight hold, by ledger ([0] VRAM, [1] system memory): the images'
/// allocations, and the buffers that go with them
void reaper_bytes(uint64_t images[2], uint64_t buffers[2]);
/// (the arbiter, near the VRAM allowance) Queued entries with something in that ledger destroyed now, on this thread, until what
/// they give back to the driver (their dedicated allocations) covers `want`; none while a compaction pass is open. Returns that:
/// a share of a block freed gives the driver nothing back, so the arbiter goes on asking the other pools
uint64_t reap_now(uint64_t want, bool vram);
/// What an allocation really takes (VkMemoryRequirements.size: padding, alignment, the driver's metadata), 0 for none
uint64_t allocation_size(VmaAllocation allocation);
/// A memory object of its own (VMA's dedicated memory), which its free gives back to the driver whole; false for a share of a
/// block, whose free leaves the block with VMA, and for none
bool allocation_dedicated(VmaAllocation allocation);
/// (mem_account.h) What the images create_image made and destroy_image has not destroyed take, by allocation_size: those in a
/// device-local heap, or those in system memory; whether an allocation's memory is in a device-local heap (false for none);
/// and whether the device has a heap that is not device-local (an integrated GPU with one heap has none: the driver counts all
/// the renderer holds as the device's)
uint64_t images_made_bytes(bool in_vram);
/// (and the same of every buffer made by create_buffer, create_buffer_cached and create_device_buffer, and of the sparse
/// mirrors' blocks. vk_memory.cpp: what its pools hold of those is added to known, by ledger ([0] VRAM, [1] system memory),
/// and the capture spares are looked at for it)
uint64_t buffers_made_bytes(bool in_vram);
void memory_account_sample(uint64_t known[2]);
void memory_capture_arena_pressure();
bool allocation_in_vram(VmaAllocation allocation);
bool system_heap_exists();
// (longshot, RX_VK_TARGET_REUSE_MEMORY) a render target's image on the memory of a pooled one: vk_texture.cpp's pool_take_memory
/// What target_pool::fits reads of an allocation: its size, its offset in its memory object, its memory type, and whether it
/// is to be taken as memory of its own (anything but a share of the render targets' blocks, which create_image tags); false for none
bool allocation_fit_info(VmaAllocation allocation, uint64_t* bytes, uint64_t* offset, uint32_t* memory_type, bool* dedicated);
/// The size of the render targets' pool's blocks: an image larger has memory of its own (target_images_pool)
uint64_t target_block_bytes();
/// The memory types in VRAM (DEVICE_LOCAL), as a mask
uint32_t device_local_types();
/// A render target's image of the pooled kind on an allocation of its size class (target_pool::class_bytes) in the targets'
/// blocks, so a later image of the class fits it; false where it cannot be (no pool, over a block, refused: create_image then)
bool create_image_in_class(ImageNeed& need, VkImage& image, VmaAllocation& allocation);
/// A new image bound at the start of an allocation another image held (vmaCreateAliasingImage); that one must be past its last
/// use. The allocation stays the caller's: destroy_image frees it with the new image
bool create_aliasing_image(const VkImageCreateInfo& ci, VmaAllocation allocation, VkImage& image);
/// (dedicated: its own memory object, not a share of a 64 MB block: for the 16 to 32 MB ones that fit two to a block and leave
/// the rest of it free) (min_align: demand this minimum alignment from the allocator, 0 = VMA's choice; the fallback records
/// demand 16 because the packed4 layout's vector accesses promise Aligned 16 to SPIR-V, #1477 CS-1)
bool create_buffer(uint64_t size, VkBufferUsageFlags usage, bool host_visible, VkBuffer& buffer,
                   VmaAllocation& allocation, void** mapped, bool dedicated = false, uint64_t min_align = 0);
void destroy_buffer(VkBuffer buffer, VmaAllocation allocation);
// (longshot, RX_VK_CAP_ARENA_MB) the capture arena: `blocks` blocks of `block` bytes made, kept mapped and touched (stop: the exit);
// a capture buffer made inside it (false: not ready, or no room); whether an allocation is one of its; its size and what is used
bool cap_arena_make(uint64_t block, int blocks, VkBufferUsageFlags usage, const std::atomic<bool>* stop, double* touch_ms);
bool cap_arena_buffer(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VmaAllocation& allocation, void** mapped);
bool cap_arena_owns(VmaAllocation allocation);
void cap_arena_usage(uint64_t* bytes, uint64_t* used, int* blocks);
uint64_t cap_arena_give_back();   // (longshot: under memory pressure, the arena's blocks that hold no capture's buffer)
/// A buffer in VRAM only (within the driver's budget), or false
bool create_device_buffer(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VmaAllocation& allocation, bool dedicated = false);
// (vk_vma.cpp, RX_VK_MIRROR_SPARSE: a sparse-resident buffer, and its blocks' memory one at a time)
bool create_sparse_buffer(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VkMemoryRequirements& req);
enum class SparseBlock { mirror, shadow };   // (a sparse mirror's page, in their pool; a write-back shadow's, in VMA's blocks)
bool alloc_sparse_block(const VkMemoryRequirements& req, VmaAllocation& allocation, VkDeviceMemory& memory, uint64_t& offset,
                        SparseBlock use);
void free_sparse_block(VmaAllocation allocation);
void destroy_sparse_buffer(VkBuffer buffer);
/// Device-local memory this process uses and what the driver allows it now (VK_EXT_memory_budget), summed over the
/// device-local heaps; false when unknown
bool vram_usage(uint64_t* used, uint64_t* budget, uint64_t* block_free = nullptr);
/// (vk_vma.cpp) vram_usage's block_free less the sparse mirrors' pool's free space, which only their pages take
uint64_t reusable_block_free(uint64_t block_free);
/// (vk_memory.cpp) the largest device-local heap's size: the card's video memory (0: none)
uint64_t device_vram_bytes();
/// (a test: RX_VK_TEST_VRAM_MB=<n> takes the card's VRAM as at most n MB wherever the renderer sizes something by it: the
/// texture pool's blocks at the start, the mirrors' budget, the texture budget's rule, the auto settings, and the driver's
/// allowance, at the start (the policy's small_vram_textures and the rest) and in play (vram_usage), which is never more than
/// the card has. So a large card plays a small one's whole policy; RX_VK_TEST_ALLOWED_MB lowers the allowance alone. Unset:
/// the card's own)
uint64_t test_vram_bytes(uint64_t heap);
/// (vk_programs.cpp) The PC's RAM in MB as the renderer's RAM rules take it (ram_budget.h, auto_settings.h, device_policy.h), 0
/// when it is not known: Windows' physical memory, Linux's, or a hard memory limit on the process or an ancestor cgroup where
/// that is lower; a test's RX_VK_TEST_RAM_MB=<n> takes it as at most n MB, to play a smaller PC's choices (not its memory)
uint32_t ram_total_mb();
/// vram_usage asked of the driver now (VMA asks again for a new frame index), for the status line; false when the driver
/// gives no budget (VK_EXT_memory_budget): used is then the game's own allocations
bool vram_usage_now(uint64_t* used, uint64_t* budget);
#if defined(__APPLE__)
/// (longshot, macOS: unified_budget.h, vk_vma.cpp) On unified memory, vram_usage's allowance is what the GPU may hold of the Mac's
/// RAM. Short: the GPU's memory past 90% of it, when what can be made again (spare capture buffers, idle staging) is not kept;
/// false elsewhere and with RX_VK_UNIFIED_BUDGET=0
bool unified_memory_short();
/// (every present: the allowance asked again at most every 250 ms, and its "vk: unified memory" line when the memory moved)
void unified_memory_watch();
#endif
void vma_log_heaps();
void vma_log_image_blocks();   // (the image pools' blocks: what they hold, and their free ranges)
PFN_vkGetInstanceProcAddr instance_proc();   // vk_main.cpp
/// (longshot, the Insert menu's Bug report) The device the game runs on and its driver, as the issue form asks them: "NVIDIA
/// GeForce RTX 4090, NVIDIA 580.95.05" (vk_main.cpp; the log has only the driver's packed number)
std::string device_report_text();
/// (longshot, the Insert menu's Bug report: its picture) A PNG of the next present, as the control bridge's shots are taken
/// (vk_replay.cpp shot_ask: an image and a buffer of their own, copied from the game's frame, read back once the GPU is past it)
int shot_ask_next(const char* path, void (*done)(void* ctx, int64_t present, int ok), void* ctx);

bool create_swapchain(uint32_t width, uint32_t height);
bool present_thread_drain();   // (vk_replay.cpp: the presenter thread's present made, RX_VK_PRESENT_THREAD. true: the presenter is idle, nothing mid-flight; false: gave up after 5 s — the close must not destroy under a present still running)
bool swapchain_made_ready();   // (vk_replay.cpp: the same rule, factored: drain, and say whether the chain may be let go and made again now. The resize, out-of-date and startup-retry paths retire through create_swapchain, and retire clears the very vector the presenter thread reads — a present in the making keeps its chain)
extern std::mutex present_image_mu;   // (vk_replay.cpp: one present at a time, direct or made; held over acquire and present)
int swapchain_framegen();   // (vk_main.cpp: frame generation's fixed multiplier as the swapchain is made for it, 0 none)
/// (longshot) present_image's frame slots (vk_replay.cpp frames[]), at most; the painter keeps one more vertex buffer, and the
/// overlays keep what they let go one more present (vk_paint.cpp kRing, kFramesLater)
constexpr int kPresentSlotsMax = 8;
int present_slots_for(int framegen, bool two_sets);   // (vk_replay.cpp: the slots present_image uses; create_swapchain's)
bool swapchain_dlssg();     // (vk_main.cpp: and DLSS-G makes its sets: V-Sync Auto's FIFO)
void retire_swapchain();   // (dev.present_mu held)
bool invalidate_lost_surface(VkResult result);   // (dev.present_mu held)
bool replay_start();                          // vk_replay.cpp
bool sim_turf_pools_on();                      // vk_shader.cpp
bool precompile_wanted();                     // vk_draw.cpp
uint64_t probe_load_ram_mb();                 // (vk_draw.cpp: load marker's RAM estimate in MB; UINT64_MAX: unknown)
void precompile_run(void (*progress)(size_t done, size_t total));
void texture_pipelines_warm();                 // (vk_texture.cpp: the ASTC decoder, BC encoders and GPU unswizzle made before the game)
bool prepare_run(void (*progress)(size_t done, size_t total), bool background, bool refresh_states = false);
bool prepare_is_update();
void prepare_background();
void state_list_run();                        // (an update: the state list's pipelines noted before precompile_run)
/// (longshot) A prediction a start began and did not finish (closed, or ended in it): the next start runs it again
bool predict_pending();   // vk_draw.cpp
void predict_run(void (*progress)(size_t done, size_t total));   // (after a prepare_run that prepared: the notes' predictions)
/// (longshot) Compile shaders: whether a preparation builds the predicted pipelines too (All), or leaves them out (Most, the
/// default). RX_VK_COMPILE_SHADERS=all or most (the game's --compile-shaders), else compile_shaders= in longshot_options.ini
/// (1 All, 0 Most)
bool compile_all();   // vk_draw.cpp
/// (longshot) The CPUs this process may run on: its affinity mask (sched_getaffinity on Linux, through host/posix), not every CPU
/// the PC has. The prepare's pools are sized from it: a process limited to 12 of 24 CPUs ran 24 threads on them
unsigned usable_cpus();   // vk_progcache.cpp
/// (longshot) The physical cores among those CPUs, a core's SMT siblings counted once (usable_cpus where they cannot be read):
/// Threaded rendering's Auto counts by it (threaded_rendering.h)
unsigned usable_cores();   // vk_progcache.cpp
/// (longshot) Half the PC's CPUs (one a core where a core runs two threads: the translation's and the stage libraries' workers, at
/// below normal priority), and never more than usable_cpus: on 12 of 24 CPUs, 6 workers made the translation 40% slower than 12
unsigned half_cpus();   // vk_progcache.cpp
/// (longshot) The workers of the preparation's first part (prepare_run): half_cpus, or with the segment heap every usable CPU as far
/// as the free memory allows, and beside the builder's compile its room (gpu/vk/prepare_workers.h, where the measurements are)
unsigned prepare_cpus();   // vk_progcache.cpp
/// (longshot) The room the builder's memory gate holds for a --prepare-shaders run beside its compile, in MB (LONGSHOT_PREPARE_MB,
/// build-driver shaders.rs prepare_need_mb); 0: none (after the build, a run of its own, or a start that goes on to play)
uint64_t prepare_reserved_mb();   // vk_progcache.cpp
bool segment_heap();       // vk_progcache.cpp (the process heap is the segment heap: builder/crates/build-compile/src/generated/res.rs)
/// (longshot) The driver's shader cache folders' size, logged with when: at the start, after the prediction
void driver_cache_log(const char* when);   // vk_draw.cpp
void driver_env_note();   // vk_draw.cpp: (Linux) the environment the pipelines were built in, for later starts
/// (longshot) At the start after a preparation, behind the game: a sample of its predicted pipelines asked of the driver without
/// compiling, "the driver's shader cache kept N of M" (none: this driver keeps nothing the prediction builds)
void predicted_check();   // vk_draw.cpp
void prepare_guess(size_t out[3]);   // (the three parts' counts from the files, before they run: PrepareBar)
/// (longshot) The window was closed while the shaders were prepared: prepare_run and precompile_run take nothing more and return,
/// what is done kept (the program cache, the driver's) and not counted as a start that ended inside them
void prepare_stop();
bool prepare_stopped();
void prepare_compiled();   // (longshot, vk_main.cpp) a driver compile ended: the preparation's watchdog sees the driver answer
bool prepare_compiling();   // (longshot, vk_draw.cpp) a driver compile is under way: a slow one gets longer before a stop
/// (longshot, vk_main.cpp) The preparation's watchdog saw the process keep half a CPU or more busy: a compile under way is at
/// work, not stuck on a lock. False in a game start, which has no watchdog
bool prepare_compiler_busy();
/// (longshot, vk_draw.cpp) The driver's compiler takes minutes over one large program while it works (Mesa's Intel driver:
/// a 32-lane variant was not done after 15 minutes on an Iris Xe): the watchdog waits an hour for a compile at work, not 900 s
bool prepare_long_compiles();
/// (longshot, vk_draw.cpp) The pipeline cache is being written out before the game (precompile_warm, a GB and more): every
/// pipeline is counted by then, and the start-up screen says what it waits on
bool prepare_saving();
int driver_faults();   // (longshot, vk_draw.cpp) the driver faults the pipeline compiles caught so far (guarded_graphics, guarded_compute)
/// (longshot, vk_draw.cpp) the pipelines the driver refused for want of memory so far (VK_ERROR_OUT_OF_DEVICE_MEMORY or
/// _HOST_MEMORY): texture_frame gives textures up when it grows
extern std::atomic<int64_t> st_driver_out_of_memory;
/// (longshot, vk_draw.cpp) The --prepare-shaders run's journal (prepare_journal.h): an entry has been inside the driver for
/// longer than one gets, and its line is written: the run ends with prepare_journal::kExitEntryLimit (vk_main.cpp)
bool prepare_journal_overdue();
/// (longshot, vk_draw.cpp) A run the supervisor started again (--prepare-from): the run before is taken off the crash markers
void prepare_restart_forgive();
void prepare_left_workers_note();   // (longshot, vk_draw.cpp) predict_run or precompile_run left workers inside the driver
bool prepare_left_workers();
void fill_replay_table(MkwVkRenderer& t);     // vk_replay.cpp
struct NvnState;
/// Per-stage uniform-buffer binding generation sidecar for NvnState (vk_replay.cpp), kept out of vk_state.h so NvnState layout stays unchanged.
const uint64_t* state_ubo_gen(const NvnState& s);
/// Runtime A/B switch RX_VK_CMD_FAST (read at draw_begin_recording): descriptor update templates, push-constant dedup, pass target serials, and vertex state slice.
bool cmd_fast_on();

} // namespace mkwvk

// ---- a scoped timer per phase of the replay (logged per frame with the frame statistics) ----
namespace mkwvk {
enum ProfPhase { PROF_SUBMIT, PROF_PRESENT, PROF_DRAW, PROF_DESC, PROF_TEXGET, PROF_UPLOAD, PROF_PIPE, PROF_PROGRAM,
                 PROF_CMDS, PROF_DISPATCH, PROF_MEMSYNC, PROF_QSUBMIT, PROF_SLOTWAIT, PROF_COUNT };
extern int64_t prof_ns[PROF_COUNT];
/// Nanoseconds from a performance-counter reading. An integer number of nanoseconds per tick is a multiply, so a
/// reading past 2^53 does not lose its low bits the way the double divide does.
inline int64_t perf_ticks_to_ns(int64_t ticks, int64_t freq) {
    if (freq > 0 && 1000000000LL % freq == 0)
        return ticks * (1000000000LL / freq);
    if (freq <= 0) return 0;
    return (int64_t)((double)ticks * 1e9 / (double)freq);
}
// A cheap nanosecond clock for the per-phase replay timers. Ten QueryPerformanceCounter reads a draw were ~4% of
// the GPU thread (gpu/render/rx_internal.h). The hot path reads the invariant TSC; the counter calibrates the scale once.
inline int64_t prof_now() {
#if defined(LONGSHOT_RDTSC)
    struct Scale { double ns_per; bool ok; };
    static const Scale scale = [] {
        LARGE_INTEGER f, a, b;
        QueryPerformanceFrequency(&f);
        const uint64_t c0 = LONGSHOT_RDTSC();
        QueryPerformanceCounter(&a);
        volatile int sink = 0;
        for (int i = 0; i < 400000; i++) { LONGSHOT_PAUSE(); sink += 1; }
        const uint64_t c1 = LONGSHOT_RDTSC();
        QueryPerformanceCounter(&b);
        const int64_t dns = perf_ticks_to_ns(b.QuadPart - a.QuadPart, f.QuadPart);
        Scale s;
        s.ok = c1 > c0 && dns > 0 && sink > 0;
        s.ns_per = s.ok ? (double)dns / (double)(c1 - c0) : 0.0;
        return s;
    }();
    if (scale.ok) return (int64_t)((double)LONGSHOT_RDTSC() * scale.ns_per);
#endif
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    static const int64_t freq = [] { LARGE_INTEGER f; QueryPerformanceFrequency(&f); return f.QuadPart; }();
    return perf_ticks_to_ns(t.QuadPart, freq);
}
// (longshot) The per-draw phases (PROF_HOT) run a few thousand times a frame, and each timer is two counter reads: ~25k
// reads a frame were ~2% of the replay thread. One draw in eight is timed, picked at random per thread, and counted eight
// times: the outermost PROF_HOT on the thread picks, and those nested in it follow, so a phase never reads more than the
// one around it. What is slow and rare inside (a program or pipeline made, a texture created or uploaded, a wait) is timed
// by PROF / PROF_EXACT and counted once as it is, sampled draw or not: the PROF_HOT scopes around it weigh only the rest.
// Every scope timed (prof_full): RX_VK_PROF_ALL=1, RX_VK_SLOW_LOG, and while RX_VK_BENCH replays its frame.
inline std::atomic<int> prof_full{env_on("RX_VK_PROF_ALL") || getenv("RX_VK_SLOW_LOG") ? 1 : 0};
struct ProfThread {
    uint32_t rng;    // (xorshift32, seeded at the thread's first pick)
    int open, k;     // (the PROF_HOT scopes open, and the outermost one's weight: 0 not timed)
    int64_t exact;   // (the nanoseconds PROF / PROF_EXACT timed on this thread so far)
};
inline constinit thread_local ProfThread prof_t{};
struct ProfScope {
    int phase;   // (-1: PROF_EXACT, no phase of its own)
    int64_t t0, x0;
    explicit ProfScope(int p) : phase(p), t0(prof_now()), x0(prof_t.exact) {}
    ~ProfScope() {
        const int64_t dt = prof_now() - t0;
        if (phase >= 0) prof_ns[phase] += dt;
        prof_t.exact = x0 + dt;   // (what was exact inside is part of dt: not counted twice)
    }
};
/// A thread's first state: splitmix64 of a counter, so the threads' sequences are unrelated; never 0, xorshift's fixed point
inline uint32_t prof_seed() {
    static std::atomic<uint64_t> threads{0};
    uint64_t z = (threads.fetch_add(1, std::memory_order_relaxed) + 1) * 0x9E3779B97F4A7C15ull;
    z = (z ^ z >> 30) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ z >> 27) * 0x94D049BB133111EBull;
    return (uint32_t)((z ^ z >> 31) >> 32) | 1u;
}
inline int prof_pick(ProfThread& t) {   // (the weight: 8 one time in eight, else 0; 1 when every scope is timed)
    if (prof_full.load(std::memory_order_relaxed)) return 1;
    if (!t.rng) t.rng = prof_seed();
    t.rng ^= t.rng << 13, t.rng ^= t.rng >> 17, t.rng ^= t.rng << 5;
    return t.rng >> 29 ? 0 : 8;   // (the top bits: xorshift's low ones are its weakest)
}
struct ProfScopeHot {
    int phase, k;
    int64_t t0, x0;
    explicit ProfScopeHot(int p) : phase(p) {
        ProfThread& t = prof_t;
        if (!t.open++) t.k = prof_pick(t);
        k = t.k, x0 = t.exact, t0 = k ? prof_now() : 0;
    }
    ~ProfScopeHot() {
        ProfThread& t = prof_t;
        const int64_t x = t.exact - x0;   // (timed exactly inside: once, as it is)
        if (k) prof_ns[phase] += (prof_now() - t0 - x) * k + x;
        else if (x) prof_ns[phase] += x;
        t.open--;
    }
};
} // namespace mkwvk
#define PROF(phase) ::mkwvk::ProfScope prof_scope_##phase(::mkwvk::phase)
#define PROF_HOT(phase) ::mkwvk::ProfScopeHot prof_scope_##phase(::mkwvk::phase)   // (the per-draw phases: sampled, above)
#define PROF_EXACT() ::mkwvk::ProfScope prof_scope_exact(-1)   // (a slow, rare path inside them: timed exactly, above)
