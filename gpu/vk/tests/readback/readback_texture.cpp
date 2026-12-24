// The texture read-back (vk_texture.cpp) after a wait that timed out or a device lost: nothing the GPU still runs is reset,
// resubmitted, evicted without its texels or freed (and the image a timed-out copy reads stays until the GPU is past
// it); a pool whose command buffer failed is made again, not used half made. Stub Vulkan, the real code.
#include "check.h"
#include <vulkan/vulkan_core.h>
#include "std_all.h"
#include "gpu/vk/sieve_evict.h"
#include "gpu/vk/evict_reason.h"

typedef struct VmaAllocation_T* VmaAllocation;
static int objs[8];
template <class T> static T obj(int i) { return reinterpret_cast<T>(&objs[i]); }
struct Dev { VkDevice device = obj<VkDevice>(0); VkQueue queue = obj<VkQueue>(1); uint32_t queue_family = 0; std::mutex present_mu; } dev;
// (the GPU: a submission is pending until gpu_done, its fence signaled then. lost: the device is lost)
static bool pending, fence_signaled, gpu_finishes = true, lost, alloc_fails;
static int violations, long_waits, calls_after_lost, pools_made;
static void gpu_done() { if (pending) pending = false, fence_signaled = true; }
static void call(bool rule = false) { calls_after_lost += lost, violations += rule && pending && !lost; }
VkResult vkCreateCommandPool(VkDevice, const VkCommandPoolCreateInfo*, const VkAllocationCallbacks*, VkCommandPool* p) {
    pools_made++, *p = obj<VkCommandPool>(2);
    return VK_SUCCESS;
}
VkResult vkAllocateCommandBuffers(VkDevice, const VkCommandBufferAllocateInfo*, VkCommandBuffer* c) {
    *c = alloc_fails ? VK_NULL_HANDLE : obj<VkCommandBuffer>(3);
    return alloc_fails ? VK_ERROR_OUT_OF_HOST_MEMORY : VK_SUCCESS;
}
VkResult vkCreateFence(VkDevice, const VkFenceCreateInfo*, const VkAllocationCallbacks*, VkFence* f) { *f = obj<VkFence>(4); return VK_SUCCESS; }
void vkDestroyCommandPool(VkDevice, VkCommandPool, const VkAllocationCallbacks*) {}
VkResult vkResetCommandPool(VkDevice, VkCommandPool, VkCommandPoolResetFlags) { call(true); return VK_SUCCESS; }
VkResult vkBeginCommandBuffer(VkCommandBuffer c, const VkCommandBufferBeginInfo*) { call(); return c ? VK_SUCCESS : VK_ERROR_UNKNOWN; }
void vkCmdPipelineBarrier2(VkCommandBuffer, const VkDependencyInfo*) {}
VkResult vkEndCommandBuffer(VkCommandBuffer) { return VK_SUCCESS; }
VkResult vkResetFences(VkDevice, uint32_t, const VkFence*) { call(true), fence_signaled = false; return VK_SUCCESS; }
VkResult vkQueueSubmit2(VkQueue, uint32_t, const VkSubmitInfo2*, VkFence) { call(true), pending = true; return VK_SUCCESS; }
VkResult vkWaitForFences(VkDevice, uint32_t, const VkFence*, VkBool32, uint64_t timeout) {
    call(), long_waits += timeout != 0;
    if (lost) return VK_ERROR_DEVICE_LOST;
    if (gpu_finishes) gpu_done();
    return fence_signaled ? VK_SUCCESS : VK_TIMEOUT;
}
static void queue_flush_locked() {}
static bool memory_sparse_wait(VkSemaphoreSubmitInfo*) { return false; }

struct LevelGeo {};
struct Texture {
    VkImage image = obj<VkImage>(5);
    VmaAllocation allocation = obj<VmaAllocation>(6);
    uint64_t gpu = 0x100000, guest_size = 4096, bytes = 1 << 20, pad = 0, last_frame = 0, last_value = 0, pool_key = 0, live_key = 0,
             sparse_tl = 0;
    uint32_t id = 7, width = 64, height = 64, depth = 1, layers = 1;
    int nvn_format = 0x25;
    bool gpu_written = true, released = false, uploaded = true;
    std::atomic<uint8_t> sieve_visited{0};
    std::vector<VkDeviceMemory> sparse_chunks;
    std::unordered_map<uint64_t, VkImageView> views;
    struct BlockAttachment { VkImage image; VmaAllocation allocation; int format; uint32_t level; };
    std::vector<BlockAttachment> block_attachments;
};
static uint64_t rec_value = 10, frame_no = 1000, destroy_gen = 1, total_bytes = 1 << 20;
static void logf(const char*, ...) {}
static void full_barrier(VkCommandBuffer, const char* = nullptr) {}
static std::set<const void*> destroyed, written;   // (textures evicted, or images freed or pooled; textures written back)

