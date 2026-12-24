// A submit's capture (capture_scan, the game's thread) never misses a page the collection (memory_collect_written, the
// render thread) is marking again: the capture let in at each end of the collection's window, with stand-ins for the
// host's marks, must hold the captured page and clear its mark (Kokiri's ground mist gone for a frame). vk_memory.cpp, cut.
#include "check.h"
#include "gpu/vk/tex_move.h"
#include "std_all.h"
#include <utility>
#include <atomic>
#include <condition_variable>
#include <deque>
#include <iterator>
[[noreturn]] void fail(int line, const char* what) {   // (_Exit: the other thread may still be waiting)
    std::fprintf(stderr, "FAIL:%d %s\n", line, what);
    std::fflush(nullptr);
    std::_Exit(1);
}
#define EXPECT(x) do { if (!(x)) fail(__LINE__, #x); } while (0)
constexpr uint64_t kPageShift = 12;
constexpr uint64_t kTestPages = 64;
uint8_t guest_mem[kTestPages << kPageShift];
uint8_t marks[kTestPages];
enum Enter { kAfterTake, kAtRemark };
Enter enter = kAfterTake;
std::mutex step_mu;
std::condition_variable step_cv;
int step = 0;                 // (1: the collection is inside its window, the capture may scan; 2: it has scanned)
bool capture_waits = false;   // (the capture found collect_mu held while the collection was inside its window)
void hold_window() {          // (the collection: let the capture in, and go on once it has scanned or waits for us)
    std::unique_lock lk(step_mu);
    step = 1;
    step_cv.notify_all();
    EXPECT(step_cv.wait_for(lk, std::chrono::seconds(20), [] { return step == 2 || capture_waits; }));
}
struct ProbeMutex {
    std::mutex m;
    std::atomic<bool> held{false};
    void lock() {
        take();
        held = true;
    }
    void take() {
        if (m.try_lock()) return;
        {
            std::lock_guard lk(step_mu);
            if (step == 1) capture_waits = true;
        }
        step_cv.notify_all();
        m.lock();
    }
    void unlock() { held = false, m.unlock(); }
};
ProbeMutex collect_mu;
int64_t take_marks(uint64_t p0, uint64_t p1, uint32_t** pages) {
    uint32_t* out = (uint32_t*)std::malloc(kTestPages * sizeof(uint32_t));
    int64_t n = 0;
    for (uint64_t p = p0; p < p1 && p < kTestPages; p++)
        if (__atomic_exchange_n(&marks[p], 0, __ATOMIC_ACQ_REL)) out[n++] = (uint32_t)p;
    *pages = out;
    return n;
}
int64_t host_collect_written(uint32_t** pages) {
    const int64_t n = take_marks(0, kTestPages, pages);
    if (enter == kAfterTake) hold_window();   // (every mark taken, none set again yet)
    return n;
}
int64_t host_collect_written_in(const uint64_t (*ranges)[2], int n, uint32_t** pages) {
    EXPECT(n == 1);
    return take_marks(ranges[0][0] >> kPageShift, (ranges[0][1] + 4095) >> kPageShift, pages);
}
uint8_t* host_gpu_ptr(uint64_t gpu, uint64_t* avail) {
    if (gpu >= sizeof guest_mem) return nullptr;
    *avail = sizeof guest_mem - gpu;
    return guest_mem + gpu;
}
void host_mark_written(const void* p, uint64_t n) {
    if (enter == kAtRemark) hold_window();    // (the captured page's mark not set again yet)
    const uint64_t a = (uint64_t)((const uint8_t*)p - guest_mem);
    for (uint64_t q = a >> kPageShift; q <= (a + n - 1) >> kPageShift && q < kTestPages; q++)
        __atomic_store_n(&marks[q], 1, __ATOMIC_RELEASE);
}
void host_mark_older(const void* p) { host_mark_written(p, 1); }
void host_free_pages(uint32_t* pages) { std::free(pages); }
struct Host {
    uint8_t* (*gpu_ptr)(uint64_t gpu, uint64_t* avail);
    int64_t (*collect_written)(uint32_t** pages);
    void (*free_pages)(uint32_t* pages);
    void (*mark_written)(const void* p, uint64_t n);
    int64_t (*collect_written_in)(const uint64_t (*ranges)[2], int n, uint32_t** pages);
    void (*mark_older)(const void* p);
};
const Host host_fns{host_gpu_ptr, host_collect_written, host_free_pages, host_mark_written, host_collect_written_in, host_mark_older};
const Host* host = &host_fns;
uint32_t gen_now = 1;
uint64_t pages_collected = 0;
uint32_t stamped[kTestPages];
void stamp_page(uint64_t p, uint32_t g) {
    if (p < kTestPages) stamped[p] = g;
}
const std::vector<std::pair<uint64_t, uint64_t>> captured{{8 << kPageShift, 16 << kPageShift}};   // (pages 8-15)
const std::vector<std::pair<uint64_t, uint64_t>>& capture_ranges_merged() { return captured; }
void cap_view_bump() {}
void shadow_written_collected(const uint32_t*, int64_t) {}
uint32_t early_check_collect_begin() { return 0; }   // (RX_VK_LOG_EARLY_CHECK off)
void early_check_cpu_pages(const uint32_t*, int64_t, bool, uint32_t) {}
struct { bool index_uint8 = false; } dev;
std::vector<std::pair<uint64_t, std::vector<uint32_t>>> scanned_unqueued;   // (memory_u8_read's: a scan's pages)
tex_move::Watches move_watches;   // (the game's compaction: no texture is moving here)
void memory_moves_stamp() {}
struct ListMutex {
    std::mutex m;
    bool in_collect = false;   // (collect_mu was held when this was taken last)
    void lock() { m.lock(), in_collect = collect_mu.held; }
    void unlock() { m.unlock(); }
};
ListMutex scanned_mu;
struct Capture { uint64_t begun, check_seq; };
std::mutex cap_mu;
std::deque<std::unique_ptr<Capture>> captures;
struct Checker { uint64_t capture_made() { return 0; } };
Checker mem_checker() { return {}; }
bool mem_check_on() { return false; }
uint64_t mem_check_made_seq = 0;
std::unique_ptr<Capture> capture_make(bool = false) { return std::make_unique<Capture>(Capture{8, 0}); }   // (its scan's pages: number 8's)
std::vector<std::pair<uint64_t, uint64_t>> scanned_ranges;
bool scan_since_collect = false;
std::vector<std::pair<uint32_t, uint64_t>> older_found;
constexpr uint32_t kOlderMark = 1u << 31;
#include "cut/late_rangewalk.inc"
;
#include "cut/collect_window.inc"
void run(Enter e, const char* when) {
    enter = e;
    step = 0;
    capture_waits = false;
    gen_now = 1;
    std::fill(std::begin(marks), std::end(marks), 0);
    std::fill(std::begin(stamped), std::end(stamped), 0);
    marks[9] = 1;    // (the CPU wrote page 9, in the captured ranges, and page 20, outside them, before the submit)
    marks[20] = 1;
    std::vector<uint32_t> got;
    std::thread capture([&got] {   // (the game's thread: the submit's capture, while the collection is in its window)
        {
            std::unique_lock lk(step_mu);
            EXPECT(step_cv.wait_for(lk, std::chrono::seconds(20), [] { return step >= 1; }));
        }
        uint32_t* pages = nullptr;
        const int64_t n = capture_scan(captured, &pages);
        if (n > 0) got.assign(pages, pages + n);
        if (pages) host_free_pages(pages);
        std::lock_guard lk(step_mu);
        step = 2;
        step_cv.notify_all();
    });
    memory_collect_written();   // (the render thread)
    {
        std::lock_guard lk(step_mu);
        EXPECT(step >= 1);   // (the collection came to the point the capture is let in at)
    }
    capture.join();
    const bool has9 = std::find(got.begin(), got.end(), 9u) != got.end();
    (void)when;
    EXPECT(has9);                                                  // (written before the capture began: in it)
    EXPECT(!marks[9]);                                             // (taken once, by this capture)
    EXPECT(std::find(got.begin(), got.end(), 20u) == got.end());   // (outside the captured ranges)
    EXPECT(stamped[20] == gen_now && gen_now == 2);                // (the collection's own page, stamped)
    EXPECT(!marks[20] && stamped[9] == 0);
}

