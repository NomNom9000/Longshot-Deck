// RX_VK_MEM_CHECK's rules (mem_check.h) driven with made-up events, and its hooks in the renderer, each behind the switch.
#include "self_run.h"
#include "source_text.h"
#include "std_all.h"
#include <sstream>
#include "gpu/vk/mem_check.h"
using namespace mem_check;
#define NEED(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)
static std::vector<std::string> lines;
static void log_line(const char* line) { lines.push_back(line); }
// (only this kind was counted, n times)
static void only(Check& c, Kind k, uint64_t n) {
    for (int i = 0; i < kKinds; i++) NEED(c.count((Kind)i) == (i == k ? n : 0));
    NEED(c.violations() == n);
}
static uint64_t lives(Check& c) {
    uint64_t n = 0;
    for (int i = 0; i < kLives; i++) n += c.live((Live)i);
    return n;
}
// (one page taken by a capture: copied or not, late or not, made with the GPU at `done`)
static void take_page(Check& c, uint32_t page, bool copied, bool late, uint64_t done) {
    const uint32_t zero = 0;
    c.take_pages(&page, 1, &page, copied ? 1 : 0, &zero, late ? 1 : 0, done);
}
// (a page of 1024 words, all `fill`, and one word of it set)
struct Page {
    uint8_t b[kPage];
    explicit Page(uint32_t fill = 0) {
        for (size_t i = 0; i < kPage / 4; i++) std::memcpy(b + i * 4, &fill, 4);
    }
    Page& word(size_t i, uint32_t v) {
        std::memcpy(b + i * 4, &v, 4);
        return *this;
    }
};

