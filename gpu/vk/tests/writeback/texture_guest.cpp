// A texture's write-back into guest memory (vk_texture.cpp flush_finish) while the game uses that memory: the game's bytes stay,
// every other texel arrives. The game gives a drawn picture's memory to a heap, the eviction's write-back comes milliseconds
// later, and its texels lay over the heap's list (SceneLowPriority's crash at an autosave, issue 4458). The real write-back and
// swizzle and the memory side that decides page by page (vk_memory.cpp memory_publish), over a model of guest memory, its write
// marks, its stamps and the captures not taken yet. No threads: the game's
// stores run at the write-back's own calls to the host, where a thread paused for any time would meet them.
#include "check.h"
#include <vulkan/vulkan_core.h>
#include "std_all.h"
#include <bit>
#include <utility>
#include "gpu/vk/drawn_writeback.h"
#include "gpu/vk/guarded_write.h"
#include "gpu/vk/tex_move.h"
#include "gpu/vk/texdecode/texdecode.h"
namespace texdecode = mkwvk::texdecode;
typedef struct VmaAllocation_T* VmaAllocation;

constexpr uint64_t kPage = 4096, kLo = 0x10000000, kSize = 6ull << 20, kVirtual = 1ull << 40, kVPage = 0x10000;
alignas(4096) static uint8_t guest[kSize];
// (the soft write watch, until a collection or a capture's scan: 1 a store's mark; the 2 of one set again that may be older than
// a drawing, or is the replay's own)
static uint8_t marks[kSize / kPage];
static uint64_t stamps[kSize / kPage];      // (the generation a taken mark became)
static std::function<void()> on_read;       // (the game's stores: after the host's next read)
static std::function<void(uint64_t, int)> on_look;   // (and right before each look at a mark: the guest page's address, its which look)
static std::map<uint64_t, int> looks;
static uint64_t hole = 0;                   // (a page of the virtual pool's that is not mapped)
static void run_once(std::function<void()>& f) {
    if (auto g = std::exchange(f, nullptr)) g();
}
static size_t index_of(uint64_t guest_at) { return (size_t)((guest_at - kLo) / kPage); }
struct Host {   // (GPU addresses from kVirtual on are a virtual pool's: its 64 KB pages are the memory's, last one first)
    static uint64_t gpu_guest(uint64_t gpu) {
        if (gpu < kVirtual) return gpu >= kLo && gpu < kLo + kSize ? gpu : 0;
        const uint64_t p = (gpu - kVirtual) / kVPage;
        if (hole && gpu / kVPage == hole / kVPage) return 0;
        return p < kSize / kVPage ? kLo + (kSize / kVPage - 1 - p) * kVPage + gpu % kVPage : 0;
    }
    static uint8_t* gpu_ptr(uint64_t gpu, uint64_t* avail) {
        const uint64_t g = gpu_guest(gpu);
        *avail = !g ? 0 : gpu < kVirtual ? kLo + kSize - g : kVPage - gpu % kVPage;
        return g ? guest + (g - kLo) : nullptr;
    }
    static bool copy(uint64_t gpu, uint64_t n, const std::function<void(uint8_t*, uint64_t)>& each) {
        for (uint64_t at = 0; at < n;) {
            uint64_t avail = 0;
            uint8_t* p = gpu_ptr(gpu + at, &avail);
            if (!p) return false;
            const uint64_t k = std::min(avail, n - at);
            each(p, k), at += k;
        }
        return true;
    }
    static int gpu_read(uint64_t gpu, void* dst, uint64_t n) {
        uint8_t* d = (uint8_t*)dst;
        const bool ok = copy(gpu, n, [&](uint8_t* p, uint64_t k) { std::memcpy(d, p, k), d += k; });
        run_once(on_read);
        return ok;
    }
    static int gpu_write(uint64_t gpu, const void* src, uint64_t n) {
        const uint8_t* s = (const uint8_t*)src;
        return copy(gpu, n, [&](uint8_t* p, uint64_t k) { std::memcpy(p, s, k), s += k, mark_written(p, k); });
    }
    static void mark_written(const void* p, uint64_t n) {
        const uint64_t at = (uint64_t)((const uint8_t*)p - guest);
        for (uint64_t i = at / kPage; n && i <= (at + n - 1) / kPage; i++) marks[i] = 1;
    }
    static void mark_older(const void* p) { marks[(size_t)((const uint8_t*)p - guest) / kPage] |= 2; }
    static inline std::vector<uint32_t> out;
    static inline std::function<void()> between;   // (the game's stores: between two ranges of one taking)
    static int64_t take(uint64_t lo, uint64_t hi, uint32_t** pages) {   // (bit 31: no store's mark among those taken)
        for (uint64_t p = std::max(lo, kLo) >> 12; p < std::min(hi, kLo + kSize) >> 12; p++)
            if (const uint8_t m = std::exchange(marks[index_of(p << 12)], 0)) out.push_back((uint32_t)p | (m & 1 ? 0 : 1u << 31));
        return *pages = out.data(), (int64_t)out.size();
    }
    static int64_t collect_written(uint32_t** pages) { return out.clear(), take(0, UINT64_MAX, pages); }
    static int64_t take_in(const uint64_t (*r)[2], int n, uint32_t** pages) {   // (every page a range touches)
        out.clear();
        for (int i = 0; i < n; i++, run_once(between)) take(r[i][0] & ~(kPage - 1), (r[i][1] + kPage - 1) & ~(kPage - 1), pages);
        return (int64_t)out.size();
    }
    int64_t (*collect_written_in)(const uint64_t (*)[2], int, uint32_t**) = take_in;
    static void free_pages(uint32_t*) {}
    static int page_written(uint64_t page) {
        if (on_look) on_look(page << 12, ++looks[page]);
        return marks[index_of(page << 12)];
    }
    struct Tex { uint32_t stride = 0, format = 0; bool linear = false; };
    static uint64_t tex_linear_stride(const Tex*) { return 0; }
} the_host, *host = &the_host;