TEST_CASE("a capture's scan leaves its pages where a widening's read finds them, under the lock it took the marks under") {
    std::fill(std::begin(marks), std::end(marks), 0);
    marks[9] = marks[11] = 1;
    scanned_unqueued.clear();
    uint32_t* pages = nullptr;
    CHECK(capture_scan(captured, &pages, 5) == 2);
    CHECK(scanned_mu.in_collect);   // (or a reader, which holds collect_mu, finds neither the mark nor the page here)
    host_free_pages(pages);
    REQUIRE(scanned_unqueued.size() == 1);
    CHECK((scanned_unqueued[0].first == 5 && scanned_unqueued[0].second == std::vector<uint32_t>{9, 11}));
    // (the capture taken, back in the spares, and made again by the game's thread before the replay's thread lets the first
    // one's pages go: the second scan's pages stay, under its own number)
    marks[12] = 1;
    CHECK(capture_scan(captured, &pages, 6) == 1);
    host_free_pages(pages);
    scanned_queued(5);
    REQUIRE(scanned_unqueued.size() == 1);
    CHECK((scanned_unqueued[0].first == 6 && scanned_unqueued[0].second == std::vector<uint32_t>{12}));
    scanned_queued(6);
    CHECK(scanned_unqueued.empty());
    marks[9] = 1, dev.index_uint8 = true;   // (a card with 8-bit index buffers widens nothing, but its write-backs look here too)
    CHECK(capture_scan(captured, &pages, 7) == 1);
    host_free_pages(pages);
    CHECK(scanned_unqueued.size() == 1);
    scanned_queued(7);
    CHECK(scanned_unqueued.empty());
    dev.index_uint8 = false;
}

TEST_CASE("a submit lets its scan's pages go without waiting for a collection, once its capture is queued") {
    const auto soon = [](auto&& so) {   // (5 s at most: a wait that never ends is what this looks for)
        for (int i = 0; i < 5000 && !so(); i++) std::this_thread::sleep_for(std::chrono::milliseconds(1));
        return so();
    };
    const auto queued = [] { std::lock_guard lk(cap_mu); return captures.size() == 1; };
    captures.clear();
    scanned_unqueued.assign(1, {8, {9}});
    std::atomic<bool> done{false};
    std::thread submit;
    {
        std::lock_guard collecting(collect_mu);
        submit = std::thread([&] { memory_capture_submit(), done = true; });
        CHECK(soon([&] { return done.load(); }));
    }
    submit.join();
    CHECK((queued() && scanned_unqueued.empty()));
    // (a reader is at the list: the capture is in the queue already, where the reader looks next)
    captures.clear();
    scanned_unqueued.assign(1, {8, {9}});
    {
        std::lock_guard reading(scanned_mu);
        submit = std::thread([] { memory_capture_submit(); });
        CHECK(soon(queued));
    }
    submit.join();
    CHECK(scanned_unqueued.empty());
}

TEST_CASE("the capture holds the page the collection was marking again, at both ends of the window") {
    run(kAfterTake, "just after the collection took the marks");
    run(kAtRemark, "as the collection marked the captured page again");
}
