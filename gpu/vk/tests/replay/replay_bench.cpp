// A game-free bench of the renderer's replay (scripts/replay_bench.py builds and drives it; docs/dev/developing.md,
// "Benchmark the replay without the game").
//
// It loads the built longshot_vk.dll (longshot_vk.so) as the game does, with a host of its own: a guest memory window
// holding its memory pools, and synthetic NVN work in them: a render target, textures, uniform, storage, index and vertex
// buffers, and programs of a few hand-encoded Ampere instructions that read them (no game code or data). The renderer starts windowless
// (start(NULL), its offscreen present) on the real Vulkan device, and each frame's command buffer, written here as the
// op stream of gpu/render/rx_nvn.h, goes through the real replay: rx_nvn_submit_q's path to draw() and dispatch().
//
// What it reports, one JSON object on stdout:
//   - the replay's time of a scene frame and of an empty frame, alternated (with RX_VK_ASYNC=0, the default here, the
//     replay runs inside nvn_submit_q on this thread, so the call's time is the replay's; with RX_VK_ASYNC=1, from the
//     submit until nvn_replayed says it was replayed), and per draw or dispatch: (scene - empty) / count, of the
//     medians (us_each) and of the fastest frames (us_each_min);
//   - with --census: every vkCmd* (and vkUpdateDescriptorSets) the renderer called in the measured frames, counted and
//     hashed by kind, the handles in them numbered in the order first seen, so two runs that record the same commands
//     give the same census; and hashes of the render target read back after the last frame (a scene frame) and of the
//     storage buffers the dispatches wrote. Two paths' equivalence.
//
// Usage: replay_bench --dll <longshot_vk.dll> [--scene draws|dispatches|mixed] [--draws N] [--dispatches N]
//        [--programs N] [--textures N] [--ubos N] [--change-every N] [--arrays] [--geom-mb N] [--frames N] [--warmup N]
//        [--census]
//        replay_bench --selftest      (no GPU, no DLL: the streams and packages it writes, the census' hashing)
// The renderer's switches come from the environment as in the game (RX_VK_*). This program sets RX_VK_ASYNC=0,
// RX_VK_RECORDER=0, RX_VK_PRECOMPILE=0 and RX_VK_FRAMEGEN=0 when they are not set. Run it from an empty folder: the
// renderer takes the executable's folder as the game's (no shader seed there, no caches but the ones the run makes).
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <set>
#include <mutex>
#include <string>
#include <thread>
#include <type_traits>
#include <unordered_map>
#include <vector>
#include <array>
#include <type_traits>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <shellapi.h>   // (CommandLineToArgvW: the renderer's path as given)
#else
#include <dlfcn.h>
#include <sys/mman.h>
#endif

#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>

#include "vk_api.h"   // (gpu/vk: the host table, the renderer's table, rx_nvn.h's op stream)

// The renderer's device-level Vulkan functions, cut from gpu/vk/vk_loader.h by the driver (its VKX_DEVICE* lists)
#include "cut/vkx_lists.inc"

extern "C" {   // (host/nvn_layout.c, compiled beside: the texture layouts the renderer asks the host for)
void nvn_tex_layout(const nvn_texdesc* d, nvn_texlayout* o);
uint64_t nvn_tex_level_offset(const nvn_texdesc* d, unsigned level);
int nvn_fmt_bpb(int format, int* bw, int* bh);
void nvn_tex_level_tiles(const nvn_texdesc* d, unsigned level, unsigned* tileH, unsigned* tileD);
uint32_t nvn_tex_linear_stride(const nvn_texdesc* d);
}

namespace {

[[noreturn]] void die(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    std::fprintf(stderr, "replay_bench: ");
    std::vfprintf(stderr, fmt, ap);
    std::fprintf(stderr, "\n");
    va_end(ap);
    std::exit(2);
}

// ---- the guest memory: pools of 64 MB from kPoolGuest, 128 MB apart (inside the renderer's guest page table windows,
// page_table_census.h), in a window reserved from guest address 0. Pool 0 holds the world; pools 1 and up the draws'
// index and vertex data (--geom-mb), each imported and mirrored on its own, as a game's ----
constexpr uint64_t kPoolGuest = 0x1000000000ull;
constexpr uint64_t kPoolSize = 64ull << 20, kPoolStep = 128ull << 20;
constexpr int kMaxPools = 33;   // (the world's and 2 GB of geometry)
uint8_t* g_base = nullptr;   // (guest address 0)
uint64_t g_used = 0;         // (pool 0's bump allocator)
int g_pools = 1;             // (the pools committed, reported to the renderer)
uint64_t pool_at(int i) { return kPoolGuest + kPoolStep * static_cast<uint64_t>(i); }

void* os_reserve(uint64_t n) {
#ifdef _WIN32
    return VirtualAlloc(nullptr, n, MEM_RESERVE, PAGE_NOACCESS);
#else
    void* p = mmap(nullptr, n, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    return p == MAP_FAILED ? nullptr : p;
#endif
}
bool os_commit(void* p, uint64_t n) {
#ifdef _WIN32
    return VirtualAlloc(p, n, MEM_COMMIT, PAGE_READWRITE) != nullptr;
#else
    return mprotect(p, n, PROT_READ | PROT_WRITE) == 0;
#endif
}
void guest_init() {
    g_base = static_cast<uint8_t*>(os_reserve(pool_at(kMaxPools)));
    if (!g_base || !os_commit(g_base + kPoolGuest, kPoolSize)) die("could not reserve the guest window");
}
void add_pools(int n) {   // (up to n pools; before the renderer starts, which reads them once)
    for (; g_pools < n; g_pools++)
        if (!os_commit(g_base + pool_at(g_pools), kPoolSize)) die("could not commit geometry pool %d", g_pools);
}
// the guest (= GPU) address of n new bytes in pool 0, zeroed
uint64_t galloc(uint64_t n, uint64_t align = 256) {
    g_used = (g_used + align - 1) / align * align;
    if (g_used + n > kPoolSize) die("the pool is full (%llu bytes)", (unsigned long long)kPoolSize);
    const uint64_t a = kPoolGuest + g_used;
    g_used += n;
    return a;
}
template <typename T> T* gp(uint64_t a) { return reinterpret_cast<T*>(g_base + a); }
// the end of the pool a is in (0: in none)
uint64_t pool_end(uint64_t a) {
    if (a < kPoolGuest || (a - kPoolGuest) / kPoolStep >= static_cast<uint64_t>(g_pools)) return 0;
    const uint64_t end = pool_at(static_cast<int>((a - kPoolGuest) / kPoolStep)) + kPoolSize;
    return a < end ? end : 0;
}
bool in_pool(uint64_t a, uint64_t n) {
    const uint64_t end = pool_end(a);
    return end && n <= end - a;
}

// ---- the host table ----
FILE* g_log = nullptr;
std::atomic<int> g_errors{0};
std::vector<std::string> g_fine;   // ("vk: a frame (fine):" lines, RX_VK_PROF_FINE)
std::atomic<bool> g_keep_fine{false};
const auto g_t0 = std::chrono::steady_clock::now();

std::mutex g_log_mu;   // (the renderer logs from its threads: a late line waits for main's last read and close)
void h_log(const char* line) {
    const std::lock_guard<std::mutex> lock(g_log_mu);
    if (g_log) std::fprintf(g_log, "%s\n", line), std::fflush(g_log);
    if (std::strstr(line, "alidation") && std::strstr(line, "rror")) g_errors++;
    if (g_keep_fine && std::strstr(line, "(fine)")) g_fine.push_back(line);
}
uint8_t* h_guest_base() { return g_base; }
uint64_t h_guest_size() { return pool_at(g_pools - 1) + kPoolSize; }
uint8_t* h_gpu_ptr(uint64_t gpu, uint64_t* avail) {
    const uint64_t end = pool_end(gpu);
    if (!end) return nullptr;
    if (avail) *avail = end - gpu;
    return g_base + gpu;
}
uint64_t h_gpu_guest(uint64_t gpu) { return in_pool(gpu, 1) ? gpu : 0; }
int h_gpu_read(uint64_t gpu, void* dst, uint64_t n) {
    if (!in_pool(gpu, n)) return 0;
    std::memcpy(dst, g_base + gpu, n);
    return 1;
}
int h_gpu_write(uint64_t gpu, const void* src, uint64_t n) {
    if (!in_pool(gpu, n)) return 0;
    std::memcpy(g_base + gpu, src, n);
    return 1;
}
// (the soft write watch: the pages the setup wrote, reported once as a game's CPU writes are (4 KB pages, guest address
// >> 12); textures take what is in them from the submit-time capture of written pages. Nothing is written after the setup)
std::vector<uint32_t> g_written;
std::mutex g_written_mu;
int64_t take_written(const uint64_t (*ranges)[2], int n, uint32_t** pages) {
    const std::lock_guard<std::mutex> lock(g_written_mu);
    std::vector<uint32_t> out, keep;
    for (uint32_t page : g_written) {
        const uint64_t a = static_cast<uint64_t>(page) << 12;
        bool in = !ranges;
        for (int i = 0; ranges && i < n && !in; i++) in = a >= ranges[i][0] && a < ranges[i][1];
        (in ? out : keep).push_back(page);
    }
    g_written.swap(keep);
    *pages = nullptr;
    if (out.empty()) return 0;
    *pages = static_cast<uint32_t*>(std::malloc(out.size() * sizeof(uint32_t)));
    if (!*pages) return 0;
    std::memcpy(*pages, out.data(), out.size() * sizeof(uint32_t));
    return static_cast<int64_t>(out.size());
}
int64_t h_collect_written(uint32_t** pages) { return take_written(nullptr, 0, pages); }
void h_free_pages(uint32_t* pages) { std::free(pages); }
void h_mark_written(const void*, uint64_t) {}
void h_mark_older(const void*) {}
int64_t h_now_ns() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - g_t0).count();
}
uint64_t h_ticks() { return static_cast<uint64_t>(h_now_ns()) / 32; }   // (31.25 MHz)
int h_depth_minus_w() { return 0; }
int h_gpu_pools(uint64_t (*out)[2], int max) {
    const int n = std::min(max, g_pools);
    for (int i = 0; i < n; i++) out[i][0] = pool_at(i), out[i][1] = kPoolSize;
    return n;
}
uint32_t h_generation() { return 1; }
int64_t h_collect_written_in(const uint64_t (*ranges)[2], int n, uint32_t** pages) { return take_written(ranges, n, pages); }
int h_page_written(uint64_t page) {   // (the watch's mark, left as it is: set until the setup's pages are collected)
    const std::lock_guard<std::mutex> lock(g_written_mu);
    return std::find(g_written.begin(), g_written.end(), static_cast<uint32_t>(page)) != g_written.end();
}

// ---- the census: the renderer's vkCmd* calls, through the Vulkan resolver this host hands it ----
PFN_vkGetInstanceProcAddr real_gipa = nullptr;
PFN_vkGetDeviceProcAddr real_gdpa = nullptr;
std::atomic<bool> census_on{false};
// (--census: descriptor sets' writes kept from the start, so a set written in the warm-up and bound in the measured
// frames is what was written; counted only while census_on)
std::atomic<bool> census_sets{false};
std::mutex census_mu;   // (the replay thread and, with RX_VK_RECORDER=1, the recorder's record)

struct Kind {
    const char* name = "";
    uint64_t count = 0, hash = 0;   // (hash: the sum of each call's own: the same calls in any order)
};
std::vector<Kind> kinds;
uint64_t stream_hash = 0;   // (the calls in order: their command buffers' at each vkQueueSubmit2)
// (each command buffer's calls as recorded since its vkBeginCommandBuffer, counted and into stream_hash at its submit:
// the order is the queue's whichever thread recorded which buffer, and the same calls split into other buffers hash the
// same. A call's hash is made with each handle's place among its handles; the handles are numbered at the submit, as
// first submitted, so a buffer a helper thread records first numbers them where the serial path does)
struct Call {
    int kind;
    uint64_t h;
    std::vector<const void*> handles;
};
std::unordered_map<const void*, std::vector<Call>> cb_calls;
std::unordered_map<const void*, uint64_t> submit_ids;   // (the commands' handles, numbered as first submitted)
std::unordered_map<const void*, uint64_t> handle_ids;   // (handles hashed outside a call: the self-test's, as first seen)
std::vector<const void*>* deferring = nullptr;          // (a command's hash being made: its handles, kept for the submit)

constexpr uint64_t kFnv = 1099511628211ull, kFnvStart = 14695981039346656037ull;
inline void mix(uint64_t& h, const void* p, size_t n) {
    const uint8_t* b = static_cast<const uint8_t*>(p);
    for (size_t i = 0; i < n; i++) h = (h ^ b[i]) * kFnv;
}
inline void mix_u(uint64_t& h, uint64_t v) { mix(h, &v, sizeof v); }
uint64_t handle_id(const void* h) {
    if (!h) return 0;
    if (deferring) {   // (its place among the command's handles: numbered at the submit)
        deferring->push_back(h);
        return deferring->size();
    }
    return handle_ids.emplace(h, handle_ids.size() + 1).first->second;
}

template <typename T, typename = void> struct complete : std::false_type {};
template <typename T> struct complete<T, decltype(void(sizeof(T)))> : std::true_type {};