struct LevelGeo {
    uint64_t offset;
    uint32_t w, h, d, tw, th, td;
    unsigned tile_h, tile_d;
    uint64_t swizzled;
};
struct Texture {
    Host::Tex d;
    uint64_t gpu = kLo, guest_size = 0, gpu_gen = 10, written_back_hash = 0;
    struct { uint64_t layer_size = 0; } L;
    int bpb = 4, nvn_format = 0x25;
    uint32_t id = 1, layers = 1;
    std::vector<LevelGeo> levels;
};
static bool nvn_tex_is_linear(const Host::Tex* d) { return d->linear; }
static void logf(const char*, ...) {}
static bool env_on(const char*) { return false; }
static void invalidate_mapped(VmaAllocation, uint64_t) {}
static void destroy_buffer(VkBuffer, VmaAllocation) {}
static void texdecode_refused(const char*, const char*) {}
namespace rec { struct RetiredCompleted { explicit RetiredCompleted(uint64_t) {} }; }

// ---- vk_memory.cpp's side: the stamps, and the captures whose pages have none yet ----
static uint64_t page_gen(uint64_t page) { return stamps[index_of(page << 12)]; }
constexpr uint64_t kPageShift = 12;
struct Capture { std::vector<uint32_t> pages; };
// (locks that let another thread's step in right before the nth of them is taken: a capture moving on between two looks)
struct StepMutex {
    static inline int before = 0;
    static inline std::function<void()> step;
    std::mutex m;
    void lock() {
        if (step && --before == 0) std::exchange(step, nullptr)();
        m.lock();
    }
    void unlock() { m.unlock(); }
};
static void step_at_lock(int nth, std::function<void()> f) { StepMutex::before = nth, StepMutex::step = std::move(f); }
static std::mutex collect_mu;
[[maybe_unused]] static StepMutex scanned_mu, cap_mu;
static std::vector<std::pair<uint64_t, std::vector<uint32_t>>> scanned_unqueued;
static int64_t captures_taking = 0;
static struct { bool index_uint8 = false; } dev;
static std::map<uint64_t, uint8_t> patched;   // (the replay's own bytes, told to the 8-bit index reads)
static void memory_u8_patch(uint64_t gpu, const void* src, uint64_t n) {
    CHECK(collect_mu.try_lock());   // (it takes pools_mu, which nothing takes under collect_mu)
    collect_mu.unlock();
    for (uint64_t i = 0; i < n; i++) patched[gpu + i] = ((const uint8_t*)src)[i];
}
static std::deque<std::unique_ptr<Capture>> captures;
static void memory_written_runs(uint64_t at, uint64_t size, uint64_t gen, std::vector<std::pair<uint64_t, uint64_t>>& out) {
    for (uint64_t p = at >> 12; p <= (at + size - 1) >> 12; p++)
        if (page_gen(p) > gen) out.push_back({std::max(p << 12, at) - at, std::min((p + 1) << 12, at + size) - at});
}
static void guest_cpu_wrote(uint64_t, uint64_t) {}
// (the captures' scans and the replay's collection, as they are: which marks they take, and which they set again)
[[maybe_unused]] constexpr uint32_t kOlderMark = 1u << 31;
static uint64_t gen_now = 9;
uint64_t pages_collected = 0;
static std::vector<std::pair<uint64_t, uint64_t>> captured, scanned_ranges;   // (now; and at the last scan)
bool scan_since_collect = false;
std::vector<std::pair<uint32_t, uint64_t>> older_found;
tex_move::Watches move_watches;   // (the game's compaction: where it copied to, and the marks its line took)
std::vector<std::pair<uint64_t, uint64_t>> moves_copied;
std::vector<uint32_t> moves_marked;
void memory_moves_stamp();
static const std::vector<std::pair<uint64_t, uint64_t>>& capture_ranges_merged() { return captured; }
static void stamp_page(uint64_t page, uint64_t g) { stamps[index_of(page << 12)] = g; }
static uint32_t early_check_collect_begin() { return 0; }
static void early_check_cpu_pages(const uint32_t*, int64_t, bool, uint32_t) {}
static void cap_view_bump() {}
static void shadow_written_collected(const uint32_t*, int64_t) {}
#include "cut/late_rangewalk.inc"
;
#include "cut/wg_collect.inc"
using GuestRanges = std::vector<std::pair<uint64_t, uint64_t>>;
#include "cut/wg_back.inc"
;
#include "cut/wg_memory.inc"