static int fixture_main([[maybe_unused]] int argc, [[maybe_unused]] char** argv) {
    {   // nothing broken: submits whose takes match, between recordings, syncs from captures that hold the GPU's words
        Check c(log_line);
        int64_t now = 0;
        for (uint64_t v = 1; v <= 50; v++) {
            const uint64_t seq = c.capture_made();
            NEED(seq == v);
            c.take(seq, true, seq, false, v);
            take_page(c, 100, true, false, v - 1);       // (made with every earlier submission done on the GPU)
            c.collect(false, v);
            NEED(c.sync_page(100, true, 0x64000).mask == 0);   // (the sync, from the capture just taken)
            NEED(c.sync_page(200, true, 0x64000).mask == 0);   // (a page nothing was ever noted for)
            c.gpu_wrote(100, 101, v);                    // (then the recording's GPU work writes the page)
            c.submit(v * 3, now += 1000000);
        }
        c.take(0, true, 0, false, 51);                   // (a submit with captures off: none made, none taken)
        only(c, kKinds, 0);
        NEED(lives(c) == 0 && c.unpaired_takes() == 0);
        NEED(c.candidates(kSyncOverGpu) == 0 && c.candidates(kSyncOverGpuOnly) == 0);
        NEED(lines.empty());
    }
    {   // a capture taken while a recording is open
        Check c;
        c.take(c.capture_made(), true, 1, true, 7);
        only(c, kTakeOpen, 1);
    }
    {   // the written pages collected while a recording is open
        Check c;
        c.collect(false, 7);
        only(c, kKinds, 0);
        c.collect(true, 8);
        only(c, kCollectOpen, 1);
    }
    {   // the take's capture is not its submit's
        Check c;
        const uint64_t a = c.capture_made(), b = c.capture_made();
        c.take(b, true, a, false, 1);                    // (another submit's)
        only(c, kSeqMismatch, 1);
        c.take(0, true, b, false, 2);                    // (the queue was empty)
        only(c, kSeqMismatch, 2);
        c.take(a, true, 0, false, 3);                    // (its submit made none, and it took one)
        only(c, kSeqMismatch, 3);
        c.take(b, false, 0, false, 4);                   // (a take nobody said what to expect of: counted apart)
        only(c, kSeqMismatch, 3);
        NEED(c.unpaired_takes() == 1);
    }
    {   // a capture made with no take: every later take is one behind, which only the numbers show
        Check c;
        std::deque<uint64_t> queue;
        queue.push_back(c.capture_made());               // (a capture whose submission never takes it)
        for (uint64_t v = 1; v <= 5; v++) {
            const uint64_t mine = c.capture_made();
            queue.push_back(mine);
            const uint64_t got = queue.front();
            queue.pop_front();
            c.take(got, true, mine, false, v);
        }
        only(c, kSeqMismatch, 5);
    }
    {   // replaced_words: a word the copy holds as the last sync left it, that the mirror held differently; only in [lo, hi), whole words
        const Page prev(0x11111111);
        Page cur(0x11111111), mirror(0x11111111);
        size_t first = 99;
        NEED(replaced_words(prev.b, cur.b, mirror.b, 0, kPage, &first) == 0);
        mirror.word(5, 0x99999999);                      // (the GPU's word)
        NEED(replaced_words(prev.b, cur.b, mirror.b, 0, kPage, &first) == 1 && first == 20);
        cur.word(5, 0x22222222);                         // (the CPU gave that word another value: its word wins, nothing counted)
        NEED(replaced_words(prev.b, cur.b, mirror.b, 0, kPage, &first) == 0);
        cur.word(5, 0x11111111);
        mirror.word(900, 0x77777777);
        NEED(replaced_words(prev.b, cur.b, mirror.b, 0, kPage, &first) == 2 && first == 20);
        NEED(replaced_words(prev.b, cur.b, mirror.b, 24, kPage, &first) == 1 && first == 3600);   // (the sync began past word 5)
        NEED(replaced_words(prev.b, cur.b, mirror.b, 24, 3600, &first) == 0);                     // (and ended before word 900)
        NEED(replaced_words(prev.b, cur.b, mirror.b, 22, 24, &first) == 0);                       // (word 5 only in part)
    }
    {   // a sync of a capture's page over a GPU write newer than the capture: a candidate, a break by its bytes
        Check c;
        c.gpu_wrote(7, 7, 10, kWriterProgram, 0xabc);    // (submission 10 is recorded: a program writes page 7)
        take_page(c, 7, true, false, 8);                 // (the next capture was made with the GPU at 8, the page not late)
        Cand k = c.sync_page(7, true, 0x7000);
        NEED(k.mask == kCandGpu && k.gpu_value == 10 && k.cap_done == 8 && k.writer == kWriterProgram && k.writer_key == 0xabc);
        only(c, kKinds, 0);                              // (a candidate is not a break)
        const Page first_copy(0x11111111);
        Page got;
        NEED(!c.exchange(7, first_copy.b, got.b));      // (the page's first sync: nothing to compare it with)
        c.judged(7, k, 0x7000, false, got.b, first_copy.b, first_copy.b, 0, kPage, "");
        only(c, kKinds, 0);
        NEED(c.not_judged(kSyncOverGpu) == 1 && c.same(kSyncOverGpu) == 0);
        // (the next one: the CPU changed word 0; the GPU had written word 5 in the mirror, and the sync puts the old one back)
        Page cur(0x11111111), mirror(0x11111111);
        cur.word(0, 0x22222222), mirror.word(5, 0x99999999);
        k = c.sync_page(7, true, 0x7000);
        NEED(k.mask == (kCandGpu | kCandWatched));
        NEED(c.exchange(7, cur.b, got.b) && !std::memcmp(got.b, first_copy.b, kPage));
        c.judged(7, k, 0x7000, true, got.b, cur.b, mirror.b, 0, kPage, "a made-up page");
        only(c, kSyncOverGpu, 1);
        // (and one that loses nothing: the mirror has what the last sync put there; the CPU changed word 1)
        Page next = cur;
        next.word(1, 0x33333333);
        k = c.sync_page(7, true, 0x7000);
        NEED(c.exchange(7, next.b, got.b) && !std::memcmp(got.b, cur.b, kPage));
        c.judged(7, k, 0x7000, true, got.b, next.b, cur.b, 0, kPage, "");
        only(c, kSyncOverGpu, 1);
        NEED(c.same(kSyncOverGpu) == 1 && c.candidates(kSyncOverGpu) == 3);
        c.unjudged(k, kWhyPending);                      // (no read-back of the mirror: too many waiting)
        NEED(c.not_judged(kSyncOverGpu) == 2);
        NEED(c.not_judged(kSyncOverGpu, kWhyFirst) == 1 && c.not_judged(kSyncOverGpu, kWhyPending) == 1);
        NEED(c.not_judged(kSyncOverGpu, kWhyFollowed) == 0 && c.not_judged(kSyncOverGpu, kWhyOther) == 0);
        c.judged(7, k, 0x7000, -1, got.b, next.b, cur.b, 0, kPage, "");   // (a page past the ones followed)
        NEED(c.not_judged(kSyncOverGpu, kWhyFollowed) == 1);
        c.unbound(k);                                    // (a sparse mirror's block with no memory: nothing to lose)
        NEED(c.same(kSyncOverGpu) == 2 && c.unbound_pages(kSyncOverGpu) == 1);
        // (how a candidate came to be one is counted by path, and is no break)
        c.candidate_path(7, k, 0x7000, kPathNoWriteBack, "");
        c.candidate_path(7, k, 0x7000, kPathInPlace, "");
        c.candidate_path(7, k, 0x7000, kPathInPlace, "");
        NEED(c.path_count(kPathNoWriteBack) == 1 && c.path_count(kPathInPlace) == 2 && c.path_count(kPathMirror) == 0);
        // (no candidate: from live memory; the page late in its capture; a capture made with submission 10 done)
        NEED(!(c.sync_page(7, false, 0x7000).mask & kCandGpu));
        take_page(c, 7, true, true, 8);
        NEED(!(c.sync_page(7, true, 0x7000).mask & kCandGpu));
        take_page(c, 7, true, false, 10);
        NEED(!(c.sync_page(7, true, 0x7000).mask & kCandGpu));
        c.gpu_wrote(7, 7, 12);                           // (and written again after that capture)
        NEED(c.sync_page(7, true, 0x7000).mask & kCandGpu);
        NEED(c.candidates(kSyncOverGpu) == 4);
        only(c, kSyncOverGpu, 1);
    }
    {   // RX_VK_LATE_BY_PART: a page not late because its write-back's part was done at the capture is still a candidate,
        // judged by its bytes; the capture's view of the recordings' timeline comes back with it, and a word replaced on
        // one the renderer said came by that path is counted apart (the rule's), on no other path
        Check c;
        c.gpu_wrote(7, 7, 10);                           // (submission 10 writes page 7 back)
        const uint32_t page = 7, zero = 0;
        c.take_pages(&page, 1, &page, 1, &zero, 0, 8, 41);   // (made with the GPU at 8 and the recordings' timeline at 41)
        Cand k = c.sync_page(7, true, 0x7000);
        NEED(k.mask == kCandGpu && k.cap_done == 8 && k.cap_reached == 41 && k.path == -1);
        take_page(c, 7, true, false, 8);                 // (and one with the rule off: no timeline handed in)
        NEED(c.sync_page(7, true, 0x7000).cap_reached == 0);
        const Page first_copy(0x11111111);
        Page got, cur(0x11111111), mirror(0x11111111);
        mirror.word(5, 0x99999999);                      // (the GPU's word, which the copy did not hold)
        c.exchange(7, first_copy.b, got.b);
        k.path = kPathMirror;
        c.candidate_path(7, k, 0x7000, kPathMirror, "");
        NEED(c.exchange(7, cur.b, got.b));
        c.judged(7, k, 0x7000, true, got.b, cur.b, mirror.b, 0, kPage, "");
        NEED(c.count(kSyncOverGpu) == 1 && c.by_part_replaced() == 0);
        k.path = kPathByPart;
        c.candidate_path(7, k, 0x7000, kPathByPart, "");
        NEED(c.exchange(7, cur.b, got.b));
        c.judged(7, k, 0x7000, true, got.b, cur.b, mirror.b, 0, kPage, "");
        NEED(c.count(kSyncOverGpu) == 2 && c.by_part_replaced() == 1);
        mirror.word(5, 0x11111111);                      // (the copy held the GPU's words: nothing replaced)
        NEED(c.exchange(7, cur.b, got.b));
        c.judged(7, k, 0x7000, true, got.b, cur.b, mirror.b, 0, kPage, "");
        NEED(c.by_part_replaced() == 1 && c.same(kSyncOverGpu) == 1);
        NEED(c.path_count(kPathByPart) == 1 && c.path_count(kPathMirror) == 1);
        NEED(c.summary(1, 1).find("1 mirror write-back not late, 1 by a part done at the capture (1 replaced))") != std::string::npos);
    }
    {   // a sync over a page the GPU wrote through a pointer
        Check c;
        c.gpu_only(3, 4);
        NEED(c.sync_page(5, false, 0x3000).mask == 0);
        Cand k = c.sync_page(3, false, 0x3000);
        NEED(k.mask == kCandGpuOnly);
        const Page a(0x44444444);
        Page got, mirror(0x44444444);
        NEED(!c.exchange(3, a.b, got.b));
        k = c.sync_page(3, false, 0x3000);
        NEED(k.mask == (kCandGpuOnly | kCandWatched) && c.exchange(3, a.b, got.b));
        c.judged(3, k, 0x3000, true, got.b, a.b, mirror.b, 0, kPage, "");   // (the mirror had the same bytes)
        only(c, kKinds, 0);
        NEED(c.same(kSyncOverGpuOnly) == 1);
        mirror.word(77, 0x12345678);                     // (the GPU's record, in the mirror alone)
        k = c.sync_page(3, false, 0x3000);
        NEED(c.exchange(3, a.b, got.b));
        c.judged(3, k, 0x3000, true, got.b, a.b, mirror.b, 0, kPage, "");
        only(c, kSyncOverGpuOnly, 1);
        NEED(c.candidates(kSyncOverGpuOnly) == 3);
        NEED(!k.gpu_stamp && c.certain(kSyncOverGpuOnly) == 0);   // (no stamp of the GPU's was said for the page)
        // (the certain case: synced from live memory, dirty by the GPU's own stamp alone. A capture's page, or a page
        // stamped since, was written by the CPU: its replaced words may be the CPU's own)
        c.gpu_wrote(3, 3, 60, kWriterUnknown, 0, 500);   // (the renderer stamped the page with generation 500 for this write)
        NEED(!c.sync_page(3, true, 0x3000, 500).gpu_stamp && !c.sync_page(3, false, 0x3000, 501).gpu_stamp);
        NEED(!c.sync_page(3, false, 0x3000).gpu_stamp);
        k = c.sync_page(3, false, 0x3000, 500);
        NEED(k.gpu_stamp);
        c.judged(3, k, 0x3000, true, got.b, a.b, mirror.b, 0, kPage, "");
        only(c, kSyncOverGpuOnly, 2);
        NEED(c.certain(kSyncOverGpuOnly) == 1 && c.certain(kSyncOverGpu) == 0);
        NEED(c.summary(1, 1).find("sync_over_gpu_only: 2 replaced (a loss or the CPU's reset; 1 on a page no CPU write made dirty), 1 "
                                   "same") != std::string::npos);
        // (a write too large to note page by page keeps its stamp too)
        c.gpu_only(100000, 100000 + Check::kMaxRangePages);
        c.gpu_wrote(100000, 100000 + Check::kMaxRangePages, 61, kWriterUnknown, 0, 700);
        NEED(c.sync_page(100005, false, 0).gpu_stamp == false);
        NEED(c.sync_page(100005, false, 0, 700).gpu_stamp);
    }
    {   // the live reads, by cause; none of them is a break of the other rules; the pages found late at the replay
        Check c;
        c.live_read(1, 5, 0, false);
        NEED(c.live(kLiveNeverCaptured) == 1 && lives(c) == 1);
        c.live_read(1, 9, 5, true);
        NEED(c.live(kLiveWrittenSince) == 1 && lives(c) == 2);
        c.live_read(1, 5, 5, false);
        NEED(c.live(kLiveRetired) == 1 && lives(c) == 3);
        take_page(c, 2, false, false, 0);                // (stamped by its capture, not copied)
        c.live_read(2, 9, 0, false);
        NEED(c.live(kLiveNotCopied) == 1 && lives(c) == 4);
        take_page(c, 2, true, false, 0);                 // (copied by a later one, then written again)
        c.live_read(2, 0x100000000cull, 0x100000000bull, true);   // (generations past 32 bits)
        NEED(c.live(kLiveWrittenSince) == 2 && lives(c) == 5);
        c.late_at_replay(3);
        NEED(c.late_at_replay_pages() == 3);
        only(c, kKinds, 0);
    }
    {   // the generation counter: past 32 bits is no step back; a step back is counted
        Check c;
        c.submit(4294967290ull, 1);
        c.submit(4294967400ull, 2);
        only(c, kKinds, 0);
        c.submit(17, 3);
        only(c, kGenBack, 1);
    }
    {   // a GPU write too large to note page by page is kept as a range, and its pages are candidates like the others
        Check c;
        c.gpu_wrote(0, Check::kMaxRangePages, 3, kWriterProgram, 0x77);
        NEED(c.tracked() == 0);
        NEED(c.sync_page(6, true, 0).mask == 0);        // (not captured: no candidate for a capture's sync)
        take_page(c, 6, true, false, 2);                 // (captured with the GPU at 2: the range's write, in 3, is newer)
        Cand k = c.sync_page(6, true, 0);
        NEED(k.mask == kCandGpu && k.gpu_value == 3 && k.writer == kWriterProgram && k.writer_key == 0x77);
        take_page(c, 6, true, false, 3);
        NEED(c.sync_page(6, true, 0).mask == 0);
        c.gpu_only(0, Check::kMaxRangePages);            // (the same range, written through a pointer)
        NEED(c.sync_page(9000, false, 0).mask == kCandGpuOnly);
        NEED(c.sync_page(Check::kMaxRangePages + 1, false, 0).mask == 0);   // (past its end)
        NEED(c.tracked() == 1);
        NEED(c.summary(1, 1).find("1 large ranges (0 table resets, 0 ranges too large to note)") != std::string::npos);
    }
    {   // the log: the first cases of a kind, then the count alone; the summary line every 600 submits
        lines.clear();
        Check c(log_line);
        for (int i = 0; i < 20; i++) c.collect(true, 100 + i);
        only(c, kCollectOpen, 20);
        NEED(lines.size() == Check::kLogFirst);
        NEED(lines[0].rfind("vk: mem check: collect_open #1: ", 0) == 0);
        NEED(lines[0].find("submission 100") != std::string::npos);
        c.gpu_only(3, 3);
        const Page a(0x44444444);
        Page got, mirror(0x44444444);
        mirror.word(2, 0x55555555);
        c.exchange(3, a.b, got.b);
        const Cand k = c.sync_page(3, false, 0x2000);
        c.exchange(3, a.b, got.b);
        c.judged(3, k, 0x2000, true, got.b, a.b, mirror.b, 0, kPage, "a made-up page");
        NEED(lines.size() == Check::kLogFirst + 1);
        NEED(lines.back().find("sync_over_gpu_only #1") != std::string::npos);
        NEED(lines.back().find("page 0x3000 (pool 0x2000) replaced 1 words") != std::string::npos);
        NEED(lines.back().find("first at +0x8: the mirror had 55555555, the copy has 44444444") != std::string::npos);
        NEED(lines.back().find("a made-up page") != std::string::npos);
        NEED(lines.back().find("a loss if the CPU did not write those words, its own write of the same value") != std::string::npos);
        c.candidate_path(7, k, 0x7000, kPathMirror, "a made-up page");
        NEED(lines.size() == Check::kLogFirst + 2);
        NEED(lines.back().rfind("vk: mem check: sync_over_gpu candidate (written back from a mirror since the capture, and not late) #1: "
                                 "page 0x7000 (pool 0x7000)", 0) == 0);
        lines.clear();
        for (uint32_t i = 1; i < Check::kSummaryEvery; i++) c.submit(i * 10, (int64_t)i * 1000000000);
        NEED(lines.empty());
        c.submit(6000, 600000000000ll);
        NEED(lines.size() == 1);
        NEED(lines[0].rfind("vk: mem check: 600 submits: ", 0) == 0);
        NEED(lines[0].find("collect_open 20,") != std::string::npos);
        NEED(lines[0].find("sync_over_gpu: 0 replaced (a loss or the CPU's reset; 0 on a page no CPU write made dirty), 0 same (0 unbound), 0 not judged (of 0 candidates; not judged: 0 first sync seen, "
                             "0 read-backs pending, 0 past the pages followed, 0 other; candidates by path: 0 no write-back, 0 in place, "
                             "1 mirror write-back not late, 0 by a part done at the capture (0 replaced))") != std::string::npos);
        NEED(lines[0].find("sync_over_gpu_only: 1 replaced (a loss or the CPU's reset; 0 on a page no CPU write made dirty), 0 same (0 unbound), "
                             "0 not judged (of 1 candidates;") != std::string::npos);
        NEED(lines.size() == 1);
        NEED(lines[0].find("gen 6000 (+5990, 10 a second)") != std::string::npos);
    }
    return 0;
}