// one argument into a call's hash: numbers as they are, Vulkan handles by their number, pointers to data left out
// (the kinds below that carry data by pointer mix it themselves)
template <typename T> void arg(uint64_t& h, const T& v) {
    if constexpr (std::is_pointer_v<T>) {
        using P = std::remove_cv_t<std::remove_pointer_t<T>>;
        if constexpr (!std::is_void_v<P> && !complete<P>::value) mix_u(h, handle_id(v));   // (a handle: VkX_T*)
    } else if constexpr (std::is_arithmetic_v<T> || std::is_enum_v<T>) {
        mix(h, &v, sizeof v);
    }
}
// (a descriptor write: where in its set and what; the set itself is hashed where it is bound, as what was written to it)
void write_hash(uint64_t& h, const VkWriteDescriptorSet& w) {
    mix_u(h, w.dstBinding), mix_u(h, w.dstArrayElement), mix_u(h, w.descriptorCount);
    mix_u(h, w.descriptorType);
    for (uint32_t i = 0; i < w.descriptorCount; i++) {
        switch (w.descriptorType) {
        case VK_DESCRIPTOR_TYPE_SAMPLER: case VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER:
        case VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE: case VK_DESCRIPTOR_TYPE_STORAGE_IMAGE:
            if (w.pImageInfo) {
                const VkDescriptorImageInfo& d = w.pImageInfo[i];
                mix_u(h, handle_id(d.sampler)), mix_u(h, handle_id(d.imageView)), mix_u(h, d.imageLayout);
            }
            break;
        case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER: case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER:
        case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC: case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER_DYNAMIC:
            if (w.pBufferInfo) {
                const VkDescriptorBufferInfo& d = w.pBufferInfo[i];
                mix_u(h, handle_id(d.buffer)), mix_u(h, d.offset), mix_u(h, d.range);
            }
            break;
        case VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER: case VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER:
            if (w.pTexelBufferView) mix_u(h, handle_id(w.pTexelBufferView[i]));
            break;
        default: break;
        }
    }
}

enum : int {
#define VKX_ENUM(f) I_##f,
    VKX_DEVICE(VKX_ENUM) VKX_DEVICE2(VKX_ENUM) VKX_DEVICE3(VKX_ENUM)
#undef VKX_ENUM
    I_COUNT
};

// (a descriptor set as written since it was allocated: its writes' hashes in order, made with their handles' places
// among the set's, and those handles. A bind hashes the set as that, its handles numbered with the bind's command: a set
// is what was written to it, not its handle, which a pool reset gives out again)
struct SetContent {
    uint64_t h = kFnvStart;
    std::vector<const void*> handles;
};
std::unordered_map<const void*, SetContent> set_content;
template <typename F> void set_write(uint64_t& h, const void* set, F&& write) {
    SetContent& c = set_content[set];
    std::vector<const void*>* const outer = deferring;
    deferring = &c.handles;
    uint64_t wh = kFnvStart;
    write(wh);
    deferring = outer;
    c.h = (c.h ^ wh) * kFnv;
    mix_u(h, wh);
}
void set_hash(uint64_t& h, const void* set) {
    const auto it = set_content.find(set);
    if (it == set_content.end()) {   // (not written while the census ran)
        mix_u(h, ~0ull);
        return;
    }
    mix_u(h, it->second.h);
    for (const void* p : it->second.handles) mix_u(h, handle_id(p));
}

// what a kind carries by pointer, mixed in: every kind the renderer records with data behind a pointer (binds, pushes,
// barriers, passes, copies, clears, dynamic state), field by field where a struct holds handles or pointers. Left out:
// pNext chains, vkCmdSetCheckpointNV's marker (a pointer of the renderer's own), and vkCmdUpdateBuffer's bytes (the
// guest page table's: device addresses, which differ from process to process)
template <int I> struct Data {
    template <typename... A> static void mix_data(uint64_t&, const A&...) {}
};
template <> struct Data<I_vkCmdPushConstants> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkPipelineLayout, VkShaderStageFlags, uint32_t, uint32_t size,
                         const void* values) {
        if (values) mix(h, values, size);
    }
};
template <> struct Data<I_vkCmdPushDescriptorSetKHR> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkPipelineBindPoint, VkPipelineLayout, uint32_t, uint32_t n,
                         const VkWriteDescriptorSet* w) {
        for (uint32_t i = 0; w && i < n; i++) write_hash(h, w[i]);
    }
};
template <> struct Data<I_vkUpdateDescriptorSets> {
    static void mix_data(uint64_t& h, VkDevice, uint32_t n, const VkWriteDescriptorSet* w, uint32_t,
                         const VkCopyDescriptorSet*) {
        // (copies: by their count; the replay makes none)
        for (uint32_t i = 0; w && i < n; i++) set_write(h, w[i].dstSet, [&](uint64_t& wh) { write_hash(wh, w[i]); });
    }
};
template <> struct Data<I_vkCmdBindDescriptorSets> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkPipelineBindPoint, VkPipelineLayout, uint32_t, uint32_t n,
                         const VkDescriptorSet* sets, uint32_t nd, const uint32_t* dyn) {
        for (uint32_t i = 0; sets && i < n; i++) set_hash(h, sets[i]);
        if (dyn) mix(h, dyn, nd * sizeof *dyn);
    }
};
template <> struct Data<I_vkCmdSetViewport> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkViewport* v) {
        if (v) mix(h, v, n * sizeof *v);
    }
};
template <> struct Data<I_vkCmdSetScissor> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkRect2D* r) {
        if (r) mix(h, r, n * sizeof *r);
    }
};
template <> struct Data<I_vkCmdSetViewportWithCount> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t n, const VkViewport* v) {
        if (v) mix(h, v, n * sizeof *v);
    }
};
template <> struct Data<I_vkCmdSetScissorWithCount> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t n, const VkRect2D* r) {
        if (r) mix(h, r, n * sizeof *r);
    }
};
template <> struct Data<I_vkCmdBindVertexBuffers2> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkBuffer* b, const VkDeviceSize* o,
                         const VkDeviceSize* size, const VkDeviceSize* stride) {
        for (uint32_t i = 0; b && i < n; i++)
            mix_u(h, handle_id(b[i])), mix_u(h, o ? o[i] : 0), mix_u(h, size ? size[i] : ~0ull), mix_u(h, stride ? stride[i] : ~0ull);
    }
};
template <> struct Data<I_vkCmdBindTransformFeedbackBuffersEXT> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkBuffer* b, const VkDeviceSize* o,
                         const VkDeviceSize* size) {
        for (uint32_t i = 0; b && i < n; i++) mix_u(h, handle_id(b[i])), mix_u(h, o ? o[i] : 0), mix_u(h, size ? size[i] : ~0ull);
    }
};
// (descriptor update templates: their entries, kept as each was made, say what a push or an update with one carries;
// hashed as the writes it stands for)
// and what it updates: a set, or a push to a bind point's set
struct Template { uint64_t type, bind_point, set; std::vector<VkDescriptorUpdateTemplateEntry> entries; };
std::unordered_map<const void*, Template> templates;
void template_hash(uint64_t& h, const void* tpl, const void* data) {
    const auto it = templates.find(tpl);
    if (it == templates.end() || !data) return;
    const uint8_t* base = static_cast<const uint8_t*>(data);
    mix_u(h, it->second.type), mix_u(h, it->second.bind_point), mix_u(h, it->second.set);
    for (const VkDescriptorUpdateTemplateEntry& e : it->second.entries) {
        mix_u(h, e.dstBinding), mix_u(h, e.dstArrayElement), mix_u(h, e.descriptorCount), mix_u(h, e.descriptorType);
        if (e.descriptorType == VK_DESCRIPTOR_TYPE_INLINE_UNIFORM_BLOCK) {   // (descriptorCount: bytes)
            mix(h, base + e.offset, e.descriptorCount);
            continue;
        }
        for (uint32_t i = 0; i < e.descriptorCount; i++) {
            const uint8_t* p = base + e.offset + i * e.stride;
            switch (e.descriptorType) {
            case VK_DESCRIPTOR_TYPE_SAMPLER: case VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER:
            case VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE: case VK_DESCRIPTOR_TYPE_STORAGE_IMAGE: {
                VkDescriptorImageInfo d;
                std::memcpy(&d, p, sizeof d);
                mix_u(h, handle_id(d.sampler)), mix_u(h, handle_id(d.imageView)), mix_u(h, d.imageLayout);
                break;
            }
            case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER: case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER:
            case VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC: case VK_DESCRIPTOR_TYPE_STORAGE_BUFFER_DYNAMIC: {
                VkDescriptorBufferInfo d;
                std::memcpy(&d, p, sizeof d);
                mix_u(h, handle_id(d.buffer)), mix_u(h, d.offset), mix_u(h, d.range);
                break;
            }
            case VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER: case VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER: {
                VkBufferView v;
                std::memcpy(&v, p, sizeof v);
                mix_u(h, handle_id(v));
                break;
            }
            default: break;
            }
        }
    }
}
template <> struct Data<I_vkCmdPushDescriptorSetWithTemplateKHR> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkDescriptorUpdateTemplate t, VkPipelineLayout, uint32_t,
                         const void* data) {
        template_hash(h, t, data);
    }
};
template <> struct Data<I_vkUpdateDescriptorSetWithTemplate> {
    static void mix_data(uint64_t& h, VkDevice, VkDescriptorSet s, VkDescriptorUpdateTemplate t, const void* data) {
        set_write(h, s, [&](uint64_t& wh) { template_hash(wh, t, data); });
    }
};
template <> struct Data<I_vkCmdBindVertexBuffers> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkBuffer* b, const VkDeviceSize* o) {
        for (uint32_t i = 0; b && i < n; i++) mix_u(h, handle_id(b[i])), mix_u(h, o ? o[i] : 0);
    }
};
// (structs with no handle, pointer or padding in them, by their bytes)
static_assert(sizeof(VkBufferCopy) == 24 && sizeof(VkBufferImageCopy) == 56 && sizeof(VkImageCopy) == 68 &&
                  sizeof(VkImageBlit) == 80 && sizeof(VkImageResolve) == 68 && sizeof(VkClearRect) == 24 &&
                  sizeof(VkImageSubresourceRange) == 20 && sizeof(VkColorBlendEquationEXT) == 24 && sizeof(VkRect2D) == 16,
              "a struct hashed by its bytes has padding");
template <typename T> void mix_n(uint64_t& h, const T* p, uint64_t n) {
    if (p) mix(h, p, static_cast<size_t>(sizeof(T) * n));
}
// (a clear value as its use reads it: a colour's 16 bytes; depth and stencil each where its aspect is cleared)
void ds_hash(uint64_t& h, const VkClearDepthStencilValue& v, VkImageAspectFlags aspect) {
    if (aspect & VK_IMAGE_ASPECT_DEPTH_BIT) mix_n(h, &v.depth, 1);
    if (aspect & VK_IMAGE_ASPECT_STENCIL_BIT) mix_n(h, &v.stencil, 1);
}
void clear_hash(uint64_t& h, const VkClearValue& v, VkImageAspectFlags aspect) {
    if (aspect & VK_IMAGE_ASPECT_COLOR_BIT) mix_n(h, &v.color, 1);
    else ds_hash(h, v.depthStencil, aspect);
}
// (an attachment of a pass: a resolve's target only when it resolves, the clear value only when it clears)
void attachment_hash(uint64_t& h, const VkRenderingAttachmentInfo* a, VkImageAspectFlags aspect) {
    if (!a) {
        mix_u(h, ~0ull);
        return;
    }
    mix_u(h, handle_id(a->imageView)), mix_u(h, a->imageLayout), mix_u(h, a->resolveMode);
    if (a->resolveMode != VK_RESOLVE_MODE_NONE) mix_u(h, handle_id(a->resolveImageView)), mix_u(h, a->resolveImageLayout);
    mix_u(h, a->loadOp), mix_u(h, a->storeOp);
    if (a->loadOp == VK_ATTACHMENT_LOAD_OP_CLEAR) clear_hash(h, a->clearValue, aspect);
}
template <> struct Data<I_vkCmdPipelineBarrier2> {
    static void mix_data(uint64_t& h, VkCommandBuffer, const VkDependencyInfo* d) {
        if (!d) return;
        mix_u(h, d->dependencyFlags), mix_u(h, d->memoryBarrierCount);
        for (uint32_t i = 0; d->pMemoryBarriers && i < d->memoryBarrierCount; i++) {
            const VkMemoryBarrier2& b = d->pMemoryBarriers[i];
            mix_u(h, b.srcStageMask), mix_u(h, b.srcAccessMask), mix_u(h, b.dstStageMask), mix_u(h, b.dstAccessMask);
        }
        mix_u(h, d->bufferMemoryBarrierCount);
        for (uint32_t i = 0; d->pBufferMemoryBarriers && i < d->bufferMemoryBarrierCount; i++) {
            const VkBufferMemoryBarrier2& b = d->pBufferMemoryBarriers[i];
            mix_u(h, b.srcStageMask), mix_u(h, b.srcAccessMask), mix_u(h, b.dstStageMask), mix_u(h, b.dstAccessMask);
            mix_u(h, b.srcQueueFamilyIndex), mix_u(h, b.dstQueueFamilyIndex);
            mix_u(h, handle_id(b.buffer)), mix_u(h, b.offset), mix_u(h, b.size);
        }
        mix_u(h, d->imageMemoryBarrierCount);
        for (uint32_t i = 0; d->pImageMemoryBarriers && i < d->imageMemoryBarrierCount; i++) {
            const VkImageMemoryBarrier2& b = d->pImageMemoryBarriers[i];
            mix_u(h, b.srcStageMask), mix_u(h, b.srcAccessMask), mix_u(h, b.dstStageMask), mix_u(h, b.dstAccessMask);
            mix_u(h, b.oldLayout), mix_u(h, b.newLayout), mix_u(h, b.srcQueueFamilyIndex), mix_u(h, b.dstQueueFamilyIndex);
            mix_u(h, handle_id(b.image)), mix_n(h, &b.subresourceRange, 1);
        }
    }
};
template <> struct Data<I_vkCmdBeginRendering> {
    static void mix_data(uint64_t& h, VkCommandBuffer, const VkRenderingInfo* r) {
        if (!r) return;
        mix_u(h, r->flags), mix_n(h, &r->renderArea, 1), mix_u(h, r->layerCount), mix_u(h, r->viewMask);
        mix_u(h, r->colorAttachmentCount);
        for (uint32_t i = 0; r->pColorAttachments && i < r->colorAttachmentCount; i++)
            attachment_hash(h, &r->pColorAttachments[i], VK_IMAGE_ASPECT_COLOR_BIT);
        attachment_hash(h, r->pDepthAttachment, VK_IMAGE_ASPECT_DEPTH_BIT);
        attachment_hash(h, r->pStencilAttachment, VK_IMAGE_ASPECT_STENCIL_BIT);
    }
};
template <> struct Data<I_vkCmdBeginConditionalRenderingEXT> {
    static void mix_data(uint64_t& h, VkCommandBuffer, const VkConditionalRenderingBeginInfoEXT* c) {
        if (c) mix_u(h, handle_id(c->buffer)), mix_u(h, c->offset), mix_u(h, c->flags);
    }
};
template <> struct Data<I_vkCmdCopyBuffer> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkBuffer, VkBuffer, uint32_t n, const VkBufferCopy* r) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdCopyBufferToImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkBuffer, VkImage, VkImageLayout, uint32_t n,
                         const VkBufferImageCopy* r) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdCopyImageToBuffer> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, VkBuffer, uint32_t n,
                         const VkBufferImageCopy* r) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdCopyImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t n,
                         const VkImageCopy* r) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdBlitImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t n,
                         const VkImageBlit* r, VkFilter) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdResolveImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t n,
                         const VkImageResolve* r) {
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdClearAttachments> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t n, const VkClearAttachment* a, uint32_t nr,
                         const VkClearRect* r) {
        for (uint32_t i = 0; a && i < n; i++) {   // (the attachment's index only for a colour one, as Vulkan reads it)
            const bool colour = (a[i].aspectMask & VK_IMAGE_ASPECT_COLOR_BIT) != 0;
            mix_u(h, a[i].aspectMask);
            if (colour) mix_u(h, a[i].colorAttachment);
            clear_hash(h, a[i].clearValue, a[i].aspectMask);
        }
        mix_n(h, r, nr);
    }
};
template <> struct Data<I_vkCmdClearColorImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, const VkClearColorValue* c, uint32_t n,
                         const VkImageSubresourceRange* r) {
        mix_n(h, c, 1), mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdClearDepthStencilImage> {
    static void mix_data(uint64_t& h, VkCommandBuffer, VkImage, VkImageLayout, const VkClearDepthStencilValue* c,
                         uint32_t n, const VkImageSubresourceRange* r) {
        VkImageAspectFlags aspect = 0;
        for (uint32_t i = 0; r && i < n; i++) aspect |= r[i].aspectMask;
        if (c) ds_hash(h, *c, aspect);
        mix_n(h, r, n);
    }
};
template <> struct Data<I_vkCmdSetBlendConstants> {
    static void mix_data(uint64_t& h, VkCommandBuffer, const float* c) { mix_n(h, c, 4); }
};
template <> struct Data<I_vkCmdSetColorBlendEnableEXT> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkBool32* e) { mix_n(h, e, n); }
};
template <> struct Data<I_vkCmdSetColorBlendEquationEXT> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkColorBlendEquationEXT* e) {
        mix_n(h, e, n);
    }
};
template <> struct Data<I_vkCmdSetColorWriteMaskEXT> {
    static void mix_data(uint64_t& h, VkCommandBuffer, uint32_t, uint32_t n, const VkColorComponentFlags* m) {
        mix_n(h, m, n);
    }
};

