// A texture the game's heap compaction moved never shows other bytes than it would without its image kept (RX_VK_TEX_MOVES).
// The renderer's own functions: the taking of the write marks (capture_scan, memory_collect_written), the moves (memory_move_*,
// storage_moving_of, storage_moves_of, texture_created_of, texture_move_queued) and texture_moved. The game's memory, its
// compaction, the job queue, the stamping of a capture and a draw's upload are the check's. One script of random steps is
// played twice, with the images kept and with every moved texture made anew, as before: a draw that is right without the change
// has to be right with it. Not modelled: the GPU's writes, real threads (steps are whole; other threads' come between them).
#include "check.h"
#include "gpu/vk/tex_move.h"
#include "source_text.h"

#include "std_all.h"
#include <bit>

constexpr uint64_t kPageShift = 12, kPages = 1ull << 28, kRegionPages = 256;
constexpr uint64_t kCell = 1024, kHeap = 0x10aa400000ull, kHeapCells = 256, kWork = 0x1140400000ull, kWorkCells = 128;
void logf(const char*, ...) {}
bool env_on(const char*) { return false; }

// ---- guest memory: a number a KB, its write marks, and the generations the replay stamps ----
std::map<uint64_t, int> memory_now;   // (by address)
std::map<uint64_t, std::vector<std::pair<uint64_t, int>>> held;   // (what each address held, and since which step)
uint64_t now = 1;
void put(uint64_t at, int v) { memory_now[at] = v, held[at].push_back({++now, v}); }
/// Whether an address held v at some time from `since` on
bool held_since(uint64_t at, int v, uint64_t since) {
    const auto& h = held[at];
    if (h.empty() || h.front().first > since) if (v == 0) return true;
    for (size_t i = h.size(); i-- > 0;) {
        if (h[i].second == v) return true;
        if (h[i].first <= since) return false;
    }
    return false;
}
std::set<uint32_t> marks, marks_older;   // (a store's; no store's: a drawn picture written back, MkwVkHost.mark_older)
constexpr uint32_t kOlderMark = 1u << 31;
std::map<uint64_t, uint64_t> page_gens;
uint64_t gen_now = 1;
bool captured_heap = true, captured_work = true;
bool captured(uint64_t at) { return at >= kWork ? captured_work : captured_heap; }
void mark(uint64_t at) { marks.insert((uint32_t)(at >> kPageShift)); }
void mark_older(uint64_t at) { marks_older.insert((uint32_t)(at >> kPageShift)); }
std::set<uint32_t> marked_pages() {
    std::set<uint32_t> all = marks;
    return all.insert(marks_older.begin(), marks_older.end()), all;
}
struct Host {
    static int64_t give(std::vector<uint32_t>& v, uint32_t** pages) {
        *pages = (uint32_t*)malloc(v.size() * 4 + 4);
        for (size_t i = 0; i < v.size(); i++) (*pages)[i] = v[i] | (marks.count(v[i]) ? 0 : kOlderMark);
        for (uint32_t p : v) marks.erase(p), marks_older.erase(p);
        return (int64_t)v.size();
    }
    static int64_t collect(uint32_t** pages) {
        const auto all = marked_pages();
        std::vector<uint32_t> v(all.begin(), all.end());
        return give(v, pages);
    }
    static int64_t collect_in(const uint64_t (*r)[2], int n, uint32_t** pages) {
        std::vector<uint32_t> v;
        for (uint32_t p : marked_pages())
            for (int i = 0; i < n; i++)
                if (p >= (r[i][0] >> kPageShift) && p < ((r[i][1] + 4095) >> kPageShift)) {   // (every page the range touches)
                    v.push_back(p);
                    break;
                }
        return give(v, pages);
    }
    int64_t (*collect_written)(uint32_t**) = collect;
    int64_t (*collect_written_in)(const uint64_t (*)[2], int, uint32_t**) = collect_in;
    int (*page_written)(uint64_t) = [](uint64_t p) { return (int)(marks.count((uint32_t)p) | marks_older.count((uint32_t)p) << 1); };
    const uint8_t* (*gpu_ptr)(uint64_t, uint64_t*) = [](uint64_t at, uint64_t* n) { return *n = 4096, (const uint8_t*)(uintptr_t)at; };
    void (*mark_written)(const void*, uint64_t) = [](const void* p, uint64_t) { mark((uint64_t)(uintptr_t)p); };
    void (*mark_older)(const void*) = [](const void* p) { ::mark_older((uint64_t)(uintptr_t)p); };
    void (*free_pages)(uint32_t*) = [](uint32_t* p) { free(p); };
    uint64_t (*gpu_guest)(uint64_t) = [](uint64_t at) { return at; };
} the_host, *host = &the_host;
struct { bool index_uint8 = true; } dev;
std::mutex collect_mu, scanned_mu;
std::vector<std::pair<uint64_t, std::vector<uint32_t>>> scanned_unqueued;
tex_move::Watches move_watches;
std::vector<std::pair<uint64_t, uint64_t>> moves_copied;
std::vector<uint32_t> moves_marked;
void memory_moves_stamp();
int64_t pages_collected = 0;
uint32_t early_check_collect_begin() { return 0; }
void early_check_cpu_pages(const uint32_t*, int64_t, bool, uint32_t) {}
void cap_view_bump() {}
void shadow_written_collected(const uint32_t*, int64_t) {}
std::map<uint64_t, int> submitted;   // (the captured pages' bytes as of the last capture taken; an upload reads those, else memory)
void forget_submitted(uint32_t p) { submitted.erase(submitted.lower_bound((uint64_t)p << 12), submitted.lower_bound(((uint64_t)p + 1) << 12)); }
// (a page the captures take, stamped without its bytes, is read as the capture before it had it)
void stamp_page(uint32_t p, uint64_t g) {
    page_gens[p] = g;
    if (!captured((uint64_t)p << 12)) forget_submitted(p);
}
uint64_t page_gen(uint64_t p) { const auto it = page_gens.find(p); return it == page_gens.end() ? 0 : it->second; }
struct AnyRegion { uint64_t operator[](uint64_t) const { return ~0ull; } } region_gen;
struct NoFull { uint64_t operator[](uint64_t) const { return 0; } } region_full;
uint64_t load_gen(uint64_t g) { return g; }
using Ranges = std::vector<std::pair<uint64_t, uint64_t>>;
Ranges scanned_ranges;
bool scan_since_collect = false;
std::vector<std::pair<uint32_t, uint64_t>> older_found;
const Ranges& capture_ranges_merged() {
    static Ranges r;
    r.clear();
    if (captured_heap) r.push_back({kHeap, kWork});
    if (captured_work) r.push_back({kWork, ~0ull});
    return r;
}
struct RangeWalk {
    const Ranges& r;
    bool in(uint64_t at) const { return std::any_of(r.begin(), r.end(), [at](const auto& x) { return at >= x.first && at < x.second; }); }
};
#include "cut/tm_memory.inc"
#include "cut/tm_written.inc"

