/* Invert aiming X and Y (host/nn_hid.c aim_invert, #1084): while ZR holds a bow or an aiming tool, each row gives the right
   stick's axis (Same as camera keeps Invert camera's flip, Off and On as they say); ZR as the Toggle column keeps it; only the
   pads' axes, never a scripted tilt or the left stick. pads_read, read_input's pad block and hold_toggle_apply as they are. */
#include "gpu/vk/compat/longshot_env.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cut/input_api_sw_bind.inc"
#include "cut/input_api_pad.inc"
;
#include "cut/input_api_keys.inc"
;
#include "cut/aim_touchpad.inc"
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)
#include "model_xinput.h"
static XInputGetStateFn xinput_get;   /* (no XInput: SDL has the pads) */
static HMODULE LoadLibraryA(const char *name) { (void)name; return NULL; }
static HMODULE LoadLibraryExA(const char *name, void *file, unsigned flags) { (void)name; (void)file; (void)flags; return NULL; }
static void *GetProcAddress(HMODULE m, const char *name) { (void)m; (void)name; return NULL; }
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG o = *p; *p = v; return o; }
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static void AcquireSRWLockShared(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockShared(SRWLOCK *p) { (void)p; }
static void AcquireSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockExclusive(SRWLOCK *p) { (void)p; }
static HANDLE CreateThread(void *a, size_t s, LPTHREAD_START_ROUTINE fn, void *arg, DWORD f, DWORD *id) { (void)a; (void)s; (void)fn; (void)arg; (void)f; (void)id; return NULL; }
static void Sleep(DWORD ms) { (void)ms; }
static int64_t now_ns = 1000000000LL;
static int64_t hos_now_ns(void) { return now_ns; }
static int menu_open;
static int cam_x, cam_y, aim_x, aim_y;   /* (Invert camera: 0/1; Invert aiming: 0 Same as camera, 1 Off, 2 On) */
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "input_held") ? menu_open
         : !strcmp(field, "stick_dead_zone_percent") ? 20
         : !strcmp(field, "invert_camera_x") ? cam_x : !strcmp(field, "invert_camera_y") ? cam_y
         : !strcmp(field, "invert_aim_x") ? aim_x : !strcmp(field, "invert_aim_y") ? aim_y
         : otherwise;
}
static uint64_t pads_down;      /* (by position, 1 << HOS_PAD_*: every pad SDL has, merged as pad_sdl.c merges them) */
static int32_t pads_stick[4];
int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses) {
    if (r2_pull) *r2_pull = 0;
    if (touch_presses) *touch_presses = 0; (void)deck_builtin_input; *buttons |= pads_down; memcpy(stick, pads_stick, sizeof pads_stick); return 2; }
