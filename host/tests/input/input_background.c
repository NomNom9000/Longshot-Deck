/* host/nn_hid.c's script parser, LIVE reader, input routing and Npad writer (cut) over authored memory, clock and API spies:
   pads behind another window, frame-clock holds, toggles, the mouse's buttons, Npad states with buttons alone (#1253,
   #1306, #3334). input_background.cpp runs each case in a process of its own. */
#include "gpu/vk/compat/longshot_env.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdarg.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)
#include "cut/hs_source.inc"   /* (headset_pad.h HS_SOURCE_*: read_input's record of where the input came from) */
;
#include "cut/input_hid_head.inc"
#include "cut/input_attr.inc"
#include "cut/input_api_sw_bind.inc"
#include "cut/input_api_pad.inc"
;
#include "cut/input_api_keys.inc"
;
#include "cut/input_sprint_blocked.inc"
static volatile long pad_count_now;
#include "game/settings_abi.h"
#define HOS_SETTING(field, otherwise) ((void)sizeof(((const LsSettings *)0)->field), setting_value(#field, (otherwise)))
#define HOS_SETTING_START(field, otherwise) ((void)sizeof(((const LsSettings *)0)->field), (otherwise))
int setting_value(const char *field, int otherwise);
int hos_input_held(void) { return setting_value("input_held", 0); }
const LsSettings *game_settings(void) { return 0; }
uint32_t hos_hold_toggles(const LsSettings *s) { (void)s; return (uint32_t)setting_value("hold_toggles", 0); }
#include "host/hold_toggle.h"
#include "host/input_movie.h"   /* (MoviePad: npad_states hands each read to the input recording, host/input_movie.c) */
static int toggle_flags, toggle_reset;
static struct { unsigned sprint_resets; int sprint, sprint_toggle; } binds;
static int controls_case, mouse_mode, native_free = 1, mouse_pointing;
static int mouse_let_go, game_menu_mouse, side_binds;   /* (the game's menus and the mouse's side buttons: menu_side_case) */
static int hud_on_mouse, hud_toggles;   /* (the HUD key on the middle button; the toggles it made: menu_side_case) */
static int held_keys[256], walk_mode, walk_speed;
static int player_stamps;   /* (host/nn_hid.c player_used: the input the game menus' cursor hides by; held_input_case) */
static uint64_t physical_buttons;
static int physical_deck_builtin;   /* (the Deck's built-in controls give gameplay input: its mouse must not) */
static int32_t physical_rstick;     /* (the right stick they give, which Steam's Desktop layout also drives the mouse with) */
static int32_t physical_rystick;    /* (the right stick's Y alone: a fix reading only its X passed the X case, #3334) */
static int InterlockedExchange(int *p, int v) { int old = *p; *p = v; return old; }
/* API spies must not collide with Windows SDK/import-library names. */
#define GetCurrentProcessId fixture_GetCurrentProcessId
#define InterlockedCompareExchange64 fixture_InterlockedCompareExchange64

typedef void *HWND;
typedef uint32_t DWORD;
typedef intptr_t LONG_PTR;
typedef struct { uint64_t x[32]; } Ctx;
enum { GWL_EXSTYLE = -20, WS_EX_TOOLWINDOW = 0x80, WS_EX_NOACTIVATE = 0x8000000,
       VK_MENU = 0x12, VK_CAPITAL = 0x14, VK_RETURN = 0x0d, VK_LEFT = 0x25, VK_UP, VK_RIGHT, VK_DOWN,
       VK_LBUTTON = 1, VK_RBUTTON = 2, VK_MBUTTON = 4, VK_XBUTTON1 = 5, VK_XBUTTON2 = 6 };
static int popout;   /* (a pop-out window of the game's has the keyboard: popout_case) */
static int front, menu_background, menu_open, bridge_active, bootstrap_polls, pad_merges, key_queries, mouse_queries, focus_queries, commands;
static int focus_gain_after_query;
static uint64_t bridge_buttons;
static int bridge_up;
typedef int64_t LONG64;
volatile LONG64 hos_present_count = 1000;
static int frame_reads;
LONG64 InterlockedCompareExchange64(volatile LONG64 *p, LONG64 value, LONG64 expected) {
    const LONG64 old = *p;
    frame_reads++;
    if (old == expected) *p = value;
    return old;
}
static int64_t now_ns = 10000000000LL, sampling;
typedef long LONG;   /* (the note layer's words: production gets it from windows.h) */
static int key_bind[HOS_KEY_N][2], pad_raw_now;   /* (the keys-only controls after the Switch's buttons) */
typedef int SRWLOCK;   /* (host/nn_hid.c guards the pad table with these since #1990) */
#define SRWLOCK_INIT 0
static int locks_held;
static void AcquireSRWLockExclusive(SRWLOCK *p) { (void)p; locks_held++; }
static void ReleaseSRWLockExclusive(SRWLOCK *p) { (void)p; locks_held--; }
static int pad_bind[HOS_KEY_N][2] = { [HOS_KEY_TOGGLE_HUD] = {-1, -1}, [HOS_KEY_SPRINT] = {-1, -1} };
static LONG hud_bind_generation;
static _Thread_local int sprint_frame, sprint_toggle_frame, sprint_excluded, input_in_front, input_snapshot_active, input_source;
static int sampled_key(int i, int k) { CHECK(input_snapshot_active); return key_bind[i][k]; }   /* (a read keeps the copy it began with) */
static int sampled_pad(int i, int k) { CHECK(input_snapshot_active); return pad_bind[i][k]; }
static uint64_t pad_after_menu, pad_raw_game;   /* (pad_raw_now stays 0 here: no pad input waits after the menu) */
static uint64_t bound_pad_buttons(uint64_t raw) { (void)raw; CHECK(!"a pad input waited after the menu"); return 0; }
static LONG oc_consumed_keys[256];
static uint64_t oc_consumed_pads;
static unsigned char act_taken_keys[256];   /* (the In play controls: none bound here, host/tests/input/in_play.c) */
static uint64_t act_pressed;
#include "host/tests/in_play_stub.h"
static uint64_t oc_replaced_sw, oc_latched_in;   /* (oc_notes: a Toggle latched before the wait, oc_pad_word) */
static int oc_waited;
volatile uint64_t hos_oc_note_bits;
volatile uint64_t hos_oc_note_pad_bits;
static int hos_oc_wait, hos_oc_last_kind;   /* (the game's note wait, as the fixture's game_note_wait answers it) */
static unsigned char *memory;
static char last_log[256];
static int origin_logs, script_logs;
static long long logged_origin;
volatile int64_t hos_hid_last_read;
volatile uint64_t hos_hid_buttons;   /* (the cheats system mod reads it) */
volatile uint64_t hos_hid_given;     /* (the word given: host_sys::input::buttons_given) */
volatile int hos_nvn_sync_log_on;
static int32_t bridge_stick[4];   /* (the bridge's sticks: the stick-directions and background-stick-exclusive cases) */
int hos_control_input(uint64_t *buttons, int32_t stick[4]) {
    if (bridge_up) stick[1] = 32767;
    *buttons |= bridge_buttons;
    for (int i = 0; i < 4; i++)
        if (bridge_stick[i]) stick[i] = bridge_stick[i];
    return bridge_active;
}
static int movie_begins, movie_ends, movie_read, movie_active;
static MoviePad movie_pad;
int hos_input_movie_active(void) {
    /* A live read must join the same handoff before it decides the movie is off. */
    CHECK(locks_held > 0);
    return movie_active;
}
int hos_input_movie_begin(MoviePad *given) {
    if (movie_read) *given = movie_pad;
    else movie_begins++;
    return movie_read;
}
void hos_input_movie_end(const MoviePad *p) { movie_pad = *p; movie_ends++; CHECK(movie_ends == movie_begins); }
static void *at(uint64_t address) { CHECK(address <= 512 - 8); return memory + address; }
#define GP(a) at(a)
static void *hos_guest_range(uint64_t a, uint64_t n) { return a <= 512 && n <= 512 - a ? memory + a : NULL; }
#define G32(a) (*(uint32_t *)at(a))
#define G64(a) (*(uint64_t *)at(a))
#define ARG(n) (c->x[n])
#define RET(value) (c->x[0] = (uint64_t)(value))

