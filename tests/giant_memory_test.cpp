// gpu/vk/precompile_handoff.h's memory gate behind the game (Giants::memory, Board::memory) and gpu/vk/system_memory.h, as
// vk_draw.cpp uses them under dev.fixes.compiler_service (MoltenVK) once the game has started. A fake memory source stands for
// kern.memorystatus_vm_pressure_level and the available pages; threads stand for the workers behind the game and play's builds:
// - the defaults: one giant's room a quarter of memory, 16384 MB at most; the limit beside the game; the pressure tests;
// - with no giant in flight one starts unless the pressure is critical (progress first: run 32 held all 1,302 giants for want of
//   16384 MB available); another only while the pressure is normal with one room available, the deferred ones included; the
//   small items go on, the ones in flight finish; the pause said once, the resume once, with the level and MB;
// - no more giants in flight at once than fit beside the game (run 21's numbers: 1), the limit said once as it changes;
// - memory unread, room 0, or the gate not on yet (before the game): as before, nothing read;
// - a precompile giant's try alone waits for memory as a start does;
// - play's own giant compile waits while the pressure is critical, not at warning, and a small one never; it still goes ahead of
//   the precompile's giants;
// - four workers behind the game while the memory comes and goes: every item built once, none dropped;
// - system_memory.h: the sysctl values' decoding, and (macOS) this Mac's memory read. tests/test_giant_memory.py.
#include "precompile_handoff.h"
#include "system_memory.h"

#include <atomic>
#include <chrono>
#include <cstdio>
#include <mutex>
#include <thread>
#include <vector>

using namespace precompile_handoff;

static int fails = 0;
#define CHECK(c, ...)                                                                                                                \
    do {                                                                                                                             \
        if (!(c)) {                                                                                                                  \
            std::printf("FAIL: " __VA_ARGS__);                                                                                       \
            std::printf("\n");                                                                                                       \
            fails++;                                                                                                                 \
        }                                                                                                                            \
    } while (0)

static void sleep_ms(int ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }
template <class Pred> static bool eventually(Pred&& pred) {
    for (int i = 0; i < 500; i++) {
        if (pred()) return true;
        sleep_ms(10);
    }
    return pred();
}

/// The fake memory source: what kern.memorystatus_vm_pressure_level and the pages say, set by the test
struct Fake {
    std::mutex mu;
    SystemMemory m;
    std::atomic<int> reads{0};
    Fake() {
        m.known = true, m.level = 1, m.available_mb = 40000, m.physical_mb = 65536, m.footprint_mb = 10000;
        m.swap_used_mb = 21737, m.swap_total_mb = 22528;
    }
    void set(int level, uint64_t available_mb, uint64_t footprint_mb = 10000) {
        std::lock_guard lk(mu);
        m.level = level, m.available_mb = available_mb, m.footprint_mb = footprint_mb;
    }
    SystemMemory read() {
        reads++;
        std::lock_guard lk(mu);
        return m;
    }
    Giants::Read reader() {
        return [this] { return read(); };
    }
};
/// What the gate said, in order
struct Turns {
    std::mutex mu;
    std::vector<MemoryTurn> said;
    Giants::Said sink() {
        return [this](const MemoryTurn& t) {
            std::lock_guard lk(mu);
            said.push_back(t);
        };
    }
    size_t count(MemoryTurn::Kind k) {
        std::lock_guard lk(mu);
        size_t n = 0;
        for (const MemoryTurn& t : said) n += t.kind == k;
        return n;
    }
    MemoryTurn last(MemoryTurn::Kind k) {
        std::lock_guard lk(mu);
        for (size_t i = said.size(); i-- > 0;)
            if (said[i].kind == k) return said[i];
        return MemoryTurn{};
    }
};

