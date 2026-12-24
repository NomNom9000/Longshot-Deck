// Frame generation turned on or off (vk_framegen.cpp's hold, settings/framegen.cpp's restart value) waits for the
// restart where its row takes one (a fixed multiplier against Off and Auto), changes within either at once, DLSS FG's cap
// still on it; with no restart or no slot, each change at once; while NVIDIA Streamline makes the frames, no hold. One
// process a case (start, row takes a restart, a slot left, DLSS FG's most, Streamline's steps, then each step).
#include "self_run.h"
#include "std_all.h"
#include "gpu/vk/framegen_route.h"
namespace framegen_route = mkwvk::framegen_route;
struct { int framegen; } opts;
struct { bool offscreen = false; } dev;
struct { bool failed = false; } fg;
namespace headset { bool on() { return false; } }   /* (vk_headset.h: no headset) */
static int most = 0;        /* (DLSS FG's runtime's most made frames: 0 when it does not make them) */
static int slot_left = 1;   /* (the menu had a slot for the row: row_takes_restart's answer) */
int dlss_fg_most() { return most; }
int fsr4_fg_most() { return 0; }
bool dlss_fg_forced() { return false; }
bool fsr4_fg_forced() { return false; }
static int sl_steps = 0;    /* (NVIDIA Streamline makes DLSS FG's frames for the first sl_steps steps, then gives up) */
static int step_at = 0;
bool dlssg_active() { return step_at < sl_steps; }
/* (Frame generation's Auto by DLSS FG, vk_framegen.cpp framegen_auto_dlss_update, in the cut but not run here: none
   settled, so Auto is the renderer's own; gpu/vk/tests/framegen/framegen_auto_dlss.cpp checks it) */
bool env_value_off(const char*) { return false; }
namespace framegen_rows {
struct AutoSettle { int value = -1; };
int auto_dlss_multiplier(int, int, int) { return 0; }
int auto_settle(AutoSettle& s, int, long long) { return s.value; }
}
int display_refresh_mhz() { return 60000; }
int frame_rate_cap_now() { return 60; }
int framegen_target_row() { return 0; }
namespace framegen_auto { int target_fps_of(int) { return 0; } }   /* (Display Hz) */
long long now_ns() { return 0; }
void logf(const char*, ...) {}
int framegen_restart_now(int v);     /* (the row's restart_value in the game's build, gpu/vk/settings/framegen.cpp) */
static int start_kind = -1; /* (the menu's slot: the row's restart_value at the start; -1 no slot) */
bool row_takes_restart(const int* value) {
    if (value != &opts.framegen || !slot_left) return false;
    start_kind = framegen_restart_now(*value);
    return true;
}
#include "cut/fg_hold_restart_value.inc"
#include "cut/fg_hold.inc"
static int hold_main(int argc, char** argv) {
    if (argc < 6) return 2;
    opts.framegen = atoi(argv[1]);   /* (as the options file had it at the start) */
    framegen_row_publish(opts.framegen);   /* (as the settings owner does, settings/framegen.cpp) */
    const bool fg_restart = atoi(argv[2]) != 0;   /* (the replay's queue's level follows frame generation here) */
    slot_left = atoi(argv[3]);
    most = atoi(argv[4]);
    sl_steps = atoi(argv[5]);
#include "cut/fg_hold_start.inc"
    int fail = 0;
    for (int i = 6; i < argc; i++, step_at++) {   /* (each: the row set to a value, then the multiplier and on/off that run) */
        int menu = 0, now = 0, on = 0, running = 0, pending = 0;
        const int n = sscanf(argv[i], "%d:%d:%d:%d:%d", &menu, &now, &on, &running, &pending);
        if (n != 3 && n != 5) return 2;
        opts.framegen = menu;
        framegen_row_publish(menu);   /* (as the settings owner does, settings/framegen.cpp) */
        const int ran = framegen_now();
        const bool runs = framegen_on();
        const int as_runs = framegen_running();
        const int waits = start_kind >= 0 && framegen_restart_now(menu) != start_kind;
        if (ran != now || runs != (on != 0) || (n == 5 && (as_runs != running || waits != pending))) {
            fprintf(stdout, "FAIL: started at %s, %s, row set to %d: runs %d (on %d, as it runs %d, restart pending %d), "
                    "expected %d (on %d", argv[1], dlssg_active() ? "Streamline making the frames" : "no Streamline", menu,
                    ran, (int)runs, as_runs, waits, now, on);
            if (n == 5) fprintf(stdout, ", as it runs %d, restart pending %d", running, pending);
            fprintf(stdout, ")\n");
            fail = 1;
        }
    }
    return fail;
}
static int run_case(const char* name) {
    std::vector<std::string> args{"hold"};
    std::string s = name;
    for (size_t at; (at = s.find(',')) != std::string::npos; s.erase(0, at + 1)) args.push_back(s.substr(0, at));
    args.push_back(s);
    std::vector<char*> argv;
    for (std::string& a : args) argv.push_back(a.data());
    return hold_main((int)argv.size(), argv.data());
}