static int sprint_toggle_mode;   /* (the Toggle for Sprint, bind_sprint; the Sprint row on) */
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "hold_toggles") ? toggle_flags : !strcmp(field, "mouse_camera") ? mouse_mode
         : !strcmp(field, "controller_in_background") ? menu_background : !strcmp(field, "input_held") ? menu_open
         : otherwise;
}
int64_t hos_now_ns(void) { return now_ns; }
void hos_prompts_live(void) {}   /* (host/prompts.c: the button prompts follow the controls) */
volatile int hos_prompts_row = -1;   /* (host/prompts.c: "!prompts" in the live input) */
void game_bind(int set, int button, int slot, int code) { (void)set, (void)button, (void)slot, (void)code; }   /* ("!bind") */
void hos_log(const char *format, ...) {
    va_list args; va_start(args, format); vsnprintf(last_log, sizeof last_log, format, args); va_end(args);
    if (!strncmp(last_log, "hid: input script of ", 21)) {
        const char *stamp = strstr(last_log, "; origin_ns=");
        long long origin;
        CHECK(stamp && sscanf(stamp, "; origin_ns=%lld", &origin) == 1);
        CHECK(origin == now_ns);
        CHECK(++script_logs == 1);
    }
    if (!strncmp(last_log, "hid: input frame clock origin=", 29)) {
        origin_logs++;
        CHECK(sscanf(last_log, "hid: input frame clock origin=%lld native presents; rate=60", &logged_origin) == 1);
        CHECK(logged_origin == 1000);
        CHECK(!strcmp(last_log, "hid: input frame clock origin=1000 native presents; rate=60"));
    }
}
HWND GetForegroundWindow(void) {
    const HWND result = (HWND)(uintptr_t)(front ? 1 : 2);
    if (++focus_queries == focus_gain_after_query) front = 1;
    return result;
}
DWORD GetWindowThreadProcessId(HWND window, DWORD *pid) { *pid = window == (HWND)(uintptr_t)1 ? 10 : 20; return 1; }
DWORD GetCurrentProcessId(void) { return 10; }
LONG_PTR GetWindowLongPtrA(HWND window, int index) { (void)window; (void)index; return 0; }
int GetClassNameA(HWND window, char *text, int size) { (void)window; return snprintf(text, (size_t)size, "fixture"); }
short GetAsyncKeyState(int key) {
    key_queries++;
    return (controls_case ? held_keys[key & 255] : key == 'P' || key == 'D') ? (short)-32768 : 0;
}
int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses) {
    if (r2_pull) *r2_pull = 0;
    if (touch_presses) *touch_presses = 0;
    bootstrap_polls++; *buttons = 1ULL << B_Y; stick[0] = -31000;
    if (deck_builtin_input) *deck_builtin_input = 0;
    return 1;
}
void pads_read(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input) {
    /* The physical backend boundary is a spy; actual routing merges its result with the script below. */
    if (deck_builtin_input) *deck_builtin_input = physical_deck_builtin;
    if (controls_case) { *buttons |= physical_buttons; stick[2] = physical_rstick; stick[3] = physical_rystick; return; }
    pad_merges++; *buttons |= 1ULL << B_B; stick[0] = -12000; stick[2] = 8000;
}
static void binds_fresh(void) {}
void binds_load(void) {
    binds.sprint = 1, binds.sprint_toggle = sprint_toggle_mode;
    key_bind[B_X][0] = 'P';
    pad_bind[HOS_KEY_SPRINT][0] = pad_bind[HOS_KEY_SPRINT][1] = -1;
    /* (the left stick's and the camera's keys are bindings too: the defaults, WASD and the arrows) */
    key_bind[HOS_KEY_MOVE_UP][0] = 'W', key_bind[HOS_KEY_MOVE_DOWN][0] = 'S', key_bind[HOS_KEY_MOVE_LEFT][0] = 'A';
    key_bind[HOS_KEY_MOVE_RIGHT][0] = 'D', key_bind[HOS_KEY_CAM_UP][0] = VK_UP, key_bind[HOS_KEY_CAM_DOWN][0] = VK_DOWN;
    key_bind[HOS_KEY_CAM_LEFT][0] = VK_LEFT, key_bind[HOS_KEY_CAM_RIGHT][0] = VK_RIGHT;
    key_bind[HOS_KEY_WALK][0] = VK_CAPITAL;
    key_bind[B_ZL][0] = 'Z';
    if (side_binds) key_bind[B_A][1] = VK_XBUTTON1, key_bind[B_Y][1] = VK_LBUTTON, key_bind[HOS_KEY_WALK][1] = VK_XBUTTON2;
    key_bind[HOS_KEY_TOGGLE_HUD][0] = hud_on_mouse ? VK_MBUTTON : 0;
}
/* the native mouse look (no camera found: the motion goes to mouse_stick) and the mouse's sensitivity, which
   read_input calls */
int hos_mouse_native(void) { return controls_case ? (mouse_let_go ? 0 : native_free ? 1 : -1) : -1; }
/* (host/display.c: one of the game's menus has the mouse, the Insert menu closed) */
int hos_mouse_in_game_menu(void) { return game_menu_mouse; }
/* (host/posix/display_sdl.c: a Linux game screen with the mouse let go, and the presses its window's events name the
   game's; screen_buttons_case alone) */
static int screen_on;
static uint32_t screen_bits;
int hos_mouse_screen_buttons(uint32_t *down) { *down = screen_bits; return screen_on; }
/* (host/nn_hid.c, told by game-core's menus.rs: the item carousel, L or R held, shown in the last moment) */
static int item_choice_now;
int hos_mouse_item_choice(void) { return item_choice_now; }
static int hos_pointer_held(void) { return 0; }   /* (host/pad_mods.c: no mod holds the mouse here) */
static int capture_gone;   /* (host/display.c: let go since mouse_stick's last tick, which still says captured) */
int hos_mouse_captured_now(void) { return !capture_gone; }
void hos_mouse_native_free(int free) { native_free = free; }
static int native_stick = -1;   /* (what the native mouse camera was last told: the player's right stick turns the camera) */
void hos_mouse_native_stick(int held) { native_stick = held; }
static int right_held_still;   /* (a mod's transform with both right-stick factors 0: host/pad_mods.c) */
void hos_pad_transform_sticks(int32_t stick[4]) { if (right_held_still) stick[2] = stick[3] = 0; }
static int native_zr, native_wheel;   /* (#352: ZR, the aim, and L, the item wheel, held as the native camera is told) */
void hos_mouse_native_held(int zr, int wheel) { native_zr = zr, native_wheel = wheel; }
static void mouse_setup(void) {}
static void mouse_sens_keys(void) {}
static int mouse_motion[2];   /* (mouse_stick's: Steam's Desktop layout drives the mouse with the right stick) */
int mouse_stick(int32_t *x, int32_t *y, int held) {
    mouse_pointing = held; mouse_queries++;
    *x = mouse_motion[0]; *y = mouse_motion[1];
    return mouse_motion[0] || mouse_motion[1];   /* (the pointer taken in whenever it moved) */
}
void rx_request_frame_dump(void) { commands++; }
void rx_set_screenshot_ms(int64_t ms) { (void)ms; commands++; }
void rx_request_rdoc_capture(int frames) { (void)frames; commands++; }
void rx_flash_dark_arm(void) { commands++; }

static HoldToggle toggles;
static uint64_t hud_pad_mask(void);
#include "cut/input_hid_state.inc"
static int spy_sprint_on, spy_sprint_down, spy_sprint_l3, spy_sprint_toggle, spy_sprint_reset, spy_sprint_blocked;
uint64_t hos_sprint_input(uint64_t buttons, int on, int down, int l3, int toggle, int reset, int blocked) {
    spy_sprint_on = on, spy_sprint_down = down, spy_sprint_l3 = l3, spy_sprint_toggle = toggle;
    spy_sprint_reset = reset, spy_sprint_blocked = blocked;
    return buttons;
}
void game_live_cheat(int action) { (void)action; CHECK(!"unexpected live cheat"); }
int game_flight_shortcut_ready(void) { CHECK(!"unexpected cheat readiness query"); return 0; }
uint64_t game_jump_button(void) { CHECK(!"unexpected Jump button query"); return 0; }
/* (the Debug tab's Free camera, a game menu up, and that menu's 200 ms ending right after the next ask: free_camera_case) */
static int free_camera_row, game_menu_up, game_menu_ending;
int game_menu_screen_up(void) {
    CHECK(free_camera_row && "unexpected game menu query: no flight here");
    const int up = game_menu_up;
    if (game_menu_ending) game_menu_up = 0;
    return up;
}
void rx_option_set(int id, int value) { (void)id; (void)value; CHECK(!"unexpected cheat option change"); }
/* (the sprint-walk system mod's Walk, game.h game_walk_read and game_walk_stick, as walk.rs does it) */
static int walk_on, walk_was_down = 1;
int game_walk_read(int down, int readable) {
    const int toggle = walk_mode == 1;
    if (!toggle) walk_on = 0;
    if (!readable) {
        walk_was_down = 1;
        return toggle && walk_on;
    }
    if (toggle && down && !walk_was_down) walk_on = !walk_on;
    walk_was_down = down;
    return toggle ? walk_on : down;
}
void game_walk_stick(int x, int y, int walking, int32_t out[2]) {
    const int percent = walking ? (walk_speed >= 15 && walk_speed <= 90 ? walk_speed : 45) : 0;
    const int32_t tilt = percent ? (int32_t)(32767LL * percent * (x && y ? 7071 : 10000) / 1000000) : 32767;
    out[0] = x * tilt, out[1] = y * tilt;
}
int game_note_wait(void) { return hos_oc_wait; }
int game_note_wait_poll(void) { return hos_oc_wait; }
int game_note_kind(void) { return hos_oc_last_kind; }
void hos_gameplay_hud_toggle(void) { CHECK(hud_on_mouse && "unexpected HUD toggle with the shortcut unbound"); hud_toggles++; }
static void host_stick_read(int32_t stick[4]) { (void)stick; }
static int pads_open_seen, pads_r2_seen, pads_touch_seen;   /* (nn_hid.c pads_read's reading: none here) */
static int hook_source = -1;   /* (the source npad_states gave the Hookshot's assist at the last read) */
int hos_headset_hookshot(int pad, int pads, int source, int zr_held, int *fell) {
    hook_source = source, (void)pads, (void)zr_held, *fell = 0;
    return pad;
}
static int32_t pad_aim[2];
static void pads_stick_in(int32_t stick[4], const int32_t ps[4]);
static void aim_invert(uint64_t buttons, int32_t stick[4]) { (void)buttons, (void)stick; }
uint64_t game_minimap_input(uint64_t buttons, int enabled, int mode, int blocked) {
    (void)enabled; (void)mode; (void)blocked; return buttons;
}
uint64_t game_hookshot_input(uint64_t buttons, int pull, int deep_fire, int cancel, int blocked) {
    (void)pull, (void)deep_fire, (void)cancel, (void)blocked;
    return buttons;
}
static void host_drag_read(int32_t stick[4]) { (void)stick; }
static void player_used(void) { player_stamps++; }
static int flight_row = -1;   /* (No-clip flight: -1 the tools off, 0, 1: free_camera_case) */
static int flight_mode(void) { return flight_row; }
static int free_camera_on(void) { return free_camera_row; }
static int game_setting_get(const char *key) { (void)key; return 0; }
static void game_setting_set(const char *key, int value) { (void)key; (void)value; }
static void hos_pad_hook(int connected, int played, uint64_t *buttons, int32_t stick[4]) { (void)connected; (void)played; (void)buttons; (void)stick; }
static uint64_t hos_pad_menu_played(uint64_t word, const int32_t stick[4]) { (void)stick; return word; }
static void oc_track(uint64_t word) { (void)word; }
static uint64_t menu_consumed;
static int menu_reads;
static int menu_cancels;
static uint64_t menu_direction;
static int menu_stick, menu_reorder;
static int game_pause_page_interactive(void) { return menu_stick; }
typedef struct { uint64_t buttons; int consume_left; } GameMenuInput;
static GameMenuInput game_menu_input(uint64_t buttons, int playback, int cancel, uint64_t left, int reorder) {
    CHECK(locks_held > 0);
    CHECK(playback == (movie_read == MOVIE_PLAY_PAD));
    CHECK(!cancel || playback);
    menu_cancels += cancel;
    menu_reads++;
    menu_direction = left;
    menu_reorder = reorder;
    return (GameMenuInput){buttons & ~menu_consumed, menu_stick};
}
#include <math.h>
#include "host/stick_filter.h"
#include "host/kmap_down.h"
static void InterlockedExchange64(volatile LONG64 *p, LONG64 v) { *p = v; }
#include "cut/input_pad_player.inc"
#include "cut/input_hid_read.inc"
static volatile LONG pad_left_raw[2];
#include "cut/input_hid_npad.inc"
#include "cut/input_glue.inc"