/// A precompile's order of items and their words, handed out through Giants as behind_worker does
struct Order {
    std::vector<uint64_t> words;
    std::atomic<size_t> next{0};
    std::vector<uint32_t> runs;
    std::vector<size_t> deferred;
    Giants::Got take(Giants& g, size_t* at, bool* held) {
        size_t n = 0;
        return g.next([&](size_t* t) { return claim_below(next, runs, words.size(), t); }, words.size(),
                      [&](size_t i) { return words[i]; }, [&](size_t i, size_t) { deferred.push_back(i); }, at, &n, held);
    }
};

/// (1) The defaults and the tests the gate is made of
static void defaults() {
    CHECK(giant_room_mb(nullptr, 65536) == 16384, "room on a 64 GiB Mac: %llu", (unsigned long long)giant_room_mb(nullptr, 65536));
    CHECK(giant_room_mb(nullptr, 32768) == 8192, "room on a 32 GiB Mac: %llu", (unsigned long long)giant_room_mb(nullptr, 32768));
    CHECK(giant_room_mb(nullptr, 131072) == 16384, "room on a 128 GiB Mac: %llu", (unsigned long long)giant_room_mb(nullptr, 131072));
    CHECK(giant_room_mb(nullptr, 0) == 0, "room with memory unread: not 0 (the gate would be on with nothing read)");
    CHECK(giant_room_mb("", 65536) == 16384, "RX_VK_GIANT_ROOM_MB empty: not the default");
    CHECK(giant_room_mb("0", 65536) == 0 && giant_room_mb("12000", 65536) == 12000, "RX_VK_GIANT_ROOM_MB not taken");
    SystemMemory m;
    m.known = true, m.level = 1, m.available_mb = 16384;
    CHECK(memory_lets_giant_start(m, 16384), "normal with one room available: no start");
    m.available_mb = 16383;
    CHECK(!memory_lets_giant_start(m, 16384), "normal with less than one room: a start");
    m.available_mb = 40000, m.level = 2;
    CHECK(!memory_lets_giant_start(m, 16384), "warning: a start");
    m.level = 4;
    CHECK(!memory_lets_giant_start(m, 16384), "critical: a start");
    // (beside the game: run 21's footprint at present 1200, 36121 MB of 65536: one giant; a lean game, three; a bigger Mac, the cap)
    m.physical_mb = 65536, m.footprint_mb = 36121;
    CHECK(memory_giant_limit(m, 16384, 3) == 1, "run 21 beside the game: %u", memory_giant_limit(m, 16384, 3));
    m.footprint_mb = 10000;
    CHECK(memory_giant_limit(m, 16384, 3) == 3, "a lean game beside: %u", memory_giant_limit(m, 16384, 3));
    m.physical_mb = 131072, m.footprint_mb = 36121;
    CHECK(memory_giant_limit(m, 16384, 3) == 3, "a 128 GiB Mac: %u", memory_giant_limit(m, 16384, 3));
    m.physical_mb = 65536, m.footprint_mb = 70000;
    CHECK(memory_giant_limit(m, 16384, 3) == 1, "a footprint over physical memory: %u (expected 1)", memory_giant_limit(m, 16384, 3));
    CHECK(memory_giant_limit(m, 0, 3) == 3 && memory_giant_limit(m, 16384, 0) == 0, "room 0 or no bound changed the limit");
    m.level = 4;
    CHECK(memory_holds_play(m), "critical does not hold play's giant");
    m.level = 2;
    CHECK(!memory_holds_play(m), "warning holds play's giant");
    m.level = 4, m.known = false;
    CHECK(!memory_holds_play(m), "an unread memory holds play's giant");
}