// a call's hash: its kind, its arguments after the first (the command buffer or device: the replay's parts may split
// differently in two runs that record the same commands), the data its kind carries
template <int I, typename... A> uint64_t call_hash(const A&... a) {
    uint64_t h = kFnvStart;
    mix_u(h, static_cast<uint64_t>(I));
    bool first = true;
    ((first ? void(first = false) : arg(h, a)), ...);
    Data<I>::mix_data(h, a...);
    return h;
}
template <typename T, typename... R> const T& first_of(const T& t, const R&...) { return t; }
template <int I, typename F> struct Wrap;
template <int I, typename R, typename... A> struct Wrap<I, R(VKAPI_PTR*)(A...)> {
    static inline PFN_vkVoidFunction real = nullptr;
    static R VKAPI_PTR fn(A... a) {
        constexpr bool command = std::is_same_v<std::decay_t<decltype(first_of(a...))>, VkCommandBuffer>;
        if (census_on.load(std::memory_order_relaxed) || (!command && census_sets.load(std::memory_order_relaxed))) {
            const std::lock_guard<std::mutex> lock(census_mu);   // (census_on read again under it: the census may be over)
            if constexpr (command) {
                if (census_on.load(std::memory_order_relaxed)) {   // (a command: kept in its buffer, numbered and counted
                                                                    // at the buffer's submit)
                    std::vector<Call>& calls = cb_calls[first_of(a...)];
                    calls.push_back({I, 0, {}});
                    deferring = &calls.back().handles;
                    calls.back().h = call_hash<I>(a...);
                    deferring = nullptr;
                }
            } else {   // (a descriptor set's update, made on the device: counted as made, in its kind's sum, its handles
                       // by their places in it; the set's numbered where it is bound)
                std::vector<const void*> local;
                deferring = &local;
                const uint64_t h = call_hash<I>(a...);
                deferring = nullptr;
                if (census_on.load(std::memory_order_relaxed)) kinds[I].count++, kinds[I].hash += h;
            }
        }
        return reinterpret_cast<R(VKAPI_PTR*)(A...)>(real)(a...);
    }
};

struct WrapEntry {
    const char* name;
    PFN_vkVoidFunction fn;
    PFN_vkVoidFunction* real;
};
const WrapEntry wraps[] = {
#define VKX_WRAP(f)                                                                                                   \
    {#f, reinterpret_cast<PFN_vkVoidFunction>(&Wrap<I_##f, PFN_##f>::fn), &Wrap<I_##f, PFN_##f>::real},
    VKX_DEVICE(VKX_WRAP) VKX_DEVICE2(VKX_WRAP) VKX_DEVICE3(VKX_WRAP)
#undef VKX_WRAP
};

// (what a replay records: vkCmd*, vkUpdateDescriptorSets and vkUpdateDescriptorSetWithTemplate)
bool census_takes(const char* name) {
    return !std::strncmp(name, "vkCmd", 5) || !std::strcmp(name, "vkUpdateDescriptorSets") ||
           !std::strcmp(name, "vkUpdateDescriptorSetWithTemplate");
}
PFN_vkCreateDescriptorUpdateTemplate real_create_template = nullptr;
VKAPI_ATTR VkResult VKAPI_CALL census_create_template(VkDevice d, const VkDescriptorUpdateTemplateCreateInfo* ci,
                                                      const VkAllocationCallbacks* a, VkDescriptorUpdateTemplate* out) {
    const VkResult r = real_create_template(d, ci, a, out);
    if (r == VK_SUCCESS && ci && out && ci->pDescriptorUpdateEntries) {
        const std::lock_guard<std::mutex> lock(census_mu);
        templates[*out] = {static_cast<uint64_t>(ci->templateType), static_cast<uint64_t>(ci->pipelineBindPoint), ci->set,
                           {ci->pDescriptorUpdateEntries, ci->pDescriptorUpdateEntries + ci->descriptorUpdateEntryCount}};
    }
    return r;
}
PFN_vkAllocateDescriptorSets real_allocate_sets = nullptr;
VKAPI_ATTR VkResult VKAPI_CALL census_allocate_sets(VkDevice d, const VkDescriptorSetAllocateInfo* ai, VkDescriptorSet* out) {
    const VkResult r = real_allocate_sets(d, ai, out);
    if (r == VK_SUCCESS && ai && out && census_sets.load(std::memory_order_relaxed)) {   // (a set given out again: as new)
        const std::lock_guard<std::mutex> lock(census_mu);
        for (uint32_t i = 0; i < ai->descriptorSetCount; i++) set_content.erase(out[i]);
    }
    return r;
}
PFN_vkBeginCommandBuffer real_begin = nullptr;
PFN_vkQueueSubmit2 real_submit2 = nullptr;
VKAPI_ATTR VkResult VKAPI_CALL census_begin(VkCommandBuffer cb, const VkCommandBufferBeginInfo* bi) {
    if (census_on.load(std::memory_order_relaxed)) {
        const std::lock_guard<std::mutex> lock(census_mu);
        cb_calls[cb].clear();
    }
    return real_begin(cb, bi);
}
VKAPI_ATTR VkResult VKAPI_CALL census_submit2(VkQueue q, uint32_t n, const VkSubmitInfo2* s, VkFence f) {
    if (!census_on.load(std::memory_order_relaxed)) return real_submit2(q, n, s, f);
    // (inside the renderer's hold on the queue: in its order. Folded once the driver takes it: a submit it refuses, made
    // again, counts once)
    const std::lock_guard<std::mutex> lock(census_mu);
    const VkResult r = real_submit2(q, n, s, f);
    if (r == VK_SUCCESS && census_on.load(std::memory_order_relaxed))   // (not when the census ended meanwhile)
        for (uint32_t i = 0; s && i < n; i++)
            for (uint32_t k = 0; s[i].pCommandBufferInfos && k < s[i].commandBufferInfoCount; k++) {
                const auto it = cb_calls.find(s[i].pCommandBufferInfos[k].commandBuffer);
                if (it == cb_calls.end()) continue;
                for (const Call& c : it->second) {
                    uint64_t h = c.h;
                    for (const void* p : c.handles) mix_u(h, submit_ids.emplace(p, submit_ids.size() + 1).first->second);
                    kinds[static_cast<size_t>(c.kind)].count++, kinds[static_cast<size_t>(c.kind)].hash += h;
                    stream_hash = (stream_hash ^ h) * kFnv;
                }
            }
    return r;
}
PFN_vkVoidFunction wrapped(const char* name, PFN_vkVoidFunction real) {
    if (real && !std::strcmp(name, "vkBeginCommandBuffer")) {
        real_begin = reinterpret_cast<PFN_vkBeginCommandBuffer>(real);
        return reinterpret_cast<PFN_vkVoidFunction>(&census_begin);
    }
    if (real && (!std::strcmp(name, "vkQueueSubmit2") || !std::strcmp(name, "vkQueueSubmit2KHR"))) {
        real_submit2 = reinterpret_cast<PFN_vkQueueSubmit2>(real);
        return reinterpret_cast<PFN_vkVoidFunction>(&census_submit2);
    }
    if (real && !std::strcmp(name, "vkAllocateDescriptorSets")) {
        real_allocate_sets = reinterpret_cast<PFN_vkAllocateDescriptorSets>(real);
        return reinterpret_cast<PFN_vkVoidFunction>(&census_allocate_sets);
    }
    if (real && (!std::strcmp(name, "vkCreateDescriptorUpdateTemplate") ||
                 !std::strcmp(name, "vkCreateDescriptorUpdateTemplateKHR"))) {
        real_create_template = reinterpret_cast<PFN_vkCreateDescriptorUpdateTemplate>(real);
        return reinterpret_cast<PFN_vkVoidFunction>(&census_create_template);
    }
    if (!real || !census_takes(name)) return real;
    for (const WrapEntry& w : wraps)
        if (!std::strcmp(w.name, name)) return *w.real = real, w.fn;
    return real;
}
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL census_gdpa(VkDevice d, const char* name) {
    return wrapped(name, real_gdpa(d, name));
}
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL census_gipa(VkInstance i, const char* name) {
    if (!std::strcmp(name, "vkGetDeviceProcAddr")) {
        real_gdpa = reinterpret_cast<PFN_vkGetDeviceProcAddr>(real_gipa(i, name));
        return real_gdpa ? reinterpret_cast<PFN_vkVoidFunction>(&census_gdpa) : nullptr;
    }
    return wrapped(name, real_gipa(i, name));
}
bool g_census = false;
uintptr_t h_vulkan_loader_proc() {
#ifdef _WIN32
    HMODULE loader = LoadLibraryExA("vulkan-1.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!loader) return 0;
    real_gipa = reinterpret_cast<PFN_vkGetInstanceProcAddr>(reinterpret_cast<void*>(GetProcAddress(loader, "vkGetInstanceProcAddr")));
#else
    void* loader = dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!loader) return 0;
    real_gipa = reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(loader, "vkGetInstanceProcAddr"));
#endif
    if (!real_gipa) return 0;
    return g_census ? reinterpret_cast<uintptr_t>(&census_gipa) : reinterpret_cast<uintptr_t>(real_gipa);
}

// ---- the op stream (rx_nvn.h): records {op, size} + payload, 8-aligned, from NOP_BEGIN to NOP_END ----
struct Stream {
    std::vector<uint64_t> words;   // (8-aligned storage; data() is the handle, so it is not grown once submitted)
    template <typename T> void op(uint32_t code, const T& payload) {
        const uint32_t size = static_cast<uint32_t>((8 + sizeof(T) + 7) / 8 * 8);
        const size_t at = words.size();
        words.resize(at + size / 8);
        uint8_t* p = reinterpret_cast<uint8_t*>(words.data() + at);
        const nvn_op_hdr h{code, size};
        std::memcpy(p, &h, 8);
        std::memcpy(p + 8, &payload, sizeof(T));
    }
    void bare(uint32_t code) {
        const nvn_op_hdr h{code, 8};
        uint64_t w;
        std::memcpy(&w, &h, 8);
        words.push_back(w);
    }
    uint64_t handle() const { return reinterpret_cast<uint64_t>(words.data()); }
};

