// A CPU write the replay has not come to yet is not undone by an earlier submission's write-back (#2992: torch flames
// gone with V-Sync On): take_capture's report, memory_collect_written, memory_rb_refresh and the shadow functions as they
// are; the capture queue, the mirror's sync and the write-back are the check's model, in words.
#include "model_guest.h"
#include "gpu/vk/tex_move.h"
#include "std_all.h"
constexpr uint64_t kLo = 0x10000000, kWords = 1024;   // (a pool of one page)
constexpr uint32_t kPage = (uint32_t)(kLo >> kPageShift);
using VkBuffer = uintptr_t;
using VkCommandBuffer = uintptr_t;
constexpr uintptr_t VK_NULL_HANDLE = 0;
constexpr VkBuffer kGuest = 1, kMirror = 2, kShadow = 3;
struct VkBufferCopy { uint64_t srcOffset, dstOffset, size; };
struct Pool {
    enum MState { MIRROR_NONE, MIRROR_ON };
    uint64_t lo = kLo, hi = kLo + 4096;
    MState mstate = MIRROR_ON;
    VkBuffer buffer = kGuest, mirror = kMirror, shadow = kShadow;
    std::vector<uint64_t> shadow_known = std::vector<uint64_t>(1, 0);
    bool shadow_sparse = false;
    struct { uint64_t alignment = 1; } shadow_req;
    std::vector<void*> shadow_blocks;
};
std::map<uint64_t, Pool> imported;
uint64_t shadow_bytes = 4096;
bool wb_diff_on() { return true; }
struct LateStats { int64_t sync_pages = 0, sync_known = 0, sync_left_unknown = 0; } st_lfx;
struct ShadowSynced { uint64_t lo, page; VkBuffer shadow; };
std::vector<ShadowSynced> shadow_synced;
bool written_since_barrier[4] = {};   // (a recorded copy runs at once: what it reads unwritten since the last barrier)
std::vector<uint32_t>& memory_of(VkBuffer b) { return b == kGuest ? guest : b == kMirror ? mirror : shadow; }
void vkCmdCopyBuffer(VkCommandBuffer, VkBuffer src, VkBuffer dst, uint32_t n, const VkBufferCopy* r) {
    CHECK(!written_since_barrier[src]);
    for (uint32_t i = 0; i < n; i++)
        std::copy_n(memory_of(src).begin() + r[i].srcOffset / 4, r[i].size / 4, memory_of(dst).begin() + r[i].dstOffset / 4);
    written_since_barrier[dst] = true;
}
void barrier() { std::fill(std::begin(written_since_barrier), std::end(written_since_barrier), false); }
void full_barrier(VkCommandBuffer) { barrier(); }
void transfer_barrier(VkCommandBuffer) { barrier(); }
#include "cut/wbp_shadows.inc"
std::mutex pools_mu;
std::unordered_map<uint32_t, uint64_t> rb_pages;
std::atomic<int64_t> st_rb_refresh{0}, st_rb_held{0};
uint64_t rb_joined = 0, mirror_epoch = 1, imports_taken = 0;
int st_mirrors = 1, st_mirrors_freed = 0;
std::atomic<uint64_t> pools_gen{1};
int64_t import_now_ms() { return 0; }
VkCommandBuffer upload_command_buffer() { return 1; }
struct GprofSpan { int items = 0; uint64_t bytes = 0; GprofSpan(VkCommandBuffer, const char*) {} };
#include "cut/wbp_plan.inc"
#include "cut/wbp_refresh.inc"
bool marked = false, captured = true, no_pointer = false;   // (the host's write mark of the page; captured ranges; a pointer)
int remarked = 0, stamps = 0;
uint32_t marks[1];
struct Host {
    static int64_t collect_written(uint32_t** pages) {
        if (!marked) return 0;
        return marked = false, marks[0] = kPage, *pages = marks, 1;
    }
    static const uint8_t* gpu_ptr(uint64_t, uint64_t* avail) { return *avail = 4096, no_pointer ? nullptr : reinterpret_cast<const uint8_t*>(guest.data()); }
    static void mark_written(const void*, uint64_t) { marked = true, remarked++; }
    static void mark_older(const void*) { marked = true, remarked++; }
    static void free_pages(uint32_t*) {}
} the_host, *host = &the_host;
std::mutex collect_mu;
uint64_t gen_now = 0, pages_collected = 0;
uint32_t early_check_collect_begin() { return 0; }
void early_check_cpu_pages(const uint32_t*, int64_t, bool, uint32_t) {}
void cap_view_bump() {}
void stamp_page(uint32_t, uint64_t) { stamps++; }
std::vector<std::pair<uint64_t, uint64_t>> scanned_ranges;
bool scan_since_collect = false;
std::vector<std::pair<uint32_t, uint64_t>> older_found;
constexpr uint32_t kOlderMark = 1u << 31;
std::vector<std::pair<uint64_t, uint64_t>> capture_ranges_merged() {
    return captured ? std::vector<std::pair<uint64_t, uint64_t>>{{kLo, kLo + 4096}} : std::vector<std::pair<uint64_t, uint64_t>>{};
}
struct RangeWalk {
    std::vector<std::pair<uint64_t, uint64_t>> r;
    bool in(uint64_t a) const {
        for (const auto& [lo, hi] : r)
            if (a >= lo && a < hi) return true;
        return false;
    }
};
tex_move::Watches move_watches;   // (the game's compaction: no texture is moving here)
void memory_moves_stamp() {}
#include "cut/wbp_collect.inc"
struct Capture { std::vector<uint32_t> pages, words; };
std::unique_ptr<Capture> make() {   // (the game's thread at a submit; capture_make reports nothing itself)
    auto c = std::make_unique<Capture>();
    c->pages = {kPage}, c->words = guest;
    return c;
}
void take(std::unique_ptr<Capture> c) {   // (the replay: take_capture's report, then the mirror's sync the shadow follows)
#include "cut/wbp_take_report.inc"
    mirror = c->words, shadow = c->words;
    shadow_synced.push_back({kLo, 0, kShadow});
}
void write_back() {
    Pool& p = imported.begin()->second;
    shadows_forget_written();
    shadow_synced_known();
    if (!(p.shadow_known[0] & 1)) p.shadow_known[0] |= 1, shadow = guest;
    for (uint64_t w = 0; w < kWords; w++)
        if (mirror[w] != shadow[w]) guest[w] = shadow[w] = mirror[w];
}
constexpr uint32_t kFill = 0x6f6f6f6fu;   // (the effect heap's fill: no record born)
void reset() {
    imported.clear();
    imported.emplace(kLo, Pool{});
    pools_gen++, imports_taken++;
    guest.assign(kWords, kFill), mirror = guest, shadow = guest;
    clear_lists(), shadow_synced.clear();
    marked = false, captured = true, no_pointer = false, remarked = stamps = 0;
    rb_pages.clear(), barrier();
}
constexpr uint64_t kAlive = 0, kBorn = 100;   // (a record the GPU steps every frame, and one the game writes once)