/// (2) Behind the game, warning pressure: with none in flight the first giant starts (progress first); a second is deferred and
/// the pause said once, small items on; once the first ends the deferred one starts, the resume said once; normal with a room: one
/// more beside it; critical: the ones in flight finish
static void pause_and_resume() {
    Board board(100);
    Giants g(4, 100, 16);
    g.share(&board);
    g.phase(4);   // (behind the game: 3)
    Fake fake;
    Turns turns;
    fake.set(2, 40000);
    g.memory(16384, fake.reader(), turns.sink());
    Order o;
    o.words = {500, 50, 600, 60, 700};
    size_t at = 99;
    bool held = false;
    Giants::Got got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 0 && held && board.giants() == 1, "warning, none in flight: the first giant not started "
          "(got %d at %zu)", (int)got, at);
    CHECK(!g.memory_paused() && turns.count(MemoryTurn::Paused) == 0, "warning, none in flight: paused");
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 1 && !held, "warning: a small item not taken (got %d at %zu)", (int)got, at);
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 3 && !held && o.deferred.size() == 1 && o.deferred[0] == 2,
          "warning, one in flight: a second giant started (got %d at %zu, %zu deferred)", (int)got, at, o.deferred.size());
    CHECK(g.memory_paused() && turns.count(MemoryTurn::Paused) == 1, "warning, one in flight: the pause not said once (%zu)",
          turns.count(MemoryTurn::Paused));
    const MemoryTurn p = turns.last(MemoryTurn::Paused);
    CHECK(p.m.level == 2 && p.m.available_mb == 40000 && p.room_mb == 16384 && p.running == 1,
          "the pause's line: level %d, %llu MB, room %llu, %u running", p.m.level, (unsigned long long)p.m.available_mb,
          (unsigned long long)p.room_mb, p.running);
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Wait && o.deferred.size() == 2 && g.running() == 1, "warning, only giants left: %d (expected Wait)",
          (int)got);
    CHECK(turns.count(MemoryTurn::Paused) == 1 && g.memory_pauses() == 1, "the pause said again (%zu)",
          turns.count(MemoryTurn::Paused));
    // (the first ends: none in flight, the first deferred one starts at warning, the resume said once)
    g.end();
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 2 && held && board.giants() == 1, "none in flight again: the first deferred giant not "
          "taken (got %d at %zu)", (int)got, at);
    CHECK(!g.memory_paused() && turns.count(MemoryTurn::Resumed) == 1, "the resume not said once (%zu)",
          turns.count(MemoryTurn::Resumed));
    CHECK(turns.last(MemoryTurn::Resumed).m.level == 2 && turns.last(MemoryTurn::Resumed).paused_s >= 0, "the resume's line: level %d",
          turns.last(MemoryTurn::Resumed).m.level);
    // (normal with a room: the second deferred one beside it)
    fake.set(1, 20000);
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 4 && held && g.running() == 2, "normal with a room: the second deferred giant not taken");
    // (critical: the two in flight finish)
    fake.set(4, 900);
    g.end();
    CHECK(g.running() == 1 && board.giants() == 1, "critical: a giant in flight did not end");
    g.end();
    CHECK(g.running() == 0 && board.giants() == 0, "critical: the giants in flight did not all end");
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::None, "critical, nothing left: %d (expected None)", (int)got);
}

/// (3) Run 32's starved floor: normal pressure but less than one room available. With none in flight the giant starts; a second
/// waits (the pause said) until the first ends, then starts; critical with none in flight: none starts; a room: it does
static void short_of_room() {
    Giants g(4, 100, 16);
    g.phase(4);
    Fake fake;
    Turns turns;
    fake.set(1, 10000);
    g.memory(16384, fake.reader(), turns.sink());
    Order o;
    o.words = {500, 600, 700};
    size_t at = 99;
    bool held = false;
    CHECK(o.take(g, &at, &held) == Giants::Got::Run && at == 0 && held, "10000 MB available, none in flight: the giant held back");
    CHECK(o.take(g, &at, &held) == Giants::Got::Wait && o.deferred.size() == 2, "10000 MB, one in flight: another giant started");
    CHECK(turns.count(MemoryTurn::Paused) == 1 && turns.last(MemoryTurn::Paused).m.available_mb == 10000, "short: no pause said");
    g.end();
    CHECK(o.take(g, &at, &held) == Giants::Got::Run && at == 1 && held, "the first ended: the deferred giant not started");
    CHECK(turns.count(MemoryTurn::Resumed) == 1, "short: no resume said");
    g.end();
    fake.set(4, 10000);
    CHECK(o.take(g, &at, &held) == Giants::Got::Wait && o.deferred.size() == 2 && g.running() == 0,
          "critical, none in flight: a giant started");
    fake.set(1, 16384);
    CHECK(o.take(g, &at, &held) == Giants::Got::Run && at == 2 && held, "a room available: the giant not started");
    g.end();
}