// ---- the texture cache ----
struct nvn_tex {
    uint64_t gpu = 0, serial = 0;
    struct { uint32_t format = 1, target = 1, width = 0, height = 1, depth = 1, levels = 1; int samples = 0; } d;
    struct { uint64_t size = 0; } L;
};
using VkFormat = int;
constexpr int VK_FORMAT_UNDEFINED = 0, VK_SAMPLE_COUNT_1_BIT = 1;
struct VkFormatInfo { VkFormat format; };
VkFormatInfo vk_format(uint32_t) { return {1}; }
int nvn_block_size(uint32_t, int*, int*) { return 4; }
struct Key {
    uint64_t gpu; uint32_t width;
    bool operator==(const Key& o) const { return gpu == o.gpu && width == o.width; }
};
struct KeyHash { size_t operator()(const Key& k) const { return (size_t)(k.gpu ^ k.width); } };
Key texture_key(const nvn_tex* t, const VkFormatInfo&, int) { return {t->gpu, t->d.width}; }
struct Texture {
    uint64_t gpu = 0, guest = 0, guest_size = 0, upload_gen = 0, checked_epoch = 0, last_value = 0, gpu_wrote_seen = 0;
    uint32_t id = 0, width = 0;
    bool uploaded = false, image_empty = false, gpu_written = false, sparse = false, vw_listed = false;
    int samples = VK_SAMPLE_COUNT_1_BIT;
    std::vector<int> block_attachments, shows;   // (shows: the image, a number a KB)
};
std::unordered_map<Key, std::unique_ptr<Texture>, KeyHash> textures;
std::unordered_multimap<uint64_t, Texture*> by_gpu;
std::vector<Texture*> rendered_targets, reuse_gone;
std::map<Texture*, int> remade;
std::mutex reuse_mu, evicted_mu, gpu_wrote_mu;
uint64_t rec_value = 0, completed_value = 0;
void forget_gpu(Texture* o) {
    auto [a, b] = by_gpu.equal_range(o->gpu);
    for (auto e = a; e != b; ++e)
        if (e->second == o) { by_gpu.erase(e); return; }
}
void destroy_later(Texture&, uint64_t) {}
std::set<uint64_t> gpu_wrote_at;   // (addresses a GPU buffer write reached)
uint64_t gpu_wrote_into(const Texture& x) { return gpu_wrote_at.count(x.gpu); }
void reuse_drop(Texture&) {}
int tex_btree_fast_cur_mode() { return 0; }
void sync_gpu_wrote_mode_locked(int) {}
struct Wrote { void forget(uint32_t, uint64_t, uint64_t) {} void watch(uint32_t, uint64_t, uint64_t) {} } gpu_wrote, gpu_wrote_btree;
std::vector<uint64_t> unlisted;   // (addresses taken off the list of textures the GPU drew)
void vw_forget(const Texture& x) {
    if (x.vw_listed) unlisted.push_back(x.gpu);
}
std::vector<uint32_t> gone;   // (images whose resolved views are stale)
void gone_note(uint32_t id) { gone.push_back(id); }
std::vector<uint64_t> in_captures;   // (addresses that joined the submit-time capture)
void note_in_captures(const Texture& x) { in_captures.push_back(x.gpu); }
std::deque<Key> pack_sweep;
void stream_note_created(uint64_t) {}
void watch_tex(Texture*, const char*) {}
int64_t st_moves[(size_t)tex_move::Why::Count], st_moves_bytes;
#include "cut/tm_texture.inc"

