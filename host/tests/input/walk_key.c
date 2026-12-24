/* Walking on the keyboard (host/nn_hid.c read_input): with the Walk key held (Caps Lock), or toggled, the movement keys tilt
   the left stick to the Walk speed row's share (the sprint-walk mod's walk.rs, stood in for here); pads and mouse keep theirs;
   Toggle not while the menu has the keys or the window is behind; the key rebinds. argv: defaults <folder>. */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include "gpu/vk/vk_api.h"
#include "host/headset_pad.h"   /* (HS_SOURCE_*: read_input's record of where the input came from) */
#include "host/hold_toggle.h"
typedef long LONG;
typedef unsigned long DWORD;
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static void AcquireSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void AcquireSRWLockShared(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockShared(SRWLOCK *p) { (void)p; }
#define VK_LBUTTON 0x01
#define VK_RBUTTON 0x02
#define VK_MBUTTON 0x04
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#define VK_TAB 0x09
#define VK_RETURN 0x0D
#define VK_SHIFT 0x10
#define VK_CONTROL 0x11
#define VK_MENU 0x12
#define VK_CAPITAL 0x14
#define VK_SPACE 0x20
#define VK_LEFT 0x25
#define VK_UP 0x26
#define VK_RIGHT 0x27
#define VK_DOWN 0x28
#define MAX_PATH 260
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG o = *p; *p = v; return o; }
static LONG InterlockedCompareExchange(volatile LONG *p, LONG v, LONG c) { LONG o = *p; if (o == c) *p = v; return o; }
static void Sleep(int ms) { (void)ms; }
static char logs[8192];   /* (every line logged, one a line) */
static void hos_log(const char *f, ...) {
    const size_t n = strlen(logs);
    va_list a;
    va_start(a, f);
    vsnprintf(logs + n, sizeof logs - n - 1, f, a);
    va_end(a);
    strcat(logs, "\n");
}
static const char *ini_dir;
#ifdef _WIN32
#define EXE_SEP "\\"
#else
#define EXE_SEP "/"
#endif
static DWORD GetModuleFileNameA(void *m, char *b, DWORD n) { (void)m; return (DWORD)snprintf(b, n, "%s" EXE_SEP "longshot.exe", ini_dir); }
#define hos_game_path_a(b,n) GetModuleFileNameA(0,b,n)
static const char *hos_options_file(void) {   /* (host/options_path.c: here, beside the exe) */
    static char p[600];
    DWORD n = GetModuleFileNameA(0, p, 560);
    while (n && p[n - 1] != 92 && p[n - 1] != 47) n--;
    snprintf(p + n, sizeof p - n, "longshot_options.ini");
    return p;
}
#include "host/tests/game_options_stub.h"
#include "host/tests/game_binds_stub.h"
#include "host/tests/in_play_stub.h"
/* the keys held, the Insert menu (its hold of the input), the Walk mode and Walk speed rows, the window in front */
static int held[256], menu_open, walk_mode, walk_speed, front = 1;
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "input_held") ? menu_open : otherwise;
}
/* (the ocarina's note wait, game.h: none here) */
int game_note_wait(void) { return 0; }
int game_note_wait_poll(void) { return 0; }
static int pads_touch_seen;   /* (nn_hid.c pads_read's touchpad press: none here) */
int game_note_kind(void) { return 0; }
static int32_t pad_aim[2];   /* (Invert aiming's record of the pads' right stick, #1084: host/tests/input/aim_invert.c) */
static void pads_stick_in(int32_t stick[4], const int32_t ps[4]);
static short GetAsyncKeyState(int vk) { return held[vk & 255] ? (short)0x8000 : 0; }
static int64_t hos_now_ns(void) { return 0; }
/* read_input's other sources: no script, no Skip title presses, no control bridge, the window as front says */
static int npresses;
static int64_t script_end_ms;
static int64_t script_elapsed_ms(int64_t now) { (void)now; return 0; }
static void scripted_input(uint64_t *b, uint64_t *taps, int32_t s[4]) { (void)b; (void)taps; (void)s; }
/* (the sprint-walk system mod's Walk, game.h: a stand-in doing what game/mods/sprint-walk's walk.rs does, with the
   fixture's Walk mode and Walk speed rows) */