namespace {
#include "cut/wg_flush.inc"
;
#include "cut/wg_finish.inc"
}

// ---- the textures ----
static Texture block_texture(uint32_t w, uint32_t h, uint32_t levels, unsigned tile_h, uint32_t depth = 1, unsigned tile_d = 0,
                             uint32_t layers = 1, int bpb = 4) {
    Texture t;
    t.bpb = bpb, t.layers = layers;
    uint64_t at = 0;
    for (uint32_t l = 0; l < levels; l++) {
        const uint32_t lw = std::max(1u, w >> l), lh = std::max(1u, h >> l), ld = std::max(1u, depth >> l);
        while (tile_h && (8u << (tile_h - 1)) >= lh) tile_h--;
        while (tile_d && (1u << (tile_d - 1)) >= ld) tile_d--;
        const uint64_t n = texdecode::block_linear_size((uint32_t)bpb, lw, lh, ld, tile_h, tile_d);
        t.levels.push_back({at, lw, lh, ld, lw, lh, ld, tile_h, tile_d, n});
        at += n;
    }
    t.L.layer_size = at;
    t.guest_size = at * layers;
    return t;
}
static std::vector<uint8_t> staging;   // (the image's texels as the GPU copied them: rows, level by level)
static Flush make_flush(Texture& t, uint64_t lo = 0, uint64_t hi = UINT64_MAX, uint8_t seed = 1) {
    Flush f{};
    f.t = &t, f.clip_lo = std::max(lo, t.gpu), f.clip_hi = std::min(hi, t.gpu + t.guest_size);
    f.total = staging.size();   // (after the batch's other textures)
    const uint64_t base = f.total;
    for (uint32_t level = 0; level < t.levels.size(); level++)
        for (uint32_t layer = 0; layer < t.layers; layer++) {
            const LevelGeo& g = t.levels[level];
            const uint64_t n = (uint64_t)g.tw * g.th * g.td * (uint64_t)t.bpb;
            f.parts.push_back({level, layer, f.total, n, g});
            f.total += (n + 15) & ~15ull;
        }
    staging.reserve(32u << 20);   // (never moved: f.map stays)
    staging.resize((size_t)f.total);
    uint32_t x = seed * 2654435761u;
    for (uint64_t i = base; i < f.total; i++) x = x * 1664525u + 1013904223u, staging[i] = (uint8_t)(x >> 24 | 1);   // (never 0)
    f.map = staging.data();
    f.ok = true;
    return f;
}
// guest memory as it should be with the write-back alone: `from` (its bytes now), t's texels over it
static std::vector<uint8_t> with_texels(const Flush& f, std::vector<uint8_t> from) {
    const Texture& t = *f.t;
    std::vector<uint8_t> storage((size_t)std::max(t.guest_size, t.L.layer_size * t.layers));   // (its memory can end before them)
    const auto each = [&](auto&& piece) {
        for (uint64_t at = 0; at < t.guest_size;) {
            const uint64_t k = std::min(t.guest_size - at, kPage - (t.gpu + at) % kPage);
            piece(at, from.data() + (Host::gpu_guest(t.gpu + at) - kLo), k);
            at += k;
        }
    };
    each([&](uint64_t at, const uint8_t* p, uint64_t k) { std::memcpy(storage.data() + at, p, k); });
    for (const Flush::Part& p : f.parts) {
        const uint8_t* src = (const uint8_t*)f.map + p.at;
        const uint64_t off = p.g.offset + p.layer * t.L.layer_size;
        if (t.d.linear)
            for (uint32_t y = 0; y < p.g.th; y++) std::memcpy(storage.data() + off + (uint64_t)y * t.d.stride, src + (uint64_t)y * p.g.tw * t.bpb, (size_t)p.g.tw * t.bpb);
        else
            REQUIRE(texdecode::swizzle({storage.data() + off, (size_t)p.g.swizzled}, {src, (size_t)p.n}, (uint32_t)t.bpb, p.g.tw, p.g.th,
                                       p.g.td, p.g.tile_h, p.g.tile_d));
    }
    each([&](uint64_t at, uint8_t* p, uint64_t k) {
        for (uint64_t i = 0; i < k; i++)
            if (t.gpu + at + i >= f.clip_lo && t.gpu + at + i < f.clip_hi) p[i] = storage[at + i];
    });
    return from;
}
static std::vector<uint8_t> now() { return {guest, guest + kSize}; }
static void reset(uint8_t fill = 0) {
    std::memset(guest, fill, sizeof guest), std::memset(marks, 0, sizeof marks), std::fill(std::begin(stamps), std::end(stamps), 0);
    captures.clear(), captures_taking = 0, scanned_unqueued.clear(), staging.clear(), patched.clear(), looks.clear();
    StepMutex::step = nullptr;
    on_read = nullptr, on_look = nullptr, hole = 0, dev.index_uint8 = true;
    captured.clear(), scanned_ranges.clear(), scan_since_collect = false, older_found.clear(), gen_now = 9;
    move_watches = {}, moves_copied.clear(), moves_marked.clear();
}
static bool write_back(Flush& f, bool eviction = true) {
    WrittenBack back;
    return flush_finish(f, true, eviction ? FlushFor::Eviction : FlushFor::Read, back);
}
/// A store of the game's: the bytes, then their pages' marks
static void game(uint64_t at, uint8_t v, uint64_t n) { std::memset(guest + (at - kLo), v, n), Host::mark_written(guest + (at - kLo), n); }
static uint64_t differs(const std::vector<uint8_t>& want) {   // (the first guest address that is not as it should be; 0: none)
    for (uint64_t i = 0; i < kSize; i++)
        if (guest[i] != want[i]) return kLo + i;
    return 0;
}
/// The pages of the game's keep its bytes, the texture's others hold its texels
static void check_kept(const Flush& f, const std::vector<uint8_t>& before, std::initializer_list<uint64_t> pages) {
    std::vector<uint8_t> want = with_texels(f, before);
    for (const uint64_t p : pages) std::memcpy(want.data() + (p - kLo), before.data() + (p - kLo), kPage);
    CHECK(differs(want) == 0);
}