// ---- the jobs ----
enum JobKind { JOB_SUBMIT, JOB_MOVES_LINE, JOB_TEXTURE_MOVED };
struct Job {
    JobKind kind;
    nvn_tex tex{};
    bool has_tex = false;
    uint64_t move_from = 0, move_watch = 0, cap_seq = 0, queue = 0;
    std::vector<nvn_tex> draws{};   // (a submit's: the textures it draws with, and its time)
    uint64_t when = 0;
};
std::deque<Job> jobs;
struct Capture { std::vector<uint32_t> pages; std::map<uint64_t, int> bytes; };
std::deque<Capture> captures;
std::mutex submit_order_mu;
std::atomic<uint64_t> q_values{0};
void enqueue(Job&& j) { jobs.push_back(std::move(j)); }
Capture scan(bool moves = false) {
    std::vector<std::pair<uint64_t, uint64_t>> r;
    if (captured_heap) r.push_back({kHeap, kHeap + kHeapCells * kCell});
    if (captured_work) r.push_back({kWork, kWork + kWorkCells * kCell});
    if (moves) {
        std::vector<tex_move::Range> places, on_moves;
        memory_moves_places(places);
        tex_move::on_pages_of(r, places, on_moves);
        r = on_moves;
    }
    uint32_t* pages = nullptr;
    const int64_t n = capture_scan(r, &pages, 1, moves);
    Capture c;
    c.pages.assign(pages, pages + n);
    free(pages);
    for (uint32_t p : c.pages)
        for (uint64_t a = (uint64_t)p << 12; a < ((uint64_t)p + 1) << 12; a += kCell) {
            const auto it = memory_now.find(a);
            c.bytes[a] = it == memory_now.end() ? 0 : it->second;
        }
    return c;
}
std::function<void()> after_scan;   // (another thread's step just after a capture took the marks)
void memory_capture_submit() {
    captures.push_back(scan());
    if (after_scan) std::exchange(after_scan, nullptr)();
}
void memory_capture_moves() {
    captures.push_back(scan(true));
    if (after_scan) std::exchange(after_scan, nullptr)();
}
uint64_t memory_check_capture_seq() { return 0; }
void take(const Capture& c) {
    if (c.pages.empty()) return;
    const uint64_t g = ++gen_now;
    for (uint32_t p : c.pages) stamp_page(p, g);
    for (const auto& [a, v] : c.bytes) submitted[a] = v;
}
bool moves_on = true;
bool tex_moves_on() { return moves_on; }
bool tex_moves_check() { return false; }
uint64_t texture_move_hash(uint64_t, uint64_t) { return 1; }
void tex_pages_add(const nvn_tex*, int) {}
int prepared = 0;
void texture_ahead_made(const nvn_tex*) { prepared++; }
#include "cut/tm_replay.inc"