static int run_case(const char* name) {
    char exe[] = "x";
    std::string n = name;
    char* argv[] = {exe, n.data(), nullptr};
    return fixture_main(n == "-" ? 1 : 2, argv);
}

TEST_CASE("the memory check's rules over made-up events") {
    struct Case { const char* name; std::vector<std::pair<const char*, const char*>> env; };
    const Case cases[] = {
        {"-", {}},
    };
    for (const Case& c : cases) {
        CAPTURE(c.name);
        std::vector<std::unique_ptr<ScopedEnv>> env;
        for (auto& [k, v] : c.env) {
            CAPTURE(k);
            env.push_back(std::make_unique<ScopedEnv>(k, v));
        }
        const SelfRun r = run_self(c.name);
        CHECK_MESSAGE(r.status == 0, r.out);
    }
}

TEST_CASE("RX_VK_MEM_CHECK's hooks: where the rules could break, each behind the switch") {
    const std::string memory = read_repo_file("gpu/vk/vk_memory.cpp"), replay = read_repo_file("gpu/vk/vk_replay.cpp");
    CHECK(src_has(memory, "static const bool on = env_on(\"RX_VK_MEM_CHECK\");"));
    struct Rule { const std::string* text; const char* fn; std::vector<const char*> has; };
    const Rule rules[] = {
        {&memory, "void capture_queue(std::unique_ptr<Capture> c) {", {"if (mem_check_on()) mem_check_made_seq = c ? (c->check_seq = mem_checker().capture_made()) : 0;"}},
        {&memory, "bool memory_take_capture(uint64_t value, uint64_t completed) {", {"if (mem_check_on()) mem_check_take(c.get(), value);"}},
        {&memory, "void mem_check_take(const Capture* c, uint64_t value) {", {"mem_check_recording_open()", "mem_checker().take_pages(", "c->late_done, c->late_reached);"}},
        {&memory, "bool memory_capture_now(uint64_t value, uint64_t completed) {", {"if (c && mem_check_on()) {", "mem_check_take(c.get(), value);"}},
        {&memory, "void memory_check_submit(uint64_t value) {", {"if (!mem_check_on()) return;", "mem_checker().collect(mem_check_recording_open(), value);", "mem_checker().submit(gen_now,"}},
        {&memory, "void memory_stamp_gpu(uint64_t guest, uint64_t size) {", {"if (mem_check_on()) mem_check_gpu_wrote(guest, size);"}},
        {&memory, "void mem_check_gpu_wrote(uint64_t guest, uint64_t size) {", {"page_gen(guest >> kPageShift)"}},
        {&memory, "void memory_note_gpu_write(uint64_t gpu, uint64_t size) {", {"if (mem_check_on()) mem_check_gpu_only(guest, size);"}},
        {&memory, "void mirror_sync(Pool& p) {",
         {"mem_check_sync(p, page, true, (const uint8_t*)b->second.map + (uint64_t)e.slot * 4096, pg);",
          "mem_check_sync(p, page, false, (const uint8_t*)host->guest_base() + (page << kPageShift), pg);",
          "mem_checker().live_read(page, pg, e.gen, e.gen && cap_bufs.count(e.gen));"}},
        {&memory, "void mem_check_sync(Pool& p, uint64_t page, bool from_capture, const uint8_t* src, uint64_t page_gen) {",
         {"mem_checker().sync_page(page, from_capture, p.lo, page_gen);", "mem_checker().exchange(page, pr.cur.data(), pr.prev.data());",
          "vkCmdCopyBuffer(upload_command_buffer(), p.mirror, probe_buf, 1, &c);", "pr.value = mem_rec_value;",
          "if (p.mirror && p.sparse && !sparse_has(p, ga0 - p.lo, gb0 - ga0)) {", "mem_checker().unbound(cand);",
          "mem_checker().candidate_path(page, cand, p.lo, path, what.c_str());", "by_part = late_landed_by_part(page, cand.cap_done, cand.cap_reached);"}},
        {&memory, "void mem_check_probes_resolve() {", {"probes.front().value <= mem_completed", "mem_checker().judged("}},
        {&replay, "void submit_q(const uint64_t* handles, int n, uint64_t queue) {", {"memory_check_expect_capture(memory_check_capture_seq());", "j.cap_seq = memory_check_capture_seq();"}},
        {&replay, "void event_signal_queued(uint64_t gpu, uint32_t value) {", {"j.cap_seq = memory_check_capture_seq();"}},
    };
    for (const Rule& r : rules) {
        CAPTURE(r.fn);
        const std::string b = src_block(*r.text, r.fn);
        for (const char* h : r.has) CHECK_MESSAGE(src_has(b, h), "lacks ", h);
    }
    const std::string take = src_block(memory, "bool memory_take_capture(uint64_t value, uint64_t completed) {");
    CHECK(src_at(take, "capture_late_at_replay(*c);") < src_at(take, "mem_check_take(c.get(), value);"));
    CHECK(src_at(take, "mem_check_take(") < src_at(take, "take_capture(std::move(c)"));
    const std::string sync = src_block(memory, "void mem_check_sync(Pool& p, uint64_t page, bool from_capture, const uint8_t* src, uint64_t page_gen) {");
    CHECK(src_at(sync, "cand.path = path;") < src_at(sync, "pr.cand = cand"));
    const std::string work = src_block(replay, "void submit_memory_work(uint64_t value) {");
    CHECK(src_at(work, "memory_collect_written();") < src_at(work, "memory_check_submit(value);"));
    CHECK(src_count(replay, "memory_check_expect_capture(j.cap_seq);") == 3);
    std::vector<std::string> inside;   // (every other call to the checker behind the switch, within three lines)
    for (const char* m : {"void mem_check_gpu_wrote(uint64_t guest, uint64_t size) {", "void mem_check_sync(Pool& p, uint64_t page, bool from_capture, const uint8_t* src, uint64_t page_gen) {",
                          "void mem_check_probes_resolve() {", "void capture_late_at_replay(Capture& c) {", "void mem_check_gpu_only(uint64_t guest, uint64_t size) {",
                          "void mem_check_take(const Capture* c, uint64_t value) {", "void memory_check_submit(uint64_t value) {", "bool memory_capture_now(uint64_t value, uint64_t completed) {"})
        inside.push_back(src_block(memory, m));
    std::vector<std::string> lines;
    std::stringstream in(memory);
    for (std::string l; std::getline(in, l);) lines.push_back(l);
    for (size_t i = 0; i < lines.size(); i++) {
        const std::string& l = lines[i];
        if (!src_has(l, "mem_checker().") || src_has(l, "mem_check_on()") || src_has(l, "void mem_check_") || src_has(l, "mem_check::Check& mem_checker() {")) continue;
        bool in_fn = false;
        for (const std::string& b : inside) in_fn |= src_has(b, l);
        if (in_fn) continue;
        std::string before;
        for (size_t k = i >= 3 ? i - 3 : 0; k < i; k++) before += lines[k] + "\n";
        CAPTURE(i + 1);
        CHECK(src_has(before, "if (mem_check_on()) {"));
    }
}

LS_SELF_MAIN(run_case)