namespace rec { inline uint64_t ring_mark() { return UINT64_MAX; } }
namespace {
#include "cut/rb_dead.inc"
;
std::deque<Dead> dead;
#include "cut/rb_state.inc"
struct WrittenBack {};
enum class FlushFor { Eviction, Read };
#include "cut/rb_flush.inc"
;
bool flush_record(Flush& f, VkCommandBuffer = VK_NULL_HANDLE) { f.buf = obj<VkBuffer>(7); return f.ok = true; }
bool flush_finish(Flush& f, bool gpu_ok, FlushFor, WrittenBack&) {
    if (f.ok && gpu_ok) written.insert(f.t);
    f.buf = VK_NULL_HANDLE;
    return f.ok && gpu_ok;
}
void evict_destroyed(Texture& t) { destroyed.insert(&t); }   // (the eviction's destroy_later, in rb_evict_tail)
void memory_sparse_done(uint64_t) {}
uint64_t pool_cap() { return 256ull << 20; }
void destroy_image_later(VkImage i, VmaAllocation, std::vector<VkImageView>, VkBuffer, VmaAllocation, std::vector<VkDeviceMemory>, uint64_t = UINT64_MAX) {
    if (i) destroyed.insert(i);
}
std::atomic<uint64_t> dead_pooled_n{0};
struct { bool in_pass = false; } compact;
void pool_put(Dead& d) { destroyed.insert(d.image); }
std::mutex pool_mu;
void pool_live_add(uint64_t, int) {}
#include "cut/rb_gone.inc"
#include "cut/rb_destroy_later.inc"
void dead_list(uint64_t completed) {
#include "cut/rb_dead_loop.inc"
}
#include "cut/rb_flush_textures.inc"
}

static void reset() {
    rb_pool = VK_NULL_HANDLE, rb_pending = rb_lost = false;
    pending = fence_signaled = lost = alloc_fails = false, gpu_finishes = true;
    violations = long_waits = calls_after_lost = pools_made = 0;
    destroyed.clear(), written.clear(), dead.clear();
}

// ---- texture_frame's eviction, from its write-backs to the textures' removal (RX_VK_EVICT_WRITEBACK_WAIT=1's path) ----
static const bool sweep = false;
static const uint64_t min_unused = 60;
static bool evict_writeback_wait() { return true; }
static bool retire_room(const Texture&) { return true; }
static bool retire_record(Texture*, VkCommandBuffer&) { return false; }
static void host_read_barrier(VkCommandBuffer) {}
static void watch_tex(const Texture*, const char*) {}
static bool remade_log_on() { return false; }
static uint64_t evicted_key(uint64_t gpu, uint32_t, uint32_t, uint32_t) { return gpu; }
struct Evicted { uint64_t frame; bool rendered; };
static std::mutex from_memory_mu, evicted_mu;
static std::unordered_map<uint64_t, uint64_t> evicted_from_memory;
static std::unordered_map<uint64_t, Evicted> evicted_at;
static std::unordered_map<const Texture*, uint64_t> remade;
static void forget_gpu(Texture*) {}
static std::map<uint64_t, std::unique_ptr<Texture>> textures;
static std::vector<Texture*> rendered_targets;
template <class Set> static void rendered_forget(const Set& gone) {
    std::erase_if(rendered_targets, [&](Texture* t) { return gone.count(t) != 0; });
}
static uint64_t n_dead, b_dead;
static void evict_pass(const std::vector<Texture*>& flush, const std::vector<Texture*>& other) {
#include "cut/rb_evict_struct.inc"
    std::vector<Evict> evict;
    for (Texture* t : flush) evict.push_back({t, true, false, false});
    for (Texture* t : other) evict.push_back({t, false, false, false});
    std::unordered_set<Texture*> gone;
    const uint64_t completed = 0;
#include "cut/rb_evict_tail.inc"
}
static std::vector<Texture*> make(int n) {
    static uint64_t next = 0x100000;
    std::vector<Texture*> v;
    for (int i = 0; i < n; i++, next += 0x10000) {
        auto t = std::make_unique<Texture>();
        t->gpu = next, t->id = (uint32_t)(next >> 12);
        v.push_back(t.get());
        textures[t->gpu] = std::move(t);
    }
    return v;
}
static bool kept(Texture* t) { return textures.count(t->gpu) && !destroyed.count(t); }
static int count(const std::vector<Texture*>& v, bool (*f)(Texture*)) { return (int)std::count_if(v.begin(), v.end(), f); }