int made = 0, uploads = 0, kept_wrong = 0;
std::vector<bool> right;   // (each draw: what the texture shows is what memory held at the submit or since)
bool stopped = false;
void draw(const nvn_tex& t, uint64_t when) {
    const Key k = texture_key(&t, {1}, 4);
    auto& slot = textures[k];
    if (!slot) {
        static uint32_t ids = 0;
        slot = std::make_unique<Texture>();
        slot->gpu = slot->guest = t.gpu, slot->guest_size = t.L.size, slot->width = t.d.width, slot->id = ++ids;
        by_gpu.emplace(t.gpu, slot.get());
        made++;
    }
    Texture& x = *slot;
    const uint64_t cells = t.L.size / kCell;
    if (!x.uploaded || memory_written_since(x.guest, x.guest_size, x.upload_gen)) {
        x.shows.assign(cells, 0);
        for (uint64_t i = 0; i < cells; i++) {
            const uint64_t a = t.gpu + i * kCell;
            const auto s = submitted.find(a), m = memory_now.find(a);
            x.shows[i] = s != submitted.end() ? s->second : m != memory_now.end() ? m->second : 0;
        }
        x.uploaded = true, x.upload_gen = memory_generation(), uploads++;
    }
    bool ok = x.shows.size() == cells;
    for (uint64_t i = 0; ok && i < cells; i++) {
        ok = held_since(t.gpu + i * kCell, x.shows[i], when);
    }
    right.push_back(ok);
}
std::function<void()> before_draws;   // (another thread's step after a submit's collection of the marks, before its draws)
void replay_one() {
    if (jobs.empty()) return;
    Job j = std::move(jobs.front());
    jobs.pop_front();
    if (j.kind == JOB_TEXTURE_MOVED) return texture_moved(&j.tex, j.move_from, j.move_watch, stopped);
    take(captures.front());
    captures.pop_front();
    if (j.kind == JOB_MOVES_LINE) return memory_moves_stamp();
    memory_collect_written();
    if (before_draws) std::exchange(before_draws, nullptr)();
    for (const nvn_tex& t : j.draws) draw(t, j.when);
}
void replay_all() { while (!jobs.empty()) replay_one(); }

// ---- the game ----
struct Obj { nvn_tex t; bool alive = false; uint64_t work = 0; };
struct Game {
    std::vector<std::unique_ptr<Obj>> objs;
    int value = 1;
    bool older = false;   // (what writes next is a picture's write-back, whose pages get the older mark)
    void write(uint64_t at) { put(at, ++value), older ? mark_older(at) : mark(at); }
    void fill(const Obj& o) { for (uint64_t a = 0; a < o.t.L.size; a += kCell) write(o.t.gpu + a); }
    void copy(uint64_t to, uint64_t from, uint64_t n) {
        storage_copying_of(from, to, n);
        for (uint64_t a = 0; a < n; a += kCell) put(to + a, memory_now[from + a]), mark(to + a);
    }
    bool free_at(uint64_t lo, uint64_t n) const {
        for (const auto& o : objs)
            if (o->alive && o->t.gpu < lo + n && lo < o->t.gpu + o->t.L.size) return false;
        return true;
    }
    Obj* load(uint64_t at, uint32_t cells) {
        objs.push_back(std::make_unique<Obj>());
        Obj& o = *objs.back();
        o.alive = true, o.t.gpu = at, o.t.L.size = cells * kCell, o.t.d.width = cells;
        fill(o);
        texture_created_of(&o.t);
        return &o;
    }
    void destroy(Obj& o) { tex_moves_released(&o.t), o.alive = false; }
    void submit() {
        std::lock_guard lk(submit_order_mu);
        memory_capture_submit();
        Job j{JOB_SUBMIT};
        j.when = now;
        for (const auto& o : objs)
            if (o->alive) j.draws.push_back(o->t);
        enqueue(std::move(j));
    }
    /// f_80797da0's step for one texture. between: what the other threads do meanwhile
    template <class F> void publish(Obj& o, uint64_t to, bool to_work, F&& between) {
        storage_moving_of(o.t.gpu, to, o.t.L.size, to_work);
        between();
        tex_moves_released(&o.t);
        between();
        o.t.gpu = to, o.t.serial++;
        texture_created_of(&o.t);
        storage_moving_of(0, 0, 0, 0);
    }
};
void reset(bool on) {
    memory_now.clear(), submitted.clear(), held.clear(), now = 1, marks.clear(), marks_older.clear(), page_gens.clear(), textures.clear(), by_gpu.clear(), jobs.clear(), captures.clear();
    gpu_wrote_at.clear(), gone.clear(), unlisted.clear(), in_captures.clear(), pack_sweep.clear();
    right.clear(), move_watches = {}, moves_copied.clear(), moves_marked.clear(), tex_moving = {}, tex_in_work.clear(), tex_work_any = false;
    scanned_unqueued.clear(), scanned_ranges.clear(), scan_since_collect = false, older_found.clear();
    std::fill(std::begin(st_moves), std::end(st_moves), 0);
    gen_now = 1, made = uploads = prepared = 0, moves_on = on, stopped = false, captured_heap = captured_work = true;
}
void nothing() {}