TEST_CASE("frame generation's hold, case by case") {
    constexpr int kAlways = 99;
    struct Case { const char* name; int start, restart, slot, most, sl; std::vector<const char*> steps; };
    const Case cases[] = {
        {"2x at the start, turned off and back", 2, 1, 1, 0, 0, {"2:2:1", "0:2:1", "3:3:1", "0:3:1", "1:3:1", "8:8:1", "2:2:1"}},
        {"Off at the start, turned on", 0, 1, 1, 0, 0, {"2:0:0", "1:1:1", "4:1:1", "0:0:0", "3:0:0"}},
        {"Auto at the start", 1, 1, 1, 0, 0, {"0:0:0", "2:0:0", "1:1:1", "6:1:1"}},
        {"8x at the start, DLSS FG's runtime making 6x at most", 8, 1, 1, 5, 0, {"8:6:1", "0:6:1", "3:3:1", "0:3:1"}},
        {"the row takes no restart", 2, 0, 1, 0, 0, {"0:0:0", "3:3:1", "1:1:1", "2:2:1"}},
        {"no slot left in the menu for the row", 2, 1, 0, 0, 0, {"0:0:0", "3:3:1", "1:1:1"}},
        {"Off at the start, the row takes no restart", 0, 0, 1, 0, 0, {"2:2:1", "0:0:0"}},
        {"2x at the start without Streamline, the row's restart pending while it holds", 2, 1, 1, 0, 0,
         {"2:2:1:2:0", "0:2:1:2:1", "1:2:1:2:1", "3:3:1:3:0", "0:3:1:3:1", "2:2:1:2:0"}},
        {"Off at the start without Streamline, the row's restart pending while it holds", 0, 1, 1, 0, 0,
         {"2:0:0:0:1", "1:1:1:1:0", "0:0:0:0:0"}},
        {"2x at the start, NVIDIA Streamline making the frames", 2, 1, 1, 0, kAlways,
         {"2:0:0:2:0", "0:0:0:0:0", "1:0:0:1:0", "4:0:0:4:0", "0:0:0:0:0", "2:0:0:2:0"}},
        {"2x at the start, Streamline giving up with the row Off", 2, 1, 1, 0, 2,
         {"0:0:0:0:0", "0:0:0:0:0", "0:0:0:0:1", "2:2:1:2:0", "0:2:1:2:1"}},
        {"3x at the start, Streamline giving up at 3x", 3, 1, 1, 0, 1, {"3:0:0:3:0", "3:3:1:3:0", "0:3:1:3:1", "1:3:1:3:1"}},
        {"2x at the start, Streamline making the frames, the row taking no restart", 2, 0, 1, 0, kAlways,
         {"0:0:0:0:0", "2:0:0:2:0"}}};
    for (const Case& c : cases) {
        CAPTURE(c.name);
        std::string name = std::to_string(c.start) + "," + std::to_string(c.restart) + "," + std::to_string(c.slot) + "," +
                           std::to_string(c.most) + "," + std::to_string(c.sl);
        for (const char* s : c.steps) name += std::string(",") + s;
        const SelfRun r = run_self(name);
        CAPTURE(r.out);
        CHECK(r.status == 0);
    }
}
LS_SELF_MAIN(run_case)