TEST_CASE("memory the game left alone takes every texel, its padding kept") {
    Texture t;
    SUBCASE("a 543 x 306 picture") { t = block_texture(543, 306, 1, 4); }
    SUBCASE("larger than one piece, two rows of blocks each") { t = block_texture(256, 700, 1, 4); }
    SUBCASE("rows of blocks of two pieces") { t = block_texture(1024, 1000, 1, 4); }
    SUBCASE("rows of blocks wider than a piece, the last part not whole") { t = block_texture(1115, 300, 2, 4); }
    SUBCASE("the same, stored short of its last blocks") { t = block_texture(1920, 260, 1, 4), t.guest_size -= 0x31000; }
    SUBCASE("a mip chain, its small levels in one page") { t = block_texture(260, 260, 9, 3, 1, 0, 1, 2); }
    SUBCASE("layers") { t = block_texture(100, 70, 3, 2, 1, 0, 5); }
    SUBCASE("a 3D table") { t = block_texture(33, 33, 1, 2, 33, 3, 1, 8); }
    SUBCASE("one texel") { t = block_texture(1, 1, 1, 0, 1, 0, 1, 16); }
    SUBCASE("rows at a stride") {
        t = block_texture(333, 800, 1, 0);
        t.d.linear = true, t.d.stride = 1536, t.levels[0].swizzled = t.guest_size = 1536ull * 799 + 333 * 4, t.L.layer_size = t.guest_size;
    }
    SUBCASE("in a virtual pool") { t = block_texture(543, 306, 1, 4), t.gpu = kVirtual + 0x8000; }
    if (t.gpu < kVirtual) t.gpu = kLo + 0x1200;
    reset(0x5a);
    Flush f = make_flush(t);
    const auto want = with_texels(f, now());
    CHECK(write_back(f));
    CHECK(differs(want) == 0);
    // (its pages are written ones from here on: a texture made over them uploads them)
    CHECK((marks[index_of(Host::gpu_guest(t.gpu))] && marks[index_of(Host::gpu_guest(t.gpu + t.guest_size - 1))]));
}