/// (4) No more giants at once than fit beside the game: run 21's footprint, one; said once; a giant's end lets the next on
static void limit_beside_the_game() {
    Board board(100);
    Giants g(4, 100, 16);
    g.share(&board);
    g.phase(4);
    Fake fake;
    Turns turns;
    fake.set(1, 30000, 36121);
    g.memory(16384, fake.reader(), turns.sink());
    Order o;
    o.words = {500, 600, 700};
    size_t at = 99;
    bool held = false;
    CHECK(o.take(g, &at, &held) == Giants::Got::Run && at == 0 && held, "beside the game: the first giant not started");
    Giants::Got got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Wait && o.deferred.size() == 2 && g.running() == 1, "beside the game: a second giant started (%d, %u "
          "running)", (int)got, g.running());
    CHECK(g.limit() == 3 && g.limit_now() == 1, "the limit beside the game: %u of %u", g.limit_now(), g.limit());
    CHECK(turns.count(MemoryTurn::Limit) == 1 && turns.last(MemoryTurn::Limit).limit == 1 && turns.last(MemoryTurn::Limit).bound == 3,
          "the limit not said once with 1 of 3 (%zu)", turns.count(MemoryTurn::Limit));
    CHECK(turns.count(MemoryTurn::Paused) == 0 && !g.memory_paused(), "the limit said as a pause");
    g.end();
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 1 && held, "beside the game: the next giant not taken once the first ended");
    // (the game smaller: the limit goes up to the phase's, said once more)
    fake.set(1, 30000, 10000);
    got = o.take(g, &at, &held);
    CHECK(got == Giants::Got::Run && at == 2 && g.running() == 2 && g.limit_now() == 3, "a lean game: the limit stayed at %u",
          g.limit_now());
    CHECK(turns.count(MemoryTurn::Limit) == 2, "the limit's change not said (%zu)", turns.count(MemoryTurn::Limit));
    g.end(), g.end();
}

/// (5) Memory unread, or room 0, or the gate not on yet (before the game): as before, giants start; with room 0 or no gate nothing
/// is read
static void as_before() {
    Fake fake;
    Turns turns;
    fake.set(4, 0, 70000);
    {
        Giants g(4, 100, 16);
        g.memory(0, fake.reader(), turns.sink());
        Order o;
        o.words = {500, 600};
        size_t at = 0;
        bool held = false;
        CHECK(o.take(g, &at, &held) == Giants::Got::Run && held && o.take(g, &at, &held) == Giants::Got::Run && held,
              "room 0: a giant held back");
        CHECK(fake.reads == 0, "room 0: the memory read %d times", fake.reads.load());
    }
    {
        Giants g(4, 100, 16);   // (before the game: no memory())
        Order o;
        o.words = {500, 600};
        size_t at = 0;
        bool held = false;
        CHECK(o.take(g, &at, &held) == Giants::Got::Run && held && o.take(g, &at, &held) == Giants::Got::Run && held,
              "before the game: a giant held back");
        CHECK(fake.reads == 0, "before the game: the memory read %d times", fake.reads.load());
    }
    {
        Fake unread;
        unread.m.known = false, unread.m.level = 4, unread.m.available_mb = 0;
        Giants g(4, 100, 16);
        g.memory(16384, unread.reader(), turns.sink());
        Order o;
        o.words = {500, 600};
        size_t at = 0;
        bool held = false;
        CHECK(o.take(g, &at, &held) == Giants::Got::Run && held && o.take(g, &at, &held) == Giants::Got::Run && held,
              "memory unread: a giant held back");
    }
    CHECK(turns.said.empty(), "as before: %zu turns said", turns.said.size());
}