enum { WALK_SPEED_DEFAULT = 45 };
static int walk_on, walk_was_down = 1;
int game_walk_read(int down, int readable) {
    const int toggle = walk_mode == 1;
    if (!toggle) walk_on = 0;
    if (!readable) {
        walk_was_down = 1;
        return toggle && walk_on;
    }
    if (toggle && down && !walk_was_down) walk_on = !walk_on, hos_log("hid: walking %s (Walk mode Toggle)", walk_on ? "on" : "off");
    walk_was_down = down;
    return toggle ? walk_on : down;
}
void game_walk_stick(int x, int y, int walking, int32_t *out) {
    const int percent = walking ? (walk_speed >= 15 && walk_speed <= 90 ? walk_speed : WALK_SPEED_DEFAULT) : 0;
    const int32_t tilt = percent ? (int32_t)(32767LL * percent * (x && y ? 7071 : 10000) / 1000000) : 32767;
    out[0] = x * tilt, out[1] = y * tilt;
    static int logged_at;
    if (percent && (x || y) && percent != logged_at)
        logged_at = percent, hos_log("hid: walking: the movement keys tilt the left stick to %d%% (%d, %d)", percent, out[0], out[1]);
}
int hos_control_input(uint64_t *buttons, int32_t stick[4]) { (void)buttons; (void)stick; return 0; }   /* (host/control.c: off) */
static int game_in_front(void) { return front; }
static volatile LONG pad_raw_now;
/* (#1563) key() now asks the host policy whether the keyboard counts; this fixture's cases are all keyboard-on */
static int keyboard_counts(int vk) { (void)vk; return 1; }
static uint64_t pad_after_menu, pad_raw_game;   /* (main shares this state with the ocarina note word) */
static void player_used(void) {}
void hos_gameplay_hud_toggle(void) {}
#include "host_settings.h"
#include "cut/walk_head.inc"
;
#include "host/stick_filter.h"
#include "host/kmap_down.h"
#include "cut/walk_code.inc"

/* Sprint's read: none here */
static int sprint_now;
enum { SPRINT_KEY = 1, SPRINT_PAD = 2 };
static int pad_sprint_down(void) { return 0; }
static int sprint_read(void) { return sprint_now; }
static int sprint_frame_read(void) { return sprint_frame; }   /* (read_input sets it; npad_states, not cut here, reads it) */
/* a controller's sticks and the captured mouse as the right stick, as a case sets them */
static int32_t pad_stick[4], mouse_right[2];
static int mouse_captured;
static void pads_read(uint64_t *b, int32_t s[4], int *deck_builtin_input) { (void)deck_builtin_input; (void)b; stick_max(s, pad_stick); }
int hos_mouse_native(void) { return -1; }
int hos_mouse_in_game_menu(void) { return 0; }
int hos_mouse_screen_buttons(uint32_t *down) { *down = 0; return 0; }   /* (Linux's game screens: none here) */
int hos_mouse_item_choice(void) { return 0; }   /* (the item carousel not shown) */
__attribute__((unused)) static int item_row_live, item_mouse_live;   /* (nn_hid.c's, npad_states' to read: not cut here) */
int hos_mouse_captured_now(void) { return 0; }
static int hos_pointer_held(void) { return 0; }
void hos_mouse_native_free(int free) { (void)free; }
void hos_mouse_native_stick(int held) { (void)held; }
void hos_pad_transform_sticks(int32_t stick[4]) { (void)stick; }   /* (host/pad_mods.c: no mod's transform) */
void hos_mouse_native_held(int zr, int wheel) { (void)zr, (void)wheel; }   /* (#352: ZR and the item wheel, held) */
static void mouse_setup(void) {}
static void mouse_sens_keys(void) {}
static int mouse_stick(int32_t *x, int32_t *y, int pointing) {
    (void)pointing;
    if (!mouse_captured) return 0;
    *x = mouse_right[0], *y = mouse_right[1];
    return 1;
}
int game_pause_page_interactive(void) { return 0; }
typedef int64_t LONG64;
static void InterlockedExchange64(volatile LONG64 *p, LONG64 v) { *p = v; }
#include "cut/input_pad_player.inc"
#include "cut/walk_read_input.inc"