TEST_CASE("a page the game wrote since the drawing keeps the game's bytes") {
    reset(0x5a);
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kLo + 0x10000;
    const uint64_t list = t.gpu + 0x9000;   // (the heap's list, laid out in the picture's old memory)
    SUBCASE("known by its stamp") { game(list + 0x1a0, 0x11, 0x60), marks[index_of(list)] = 0, stamps[index_of(list)] = 11; }
    SUBCASE("by its mark alone, no stamp yet: the crash") { game(list + 0x1a0, 0x11, 0x60); }
    SUBCASE("the values that were there: its mark says so") { game(list + 0x1a0, 0x5a, 0x60); }
    SUBCASE("its mark taken by a capture that is not replayed yet") {
        game(list + 0x1a0, 0x11, 0x60), marks[index_of(list)] = 0;
        captures.push_back(std::make_unique<Capture>());
        captures.push_back(std::make_unique<Capture>(Capture{{(uint32_t)(kLo >> 12), (uint32_t)(list >> 12), (uint32_t)((list + 0x100000) >> 12)}}));
    }
    SUBCASE("its mark taken by a scan whose capture is not queued yet") {
        game(list + 0x1a0, 0x11, 0x60), marks[index_of(list)] = 0;
        scanned_unqueued.push_back({7, {(uint32_t)(kLo >> 12), (uint32_t)(list >> 12)}});
    }
    SUBCASE("and that capture queued by the game's thread while the write-back looks") {
        game(list + 0x1a0, 0x11, 0x60), marks[index_of(list)] = 0;
        scanned_unqueued.push_back({7, {(uint32_t)(kLo >> 12), (uint32_t)(list >> 12)}});
        step_at_lock(2, [] { captures.push_back(std::make_unique<Capture>(Capture{scanned_unqueued[0].second})), scanned_unqueued.clear(); });
    }
    SUBCASE("or made and taken at once: its pages stamped, then let go, right before the write-back looks") {
        game(list + 0x1a0, 0x11, 0x60), marks[index_of(list)] = 0;
        scanned_unqueued.push_back({7, {(uint32_t)(list >> 12)}});
        step_at_lock(1, [list] { stamps[index_of(list)] = 11, scanned_unqueued.clear(); });
    }
    SUBCASE("taken by the line of the compaction's copies, no capture's to take") {
        const auto line = [&](uint64_t to, uint64_t n) { memory_move_copying(kLo + 0x400000, to, n), memory_moves_take(); };
        SUBCASE("its turn not come yet") { game(list + 0x1a0, 0x11, 0x60), line(list + 0x800, 0x100); }
        SUBCASE("nor that of the line before it, at higher addresses") {
            game(kLo + 0x500000, 0x5a, 0x3000), line(kLo + 0x500000, 0x3000);
            game(list + 0x1a0, 0x11, 0x60), line(list + 0x800, 0x100);
            CHECK(moves_marked.size() == 4);
        }
        SUBCASE("its pages stamped") {
            game(list + 0x1a0, 0x11, 0x60), line(list + 0x800, 0x100);
            gen_now = t.gpu_gen, memory_moves_stamp();   // (the drawing recorded before the line's turn)
            CHECK(moves_marked.empty());
        }
        CHECK(marks[index_of(list)] == 0);
    }
    SUBCASE("taken by the capture that is being taken now: any page may be its") {
        captures_taking = 1;
        Flush f = make_flush(t);
        const auto before = now();
        CHECK(write_back(f));
        CHECK(differs(before) == 0);
        return;
    }
    SUBCASE("and one written before the drawing takes its texels") {
        game(list, 0x11, 0x60), marks[index_of(list)] = 0, stamps[index_of(list)] = 10;
        Flush f = make_flush(t);
        const auto want = with_texels(f, now());
        CHECK(write_back(f));
        CHECK(differs(want) == 0);
        return;
    }
    Flush f = make_flush(t);
    const auto before = now();
    CHECK(write_back(f));
    check_kept(f, before, {list});
}

TEST_CASE("a store that lands while the texels are on their way stays") {
    reset(0x5a);
    Texture t = block_texture(1024, 1000, 1, 4);
    t.gpu = kLo + 0x10000;
    Flush f = make_flush(t);
    const auto before = now();
    const uint64_t at = t.gpu + 0x3a40;
    SUBCASE("in the texels") { on_read = [&] { game(at, 0x11, 8); }; }
    SUBCASE("one whose thread has not marked it yet") { on_read = [&] { std::memset(guest + (at - kLo), 0x11, 16); }; }
    write_back(f);
    CHECK((guest[at - kLo] == 0x11 && guest[at + 7 - kLo] == 0x11));
    const auto want = with_texels(f, before);   // (and outside its page nothing is lost)
    for (uint64_t i = 0; i < kSize; i++)
        if (i / kPage != (at - kLo) / kPage) REQUIRE(guest[i] == want[i]);
}

TEST_CASE("padding between the texels the game writes meanwhile stays") {
    reset(0x5a);
    Texture t = block_texture(250, 120, 1, 2);
    t.gpu = kLo + 0x10000;
    Flush f = make_flush(t);
    const auto want = with_texels(f, now());
    uint64_t pad = 0;   // (16 bytes no texel covers, on a page with texels)
    for (uint64_t i = t.gpu - kLo; !pad; i += 16)
        if (std::all_of(want.begin() + (int64_t)i, want.begin() + (int64_t)i + 16, [](uint8_t b) { return b == 0x5a; })) pad = kLo + i;
    REQUIRE(pad < t.gpu + t.guest_size);
    on_read = [&] { std::memset(guest + (pad - kLo), 0x11, 16); };   // (its thread stopped before the mark)
    write_back(f);
    CHECK((guest[pad - kLo] == 0x11 && guest[pad + 15 - kLo] == 0x11));
}

TEST_CASE("a virtual pool's texture asks for the pages its memory is in") {
    reset(0x5a);
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kVirtual;
    const uint64_t page = Host::gpu_guest(t.gpu + 0x23000);
    SUBCASE("stamped") { game(page, 0x11, 64), marks[index_of(page)] = 0, stamps[index_of(page)] = 11; }
    SUBCASE("marked") { game(page, 0x11, 64); }
    Flush f = make_flush(t);
    const auto before = now();
    CHECK(write_back(f));
    check_kept(f, before, {page});
}