/// (6) A precompile giant's try alone waits for memory as a start does: alone (none in flight) it goes unless the pressure is
/// critical
static void solo_waits_for_memory() {
    Giants g(4, 100, 16);
    g.phase(4);
    Fake fake;
    Turns turns;
    fake.set(4, 900);
    g.memory(16384, fake.reader(), turns.sink());
    const size_t ticket = g.solo_ask(0);   // (a giant that failed, at 0: no run of this gate's, so no place to give back)
    CHECK(!g.solo(ticket), "critical: a try alone went");
    CHECK(turns.count(MemoryTurn::Paused) == 1, "a try alone's pause not said");
    fake.set(2, 9000);
    CHECK(g.solo(ticket), "warning, short of a room, none in flight: the try alone did not go");
    g.solo_end();
    CHECK(turns.count(MemoryTurn::Resumed) == 1, "a try alone's resume not said");
}

/// (7) Play's own giant compile waits while the pressure is critical, said once as it begins and once as it ends; a small one never
/// waits, nor a giant at warning; it still holds the precompile's giants back, as wanted from its push
static void play_waits_while_critical() {
    Board board(100);
    Fake fake;
    std::mutex mu;
    std::vector<std::pair<bool, double>> said;
    board.memory(fake.reader(), [&](bool waits, const SystemMemory& m, double s) {
        std::lock_guard lk(mu);
        said.emplace_back(waits, s);
        CHECK(m.known, "play's wait said with an unread memory");
    }, 10);
    Giants g(4, 100, 16);
    g.share(&board);
    g.phase(4);
    Turns turns;
    g.memory(16384, fake.reader(), turns.sink());
    fake.set(4, 900);
    // (a small compile of play's: never waits)
    const auto t0 = std::chrono::steady_clock::now();
    Board::Span s = board.play_begin(50);
    CHECK(std::chrono::steady_clock::now() - t0 < std::chrono::milliseconds(100) && s.memory_wait_s == 0, "critical: a small compile "
          "of play's waited");
    board.play_end(s);
    // (play's giant, wanted from its push as a dispatch's build is: waits while critical)
    board.want(0x500, 0);
    std::atomic<bool> began{false};
    Board::Span gs;
    std::thread t([&] { gs = board.play_begin(500), began = true; });
    sleep_ms(150);
    CHECK(!began, "critical: play's giant compile did not wait");
    {
        std::lock_guard lk(mu);
        CHECK(said.size() == 1 && said[0].first, "critical: play's wait not said once as it began (%zu)", said.size());
    }
    // (meanwhile the precompile's giant stays deferred: play wants a compile)
    fake.set(1, 40000);
    Order o;
    o.words = {600};
    size_t at = 0;
    bool held = false;
    CHECK(eventually([&] { return began.load(); }), "normal again: play's giant compile did not go on");
    t.join();
    CHECK(gs.giant && gs.memory_wait_s >= 0.1 && board.giants() == 1, "play's giant: waited %.3f s, %u giants on the board",
          gs.memory_wait_s, board.giants());
    CHECK(o.take(g, &at, &held) == Giants::Got::Wait && o.deferred.size() == 1, "play's giant in flight and wanted: the precompile's "
          "giant started");
    {
        std::lock_guard lk(mu);
        CHECK(said.size() == 2 && !said[1].first && said[1].second >= 0.1, "play's going on not said once (%zu)", said.size());
    }
    board.play_end(gs);
    board.unwant(0x500, 0);
    CHECK(o.take(g, &at, &held) == Giants::Got::Run && held, "play's compile ended: the precompile's deferred giant not taken");
    g.end();
    // (warning: play's giant does not wait)
    fake.set(2, 40000);
    s = board.play_begin(500);
    CHECK(s.memory_wait_s == 0, "warning: play's giant waited");
    board.play_end(s);
    std::lock_guard lk(mu);
    CHECK(said.size() == 2, "play's turns said with no wait (%zu)", said.size());
}

