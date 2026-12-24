// The widening's reads of guest memory that no kept capture holds (memory_u8_read, BeanBot's F2 on #3614): such a page is
// read as it is now, which may be newer than the submission being recorded. A native draw's mirror keeps the copy synced
// earlier, so the widening reads a page only when nothing says it changed since: no write mark, no capture scanned and not
// yet taken holding it, its generation the same across the read and the checks. The replay's own writes do not count.
#include <algorithm>
#include <atomic>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <utility>
#include <vector>
static int fails;
#define CHECK(x) do { if (!(x)) { std::printf("FAIL line %d: %s\n", __LINE__, #x); fails++; } } while (0)

#include "gpu/vk/u8_replay.h"
constexpr uint64_t kLo = 0x10000000, kPagesHere = 8;
constexpr uint64_t kPages = 1ull << 27;
static uint8_t guest[kPagesHere * 4096];   // (guest memory as it is now)
static uint8_t marks[kPagesHere];          // (the soft write watch's marks)
static uint64_t gens[kPagesHere];          // (the pages' generations)
struct Kept { uint64_t gen = 0; uint8_t bytes[4096]; U8Replay replay; };
static Kept kept[kPagesHere];              // (a kept capture's copy of each page, as of its generation)
static uint64_t idx(uint64_t page) { return page - (kLo >> 12); }

struct Host {
    static uint64_t gpu_guest(uint64_t gpu) { return gpu >= kLo && gpu < kLo + sizeof guest ? gpu : 0; }
    static inline int stamp_at_marks = 0;   // (a take on another thread while the checks run: that page stamped)
    static int page_written(uint64_t page) {
        if (stamp_at_marks) gens[stamp_at_marks - 1]++;
        return idx(page) < kPagesHere ? marks[idx(page)] : -1;
    }
} the_host, *host = &the_host;
static struct { bool index_uint8 = false; } dev;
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
static std::mutex pools_mu, collect_mu;
[[maybe_unused]] static StepMutex scanned_mu, cap_mu;
struct Capture { std::vector<uint32_t> pages; };
static std::deque<std::unique_ptr<Capture>> captures;   // (queued, not yet taken)
static std::vector<std::pair<uint64_t, std::vector<uint32_t>>> scanned_unqueued;   // (scanned, not yet queued)
static int64_t captures_taking = 0;                        // (taken from the queue, pages not stamped yet)
static std::atomic<bool> captures_seen{true};
static bool capture_on() { return true; }
static uint64_t page_gen(uint64_t page) { return idx(page) < kPagesHere ? gens[idx(page)] : 0; }
static bool u8_read_live(uint64_t page) { return idx(page) >= kPagesHere || !kept[idx(page)].gen || kept[idx(page)].gen != page_gen(page); }
static U8Replay* u8_overlay(uint64_t page) { return u8_read_live(page) ? nullptr : &kept[idx(page)].replay; }
static std::unordered_map<uint32_t, uint64_t> u8_replay_pages;
static U8Replay u8_live_writes;   // (the replay's own bytes on pages no kept capture holds)
constexpr size_t kU8ReplayPages = 4;   // (small here: the capacity cases)
static std::atomic<uint64_t> u8_replay_write_seq{0};   // (take_capture's comparison's: which pages the replay wrote, when)
static std::unordered_map<uint32_t, uint64_t> u8_replay_written;
static uint64_t u8_replay_floor = 0;
constexpr size_t kU8ReplayWritten = 6;
static int left_out;
static bool u8_changed_left_out() { left_out++; return false; }
static int during_read;   // (a page stamped while the bytes are read: a take or a collection on another thread)
static bool memory_read_as_submitted(uint64_t gpu, void* dst, uint64_t n) {
    for (uint64_t i = 0; i < n; i++) {
        const uint64_t page = (gpu + i) >> 12;
        const uint8_t* from = u8_read_live(page) ? guest + (gpu + i - kLo) : kept[idx(page)].bytes + ((gpu + i) & 4095);
        static_cast<uint8_t*>(dst)[i] = *from;
    }
    if (during_read) gens[during_read - 1]++;
    return true;
}
static int host_writes(uint64_t gpu, const void* src, uint64_t n) {   // (guest_cpu_write's host->gpu_write: it marks too)
    std::memcpy(guest + (gpu - kLo), src, n);
    for (uint64_t p = gpu >> 12; p <= (gpu + n - 1) >> 12; p++) marks[idx(p)] = 1;
    return 1;
}
#include "cut/u8_live.inc"