static int fails;
#define CHECK(c) do { if (!(c)) { printf("FAIL line %d: %s\n", __LINE__, #c); fails++; } } while (0)
static uint64_t buttons;
static int32_t st[4];
static void poll(void) {
    uint64_t taps = 0;
    int reorder = 0;
    read_input(&buttons, &taps, st, &reorder);
    CHECK(!reorder);
    CHECK(oc_consumed_pads == 0);   /* the inactive note layer must not consume the controller while walking */
    /* Sprint's Toggle as the controls left it (on by default: it does nothing with the Sprint row off, as here); no
       exclusive input in these cases */
    CHECK(sprint_toggle_frame == 1 && !sprint_excluded);
}
static void release(void) { memset(held, 0, sizeof held); }
static int near_share(int32_t v, int percent) {   /* (a straight tilt: percent of 32767, within one step) */
    const int64_t want = 32767LL * percent / 100;
    return v >= want - 1 && v <= want + 1;
}
static int diagonal_share(int32_t x, int32_t y, int percent) {   /* (a diagonal's length: percent of 32767, within 0.5%) */
    const double want = 32767.0 * percent / 100, have2 = (double)x * x + (double)y * y;
    return x != 0 && (x == y || x == -y) && have2 > want * want * 0.99 && have2 < want * want * 1.01;
}
static int logged(const char *text) { return strstr(logs, text) != NULL; }
static void defaults(void) {
    binds_load();
    CHECK(game_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == VK_CAPITAL && game_binding(HOS_BIND_KEY, HOS_KEY_WALK, 1) == 0);
    CHECK(game_binding(HOS_BIND_PAD, HOS_KEY_WALK, 0) == -1);   /* keys only */
    CHECK(WALK_SPEED_DEFAULT >= 20 && WALK_SPEED_DEFAULT <= 90);
    /* running: W gives the stick's edge, W and D both axes' (as before) */
    release(), held['W'] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 32767 && st[2] == 0 && st[3] == 0);
    held['D'] = 1, poll();
    CHECK(st[0] == 32767 && st[1] == 32767);
    /* Hold (the default): with Caps Lock held, the row's share; the row unset: its default, logged once */
    release(), held['W'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] == 0 && near_share(st[1], WALK_SPEED_DEFAULT));
    {
        char line[96];
        snprintf(line, sizeof line, "hid: walking: the movement keys tilt the left stick to %d%% (0, %d)", WALK_SPEED_DEFAULT, st[1]);
        CHECK(logged(line));
    }
    held['S'] = 1, held['W'] = 0, poll();
    CHECK(st[0] == 0 && near_share(-st[1], WALK_SPEED_DEFAULT));
    /* a diagonal walks too: its length is the share, not each axis */
    release(), held['W'] = held['A'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] < 0 && diagonal_share(st[0], st[1], WALK_SPEED_DEFAULT));
    /* Caps Lock alone moves nothing; the camera keys keep their edge */
    release(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 0 && st[2] == 0 && st[3] == 0);
    held[VK_UP] = held[VK_LEFT] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 0 && st[2] == -32767 && st[3] == 32767);
    /* a controller's stick is not scaled, held alone or with a key that walks */
    release(), held[VK_CAPITAL] = 1, pad_stick[1] = 30000, poll();
    CHECK(st[1] == 30000);
    held['S'] = 1, pad_stick[1] = 0, pad_stick[0] = -32767, poll();
    CHECK(st[0] == -32767 && near_share(-st[1], WALK_SPEED_DEFAULT));
    memset(pad_stick, 0, sizeof pad_stick);
    /* nor the mouse's right stick */
    release(), mouse_captured = 1, mouse_right[0] = 12000, mouse_right[1] = -5000, held['W'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[2] == 12000 && st[3] == -5000 && near_share(st[1], WALK_SPEED_DEFAULT));
    mouse_captured = 0, mouse_right[0] = mouse_right[1] = 0;
    /* the Walk speed row: 15 to 90, anything else its default */
    const int speeds[][2] = {{60, 60}, {15, 15}, {90, 90}, {10, WALK_SPEED_DEFAULT}, {95, WALK_SPEED_DEFAULT}, {0, WALK_SPEED_DEFAULT}};
    for (unsigned i = 0; i < sizeof speeds / sizeof *speeds; i++) {
        walk_speed = speeds[i][0];
        release(), held['D'] = held[VK_CAPITAL] = 1, poll();
        CHECK(near_share(st[0], speeds[i][1]) && st[1] == 0);
        held['W'] = 1, poll();
        CHECK(diagonal_share(st[0], st[1], speeds[i][1]));
    }
    CHECK(logged("hid: walking: the movement keys tilt the left stick to 60% (19660, 0)"));
    walk_speed = 0;
    /* Toggle: a press walks until the next one */
    walk_mode = 1;
    release(), held['W'] = 1, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT) && logged("hid: walking on (Walk mode Toggle)"));
    held[VK_CAPITAL] = 0, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767 && logged("hid: walking off (Walk mode Toggle)"));
    held[VK_CAPITAL] = 0, poll();
    CHECK(st[1] == 32767);
    /* not while the Insert menu has the keys, and a key held as it closes counts after its release */
    held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    menu_open = 1, held[VK_CAPITAL] = 1, poll();
    menu_open = 0, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));   /* (still on: the press inside the menu and the one held out of it) */
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767);   /* (off: a press of its own) */
    held[VK_CAPITAL] = 0, poll();
    /* nor while the window is behind another one (Alt+Tab back with the key held) */
    held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    front = 0, held[VK_CAPITAL] = 1, poll();
    front = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767);
    /* Hold chosen in the Insert menu drops the toggled walk, also when Toggle is chosen again before it closes */
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    menu_open = 1, walk_mode = 0, poll(), walk_mode = 1, poll();
    menu_open = 0, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();   /* (a press of its own after it: on again) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();   /* (off) */
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on, then Hold) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* back to Hold: walking only while the key is held */
    walk_mode = 0, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* rebinding: Caps Lock given to another control leaves Walk; another key walks; Reset to defaults */
    game_bind(HOS_BIND_KEY, HOS_SW_X, 0, VK_CAPITAL);
    CHECK(game_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == 0);
    poll();
    CHECK(st[1] == 32767 && (buttons >> HOS_SW_X & 1));
    game_bind(HOS_BIND_KEY, HOS_KEY_WALK, 0, 'V');
    release(), held['W'] = held['V'] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* a mouse button: only while the mouse is captured, once the click that captured it was let go */
    game_bind(HOS_BIND_KEY, HOS_KEY_WALK, 0, VK_XBUTTON1);
    release(), held['W'] = held[VK_XBUTTON1] = 1, poll();
    CHECK(st[1] == 32767);
    mouse_captured = 1, poll();
    CHECK(st[1] == 32767);   /* (held as the capture began) */
    held[VK_XBUTTON1] = 0, poll(), held[VK_XBUTTON1] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    mouse_captured = 0;
}
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    ini_dir = argv[2];
    const char *mode = argv[1];
    if (!strcmp(mode, "defaults")) {
        defaults();
    } else {
        return 2;
    }
    if (!fails) printf("PASS %s\n", mode);
    return fails != 0;
}
int hos_popout_focused(void) { return 0; }   /* (host/display.c, posix/display_sdl.c: none) */
int hos_headset_live(void) { return 0; }   /* (host/headset_pad.c: no headset) */