static void packet4(uint64_t buttons, int32_t lx, int32_t ly, int32_t rx, int32_t ry) {
    static int64_t expected_sampling;
    Ctx context = {{0}};
    context.x[0] = 64; context.x[1] = 2; context.x[2] = 16; context.x[30] = 0x1234;
    G32(16) = NPAD_NO1;
    memset(memory + 64, 0xa5, 2 * STATE_SIZE + 8);
    npad_states(&context);
    CHECK(locks_held == 0);
    CHECK(context.x[0] == 2);
    CHECK(!input_snapshot_active);   /* (the report done, the copy is let go) */
    expected_sampling++;
    /* (the buttons alone, whatever the sticks: no direction bits 16-23. The game's own controllers read bits 16-19 as the
       D-pad, so a stick pushed forward with them held the D-pad and A pressed then did not roll) */
    for (int i = 0; i < 2; i++) {
        const uint64_t address = 64 + (uint64_t)i * STATE_SIZE;
        CHECK(G64(address) == (uint64_t)(expected_sampling - i));
        CHECK(G64(address + 8) == buttons);
        CHECK((int32_t)G32(address + 16) == lx && (int32_t)G32(address + 20) == ly);
        CHECK((int32_t)G32(address + 24) == rx && (int32_t)G32(address + 28) == ry);
        CHECK(G32(address + 32) == ATTR_CONNECTED && G32(address + 36) == 0);
    }
    for (int i = 0; i < 8; i++) CHECK(memory[64 + 2 * STATE_SIZE + i] == 0xa5);
    CHECK(commands == 0);
}
static void packet(uint64_t buttons, int32_t lx, int32_t ly, int32_t rx) { packet4(buttons, lx, ly, rx, 0); }
/* (stick-directions) Each stick pushed all the way in each direction, and both diagonals of each, with A held, then the
   D-pad's four with the left stick forward: the state carries the buttons alone, and a D-pad press still reaches it. With
   the sticks' direction bits (16-23) the left stick forward reached the game's controllers as a held D-pad bit, and A
   pressed while running forward did not roll */
static void stick_directions_case(void) {
    static const int32_t d[8][2] = {{0, 32767}, {0, -32767}, {-32767, 0}, {32767, 0},
                                    {-23170, 23170}, {23170, 23170}, {-23170, -23170}, {23170, -23170}};
    const uint64_t a = 1ULL << B_A;
    controls_case = front = bridge_active = 1;   /* (no pad or key of the player's held: the bridge's input alone, then none) */
    for (int stick = 0; stick < 2; stick++)
        for (int k = 0; k < 8; k++) {
            memset(bridge_stick, 0, sizeof bridge_stick);
            bridge_stick[2 * stick] = d[k][0], bridge_stick[2 * stick + 1] = d[k][1];
            bridge_buttons = a;
            packet4(a, bridge_stick[0], bridge_stick[1], bridge_stick[2], bridge_stick[3]);
        }
    static const int dpad[4] = {B_UP, B_DOWN, B_LEFT, B_RIGHT};
    memset(bridge_stick, 0, sizeof bridge_stick);
    bridge_stick[1] = 32767;
    for (int k = 0; k < 4; k++) {
        bridge_buttons = a | 1ULL << dpad[k];
        packet4(bridge_buttons, 0, 32767, 0, 0);
    }
    /* A hosted pause page consumes Confirm. The state and the reported buttons must both still carry Back. */
    movie_active = 1;
    menu_consumed = a;
    menu_stick = 1;
    bridge_stick[2] = 12345;
    bridge_buttons = a | 1ULL << B_B;
    packet4(1ULL << B_B, 0, 0, 12345, 0);
    CHECK(menu_direction == (1ULL << B_UP));
    CHECK(movie_pad.stick[1] == 32767);
    CHECK(hos_hid_given == (1ULL << B_B));
    /* A second read in the recording must repeat the first filtered answer even after the menu changes.
       Playback starts the next frame with the same unfiltered buttons and a fresh routing decision. */
    CHECK(movie_pad.bits == bridge_buttons);
    const int first = menu_reads;
    hos_hid_given = 0;   /* a repeat must use the movie's cached answer */
    movie_read = MOVIE_REPEAT_PAD;
    menu_consumed = 0;
    menu_stick = 0;
    packet4(1ULL << B_B, 0, 0, 12345, 0);
    CHECK(hos_hid_given == (1ULL << B_B));
    CHECK(menu_reads == first);
    CHECK(!movie_pad.rolls);
    movie_read = MOVIE_PLAY_PAD;
    movie_pad.rolls = 1;   /* (an In play roll, given to the game side again) */
    movie_pad.pause_cancel = 1;
    movie_pad.reorder = 1;
    pad_raw_player = 0;
    packet4(bridge_buttons, 0, 32767, 12345, 0);
    CHECK(menu_reorder && in_play_rolls);
    /* (the recording's buttons are the mods' chords', not the live pad's: hos_pad_raw_player) */
    CHECK(pad_raw_player == (LONG64)((movie_pad.bits & 0xffff) | (uint64_t)PAD_PLAYER_GIVEN << 32));
    movie_read = MOVIE_REPEAT_PAD;
    menu_consumed = a;
    pad_raw_player = 0;
    in_play_rolls = 0;
    packet4(bridge_buttons, 0, 32767, 12345, 0);
    CHECK(!in_play_rolls);   /* (a frame's later read, a recording's too, begins no roll again) */
    CHECK(pad_raw_player == (LONG64)((movie_pad.bits & 0xffff) | (uint64_t)PAD_PLAYER_GIVEN << 32));   /* (each read) */
    CHECK(menu_reads == first + 1);
    CHECK(menu_cancels == 1);
    movie_read = MOVIE_PLAY_PAD;
    movie_pad.pause_cancel = MOVIE_CANCEL_BEFORE;
    packet4(1ULL << B_B, 0, 32767, 12345, 0);
    CHECK(menu_cancels == 1 + MOVIE_CANCEL_BEFORE);
    movie_read = MOVIE_MERGE;
    movie_active = 0;
    menu_consumed = 0;
    memset(bridge_stick, 0, sizeof bridge_stick);
    bridge_buttons = 0, bridge_active = 0;
    key_bind[B_X][1] = 0x20;
    held_keys[0x11] = held_keys[0x20] = 1;
    packet(1ULL << B_X, 0, 0, 0);
    CHECK(!menu_reorder);
    held_keys[0x20] = 0;
    packet(0, 0, 0, 0);
    movie_active = menu_stick = held_keys[0x20] = 1;
    movie_pad.rolls = 0;
    packet(0, 0, 0, 0);
    CHECK(menu_reorder && movie_pad.reorder && movie_pad.rolls);   /* (recorded with the frame's buttons) */
    /* A replay that skipped the first frame still samples the held chord. */
    packet(0, 0, 0, 0);
    CHECK(menu_reorder && movie_pad.reorder);
    movie_read = MOVIE_PLAY_PAD;
    packet(0, 0, 0, 0);
    CHECK(menu_reorder);
    movie_read = MOVIE_MERGE;
    movie_active = 0;
    held_keys[0x11] = 0;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);
    held_keys[0x11] = 1;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);   /* Space never came up */
    held_keys[0x20] = 0;
    packet(0, 0, 0, 0);

    /* A text field takes the keyboard with both keys held. Giving focus
       back cannot restart the chord, even before Ctrl comes up. */
    held_keys[0x11] = held_keys[0x20] = 1;
    packet(0, 0, 0, 0);
    CHECK(menu_reorder);
    menu_open = 1;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);
    menu_open = 0;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);
    menu_open = 1;
    held_keys[0x11] = 0;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);
    menu_open = 0;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder);
    held_keys[0x20] = menu_stick = 0;
    packet(0, 0, 0, 0);
    held_keys[0x20] = 1;
    packet(1ULL << B_X, 0, 0, 0);
    held_keys[0x20] = 0;
    packet(0, 0, 0, 0);

    /* A second HUD binding on Space must respect a page's chord even after Ctrl comes up. */
    hud_on_mouse = 1;
    key_bind[HOS_KEY_TOGGLE_HUD][1] = 0x20;
    packet(0, 0, 0, 0);
    const int toggles = hud_toggles;
    menu_stick = held_keys[0x11] = held_keys[0x20] = 1;
    packet(0, 0, 0, 0);
    CHECK(menu_reorder && hud_toggles == toggles);
    held_keys[0x11] = menu_stick = 0;
    packet(0, 0, 0, 0);
    CHECK(!menu_reorder && hud_toggles == toggles);
    held_keys[0x20] = 0;
    packet(0, 0, 0, 0);
    held_keys[0x20] = 1;
    packet(0, 0, 0, 0);
    CHECK(hud_toggles == toggles + 1);
    held_keys[0x20] = hud_on_mouse = key_bind[HOS_KEY_TOGGLE_HUD][1] = 0;
    hud_toggles = toggles;
    packet(0, 0, 0, 0);
}