// the size of an op's record: its header and payload, 8-aligned (0: not an op the scenes write)
uint32_t record_size(uint32_t op) {
    const auto rs = [](size_t payload) { return static_cast<uint32_t>((8 + payload + 7) / 8 * 8); };
    switch (op) {
    case NOP_BEGIN: case NOP_END: return 8;
    case NOP_SET_RT: return rs(sizeof(nvn_p_set_rt));
    case NOP_VIEWPORTS: return rs(sizeof(nvn_p_viewports));
    case NOP_SCISSOR: return rs(sizeof(nvn_p_scissor));
    case NOP_CLEAR_COLOR: return rs(sizeof(nvn_p_clear_color));
    case NOP_BIND_STATE: return rs(sizeof(nvn_p_bind_state));
    case NOP_BIND_VATTR: return rs(sizeof(nvn_p_bind_vattr));
    case NOP_BIND_VSTREAM: return rs(sizeof(nvn_p_bind_vstream));
    case NOP_BIND_VBUF: return rs(sizeof(nvn_p_bind_vbuf));
    case NOP_BIND_PROGRAM: return rs(sizeof(nvn_p_bind_program));
    case NOP_BIND_UBO: case NOP_BIND_SSBO: return rs(sizeof(nvn_p_bind_buf));
    case NOP_BIND_TEX: return rs(sizeof(nvn_p_bind_handles));
    case NOP_DRAW: return rs(sizeof(nvn_p_draw));
    case NOP_DRAW_IDX: return rs(sizeof(nvn_p_draw_idx));
    case NOP_DISPATCH: return rs(sizeof(nvn_p_dispatch));
    default: return 0;
    }
}
// what replay() needs of a record's payload to do the work: a program, buffers in the pool, a draw with its indices
bool payload_ok(uint32_t op, const uint8_t* payload) {
    switch (op) {
    case NOP_BIND_PROGRAM: {
        nvn_p_bind_program b;
        std::memcpy(&b, payload, sizeof b);
        return b.prog != nullptr;
    }
    case NOP_BIND_UBO: case NOP_BIND_SSBO: {
        nvn_p_bind_buf b;
        std::memcpy(&b, payload, sizeof b);
        return in_pool(b.addr, b.size);
    }
    case NOP_BIND_VBUF: {
        nvn_p_bind_vbuf b;
        std::memcpy(&b, payload, sizeof b);
        if (b.first < 0 || b.n <= 0 || b.first + b.n > 16) return false;
        for (int i = 0; i < b.n; i++)
            if (!in_pool(b.r[i].address, b.r[i].size)) return false;
        return true;
    }
    case NOP_BIND_VATTR: case NOP_BIND_VSTREAM: {   // (first and n lead both)
        int32_t fn[2];
        std::memcpy(fn, payload, sizeof fn);
        return fn[0] >= 0 && fn[1] > 0 && fn[0] + fn[1] <= 16;
    }
    case NOP_DRAW_IDX: {
        nvn_p_draw_idx d;
        std::memcpy(&d, payload, sizeof d);
        return d.count > 0 && d.instances > 0 && d.itype == NVN_INDEX_TYPE_UNSIGNED_SHORT &&
               in_pool(d.ibuf, static_cast<uint64_t>(d.count) * 2);
    }
    case NOP_DRAW: {
        nvn_p_draw d;
        std::memcpy(&d, payload, sizeof d);
        return d.count > 0 && d.instances > 0;
    }
    case NOP_DISPATCH: {
        nvn_p_dispatch d;
        std::memcpy(&d, payload, sizeof d);
        return d.x > 0 && d.y > 0 && d.z > 0;
    }
    default: return true;
    }
}
// Walks a stream as replay() reads it: from a NOP_BEGIN to a NOP_END that ends it, every record an op the scenes write,
// of its op's size, inside the stream, its payload what the work needs. The records counted by kind; -1 when the stream
// is broken
// (geom: the index buffer of each indexed draw and the vertex buffer of each bind, in the stream's order)
int64_t walk(const Stream& st, std::map<uint32_t, int>* ops, std::vector<uint64_t>* geom = nullptr) {
    const uint8_t* p = reinterpret_cast<const uint8_t*>(st.words.data());
    const uint8_t* end = p + st.words.size() * 8;
    int64_t n = 0;
    bool begun = false;
    while (p + 8 <= end) {
        nvn_op_hdr h;
        std::memcpy(&h, p, 8);
        if (h.size < 8 || h.size % 8 || h.size > static_cast<size_t>(end - p) || h.op >= NOP_COUNT_) return -1;
        if (h.size != record_size(h.op) || !payload_ok(h.op, p + 8)) return -1;
        if (!begun && h.op != NOP_BEGIN) return -1;
        begun = true;
        if (ops) (*ops)[h.op]++;
        if (geom && h.op == NOP_DRAW_IDX) {
            nvn_p_draw_idx d;
            std::memcpy(&d, p + 8, sizeof d);
            geom->push_back(d.ibuf);
        } else if (geom && h.op == NOP_BIND_VBUF) {
            nvn_p_bind_vbuf b;
            std::memcpy(&b, p + 8, sizeof b);
            geom->push_back(b.r[0].address);
        }
        n++;
        if (h.op == NOP_END) return p + h.size == end ? n : -1;
        p += h.size;
    }
    return -1;
}

// ---- the programs: control sections and code in the pool (vk_shader.cpp's package: a 0xd8-byte control section,
// magic 0x98761234, code length +0x38, c1 +0x40..+0x44, stage +0x56, a compute stage's workgroup +0x58 and its uniform
// and storage buffer slots +0xb1, +0xb2; the code area: a graphics stage's 128-byte header, the Ampere instructions, then
// c1). The instructions read what a game's do, so the replay binds what it binds for a game's draw: the vertex stage an
// attribute and its NVN uniform buffer 0 (c3), the fragment stage its textures (handles at c2 + 0x20 + 8k) and uniform
// buffers 0..n-1 (c3 on), the compute stage its uniform buffer 0 and storage buffer 0 (its address in c0's table) ----
struct Insn { uint32_t w[4]; };   // (bit n of the instruction is bit n % 32 of w[n / 32])
constexpr uint32_t RZ = 0xff, PT = 7u << 12, kSched = 0x000fc000;
constexpr Insn kExit{{0x0000794d, 0, 0x03800000, 0x000fea00}};
// ALD Rd..Rd+n-1, a[addr] / AST a[addr], Rs..Rs+n-1: the vertex stage's attributes
constexpr Insn ald(uint32_t rd, uint32_t addr, uint32_t n) { return {{0x321u | PT | rd << 16 | RZ << 24, RZ | addr << 8, (n - 1) << 10, kSched}}; }
constexpr Insn ast(uint32_t addr, uint32_t rs, uint32_t n) { return {{0x322u | PT | RZ << 24, rs | addr << 8, RZ | (n - 1) << 10, kSched}}; }
// LDC Rd, c[bank][off] (64 bits: Rd, Rd+1)
constexpr Insn ldc(uint32_t rd, uint32_t bank, uint32_t off, bool b64 = false) { return {{0xb82u | PT | rd << 16 | RZ << 24, off << 6 | bank << 22, (b64 ? 5u : 4u) << 9, kSched}}; }
constexpr Insn fadd(uint32_t rd, uint32_t ra, uint32_t rb) { return {{0x221u | PT | rd << 16 | ra << 24, rb, 0, kSched}}; }
constexpr Insn mov(uint32_t rd, uint32_t rs) { return {{0x202u | PT | rd << 16, rs, 0xfu << 8, kSched}}; }
// IPA.PASS Rd, a[addr]: the fragment stage's inputs
constexpr Insn ipa(uint32_t rd, uint32_t addr) { return {{0x326u | PT | rd << 16 | RZ << 24, RZ, (addr >> 2) | 7u << 17, kSched}}; }
// TEX 2D at (Ra, Rb), RG to Rd and BA to Rd2, the handle at c2 + handle_byte
constexpr Insn tex2d(uint32_t rd, uint32_t rd2, uint32_t ra, uint32_t rb, uint32_t handle_byte) {
    return {{0xb60u | PT | rd << 16 | ra << 24, rb | (handle_byte / 4) << 8 | 2u << 22 | 1u << 28 | 1u << 29, rd2 | 0xfu << 8 | 7u << 17, kSched}};
}
// LDG.E Rd, [Ra.64 + off] / STG.E [Ra.64 + off], Rb
constexpr Insn ldg(uint32_t rd, uint32_t ra, int32_t off) { return {{0x381u | PT | rd << 16 | ra << 24, uint32_t(off) << 8, 0x001e8100u | 4u << 9, kSched}}; }
constexpr Insn stg(uint32_t ra, int32_t off, uint32_t rb) { return {{0x386u | PT | ra << 24, rb | uint32_t(off) << 8, 0x0010a100u | 4u << 9, kSched}}; }

constexpr uint32_t kControlMagic = 0x98761234, kControlSize = 0xd8, kHeader = 128;
// a graphics stage's header (SPH): common0 (type 1, version 3, the shader type), and its input and output maps
using Sph = std::array<uint8_t, 0x50>;
Sph vertex_sph() {   // (in: generic 0 xyzw; out: the position and generic 0 xy)
    Sph h{};
    const uint32_t c0 = 1u | 3u << 5 | 1u << 10;
    std::memcpy(h.data(), &c0, 4);
    h[0x18] = 0x0f, h[0x35] = 0xf0, h[0x36] = 0x03;
    return h;
}
Sph fragment_sph() {   // (in: generic 0 xy, perspective; out: render target 0's RGBA from R0..R3)
    Sph h{};
    const uint32_t c0 = 2u | 3u << 5 | 5u << 10, target = 0xf;
    std::memcpy(h.data(), &c0, 4);
    h[0x18] = 0x0a;
    std::memcpy(h.data() + 0x48, &target, 4);
    return h;
}
std::vector<Insn> vertex_code() {   // (the position: attribute 0, x moved by uniform buffer 0's first word)
    return {ald(0, 0x80, 4), ldc(4, 3, 0x0), fadd(0, 0, 4), ast(0x70, 0, 4), ast(0x80, 0, 2), kExit};
}
// (each texture sampled and each uniform buffer read, each showing in the picture: channel c of the colour is texture
// c % n's channel c (the interpolants when there is none), the textures past the fourth and each uniform buffer's first
// word (a hundredth or so) are added to a channel in turn; a sum of them all in one channel would saturate)
std::vector<Insn> fragment_code(uint32_t textures, uint32_t ubos) {
    std::vector<Insn> c{ipa(4, 0x80), ipa(5, 0x84)};
    for (uint32_t k = 0; k < textures; k++) c.push_back(tex2d(8 + 4 * k, 10 + 4 * k, 4, 5, 0x20 + 8 * k));
    const uint32_t u = 8 + 4 * textures;
    for (uint32_t m = 0; m < ubos; m++) c.push_back(ldc(u + m, 3 + m, 0x0));
    for (uint32_t ch = 0; ch < 4; ch++) c.push_back(mov(ch, textures ? 8 + 4 * (ch % textures) + ch : 4 + (ch & 1)));
    for (uint32_t k = 4; k < textures; k++) c.push_back(fadd(k % 4, k % 4, 8 + 4 * k + k % 4));
    for (uint32_t m = 0; m < ubos; m++) c.push_back(fadd(m % 4, m % 4, u + m));
    c.push_back(kExit);
    return c;
}
std::vector<Insn> compute_code() {   // (storage buffer 0's second word = its first + uniform buffer 0's first)
    return {ldc(2, 0, 0x20, true), ldc(4, 3, 0x0), ldg(5, 2, 0), fadd(5, 5, 4), stg(2, 4, 5), kExit};
}

// a stage's package in the pool; variant goes into c1's first word, so that each variant is a program of its own (its
// own code key, translation and pipeline) at the same cost to run
nvn_stage_data stage_package(uint16_t stage, const std::vector<Insn>& code, uint32_t variant) {
    const bool graphics = stage != 5;
    std::vector<uint8_t> area(graphics ? kHeader : 0, 0);
    if (graphics) {
        const Sph h = stage == 0 ? vertex_sph() : fragment_sph();
        std::memcpy(area.data(), h.data(), h.size());
    }
    for (const Insn& i : code)
        area.insert(area.end(), reinterpret_cast<const uint8_t*>(&i), reinterpret_cast<const uint8_t*>(&i) + 16);
    const uint32_t len = static_cast<uint32_t>(area.size());
    area.resize(area.size() + 64, 0);   // (c1)
    std::memcpy(area.data() + len, &variant, 4);
    const uint32_t end = static_cast<uint32_t>(area.size()), one = 1;
    const uint64_t code_at = galloc(end, 256), ctl_at = galloc(kControlSize, 256);
    std::memcpy(gp<uint8_t>(code_at), area.data(), end);
    uint8_t* ctl = gp<uint8_t>(ctl_at);
    std::memcpy(ctl, &kControlMagic, 4);
    std::memcpy(ctl + 0x38, &len, 4);
    std::memcpy(ctl + 0x40, &len, 4);
    std::memcpy(ctl + 0x44, &end, 4);
    std::memcpy(ctl + 0x56, &stage, 2);
    if (!graphics) {   // (workgroup 1x1x1; c0's tables: one uniform buffer slot at 0x10, one storage buffer slot at 0x20)
        for (int k = 0; k < 3; k++) std::memcpy(ctl + 0x58 + 4 * k, &one, 4);
        ctl[0xb1] = 1, ctl[0xb2] = 1;
    }
    return {code_at, ctl_at};
}
uint64_t g_serial = 1000;
nvn_prog* new_program(std::initializer_list<nvn_stage_data> stages) {
    nvn_prog* p = gp<nvn_prog>(galloc(sizeof(nvn_prog), 64));
    p->magic = NVN_MAGIC('P', 'R', 'O', 'G');
    for (const nvn_stage_data& sd : stages) p->sd[p->nstage++] = sd;
    p->serial = ++g_serial;
    return p;
}