TEST_CASE("the write-back's own pages are not taken for the game's") {
    reset(0x5a);
    Texture a = block_texture(40, 56, 1, 0), b = block_texture(40, 56, 1, 0);
    a.gpu = kLo + 0x10000, b.gpu = a.gpu + a.guest_size;   // (the second begins on the page the first ends on)
    REQUIRE(b.gpu % kPage != 0);
    std::vector<Flush> fs;
    fs.push_back(make_flush(a, 0, UINT64_MAX, 3)), fs.push_back(make_flush(b, 0, UINT64_MAX, 5));
    const auto want = with_texels(fs[1], with_texels(fs[0], now()));
    {
        WrittenBack back;
        CHECK((flush_finish(fs[0], true, FlushFor::Read, back) && flush_finish(fs[1], true, FlushFor::Eviction, back)));
        CHECK(std::count(std::begin(marks), std::end(marks), 0) == std::ssize(marks));   // (not before all of them are in)
    }
    CHECK(differs(want) == 0);
}

TEST_CASE("an unmap or an invalidate writes the asked range only") {
    reset(0x5a);
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kLo + 0x10000;
    Flush f = make_flush(t, t.gpu + 0x4080, t.gpu + 0x4100);
    const auto want = with_texels(f, now());
    CHECK(write_back(f, false));
    CHECK(differs(want) == 0);
}

TEST_CASE("a texel the game is about to read arrives though it writes beside it on the page") {
    reset(0x5a);
    Texture t = block_texture(1, 1, 1, 0, 1, 0, 1, 16);   // (the scene's luminance, read back every frame)
    t.gpu = kLo + 0x10800;
    game(t.gpu + 0x400, 0x11, 64);
    Flush f = make_flush(t);
    const auto want = with_texels(f, now());
    CHECK(write_back(f, false));
    CHECK(differs(want) == 0);
}

/// A submission's capture scans `ranges`: the pages it took
static std::vector<uint32_t> scan(std::vector<std::pair<uint64_t, uint64_t>> ranges) {
    uint32_t* pages = nullptr;
    captured = std::move(ranges);
    const int64_t n = capture_scan(captured, &pages);
    return {pages, pages + n};
}
TEST_CASE("a texture about to be read brings its texels over what is older than its drawing") {
    reset(0x5a);
    Texture t = block_texture(64, 128, 1, 4);
    t.gpu = kLo + 0x10000;
    const uint64_t page = t.gpu + 0x3000, end = t.gpu + t.guest_size;
    bool eviction = false, stays = false, both = false, recorded = false, later = false;   // (both: and the page before it; recorded: before the
                                                                            // collections, else after them)
    t.gpu_gen = gen_now;
    SUBCASE("the game's bytes in a range captured only since that submission") {
        game(page, 0x11, 64);
        CHECK(scan({{kLo, kLo + kPage}}).empty());
        captured = {{t.gpu, end}};
        memory_collect_written();
        SUBCASE("read") {}
        SUBCASE("but not when it is evicted: nothing waits for its texels") { eviction = stays = true; }
        SUBCASE("nor over a store since") { game(page + 0x80, 0x22, 8), stays = true; }
        SUBCASE("nor over one the next submission's collection finds") { game(page + 0x80, 0x22, 8), memory_collect_written(), stays = true; }
        SUBCASE("or one that comes while they go in") {
            stays = true;
            on_look = [&](uint64_t p, int nth) { if (p == page && nth == 2) game(page + 0x80, 0x5a, 8); };
        }
    }
    SUBCASE("a texture's that was written back there, its marks set again by the collection after a scan") {
        scan({{t.gpu, end}});
        Flush old = make_flush(t, 0, UINT64_MAX, 7);
        CHECK(write_back(old));
        memory_collect_written();
        SUBCASE("read") {}
        SUBCASE("read, its own drawing recorded before that collection") { recorded = true; }
        SUBCASE("but not over the game's store since") { game(page, 0x22, 8), stays = true; }
    }
    SUBCASE("not over a store since it was recorded, a submission since then not having scanned its page") {
        recorded = stays = true;
        game(page, 0x11, 64);
        CHECK(scan({{kLo, kLo + kPage}}).empty());
        captured = {{t.gpu, end}};
        memory_collect_written();
        SUBCASE("read then") {}
        SUBCASE("or after another collection") { memory_collect_written(); }
        SUBCASE("or after its range came and went") {
            CHECK(scan({{kLo, kLo + kPage}}).empty());
            captured = {{t.gpu, end}};
            memory_collect_written();
        }
    }
    SUBCASE("nor over two of them, with more on each side of it") {
        recorded = stays = both = true;
        for (const uint64_t p : {t.gpu - 2 * kPage, t.gpu - kPage, page - kPage, page, end + kPage, end + 3 * kPage}) game(p, 0x11, 64);
        CHECK(scan({{kLo, kLo + kPage}}).empty());
        captured = {{kLo, kLo + kSize}};
        memory_collect_written();
        SUBCASE("found by one collection") {}
        SUBCASE("and by two, more of them between the first's") {
            for (const uint64_t p : {t.gpu - 4 * kPage, end + 2 * kPage}) game(p, 0x11, 64);
            memory_collect_written(), memory_collect_written();
        }
    }
    SUBCASE("not over a store since the last collection, newer than every submission: the page in a range captured only since") {
        CHECK(scan({{kLo, kLo + kPage}}).empty());   // (the game a submission ahead: its scan before the replay's last collection)
        memory_collect_written();
        captured = {{t.gpu, end}};
        game(page, 0x11, 64);
        memory_collect_written();
        stays = true;
    }
    SUBCASE("and never over a store after the submission's scan") {
        scan({{t.gpu, end}});
        SUBCASE("") {}
        SUBCASE("with the scan of a line of the compaction's between them") {
            uint32_t* pages = nullptr;
            CHECK(capture_scan({{kLo, kLo + kPage}}, &pages, 0, true) == 0);
        }
        game(page, 0x11, 64);
        memory_collect_written();
        stays = true;
    }
    SUBCASE("a line of the compaction's took its mark and set it again") {
        captured = {{t.gpu, end}};
        memory_move_copying(kLo + 0x400000, page, 64);
        SUBCASE("the game's, before the next capture") { scan(captured), game(page, 0x11, 64), stays = true; }
        SUBCASE("the game's, in a range captured only since the last submission's scan: the next collection tells how old it may be") {
            scan({{kLo, kLo + kPage}}), game(page, 0x11, 64), captured = {{t.gpu, end}};
            stays = true;
            SUBCASE("read before it") {}
            SUBCASE("and after it") { recorded = later = true; }
        }
        SUBCASE("the game's beside a write-back's, two copies on the page") {
            Host::mark_older(guest + (page - kLo));
            memory_move_copying(kLo + 0x410000, page + 0x800, 64);
            Host::between = [&] { game(page, 0x11, 64); };
            stays = true;
        }
        SUBCASE("the game's, with no scan since the last collection") { game(page, 0x11, 64), stays = true; }
        SUBCASE("a write-back's") {
            Flush old = make_flush(t, page, page + kPage, 7);
            CHECK(write_back(old));
            SUBCASE("read") {}
            SUBCASE("evicted") { eviction = stays = true; }
        }
        memory_moves_take();
        CHECK((moves_marked.empty() && marks[index_of(page)] != 0));
        if (later) memory_collect_written();
    }
    if (!recorded) t.gpu_gen = gen_now;
    auto before = now();
    Flush f = make_flush(t);
    CHECK(write_back(f, eviction));
    if (!stays) CHECK(differs(with_texels(f, before)) == 0);
    else check_kept(f, before, {page, both ? page - kPage : page});   // (and its other pages take their texels)
}