/* The real Npad writer, with the control socket boundary providing exclusive logical presses. */
static void hold_toggle_case(void) {
    const uint64_t r = 1ULL << B_R, plus = 1ULL << B_PLUS;
    front = bridge_active = 1;
    bridge_buttons = r; packet(r, 0, 0, 0);   /* Off: ordinary hold/release */
    bridge_buttons = 0; packet(0, 0, 0, 0);
    toggle_flags = 1 << B_R;
    bridge_buttons = r; packet(r, 0, 0, 0);
    packet(r, 0, 0, 0);   /* repeat */
    bridge_buttons = 0; packet(r, 0, 0, 0);
    bridge_buttons = r; packet(0, 0, 0, 0);
    bridge_buttons = 0; packet(0, 0, 0, 0);
    bridge_buttons = r; packet(r, 0, 0, 0);
    menu_open = 1; packet(0, 0, 0, 0);
    bridge_buttons = 0; packet(0, 0, 0, 0);
    bridge_buttons = r; packet(0, 0, 0, 0);   /* never latches within Insert */
    menu_open = 0; packet(0, 0, 0, 0);   /* must release after it closes */
    bridge_buttons = 0; packet(0, 0, 0, 0);
    bridge_buttons = r; packet(r, 0, 0, 0);
    bridge_buttons = 0; packet(r, 0, 0, 0);
    toggle_reset = 1; packet(0, 0, 0, 0);   /* display event during a polling gap, or rebinding */
    packet(0, 0, 0, 0);
    bridge_buttons = r; packet(r, 0, 0, 0);
    front = 0; packet(0, 0, 0, 0);
    front = 1; packet(0, 0, 0, 0);
    bridge_buttons = 0; packet(0, 0, 0, 0);
    bridge_buttons = r; packet(r, 0, 0, 0);
    bridge_buttons = plus; packet(plus, 0, 0, 0);   /* pause opens and drops the latch */
    bridge_buttons = 0; packet(0, 0, 0, 0);
    toggle_flags |= 1 << B_PLUS;
    bridge_buttons = plus; packet(plus, 0, 0, 0);   /* pause itself remains usable */
    packet(plus, 0, 0, 0); /* Plus stays an ordinary hold, even with a hand-written flag. */
    bridge_buttons = 0; packet(0, 0, 0, 0);
}

/* Sprint's input as npad_states hands it to hos_sprint_input (the sprint-walk mod's; a spy here): Sprint never presses A, so the game's buttons
   are the player's own; held, toggled, a toggled sprint held (never ended) by Insert, Plus and the focus lost, a bridge's
   exclusive input keeping the player's Sprint out, and a bridge's SPRINT counted as its key, behind other windows too */
#define SPY(on, down, toggle, reset, blocked) \
    CHECK(spy_sprint_on == (on) && spy_sprint_down == (down) && spy_sprint_toggle == (toggle) && \
          spy_sprint_reset == (reset) && spy_sprint_blocked == (blocked) && !spy_sprint_l3)
static void sprint_toggle_case(void) {
    const uint64_t a = 1ULL << B_A;
    controls_case = front = 1;
    sprint_toggle_mode = 1;
    key_bind[HOS_KEY_SPRINT][0] = 'G';
    held_keys['W'] = 1;
    packet(0, 0, 32767, 0);
    SPY(1, 0, 1, 0, 0);
    held_keys['G'] = 1; packet(0, 0, 32767, 0);   /* (no A from Sprint: the game's run comes from Link's flags) */
    SPY(1, 1, 1, 0, 0);
    menu_open = 1; packet(0, 0, 0, 0);            /* Insert open: no press is Sprint's, a toggled sprint is held */
    CHECK(!spy_sprint_reset && spy_sprint_blocked == (SPRINT_BLOCKED | SPRINT_AWAY));   /* (the keys may go to the menu) */
    menu_open = 0; packet(0, 0, 32767, 0);
    SPY(1, 1, 1, 0, 0);
    held_keys['G'] = 0; packet(0, 0, 32767, 0);
    SPY(1, 0, 1, 0, 0);
    physical_buttons = a; packet(a, 0, 32767, 0); /* the player's own A: theirs, untouched */
    physical_buttons = 0; packet(0, 0, 32767, 0);
    physical_buttons = 1ULL << B_PLUS; packet(1ULL << B_PLUS, 0, 32767, 0);   /* the game's pause: nothing ended, */
    SPY(1, 0, 1, 0, SPRINT_PAUSE);                /* (its press said, for the hold while the game stops under it) */
    packet(1ULL << B_PLUS, 0, 32767, 0);          /* (held: said once) */
    SPY(1, 0, 1, 0, 0);
    physical_buttons = 0; packet(0, 0, 32767, 0);
    front = 0; packet(0, 0, 0, 0);                /* the focus lost: away, a toggled sprint held, nothing ended */
    SPY(1, 0, 1, 0, SPRINT_AWAY);
    front = 1; packet(0, 0, 32767, 0);
    SPY(1, 0, 1, 0, 0);
    sprint_toggle_mode = 0;                       /* Toggle off: Sprint while held */
    held_keys['G'] = 1; packet(0, 0, 32767, 0);
    SPY(1, 1, 0, 0, 0);
    front = 0; packet(0, 0, 0, 0);                /* (held: the focus lost is not away, as before) */
    SPY(1, 0, 0, 0, 0);
    front = 1; packet(0, 0, 32767, 0);
    held_keys['G'] = 0;
    bridge_up = 1; bridge_active = 1; bridge_buttons = 1ULL << B_SPRINT; packet(0, 0, 32767, 0);
    CHECK(spy_sprint_down && !spy_sprint_blocked);   /* a bridge's SPRINT is Sprint's key, even exclusive */
    bridge_buttons = 0; packet(0, 0, 32767, 0);
    CHECK(!spy_sprint_down && spy_sprint_blocked);   /* an exclusive bridge input keeps the player's Sprint out */
    bridge_active = 0; packet(0, 0, 32767, 0);
}
#undef SPY

/* The game's menus' mouse clicks (game_core::menus), through the real hos_hid_tap and host_taps: a click is a short
   press of the host's own, which a Toggle on that button must not latch; the player's presses of it still do. */
static void hold_taps_case(void) {
    front = controls_case = 1;
    const uint64_t buttons[2] = {1ULL << B_R, 1ULL << B_A};
    const char *const taps[2] = {"0:R/75", "0:A/75"};
    for (int k = 0; k < 2; k++) {
        const uint64_t b = buttons[k];
        toggle_flags = (int)b;
        physical_buttons = 0; packet(0, 0, 0, 0);
        for (int click = 0; click < 2; click++) {   /* (each click: the button while it lasts, then nothing) */
            hos_hid_tap(taps[k]); packet(b, 0, 0, 0);
            now_ns += 80000000; packet(0, 0, 0, 0);
        }
        physical_buttons = b; packet(b, 0, 0, 0);   /* the player's press latches, */
        hos_hid_tap(taps[k]); packet(b, 0, 0, 0);   /* a click while it is held changes nothing, */
        now_ns += 80000000; packet(b, 0, 0, 0);     /* nor does the click's end, */
        physical_buttons = 0; packet(b, 0, 0, 0);
        hos_hid_tap(taps[k]); packet(b, 0, 0, 0);   /* nor a click while it is latched, */
        now_ns += 80000000; packet(b, 0, 0, 0);
        physical_buttons = b; packet(0, 0, 0, 0);   /* and the player's next press lets it go */
        physical_buttons = 0; packet(0, 0, 0, 0);
    }
}

/* Real read_input and Npad serialization: physical release must retain mouse routing. */
static void hold_mouse_case(void) {
    front = controls_case = 1;
    for (int mode = 0; mode <= 2; mode++) {
        mouse_mode = mode;
        for (int b = B_L; b <= B_ZR; b++) {
            toggle_flags = 1 << b;
            physical_buttons = 0; packet(0, 0, 0, 0);
            physical_buttons = 1ULL << b; packet(physical_buttons, 0, 0, 0);
            physical_buttons = 0; packet(1ULL << b, 0, 0, 0);
            /* (#352: ZR's aim keeps the native camera too, its nodes take the mouse; only L and R give it to the stick) */
            const int game_stick = b == B_L || b == B_R;
            if (mode == 1) CHECK(native_free == !game_stick && native_zr == (b == B_ZR) && native_wheel == (b == B_L));
            if (mode == 0 || (mode == 1 && game_stick)) CHECK(mouse_pointing == (b == B_L));
            physical_buttons = 1ULL << b; packet(0, 0, 0, 0);
            physical_buttons = 0; packet(0, 0, 0, 0);
        }
    }
}