/// (8) Four workers behind the game, the memory coming and going: every item built once, none dropped, never more giants in flight
/// than the limit, the last turn a resume
static void workers_build_everything() {
    Board board(100);
    Giants g(4, 100, 16);
    g.share(&board);
    g.phase(4);
    Fake fake;
    Turns turns;
    fake.set(2, 40000);
    g.memory(16384, fake.reader(), turns.sink());
    Order o;
    for (int i = 0; i < 48; i++) o.words.push_back(i % 4 == 0 ? 200000 + i : 50 + i);
    std::vector<std::atomic<int>> built(o.words.size());
    std::atomic<unsigned> in_flight{0}, peak{0};
    std::atomic<bool> stop{false};
    // (the first giant stays in flight, and the first warning lasts, until a second giant has met them: on a loaded PC
    // one worker at a time may run for longer than the whole order takes, and nothing would ever pause)
    const auto once_paused = [&] { return eventually([&] { return turns.count(MemoryTurn::Paused) > 0; }); };
    std::thread weather([&] {   // (warning, normal, short, normal...: the memory every 30 ms)
        for (int k = 0; !stop; k++) {
            const int phase = k % 4;
            fake.set(phase == 0 ? 2 : phase == 2 ? 1 : 1, phase == 2 ? 9000 : 40000);
            if (k == 0) once_paused();
            sleep_ms(30);
        }
    });
    std::mutex dmu;
    std::vector<std::thread> workers;
    for (int w = 0; w < 4; w++)
        workers.emplace_back([&] {
            for (;;) {
                size_t at = 0, n = 0;
                bool held = false;
                const Giants::Got got = g.next([&](size_t* t) { return claim_below(o.next, o.runs, o.words.size(), t); },
                                               o.words.size(), [&](size_t i) { return o.words[i]; },
                                               [&](size_t i, size_t) {
                                                   std::lock_guard lk(dmu);
                                                   o.deferred.push_back(i);
                                               },
                                               &at, &n, &held);
                if (got == Giants::Got::None) return;
                if (got == Giants::Got::Wait) {
                    sleep_ms(2);
                    continue;
                }
                if (held) {
                    const unsigned f = ++in_flight;
                    unsigned p = peak.load();
                    while (f > p && !peak.compare_exchange_weak(p, f)) {}
                }
                if (at == 0) once_paused();
                sleep_ms(held ? 5 : 1);
                built[at]++;
                if (held) in_flight--, g.end();
            }
        });
    std::thread ender([&] {   // (the weather ends normal, so that the last deferred ones go)
        once_paused();
        sleep_ms(400);
        stop = true;
    });
    ender.join();
    weather.join();
    fake.set(1, 40000);
    for (std::thread& t : workers) t.join();
    size_t once = 0;
    for (auto& b : built) once += b.load() == 1;
    CHECK(once == o.words.size(), "behind the game with the memory coming and going: %zu of %zu items built once", once,
          o.words.size());
    CHECK(peak.load() <= g.limit(), "more giants in flight (%u) than the limit (%u)", peak.load(), g.limit());
    CHECK(g.running() == 0 && board.giants() == 0, "giants left in flight: %u", g.running());
    const size_t paused = turns.count(MemoryTurn::Paused), resumed = turns.count(MemoryTurn::Resumed);
    CHECK(paused >= 1 && paused == resumed && !g.memory_paused(), "pauses %zu, resumes %zu, paused at the end %d", paused, resumed,
          (int)g.memory_paused());
    std::printf("workers: %zu items built once, %zu deferred, %zu pauses for memory, peak %u giants in flight\n", once,
                o.deferred.size(), paused, peak.load());
}