TEST_CASE("a read-back after a timed-out one neither resets nor resubmits what the GPU still runs") {
    reset();
    CHECK(readback_begin());
    CHECK(readback_submit_wait());
    CHECK(readback_begin());
    gpu_finishes = false;
    REQUIRE_FALSE(readback_submit_wait());
    REQUIRE((pending && !fence_signaled));
    const bool began = readback_begin();
    if (began) readback_submit_wait();
    CHECK(violations == 0);
    CHECK_FALSE(began);
    gpu_finishes = true, gpu_done();
    CHECK(readback_begin());   // (the GPU past it: read-backs work again)
    CHECK(readback_submit_wait());
    CHECK(violations == 0);
}

TEST_CASE("a read-back pool whose command buffer failed is made again, not used half made") {
    reset();
    alloc_fails = true;
    CHECK_FALSE(readback_begin());
    alloc_fails = false;
    CHECK(readback_begin());
    CHECK(pools_made == 2);
}

TEST_CASE("an eviction pass whose first batch times out keeps the textures waiting for it") {
    reset();
    std::vector<Texture*> flush = make(70), other = make(3);   // (two batches, 64 and 6; and 3 that need no write-back)
    gpu_finishes = false;
    evict_pass(flush, other);
    REQUIRE((pending && !fence_signaled));
    CHECK(violations == 0);
    CHECK(count(flush, [](Texture* t) { return !kept(t); }) == 0);   // (not evicted with no copy of their texels)
    CHECK(count(flush, [](Texture* t) { return written.count(t) != 0; }) == 0);
    CHECK(count(other, kept) == 0);   // (the pass still frees VRAM)
    CHECK(long_waits <= 1);           // (5 s once at most, not once a batch)
    gpu_finishes = true, gpu_done();
    evict_pass(flush, {});
    CHECK(count(flush, [](Texture* t) { return written.count(t) != 0 && !kept(t); }) == 70);
    CHECK(violations == 0);
}

TEST_CASE("a lost device: read-backs fail at once and the eviction still evicts") {
    reset();
    std::vector<Texture*> flush = make(70), other = make(3);
    CHECK(readback_begin());
    lost = true;
    CHECK_FALSE(readback_submit_wait());
    const int waits = long_waits;
    calls_after_lost = 0;
    evict_pass(flush, other);
    CHECK(calls_after_lost == 0);
    CHECK(long_waits == waits);
    CHECK(count(flush, kept) + count(other, kept) == 0);
    CHECK_FALSE(readback_begin());
}
TEST_CASE("the image a timed-out read-back copies from waits until the GPU is past the copy") {
    for (const bool target : {false, true}) {   // (a render target's image goes to the pool, not destroyed)
        CAPTURE(target);
        reset();
        Texture t;
        t.pool_key = target ? 0x1235 : 0, t.last_value = 5, rec_value = 10;
        std::vector<Flush> batch;
        batch.push_back(Flush{&t, t.gpu, t.gpu + t.guest_size});
        gpu_finishes = false;
        WrittenBack back;
        flush_textures(batch, FlushFor::Eviction, back);
        REQUIRE_FALSE(batch[0].ok);
        const uint64_t gen = destroy_gen;
        destroy_later(t, 9);
        REQUIRE((destroy_gen != gen && !dead.empty()));
        rec_value = 11;
        dead_list(10);   // (the GPU past the recording before the read-back, not past the read-back)
        CHECK_FALSE(destroyed.count(t.image));
        dead_list(11);
        CHECK(destroyed.count(t.image));
    }
}