static void hold_background_case(void) {
    controls_case = 1;
    front = 0; menu_background = 1;
    toggle_flags = 1 << B_ZL;
    physical_buttons = 1ULL << B_ZL; packet(physical_buttons, 0, 0, 0);
    physical_buttons = 0; packet(1ULL << B_ZL, 0, 0, 0);
    physical_buttons = 1ULL << B_ZL; packet(0, 0, 0, 0);
    physical_buttons = 0; packet(0, 0, 0, 0);
}

/* One of the game's menus takes the mouse: its capture ends, and the left, right and middle buttons are that menu's
   clicks (host/display.c game_menu_press). The side buttons are no menu's, so they stay their controls' there, as a
   key does: Mouse 4 on A confirms a choice of the text box (Longshot #1306). Through the real read_input. */
/* One of the game's screens on Linux (no pointing of its own) with the mouse let go: its window's events alone say which
   presses are the game's (hos_mouse_screen_buttons), through the real read_input. The left button is Y, Mouse 4 A */
static void screen_buttons_case(void) {
    const uint64_t a = 1ULL << B_A, y = 1ULL << B_Y;
    front = controls_case = side_binds = 1;
    mouse_mode = 1;   /* (Native: the fake camera has the capture until mouse_let_go) */
    walk_speed = 35;
    packet(0, 0, 0, 0);
    mouse_let_go = screen_on = 1; packet(0, 0, 0, 0);   /* a game screen opens: the mouse let go */
    held_keys[VK_LBUTTON] = 1, screen_bits = 1; packet(y, 0, 0, 0);   /* pressed on it: Y, from the first read that sees it */
    held_keys[VK_LBUTTON] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);   /* down, but the UI's (a click on a mod window): no Y */
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1, screen_bits = 1; packet(y, 0, 0, 0);   /* Y, then let go and pressed on a mod window */
    screen_bits = 0; packet(0, 0, 0, 0);                              /* between two reads: the new press is no Y */
    /* the game's input held (the Insert menu over the screen, a mod window with the focus): a press made meanwhile never
       counts, till let go and pressed again with the input free */
    held_keys[VK_LBUTTON] = 0; menu_open = 1; held_keys[VK_XBUTTON1] = 1, screen_bits = 8; packet(0, 0, 0, 0);
    menu_open = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1, screen_bits = 8; packet(a, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    /* a UI press still held as the screen closes and the camera takes the mouse again: no Y till let go and pressed */
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);
    screen_on = mouse_let_go = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* a screen opening with a press the host already names at the input's first read of it: Y at once */
    mouse_let_go = screen_on = 1, held_keys[VK_LBUTTON] = 1, screen_bits = 1; packet(y, 0, 0, 0);
    /* then, between two reads: let go, pressed again on a mod window and the screens closed, the camera's mouse back.
       The button is down at both reads, but the new press is the UI's: no Y till let go and pressed */
    screen_bits = 0, screen_on = mouse_let_go = 0; packet(0, 0, 0, 0);
    packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* Y on a screen and still held as the screens close: on while the host names that press, off at its up */
    mouse_let_go = screen_on = 1; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1, screen_bits = 1; packet(y, 0, 0, 0);
    screen_on = mouse_let_go = 0; packet(y, 0, 0, 0);
    packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* Y on a screen; between two reads let go, pressed on a mod window and the screens closed, the system's button state
       (read apart, later) still showing the up: the host tells the press as the UI's (shifted by 8), so it is never armed
       and is no Y once the system's state shows it down, one read after; let go, a press of the camera's mouse is Y */
    mouse_let_go = screen_on = 1; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1, screen_bits = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0, screen_bits = 1u << 8, screen_on = mouse_let_go = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);
    packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* the same with nothing counted on the screen (none carried past it): pressed on a mod window and the screens closed
       between two reads, the system's state a read late: no Y */
    mouse_let_go = screen_on = 1; packet(0, 0, 0, 0);
    screen_bits = 1u << 8, screen_on = mouse_let_go = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);
    packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0, screen_bits = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
}