TEST_CASE("a round over textures nobody writes makes no image and uploads nothing") {
    for (int k = 0; k < 8; k++) {   // (whether or not the captures take the heap's and the work area's pages)
        const bool on = k & 1;
        reset(on);
        captured_heap = !(k & 2), captured_work = !(k & 4);
        Game g;
        std::vector<Obj*> os;
        for (int i = 0; i < 8; i++) os.push_back(g.load(kHeap + (64 + (uint64_t)i * 5) * kCell, 5));   // (they share pages)
        g.submit(), replay_all();
        CHECK(made == 8);
        const int up = uploads, ready = prepared;
        for (int i = 0; i < 8; i++) g.copy(kWork + (uint64_t)i * 5 * kCell, os[(size_t)i]->t.gpu, 5 * kCell);
        g.submit();
        storage_moves_of();
        for (int i = 0; i < 8; i++) g.publish(*os[(size_t)i], kWork + (uint64_t)i * 5 * kCell, true, nothing);
        CHECK_MESSAGE(prepared == ready + (on ? 0 : 8), "nothing is prepared in the work area");
        g.submit(), replay_all();
        for (int i = 0; i < 8; i++) g.copy(kHeap + (uint64_t)i * 5 * kCell, os[(size_t)i]->t.gpu, 5 * kCell);
        storage_moves_of();
        for (int i = 0; i < 8; i++) g.publish(*os[(size_t)i], kHeap + (uint64_t)i * 5 * kCell, false, nothing);
        g.submit(), g.submit(), replay_all();
        CHECK(made == (on ? 8 : 24));
        CHECK(uploads == (on ? up : up + 16));
        CHECK(std::count(right.begin(), right.end(), false) == 0);
        CHECK(move_watches.moves() == 0);
        CHECK(st_moves[0] == (on ? 16 : 0));
    }
}
TEST_CASE("a write to the texture right after it got its new place is shown") {
    for (int k = 0; k < 6; k++) {
        const int when = k % 3;
        reset(true);
        captured_work = when != 2;
        Game g;
        Obj* o = g.load(kHeap, 6);
        g.submit(), replay_all();
        g.copy(kWork, o->t.gpu, 6 * kCell);
        storage_moves_of();
        g.publish(*o, kWork, true, nothing);
        g.older = k >= 3;   // (or a drawn picture's write-back, its memory given to the texture meanwhile)
        g.write(kHeap + 200 * kCell), g.write(kWork + 3 * kCell), g.write(kWork + 100 * kCell);
        if (when == 1) g.submit();                                  // (a submit's capture takes it)
        if (when == 2) memory_collect_written();   // (the replay's collection does, before the move's turn)
        replay_all();
        g.submit(), replay_all();
        CHECK(right.back());
        CHECK(move_watches.moves() == 0);
    }
}
TEST_CASE("a picture written back into a page of the copy's, its mark taken by the line, is shown there") {
    reset(true);
    captured_work = false;
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.load(kWork + 6 * kCell, 2);   // (on the copy's last page)
    g.submit(), replay_all();
    g.copy(kWork, o->t.gpu, 4 * kCell);   // (its first page alone: the other mark is no store's)
    storage_copying_of(kHeap, kWork + 4 * kCell, 2 * kCell);
    g.older = true, g.write(kWork + 6 * kCell);
    storage_moves_of();
    CHECK(marked_pages().empty());
    g.submit(), replay_all();
    CHECK(right.back());
}
TEST_CASE("the line's capture leaves every other page to the next submit's") {
    for (const bool nothing_captured : {false, true}) {
        reset(true);
        Game g;
        Obj* o = g.load(kHeap, 6);
        g.submit(), replay_all();
        const uint64_t other = kHeap + 32 * kCell;   // (the page of a GPU result the game writes too, say)
        g.write(other);
        g.copy(kWork, o->t.gpu, 6 * kCell);
        if (nothing_captured) captured_heap = captured_work = false;
        storage_moves_of();
        REQUIRE(captures.size() == 1);   // (one a line, with no page as well: the replay takes them in turn)
        CHECK(std::count(captures.back().pages.begin(), captures.back().pages.end(), (uint32_t)(other >> 12)) == 0);
        CHECK(captures.back().pages.empty() == nothing_captured);
        CHECK(marks.count((uint32_t)(other >> 12)) == 1);
        captured_heap = captured_work = true;
        g.publish(*o, kWork, true, nothing);
        g.submit();
        CHECK(std::count(captures.back().pages.begin(), captures.back().pages.end(), (uint32_t)(other >> 12)) == 1);
        replay_all();
        CHECK(right.back());
        CHECK(st_moves[0] == 1);
    }
}
TEST_CASE("the line's capture is not counted as one of the game's writes") {   // (cpu_signal_uncaptured asks that count)
    const std::string memory = read_repo_file("gpu/vk/vk_memory.cpp");
    const std::string make = src_block(memory, "std::unique_ptr<Capture> capture_make(bool moves) {");
    CHECK(src_has(make, "(moves ? moves_begun : captures_begun).fetch_add(1, std::memory_order_release) + 1;"));
    CHECK(src_has(make, "if (moves) {\n        static thread_local std::vector<tex_move::Range> places;\n        memory_moves_places(places);\n"
                        "        tex_move::on_pages_of(mirrored, places, on_moves);\n    }\n"));   // (scan() above does the same)
    CHECK(src_has(make, "capture_scan(moves ? on_moves : mirrored, &pages, begun, moves);"));
    CHECK(src_has(src_block(memory, "void memory_capture_moves() {"), "capture_queue(capture_make(true));"));
    CHECK(src_has(src_block(memory, "void memory_capture_submit() {"), "capture_queue(capture_make());"));
}
TEST_CASE("a write before the copy that is still uncollected is shown") {
    reset(true);
    captured_heap = false;
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.submit(), replay_all();
    g.write(kHeap + kCell);
    g.copy(kWork, o->t.gpu, 6 * kCell);
    storage_moves_of();
    g.publish(*o, kWork, true, nothing);
    replay_all(), g.submit(), replay_all();
    CHECK(right.back());
}
TEST_CASE("the old place used again while the texture's first draw there is replayed does not come along") {
    reset(true);
    captured_heap = false;   // (its upload reads the memory as it is then)
    Game g;
    Obj* o = g.load(kHeap, 6);
    memory_collect_written();   // (the load's own marks)
    g.submit();
    g.copy(kWork, o->t.gpu, 6 * kCell);
    storage_moves_of();
    g.publish(*o, kWork, true, nothing);
    before_draws = [&] { g.write(kHeap + kCell); };
    replay_all();
    CHECK(!before_draws);
    CHECK(st_moves[0] == 0);
    g.submit(), replay_all();
    CHECK(right.back());
}
TEST_CASE("another texture made where a moved one went shows its own bytes") {
    reset(true);
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.submit(), replay_all();
    g.copy(kWork, o->t.gpu, 6 * kCell);
    storage_moves_of();
    g.publish(*o, kWork, true, nothing);
    g.destroy(*o);
    g.load(kWork, 6);   // (the same place, size and format, before any submit)
    g.submit(), replay_all();
    CHECK(right.back());
}
TEST_CASE("a write at the old place after the copy, drawn there once more, does not come along") {
    for (const bool captures_take_it : {true, false}) {
        reset(true);
        captured_heap = captures_take_it;
        Game g;
        Obj* o = g.load(kHeap, 6);
        g.submit(), replay_all();
        g.copy(kWork, o->t.gpu, 6 * kCell);
        g.write(kHeap + kCell);   // (lost with the move, on the console too)
        g.submit(), replay_all();
        storage_moves_of();
        g.publish(*o, kWork, true, nothing);
        g.submit(), replay_all();
        CHECK(right.back());
    }
}
TEST_CASE("a texture beside a copy, written before a submit still to be replayed, is shown there") {
    reset(true);
    captured_work = false;
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.load(kWork + 6 * kCell, 2);   // (on the copy's last page)
    g.submit(), replay_all();
    g.write(kWork + 6 * kCell);
    g.submit();
    g.copy(kWork, o->t.gpu, 6 * kCell);
    storage_moves_of();
    replay_one();   // (the submit, with the line behind it)
    CHECK(right.back());
    CHECK(right[right.size() - 2]);
    replay_all();
}
/// One texture's move into the work area with its image changed first: whether the image went along
template <class F> bool goes_along(F&& change) {
    reset(true);
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.submit(), replay_all();
    Texture* const x = textures.at(texture_key(&o->t, {1}, 4)).get();
    change(*x);
    g.copy(kWork, o->t.gpu, o->t.L.size);
    storage_moves_of();
    g.publish(*o, kWork, true, nothing);
    replay_all();
    return st_moves[0] == 1;
}
TEST_CASE("an image that is not the memory's bytes stays behind") {
    CHECK(goes_along([](Texture&) {}));
    CHECK(!goes_along([](Texture& x) { x.gpu_written = true; }));
    CHECK(!goes_along([](Texture& x) { gpu_wrote_at.insert(x.gpu); }));
    CHECK(!goes_along([](Texture& x) { x.image_empty = true; }));
    CHECK(!goes_along([](Texture& x) { x.uploaded = false; }));
    CHECK(!goes_along([](Texture& x) { x.guest_size -= kCell; }));
    CHECK(!goes_along([](Texture& x) { x.sparse = true; }));
    CHECK(!goes_along([](Texture& x) { x.samples = 4; }));
    CHECK(!goes_along([](Texture& x) { x.block_attachments.push_back(1); }));
}
TEST_CASE("a texture the GPU drew before its last upload leaves the list of drawn ones by its old address") {
    CHECK(goes_along([](Texture& x) { x.vw_listed = true; }));
    CHECK(unlisted == std::vector<uint64_t>{kHeap});
    REQUIRE(textures.count({kWork, 6}) == 1);
    CHECK(!textures.at({kWork, 6})->vw_listed);
}
TEST_CASE("the work area is asked only while a texture is in it") {
    CHECK(goes_along([](Texture&) {}));
    CHECK(tex_work_any.load());
    REQUIRE(tex_in_work.size() == 1);
    nvn_tex t{};
    t.gpu = *tex_in_work.begin();
    CHECK(tex_moves_in_work(&t));
    tex_moves_released(&t);
    CHECK(!tex_work_any.load());
    CHECK(!tex_moves_in_work(&t));
}
TEST_CASE("a moved image is found by its new address alone, and all that knew the old one is told") {
    uint32_t id = 0;
    CHECK(goes_along([&](Texture& x) { id = x.id, pack_sweep.push_back({x.gpu, x.width}); }));
    CHECK(by_gpu.count(kHeap) == 0);
    REQUIRE(by_gpu.count(kWork) == 1);
    CHECK(by_gpu.find(kWork)->second->id == id);
    CHECK(textures.count({kHeap, 6}) == 0);
    CHECK(textures.count({kWork, 6}) == 1);
    CHECK(gone == std::vector<uint32_t>{id});
    CHECK(in_captures == std::vector<uint64_t>{kWork});
    CHECK(pack_sweep.back() == Key{kWork, 6});
}
TEST_CASE("a texture beside a copy, written just after the line's capture, is shown") {
    reset(true);
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.load(kWork + 6 * kCell, 2);   // (on the copy's last page)
    g.submit(), replay_all();
    g.copy(kWork, o->t.gpu, 6 * kCell);
    after_scan = [&] { g.write(kWork + 6 * kCell); };
    storage_moves_of();
    CHECK(!after_scan);
    replay_all(), g.submit(), replay_all();
    CHECK(right.back());
    CHECK(right[right.size() - 2]);
}
TEST_CASE("a stopped queue's work keeps the texture it knows") {
    reset(true);
    Game g;
    Obj* o = g.load(kHeap, 6);
    g.submit(), replay_all();
    g.copy(kWork, o->t.gpu, 6 * kCell);
    storage_moves_of();
    g.publish(*o, kWork, true, nothing);
    stopped = true;
    replay_all();
    CHECK(textures.count(Key{kHeap, 6}) == 1);
    CHECK(st_moves[(size_t)tex_move::Why::Stopped] == 1);
}