TEST_CASE("a page whose mark was set again is the next capture's to take") {
    reset(0x5a);
    const uint64_t page = kLo + 0x13000;
    game(page, 0x11, 64);
    CHECK(scan({{kLo, kLo + kPage}}).empty());
    captured = {{kLo, kLo + kSize}};
    memory_collect_written();
    CHECK(stamps[index_of(page)] == 0);
    CHECK(scan({{kLo, kLo + kSize}}) == std::vector<uint32_t>{(uint32_t)(page >> 12)});
    CHECK(scan({{kLo, kLo + kSize}}).empty());
}

TEST_CASE("a small drawn tile goes in whole, or not at all") {
    reset();
    Texture t = block_texture(260, 260, 9, 3, 1, 0, 1, 2);
    t.gpu = kLo + 0x10800;
    const uint64_t in = (t.gpu + 0x9000) & ~(kPage - 1);
    bool whole = false;
    SUBCASE("its memory as the drawing left it") { whole = true; }
    SUBCASE("the game wrote beside it, on its last page") { whole = true, game(t.gpu + t.guest_size + 16, 0x11, 32); }
    SUBCASE("the game has zeroed some of it for a new use") { game(in, 0, 64); }
    SUBCASE("and does so while the texels go in") { on_read = [&] { game(in + 64, 0, 64); }; }
    Flush f = make_flush(t);
    f.only_untouched = true;
    const auto before = now(), want = whole ? with_texels(f, before) : before;
    CHECK(write_back(f, false) == whole);
    CHECK(f.touched == !whole);
    CHECK(differs(want) == 0);
}