/// (9) system_memory.h: a sysctl's value of 4 or 8 bytes, nothing else; the line's words; and this Mac's memory, read
static void system_memory() {
    const unsigned char four[4] = {0x10, 0x27, 0, 0}, eight[8] = {0, 0, 0, 0, 0x10, 0, 0, 0}, two[2] = {1, 2};
    uint64_t v = 7;
    CHECK(system_memory_decode(four, 4, &v) && v == 10000, "4 bytes: %llu", (unsigned long long)v);
    CHECK(system_memory_decode(eight, 8, &v) && v == 0x1000000000ull, "8 bytes: %llu", (unsigned long long)v);
    v = 7;
    CHECK(!system_memory_decode(two, 2, &v) && !system_memory_decode(eight, 16, &v) && v == 7, "another length read");
    CHECK(!std::strcmp(system_memory_level_name(1), "normal") && !std::strcmp(system_memory_level_name(2), "warning") &&
              !std::strcmp(system_memory_level_name(4), "critical"), "the levels' names");
    SystemMemory m;
    m.known = true, m.level = 4, m.available_mb = 512, m.swap_used_mb = 35826, m.swap_total_mb = 36864, m.footprint_mb = 36121;
    char text[200];
    system_memory_text(m, text, sizeof text);
    CHECK(!std::strcmp(text, "pressure critical, 512 MB available, swap 35826 of 36864 MB, this process 36121 MB"), "the words: %s",
          text);
    m.known = false;
    CHECK(system_memory_text(m, text, sizeof text) == 0 && !text[0], "an unread memory said");
    const SystemMemory now = system_memory_read();
#if defined(__APPLE__)
    uint64_t physical = 0;
    size_t n = sizeof physical;
    sysctlbyname("hw.memsize", &physical, &n, nullptr, 0);
    CHECK(now.known && (now.level == 1 || now.level == 2 || now.level == 4), "this Mac: known %d, level %d", (int)now.known, now.level);
    CHECK(now.physical_mb == physical >> 20 && now.available_mb > 0 && now.available_mb <= now.physical_mb, "this Mac: %llu MB "
          "available of %llu", (unsigned long long)now.available_mb, (unsigned long long)now.physical_mb);
    CHECK(now.swap_used_mb <= now.swap_total_mb, "this Mac: swap %llu of %llu", (unsigned long long)now.swap_used_mb,
          (unsigned long long)now.swap_total_mb);
    // (the counts are in the kernel's pages: vm.pagesize, never the process's hw.pagesize, 4096 under Rosetta)
    uint64_t kernel_page = 0, free_pages = 0;
    unsigned char buf[8];
    n = sizeof buf;
    if (!sysctlbyname("vm.pagesize", buf, &n, nullptr, 0)) system_memory_decode(buf, n, &kernel_page);
    n = sizeof buf;
    if (!sysctlbyname("vm.page_free_count", buf, &n, nullptr, 0)) system_memory_decode(buf, n, &free_pages);
    CHECK(kernel_page >= 4096 && now.available_mb + 64 >= (free_pages * kernel_page >> 20) / 2, "this Mac: %llu MB available, "
          "under half the free pages' %llu MB", (unsigned long long)now.available_mb,
          (unsigned long long)(free_pages * kernel_page >> 20));
    char suffix[240];
    system_memory_suffix(suffix, sizeof suffix);
    CHECK(!std::strncmp(suffix, " [system memory: pressure ", 26), "this Mac's line: %s", suffix);
    std::printf("this Mac: %s\n", suffix);
#else
    CHECK(!now.known, "memory read elsewhere than macOS");
#endif
}

int main() {
    defaults();
    pause_and_resume();
    short_of_room();
    limit_beside_the_game();
    as_before();
    solo_waits_for_memory();
    play_waits_while_critical();
    workers_build_everything();
    system_memory();
    if (fails) {
        std::printf("%d check(s) failed\n", fails);
        return 1;
    }
    std::printf("giant memory gate: every check passed\n");
    return 0;
}
