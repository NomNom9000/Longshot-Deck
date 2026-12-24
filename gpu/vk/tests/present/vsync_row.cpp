// The V-Sync row chooses the present mode (create_swapchain's own lines, Windows and Linux): Auto mailbox (Windows:
// immediate without one), On FIFO, Off immediate; Auto is FIFO while DLSS-G makes the frames (swapchain_dlssg, the real
// dlss_fg_runs, dlss_fg_most, framegen_now: #2695, a 4x of a runtime making 1 runs as DLSS-G's 2x) and with NVIDIA's driver
// on Linux (vsync_auto_fifo, #3372).
#include "check.h"
#include "mod_toml.h"
#include "src_rules.h"
#include "std_all.h"
#include "gpu/vk/framegen_route.h"
namespace framegen_route = mkwvk::framegen_route;
enum VkPresentModeKHR { VK_PRESENT_MODE_IMMEDIATE_KHR = 0, VK_PRESENT_MODE_MAILBOX_KHR = 1, VK_PRESENT_MODE_FIFO_KHR = 2 };
enum DlssWhy { DLSS_OK, DLSS_NEEDS_RTX };
struct Options { int framegen = 0, vsync = 0; } opts;
int row = 0;
bool asked = false, streamline = false, temporal = true;
DlssWhy why = DLSS_OK;
struct Fg { std::atomic<bool> start_failed{false}; std::atomic<unsigned> most_known{0}; };
Fg& fgs() { static Fg f; return f; }
int vsync_row() { return row; }
bool dlssg_active() { return streamline; }
int dlssg_frames_most() { return streamline ? 1 : 0; }
bool fg_chosen() { return asked; }
bool fg_asked() { return fg_chosen() && !dlssg_active(); }
int framegen_running() { return opts.framegen; }
std::atomic<int> auto_dlss_settled{-1};
bool dlss_fg_wanted() { return asked; }
bool temporal_wanted() { return temporal; }
DlssWhy dlss_why() { return why; }
void logf(const char*, ...) {}
namespace headset { bool is = false; bool on() { return is; } }
enum class Sw { vsync_auto_fifo };
struct { struct { bool vsync_auto_fifo = false; bool set(Sw) const { return false; } } policy; } dev;
#include "cut/vsync_dlss.inc"
int framegen_most() { return dlss_fg_most(); }
#include "cut/fg_capped.inc"
#include "cut/vsync_framegen_now.inc"
#include "cut/vsync_swapchain_lines.inc"
VkPresentModeKHR choose(const std::vector<VkPresentModeKHR>& modes) {
#include "cut/vsync_choice.inc"
    return mode;
}
namespace menu {
Options opts;
namespace headset { bool is = false; bool on() { return is; } }
#include "cut/vsync_row_menu.inc"
}

const VkPresentModeKHR I = VK_PRESENT_MODE_IMMEDIATE_KHR, M = VK_PRESENT_MODE_MAILBOX_KHR, F = VK_PRESENT_MODE_FIFO_KHR;
const std::vector<VkPresentModeKHR> all{F, M, I}, no_mailbox{F, I}, fifo_only{F};
const bool windows = LONGSHOT_TEST_WINDOWS;
struct Case { int row; const std::vector<VkPresentModeKHR>* modes; VkPresentModeKHR want; };
static void modes_are(std::initializer_list<Case> cases) {
    for (const Case& c : cases) {
        row = c.row;
        CAPTURE(c.row);
        CAPTURE(c.modes->size());
        CHECK(choose(*c.modes) == c.want);
    }
}
static const std::initializer_list<Case> plain = {
    {0, &all, M}, {0, &no_mailbox, windows ? I : F}, {0, &fifo_only, F}, {1, &all, F}, {1, &no_mailbox, F},
    {1, &fifo_only, F}, {2, &all, I}, {2, &no_mailbox, I}, {2, &fifo_only, F}};

TEST_CASE("the row's choice; the headset makes Auto Off") {
    for (int v = 0; v <= 2; v++) {
        menu::opts.vsync = v;
        CHECK(menu::vsync_row() == v);
        menu::headset::is = true;
        CHECK(menu::vsync_row() == (v ? v : 2));
        CHECK(menu::opts.vsync == v);
        menu::headset::is = false;
    }
}

TEST_CASE("the present mode for each V-Sync choice") {
    modes_are(plain);
    opts.framegen = 3;   // (the renderer's own frame generation: as without it)
    modes_are(plain);
    asked = true;        // (DLSS-G at 2x and up: Auto FIFO)
    modes_are({{0, &all, F}, {0, &no_mailbox, F}, {0, &fifo_only, F}, {1, &all, F}, {2, &all, I}, {2, &no_mailbox, I}});
    asked = false, opts.framegen = 0;
}

