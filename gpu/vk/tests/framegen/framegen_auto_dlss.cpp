// Frame generation's Auto by DLSS FG (vk_framegen.cpp framegen_auto_dlss_update, _why, auto_dlss_off): the rule (refresh,
// cap, DLSS-G's most -> the multiplier), its 2 s hold, the log, NVIDIA Streamline; RX_VK_FG_AUTO_DLSS=0 turns it off (and
// its case fails without the switch: the fixture proves something). And the readers of the multiplier as it runs, the cap
// read from the game's snapshot, do_present settling Auto once before its first framegen_record. One process a run.
#include "self_run.h"
#include <sstream>
#include "std_all.h"
#include "longshot_env.h"
#include "gpu/vk/framegen_auto.h"
#include "gpu/vk/framegen_route.h"
#include "gpu/vk/framegen_rows.h"
#define EXPECT(x) do { if (!(x)) { std::fprintf(stdout, "FAIL %d: %s\n", __LINE__, #x); return 1; } } while (0)
namespace mkwvk {
int64_t clock_ns = 1000000000;   // (the test's clock)
int64_t now_ns() { return clock_ns; }
int refresh_mhz = 240000, cap = 60, most = 1, running = 1;
bool streamline = false;
int refresh_reads = 0;   // (display_refresh_mhz asks Windows once a second: only Auto needs it)
int display_refresh_mhz() { refresh_reads++; return refresh_mhz; }
int frame_rate_cap_now() { return cap; }
int target = 0;   // (the Visual FPS target's choice: framegen_auto.h kTargetStops)
int framegen_target_row() { return target; }
int dlss_fg_most() { return most; }
int framegen_running() { return running; }
bool dlssg_active() { return streamline; }
std::string logged;   // (the last line logged, cleared by the test)
int lines = 0;
void logf(const char* fmt, ...) {
    char b[256];
    va_list a;
    va_start(a, fmt);
    std::vsnprintf(b, sizeof b, fmt, a);
    va_end(a);
    logged = b, lines++;
}
std::atomic<int> auto_dlss_settled{-1};
#include "cut/fg_auto_dlss_back.inc"
#include "cut/fg_auto_dlss.inc"
#include "cut/fg_auto_dlss_keeps.inc"
}  // namespace mkwvk
using namespace mkwvk;
namespace fgr = mkwvk::framegen_rows;
static int at(long long ms) { clock_ns += ms * 1000000; framegen_auto_dlss_update(); return auto_dlss_settled.load(); }
static bool said(const char* text) { const bool yes = logged.find(text) != std::string::npos; logged.clear(); return yes; }
static int run_case(const char* mode) {
    const bool off = !std::strcmp(mode, "off");   // (RX_VK_FG_AUTO_DLSS=0 for this process)
    // (the rule: refresh mHz, cap, DLSS-G's most -> the multiplier; 0 not DLSS FG's, 1 its 2x does not fit)
    struct Rule { int mhz, cap, most, want; } rules[] = {
        {60000, 30, 1, 2}, {60000, 30, 5, 2}, {59940, 30, 1, 2},          // (30 fps on 60 Hz: 2x)
        {144000, 30, 1, 2}, {144000, 30, 5, 4},
        {60000, 60, 1, 1}, {75000, 60, 5, 1}, {90000, 60, 5, 1}, {100000, 60, 5, 1},   // (2x does not fit)
        {118000, 60, 5, 1}, {119400, 60, 5, 1},                           // (not a /1.001 mode: 1; the slack no wider)
        {119880, 60, 1, 2}, {119880, 60, 5, 2}, {120000, 60, 5, 2},      // (2x from 119.88 Hz)
        {143856, 60, 5, 2}, {144000, 60, 1, 2}, {165000, 60, 5, 2},
        {179820, 60, 1, 2}, {179820, 60, 5, 3}, {180000, 60, 5, 3},      // (3x from 179.82 Hz on an RTX 50)
        {239760, 60, 1, 2}, {239760, 60, 5, 4}, {240000, 60, 5, 4},      // (4x from 239.76 Hz)
        {360000, 60, 1, 2}, {360000, 60, 5, 6}, {480000, 60, 5, 6},      // (no more than its most + 1)
        {240000, 60, 3, 4}, {360000, 60, 3, 4},
        {144000, 90, 5, 1}, {240000, 120, 5, 2}, {240000, 144, 5, 1}, {240000, 240, 5, 1},
        {60000, 0, 1, 1}, {119880, 0, 1, 2}, {144000, 0, 5, 2}, {240000, 0, 5, 2},   // (Uncapped: 2x from 120 Hz)
        {0, 60, 1, 1}, {0, 30, 1, 2}, {-1, 60, 5, 1},                      // (refresh not known: 60 Hz)
        {240000, 60, 0, 0}, {240000, 60, -1, 0}, {0, 0, 0, 0},            // (DLSS FG does not make the frames)
    };
    for (const Rule& r : rules)
        if (fgr::auto_dlss_multiplier(r.mhz, r.cap, r.most) != r.want)
            return std::fprintf(stderr, "FAIL: %d mHz, cap %d, DLSS-G's most %d gave %dx, wanted %d\n", r.mhz, r.cap,
                                r.most, fgr::auto_dlss_multiplier(r.mhz, r.cap, r.most), r.want), 1;
    // (the hold, alone: at once from none and from 0, and to 0; 2 s between two values, again from each new one)
    fgr::AutoSettle s;
    EXPECT(fgr::auto_settle(s, 2, 0) == 2);          // (Auto chosen: at once)
    EXPECT(fgr::auto_settle(s, 1, 100) == 2);        // (a new value waits)
    EXPECT(fgr::auto_settle(s, 1, 2099) == 2);
    EXPECT(fgr::auto_settle(s, 1, 2100) == 1);       // (held 2 s: taken)
    EXPECT(fgr::auto_settle(s, 2, 3000) == 1);
    EXPECT(fgr::auto_settle(s, 1, 4000) == 1);       // (back before it held: nothing waits)
    EXPECT(fgr::auto_settle(s, 2, 4500) == 1);       // (its hold starts again)
    EXPECT(fgr::auto_settle(s, 3, 6000) == 1);       // (another value: from it)
    EXPECT(fgr::auto_settle(s, 3, 7999) == 1);
    EXPECT(fgr::auto_settle(s, 3, 8000) == 3);
    EXPECT(fgr::auto_settle(s, 0, 8001) == 0);       // (DLSS-G gave up: at once)
    EXPECT(fgr::auto_settle(s, 2, 8002) == 2);       // (its first answer again: at once)
    EXPECT(fgr::auto_settle(s, -1, 8003) == -1);     // (Auto left: none)
    EXPECT(fgr::auto_settle(s, 1, 8004) == 1);       // (and chosen again: at once)
    EXPECT(fgr::auto_settle(s, 1, 9000) == 1 && s.pending == -1);
    // (framegen_auto_dlss_update, the real one: once a present, on the replay's thread)
    running = 0;
    EXPECT(at(16) == -1 && lines == 0);   // (not Auto: none)
    EXPECT(at(1000) == -1 && at(1000) == -1 && refresh_reads == 0);   // (Off asks Windows nothing for Auto)
    running = 1;
    if (off) {   // (RX_VK_FG_AUTO_DLSS=0: Auto is the renderer's own, whatever fits)
        EXPECT(at(16) == 0 && at(3000) == 0 && framegen_auto_dlss_why() == 2 && lines == 0);   // (the row says why)
        cap = 144;
        EXPECT(at(3000) == 0 && framegen_auto_dlss_why() == 2 && lines == 0);
        running = 2;
        EXPECT(at(16) == -1 && framegen_auto_dlss_why() == 0);   // (a fixed multiplier: nothing to say)
        std::puts("PASS: RX_VK_FG_AUTO_DLSS=0 keeps Frame generation's Auto the renderer's own");
        return 0;
    }
    EXPECT(at(16) == 2 && said("vk: frame generation: Auto by DLSS FG at 2x (240.00 Hz, cap 60)"));   // (at once)
    EXPECT(framegen_auto_dlss_why() == 0 && !framegen_auto_dlss_keeps());
    cap = 144;   // (the cap raised: 2x does not fit 240 Hz at 144)
    EXPECT(at(16) == 2 && at(1900) == 2 && lines == 1);
    EXPECT(at(100) == 1 && said("Auto by the renderer's own (DLSS FG's 2x does not fit 240.00 Hz at cap 144)"));
    EXPECT(framegen_auto_dlss_why() == 1 && framegen_auto_dlss_keeps());   // (DLSS-G's feature kept for the way back)
    cap = 120;
    EXPECT(at(1000) == 1);
    refresh_mhz = 144000;   // (the window on another display before it held: its own hold, from now)
    EXPECT(at(1500) == 1);
    refresh_mhz = 240000;
    EXPECT(at(1500) == 1 && at(1999) == 1 && at(1) == 2 && said("Auto by DLSS FG at 2x (240.00 Hz, cap 120)"));
    cap = 0;   // (Uncapped: 2x from 120 Hz, the same: nothing logged)
    lines = 0;
    EXPECT(at(3000) == 2 && lines == 0);
    cap = 60, most = 5;   // (an RTX 50's runtime: 4x at 240 Hz, once it held)
    EXPECT(at(16) == 2 && at(2000) == 4 && said("Auto by DLSS FG at 4x (240.00 Hz, cap 60)"));
    most = 0;   // (NGX gave up: the renderer's own at once)
    EXPECT(at(16) == 0 && said("Auto by the renderer's own (DLSS FG does not make frames now)"));
    EXPECT(framegen_auto_dlss_why() == 0);
    most = 1;   // (its answer: at once)
    EXPECT(at(16) == 2 && said("at 2x"));
    streamline = true;   // (NVIDIA Streamline makes the frames: none of the renderer's)
    EXPECT(at(16) == 0 && framegen_auto_dlss_why() == 0);
    streamline = false;
    EXPECT(at(16) == 2);
    running = 2;   // (a fixed multiplier: none, nothing logged, the display not asked)
    lines = 0;
    const int reads = refresh_reads;
    EXPECT(at(16) == -1 && lines == 0 && framegen_auto_dlss_why() == 0 && !framegen_auto_dlss_keeps());
    EXPECT(refresh_reads == reads);
    running = 1, refresh_mhz = 60000;   // (Auto again, on 60 Hz: the renderer's own at once, and the log says why)
    EXPECT(at(16) == 1 && framegen_auto_dlss_why() == 1 && said("does not fit 60.00 Hz at cap 60"));
    EXPECT(!framegen_auto_dlss_keeps());   // (Auto has run no DLSS-G since it came: the Fixed one's feature let go)
    cap = 30;   // (30 fps: 2x fits 60 Hz, once it held)
    EXPECT(at(16) == 1 && at(2000) == 2 && said("at 2x (60.00 Hz, cap 30)"));
    refresh_mhz = 0, cap = 60;   // (the display's rate unknown: counted as 60 Hz, and the log says so, not "0.00 Hz")
    EXPECT(at(16) == 2 && at(2000) == 1 && said("does not fit 60 Hz, the display's rate unknown at cap 60"));
    EXPECT(framegen_auto_dlss_keeps());   // (Auto's own 2x before: kept)
    most = 0;   // (DLSS FG makes no frames: let go, and not kept once it answers again at 1)
    EXPECT(at(16) == 0 && !framegen_auto_dlss_keeps());
    most = 1;
    EXPECT(at(16) == 1 && !framegen_auto_dlss_keeps());
    running = 0;   // (Off, then Auto at 1: nothing of Auto's to keep)
    EXPECT(at(16) == -1 && !framegen_auto_dlss_keeps());
    running = 1;
    EXPECT(at(16) == 1 && !framegen_auto_dlss_keeps());
    // (the Visual FPS target, where it is below the display's refresh: Auto aims for no more frames than it)
    running = 0;
    EXPECT(at(16) == -1);
    running = 1, refresh_mhz = 240000, cap = 30, most = 5, target = 3;   // (90)
    EXPECT(at(16) == 3 && said("Auto by DLSS FG at 3x (90.00 Hz, cap 30)"));
    refresh_mhz = 60000;   // (never above the display's own)
    EXPECT(at(16) == 3 && at(2000) == 2 && said("at 2x (60.00 Hz, cap 30)"));
    target = 0, refresh_mhz = 240000;   // (Display Hz)
    EXPECT(at(16) == 2 && at(2000) == 6 && said("at 6x (240.00 Hz, cap 30)"));
    return 0;
}

TEST_CASE("Auto by DLSS FG: the rule, its hold, the log, Streamline; RX_VK_FG_AUTO_DLSS=0") {
    for (const char* on : {(const char*)nullptr, "1"}) {
        ScopedEnv e("RX_VK_FG_AUTO_DLSS", on);
        const SelfRun r = run_self("on");
        CAPTURE(r.out);
        CHECK(r.status == 0);
    }
    {
        ScopedEnv e("RX_VK_FG_AUTO_DLSS", "0");
        const SelfRun r = run_self("off");
        CAPTURE(r.out);
        CHECK(r.status == 0);
    }
    ScopedEnv e("RX_VK_FG_AUTO_DLSS", nullptr);
    CHECK_MESSAGE(run_self("off").status != 0, "the switch's case passes without RX_VK_FG_AUTO_DLSS=0: the fixture proves nothing");
}
LS_SELF_MAIN(run_case)