static void player_used(void) {}
static void binds_load(void) {}
static void binds_fresh(void) {}
static int pad_bind[HOS_KEY_N][2] = {[HOS_KEY_TOGGLE_HUD] = {-1, -1}};
static int sampled_pad(int i, int k) { return pad_bind[i][k]; }
static LONG hud_bind_generation;
static uint64_t oc_consumed_pads;
static uint64_t act_step(int keys, uint64_t raw) { (void)keys, (void)raw; return 0; }   /* (the In play controls: host/tests/input/in_play.c) */
static volatile LONG pad_count_now;
static int sprint_now;   /* (Sprint's gamepad input, read with the pads) */
static int sprint_read(void) { return sprint_now; }
#define RENHDRUM_ITEM_NONE 0
#define RENHDRUM_ITEM_BOW 1
#define RENHDRUM_ITEM_AIM_TOOL 2
#define RENHDRUM_ITEM_HEAVY 4
enum { B_ZR = 9 };   /* (nn_hid.c's B_ZR, the game's ZR) */
#include "host/hold_toggle.h"
static HoldToggle toggles;   /* (the Toggle column: what it keeps held) */
static uint64_t toggle_on;
static int32_t scripted[4];   /* (a scripted or control-bridge tilt, in the stick before the pads) */
static int32_t later[4];      /* (the mouse's and camera keys' tilt, after the pads: stick_max) */
static int zr_item = RENHDRUM_ITEM_NONE, link_in_play = 1;
int game_trigger_state(int *item, int *ammo, int *hits) {
    if (item) *item = zr_item;
    if (ammo) *ammo = -1;
    if (hits) *hits = 0;
    return link_in_play;
}
#include "game/settings_abi.h"
#define HOS_SETTING(field, otherwise) ((void)sizeof(((const LsSettings *)0)->field), setting_value(#field, (otherwise)))
#undef HOS_SETTING_START
#define HOS_SETTING_START(field, otherwise) ((void)sizeof(((const LsSettings *)0)->field), (otherwise))
int hos_input_held(void) { return setting_value("input_held", 0); }
const LsSettings *game_settings(void) { return 0; }
uint32_t hos_hold_toggles(const LsSettings *s) { (void)s; return (uint32_t)setting_value("hold_toggles", 0); }
static const signed char pad_default[HOS_SW_N] = {1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12};
#include "host/stick_filter.h"
#include "cut/aim_hid.inc"
static volatile LONG pad_left_raw[2];
#include "cut/aim_hid_range.inc"
static int32_t pad_aim[2];
#include "cut/aim_hid_pads.inc"
typedef int64_t LONG64;   /* (the chords' word: read_input's pad block sets it, its value read by input_background) */
static void InterlockedExchange64(volatile LONG64 *p, LONG64 v) { *p = v; }
#include "cut/input_pad_player.inc"
static void ff_pad_poll(uint64_t raw) { (void)raw; }   /* (nn_hid.c's Fast-forward toggle: a poll's trigger presses; its latch is host/tests/input/fast_forward_toggle.c's) */
#include "cut/aim_pad_block.inc"
static void game_pads(uint64_t *buttons, int32_t stick[4]) {
    int32_t ps[4] = {0};
    pads_for_game(buttons, stick, ps, NULL);
}
static uint64_t game(int32_t stick[4]) {
    now_ns += 16000000;   /* (past pads_read's 2 ms cache) */
    uint64_t buttons = 0;
    memcpy(stick, scripted, 4 * sizeof *stick);
    sprint_now = 0;
    pad_aim[0] = pad_aim[1] = 0;   /* (read_input's start) */
    game_pads(&buttons, stick);
    stick_max(stick, later);
    buttons = hold_toggle_apply(&toggles, buttons, toggle_on, 0);   /* (npad_states: the toggles, then Invert aiming) */
    aim_invert(buttons, stick);
    return buttons;
}
#define PAD(p) (1ULL << HOS_PAD_##p)

/* The right stick as the pad threads give it (Invert camera already applied there), and what the game gets. */
static void right(int32_t x, int32_t y, int32_t want_x, int32_t want_y, int line) {
    int32_t s[4];
    pads_stick[2] = x, pads_stick[3] = y;
    game(s);
    if (s[2] != want_x || s[3] != want_y) {
        fprintf(stderr, "FAIL:%d right stick %d,%d (camera %d,%d, aiming %d,%d, ZR item %d, ZR %s): got %d,%d, want %d,%d\n",
                line, x, y, cam_x, cam_y, aim_x, aim_y, zr_item, (pads_down & PAD(RTRIGGER)) ? "held" : "up", s[2], s[3],
                want_x, want_y);
        exit(1);
    }
}
#define RIGHT(x, y, wx, wy) right(x, y, wx, wy, __LINE__)