// ---- random scripts ----
struct Rng {
    uint64_t s;
    uint32_t operator()(uint32_t n) {
        s ^= s << 13, s ^= s >> 7, s ^= s << 17;
        return (uint32_t)((s >> 11) % n);
    }
};
/// One script; every choice is the game's or a thread's, none looks at the renderer
std::vector<bool> play(uint64_t seed, bool on) {
    reset(on);
    Game g;
    Rng r{seed * 0x9E3779B97F4A7C15ull + 1};
    int writes = 0;
    const auto load = [&] {
        const uint32_t cells = 1 + r(9);
        const uint64_t at = kHeap + r((uint32_t)(kHeapCells - cells)) * kCell;
        if (g.free_at(at, cells * kCell)) g.load(at, cells);
    };
    const auto step = [&](auto&& self, bool copies_open) -> void {
        switch (r(11)) {
        case 0: case 1: {   // (the game changes a texture)
            if (g.objs.empty()) break;
            Obj& o = *g.objs[r((uint32_t)g.objs.size())];
            if (!o.alive) break;
            g.older = seed % 2 && writes++ % 2;   // (in each second script each second one is a drawn picture written back)
            g.write(o.t.gpu + r(o.t.d.width) * kCell);
            g.older = false;
            break;
        }
        case 2: case 3: case 4: g.submit(); break;
        case 5: case 6: case 7: replay_one(); break;
        case 8: memory_collect_written(); break;   // (the replay is in an older submission's memory work)
        case 9: replay_all(), (r(2) ? captured_heap : captured_work) ^= 1; break;   // (the ranges change with no capture queued)
        case 10: if (!copies_open) load(); break;
        }
        if (r(3) == 0) self(self, copies_open);
    };
    for (int i = 0; i < 12; i++) load();
    g.submit(), replay_all();
    for (int round = 0; round < 4; round++) {
        step(step, false);
        std::vector<Obj*> moving;
        uint64_t work = kWork + r(3) * kCell;
        for (const auto& o : g.objs)
            if (o->alive && moving.size() < 6 && r(2)) moving.push_back(o.get());
        const auto quiet = [&] { if (r(3) == 0) step(step, true); };
        for (Obj* o : moving) {
            o->work = work, work += o->t.L.size + r(2) * kCell;
            g.copy(o->work, o->t.gpu, o->t.L.size);
            quiet();   // (a write at the old place after its copy is lost, as on the console)
        }
        storage_moves_of();
        std::vector<std::pair<Obj*, uint64_t>> was;
        for (Obj* o : moving) {
            quiet();
            was.push_back({o, o->t.gpu});
            g.publish(*o, o->work, true, quiet);
        }
        for (int i = 0; i < 3; i++) step(step, true);
        for (const auto& [o, from] : was)   // (the game's second copy into the work area, the texture made there already)
            if (r(4) == 0 && g.free_at(from, o->t.L.size)) g.copy(o->work, from, o->t.L.size);
        quiet();
        std::vector<std::pair<Obj*, uint64_t>> back;
        uint64_t at = kHeap + r(8) * kCell;
        for (Obj* o : moving) {
            while (at + o->t.L.size < kHeap + kHeapCells * kCell && !g.free_at(at, o->t.L.size)) at += kCell;
            if (!g.free_at(at, o->t.L.size)) break;
            g.copy(at, o->t.gpu, o->t.L.size);
            back.push_back({o, at});
            at += o->t.L.size;
            quiet();
        }
        storage_moves_of();
        for (const auto& [o, to] : back) quiet(), g.publish(*o, to, false, quiet);
        for (const auto& o : g.objs)   // (what found no place goes, and now and then one that did)
            if (o->alive && (o->t.gpu >= kWork || r(8) == 0)) {
                const uint64_t gone = o->t.gpu;
                const uint32_t cells = o->t.d.width;
                g.destroy(*o);
                if (gone < kWork && r(2)) { g.load(gone, cells); break; }
            }
    }
    g.submit(), replay_all();
    return right;
}
TEST_CASE("random scripts: a draw that is right without the images kept is right with them") {
    int64_t draws = 0, kept = 0, worse = 0, wrong_before = 0;
    uint64_t first = 0;
    int64_t why[(size_t)tex_move::Why::Count] = {};
    int up_on = 0, up_off = 0;
    for (uint64_t seed = 1; seed <= 6000; seed++) {
        const std::vector<bool> with = play(seed, true);
        kept += st_moves[0], up_on += uploads;
        for (size_t i = 0; i < std::size(why); i++) why[i] += st_moves[i];
        CHECK(move_watches.moves() == 0);
        const std::vector<bool> without = play(seed, false);
        up_off += uploads;
        REQUIRE(with.size() == without.size());
        for (size_t i = 0; i < with.size(); i++) {
            draws++, wrong_before += !without[i];
            if (without[i] && !with[i] && !worse++) first = seed;
        }
    }
    std::string said;
    for (size_t i = 0; i < std::size(why); i++) said += std::string(" ") + tex_move::name((tex_move::Why)i) + " " + std::to_string(why[i]) + ";";
    printf("%lld draws, %lld wrong without the change; moves:%s uploads %d, %d without\n", (long long)draws, (long long)wrong_before,
           said.c_str(), up_on, up_off);
    CHECK_MESSAGE(worse == 0, "first in script " << first);
    CHECK_MESSAGE(kept > 1000, "the scripts keep images at all");
}