TEST_CASE("the multiplier as it runs and whose frames they are") {
    // (`most` NGX's answer, 0 before; `now` framegen_now: at most most + 1 while DLSS-G makes them, #2695)
    struct Made { int framegen; unsigned most; bool given_up; DlssWhy why; bool asked; bool dlssg; int now; } made[] = {
        {4, 0, false, DLSS_OK, true, true, 4}, {2, 1, false, DLSS_OK, true, true, 2}, {3, 1, false, DLSS_OK, true, true, 2},
        {4, 1, false, DLSS_OK, true, true, 2}, {4, 3, false, DLSS_OK, true, true, 4}, {5, 3, false, DLSS_OK, true, true, 4},
        {8, 3, false, DLSS_OK, true, true, 4}, {8, 5, false, DLSS_OK, true, true, 6}, {7, 5, false, DLSS_OK, true, true, 6},
        {2, 1, true, DLSS_OK, true, false, 2}, {8, 1, true, DLSS_OK, true, false, 8},
        {2, 1, false, DLSS_NEEDS_RTX, true, false, 2}, {8, 5, false, DLSS_OK, false, false, 8},
        {1, 3, false, DLSS_OK, true, false, 1}, {0, 3, false, DLSS_OK, true, false, 0},
    };
    for (const Made& c : made) {
        opts.framegen = c.framegen, fgs().most_known = c.most, fgs().start_failed = c.given_up, why = c.why, asked = c.asked;
        CAPTURE(c.framegen);
        CAPTURE(c.most);
        CAPTURE(c.given_up);
        row = 0;
        CHECK(framegen_now() == c.now);
        CHECK(swapchain_framegen() == (c.now >= 2 ? std::min(c.now, 4) : 0));
        CHECK(swapchain_dlssg() == c.dlssg);
        CHECK(choose(all) == (c.dlssg ? F : M));
        CHECK(choose(no_mailbox) == (c.dlssg || !windows ? F : I));
        row = 1;
        CHECK(choose(all) == F);
        row = 2;
        CHECK(choose(all) == I);
    }
    asked = true, why = DLSS_OK, fgs().start_failed = false, fgs().most_known = 1;
    CHECK(!dlss_fg_runs(3));   // (more made frames than the runtime makes: not DLSS-G's)
    CHECK(dlss_fg_runs(1));
    temporal = false, opts.framegen = 4;   // (no temporal Upscaler: no DLSS-G inputs)
    CHECK(framegen_now() == 4);
    CHECK(swapchain_framegen() == 4);
    CHECK(!swapchain_dlssg());
    headset::is = true;   // (the headset: no frame made)
    CHECK(framegen_now() == 0);
    CHECK(swapchain_framegen() == 0);
    CHECK(!swapchain_dlssg());
    headset::is = false, temporal = true;
}

TEST_CASE("Auto at DLSS FG's settled multiplier; through Streamline") {
    asked = true, why = DLSS_OK, fgs().start_failed = false, opts.framegen = 1, row = 0;
    struct AutoCase { unsigned most; bool given_up; int settled; int now; bool dlssg; } autos[] = {
        {1, false, 2, 2, true}, {5, false, 4, 4, true}, {1, false, 1, 1, false},
        {1, false, 0, 1, false}, {1, false, -1, 1, false}, {1, true, 2, 1, false}};
    for (const AutoCase& c : autos) {
        fgs().most_known = c.most, fgs().start_failed = c.given_up, auto_dlss_settled = c.settled;
        CAPTURE(c.settled);
        CAPTURE(c.given_up);
        CHECK(framegen_now() == c.now);
        CHECK(swapchain_framegen() == (c.now >= 2 ? c.now : 0));
        CHECK(swapchain_dlssg() == c.dlssg);
        CHECK(choose(all) == (c.dlssg ? F : M));
    }
    fgs().start_failed = false, fgs().most_known = 1, auto_dlss_settled = 2, opts.framegen = 3;
    CHECK(framegen_now() == 2);   // (a fixed multiplier: the row's, whatever Auto settled at)
    opts.framegen = 1, streamline = true;
    CHECK(framegen_now() == 0);
    CHECK(!swapchain_dlssg());
    auto_dlss_settled = -1;
    for (int f : {2, 4, 8}) {   // (Streamline's loader shows the frames: the swapchain as without frame generation)
        opts.framegen = f;
        CAPTURE(f);
        CHECK(framegen_now() == 0);
        CHECK(swapchain_framegen() == 0);
        CHECK(!swapchain_dlssg());
        CHECK(dlss_fg_most() == 1);
        CHECK(choose(all) == M);
        CHECK(choose(no_mailbox) == (windows ? I : F));
    }
    streamline = false;
}

TEST_CASE("NVIDIA's driver on Linux: Auto is FIFO (vsync_auto_fifo, #3372)") {
    dev.policy.vsync_auto_fifo = true, asked = false, fgs().most_known = 1;
    for (int f : {0, 1, 3}) {
        opts.framegen = f;
        CAPTURE(f);
        modes_are({{0, &all, F}, {0, &no_mailbox, F}, {0, &fifo_only, F}, {1, &all, F}, {1, &no_mailbox, F},
                   {2, &all, I}, {2, &no_mailbox, I}, {2, &fifo_only, F}});
    }
    asked = true, opts.framegen = 2;
    modes_are({{0, &all, F}});
    dev.policy.vsync_auto_fifo = false, asked = false, opts.framegen = 0;
    modes_are({{0, &all, M}});
}

TEST_CASE("the row's declaration and the present's wiring") {
    const std::string r = mod_setting(read_repo_file("game/mods/graphics/mod.toml"), "vsync");
    CHECK((toml_options(r) == std::vector<std::string>{"Auto", "On", "Off"}));
    CHECK(toml_line(r, "presetExempt") == "true");
    CHECK(toml_line(r, "store") == "\"options\"");
    CHECK(toml_line(r, "restart").empty());
    CHECK(src_has(toml_line(r, "place"), "tab = \"display\""));
    const std::string present = repo_block("gpu/vk/vk_replay.cpp", "OutputTrialSource trial, VkFormat framegen_format) {");
    CHECK(src_has(present, "vsync_changed"));
    const size_t at = src_at(present, "vsync_now = ");
    CHECK(src_has(present.substr(at, present.find(';', at) - at), "swapchain_dlssg()"));
    const std::string dlss = read_repo_file("gpu/vk/vk_dlss.cpp");
    CHECK(src_has(src_block(dlss, "bool fg_start(Fg& g) {"), "g.most_known = g.most;\n    g.start_failed = false;"));
    CHECK(src_has(src_block(dlss, "int dlss_fg_frames("), "if ((unsigned)count > g.most) {"));
}
