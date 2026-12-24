// import_dma_buf and import_dma_buf_pieces (vk_memory.cpp, cut): a pool larger than a dma-buf may be is a sparse buffer, bound
// on the queue that can bind it. A driver may offer that on a queue family apart from graphics (RADV before Mesa 25.1): the
// import was refused there, and foliage in Kokiri Forest was lit every other frame (#2608).
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#include "check.h"
#include "std_all.h"
#include "gpu/vk/dma_buf_queue.h"

namespace fixture {
template<class T> static T handle(uintptr_t n) { return reinterpret_cast<T>(n); }
struct Lock {   // (a queue's lock, which knows whether it is held)
    bool held = false;
    void lock() { REQUIRE_FALSE(held); held = true; }
    void unlock() { REQUIRE(held); held = false; }
};
struct Pool {
    uint64_t lo = 0, hi = 0;
    VkBuffer buffer{}; VkDeviceMemory memory{}; VkDeviceAddress address = 0;
    std::vector<VkDeviceMemory> pieces;
};
static struct {
    VkDevice device{};
    uint32_t queue_family = 0;
    VkQueue queue{}, present_queue{}, dma_buf_sparse_queue{};
    bool dma_buf_import = true, sparse_buffers = false;
    VkDriverId driver_id = VK_DRIVER_ID_MESA_RADV;
    Lock present_mu, present_queue_mu;
} dev;
static struct Host { uint64_t guest_size() const { return 1ull << 40; } } host_value;
static Host* host = &host_value;
struct StartSettings { int32_t dmabuf_piece_mb = 0; };
static const StartSettings& settings_start() { static const StartSettings s; return s; }
static bool env_on(const char*) { return false; }
static void logf(const char*, ...) {}
static VkBufferUsageFlags pool_usage() { return VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT; }
static void radv_import_headroom(uint64_t) {}
static int dmabuf_failures, dmabuf_memfd = -2, dmabuf_dev = -1;
static uint64_t dmabuf_limit;
static bool vkGetMemoryFdPropertiesKHR = true;
constexpr int O_RDWR = 1, O_CLOEXEC = 2;
#undef RTLD_DEFAULT
static void* const RTLD_DEFAULT = nullptr;
static int memfd() { return 4; }
static void* dlsym(void*, const char*) { return reinterpret_cast<void*>(&memfd); }
static int open(const char*, int) { return 5; }
static FILE* fopen(const char*, const char*) { return nullptr; }   // (udmabuf's limit not told: 64 MB)

static uintptr_t next_id;
static int live_buffers, live_memories, flushes, waits;
static VkResult bind_answer;
struct Bind { VkQueue queue; std::vector<VkSparseMemoryBind> pieces; bool present_held, present_queue_held; int flushes_before; };
static std::vector<Bind> binds;
static void queue_flush_locked() { CHECK(dev.present_mu.held); flushes++; }
static VkResult vkCreateBuffer(VkDevice, const VkBufferCreateInfo*, const VkAllocationCallbacks*, VkBuffer* out) {
    live_buffers++, *out = handle<VkBuffer>(next_id++);
    return VK_SUCCESS;
}
static void vkGetBufferMemoryRequirements(VkDevice, VkBuffer, VkMemoryRequirements* r) { *r = {80ull << 20, 65536, 1}; }
static VkResult vkBindBufferMemory(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) { return VK_SUCCESS; }
static void destroy_import_buffer(VkBuffer) { live_buffers--; }
static void vkFreeMemory(VkDevice, VkDeviceMemory, const VkAllocationCallbacks*) { live_memories--; }
static VkDeviceMemory dma_buf_memory(uint64_t, uint64_t) { return live_memories++, handle<VkDeviceMemory>(next_id++); }
static VkDeviceAddress vkGetBufferDeviceAddress(VkDevice, const VkBufferDeviceAddressInfo*) { return 0x100000; }
static VkResult vkCreateFence(VkDevice, const VkFenceCreateInfo*, const VkAllocationCallbacks*, VkFence* f) { *f = handle<VkFence>(9); return VK_SUCCESS; }
static VkResult vkResetFences(VkDevice, uint32_t, const VkFence*) { return VK_SUCCESS; }
static VkResult vkWaitForFences(VkDevice, uint32_t, const VkFence* f, VkBool32, uint64_t) {
    CHECK(*f == handle<VkFence>(9));
    CHECK_FALSE(dev.present_mu.held);   // (no submit waits for the bind)
    waits++;
    return VK_SUCCESS;
}
static VkResult vkQueueBindSparse(VkQueue q, uint32_t n, const VkBindSparseInfo* si, VkFence f) {
    CHECK(n == 1);
    CHECK(f == handle<VkFence>(9));
    const VkSparseBufferMemoryBindInfo& b = si->pBufferBinds[0];
    binds.push_back({q, {b.pBinds, b.pBinds + b.bindCount}, dev.present_mu.held, dev.present_queue_mu.held, flushes});
    return bind_answer;
}
#include "cut/import_sparse_queue.inc"

static const VkQueue kGraphics = handle<VkQueue>(1), kPresents = handle<VkQueue>(2), kSparse = handle<VkQueue>(3);
/// An 80 MB pool, larger than one dma-buf (64 MB), imported with these queues
static bool import(VkQueue sparse, VkQueue presents, Pool& p) {
    next_id = 100, live_buffers = live_memories = flushes = waits = 0, binds.clear();
    dev.queue = kGraphics, dev.present_queue = presents, dev.dma_buf_sparse_queue = sparse, dev.sparse_buffers = sparse == kGraphics;
    const bool ok = import_dma_buf(0, 80ull << 20, p);
    CHECK_FALSE(dev.present_mu.held);
    CHECK_FALSE(dev.present_queue_mu.held);
    return ok;
}

TEST_CASE("a queue of its own that binds sparse memory imports a pool larger than a dma-buf") {
    bind_answer = VK_SUCCESS;
    Pool p;
    REQUIRE(import(kSparse, VK_NULL_HANDLE, p));
    REQUIRE(binds.size() == 1);
    CHECK(binds[0].queue == kSparse);
    CHECK(binds[0].present_held);   // (device_wait_idle_locked waits on every queue under it: none may be used meanwhile)
    CHECK(flushes == 0);            // (nothing the replay holds is this queue's)
    CHECK(waits == 1);
    REQUIRE(binds[0].pieces.size() == 2);
    CHECK(binds[0].pieces[0].size == 64ull << 20);
    CHECK(binds[0].pieces[1].resourceOffset == 64ull << 20);
    CHECK(binds[0].pieces[1].size == 16ull << 20);
    CHECK(p.pieces.size() == 1);
    CHECK(p.address == 0x100000);
}
TEST_CASE("the graphics queue binds after what the replay holds, as before") {
    bind_answer = VK_SUCCESS;
    Pool p;
    REQUIRE(import(kGraphics, kPresents, p));
    REQUIRE(binds.size() == 1);
    CHECK(binds[0].queue == kGraphics);
    CHECK(binds[0].present_held);
    CHECK_FALSE(binds[0].present_queue_held);
    CHECK(binds[0].flushes_before == 1);
}
TEST_CASE("the presents' queue binds under its own lock") {
    bind_answer = VK_SUCCESS;
    Pool p;
    REQUIRE(import(kPresents, kPresents, p));
    REQUIRE(binds.size() == 1);
    CHECK(binds[0].queue == kPresents);
    CHECK(binds[0].present_held);
    CHECK(binds[0].present_queue_held);
    CHECK(flushes == 0);
}
TEST_CASE("no queue that binds sparse memory: the pool is left to the host pointer, and nothing is made") {
    Pool p;
    CHECK_FALSE(import(VK_NULL_HANDLE, kPresents, p));
    CHECK(binds.empty());
    CHECK(live_buffers == 0);
    CHECK(live_memories == 0);
}
TEST_CASE("a refused bind leaves nothing behind") {
    bind_answer = VK_ERROR_OUT_OF_DEVICE_MEMORY;
    Pool p;
    CHECK_FALSE(import(kSparse, VK_NULL_HANDLE, p));
    CHECK(binds.size() == 1);
    CHECK(live_buffers == 0);
    CHECK(live_memories == 0);
    CHECK(p.buffer == VK_NULL_HANDLE);
}
/// create_device's part (vk_main.cpp, cut): the queues asked for, the device made with them, the queue that binds fetched.
/// A queue is its family + 1; one not asked for can't be fetched
static std::vector<uint32_t> asked;
static void vkGetDeviceQueue(VkDevice, uint32_t family, uint32_t index, VkQueue* out) {
    CHECK(index == 0);
    CHECK(std::count(asked.begin(), asked.end(), family) == 1);
    *out = handle<VkQueue>(family + 1);
}
static void make_device(std::vector<VkQueueFlags> flags, uint32_t compute_family, bool sparse_feature, bool dma_buf_import) {
    using mkwvk::dma_buf_sparse_family;
    std::vector<VkQueueFamilyProperties> families;
    for (const VkQueueFlags x : flags) families.push_back({x, 1, 0, {1, 1, 1}});
    const uint32_t n = (uint32_t)families.size();
    struct { VkPhysicalDeviceFeatures features{}; } f;
    f.features.sparseBinding = sparse_feature;
    dev.dma_buf_import = dma_buf_import;
    dev.dma_buf_sparse_queue = handle<VkQueue>(0xdead);   // (an earlier device's: never kept)
    asked = {dev.queue_family};
    if (compute_family != UINT32_MAX) asked.push_back(compute_family);
    const auto queues = [](uint32_t family, uint32_t) { if (!std::count(asked.begin(), asked.end(), family)) asked.push_back(family); };
#include "cut/import_sparse_queue_ask.inc"
#include "cut/import_sparse_queue_fetch.inc"
}
TEST_CASE("the device is made with the queue that binds, and imports use it") {
    constexpr VkQueueFlags G = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT, C = VK_QUEUE_COMPUTE_BIT, S = VK_QUEUE_SPARSE_BINDING_BIT;
    bind_answer = VK_SUCCESS;
    Pool p;
    make_device({G, C, S}, UINT32_MAX, true, true);   // (RADV before Mesa 25.1)
    CHECK(asked == std::vector<uint32_t>{0, 2});
    CHECK(dev.dma_buf_sparse_queue == kSparse);
    REQUIRE(import(dev.dma_buf_sparse_queue, VK_NULL_HANDLE, p));
    CHECK(binds[0].queue == kSparse);
    make_device({G | S, C | S, S}, UINT32_MAX, true, true);   // (graphics binds: no other queue asked for)
    CHECK(asked == std::vector<uint32_t>{0});
    CHECK(dev.dma_buf_sparse_queue == kGraphics);
    make_device({G, C | S, 0}, 1, true, true);   // (only the presents' family binds)
    CHECK(asked == std::vector<uint32_t>{0, 1});
    CHECK(dev.dma_buf_sparse_queue == kPresents);
    for (const bool feature : {false, true}) {   // (no sparse feature, or no dma-buf imports: none)
        make_device({G, C, S}, UINT32_MAX, feature, !feature);
        CHECK(asked == std::vector<uint32_t>{0});
        CHECK(dev.dma_buf_sparse_queue == VK_NULL_HANDLE);
    }
    dev.dma_buf_import = true;
}
TEST_CASE("the family that binds: graphics first, then one of its own, the presents' last") {
    constexpr VkQueueFlags G = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT, C = VK_QUEUE_COMPUTE_BIT, S = VK_QUEUE_SPARSE_BINDING_BIT;
    constexpr uint32_t none = UINT32_MAX;
    struct Case { const char* what; VkQueueFlags flags[3]; uint32_t counts[3], presents, want; };
    const Case cases[] = {
        {"RADV from Mesa 25.1, NVIDIA: graphics binds", {G | S, C | S, S}, {1, 4, 1}, none, 0},
        {"graphics binds, a presents' queue too", {G | S, C | S, S}, {1, 4, 1}, 1, 0},
        {"RADV before Mesa 25.1: a family for binds alone", {G, C, S}, {1, 4, 1}, none, 2},
        {"the presents' family is passed over", {G, C | S, S}, {1, 4, 1}, 1, 2},
        {"the presents' family is the only one", {G, C | S, 0}, {1, 4, 1}, 1, 1},
        {"a family with no queue", {G, C, S}, {1, 4, 0}, none, none},
        {"no family binds", {G, C, 0}, {1, 4, 1}, 1, none},
    };
    for (const Case& c : cases) {
        CAPTURE(c.what);
        VkQueueFamilyProperties families[3]{};
        for (int i = 0; i < 3; i++) families[i].queueFlags = c.flags[i], families[i].queueCount = c.counts[i];
        CHECK(mkwvk::dma_buf_sparse_family(families, 3, 0, c.presents) == c.want);
    }
}
}   // namespace fixture