static void menu_side_case(void) {
    const uint64_t a = 1ULL << B_A, y = 1ULL << B_Y;
    const int tilt = 32767 * 35 / 100;
    front = controls_case = side_binds = 1;
    mouse_mode = 1;   /* (Native: the fake camera has the capture until mouse_let_go) */
    walk_speed = 35;
    packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(a, 0, 0, 0);   /* in play, the mouse captured: Mouse 4 is A */
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 1; packet(0, 0, 0, 0);   /* a menu of the game's takes the mouse */
    held_keys[VK_XBUTTON1] = 1; packet(a, 0, 0, 0);   /* Mouse 4 is still A there */
    packet(a, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);    /* the left button is the menu's click, not Y */
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys['W'] = held_keys[VK_XBUTTON2] = 1; packet(0, 0, tilt, 0);   /* a keys-only control on Mouse 5: Walk */
    held_keys[VK_XBUTTON2] = 0; packet(0, 0, 32767, 0);
    held_keys['W'] = 0; packet(0, 0, 0, 0);
    /* held from the play into the menu and back: one press, as a key's */
    mouse_let_go = game_menu_mouse = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(a, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 1; packet(a, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 0; packet(a, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    /* the mouse free in play (Esc): no button of it is a control, and one held as a menu opens waits to be let go */
    mouse_let_go = 1; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(0, 0, 0, 0);
    game_menu_mouse = 1; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(a, 0, 0, 0);
    game_menu_mouse = 0; packet(a, 0, 0, 0);          /* the menu closed, the mouse still free: still the same press, as a key's */
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(0, 0, 0, 0);   /* pressed with the mouse free: not the game's */
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    /* held as the capture ends (the song sheet, shown while ZL is held, takes the mouse: Longshot #1130): the press stays
       the control's until it is let go. The left button is Y here; a press made in the menu is its click, never Y */
    mouse_let_go = game_menu_mouse = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 1; packet(y, 0, 0, 0);
    packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 0; packet(0, 0, 0, 0);
    /* the game's window goes behind another one while a press counts (hold the left button, Alt+Tab, let go over there):
       the click that brings the window back is nobody's, the mouse not captured yet. The player's mouse is not read
       while the window is behind, so the press must not wait there to count again */
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    front = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    front = 1; mouse_let_go = 1; held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);   /* the click that gives the window the focus */
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* the HUD key on a mouse button (the middle one here), held while the mouse is freed (Esc) and taken again: one
       press, as a key's, so one toggle. The held press counts, so the HUD key reads it down all the while */
    hud_on_mouse = 1; mouse_let_go = game_menu_mouse = 0; packet(0, 0, 0, 0);
    held_keys[VK_MBUTTON] = 1; packet(0, 0, 0, 0);
    CHECK(hud_toggles == 1);
    mouse_let_go = 1; packet(0, 0, 0, 0);
    mouse_let_go = 0; packet(0, 0, 0, 0);
    CHECK(hud_toggles == 1);
    held_keys[VK_MBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_MBUTTON] = 1; packet(0, 0, 0, 0);   /* a new press is a second toggle */
    CHECK(hud_toggles == 2);
    held_keys[VK_MBUTTON] = 0; packet(0, 0, 0, 0);
    hud_on_mouse = 0; hud_toggles = 0; mouse_let_go = 1; packet(0, 0, 0, 0);
    /* Mouse camera Off: the mouse is never the game's, in its menus neither */
    mouse_mode = 2; game_menu_mouse = 1; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
    /* As the stick: the same as Native (the fake stick never has the capture) */
    mouse_mode = 0; packet(0, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 1; packet(a, 0, 0, 0);
    held_keys[VK_XBUTTON1] = 0; packet(0, 0, 0, 0);
}

/* The Steam Deck's built-in controls expose a mouse interface as well as the pad (in its desktop layout R2 is a left
   click, L2 a right one), so a gameplay control bound to a mouse button fired twice: once from the pad, once from
   that click. While those controls give gameplay input the mouse's gameplay bindings must not count; its pointer and
   its clicks in one of the game's menus are not touched. Through the real read_input. */
static void deck_mouse_case(void) {
    const uint64_t a = 1ULL << B_A, y = 1ULL << B_Y;
    front = controls_case = side_binds = 1;
    mouse_mode = 1;   /* (Native: the fake camera holds the capture, so the mouse's buttons can be controls) */
    packet(0, 0, 0, 0);
    /* an ordinary pad: the left button is Y, as its binding says */
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    /* the Deck's built-in controls give gameplay input: the same click is not Y, and the pad's own press counts */
    physical_buttons = a; physical_deck_builtin = 1;
    packet(a, 0, 0, 0);
    /* let go and pressed again while they still give input: still nothing from the mouse */
    held_keys[VK_LBUTTON] = 0; packet(a, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(a, 0, 0, 0);
    /* the controls go, the button held through: it must be let go before it is Y again */
    physical_buttons = 0; physical_deck_builtin = 0;
    packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(y, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    /* one of the game's menus has the mouse: its pointer and left click are the menu's either way */
    mouse_let_go = game_menu_mouse = 1;
    physical_deck_builtin = 1; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 1; packet(0, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; packet(0, 0, 0, 0);
    physical_deck_builtin = 0; packet(0, 0, 0, 0);
    mouse_let_go = game_menu_mouse = 0; packet(0, 0, 0, 0);
    /* the mouse free in play (Esc): no button of it is a control, the built-in controls or not */
    mouse_let_go = 1;
    physical_buttons = a; physical_deck_builtin = 1;
    held_keys[VK_LBUTTON] = 1; packet(a, 0, 0, 0);
    held_keys[VK_LBUTTON] = 0; physical_buttons = 0; physical_deck_builtin = 0; packet(0, 0, 0, 0);
}

/* Steam's Desktop layout drives the Deck's mouse with the right stick as well as its buttons: with the built-in
   controls giving gameplay input the camera takes the pad's stick once, not the mouse's motion as well, and the
   pointer is still taken in so it does not fly across the window. Through the real read_input. */
static void deck_motion_case(void) {
    front = controls_case = 1;
    mouse_mode = 0;   /* (As the stick: the mouse's motion would be the right stick's) */
    physical_rstick = 8000;
    mouse_motion[0] = 20000;
    packet(0, 0, 0, 20000);   /* an ordinary mouse: its motion is the camera's, over the stick's */
    physical_deck_builtin = 1;
    const int before = mouse_queries;
    packet(0, 0, 0, 8000);    /* the built-in controls: the pad's stick alone */
    CHECK(mouse_queries > before);   /* (the pointer still taken in: captured and held at the center) */
    mouse_mode = 1;           /* (Native too: the camera hook is not asked for, the motion dropped) */
    packet(0, 0, 0, 8000);
    mouse_mode = 2;           /* (Off too: the built-in controls still take the pointer, its motion counts for nothing) */
    packet(0, 0, 0, 8000);
    physical_deck_builtin = 0; mouse_mode = 0;
    packet(0, 0, 0, 20000);   /* (the controls go: the mouse's motion is the camera's again) */
    mouse_motion[0] = mouse_motion[1] = 0; physical_rstick = 0;
}

/* The item carousel (Q, L held, or R: a row of items, turned by the right stick too) is shown: the mouse's motion steers
   nothing there, Mouse camera As the stick or Native (the game takes the stick while L or R is held), while the pointer
   is still taken in. Held over, the mouse's pointing stick ran the choice to the row's end (Longshot #2672); the wheel
   turns it (game-core's menus.rs). Through the real read_input. */
static void item_choice_motion_case(void) {
    const uint64_t l = 1ULL << B_L;
    front = controls_case = 1;
    mouse_mode = 0;   /* (As the stick) */
    mouse_motion[0] = 20000;
    packet(0, 0, 0, 20000);   /* in play: the mouse's motion is the right stick */
    physical_buttons = l;
    packet(l, 0, 0, 20000);   /* L held, the carousel not shown yet: still the stick's */
    item_choice_now = 1;
    int before = mouse_queries;
    packet(l, 0, 0, 0);       /* the carousel shown: the motion steers nothing */
    CHECK(mouse_queries > before);   /* (the pointer still taken in: captured and held at the center) */
    mouse_mode = 1;           /* (Native: L held takes the stick from the camera hook, the same path) */
    before = mouse_queries;
    packet(l, 0, 0, 0);
    CHECK(mouse_queries > before);
    /* a step of motion (mouse_stick's, stood in for here): Right in the report the game gets, for ITEM_PRESS_NS */
    const uint64_t right = 1ULL << B_RIGHT;
    item_choice_motion(200, now_ns);
    packet(l | right, 0, 0, 0);
    now_ns += ITEM_PRESS_NS; packet(l, 0, 0, 0);
    /* the row closed as L is let go: the press ends with it, and nothing waits */
    now_ns += ITEM_STEP_NS; item_choice_motion(200, now_ns); packet(l | right, 0, 0, 0);
    physical_buttons = 0; packet(0, 0, 0, 0);
    physical_buttons = l; packet(l, 0, 0, 0);
    /* the window behind another one: no press, and what moved before is gone on return */
    now_ns += ITEM_STEP_NS; item_choice_motion(200, now_ns);
    front = 0; packet(0, 0, 0, 0);
    front = 1; packet(l, 0, 0, 0);
    /* Esc lets the mouse go between two of mouse_stick's ticks: the motion's press ends with that read */
    now_ns += ITEM_STEP_NS; item_choice_motion(200, now_ns); packet(l | right, 0, 0, 0);
    capture_gone = 1; packet(l, 0, 0, 0);
    capture_gone = 0; packet(l, 0, 0, 0);
    /* L on a Toggle: the second press closes the row, and its report has no press of the row's */
    physical_buttons = 0; packet(0, 0, 0, 0);
    toggle_flags = (int)l;
    now_ns += ITEM_STEP_NS;
    physical_buttons = l; packet(l, 0, 0, 0);
    physical_buttons = 0; packet(l, 0, 0, 0);          /* latched: the row stays open */
    item_choice_motion(200, now_ns); packet(l | right, 0, 0, 0);
    now_ns += ITEM_STEP_NS; item_choice_motion(200, now_ns);
    physical_buttons = l; packet(0, 0, 0, 0);          /* pressed again: the row closes, a step ready */
    physical_buttons = 0; toggle_flags = 0; packet(0, 0, 0, 0);
    item_choice_now = 0; physical_buttons = 0; mouse_mode = 0;
    packet(0, 0, 0, 20000);   /* (the carousel gone: the motion is the camera's again) */
    mouse_motion[0] = 0;
}

/* The player's input hides the game menus' cursor until the mouse moves (host/display.c gm_cursor_shown), so an input
   counts when it goes down, not at every read while it stays down: the ocarina's song sheet is open while ZL is held,
   and a ZL held on a pad or the Z key counted at every read, so the cursor the mouse had just shown was hidden again
   before the menu used it and its hover failed (Longshot #1253). Through the real read_input. */
static void held_input_case(void) {
    const uint64_t zl = 1ULL << B_ZL, l = 1ULL << B_L;
    front = controls_case = 1;
    packet(0, 0, 0, 0); CHECK(player_stamps == 0);
    held_keys['Z'] = 1; packet(zl, 0, 0, 0); CHECK(player_stamps == 1);   /* a key goes down: the player's input */
    for (int i = 0; i < 5; i++) packet(zl, 0, 0, 0);
    CHECK(player_stamps == 1);                                            /* held: not at every read */
    held_keys['Z'] = 0; packet(0, 0, 0, 0); CHECK(player_stamps == 1);    /* let go: not an input */
    held_keys['Z'] = 1; packet(zl, 0, 0, 0); CHECK(player_stamps == 2);   /* down again: one more */
    held_keys['Z'] = 0; packet(0, 0, 0, 0);
    physical_buttons = zl; packet(zl, 0, 0, 0); CHECK(player_stamps == 3);   /* a pad's button the same */
    for (int i = 0; i < 5; i++) packet(zl, 0, 0, 0);
    CHECK(player_stamps == 3);
    physical_buttons = zl | l; packet(zl | l, 0, 0, 0); CHECK(player_stamps == 4);   /* a second one, the first held */
    physical_buttons = l; packet(l, 0, 0, 0); CHECK(player_stamps == 4);
    physical_buttons = 0; packet(0, 0, 0, 0); CHECK(player_stamps == 4);
}

/* A DualSense's touchpad as Map and Pause, from the pads' reading (nn_hid.c pads_touch_buttons, review F15): Minus or Plus
   held where the pads were read for the game, in front or behind as they count there, never over the Insert menu nor into
   an exclusive source's word. Through the real read_input. */
static void touch_buttons_case(void) {
    const uint64_t minus = 1ULL << B_MINUS, plus = 1ULL << B_PLUS;
    front = controls_case = 1;
    pads_touch_seen = 2; packet(plus, 0, 0, 0);            /* in front: Pause */
    pads_touch_seen = 1; packet(minus, 0, 0, 0);           /* Map */
    pads_touch_seen = 0; packet(0, 0, 0, 0);
    menu_open = 1, pads_touch_seen = 2; packet(0, 0, 0, 0);   /* the Insert menu open: none */
    menu_open = 0, pads_touch_seen = 0; packet(0, 0, 0, 0);
    front = 0, menu_background = 1, pads_touch_seen = 2; packet(plus, 0, 0, 0);   /* behind, the pads counting there */
    menu_background = 0; packet(0, 0, 0, 0);                                      /* behind, the pads not counting */
    menu_background = 1, bridge_active = 1; packet(0, 0, 0, 0);                   /* an exclusive bridge: its word alone */
    bridge_active = 0, pads_touch_seen = 0; packet(0, 0, 0, 0);
    front = 1, menu_background = 0;
}

/* A mod's window popped out beside the game (Progress on a second screen), clicked: it has the keyboard, and it is the
   game's process in front. What is typed or clicked there never reaches the game, and the controller stays the game's
   whatever Controller in background says, but not over the Insert menu. Through the real read_input. */
static void popout_case(void) {
    const uint64_t zl = 1ULL << B_ZL;
    front = controls_case = popout = 1;
    held_keys['Z'] = 1; packet(0, 0, 0, 0);           /* a key typed in it */
    held_keys['Z'] = 0; packet(0, 0, 0, 0);
    physical_buttons = zl; packet(zl, 0, 0, 0);       /* the controller: the game's */
    CHECK(hook_source == HS_SOURCE_BEHIND);
    physical_rstick = 20000; packet(zl, 0, 0, 20000);
    menu_open = 1; packet(0, 0, 0, 0);                /* the Insert menu open: its own */
    menu_open = 0; packet(zl, 0, 0, 20000);
    physical_buttons = 0, physical_rstick = 0; packet(0, 0, 0, 0);
    hud_toggles = 0, hud_on_mouse = 1, pad_bind[HOS_KEY_TOGGLE_HUD][0] = HOS_PAD_NORTH;                /* Toggle HUD on a controller's button: still its shortcut */
    pad_raw_game = 1ULL << HOS_PAD_NORTH; packet(0, 0, 0, 0); CHECK(hud_toggles == 1);
    pad_raw_game = 0; packet(0, 0, 0, 0); CHECK(hud_toggles == 1);
    hud_on_mouse = 0, popout = 0, pad_bind[HOS_KEY_TOGGLE_HUD][0] = -1;
    held_keys['Z'] = 1; packet(zl, 0, 0, 0);          /* the game's window again: its keys too */
    held_keys['Z'] = 0; packet(0, 0, 0, 0);
}

/* The Debug tab's Free camera takes L and R (its height) and the sticks in play, and leaves them to the game's own menus:
   there L and R turn the pause menu's pages and the stick moves its cursor. Only the Insert menu stopped it, so with
   the camera on the pause menu turned no page and its cursor did not move. Flying too, the flight never takes them
   while the camera is on, even when the menu's moment ends between two reads. Through the real npad_states. */
static void free_camera_case(void) {
    const uint64_t a = 1ULL << B_A, l = 1ULL << B_L, r = 1ULL << B_R;
    const uint64_t axes = (uint64_t)(uint16_t)20000 | (uint64_t)(uint16_t)-9000 << 48;
    front = bridge_active = free_camera_row = 1;
    bridge_buttons = a | r, bridge_stick[0] = 20000, bridge_stick[3] = -9000;
    packet4(a, 0, 0, 0, 0);   /* in play: R and the sticks are the camera's */
    CHECK(free_camera_height == 1 && free_camera_axes == axes);
    bridge_buttons = a | l; packet4(a, 0, 0, 0, 0);
    CHECK(free_camera_height == -1 && free_camera_axes == axes);
    game_menu_up = 1;   /* the pause menu up: L, R and the sticks are the menu's, and the camera holds still */
    packet4(a | l, 20000, 0, 0, -9000);
    CHECK(free_camera_height == 0 && free_camera_axes == 0);
    bridge_buttons = a | r; packet4(a | r, 20000, 0, 0, -9000);
    CHECK(free_camera_height == 0 && free_camera_axes == 0);
    game_menu_up = 0;   /* closed: the camera's again */
    packet4(a, 0, 0, 0, 0);
    CHECK(free_camera_height == 1 && free_camera_axes == axes);
    flight_row = 1;   /* flying too: in play the camera's, never the flight's */
    bridge_buttons = a | l; packet4(a, 0, 0, 0, 0);
    CHECK(free_camera_height == -1 && free_camera_axes == axes && flight_input == 0);
    game_menu_up = game_menu_ending = 1;   /* the menu up as the camera asks, gone as the flight would: the game's */
    packet4(a | l, 20000, 0, 0, -9000);
    CHECK(free_camera_height == 0 && free_camera_axes == 0 && flight_input == 0);
    game_menu_ending = flight_row = 0;
    free_camera_row = 0;   /* the camera off: the game's, and no menu asked */
    bridge_buttons = a | r; packet4(a | r, 20000, 0, 0, -9000);
    CHECK(free_camera_height == 0 && free_camera_axes == 0);
}

/* With Mouse camera on Native, the camera's angles are the mouse's own, put back at every update, unless the player's
   right stick turns the camera (host/mouse_native.c hos_mouse_native_stick). Behind another window with Controller in
   background on, the pad's right stick reached the game but the native camera was never told, so it put its angles
   back each frame and the camera only wiggled (Longshot #3334). Behind with the pads kept out, the player's pads don't
   turn it (a script or the bridge still can): not a stick held at the last read in front. Through the real read_input. */
static void background_stick_case(void) {
    const int32_t tilt = 20000;
    controls_case = 1;
    mouse_mode = 1;   /* (Native: the fixture's camera has the capture) */
    menu_background = 1;   /* (Controller in background) */
    front = 1;
    packet(0, 0, 0, 0); CHECK(native_stick == 0);                              /* in front, the stick at rest */
    front = 0;
    physical_rystick = tilt; packet4(0, 0, 0, 0, tilt); CHECK(native_stick == 1);   /* behind, the pad's Y alone: a stick */
    physical_rystick = -tilt; packet4(0, 0, 0, 0, -tilt); CHECK(native_stick == 1);
    physical_rystick = 0; packet(0, 0, 0, 0); CHECK(native_stick == 0);         /* behind, let go */
    physical_rstick = tilt; packet(0, 0, 0, tilt); CHECK(native_stick == 1);    /* behind, the pad's X alone */
    physical_rstick = -tilt; packet(0, 0, 0, -tilt); CHECK(native_stick == 1);
    physical_rstick = 0; packet(0, 0, 0, 0); CHECK(native_stick == 0);          /* behind, let go */
    front = 1;
    physical_rstick = tilt; packet(0, 0, 0, tilt); CHECK(native_stick == 1);   /* in front: the stick turns it */
    front = 0;
    packet(0, 0, 0, tilt); CHECK(native_stick == 1);                           /* behind, still held */
    menu_background = 0;   /* (Controller in background off: the pads count in front only) */
    packet(0, 0, 0, 0); CHECK(native_stick == 0);                              /* behind, the pad kept out: not the last held */
    front = 1;
    packet(0, 0, 0, tilt); CHECK(native_stick == 1);                           /* in front again */
    /* a mod's transform holding the right stick at rest (input.pad.transform, both factors 0): the stick the game is
       given turns nothing, so the mouse keeps the camera */
    right_held_still = 1;
    packet(0, 0, 0, tilt); CHECK(native_stick == 0);
    right_held_still = 0;
    packet(0, 0, 0, tilt); CHECK(native_stick == 1);
    physical_rstick = 0; packet(0, 0, 0, 0);
    CHECK(key_queries > 0);
}

/* The two other ways read_input leaves early behind another window now tell the native camera too: the control
   bridge's exclusive input (hos_control_input returning nonzero), and HOS_INPUT_EXCLUSIVE's scripted run. A right stick
   on either turns the camera; centred, it does not (Longshot #3334). The script is HOS_INPUT_SCRIPT=0:RRIGHT/200 with
   HOS_INPUT_EXCLUSIVE=1. Through the real read_input. */
static void background_stick_exclusive_case(void) {
    const int32_t tilt = 20000;
    controls_case = 1;
    mouse_mode = 1;   /* (Native: the fixture's camera has the capture) */
    menu_background = 1;
    front = 0;
    /* (the script's press holds the right stick's X for its first 200 ms: the early read is the script's alone) */
    packet(0, 0, 0, 32767); CHECK(native_stick == 1);   /* scripted exclusive, the stick tilted */
    CHECK(hook_source == HS_SOURCE_SCRIPT);            /* (the Hookshot's source: the script's alone) */
    now_ns += 1000000000LL;   /* (1 s: the press over, the run still exclusive for 5 s more) */
    packet(0, 0, 0, 0); CHECK(native_stick == 0);      /* scripted exclusive, centred */
    /* (the control bridge's exclusive input, the script's press over) */
    bridge_active = 1;
    bridge_stick[2] = tilt;
    packet(0, 0, 0, tilt); CHECK(native_stick == 1);   /* the bridge's exclusive stick turns it */
    CHECK(hook_source == HS_SOURCE_BRIDGE);            /* (handed over from the script: another source, not the same) */
    memset(bridge_stick, 0, sizeof bridge_stick);
    packet(0, 0, 0, 0); CHECK(native_stick == 0);      /* the bridge's exclusive input, centred */
    bridge_active = 0;
    packet(0, 0, 0, 0);
    CHECK(hook_source == HS_SOURCE_SCRIPT);            /* (and back to the script, still exclusive) */
    /* (the script's run over: the player's again, behind with the pads counting, behind with them not, in front) */
    now_ns += 6000000000LL;
    packet(0, 0, 0, 0);
    CHECK(hook_source == HS_SOURCE_BEHIND);
    menu_background = 0;
    packet(0, 0, 0, 0);
    CHECK(hook_source == HS_SOURCE_NONE);
    front = 1;
    packet(0, 0, 0, 0);
    CHECK(hook_source == HS_SOURCE_FRONT);
    front = 0, menu_background = 1;
}

/* Walk reads its raw key before the Npad button latch. Neither toggle drives the other. */
static void walk_toggle_case(void) {
    const uint64_t zl = 1ULL << B_ZL;
    const int tilt = 32767 * 35 / 100;
    front = controls_case = 1;
    walk_speed = 35;
    for (int mode = 0; mode <= 1; mode++) {
        walk_mode = 0; packet(0, 0, 0, 0);   /* clear Walk's own state before this mode */
        walk_mode = mode;
        toggle_flags = 1 << B_ZL;
        held_keys['W'] = held_keys[VK_CAPITAL] = held_keys['Z'] = 1;
        packet(zl, 0, tilt, 0);
        packet(zl, 0, tilt, 0);   /* held/repeated reads change neither latch */
        held_keys[VK_CAPITAL] = held_keys['Z'] = 0;
        packet(zl, 0, mode ? tilt : 32767, 0);
        held_keys['Z'] = 1; packet(0, 0, mode ? tilt : 32767, 0);
        held_keys['Z'] = 0; packet(0, 0, mode ? tilt : 32767, 0);
        held_keys[VK_CAPITAL] = 1; packet(0, 0, mode ? 32767 : tilt, 0);
        memset(held_keys, 0, sizeof held_keys);
        packet(0, 0, 0, 0);
    }
    walk_mode = 1;
    held_keys['W'] = held_keys[VK_CAPITAL] = held_keys['Z'] = 1;
    packet(zl, 0, tilt, 0);
    held_keys[VK_CAPITAL] = held_keys['Z'] = 0; packet(zl, 0, tilt, 0);
    /* Insert clears Switch-button latches, but preserves Walk's chosen walking state. */
    menu_open = 1; packet(0, 0, 0, 0);
    held_keys[VK_CAPITAL] = held_keys['Z'] = 1; packet(0, 0, 0, 0);
    menu_open = 0; packet(0, 0, tilt, 0);   /* the closing press rearms neither */
    held_keys[VK_CAPITAL] = held_keys['Z'] = 0; packet(0, 0, tilt, 0);
    held_keys['Z'] = 1; packet(zl, 0, tilt, 0);
    held_keys['Z'] = 0; packet(zl, 0, tilt, 0);
    /* Focus loss has the same distinction; only a fresh Walk press changes its mode. */
    front = 0; packet(0, 0, 0, 0);
    held_keys[VK_CAPITAL] = held_keys['Z'] = 1;
    front = 1; packet(0, 0, tilt, 0);
    held_keys[VK_CAPITAL] = held_keys['Z'] = 0; packet(0, 0, tilt, 0);
    held_keys['Z'] = 1; packet(zl, 0, tilt, 0);
    held_keys['Z'] = 0; packet(zl, 0, tilt, 0);
    /* Plus/Minus and rebinding reset Switch buttons, not the separate Walk state. */
    for (int b = B_PLUS; b <= B_MINUS; b++) {
        physical_buttons = 1ULL << b; packet(physical_buttons, 0, tilt, 0);
        physical_buttons = 0; packet(0, 0, tilt, 0);
        held_keys['Z'] = 1; packet(zl, 0, tilt, 0);
        held_keys['Z'] = 0; packet(zl, 0, tilt, 0);
    }
    toggle_reset = 1; packet(0, 0, tilt, 0);
    packet(0, 0, tilt, 0);
    held_keys['Z'] = 1; packet(zl, 0, tilt, 0);
    held_keys['Z'] = 0; packet(zl, 0, tilt, 0);
    toggle_flags = 0; packet(0, 0, tilt, 0);
    held_keys[VK_CAPITAL] = 1; packet(0, 0, 32767, 0);
    CHECK(oc_consumed_pads == 0);
}

static void append_live(const char *text) {
    const char *path = getenv("HOS_INPUT_LIVE"); CHECK(path);
    FILE *file = fopen(path, "ab"); CHECK(file);
    CHECK(fputs(text, file) >= 0 && fclose(file) == 0);
}

static void frame_clock_case(const char *name) {
    const int hold = !strcmp(name, "frame-hold");
    const int live = !strcmp(name, "live-frame");
    const int reuse = !strcmp(name, "reuse-frame");
    const int wall = !strcmp(name, "wall") || !strcmp(name, "zero") || !strcmp(name, "empty");
    CHECK(hold || live || reuse || wall);
    front = hold || wall;
    packet(hold || wall ? 1ULL << B_A : 0, 0, hold || wall ? 32767 : 0, 0);
    if (hold) {
        now_ns += 7000000000LL; /* no native present returns during a compile */
        packet(1ULL << B_A, 0, 32767, 0);
        CHECK(hos_hid_last_read == now_ns); /* HID diagnostics stay wall-clock */
        hos_present_count = 1011;
        packet(1ULL << B_A, 0, 32767, 0);
        hos_present_count = 1012; /* exactly 200 virtual ms, relative to initial frame 1000 */
        packet(0, 0, 0, 0);
        CHECK(pad_merges == 0 && key_queries == 0 && mouse_queries == 0);
        hos_present_count = 1311;
        packet(0, 0, 0, 0); /* exclusive margin still held at 5183 ms */
        hos_present_count = 1312;
        packet((1ULL << B_B) | (1ULL << B_X), 32767, 0, 8000);
        CHECK(pad_merges > 0 && frame_reads > 0);
    } else if (wall) {
        now_ns += 7000000000LL;
        packet((1ULL << B_B) | (1ULL << B_X), 32767, 0, 8000);
        CHECK(pad_merges > 0 && frame_reads == 0);
    } else if (live) {
        append_live("0:A+LUP/200"); now_ns += 30000000;
        packet(0, 0, 0, 0); /* incomplete live line remains unconsumed */
        hos_present_count = 1060;
        append_live("\n"); now_ns += 30000000;
        packet(1ULL << B_A, 0, 32767, 0);
        CHECK(presses[0].start_ms == 1000 && presses[0].end_ms == 1200);
        append_live("0:B/200\n"); now_ns += 5000000;
        packet(1ULL << B_A, 0, 32767, 0); /* file polling stays on the 30 ms wall clock */
        now_ns += 30000000;
        packet((1ULL << B_A) | (1ULL << B_B), 0, 32767, 0);
        CHECK(presses[1].start_ms == 1000);
        now_ns += 7000000000LL;
        packet((1ULL << B_A) | (1ULL << B_B), 0, 32767, 0);
        hos_present_count = 1072;
        packet(0, 0, 0, 0);
    } else {
        for (int i = 0; i < MAX_PRESSES; i++) CHECK(parse_presses("0:A/200", 0, 1) == 1);
        now_ns += 7000000000LL;
        CHECK(parse_presses("0:B/200", 0, 1) == 0);
        hos_present_count = 1012;
        CHECK(parse_presses("0:B/200", 200, 1) == 0); /* original strict reuse boundary */
        hos_present_count = 1013;
        CHECK(parse_presses("0:B/200", 216, 1) == 1);
        packet(1ULL << B_B, 0, 0, 0);
        CHECK(npresses == MAX_PRESSES);
    }
    CHECK(script_logs == (getenv("HOS_INPUT_SCRIPT") && *getenv("HOS_INPUT_SCRIPT") ? 1 : 0));
    CHECK(bootstrap_polls == 1);
    CHECK(origin_logs == (wall ? 0 : 1));
}

static const struct { const char *name; void (*run)(void); } own_cases[] = {
    {"sprint-toggle", sprint_toggle_case}, {"walk-toggle", walk_toggle_case}, {"hold-mouse", hold_mouse_case},
    {"hold-background", hold_background_case}, {"screen-buttons", screen_buttons_case}, {"menu-side-buttons", menu_side_case},
    {"deck-mouse", deck_mouse_case}, {"item-choice-motion", item_choice_motion_case}, {"deck-motion", deck_motion_case},
    {"stick-directions", stick_directions_case}, {"background-stick", background_stick_case},
    {"background-stick-exclusive", background_stick_exclusive_case}, {"held-input", held_input_case},
    {"hold-taps", hold_taps_case}, {"hold-toggle", hold_toggle_case}, {"touch-buttons", touch_buttons_case},
    {"free-camera", free_camera_case}, {"popout", popout_case},
};
int input_case(const char *name) {
    CHECK(!pads_in_background(NULL, 0));   /* out of the box: the window in front only */
    CHECK(pads_in_background(NULL, 1));    /* the menu's row */
    CHECK(pads_in_background("1", 0));     /* HOS_INPUT_BACKGROUND=1 without the menu */
    CHECK(!pads_in_background("0", 1));    /* HOS_INPUT_BACKGROUND=0 wins over the menu */
    memory = calloc(512, 1); CHECK(memory);
    for (size_t i = 0; i < sizeof own_cases / sizeof *own_cases; i++)
        if (!strcmp(name, own_cases[i].name)) return own_cases[i].run(), 0;
    if (!strcmp(name, "frame-hold") || !strcmp(name, "live-frame") || !strcmp(name, "reuse-frame") ||
        !strcmp(name, "wall") || !strcmp(name, "zero") || !strcmp(name, "empty"))
        return frame_clock_case(name), 0;
    front = !strcmp(name, "foreground") || !strcmp(name, "exclusive-foreground");
    menu_background = !strcmp(name, "pads-menu") || !strcmp(name, "pads-off");
    const int exclusive = !strncmp(name, "exclusive-", 10);
    const int pads = !exclusive && (front || !strcmp(name, "pads-env") || !strcmp(name, "pads-menu"));
    const uint64_t physical = pads ? (1ULL << B_B) | (front ? 1ULL << B_X : 0) : 0;
    if (!strcmp(name, "live-background")) {
        packet(0, 0, 0, 0);
        append_live("0:A+LUP/200"); now_ns += 30000000;
        packet(0, 0, 0, 0); /* incomplete authored line is not consumed */
        append_live("\n"); now_ns += 30000000;
        packet(1ULL << B_A, 0, 32767, 0);
        now_ns += 200000000;
        packet(0, 0, 0, 0); /* consumed once, then released at the actual hold boundary */
    } else if (!strcmp(name, "no-script-background")) {
        packet(0, 0, 0, 0);
    } else {
        packet((1ULL << B_A) | physical, pads ? (front ? 32767 : -12000) : 0, 32767, pads ? 8000 : 0);
        now_ns += 201000000;
        packet(physical, pads ? (front ? 32767 : -12000) : 0, 0, pads ? 8000 : 0);
        if (exclusive) {
            CHECK(pad_merges == 0 && key_queries == 0 && mouse_queries == 0);
            now_ns += 5100000000LL;
            packet(front ? (1ULL << B_B) | (1ULL << B_X) : 0, front ? 32767 : 0, 0, front ? 8000 : 0);
        }
    }
    CHECK(script_logs == (getenv("HOS_INPUT_SCRIPT") && *getenv("HOS_INPUT_SCRIPT") ? 1 : 0));
    CHECK(bootstrap_polls == 1); /* production startup poll is allowed, but its Y/stick result is discarded */
    if (!front) {
        CHECK(key_queries == 0 && mouse_queries == 0);
        if (!pads) CHECK(pad_merges == 0);
    }
    if (!strcmp(name, "script-background")) CHECK(strstr(last_log, "game window not in front"));
    if (front) CHECK(pad_merges > 0 && key_queries > 0 && mouse_queries > 0);
    CHECK(focus_queries > 0);
    CHECK(oc_consumed_pads == 0);   /* the note wait stays 0: the ocarina note layer took no pad button */
    return 0;
}
int hos_headset_live(void) { return 0; }   /* (host/headset_pad.c: no headset) */
int hos_popout_focused(void) { return popout; }   /* (host/display.c, posix/display_sdl.c) */