nvn_pool* g_pool = nullptr;
nvn_tex* new_texture(uint32_t w, uint32_t h, int format, int flags) {
    nvn_tex* t = gp<nvn_tex>(galloc(sizeof(nvn_tex), 64));
    t->magic = NVN_MAGIC('T', 'E', 'X', 0);
    t->d.target = NVN_TEXTURE_TARGET_2D, t->d.format = format, t->d.flags = flags;
    t->d.width = w, t->d.height = h, t->d.depth = 1, t->d.levels = 1;
    // (the builder's default swizzle: zero would sample 0 in every channel)
    t->d.swizzle_r = NVN_TEXTURE_SWIZZLE_R, t->d.swizzle_g = NVN_TEXTURE_SWIZZLE_G;
    t->d.swizzle_b = NVN_TEXTURE_SWIZZLE_B, t->d.swizzle_a = NVN_TEXTURE_SWIZZLE_A;
    nvn_tex_layout(&t->d, &t->L);
    t->pool = g_pool;
    t->gpu = galloc(t->L.size, std::max<uint64_t>(t->L.align, 512));
    t->off = static_cast<int64_t>(t->gpu - g_pool->gpu);
    t->serial = ++g_serial;
    return t;
}

// (the self-test's Vulkan: calls that do nothing)
VKAPI_ATTR void VKAPI_CALL nop_draw(VkCommandBuffer, uint32_t, uint32_t, uint32_t, uint32_t) {}
VKAPI_ATTR void VKAPI_CALL nop_bind_pipeline(VkCommandBuffer, VkPipelineBindPoint, VkPipeline) {}
VkDescriptorSet g_nop_set = VK_NULL_HANDLE;   // (what the self-test's allocation gives out)
VKAPI_ATTR VkResult VKAPI_CALL nop_allocate_sets(VkDevice, const VkDescriptorSetAllocateInfo* ai, VkDescriptorSet* out) {
    for (uint32_t i = 0; i < ai->descriptorSetCount; i++) out[i] = g_nop_set;
    return VK_SUCCESS;
}
VKAPI_ATTR void VKAPI_CALL nop_update_sets(VkDevice, uint32_t, const VkWriteDescriptorSet*, uint32_t, const VkCopyDescriptorSet*) {}
VKAPI_ATTR void VKAPI_CALL nop_bind_sets(VkCommandBuffer, VkPipelineBindPoint, VkPipelineLayout, uint32_t, uint32_t,
                                         const VkDescriptorSet*, uint32_t, const uint32_t*) {}
VKAPI_ATTR VkResult VKAPI_CALL nop_begin(VkCommandBuffer, const VkCommandBufferBeginInfo*) { return VK_SUCCESS; }
VKAPI_ATTR VkResult VKAPI_CALL nop_submit2(VkQueue, uint32_t, const VkSubmitInfo2*, VkFence) { return VK_SUCCESS; }
VKAPI_ATTR VkResult VKAPI_CALL refused_submit2(VkQueue, uint32_t, const VkSubmitInfo2*, VkFence) {
    return VK_ERROR_OUT_OF_DEVICE_MEMORY;
}

// ---- the scenes ----
struct Options {
    std::string dll, scene = "draws";
    int dll_arg = 0;   // (where --dll's path is on the command line: Windows loads it from the UTF-16 one)
    // (the defaults: about the Market's mix a draw: a program and its bindings changed every second draw, 4 textures
    // and 2 uniform buffers a stage, each draw indexed with an index buffer of its own)
    int draws = 2000, dispatches = 150, programs = 8, textures = 4, ubos = 2, change_every = 2, frames = 60, warmup = 20;
    // (--geom-mb: each draw's indices and each vertex buffer bound at a place of its own, spread over this many MB of
    // geometry pools: a frame's index and vertex lookups reach that much, in pools the renderer mirrors, as the game's
    // hundreds of MB of models do. 0: the eight meshes of pool 0, which every lookup finds again, as the game's do not)
    int geom_mb = 256;
    bool census = false, selftest = false, indexed = true;
};

struct Scene {
    Stream stream;   // (the frame's one command buffer)
    int64_t draws = 0, dispatches = 0;
};

constexpr uint32_t kRtW = 256, kRtH = 256;
struct World {
    nvn_tex* rt = nullptr;
    std::vector<nvn_prog*> gfx, compute;
    std::vector<uint64_t> ubos, ssbos, tex_handles, ibufs, vbufs;
    uint64_t readback = 0;   // (where the GPU copies the target to be read back: a megabyte of its own)
    nvn_queue* queue = nullptr;
};

// (--geom-mb: draw i's place in the geometry pools: the N MB's N x 2048 places of 512 bytes shared out evenly over the
// draws, the first draw's the first, the last's the last, so they reach the last pool; a multiple of 512 into its
// pool, so it never crosses the pool's end. No more draws than places)
uint64_t geom_place(const Options& o, int i) {
    const uint64_t places = static_cast<uint64_t>(o.geom_mb) << 11, last = static_cast<uint64_t>(std::max(1, o.draws - 1));
    const uint64_t g = static_cast<uint64_t>(i) * (places - 1) / last * 512;
    return pool_at(1 + static_cast<int>(g / kPoolSize)) + g % kPoolSize;
}

World make_world(const Options& o, const MkwVkRenderer* r) {
    World w;
    g_pool = gp<nvn_pool>(galloc(sizeof(nvn_pool), 64));
    g_pool->magic = NVN_MAGIC('P', 'O', 'O', 'L');
    g_pool->mem = g_pool->gpu = kPoolGuest, g_pool->size = kPoolSize;
    w.queue = gp<nvn_queue>(galloc(sizeof(nvn_queue), 64));
    w.queue->magic = NVN_MAGIC('Q', 'U', 'E', 'U');
    w.rt = new_texture(kRtW, kRtH, NVN_FORMAT_RGBA8, NVN_TEXTURE_FLAGS_COMPRESSIBLE);
    const auto t = static_cast<uint32_t>(o.textures), u = static_cast<uint32_t>(o.ubos);
    for (int i = 0; i < o.programs; i++) {
        const auto v = static_cast<uint32_t>(i);
        w.gfx.push_back(new_program({stage_package(0, vertex_code(), v), stage_package(1, fragment_code(t, u), v)}));
        w.compute.push_back(new_program({stage_package(5, compute_code(), v)}));
    }
    for (int i = 0; i < std::max(1, o.ubos) * 4; i++) {
        const uint64_t a = galloc(256, 256);
        for (int k = 0; k < 64; k++) gp<float>(a)[k] = static_cast<float>(i + k + 1) * 0.01f;   // (none zero)
        w.ubos.push_back(a);
    }
    // (the storage buffers the dispatches write: each in a megabyte of its own, so no page of them holds what the draws
    // read, and a frame's draws don't wait for the previous frame's dispatches)
    for (int i = 0; i < 4; i++) w.ssbos.push_back(galloc(1 << 20, 1 << 20));
    w.readback = galloc(1 << 20, 1 << 20);
    std::memset(gp<uint8_t>(w.readback), 0xa5, 1 << 20);   // (a pattern: a picture that did not come back shows)
    // (eight meshes of one triangle, each its own index and vertex buffer: a triangle over the target, float4 positions)
    const uint16_t tri[3] = {0, 1, 2};
    const float pos[3][4] = {{-1, -1, 0, 1}, {3, -1, 0, 1}, {-1, 3, 0, 1}};
    std::vector<uint64_t> geom_pages;
    if (!o.geom_mb) {
        const uint64_t idx = galloc(8 * 64, 256), vtx = galloc(8 * 64, 256);
        for (int i = 0; i < 8; i++) {
            std::memcpy(gp<uint8_t>(idx + 64 * i), tri, sizeof tri);
            std::memcpy(gp<uint8_t>(vtx + 64 * i), pos, sizeof pos);
            w.ibufs.push_back(idx + 64 * i), w.vbufs.push_back(vtx + 64 * i);
        }
    } else {   // (--geom-mb: draw i's indices at its place, its vertices 256 bytes on; bound with its program)
        for (int i = 0; i < o.draws; i++) {
            const uint64_t a = geom_place(o, i);
            std::memcpy(gp<uint8_t>(a), tri, sizeof tri);
            std::memcpy(gp<uint8_t>(a + 256), pos, sizeof pos);
            w.ibufs.push_back(a);
            if (i % std::max(1, o.change_every) == 0) w.vbufs.push_back(a + 256);
            geom_pages.push_back(a >> 12);
            if ((a + 256 + sizeof pos - 1) >> 12 != a >> 12) geom_pages.push_back((a + 256 + sizeof pos - 1) >> 12);
        }
    }
    static const nvn_samp_par samp{};   // (nearest, clamp: copied by the renderer)
    r->nvn_register_sampler(0, &samp);
    for (int i = 0; i < o.textures * 2; i++) {
        nvn_tex* t = new_texture(64, 64, NVN_FORMAT_RGBA8, 0);
        for (uint64_t k = 0; k < t->L.size; k++) gp<uint8_t>(t->gpu)[k] = static_cast<uint8_t>(k * 7 + i);
        const int id = 16 + i;
        r->nvn_register_texture(id, t, nullptr);
        w.tex_handles.push_back(static_cast<uint64_t>(id));   // (the texture id; sampler 0 in bits 20 and up)
    }
    for (nvn_prog* p : w.gfx) r->nvn_program_created(p);
    for (nvn_prog* p : w.compute) r->nvn_program_created(p);
    {   // (every page written above, reported at the next collection)
        const std::lock_guard<std::mutex> lock(g_written_mu);
        for (uint64_t a = kPoolGuest; a < kPoolGuest + g_used; a += 4096) g_written.push_back(static_cast<uint32_t>(a >> 12));
        std::sort(geom_pages.begin(), geom_pages.end());
        geom_pages.erase(std::unique(geom_pages.begin(), geom_pages.end()), geom_pages.end());
        for (uint64_t page : geom_pages) g_written.push_back(static_cast<uint32_t>(page));
    }
    return w;
}

void begin_frame(Stream& s, const World& w) {
    s.bare(NOP_BEGIN);
    nvn_p_set_rt rt{};
    rt.n = 1, rt.color[0] = w.rt;
    s.op(NOP_SET_RT, rt);
    nvn_p_viewports vp{};
    vp.first = 0, vp.n = 1;
    vp.v[0][0] = 0, vp.v[0][1] = 0, vp.v[0][2] = kRtW, vp.v[0][3] = kRtH;
    s.op(NOP_VIEWPORTS, vp);
    s.op(NOP_SCISSOR, nvn_p_scissor{0, 0, static_cast<int32_t>(kRtW), static_cast<int32_t>(kRtH)});
    nvn_p_clear_color c{};
    c.index = 0, c.mask = 0xf, c.rgba[0] = 0.25f, c.rgba[3] = 1;
    s.op(NOP_CLEAR_COLOR, c);
    nvn_p_bind_vattr va{};   // (attribute 0: float4 at offset 0 of stream 0, 16 bytes a vertex)
    va.first = 0, va.n = 1;
    const nvn_va_st a0{NVN_FORMAT_RGBA32F, 0, 0};
    std::memcpy(&va.st[0], &a0, 4);
    s.op(NOP_BIND_VATTR, va);
    nvn_p_bind_vstream vs{};
    vs.first = 0, vs.n = 1, vs.st[0] = {16, 0};
    s.op(NOP_BIND_VSTREAM, vs);
    nvn_p_bind_state st{};   // (target 0's channels written, filled triangles, none culled: a zeroed state draws nothing)
    st.kind = 2;
    const nvn_chmask_st mask{0xf};
    std::memcpy(st.bytes, &mask, sizeof mask);
    s.op(NOP_BIND_STATE, st);
    st = {};
    st.kind = 4;
    const nvn_poly_st poly{NVN_FACE_NONE, 0, NVN_POLYGON_MODE_FILL, 0};
    std::memcpy(st.bytes, &poly, sizeof poly);
    s.op(NOP_BIND_STATE, st);
}

// draws: n draws, the program, the uniform buffers, the textures and the vertex buffer changed every change_every draws
// (cycling through the world's), each draw indexed with the next of eight index buffers (--arrays: not indexed);
// dispatches: n dispatches, the program and its uniform and storage buffer changed the same way; mixed: both; empty:
// begin_frame and the end alone
Scene make_scene(const Options& o, const World& w, const std::string& kind) {
    Scene sc;
    Stream& s = sc.stream;
    begin_frame(s, w);
    const int every = std::max(1, o.change_every);
    if (kind == "draws" || kind == "mixed")
        for (int i = 0; i < o.draws; i++) {
            const size_t step = static_cast<size_t>(i / every);
            // (program p in round k of the programs binds from p + k: it meets the next uniform buffers and textures
            // each round, whatever the number of programs, as a game's programs meet other bindings)
            const size_t at = step % w.gfx.size() + step / w.gfx.size();
            if (i % every == 0) {
                s.op(NOP_BIND_PROGRAM, nvn_p_bind_program{w.gfx[step % w.gfx.size()], 0x1f});
                for (int u = 0; u < o.ubos; u++)
                    for (int stage = 0; stage < 2; stage++)
                        s.op(NOP_BIND_UBO, nvn_p_bind_buf{stage, u, w.ubos[(at + u) % w.ubos.size()], 256});
                if (!w.tex_handles.empty()) {
                    nvn_p_bind_handles b{};
                    b.stage = 1, b.first = 0, b.n = o.textures;
                    for (int t = 0; t < o.textures; t++) b.h[t] = w.tex_handles[(at + t) % w.tex_handles.size()];
                    s.op(NOP_BIND_TEX, b);
                }
                nvn_p_bind_vbuf vb{};
                vb.first = 0, vb.n = 1, vb.r[0] = {w.vbufs[step % w.vbufs.size()], 48};
                s.op(NOP_BIND_VBUF, vb);
            }
            if (o.indexed)
                s.op(NOP_DRAW_IDX, nvn_p_draw_idx{NVN_DRAW_PRIMITIVE_TRIANGLES, NVN_INDEX_TYPE_UNSIGNED_SHORT, 3, 0, 0, 1,
                                                  w.ibufs[static_cast<size_t>(i) % w.ibufs.size()]});
            else
                s.op(NOP_DRAW, nvn_p_draw{NVN_DRAW_PRIMITIVE_TRIANGLES, 0, 3, 0, 1});
            sc.draws++;
        }
    if (kind == "dispatches" || kind == "mixed")
        for (int i = 0; i < o.dispatches; i++) {
            const size_t step = static_cast<size_t>(i / every), at = step % w.compute.size() + step / w.compute.size();
            if (i % every == 0) {
                s.op(NOP_BIND_PROGRAM, nvn_p_bind_program{w.compute[step % w.compute.size()], 0x20});
                s.op(NOP_BIND_UBO, nvn_p_bind_buf{5, 0, w.ubos[at % w.ubos.size()], 256});
                s.op(NOP_BIND_SSBO, nvn_p_bind_buf{5, 0, w.ssbos[at % w.ssbos.size()], 4096});
            }
            s.op(NOP_DISPATCH, nvn_p_dispatch{1, 1, 1, 0});
            sc.dispatches++;
        }
    s.bare(NOP_END);
    return sc;
}