static void sequences() {
    reset();   // (the replay keeps up)
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;
    write_back();
    CHECK(guest[kAlive] == 6);
    guest[kBorn] = 7;
    take(make());
    CHECK((mirror[kBorn] == 7 && mirror[kAlive] == 6));
    write_back();
    CHECK((guest[kBorn] == 7 && guest[kAlive] == 6));
    for (bool synced_before : {true, false}) {   // (behind: the next capture made before this write-back; or not the first since the sync)
        CAPTURE(synced_before);
        reset();
        guest[kAlive] = 5;
        take(make());
        mirror[kAlive] = 6;
        if (!synced_before) write_back(), mirror[kAlive] = 8;
        guest[kBorn] = 7;
        auto later = make();
        write_back();
        CHECK(guest[kAlive] == (synced_before ? 6u : 8u));
        CHECK(guest[kBorn] == 7);
        take(std::move(later));
        CHECK(mirror[kBorn] == 7);
        write_back();
        CHECK(guest[kBorn] == 7);
    }
    reset();   // (two behind)
    take(make());
    mirror[kAlive] = 1;
    guest[kBorn] = 7;
    auto a = make();
    guest[kBorn + 8] = 9;
    auto b = make();
    write_back();
    CHECK((guest[kAlive] == 1 && guest[kBorn] == 7 && guest[kBorn + 8] == 9));
    take(std::move(a));
    mirror[kAlive] = 2;
    write_back();
    CHECK((guest[kAlive] == 2 && guest[kBorn] == 7 && guest[kBorn + 8] == 9));
    take(std::move(b));
    write_back();
    CHECK((guest[kBorn] == 7 && guest[kBorn + 8] == 9));
}

static void collection() {
    for (bool after_write_back : {true, false}) {   // (the collection finds it first: left to the next capture, marked again)
        CAPTURE(after_write_back);
        reset();
        guest[kAlive] = 5;
        take(make());
        mirror[kAlive] = 6;
        if (after_write_back) write_back();
        guest[kBorn] = 7, marked = true;
        memory_collect_written();
        if (after_write_back) {
            CHECK((marked && remarked == 1 && stamps == 0));
            mirror[kAlive] = 8;
        }
        write_back();
        CHECK(guest[kAlive] == (after_write_back ? 8u : 6u));
        CHECK(guest[kBorn] == 7);
    }
    for (int how = 0; how < 2; how++) {   // (a read-back page refreshed into the mirror: the GPU counts to the shadow's value again)
        CAPTURE(how);
        reset();
        guest[kAlive] = 0;
        take(make());
        mirror[kAlive] = 5;
        write_back();
        CHECK(guest[kAlive] == 5);
        rb_pages[kPage] = mirror_epoch;
        guest[kAlive] = 0;
        std::unique_ptr<Capture> later;
        if (how == 0) later = make();
        else marked = true, memory_collect_written();
        CHECK(memory_rb_refresh(1));
        barrier();
        CHECK(mirror[kAlive] == 0);
        mirror[kAlive] = 5;
        write_back();
        CHECK(guest[kAlive] == 5);
        guest[kBorn] = 7;
        mirror[kAlive] = 6;
        auto next = make();
        write_back();
        CHECK((guest[kAlive] == 6 && guest[kBorn] == 7));
    }
    for (bool pointer : {false, true}) {   // (no pointer, or no capture at all: the collection reports it itself)
        reset();
        write_back();
        no_pointer = !pointer, captured = !pointer;
        guest[kBorn] = 1, marked = true;
        memory_collect_written();
        CHECK((!marked && remarked == 0));
        if (pointer) CHECK(stamps == 1);
        write_back();
        CHECK(guest[kBorn] == kFill);
    }
    reset();   // (a capture taken whose page was not synced: as the whole copy)
    write_back();
    guest[kBorn] = 1;
    auto c = make();
    const auto m = mirror, s = shadow;
    take(std::move(c));
    mirror = m, shadow = s, shadow_synced.clear();
    write_back();
    CHECK(guest[kBorn] == kFill);
}

TEST_CASE("a CPU write the replay has not come to is not undone, each RX_VK_WB_CPU_WORDS_FAST mode") {
    ScopedEnv plan("RX_VK_RB_REFRESH_PLAN", "1");
    for (int mode : {0, 1, 2}) {
        CAPTURE(mode);
        cw_mode = mode;
        sequences(), collection();
        CHECK(st_cw_fast.mismatches.load() == 0);
    }
}
