/* After the Insert menu each pad input waits until let go, on its own (host/nn_hid.c pads_for_game): one held
   down (a worn trigger, something on a second pad) used to hold every button and stick of every pad from the game. */
#include <stdint.h>
#include <string.h>
#include "c_check.h"
#include "cut/input_api_sw_bind.inc"
#include "cut/input_api_pad.inc"
;
#include "cut/input_api_keys.inc"
;
#include "cut/pads_touchpad.inc"
#include "cut/pads_sprint_enum.inc"
;
typedef long LONG;
typedef uint16_t WORD;
typedef uint32_t DWORD;
typedef void *HMODULE;
#define WINAPI
#define ERROR_SUCCESS 0
#define XUSER_MAX_COUNT 4
enum { XINPUT_GAMEPAD_DPAD_UP = 1, XINPUT_GAMEPAD_DPAD_DOWN = 2, XINPUT_GAMEPAD_DPAD_LEFT = 4, XINPUT_GAMEPAD_DPAD_RIGHT = 8,
       XINPUT_GAMEPAD_START = 16, XINPUT_GAMEPAD_BACK = 32, XINPUT_GAMEPAD_LEFT_THUMB = 64, XINPUT_GAMEPAD_RIGHT_THUMB = 128,
       XINPUT_GAMEPAD_LEFT_SHOULDER = 256, XINPUT_GAMEPAD_RIGHT_SHOULDER = 512, XINPUT_GAMEPAD_A = 4096,
       XINPUT_GAMEPAD_B = 8192, XINPUT_GAMEPAD_X = 16384, XINPUT_GAMEPAD_Y = 32768 };
typedef struct { WORD wButtons; uint8_t bLeftTrigger, bRightTrigger; int16_t sThumbLX, sThumbLY, sThumbRX, sThumbRY; } XINPUT_GAMEPAD;
typedef struct { DWORD dwPacketNumber; XINPUT_GAMEPAD Gamepad; } XINPUT_STATE;
typedef DWORD(WINAPI *XInputGetStateFn)(DWORD, XINPUT_STATE *);
static XInputGetStateFn xinput_get;   /* (no XInput: SDL has the pads) */
#define LOAD_LIBRARY_SEARCH_SYSTEM32 0x800
static HMODULE LoadLibraryA(const char *name) { (void)name; return NULL; }
static HMODULE LoadLibraryExA(const char *name, void *file, unsigned flags) { (void)name, (void)file, (void)flags; return NULL; }
static void *GetProcAddress(HMODULE m, const char *name) { (void)m, (void)name; return NULL; }
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG o = *p; *p = v; return o; }
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static void AcquireSRWLockShared(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockShared(SRWLOCK *p) { (void)p; }
static void AcquireSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockExclusive(SRWLOCK *p) { (void)p; }
typedef void *HANDLE;
typedef DWORD(WINAPI *LPTHREAD_START_ROUTINE)(void *);
static HANDLE CreateThread(void *a, size_t s, LPTHREAD_START_ROUTINE fn, void *arg, DWORD f, DWORD *id) {
    (void)a, (void)s, (void)fn, (void)arg, (void)f, (void)id;
    return NULL;
}
static int CloseHandle(HANDLE h) { (void)h; return 1; }
static void Sleep(DWORD ms) { (void)ms; }
void hos_host_thread_register_self(const char *name) { (void)name; }
static void hos_log(const char *format, ...) { (void)format; }
static int64_t now_ns = 1000000000LL;
static int64_t hos_now_ns(void) { return now_ns; }
static int menu_open;
#include "host_settings.h"
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "input_held") ? menu_open
         : !strcmp(field, "stick_dead_zone_percent") ? 20
         : !strcmp(field, "invert_camera_x") || !strcmp(field, "invert_camera_y") ? 0
         : otherwise;
}
static uint64_t pads_down;   /* (by position, 1 << HOS_PAD_*: every pad merged) */
static int32_t pads_stick[4];
static int pads_r2, pads_touch;   /* (the SDL poll's R2 pull and touchpad press, given with its buttons) */
int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck, int *r2_pull, int *touch_presses) {
    (void)deck;
    *buttons |= pads_down;
    memcpy(stick, pads_stick, sizeof pads_stick);
    if (r2_pull) *r2_pull = pads_r2;
    if (touch_presses) *touch_presses = pads_touch;
    return 2;
}
static void player_used(void) {}
static void binds_load(void) {}
static void binds_fresh(void) {}
static int pad_bind[HOS_KEY_N][2] = {[HOS_KEY_TOGGLE_HUD] = {-1, -1}};
static int sampled_pad(int i, int k) { return pad_bind[i][k]; }
static LONG hud_bind_generation;
static uint64_t oc_consumed_pads;
static uint64_t act_step(int keys, uint64_t raw) { (void)keys, (void)raw; return 0; }   /* (the In play controls: host/tests/input/in_play.c) */
static volatile LONG pad_count_now;
static int sprint_now;
static int sprint_read(void) { return sprint_now; }
static int32_t pad_aim[2];   /* (Invert aiming's record of the right stick, #1084: host/tests/input/aim_invert) */
static void pads_stick_in(int32_t stick[4], const int32_t ps[4]);
static const signed char pad_default[HOS_SW_N] = {1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12};
static volatile LONG pad_left_raw[2];
#include "host/stick_filter.h"
#include "cut/pads_after_menu.inc"
typedef int64_t LONG64;   /* (the chords' word: read_input's pad block sets it, its value read by input_background) */
static void InterlockedExchange64(volatile LONG64 *p, LONG64 v) { *p = v; }
#include "cut/input_pad_player.inc"
static void ff_pad_poll(uint64_t raw) { (void)raw; }   /* (nn_hid.c's Fast-forward toggle: a poll's trigger presses; its latch is host/tests/input/fast_forward_toggle.c's) */
#include "cut/pads_menu_block.inc"
static void game_pads(uint64_t *buttons, int32_t stick[4]) {
    int32_t ps[4] = {0};
    pads_for_game(buttons, stick, ps, NULL);
}
static uint64_t game(int32_t stick[4]) {   /* one read of the game's */
    now_ns += 16000000;   /* (past pads_read's 2 ms cache) */
    uint64_t buttons = 0;
    memset(stick, 0, 4 * sizeof *stick);
    sprint_now = 0;
    game_pads(&buttons, stick);
    return buttons;
}
#define PAD(p) (1ULL << HOS_PAD_##p)
#define SW(b) (1ULL << HOS_SW_##b)