// ---- running ----
using Clock = std::chrono::steady_clock;
double ms_since(Clock::time_point t) { return std::chrono::duration<double, std::milli>(Clock::now() - t).count(); }

bool g_async = false;
// one frame: the scene's command buffer submitted and replayed, presented, the GPU waited for. The replay's time (ms)
double run_frame(const MkwVkRenderer* r, const World& w, const Scene& sc) {
    const uint64_t h = sc.stream.handle();
    const uint64_t queue = static_cast<uint64_t>(reinterpret_cast<uint8_t*>(w.queue) - g_base);
    const auto t0 = Clock::now();
    r->nvn_submit_q(&h, 1, queue);
    if (g_async) {
        const uint64_t want = r->nvn_pushed();
        while (r->nvn_replayed() < want) std::this_thread::yield();
    }
    const double ms = ms_since(t0);
    static const int crop[4] = {0, 0, 0, 0};
    r->nvn_present(w.rt, crop);
    if (!r->nvn_wait(r->nvn_fence(), 10ull * 1000 * 1000 * 1000)) die("the GPU did not finish a frame in 10 s");
    return ms;
}

struct Stats {
    double median = 0, min = 0, p90 = 0;
};
Stats stats_of(std::vector<double> v) {
    Stats s;
    if (v.empty()) return s;
    std::sort(v.begin(), v.end());
    s.median = v.size() % 2 ? v[v.size() / 2] : (v[v.size() / 2 - 1] + v[v.size() / 2]) / 2, s.min = v.front(), s.p90 = v[std::min(v.size() - 1, v.size() * 9 / 10)];
    return s;
}

// the picture: the target copied into a buffer by the GPU in a frame of its own, as a game reads one back (the target's
// own memory is not written back: nvn_read_texels would read it as it was before the GPU drew)
uint64_t readback_hash(const MkwVkRenderer* r, const World& w) {
    Stream s;
    s.bare(NOP_BEGIN);
    s.op(NOP_COPY_STRIDE, nvn_p_copy_stride{static_cast<int64_t>(kRtW) * 4});
    nvn_p_copy_bt c{};
    c.buf = w.readback, c.tex = w.rt, c.r = {0, 0, 0, static_cast<int>(kRtW), static_cast<int>(kRtH), 1};
    s.op(NOP_COPY_T2B, c);
    s.bare(NOP_END);
    const uint64_t handle = s.handle(), queue = static_cast<uint64_t>(reinterpret_cast<uint8_t*>(w.queue) - g_base);
    r->nvn_submit_q(&handle, 1, queue);
    if (g_async)
        while (r->nvn_replayed() < r->nvn_pushed()) std::this_thread::yield();
    if (!r->nvn_wait(r->nvn_fence(), 10ull * 1000 * 1000 * 1000)) die("the GPU did not finish the read-back in 10 s");
    const uint64_t size = static_cast<uint64_t>(kRtW) * kRtH * 4;
    r->wait_writebacks_reading(gp<uint8_t>(w.readback), size);
    if (std::all_of(gp<uint8_t>(w.readback), gp<uint8_t>(w.readback) + size, [](uint8_t b) { return b == 0xa5; }))
        die("the picture did not come back to guest memory (a write-back switch off?)");
    uint64_t h = kFnvStart;
    mix(h, gp<uint8_t>(w.readback), size);
    return h;
}

void set_default_env(const char* k, const char* v) {
    if (std::getenv(k)) return;
#ifdef _WIN32
    _putenv_s(k, v);
#else
    setenv(k, v, 0);
#endif
}

void json_string(const std::string& s) {
    std::putchar('"');
    for (char c : s) {
        if (c == '\\' || c == '"') std::putchar('\\');
        std::putchar(c);
    }
    std::putchar('"');
}