int main(void) {
    for (int i = 0; i < HOS_SW_N; i++) pad_bind[i][0] = pad_default[i], pad_bind[i][1] = -1;
    enum { SAME = 0, OFF = 1, ON = 2 };

    /* Not aiming: the stick as Invert camera made it, whatever Invert aiming says */
    aim_x = ON, aim_y = ON;
    zr_item = RENHDRUM_ITEM_BOW;
    pads_down = 0;
    RIGHT(1000, 2000, 1000, 2000);                     /* ZR up */
    pads_down = PAD(RTRIGGER);
    zr_item = RENHDRUM_ITEM_HEAVY; RIGHT(1000, 2000, 1000, 2000);   /* ZR held, the hammer: no aim */
    zr_item = RENHDRUM_ITEM_NONE; RIGHT(1000, 2000, 1000, 2000);
    zr_item = RENHDRUM_ITEM_BOW; link_in_play = 0; RIGHT(1000, 2000, 1000, 2000);   /* a load, the pause menu */
    link_in_play = 1;

    /* Aiming the slingshot or bow, then the hookshot or longshot, ZR held */
    for (int tool = 0; tool < 2; tool++) {
        zr_item = tool ? RENHDRUM_ITEM_AIM_TOOL : RENHDRUM_ITEM_BOW;
        /* Same as camera: as the pad threads gave it (their Invert camera flip kept) */
        aim_x = SAME, aim_y = SAME;
        cam_x = 0, cam_y = 0; RIGHT(1000, 2000, 1000, 2000);
        cam_x = 1, cam_y = 1; RIGHT(-1000, -2000, -1000, -2000);
        /* On: inverted while aiming; the camera not inverted, so flipped here */
        aim_x = SAME, aim_y = ON;
        cam_x = 0, cam_y = 0; RIGHT(1000, 2000, 1000, -2000);
        cam_x = 0, cam_y = 1; RIGHT(1000, -2000, 1000, -2000);   /* (already inverted by the camera's) */
        /* Off: not inverted while aiming, though the camera is: its flip undone */
        aim_x = OFF, aim_y = OFF;
        cam_x = 1, cam_y = 1; RIGHT(-1000, -2000, 1000, 2000);
        cam_x = 0, cam_y = 0; RIGHT(1000, 2000, 1000, 2000);
        aim_x = ON, aim_y = OFF;
        cam_x = 0, cam_y = 1; RIGHT(1000, -2000, -1000, 2000);
    }
    /* ZR on the Controls page's Toggle: a press keeps it to the next press, which ends the aim though it stays held */
    zr_item = RENHDRUM_ITEM_BOW;
    aim_x = SAME, aim_y = ON; cam_x = 0, cam_y = 0;
    toggle_on = 1ULL << B_ZR;
    pads_down = 0;
    RIGHT(1000, 2000, 1000, 2000);    /* (not kept: no aim) */
    pads_down = PAD(RTRIGGER);
    RIGHT(1000, 2000, 1000, -2000);   /* pressed: kept, aiming */
    pads_down = 0;
    RIGHT(1000, 2000, 1000, -2000);   /* let go: still kept */
    pads_down = PAD(RTRIGGER);
    RIGHT(1000, 2000, 1000, 2000);    /* pressed again and held: the game lets go of ZR, the aim ends */
    RIGHT(1000, 2000, 1000, 2000);    /* (for the whole press) */
    pads_down = 0;
    RIGHT(1000, 2000, 1000, 2000);
    pads_down = PAD(RTRIGGER);
    RIGHT(1000, 2000, 1000, -2000);   /* kept again, while still held */
    RIGHT(1000, 2000, 1000, -2000);
    toggle_on = 0;
    pads_down = 0;
    RIGHT(1000, 2000, 1000, 2000);    /* (the Toggle off: nothing kept) */
    pads_down = PAD(RTRIGGER);

    /* A scripted or control-bridge tilt is never turned: only the axes the pads give the game */
    aim_x = ON, aim_y = ON; cam_x = 0, cam_y = 0;
    scripted[2] = 5000, scripted[3] = 6000;
    RIGHT(0, 0, 5000, 6000);           /* (the pads give none) */
    RIGHT(1000, 2000, 5000, 6000);     /* (the script's goes past theirs) */
    RIGHT(7000, 2000, -7000, 6000);    /* (theirs past the script's on X only) */
    scripted[2] = scripted[3] = 0;
    later[2] = 32767;                  /* (a camera key held: its tilt goes past the pads' on X) */
    RIGHT(1000, 2000, 32767, -2000);
    later[2] = 0;

    /* The left stick never: Link still walks as the player pushes */
    aim_x = ON, aim_y = ON; cam_x = 0, cam_y = 0;
    pads_stick[0] = 3000, pads_stick[1] = 4000;
    RIGHT(1000, 2000, -1000, -2000);
    {
        int32_t s[4];
        game(s);
        CHECK(s[0] == 3000 && s[1] == 4000);
    }
    return 0;
}
int hos_headset_pads(uint64_t *raw, int32_t stick[4]) { (void)raw; (void)stick; return 0; }   /* (host/headset_pad.c: no headset) */