int main(void) {
    for (int i = 0; i < HOS_SW_N; i++) pad_bind[i][0] = pad_default[i], pad_bind[i][1] = -1;
    int32_t s[4];
    CHECK(game(s) == 0);
    pads_down = PAD(SOUTH); CHECK(game(s) == SW(B));   /* (by position: the bottom face button is the Switch's B) */
    pads_down = 0; CHECK(game(s) == 0);
    /* Sprint (L3, moved from LS by the automatic layout) held through closing the menu waits, even while moving */
    pad_bind[HOS_SW_LS][0] = -1;
    pad_bind[HOS_KEY_SPRINT][0] = HOS_PAD_LSTICK, pad_bind[HOS_KEY_SPRINT][1] = -1;
    menu_open = 1; pads_down = PAD(LSTICK); pads_stick[0] = 30000; CHECK(game(s) == 0);
    menu_open = 0; CHECK(game(s) == 0 && sprint_now == 0 && s[0] == 30000);
    CHECK(game(s) == 0 && sprint_now == 0);
    pads_down = 0; CHECK(game(s) == 0 && sprint_now == 0);
    pads_down = PAD(LSTICK); CHECK(game(s) == 0 && sprint_now == (SPRINT_PAD | SPRINT_L3));   /* (#2038) */
    pads_down = 0; pads_stick[0] = 0; CHECK(game(s) == 0);
    /* a trigger down through the menu, closed with East (A) */
    menu_open = 1;
    pads_down = PAD(LTRIGGER); CHECK(game(s) == 0);
    pads_stick[0] = 30000; pads_down |= PAD(EAST); CHECK(game(s) == 0 && s[0] == 0);
    menu_open = 0;
    CHECK(game(s) == 0 && s[0] == 30000);   /* the press and the trigger wait, the sticks count at once */
    pads_down = PAD(LTRIGGER); pads_stick[0] = 0; CHECK(game(s) == 0);
    pads_down |= PAD(SOUTH); CHECK(game(s) == SW(B));
    pads_down = PAD(LTRIGGER) | PAD(EAST); CHECK(game(s) == SW(A));
    pads_down = 0; CHECK(game(s) == 0);
    pads_down = PAD(LTRIGGER); CHECK(game(s) == SW(ZL));
    pads_down = 0; CHECK(game(s) == 0);
    /* closed by a press no read saw while open: it waits too */
    menu_open = 1; CHECK(game(s) == 0);
    menu_open = 0; pads_down = PAD(EAST); CHECK(game(s) == 0);
    CHECK(game(s) == 0);
    pads_down = 0; CHECK(game(s) == 0);
    pads_down = PAD(EAST); CHECK(game(s) == SW(A));
    pads_down = 0; CHECK(game(s) == 0);
    /* something on a second pad: its button waits, the first pad's count */
    menu_open = 1; pads_down = PAD(NORTH); CHECK(game(s) == 0);
    menu_open = 0; CHECK(game(s) == 0);
    pads_down |= PAD(WEST) | PAD(DOWN); CHECK(game(s) == (SW(Y) | SW(DOWN)));
    pads_down = 0; CHECK(game(s) == 0);
    /* (review F15) R2's pull is the reading's, as its buttons and the pads open are: taken with them, and kept with them
       while pads_read's 2 ms cache gives them again, never read afresh beside them */
    pads_r2 = 700, pads_down = PAD(RTRIGGER);
    CHECK(game(s) == SW(ZR) && pads_r2_seen == 700 && pads_open_seen == 2);
    pads_r2 = 0, pads_down = 0;   /* (the poll moves on within the cache: the reading stays as one) */
    {
        uint64_t buttons = 0;
        memset(s, 0, sizeof s);
        game_pads(&buttons, s);
        CHECK(buttons == SW(ZR) && pads_r2_seen == 700);
    }
    CHECK(game(s) == 0 && pads_r2_seen == 0);   /* (past the cache: the new reading's, all of it) */
    /* (and the touchpad's Map and Pause press: the reading's, kept with its buttons through the cache too) */
    pads_touch = 2, pads_down = PAD(WEST);
    CHECK(game(s) == SW(Y) && pads_touch_seen == 2);
    pads_touch = 0, pads_down = 0;
    {
        uint64_t buttons = 0;
        memset(s, 0, sizeof s);
        game_pads(&buttons, s);
        CHECK(buttons == SW(Y) && pads_touch_seen == 2);
    }
    CHECK(game(s) == 0 && pads_touch_seen == 0);
    return LS_DONE();
}
int hos_headset_pads(uint64_t *raw, int32_t stick[4]) { (void)raw; (void)stick; return 0; }   /* (host/headset_pad.c: no headset) */