// A thread of the game's stopped at every point it can be: its store at `look` of the page (1: after the read of what was there,
// before the page's texels; 2: right after them), its mark with it or still to come when the write-back is over
TEST_CASE("a store at any moment of its page's write stays, whatever it writes") {
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kLo + 0x10000;
    const uint64_t page = t.gpu + 0x9000, at = page + 0x340;
    reset(0x5a);
    const auto before = now(), texels = with_texels(make_flush(t), before);
    enum What { Other, Old, Zero, Texel, Half, WholePage, kWhat };
    for (int look = 1; look <= 2; look++)
        for (int what = 0; what < kWhat; what++)
            for (const bool marked : {true, false}) {
                // (two stores no one can tell from none: what was there already, before the texels and with its mark still to come;
                // and the texels' own bytes, between the texels and the undo)
                if (look == 1 ? !marked && what == Old : marked && what == Texel) continue;
                CAPTURE(look);
                CAPTURE(what);
                CAPTURE(marked);
                reset(0x5a);
                Flush f = make_flush(t);
                std::vector<uint8_t> store(what == WholePage ? kPage : what == Half ? 8 : 48, what == Old ? 0x5a : what == Zero ? 0 : 0x11);
                const uint64_t to = what == WholePage ? page : at;
                if (what == Texel) std::memcpy(store.data(), texels.data() + (to - kLo), store.size());
                on_look = [&](uint64_t p, int nth) {
                    if (p != page || nth != look) return;
                    std::memcpy(guest + (to - kLo), store.data(), store.size());
                    if (marked) Host::mark_written(guest + (to - kLo), store.size());
                };
                CHECK(write_back(f));
                CHECK(std::memcmp(guest + (to - kLo), store.data(), store.size()) == 0);
                auto want = texels;   // (the rest of the page: the game's page as it was, or the texels when nothing said so)
                if (marked) std::memcpy(want.data() + (page - kLo), before.data() + (page - kLo), kPage);
                if (!marked && look == 1 && what == Half)   // (16 bytes go in or stay: the 8 beside the store stay with it)
                    std::memcpy(want.data() + (at - kLo), before.data() + (at - kLo), 16);
                std::memcpy(want.data() + (to - kLo), store.data(), store.size());
                CHECK(differs(want) == 0);
            }
}

TEST_CASE("an evicted texture leaves a page it shares to the game's newer bytes") {
    reset(0x5a);
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kLo + 0x10800;
    game(t.gpu - 0x200, 0x11, 64);   // (beside it, on its first page)
    Flush f = make_flush(t);
    const auto before = now();
    CHECK(write_back(f));
    check_kept(f, before, {t.gpu & ~(kPage - 1)});
}

TEST_CASE("a page of a virtual pool's that is not mapped is left out, the others written") {
    reset(0x5a);
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kVirtual;
    Flush f = make_flush(t);
    auto want = with_texels(f, now());
    const uint64_t out = Host::gpu_guest(t.gpu + 2 * kVPage);
    std::memset(want.data() + (out - kLo), 0x5a, kVPage);
    hole = t.gpu + 2 * kVPage;
    CHECK(!write_back(f));
    CHECK(differs(want) == 0);
}

TEST_CASE("the 8-bit index reads hear of the texels written, not of a page the game's bytes are in") {
    reset(0x5a);
    dev.index_uint8 = false;
    Texture t = block_texture(64, 128, 1, 4);
    t.gpu = kLo + 0x10000;
    const uint64_t page = t.gpu + 0x3000;
    SUBCASE("a page kept") { game(page, 0x11, 16); }
    SUBCASE("one written into meanwhile") { on_read = [&] { std::memset(guest + (page - kLo), 0x11, 16); }; }
    Flush f = make_flush(t);
    const auto want = with_texels(f, now());
    CHECK(write_back(f));
    CHECK(patched.size() == t.guest_size - kPage);
    for (const auto& [at, v] : patched) REQUIRE((at / kPage != page / kPage && v == want[at - kLo]));
}

TEST_CASE("a small drawn tile the game marks after its texels went in comes out again") {
    reset();
    Texture t = block_texture(260, 260, 9, 3, 1, 0, 1, 2);
    t.gpu = kLo + 0x10000;
    Flush f = make_flush(t);
    f.only_untouched = true;
    const auto before = now();
    on_look = [&](uint64_t p, int nth) {   // (cleared again, for its next use)
        if (p == t.gpu + 0x5000 && nth == 2) game(p, 0, kPage);
    };
    CHECK(!write_back(f, false));
    CHECK(f.touched);
    CHECK(differs(before) == 0);
}

// The host's long write for the game (hos_writing: marked before its first byte), stopped in the middle for any time
TEST_CASE("a clear or a file's read that is under way keeps all of its pages") {
    Texture t = block_texture(543, 306, 1, 4);
    t.gpu = kLo + 0x10000;
    const uint64_t to = t.gpu + 0x8000, n = 0x6000;
    for (const uint64_t in : {uint64_t(0), uint64_t(0x2800), n}) {   // (its bytes so far)
        CAPTURE(in);
        reset();   // (zeros over zeros: no byte says it was there)
        Flush f = make_flush(t);
        auto want = with_texels(f, now());
        Host::mark_written(guest + (to - kLo), n);
        std::memset(guest + (to - kLo), 0, in);
        CHECK(write_back(f));
        std::memset(want.data() + (to - kLo), 0, n);
        CHECK(differs(want) == 0);
    }
}

TEST_CASE("texels of 0 taken out again leave the 0") {   // (the game's clear, which it cannot be told from, stays whole)
    reset(0x5a);
    Texture t = block_texture(64, 128, 1, 4);
    t.gpu = kLo + 0x10000;
    Flush f = make_flush(t);
    std::memset(staging.data(), 0, staging.size());
    const uint64_t page = t.gpu + 0x3000;
    on_look = [&](uint64_t p, int nth) {
        if (p == page && nth == 2) game(page, 0, kPage);
    };
    CHECK(write_back(f));
    CHECK(std::all_of(guest + (page - kLo), guest + (page - kLo) + kPage, [](uint8_t b) { return !b; }));
}