// ---- the self-test (no GPU, no DLL): the streams the scenes write walk as replay() reads them, the programs' packages
// say what vk_shader.cpp reads, broken streams are refused, and the census' hashing holds ----
int selftest() {
    int failures = 0;
    auto check = [&](bool ok, const std::string& what) {
        std::printf("%s: %s\n", ok ? "PASS" : "FAIL", what.c_str());
        failures += !ok;
    };
    static MkwVkRenderer stub{};
    stub.nvn_register_sampler = [](int, const nvn_samp_par*) {};
    stub.nvn_register_texture = [](int, const nvn_tex*, const nvn_view*) {};
    stub.nvn_program_created = [](const nvn_prog*) {};
    Options so;
    so.textures = 2, so.programs = 3, so.ubos = 2, so.change_every = 4, so.draws = 40, so.dispatches = 10;
    so.geom_mb = 0;   // (the eight meshes; the geometry pools below)
    const World w = make_world(so, &stub);
    for (const char* kind : {"draws", "dispatches", "mixed", "empty"}) {
        const Scene sc = make_scene(so, w, kind);
        std::map<uint32_t, int> ops;
        const int64_t n = walk(sc.stream, &ops);
        check(n > 0, std::string("scene ") + kind + " walks from NOP_BEGIN to NOP_END (" + std::to_string(n) + " records)");
        const bool d = !std::strcmp(kind, "draws") || !std::strcmp(kind, "mixed");
        const bool c = !std::strcmp(kind, "dispatches") || !std::strcmp(kind, "mixed");
        const int want_draws = d ? so.draws : 0, want_disp = c ? so.dispatches : 0;
        const int want_binds = (want_draws + 3) / 4 + (want_disp + 3) / 4;
        check(ops[NOP_DRAW_IDX] == want_draws && ops[NOP_DRAW] == 0 && ops[NOP_DISPATCH] == want_disp &&
                  sc.draws == want_draws && sc.dispatches == want_disp && ops[NOP_BIND_PROGRAM] == want_binds &&
                  ops[NOP_BIND_UBO] == (want_draws + 3) / 4 * 2 * 2 + (want_disp + 3) / 4 &&
                  ops[NOP_BIND_SSBO] == (want_disp + 3) / 4 && ops[NOP_BIND_TEX] == (want_draws + 3) / 4 &&
                  ops[NOP_BIND_VBUF] == (want_draws + 3) / 4 && ops[NOP_BIND_VATTR] == 1 && ops[NOP_BIND_VSTREAM] == 1 &&
                  ops[NOP_BIND_STATE] == 2,
              std::string("scene ") + kind + ": " + std::to_string(ops[NOP_DRAW_IDX]) + " indexed draws, " +
                  std::to_string(ops[NOP_DISPATCH]) + " dispatches, " + std::to_string(ops[NOP_BIND_PROGRAM]) +
                  " program binds, as asked");
    }
    {   // (--geom-mb: a place of 512 bytes of its own a draw, inside a pool, for any size and draws the options take)
        bool inside = true, spread = true;
        for (const int mb : {1, 8, 63, 64, 72, 256, 2048})
            for (const int draws : {1, 2, 3, 8, 12, 40, 1999, 2000, 2049, 90000, mb * 2048}) {
                if (draws > mb * 2048) continue;
                Options po = so;
                po.geom_mb = mb, po.draws = draws;
                uint64_t last = 0, g = 0;
                for (int i = 0; inside && i < draws; i++) {
                    const uint64_t a = geom_place(po, i), off = (a - kPoolGuest) % kPoolStep;
                    const uint64_t pool = (a - kPoolGuest) / kPoolStep;
                    inside = (!i || a >= last + 512) && pool >= 1 && pool <= static_cast<uint64_t>(mb + 63) / 64 &&
                             off % 512 == 0 && off + 512 <= kPoolSize;
                    last = a, g = (pool - 1) * kPoolSize + off;
                }
                // (the last draw's place the span's last)
                spread = spread && (draws == 1 || g == ((static_cast<uint64_t>(mb) << 11) - 1) * 512);
            }
        check(inside, "--geom-mb: each draw's 512 bytes inside a pool and after the last draw's, 1 to 2048 MB, up to N x 2048 draws");
        check(spread, "--geom-mb: the last draw's place is the span's last, however many draws (8 and 90000 in 72 MB too)");
    }
    {   // (--geom-mb: each draw's indices at a place of its own in the geometry pools, the triangle there; the vertex
        // buffers bound at those of the draws that change the program; the scene draws and binds those, and their pages
        // are marked written. 72 MB: two pools)
        Options go = so;
        go.geom_mb = 72;
        add_pools(1 + (go.geom_mb + 63) / 64);
        const World gw = make_world(go, &stub);
        std::set<uint64_t> pools, places;
        bool there = gw.ibufs.size() == static_cast<size_t>(go.draws) &&
                     gw.vbufs.size() == static_cast<size_t>((go.draws + go.change_every - 1) / go.change_every);
        for (size_t i = 0; there && i < gw.ibufs.size(); i++) {
            const uint64_t a = gw.ibufs[i];
            there = a >= pool_at(1) && in_pool(a, 6) && gp<uint16_t>(a)[2] == 2 && gp<float>(a + 256)[4] == 3 &&
                    (i % static_cast<size_t>(go.change_every) || gw.vbufs[i / static_cast<size_t>(go.change_every)] == a + 256);
            pools.insert((a - kPoolGuest) / kPoolStep), places.insert(a);
        }
        std::map<uint32_t, int> ops;
        std::vector<uint64_t> geom, want;
        const int64_t n = walk(make_scene(go, gw, "draws").stream, &ops, &geom);
        check(there && n > 0 && places.size() == static_cast<size_t>(go.draws) && pools.size() == 2 &&
                  ops[NOP_DRAW_IDX] == go.draws,
              "--geom-mb 72: each draw's indices at a place of its own, in both geometry pools, the scene walks");
        for (int i = 0; i < go.draws; i++) {
            if (i % go.change_every == 0) want.push_back(gw.vbufs[static_cast<size_t>(i / go.change_every)]);
            want.push_back(gw.ibufs[static_cast<size_t>(i)]);
        }
        check(geom == want, "--geom-mb 72: the scene draws each draw's indices from its place and binds its vertices there");
        bool marked = true;
        {
            const std::lock_guard<std::mutex> lock(g_written_mu);
            for (const uint64_t a : gw.ibufs)
                for (const uint64_t page : {a >> 12, (a + 256 + 47) >> 12})
                    marked = marked && std::find(g_written.begin(), g_written.end(), static_cast<uint32_t>(page)) != g_written.end();
        }
        check(marked, "--geom-mb 72: every page the geometry is written to is marked written");
        check(!in_pool(pool_at(1) + kPoolSize, 1) && !in_pool(pool_at(1) + kPoolSize - 4, 8) &&
                  !in_pool(pool_at(g_pools), 1) && in_pool(pool_at(1) + kPoolSize - 4, 4),
              "the pools end where they end: nothing between them or past the last");
    }
    {   // (--arrays: the same draws, not indexed)
        Options ao = so;
        ao.indexed = false;
        std::map<uint32_t, int> ops;
        walk(make_scene(ao, w, "draws").stream, &ops);
        check(ops[NOP_DRAW] == so.draws && ops[NOP_DRAW_IDX] == 0, "--arrays: the draws are not indexed");
    }
    {   // (broken streams are refused: a record size off by 4, a stream without its NOP_END, one not begun)
        const Scene sc = make_scene(so, w, "draws");
        Stream bad = sc.stream;
        reinterpret_cast<nvn_op_hdr*>(bad.words.data() + 1)->size += 4;
        check(walk(bad, nullptr) < 0, "a record size off by 4 is refused");
        Stream cut = sc.stream;
        cut.words.pop_back();
        check(walk(cut, nullptr) < 0, "a stream without its NOP_END is refused");
        Stream headless = sc.stream;
        headless.words.erase(headless.words.begin());
        check(walk(headless, nullptr) < 0, "a stream without its NOP_BEGIN is refused");
        Stream bare = sc.stream;   // (the first draw's record cut to its header, the stream's end moved up to match)
        {
            uint8_t* b = reinterpret_cast<uint8_t*>(bare.words.data());
            size_t at = 0;
            nvn_op_hdr h;
            for (std::memcpy(&h, b, 8); h.op != NOP_DRAW_IDX; std::memcpy(&h, b + at, 8)) at += h.size;
            std::memmove(b + at + 8, b + at + h.size, bare.words.size() * 8 - at - h.size);
            bare.words.resize(bare.words.size() - (h.size - 8) / 8);
            h.size = 8;
            std::memcpy(b + at, &h, 8);
        }
        check(walk(bare, nullptr) < 0, "an indexed draw's record without its payload is refused");
        Stream past = sc.stream;   // (the first vertex buffer bound past the 16 slots)
        {
            uint8_t* b = reinterpret_cast<uint8_t*>(past.words.data());
            size_t at = 0;
            nvn_op_hdr h;
            for (std::memcpy(&h, b, 8); h.op != NOP_BIND_VBUF; std::memcpy(&h, b + at, 8)) at += h.size;
            nvn_p_bind_vbuf v;
            std::memcpy(&v, b + at + 8, sizeof v);
            v.first = 16;
            std::memcpy(b + at + 8, &v, sizeof v);
        }
        check(walk(past, nullptr) < 0, "a vertex buffer bound past the 16 slots is refused");
    }
    {   // (the packages: what control_end() and parse_code() read)
        auto stage_ok = [&](const nvn_stage_data& sd, uint16_t stage, const std::vector<Insn>& code, uint32_t variant) {
            const uint8_t* ctl = gp<uint8_t>(sd.control);
            const uint8_t* area = gp<uint8_t>(sd.data);
            uint32_t magic, len, c1o, end, v;
            uint16_t st;
            std::memcpy(&magic, ctl, 4), std::memcpy(&len, ctl + 0x38, 4), std::memcpy(&c1o, ctl + 0x40, 4);
            std::memcpy(&end, ctl + 0x44, 4), std::memcpy(&st, ctl + 0x56, 2), std::memcpy(&v, area + len, 4);
            const uint32_t hdr = stage == 5 ? 0 : kHeader;
            bool ok = magic == kControlMagic && st == stage && len == hdr + 16 * code.size() && c1o == len && end == len + 64 &&
                      v == variant && !std::memcmp(area + hdr, code.data(), 16 * code.size()) &&
                      !std::memcmp(area + len - 16, &kExit, 16);
            if (stage != 5) ok = ok && ((area[1] >> 2) & 15) == (stage == 0 ? 1u : 5u);   // (common0.shader_type, bits 10..13)
            return ok;
        };
        const nvn_prog* p = w.gfx[2];
        check(p->nstage == 2 && p->magic == NVN_MAGIC('P', 'R', 'O', 'G') && stage_ok(p->sd[0], 0, vertex_code(), 2) &&
                  stage_ok(p->sd[1], 1, fragment_code(2, 2), 2),
              "a graphics program's packages: control sections, headers, the code, c1 holding the variant");
        const uint8_t* cs = gp<uint8_t>(w.compute[0]->sd[0].control);
        uint32_t wg[3];
        std::memcpy(wg, cs + 0x58, 12);
        check(stage_ok(w.compute[0]->sd[0], 5, compute_code(), 0) && wg[0] == 1 && wg[1] == 1 && wg[2] == 1 &&
                  cs[0xb1] == 1 && cs[0xb2] == 1,
              "a compute package: no header, workgroup 1x1x1, one uniform and one storage buffer slot");
        check(w.gfx[0]->serial != w.gfx[1]->serial &&
                  std::memcmp(gp<uint8_t>(w.gfx[0]->sd[1].data), gp<uint8_t>(w.gfx[1]->sd[1].data),
                              kHeader + 16 * fragment_code(2, 2).size() + 64) != 0,
              "program variants are programs of their own");
        // (the fragment stage reads each texture's handle at c2 + 0x20 + 8k and uniform buffer m at c(3 + m))
        const std::vector<Insn> f = fragment_code(3, 2);
        check(f[2].w[1] == (f[2].w[1] & ~(0x3fffu << 8)) + ((0x20 / 4) << 8) && ((f[4].w[1] >> 8) & 0x3fff) == (0x30 / 4) &&
                  ((f[5].w[1] >> 22) & 31) == 3 && ((f[6].w[1] >> 22) & 31) == 4,
              "the fragment code: texture handles at c2 + 0x20 + 8k, uniform buffers from c3");
    }
    {   // (the census' hashing)
        handle_ids.clear();
        int x = 1, y = 2;
        const VkBuffer bx = reinterpret_cast<VkBuffer>(&x), by = reinterpret_cast<VkBuffer>(&y);
        const uint64_t a = call_hash<I_vkCmdBindIndexBuffer>(static_cast<VkCommandBuffer>(nullptr), bx, VkDeviceSize{0},
                                                             VK_INDEX_TYPE_UINT16);
        const uint64_t b = call_hash<I_vkCmdBindIndexBuffer>(static_cast<VkCommandBuffer>(nullptr), by, VkDeviceSize{0},
                                                             VK_INDEX_TYPE_UINT16);
        check(a != b && handle_id(&x) == 1 && handle_id(&y) == 2, "handles are numbered as first seen");
        handle_ids.clear();
        const uint64_t b2 = call_hash<I_vkCmdBindIndexBuffer>(static_cast<VkCommandBuffer>(nullptr), by, VkDeviceSize{0},
                                                              VK_INDEX_TYPE_UINT16);
        check(b2 == a, "another handle first seen in the same place hashes the same (two runs' numbering)");
        int cb1 = 0, cb2 = 0;
        const uint64_t d1 = call_hash<I_vkCmdDraw>(reinterpret_cast<VkCommandBuffer>(&cb1), 3u, 1u, 0u, 0u);
        const uint64_t d2 = call_hash<I_vkCmdDraw>(reinterpret_cast<VkCommandBuffer>(&cb2), 3u, 1u, 0u, 0u);
        const uint64_t d3 = call_hash<I_vkCmdDraw>(reinterpret_cast<VkCommandBuffer>(&cb1), 4u, 1u, 0u, 0u);
        check(d1 == d2 && d1 != d3, "a draw's hash: its numbers, not its command buffer");
        const uint32_t pa[2] = {1, 2}, pb[2] = {1, 3};
        const uint64_t p1 = call_hash<I_vkCmdPushConstants>(static_cast<VkCommandBuffer>(nullptr),
                                                            static_cast<VkPipelineLayout>(nullptr),
                                                            VkShaderStageFlags{1}, 0u, 8u, static_cast<const void*>(pa));
        const uint64_t p2 = call_hash<I_vkCmdPushConstants>(static_cast<VkCommandBuffer>(nullptr),
                                                            static_cast<VkPipelineLayout>(nullptr),
                                                            VkShaderStageFlags{1}, 0u, 8u, static_cast<const void*>(pb));
        check(p1 != p2, "pushed constants' bytes are in the hash");
        handle_ids.clear();
        VkDescriptorBufferInfo bi{bx, 0, 256}, bj{bx, 256, 256};
        VkWriteDescriptorSet wa{}, wb{};
        wa.sType = wb.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
        wa.descriptorCount = wb.descriptorCount = 1;
        wa.descriptorType = wb.descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
        wa.pBufferInfo = &bi, wb.pBufferInfo = &bj;
        uint64_t ha = kFnvStart, hb = kFnvStart;
        write_hash(ha, wa), write_hash(hb, wb);
        check(ha != hb, "a descriptor write's buffer range is in the hash");
        {   // (data by pointer: a barrier's masks and an attachment's ops are in the hash; where they lie, and a clear
            // value the pass does not clear with, are not)
            int img = 0;
            VkImageMemoryBarrier2 ib{};
            ib.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
            ib.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
            ib.dstStageMask = VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;
            ib.srcAccessMask = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT, ib.dstAccessMask = VK_ACCESS_2_SHADER_READ_BIT;
            ib.image = reinterpret_cast<VkImage>(&img), ib.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkImageMemoryBarrier2 ib2 = ib;
            VkDependencyInfo di{}, di2{};
            di.sType = di2.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
            di.imageMemoryBarrierCount = di2.imageMemoryBarrierCount = 1;
            di.pImageMemoryBarriers = &ib, di2.pImageMemoryBarriers = &ib2;
            const VkCommandBuffer nc = nullptr;
            auto barrier = [&](const VkDependencyInfo* d) {
                handle_ids.clear();
                return call_hash<I_vkCmdPipelineBarrier2>(nc, d);
            };
            const uint64_t b1 = barrier(&di), b2 = barrier(&di2);
            ib2.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
            const uint64_t b3 = barrier(&di2);
            check(b1 == b2 && b1 != b3, "a barrier's access masks are in the hash (another mask: another hash), not where it lies");
            VkRenderingAttachmentInfo ca{};
            ca.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
            ca.imageView = reinterpret_cast<VkImageView>(&img), ca.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
            ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
            VkRenderingInfo ri{};
            ri.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
            ri.renderArea = {{0, 0}, {256, 256}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
            auto pass = [&] {
                handle_ids.clear();
                return call_hash<I_vkCmdBeginRendering>(nc, static_cast<const VkRenderingInfo*>(&ri));
            };
            const uint64_t r1 = pass();
            ca.clearValue.color.float32[0] = 1;   // (not read: the attachment is loaded)
            const uint64_t r2 = pass();
            ca.storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
            const uint64_t r3 = pass();
            check(r1 == r2 && r1 != r3, "a pass's attachment ops are in the hash, its clear value only when it clears");
            ca.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
            const uint64_t r4 = pass();
            ca.clearValue.color.float32[0] = 0.5f;
            const uint64_t r5 = pass();
            VkRenderingAttachmentInfo da = ca;
            da.imageLayout = VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL, da.clearValue.depthStencil = {1.0f, 0};
            ri.pDepthAttachment = &da;
            const uint64_t r6 = pass();
            da.clearValue.depthStencil.stencil = 7;   // (not read: a depth attachment)
            const uint64_t r7 = pass();
            da.clearValue.depthStencil.depth = 0.5f;
            const uint64_t r8 = pass();
            check(r4 != r5 && r6 == r7 && r7 != r8,
                  "a clearing pass's clear value is in the hash, a depth attachment's depth value too, its stencil value not");
        }
        {   // (the calls' order: their buffers' at the submit, whichever was recorded first)
            kinds.assign(I_COUNT, Kind{});
            using Draw = Wrap<I_vkCmdDraw, PFN_vkCmdDraw>;
            Draw::real = reinterpret_cast<PFN_vkVoidFunction>(&nop_draw);
            real_begin = nop_begin, real_submit2 = nop_submit2;
            const auto c1 = reinterpret_cast<VkCommandBuffer>(&cb1), c2 = reinterpret_cast<VkCommandBuffer>(&cb2);
            auto submit = [](std::initializer_list<VkCommandBuffer> cbs) {
                std::vector<VkCommandBufferSubmitInfo> ci;
                for (VkCommandBuffer c : cbs) ci.push_back({VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, nullptr, c, 0});
                VkSubmitInfo2 si{VK_STRUCTURE_TYPE_SUBMIT_INFO_2};
                si.commandBufferInfoCount = static_cast<uint32_t>(ci.size()), si.pCommandBufferInfos = ci.data();
                census_submit2(VK_NULL_HANDLE, 1, &si, VK_NULL_HANDLE);
            };
            census_on = true, census_sets = true;
            stream_hash = kFnvStart;
            census_begin(c1, nullptr);
            for (uint32_t v : {3u, 4u, 5u}) Draw::fn(c1, v, 1, 0, 0);
            submit({c1});
            const uint64_t serial = stream_hash;
            stream_hash = kFnvStart;   // (the last draw recorded first, into a buffer of its own: a helper thread's)
            census_begin(c1, nullptr), census_begin(c2, nullptr);
            Draw::fn(c2, 5, 1, 0, 0);
            Draw::fn(c1, 3, 1, 0, 0), Draw::fn(c1, 4, 1, 0, 0);
            submit({c1, c2});
            const uint64_t split = stream_hash;
            stream_hash = kFnvStart;
            submit({c2, c1});
            check(split == serial && stream_hash != serial,
                  "the calls' order is their buffers' at the submit, whichever thread recorded them first");
            // (handles: numbered as submitted. The later part recorded first, its pipeline seen first there)
            using Bind = Wrap<I_vkCmdBindPipeline, PFN_vkCmdBindPipeline>;
            Bind::real = reinterpret_cast<PFN_vkVoidFunction>(&nop_bind_pipeline);
            int q1 = 0, q2 = 0;
            const auto p1 = reinterpret_cast<VkPipeline>(&q1), p2 = reinterpret_cast<VkPipeline>(&q2);
            const VkPipelineBindPoint g = VK_PIPELINE_BIND_POINT_GRAPHICS;
            auto run = [&](auto record, std::initializer_list<VkCommandBuffer> order) {
                kinds.assign(I_COUNT, Kind{}), submit_ids.clear(), stream_hash = kFnvStart;
                record();
                submit(order);
                return std::array<uint64_t, 3>{stream_hash, kinds[I_vkCmdBindPipeline].hash, kinds[I_vkCmdBindPipeline].count};
            };
            const auto one = run([&] {
                census_begin(c1, nullptr);
                Bind::fn(c1, g, p1), Draw::fn(c1, 3, 1, 0, 0), Bind::fn(c1, g, p2), Draw::fn(c1, 4, 1, 0, 0);
            }, {c1});
            const auto two = run([&] {
                census_begin(c1, nullptr), census_begin(c2, nullptr);
                Bind::fn(c2, g, p2), Draw::fn(c2, 4, 1, 0, 0);
                Bind::fn(c1, g, p1), Draw::fn(c1, 3, 1, 0, 0);
            }, {c1, c2});
            const auto same = run([&] {
                census_begin(c1, nullptr);
                Bind::fn(c1, g, p1), Draw::fn(c1, 3, 1, 0, 0), Bind::fn(c1, g, p1), Draw::fn(c1, 4, 1, 0, 0);
            }, {c1});
            real_submit2 = refused_submit2;
            const auto refused = run([&] {}, {c1});
            real_submit2 = nop_submit2;
            // (descriptor sets: sets S and T written with two ranges of one buffer; binding S then T must differ from T
            // then S, and the same writes into sets of other handles, as a pool reset gives out, hash the same)
            using Update = Wrap<I_vkUpdateDescriptorSets, PFN_vkUpdateDescriptorSets>;
            using BindSets = Wrap<I_vkCmdBindDescriptorSets, PFN_vkCmdBindDescriptorSets>;
            Update::real = reinterpret_cast<PFN_vkVoidFunction>(&nop_update_sets);
            BindSets::real = reinterpret_cast<PFN_vkVoidFunction>(&nop_bind_sets);
            int setv[4] = {}, bufv = 0;
            const auto set_at = [&](int k) { return reinterpret_cast<VkDescriptorSet>(&setv[k]); };
            const auto sets_run = [&](int s, int t, bool s_first) {
                set_content.clear();
                const VkBuffer b = reinterpret_cast<VkBuffer>(&bufv);
                const VkDescriptorBufferInfo r0{b, 0, 256}, r1{b, 256, 256};
                VkWriteDescriptorSet wr[2] = {};
                for (VkWriteDescriptorSet& x : wr)
                    x.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, x.descriptorCount = 1,
                    x.descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
                wr[0].dstSet = set_at(s), wr[0].pBufferInfo = &r0, wr[1].dstSet = set_at(t), wr[1].pBufferInfo = &r1;
                return run([&] {
                    census_begin(c1, nullptr);
                    Update::fn(nullptr, 2, wr, 0, nullptr);
                    for (const int k : {s_first ? s : t, s_first ? t : s}) {
                        const VkDescriptorSet x = set_at(k);
                        BindSets::fn(c1, g, nullptr, 0, 1, &x, 0, nullptr), Draw::fn(c1, 3, 1, 0, 0);
                    }
                }, {c1});
            };
            const auto st = sets_run(0, 1, true), ts = sets_run(0, 1, false), moved = sets_run(2, 3, true);
            check(st[0] != ts[0] && st[0] == moved[0],
                  "a bound set is what was written to it: S then T is not T then S, and other handles written alike hash the same");
            // (a set given out again by an allocation is as new: S written, given out again, written again and bound
            // hashes as S written once; and a set written before the measured frames is kept, not counted)
            real_allocate_sets = nop_allocate_sets, g_nop_set = set_at(0);
            const auto given_again = [&](bool again) {
                set_content.clear();
                const VkBuffer b = reinterpret_cast<VkBuffer>(&bufv);
                const VkDescriptorBufferInfo r0{b, 0, 256}, r1{b, 256, 256};
                VkWriteDescriptorSet x{};
                x.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, x.descriptorCount = 1;
                x.descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, x.dstSet = set_at(0);
                return run([&] {
                    census_begin(c1, nullptr);
                    if (again) {
                        VkDescriptorSetAllocateInfo ai{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
                        ai.descriptorSetCount = 1;
                        VkDescriptorSet got = VK_NULL_HANDLE;
                        x.pBufferInfo = &r1;
                        Update::fn(nullptr, 1, &x, 0, nullptr);
                        census_allocate_sets(nullptr, &ai, &got);
                    }
                    x.pBufferInfo = &r0;
                    Update::fn(nullptr, 1, &x, 0, nullptr);
                    const VkDescriptorSet s0 = set_at(0);
                    BindSets::fn(c1, g, nullptr, 0, 1, &s0, 0, nullptr), Draw::fn(c1, 3, 1, 0, 0);
                }, {c1});
            };
            check(given_again(true)[0] == given_again(false)[0],
                  "a set given out again by an allocation is as new: its earlier writes are not in its hash");
            {
                set_content.clear();
                const uint64_t counted = kinds[I_vkUpdateDescriptorSets].count;
                const VkDescriptorBufferInfo r0{reinterpret_cast<VkBuffer>(&bufv), 0, 256};
                VkWriteDescriptorSet x{};
                x.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, x.descriptorCount = 1;
                x.descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, x.dstSet = set_at(1), x.pBufferInfo = &r0;
                census_on = false;   // (the warm-up: census_sets alone)
                Update::fn(nullptr, 1, &x, 0, nullptr);
                census_on = true;
                check(set_content.count(set_at(1)) == 1 && kinds[I_vkUpdateDescriptorSets].count == counted,
                      "a set written in the warm-up is kept for its binds, and not counted");
            }
            set_content.clear();
            census_on = false, census_sets = false;
            check(refused == std::array<uint64_t, 3>{kFnvStart, 0, 0}, "a submit the driver refuses folds and counts nothing");
            check(one == two && one[0] != same[0] && one[1] != same[1] && one[2] == 2,
                  "handles are numbered as submitted: a part recorded first, its pipeline seen first, hashes as the serial path");
            kinds.clear(), cb_calls.clear(), submit_ids.clear(), stream_hash = 0;
        }
    }
    std::printf("%s\n", failures ? "selftest FAILED" : "selftest passed");
    return failures ? 1 : 0;
}

}  // namespace

int main(int argc, char** argv) {
    Options o;
    for (int i = 1; i < argc; i++) {
        const std::string a = argv[i];
        auto next = [&]() -> const char* {
            if (i + 1 >= argc) die("%s needs a value", a.c_str());
            return argv[++i];
        };
        if (a == "--dll") o.dll = next(), o.dll_arg = i;
        else if (a == "--scene") o.scene = next();
        else if (a == "--draws") o.draws = std::atoi(next());
        else if (a == "--dispatches") o.dispatches = std::atoi(next());
        else if (a == "--programs") o.programs = std::atoi(next());
        else if (a == "--textures") o.textures = std::atoi(next());
        else if (a == "--ubos") o.ubos = std::atoi(next());
        else if (a == "--change-every") o.change_every = std::atoi(next());
        else if (a == "--frames") o.frames = std::atoi(next());
        else if (a == "--warmup") o.warmup = std::atoi(next());
        else if (a == "--geom-mb") o.geom_mb = std::atoi(next());
        else if (a == "--census") o.census = true;
        else if (a == "--arrays") o.indexed = false;
        else if (a == "--selftest") o.selftest = true;
        else die("unknown option %s", a.c_str());
    }
    if (o.scene != "draws" && o.scene != "dispatches" && o.scene != "mixed") die("--scene is draws, dispatches or mixed");
    if (o.textures < 0 || o.textures > 32 || o.ubos < 0 || o.ubos > 14 || o.programs < 1 || o.frames < 1 ||
        o.draws < 0 || o.dispatches < 0 || o.warmup < 0 || o.geom_mb < 0 || o.geom_mb > (kMaxPools - 1) * 64)
        die("--textures 0..32, --ubos 0..14, --programs 1 or more, --frames 1 or more, --geom-mb 0..%d",
            (kMaxPools - 1) * 64);
    if (o.geom_mb && o.draws > o.geom_mb * 2048)
        die("--geom-mb %d holds %d draws' places (512 bytes each): fewer draws or more MB", o.geom_mb, o.geom_mb * 2048);
    guest_init();
    add_pools(1 + (o.geom_mb + 63) / 64);
    kinds.resize(I_COUNT);
    {
        int k = 0;
#define VKX_NAME(f) kinds[k++].name = #f;
        VKX_DEVICE(VKX_NAME) VKX_DEVICE2(VKX_NAME) VKX_DEVICE3(VKX_NAME)
#undef VKX_NAME
    }
    if (o.selftest) return selftest();
    if (o.dll.empty()) die("--dll <longshot_vk.dll> (or --selftest)");

    set_default_env("RX_VK_ASYNC", "0");
    set_default_env("RX_VK_RECORDER", "0");
    set_default_env("RX_VK_PRECOMPILE", "0");
    set_default_env("RX_VK_FRAMEGEN", "0");
    g_async = std::strcmp(std::getenv("RX_VK_ASYNC"), "0") != 0;
    g_census = o.census;
    g_log = std::fopen("replay_bench.log", "w");

    static MkwVkHost host{};
    host.version = MKWVK_API_VERSION;
    host.log = h_log, host.guest_base = h_guest_base, host.guest_size = h_guest_size, host.gpu_ptr = h_gpu_ptr;
    host.gpu_guest = h_gpu_guest, host.gpu_read = h_gpu_read, host.gpu_write = h_gpu_write;
    host.collect_written = h_collect_written, host.free_pages = h_free_pages, host.mark_written = h_mark_written;
    host.mark_older = h_mark_older;
    host.ticks = h_ticks, host.now_ns = h_now_ns;
    host.tex_level_offset = nvn_tex_level_offset, host.fmt_bpb = nvn_fmt_bpb, host.tex_level_tiles = nvn_tex_level_tiles;
    host.tex_linear_stride = nvn_tex_linear_stride, host.depth_minus_w = h_depth_minus_w;
    host.gpu_pools = h_gpu_pools, host.maps_generation = h_generation, host.vmap_generation = h_generation;
    host.collect_written_in = h_collect_written_in;
    host.page_written = h_page_written;
    host.vulkan_loader_proc = h_vulkan_loader_proc;

#ifdef _WIN32
    int wargc = 0;
    LPWSTR* wargv = CommandLineToArgvW(GetCommandLineW(), &wargc);   // (a path outside the ANSI code page loads too)
    HMODULE m = wargv && o.dll_arg > 0 && o.dll_arg < wargc ? LoadLibraryW(wargv[o.dll_arg]) : nullptr;
    if (!m) die("%s did not load (%lu)", o.dll.c_str(), GetLastError());
    auto init = reinterpret_cast<mkwvk_init_fn>(reinterpret_cast<void*>(GetProcAddress(m, "mkwvk_init")));
#else
    void* m = dlopen(o.dll.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!m) die("%s did not load (%s)", o.dll.c_str(), dlerror());
    auto init = reinterpret_cast<mkwvk_init_fn>(dlsym(m, "mkwvk_init"));
#endif
    if (!init) die("%s has no mkwvk_init", o.dll.c_str());
    const MkwVkRenderer* r = init(&host);
    if (!r) die("mkwvk_init returned NULL (replay_bench.log says why)");
    if (r->version != MKWVK_API_VERSION) die("renderer API %08x, this bench %08x: build both from one checkout's gpu/vk/vk_api.h", r->version, MKWVK_API_VERSION);
    if (!r->start(nullptr)) die("the renderer did not start (replay_bench.log says why)");

    census_sets = o.census;
    const World w = make_world(o, r);
    const Scene scene = make_scene(o, w, o.scene), empty = make_scene(o, w, "empty");
    for (int i = 0; i < o.warmup; i++) run_frame(r, w, scene), run_frame(r, w, empty);
    std::vector<double> t_scene, t_empty;
    const char* fine_env = std::getenv("RX_VK_PROF_FINE");
    g_keep_fine = fine_env && std::strcmp(fine_env, "0") != 0;
    census_on = o.census;
    for (int i = 0; i < o.frames; i++) {   // (alternated: what drifts, drifts in both; a scene frame last, read back)
        t_empty.push_back(run_frame(r, w, empty));
        t_scene.push_back(run_frame(r, w, scene));
    }
    {   // (a submit still folding as its frame completes, RX_VK_ASYNC=1, finishes first)
        const std::lock_guard<std::mutex> lock(census_mu);
        census_on = false, census_sets = false;
    }
    g_keep_fine = false;
    uint64_t recorded = 0;
    for (const Kind& k : kinds) recorded += k.count;
    if (o.census && !recorded)   // (Linux: the renderer opens libvulkan.so.1 itself, past vulkan_loader_proc)
        die("the census saw no Vulkan command: this renderer does not load Vulkan through the host here");
    const uint64_t pixels = o.census ? readback_hash(r, w) : 0;
    uint64_t storage = kFnvStart;   // (the storage buffers' first words: each one's last dispatch's, written back)
    if (o.census) {
        for (uint64_t a : w.ssbos) {
            r->wait_writebacks_reading(gp<uint8_t>(a), 16);
            mix(storage, gp<uint8_t>(a), 16);
        }
        if (scene.dispatches && std::all_of(w.ssbos.begin(), w.ssbos.end(), [](uint64_t a) { return gp<uint32_t>(a)[1] == 0; }))
            die("the dispatches' results did not come back to guest memory (a write-back switch off?)");
    }
    const Stats s = stats_of(t_scene), e = stats_of(t_empty);
    const int64_t work = scene.draws + scene.dispatches;
    const double us_each = work ? (s.median - e.median) * 1000.0 / static_cast<double>(work) : 0;
    // (the fastest frames: what the replay costs with the least interference; steadier from run to run than the medians)
    const double us_each_min = work ? (s.min - e.min) * 1000.0 / static_cast<double>(work) : 0;

    std::printf("{\"dll\": ");
    json_string(o.dll);
    std::printf(", \"api\": %u, \"scene\": \"%s\", \"draws\": %lld, \"dispatches\": %lld, \"programs\": %d, "
                "\"textures\": %d, \"ubos\": %d, \"change_every\": %d, \"indexed\": %d, \"geom_mb\": %d, \"frames\": %d, "
                "\"async\": %d,\n",
                r->version, o.scene.c_str(), (long long)scene.draws, (long long)scene.dispatches, o.programs, o.textures,
                o.ubos, o.change_every, o.indexed ? 1 : 0, o.geom_mb, o.frames, g_async ? 1 : 0);
    std::printf(" \"scene_ms\": {\"median\": %.4f, \"min\": %.4f, \"p90\": %.4f}, \"empty_ms\": {\"median\": %.4f, "
                "\"min\": %.4f, \"p90\": %.4f}, \"us_each\": %.4f, \"us_each_min\": %.4f, \"validation_errors\": %d",
                s.median, s.min, s.p90, e.median, e.min, e.p90, us_each, us_each_min, g_errors.load());
    if (o.census) {
        std::printf(",\n \"pixels\": \"%016llx\", \"storage\": \"%016llx\", \"stream\": \"%016llx\", \"census\": {",
                    (unsigned long long)pixels, (unsigned long long)storage, (unsigned long long)stream_hash);
        bool first = true;
        for (const Kind& k : kinds)
            if (k.count) {
                std::printf("%s\n  \"%s\": [%llu, \"%016llx\"]", first ? "" : ",", k.name, (unsigned long long)k.count,
                            (unsigned long long)k.hash);
                first = false;
            }
        std::printf("}");
    }
    const std::lock_guard<std::mutex> log_lock(g_log_mu);   // (held to the end: the process exits under it)
    if (!g_fine.empty()) {
        std::printf(",\n \"fine\": [");
        for (size_t i = 0; i < g_fine.size(); i++) {
            if (i) std::printf(", ");
            json_string(g_fine[i]);
        }
        std::printf("]");
    }
    std::printf("}\n");
    std::fflush(stdout);
    if (g_log) std::fclose(g_log);
    std::_Exit(0);   // (the renderer's threads are left as a game's close leaves them: the process ends here)
}