static void reset() {
    std::memset(guest, 7, sizeof guest), std::memset(marks, 0, sizeof marks);
    for (uint64_t i = 0; i < kPagesHere; i++) gens[i] = 1, kept[i] = Kept{};
    captures.clear(), scanned_unqueued.clear(), captures_taking = 0, u8_replay_pages.clear(), left_out = 0, during_read = 0;
    u8_live_writes = {};
    u8_replay_write_seq = 0, u8_replay_written.clear(), u8_replay_floor = 0;
    Host::stamp_at_marks = 0;
}
static uint64_t written_seq(uint64_t page) {
    const auto r = u8_replay_written.find((uint32_t)page);
    return r == u8_replay_written.end() ? 0 : r->second;
}
static bool read_ok(uint64_t at, uint64_t n = 4) {
    uint8_t b[8192];
    return memory_u8_read(kLo + at, b, n);
}

int main() {
    // (a page no capture holds, unwritten since: read from guest memory as it is)
    reset();
    uint8_t b[8] = {};
    CHECK(memory_u8_read(kLo + 16, b, 4) && b[0] == 7 && left_out == 0);

    // (the game wrote it after the submit, before the replay read it: its mark is set, and a native draw's mirror has the
    // copy synced before. Left out for this submission: the next capture copies the page)
    reset();
    guest[16] = 9, marks[0] = 1;
    CHECK(!read_ok(16) && left_out == 1);
    CHECK(!read_ok(4096 - 2, 4));   // (a read across two pages: the marked one counts)

    // (the mark taken by a capture made since, not yet taken by the replay)
    reset();
    guest[16] = 9;
    captures.push_back(std::make_unique<Capture>(Capture{{(uint32_t)(kLo >> 12) + 2, (uint32_t)(kLo >> 12)}}));
    std::sort(captures.back()->pages.begin(), captures.back()->pages.end());
    CHECK(!read_ok(16));
    CHECK(read_ok(4096 + 16));   // (a page that capture does not hold)

    // (a capture whose scan took the mark, still copying its pages, not queued yet: only the pages it took count)
    reset();
    scanned_unqueued.push_back({5, {(uint32_t)(kLo >> 12)}});
    CHECK(!read_ok(16));
    CHECK(read_ok(4096 + 16));

    // (and that capture queued by the game's thread between the read's look at the scans and its look in the queue)
    reset();
    scanned_unqueued.push_back({5, {(uint32_t)(kLo >> 12)}});
    step_at_lock(2, [] { captures.push_back(std::make_unique<Capture>(Capture{scanned_unqueued[0].second})), scanned_unqueued.clear(); });
    CHECK(!read_ok(16));
    step_at_lock(0, nullptr);

    // (a capture taken from the queue, its pages not stamped yet)
    reset();
    captures_taking = 1;
    CHECK(!read_ok(16));

    // (a page stamped while the checks run: a capture taken on another thread, out of the queue before it was looked in)
    reset();
    Host::stamp_at_marks = 1;
    CHECK(!read_ok(16));

    // (a page whose generation changed across the read: a take or a stamp between the read and the checks)
    reset();
    during_read = 1;
    CHECK(!read_ok(16));

    // (a page a kept capture holds: its copy is what the submission saw, whatever the game wrote since)
    reset();
    kept[0].gen = 1, std::memset(kept[0].bytes, 3, 4096), guest[16] = 9, marks[0] = 1;
    CHECK(memory_u8_read(kLo + 16, b, 4) && b[0] == 3 && left_out == 0);

    // (the replay's own write on the CPU: guest memory holds what the console's GPU wrote before the draw, and its mark and
    // a capture made since are the replay's)
    reset();
    const uint8_t five[4] = {5, 5, 5, 5};
    host_writes(kLo + 16, five, 4);
    memory_u8_patch(kLo + 16, five, 4);
    captures.push_back(std::make_unique<Capture>(Capture{{(uint32_t)(kLo >> 12)}}));
    CHECK(memory_u8_read(kLo + 16, b, 4) && b[0] == 5 && left_out == 0);
    gens[0]++;   // (stamped since: a later write is not the replay's)
    CHECK(!read_ok(16));

    // (the replay's write vouches for its own bytes only: a game store elsewhere on the page after the submit is not
    // exempt, though the page's mark is the replay's too. BeanBot's F10 on #3614)
    reset();
    host_writes(kLo + 16, five, 4);
    memory_u8_patch(kLo + 16, five, 4);
    guest[200] = 9;
    CHECK(!read_ok(200));
    CHECK(!read_ok(14, 4));   // (a read reaching past the replay's bytes)
    guest[16] = 9;            // (a game store over the replay's word after it: the draw saw the replay's)
    CHECK(memory_u8_read(kLo + 16, b, 4) && b[0] == 5 && b[3] == 5);

    // (bytes the replay wrote before a stamp vouch for nothing after it, though it wrote the page again since)
    reset();
    host_writes(kLo + 16, five, 4);
    memory_u8_patch(kLo + 16, five, 4);
    gens[0]++;
    host_writes(kLo + 100, five, 4);
    memory_u8_patch(kLo + 100, five, 4);
    guest[16] = 9;   // (the game's, after the submit)
    CHECK(!read_ok(16));
    CHECK(memory_u8_read(kLo + 100, b, 4) && b[0] == 5);

    // (at capacity, the pages restamped since are let go first, their bytes with them; and all, when too few are)
    reset();
    for (uint64_t p = 0; p < 4; p++) host_writes(kLo + p * 4096 + 16, five, 4), memory_u8_patch(kLo + p * 4096 + 16, five, 4);
    gens[0]++, gens[1]++;
    host_writes(kLo + 4 * 4096 + 16, five, 4), memory_u8_patch(kLo + 4 * 4096 + 16, five, 4);
    CHECK(!u8_live_writes.patched((kLo >> 12) + 0) && !u8_live_writes.patched((kLo >> 12) + 1));
    CHECK(u8_replay_pages.size() == 3 && u8_live_writes.patched((kLo >> 12) + 2));
    CHECK(read_ok(2 * 4096 + 16));
    host_writes(kLo + 5 * 4096 + 16, five, 4), memory_u8_patch(kLo + 5 * 4096 + 16, five, 4);
    host_writes(kLo + 6 * 4096 + 16, five, 4), memory_u8_patch(kLo + 6 * 4096 + 16, five, 4);
    CHECK(u8_replay_pages.size() == 1 && !u8_live_writes.patched((kLo >> 12) + 2));
    CHECK(!read_ok(2 * 4096 + 16));

    // (each write of the replay's numbered, by page: a page's copies made before it and after differ by the replay's bytes,
    // not the CPU's, and take_capture's comparison asks. Past kU8ReplayWritten pages, a floor: older copies ask no more)
    reset();
    memory_u8_patch(kLo + 16, five, 4);
    memory_u8_patch(kLo + 4096 - 2, five, 4);   // (across two pages: one number)
    CHECK(u8_replay_write_seq == 2 && written_seq(kLo >> 12) == 2);
    CHECK(written_seq((kLo >> 12) + 1) == 2 && u8_replay_floor == 0);
    for (uint64_t p = 2; p < 7; p++) memory_u8_patch(kLo + p * 4096 + 16, five, 4);
    CHECK(u8_replay_write_seq == 7 && u8_replay_written.size() == 1 && u8_replay_floor == 7);
    memory_u8_patch(kLo + 6 * 4096 + 16, five, 4);   // (a page it holds: no floor)
    CHECK(u8_replay_written.size() == 1 && u8_replay_floor == 7);

    // (a card with 8-bit index buffers does not widen: the replay's writes are not kept for it)
    reset();
    dev.index_uint8 = true;
    memory_u8_patch(kLo + 16, five, 4);
    CHECK(u8_replay_pages.empty() && u8_replay_written.empty() && u8_replay_write_seq == 0);
    dev.index_uint8 = false;

    if (fails) std::printf("%d failed\n", fails);
    return fails ? 1 : 0;
}
