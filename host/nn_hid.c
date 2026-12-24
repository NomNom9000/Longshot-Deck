/* nn::hid: one Pro Controller (FullKey style) on Npad No.1, from every XInput gamepad and the keyboard and mouse at
   once. Buttons map by position (the Xbox bottom face button is the Switch's bottom one, B).

   (longshot) What presses each button, on a gamepad and on the keyboard, is the player's: the Insert menu's Controls
   page (the controls area mod, game/mods/controls) changes it, kept in the settings file, settings.toml, read
   (game/crates/binds). The defaults:
   Keyboard (totk-pc-recomp's layout): WASD left stick, arrows or IJKL right stick (camera), Space X (jump), E A
   (action), Shift B (run/cancel), Q L (abilities), R R, Z ZL, X or F ZR (bow), Ctrl left-stick click (crouch), C
   right-stick click (first person), Tab Plus (not Enter: controller software sends Enter for a pad's A, #1992), M Minus
   (map), 1 2 3 4 d-pad left, up, right, down, Caps Lock
   walk (game_walk_read: the movement keys tilt the stick less). Only while the game's window is in front (the key state is
   global).
   Mouse (after a click in the window, display.c; Esc releases): its motion is the right stick (mouse panning,
   mouse_stick), or with the Insert menu's "Mouse camera" set to Native turns
   the camera itself (mouse_native.c); left button Y (attack), right button ZL (shield, lock on). - and = change its sensitivity (x0.8 /
   x1.25, shown in the title bar, kept by the Insert menu's Mouse sensitivity row); HOS_MOUSE_SENS=<x> sets it,
   the menu's Invert mouse vertical flips up/down, its Invert mouse horizontal left/right.

   Controllers count only while the game's window is in front, like the keyboard, unless the Insert menu's "Controller in
   background" is on (or HOS_INPUT_BACKGROUND=1; =0 keeps them to the window in front whatever the menu says): then a
   game streamed from a screen of its own, or left running behind another window, still follows the pad. The keyboard
   and mouse stay with the window in front either way.

   HOS_INPUT_SCRIPT (test runs): timed presses added to the input, "<seconds>:<button>[+<button>...][/<ms held>],..."
   with buttons A B X Y L R ZL ZR PLUS MINUS LS RS LEFT UP RIGHT DOWN and the stick directions LUP LDOWN LLEFT
   LRIGHT RUP RDOWN RLEFT RRIGHT; held 200 ms unless given. Example: "50:A,52:A,80:LUP/4000".

   Npad states share one layout (NpadCommonState): { s64 sampling; u64 buttons; s32 lx, ly; s32 rx, ry; u32 attributes;
   pad } = 0x28 bytes. */
#include "hos.h"
#include "gyro_aim.h"
#include "game_host.h"
#include "hos_paths.h"
#include "options_path.h"
#include "control.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <xinput.h>
#include "../gpu/vk/vk_api.h"   /* (the controls' names: HOS_SW_*, HOS_PAD_*) */
#include "headset_pad.h"   /* (HS_SOURCE_*: read_input's record of where the input came from) */
#include "hos_motion.h"
#include "hold_toggle.h"
#include "stick_filter.h"   /* (stick_max, hos_filter_stick) */
#include "kmap_down.h"
#include "input_movie.h"   /* (MoviePad, MovieMotion: input recordings) */
_Static_assert(sizeof(HosMotionState) == sizeof(((MovieMotion *)0)->v), "a motion reading is 18 floats in a recording");
#include "hos_atomic_file.h"   /* (the sensitivity is written whole or not at all) */
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include "../game/game.h"   /* (the game's hooks this file calls) */
#include "../third_party/renhdrum/include/renhdrum.h"   /* (RENHDRUM_ITEM_*: game_trigger_state's item on ZR) */
#include "pad_mods.h"   /* (the mods' controller: hos_pad_hook, hos_pointer_held) */
#include "game_settings.h"   /* the game's settings snapshot */
/* Controller in background (system/controls), off while Pause in background (system/gameplay) is on: a held game is not
   played from behind (host/background_pause.c) */
#define PADS_IN_BACKGROUND_SETTING \
    (HOS_SETTING(controller_in_background, 0) && !HOS_SETTING(pause_in_background, 0))

enum { B_A = 0, B_B, B_X, B_Y, B_LS, B_RS, B_L, B_R, B_ZL, B_ZR, B_PLUS, B_MINUS, B_LEFT, B_UP, B_RIGHT, B_DOWN };
/* (a script's or the control bridge's SPRINT, host/control.c: Sprint's key held, for test runs; npad_states takes it out
   before the game sees the buttons, past any HidNpadButton bit) */
enum { B_SPRINT = 48 };
#define STATE_SIZE 0x28
#define NPAD_NO1 0
#define STYLE_FULLKEY 1u
#define ATTR_CONNECTED 1u

typedef DWORD(WINAPI *XInputGetStateFn)(DWORD, XINPUT_STATE *);
static XInputGetStateFn xinput_get;
static int64_t sampling;

static volatile LONG pad_count_now;   /* (the controllers connected at the last read: pads_read) */
/* (hookshot) Whether the keyboard's bindings count: the Controls' Keyboard setting (keyboard), 1 On (the
   default), 0 Auto (they count only while no controller is connected), 2 Off. Steam Input's Desktop layout sends a pad's
   stick and buttons to the window in front as key presses (the left stick the arrow keys, A Enter, View Tab, Menu Esc),
   and those reached the game's camera and Plus when they were read as the keyboard's: walking moved the camera, and View
   and Menu both opened the pause menu, on a Steam Deck in Desktop Mode with the game started outside Steam. A mouse
   button is the mouse's, not the keyboard's: only the keyboard's keys go through the row. The menu shares this policy,
   except its explicit shortcuts. */
static volatile LONG keyboard_dropped_noted;   /* (Auto's note said once a run) */

static int keyboard_counts(int vk) {
    int hos_popout_focused(void);   /* (display.c, posix/display_sdl.c) */
    if (vk >= 0x01 && vk <= 0x06 && vk != 0x03) return 1;   /* (VK_LBUTTON to VK_XBUTTON2 but VK_CANCEL: the mouse's buttons) */
    const int mode = HOS_SETTING(keyboard, 1);   /* (On before the game's snapshot: the row's default) */
    const int no_pad = __atomic_load_n(&pad_count_now, __ATOMIC_ACQUIRE) == 0;   /* (pads_read stores it atomically) */
    /* (no controller and the menu open: the keyboard drives the menu whatever the row says, or Off would leave a player
       without a mouse unable to set it back to On. Gameplay's key() refuses the keyboard while the menu is open, so this
       is the menu's input alone.) */
    if (no_pad && (hos_input_held() || hos_popout_focused())) return 1;   /* (a pop-out window's keys too) */
    return mode == 1 ? 1 : mode == 2 ? 0 : no_pad;
}
/* (the row is dropping the keyboard's keys: say so once a run, where a press arrives, so a bug report shows why the
   keyboard stopped working. Off is the player's own choice and says nothing) */
void hos_keyboard_note_dropped(void) {
    if (HOS_SETTING(keyboard, 1) != 0) return;
    if (InterlockedExchange(&keyboard_dropped_noted, 1) != 0) return;
    hos_log("hid: Controls > Keyboard is Auto and a controller is connected: the keyboard's keys are ignored, Steam's "
            "Desktop layout's too. Set Controls > Keyboard to On to use a keyboard beside a controller");
}
/* The menu shares gameplay's keyboard policy, even while the connected controller is idle. */
int hos_keyboard_counts(int vk) { return keyboard_counts(vk); }
/* (longshot) The system keyboard's layout (game/crates/binds' KEYBOARDS), the Keyboard layout setting's Auto, from
   the keys Windows gives the US Q, W, E, R and Y places (scan codes 0x10 to 0x15): AZERTY's A and Z, QWERTZ's Z,
   Dvorak's comma, Colemak's F and P. Elsewhere 0: the keys are read by their place (host/posix/display_sdl.c).
   The layout is that of the thread owning the game's window, once that window is in front: the layout that names the
   keys GetAsyncKeyState reads while the game has them. Windows may keep a layout per app, so neither the caller (the
   settings' thread at the start, no window of its own, the default input language) nor the app the game was started
   from says it. -1 until a window of the game's is in front: the settings lay Auto out then (game/crates/longshot-game
   settings_now.rs keyboard_layout). host/tests/input/keyboard_layout_detect.c */
int hos_keyboard_layout(void) {
#ifdef _WIN32
    const HWND front = GetForegroundWindow();
    DWORD pid = 0;
    const DWORD thread = front ? GetWindowThreadProcessId(front, &pid) : 0;
    if (!front || pid != GetCurrentProcessId()) return -1;
    const HKL hkl = GetKeyboardLayout(thread);
    const UINT q = MapVirtualKeyExW(0x10, MAPVK_VSC_TO_VK, hkl), w = MapVirtualKeyExW(0x11, MAPVK_VSC_TO_VK, hkl),
               e = MapVirtualKeyExW(0x12, MAPVK_VSC_TO_VK, hkl), r = MapVirtualKeyExW(0x13, MAPVK_VSC_TO_VK, hkl),
               y = MapVirtualKeyExW(0x15, MAPVK_VSC_TO_VK, hkl);
    if (q == 'A' && w == 'Z') return 1;
    if (y == 'Z') return 2;
    if (w == VK_OEM_COMMA) return 3;
    if (e == 'F' && r == 'P') return 4;
#endif
    return 0;
}
/* (the Insert menu takes the keyboard while it is open) */
static int key(int vk) {
    int hos_popout_focused(void);   /* (a pop-out window's keys are its own) */
    return !hos_input_held() && !hos_popout_focused() && keyboard_counts(vk) && (GetAsyncKeyState(vk) & 0x8000) != 0;
}

int hos_mouse_take(int32_t *dx, int32_t *dy);   /* display.c */

/* The captured mouse's sensitivity (mouse_stick below): - and = change it, kept in <user>/mouse_sens.txt */
double hos_mouse_sens = 0;   /* (display.c shows it in the title) */
extern const char *hos_user_dir;

static void mouse_sens_save(void) {
    char path[512];
    snprintf(path, sizeof path, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
    char text[32];
    const int n = snprintf(text, sizeof text, "%.3f\n", hos_mouse_sens);
    if (n > 0) hos_atomic_write(path, text, (size_t)n);
}

/* The game keeps the sensitivity (system/controls' mouse_sensitivity, in percent), read with each read; - and = set it
   there, as the menu's row does (game_setting_set, made at the game's next frame). HOS_MOUSE_SENS still wins, and then
   - and = keep it in <user>/mouse_sens.txt as before. A value in mouse_sens.txt from before is moved into the game's
   setting once, while it is still its default; the file is renamed mouse_sens.txt.moved then, so the setting is not
   replaced by it again at a later start */
static void mouse_sens_set(double sens) {
    /* (on the setting's steps, 10 to 500 in tens: game/mods/controls/mod.toml; the game refuses a value off them) */
    const long percent = lround(sens * 10) * 10;
    game_setting_set("mouse_sensitivity", percent < 10 ? 10 : percent > 500 ? 500 : (int)percent);
}
static int sens_from_file;   /* (mouse_setup: <user>/mouse_sens.txt was there) */
static void mouse_sens_keys(void) {
    static int prev_minus, prev_plus, from_env = -1;
    if (from_env < 0) {
        from_env = getenv("HOS_MOUSE_SENS") && atof(getenv("HOS_MOUSE_SENS")) > 0 && isfinite(atof(getenv("HOS_MOUSE_SENS")));
        if (!from_env && sens_from_file && HOS_SETTING(mouse_sensitivity, -1) >= 0) {   /* (the game is there to take it) */
            if (hos_mouse_sens > 0 && fabs(hos_mouse_sens - 1.0) > 0.01 && HOS_SETTING(mouse_sensitivity, 100) == 100)
                mouse_sens_set(hos_mouse_sens);
            char from[512], to[520];
            snprintf(from, sizeof from, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
            snprintf(to, sizeof to, "%s.moved", from);
            remove(to);
            if (rename(from, to)) hos_log("hid: %s could not be renamed after its move into the settings", from);
        }
    }
    if (!from_env) hos_mouse_sens = HOS_SETTING(mouse_sensitivity, 100) / 100.0;
    const int minus = key(VK_OEM_MINUS) || key(VK_SUBTRACT), plus = key(VK_OEM_PLUS) || key(VK_ADD);
    if ((minus && !prev_minus) || (plus && !prev_plus)) {
        const int down = minus && !prev_minus;
        hos_mouse_sens *= down ? 0.8 : 1.25;
        if (hos_mouse_sens < 0.1) hos_mouse_sens = 0.1;
        if (hos_mouse_sens > 5) hos_mouse_sens = 5;
        if (from_env) mouse_sens_save();
        else {
            /* (on the setting's steps a press moves at least one, unless at its end: 125% of 10 rounds back to 10) */
            const int was = HOS_SETTING(mouse_sensitivity, 100);
            long percent = lround(hos_mouse_sens * 10) * 10;
            if (down ? percent >= was : percent <= was) percent = was + (down ? -10 : 10);
            mouse_sens_set(percent / 100.0);
        }
    }
    prev_minus = minus;
    prev_plus = plus;
}

/* The mouse as the right stick, "mouse panning" as MacNativeGames does it (games/totk/runtime/mouse_look.h,
   github.com/ly05010419/MacNativeGames, MIT; the idea is yuzu's): every movement adds to a held deflection, and a
   tick every 10 ms shows it to the game and then lets it decay. The camera keeps turning while the mouse moves and
   settles smoothly when it stops, whatever the mouse's report rate, the game's frame rate or how often it reads the
   pad (the old speed-per-8-ms stick jumped between reads). The decay grows with the deflection (1 - length^2 *
   decay), at least min_decay a tick; the held length is cut to 1.5 (past the stick's edge, so a steady turn is easy
   to hold) and shown at most 1. A movement that leaves less than 20% is lifted to 20%, past the game's dead zone.
   MacNativeGames' decay (18%, at least 6%) suits a trackpad: with a mouse the camera drifted on for 0.4 s after it
   stopped. Here 30%, at least 20% (system/host-settings mouse_decay_pct / mouse_min_decay_pct, HOS_MOUSE_DECAY / HOS_MOUSE_MIN_DECAY, percent): it stops within ~0.1 s, and one
   raw count moves the stick by sensitivity * 0.03, so at 1 the deflection follows 100-700 counts/s (0.2 to ~0.9)
   and is full from ~1000. */
enum { MOUSE_TICK_NS = 10000000 };
static double look_x, look_y;   /* (the held deflection, stick units, y up) */

/* A share from a percent setting of system/host-settings as the run started (`set`: 0 Auto, `fallback`; n + 1 n %) */
static double mouse_percent(int set, double fallback) {
    return set >= 1 && set <= 101 ? (set - 1) / 100.0 : fallback;
}

static void mouse_look_move(double dx, double dy) {
    const double k = hos_mouse_sens * 0.03;
    look_x += dx * k;
    look_y += dy * k;
    const double length = sqrt(look_x * look_x + look_y * look_y), least = 0.2;
    if (length > 0 && length < least) look_x *= least / length, look_y *= least / length;
}

static void mouse_look_tick(void) {
    static double decay_rate = -1, min_decay;
    if (decay_rate < 0) {
        decay_rate = mouse_percent(HOS_SETTING_START(mouse_decay_pct, 0), 0.30);
        min_decay = mouse_percent(HOS_SETTING_START(mouse_min_decay_pct, 0), 0.20);
    }
    double length = sqrt(look_x * look_x + look_y * look_y);
    if (length > 1.5) look_x *= 1.5 / length, look_y *= 1.5 / length, length = 1.5;
    const double c = length < 1 ? length : 1, decay = 1 - c * c * decay_rate, most = 1 - min_decay;
    const double keep = decay < most ? (decay > 0 ? decay : 0) : most;
    look_x *= keep;
    look_y *= keep;
    if (fabs(look_x) < 1e-6 && fabs(look_y) < 1e-6) look_x = look_y = 0;
}

/* (game-core's menus.rs) A drag of the free mouse in the game's own menus (the map, the tapestry): panned as
   the camera's mouse is (mouse_look_move, mouse_look_tick: the same sensitivity, least deflection and decay), on the
   left stick (right = 0: the map's and the tapestry's pan) or the right (1: Key Items' stones turned). The pixels it
   moved (y up) come from the game's thread; the read takes them. The camera's 0.03 a count is for raw counts, several
   to a screen pixel at a mouse's usual DPI: a pixel here is HOS_MENU_DRAG_GAIN of them (6) */
/* (display.c hides the free mouse in the game's menus while the player uses a pad or the keys) the last
   time the player's pads (a button, a stick past a third) or bound keys were used */
static volatile LONG64 player_input_ns;
int64_t hos_player_input_ns(void) { return InterlockedCompareExchange64(&player_input_ns, 0, 0); }
static void player_used(void) { InterlockedExchange64(&player_input_ns, hos_now_ns()); }
static volatile LONG drag_dx, drag_dy, drag_right;
static double drag_x, drag_y;
void hos_hid_drag(int dx, int dy, int right) {
    if (right != (int)drag_right) InterlockedExchange(&drag_right, right);
    InterlockedExchangeAdd(&drag_dx, dx);
    InterlockedExchangeAdd(&drag_dy, dy);
}
static void host_drag_read(int32_t stick[4]) {
    static int64_t next_tick;
    const int64_t now = hos_now_ns();
    const int dx = (int)InterlockedExchange(&drag_dx, 0), dy = (int)InterlockedExchange(&drag_dy, 0);
    if (dx || dy) {
        static double gain = -1;
        if (gain < 0) {
            const char *e = getenv("HOS_MENU_DRAG_GAIN");
            gain = e && atof(e) > 0 ? atof(e) : 6.0;
        }
        const double k = (hos_mouse_sens > 0 ? hos_mouse_sens : 1.0) * 0.03 * gain;
        drag_x += dx * k;
        drag_y += dy * k;
        const double length = sqrt(drag_x * drag_x + drag_y * drag_y), least = 0.2;
        if (length > 0 && length < least) drag_x *= least / length, drag_y *= least / length;
    }
    if (drag_x == 0 && drag_y == 0) { next_tick = 0; return; }
    double ox = drag_x, oy = drag_y;
    const double shown = sqrt(ox * ox + oy * oy);
    if (shown > 1) ox /= shown, oy /= shown;
    const int32_t v[2] = {(int32_t)(ox * 32767), (int32_t)(oy * 32767)};
    const int at = drag_right ? 2 : 0;
    for (int i = 0; i < 2; i++)
        if ((v[i] < 0 ? -v[i] : v[i]) > (stick[at + i] < 0 ? -stick[at + i] : stick[at + i])) stick[at + i] = v[i];
    /* (the decay, a tick each 10 ms since the last read, as the camera's) */
    int64_t ticks = next_tick ? (now - next_tick) / MOUSE_TICK_NS + 1 : 1;
    if (ticks > 10) ticks = 10;
    next_tick = now + MOUSE_TICK_NS;
    static double decay_rate = -1, min_decay;
    if (decay_rate < 0) decay_rate = mouse_percent(HOS_SETTING_START(mouse_decay_pct, 0), 0.30),
                          min_decay = mouse_percent(HOS_SETTING_START(mouse_min_decay_pct, 0), 0.20);
    for (int64_t t = 0; t < ticks; t++) {
        double length = sqrt(drag_x * drag_x + drag_y * drag_y);
        if (length > 1.5) drag_x *= 1.5 / length, drag_y *= 1.5 / length, length = 1.5;
        const double c = length < 1 ? length : 1, decay = 1 - c * c * decay_rate, most = 1 - min_decay;
        const double keep = decay < most ? (decay > 0 ? decay : 0) : most;
        drag_x *= keep, drag_y *= keep;
    }
    if (fabs(drag_x) < 1e-6 && fabs(drag_y) < 1e-6) drag_x = drag_y = 0;
}

/* While the ability wheel is open (L held, Q on the keyboard), the mouse points instead of panning (MacNativeGames
   2d0f0f0, MIT): the wheel picks the ability the right stick points at, and with panning the stick settled back to
   the centre as soon as the mouse stopped, taking the pick with it. The stick starts at the centre, stays where the
   mouse puts it (cut to length 1) and is centred again when L is let go, so the camera does not turn by itself after
   the wheel closes. */
static int invert = -1;
static void mouse_setup(void) {   /* (once: the sensitivity kept in <user>/mouse_sens.txt, HOS_MOUSE_SENS, the inversion) */
    if (invert < 0) {
        invert = 0;
        hos_mouse_sens = 1.0;
        char path[512];
        snprintf(path, sizeof path, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
        FILE *f = fopen(path, "r");
        if (f) {
            double v;
            if (fscanf(f, "%lf", &v) == 1 && v > 0 && isfinite(v)) hos_mouse_sens = v;
            fclose(f);
            sens_from_file = 1;
        }
        const char *e = getenv("HOS_MOUSE_SENS");
        if (e && atof(e) > 0 && isfinite(atof(e))) hos_mouse_sens = atof(e);
    }
}

/* (mouse_native.c) The sensitivity the native mouse camera turns by: hos_mouse_sens once a read went the mouse's way
   (mouse_setup and mouse_sens_keys set it up there), and before that HOS_MOUSE_SENS or the menu's, 0.1 to 5 as its keys
   keep it: a test script's MX= and MY= under HOS_INPUT_EXCLUSIVE, which returns before the mouse, turned the camera by 0
   degrees. Nothing is set up here: mouse_sens_keys still moves an old mouse_sens.txt into the menu at the first read */
double hos_mouse_sensitivity(void) {
    double s = hos_mouse_sens;
    if (s > 0) return s;
    const char *e = getenv("HOS_MOUSE_SENS");
    s = e && atof(e) > 0 && isfinite(atof(e)) ? atof(e) : HOS_SETTING(mouse_sensitivity, 100) / 100.0;
    return s < 0.1 ? 0.1 : s > 5 ? 5 : s;
}

/* (game-core's menus.rs) The item carousel, shown while L or R is held in play (Q or R on the keyboard), ran a frame: for 100 ms
   on (its frames come each one) the mouse's motion steers nothing (read_input), since a pointing stick held over runs its
   choice to the row's end (Longshot #2672). The motion and the wheel press the row's D-pad Left and Right instead
   (item_choice_buttons) */
static volatile LONG64 item_choice_ns;
void hos_mouse_item_choice_shown(void) { InterlockedExchange64(&item_choice_ns, hos_now_ns()); }
int hos_mouse_item_choice(void) {
    const int64_t at = InterlockedCompareExchange64(&item_choice_ns, 0, 0);
    return at && hos_now_ns() - at < 100000000;
}

/* (the item carousel's steps) One scheduler for the row's presses of D-pad Left and Right, from the mouse's motion across
   (Controls' Mouse turns items) and the wheel's notches: a press ITEM_PRESS_NS long, the next ITEM_STEP_NS after it began
   at the earliest (the row slides meanwhile), all on the host's clock. The controller's reads come from more than one of
   the game's threads, so the state is item_lock's */
enum { ITEM_STEP_COUNTS = 120, ITEM_PRESS_NS = 60000000, ITEM_STEP_NS = 120000000, ITEM_WHEEL_MOST = 6 };
static SRWLOCK item_lock = SRWLOCK_INIT;
static double item_motion;          /* the motion not yet turned, in counts at Mouse sensitivity 1, at most one step */
static int8_t item_wheel[ITEM_WHEEL_MOST];   /* the wheel's notches waiting, oldest first: -1 left, 1 right */
static int item_wheel_n;
static int item_press;              /* the press that began last: -1 left, 1 right, 0 none */
static int item_press_mouse;        /* it is the motion's, not the wheel's */
static int64_t item_press_ns;       /* when it began */

/* (read_input's, for this thread's read: the item carousel's frames run and the player's input is the game's there; the
   captured mouse's motion is the player's there too. npad_states presses the row by them, once the toggles have spoken) */
static __thread int item_row_live, item_mouse_live;

/* mouse_stick, with the row shown: motion across, right positive. While a step is pressed or sliding it is dropped, so a
   flick never leaves a turn to come once the mouse has stopped */
static void item_choice_motion(double counts, int64_t now) {
    if (counts == 0 || !isfinite(counts)) return;
    AcquireSRWLockExclusive(&item_lock);
    if (item_press_ns && now - item_press_ns < ITEM_STEP_NS) item_motion = 0;
    else {
        item_motion += counts;
        if (item_motion > ITEM_STEP_COUNTS) item_motion = ITEM_STEP_COUNTS;
        if (item_motion < -ITEM_STEP_COUNTS) item_motion = -ITEM_STEP_COUNTS;
    }
    ReleaseSRWLockExclusive(&item_lock);
}

/* (game-core's menus.rs, Windows) the wheel's notches over the row, positive away from the player: to the left. Each is
   kept in turn, never netted against one the other way: at the row's end the first moves nothing and the second does */
void hos_mouse_item_wheel(int notches) {
    AcquireSRWLockExclusive(&item_lock);
    const int8_t way = notches > 0 ? -1 : 1;
    for (int64_t left = llabs((long long)notches); left > 0 && item_wheel_n < ITEM_WHEEL_MOST; left--)
        item_wheel[item_wheel_n++] = way;
    ReleaseSRWLockExclusive(&item_lock);
}

/* npad_states, at every read, once the toggles have said what is held: the D-pad bits the row is pressed with now. `row`:
   the carousel is open (L or R in the report) and the player's input is the game's; `mouse`: the captured mouse's motion is
   the player's there too. Without them what waited is dropped, and a press of theirs ends */
static uint64_t item_choice_buttons(int row, int mouse, int64_t now) {
    uint64_t bits = 0;
    AcquireSRWLockExclusive(&item_lock);
    const int motion = row && mouse && HOS_SETTING(mouse_item_choice, 1);
    if (!row) item_wheel_n = 0, item_press = 0;
    if (!motion) {
        item_motion = 0;
        if (item_press_mouse) item_press = 0;
    }
    if (row && (!item_press_ns || now - item_press_ns >= ITEM_STEP_NS)) {
        item_press = item_press_mouse = 0;
        if (item_wheel_n) {   /* (the wheel's notches first, each its own press) */
            item_press = item_wheel[0];
            memmove(item_wheel, item_wheel + 1, --item_wheel_n * sizeof *item_wheel);
        } else if (fabs(item_motion) >= ITEM_STEP_COUNTS) item_press = item_motion > 0 ? 1 : -1, item_press_mouse = 1;
        if (item_press) item_motion = 0, item_press_ns = now;
    }
    if (item_press && now - item_press_ns < ITEM_PRESS_NS) bits = 1ULL << (item_press > 0 ? B_RIGHT : B_LEFT);
    ReleaseSRWLockExclusive(&item_lock);
    return bits;
}
/* (end of the item carousel's steps) */

static int mouse_stick(int32_t *rx, int32_t *ry, int pointing) {
    static int64_t next_tick;
    static int32_t shown[2];
    static int captured, was_pointing;
    mouse_setup();
    mouse_sens_keys();
    invert = HOS_SETTING(invert_mouse_vertical, 0);   /* (Controls' Invert mouse vertical) */
    /* (Controls' Invert mouse horizontal: left and right, as the camera's own angles take it in mouse_native.c) */
    const int invert_x = HOS_SETTING(invert_mouse_horizontal, 0);
    const int64_t now = hos_now_ns();
    if (now >= next_tick) {
        int32_t dx, dy;
        /* (a mod's pointer capture has the mouse's motion: host/pad_mods.h hos_pointer_held) */
        if (hos_pointer_held()) dx = dy = 0, captured = 1;
        else captured = hos_mouse_take(&dx, &dy);
        if (captured && hos_mouse_item_choice())
            item_choice_motion((invert_x ? -(double)dx : (double)dx) * hos_mouse_sens, now);
        if (pointing != was_pointing) look_x = look_y = 0, was_pointing = pointing;
        /* (over the item row nothing builds up: a held push came through, and turned it, whenever its frames paused) */
        if (!captured || hos_mouse_item_choice()) look_x = look_y = 0;
        else if (pointing) {
            const double k = hos_mouse_sens * 0.03;
            look_x += (invert_x ? -dx : dx) * k;
            look_y += (invert ? dy : -dy) * k;
            const double length = sqrt(look_x * look_x + look_y * look_y);
            if (length > 1) look_x /= length, look_y /= length;
        } else if (dx || dy) mouse_look_move(invert_x ? -dx : dx, invert ? dy : -dy);
        /* (the ticks since the last read: the first shows the deflection, the rest only decay it; at most 10, a
           read after a pause starts afresh) */
        const int64_t ticks = next_tick ? (now - next_tick) / MOUSE_TICK_NS + 1 : 1;
        double ox = look_x, oy = look_y;
        const double shown_length = sqrt(ox * ox + oy * oy);
        if (shown_length > 1) ox /= shown_length, oy /= shown_length;
        shown[0] = (int32_t)lround(ox * 32767);
        shown[1] = (int32_t)lround(oy * 32767);
        if (!pointing)
            for (int64_t i = 0; i < (ticks < 10 ? ticks : 10); i++) mouse_look_tick();
        next_tick = (next_tick && ticks <= 10 ? next_tick + ticks * MOUSE_TICK_NS : now + MOUSE_TICK_NS);
    }
    if (!captured) return 0;
    *rx = shown[0];
    *ry = shown[1];
    return 1;
}

/* Whether the player's keyboard and mouse are the game's: its window in front, not one it popped out (whose keys and
   clicks are its own; the controllers are still the game's: pads_in_background) */
static int game_in_front(void) {
    int hos_popout_focused(void);   /* (display.c, posix/display_sdl.c) */
    DWORD pid = 0;
    HWND w = GetForegroundWindow();
    if (w) GetWindowThreadProcessId(w, &pid);
    int front = pid == GetCurrentProcessId();
#ifndef __EMSCRIPTEN__
    static int last_normal_was_us = 1, was_front = 1;
    if (w && !front) {
        const LONG_PTR ex = GetWindowLongPtrA(w, GWL_EXSTYLE);
        const int overlay = (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0;
        if (overlay && last_normal_was_us) front = 1;
        else last_normal_was_us = 0;
    } else if (front) {
        last_normal_was_us = 1;
    }
    if (front != was_front) {
        char cls[64] = "";
        if (w) GetClassNameA(w, cls, sizeof cls);
        hos_log("hid: game window %s (foreground window: process %lu, class \"%s\")", front ? "in front" : "not in front",
                (unsigned long)pid, cls);
        was_front = front;
    }
#endif
    return front && !hos_popout_focused();
}

/* HOS_INPUT_SCRIPT, and HOS_INPUT_LIVE=<file>: lines appended to that file while the game runs are presses in the
   script's syntax, their times counted from when the line is read ("0:LUP/2000,2:A"): a test can steer the game
   by looking at its screenshots. */
typedef struct { int64_t start_ms, end_ms; uint64_t buttons; int32_t stick[4]; int32_t mouse[2]; int host; } Press;   /* (host: hos_hid_tap's) */
#define MAX_PRESSES 1024
static Press presses[MAX_PRESSES];
static int npresses = -1;
static int64_t script_t0, script_end_ms;
static int script_frame_clock;
static int64_t script_frame0;
extern volatile LONG64 hos_present_count;   /* native game presents, not generated frames or HID polls */
/* HOS_INPUT_FRAME_CLOCK=1: the existing script seconds/millisecond holds advance at 60 native frames per second.
   Live-file polling and HID diagnostics keep their wall clocks. Default/0/empty retains wall-clock scripts. */
static int64_t script_elapsed_ms(int64_t now) {
    if (!script_frame_clock) return (now - script_t0) / 1000000;
    const int64_t frames = InterlockedCompareExchange64(&hos_present_count, 0, 0) - script_frame0;
    return frames * 1000 / 60;
}

static int parse_presses(const char *s, int64_t base_ms, int live);   /* (live: 0 the script, 1 HOS_INPUT_LIVE, 2 the host's) */

static void parse_script(void) {
    {   /* start SDL's controller thread now: pads are open by the time the game window comes to the front */
        int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses);
        uint64_t b = 0;
        int32_t st[4] = {0};
        hos_sdl_pads(&b, st, NULL, NULL, NULL);
    }
    npresses = 0;
    script_t0 = hos_now_ns();
    {
        script_frame_clock = env_on("HOS_INPUT_FRAME_CLOCK");
        if (script_frame_clock) {
            script_frame0 = InterlockedCompareExchange64(&hos_present_count, 0, 0);
            hos_log("hid: input frame clock origin=%lld native presents; rate=60", (long long)script_frame0);
        }
    }
    parse_presses(getenv("HOS_INPUT_SCRIPT"), 0, 0);
    if (npresses)
        hos_log("hid: input script of %d presses (last at %.0f s; the player's devices count too); origin_ns=%lld", npresses,
                script_end_ms / 1000.0, (long long)script_t0);
}

static void live_input(void) {
    static const char *path;
    static int64_t next_check, offset;
    static int looked;
    if (!looked) { looked = 1; path = getenv("HOS_INPUT_LIVE"); }
    if (!path) return;
    const int64_t now = hos_now_ns();
    if (now < next_check) return;
    next_check = now + 30000000;
    FILE *f = fopen(path, "rb");
    if (!f) return;
    if (fseek(f, (long)offset, SEEK_SET) == 0) {
        char line[4096];
        while (fgets(line, sizeof line, f)) {
            const size_t n = strlen(line);
            if (!n || line[n - 1] != '\n') break;   /* a line still being written: read it next time */
            offset += (int64_t)n;
            const int64_t at = script_elapsed_ms(now);
            if (line[0] == '!') {   /* commands: !dump = a frame dump of the next frame (as RX_DUMP_AT) */
                void rx_request_frame_dump(void);   /* the WebGPU renderer's, gone: host/rx_nowgpu.c, host/posix/linux_stubs.c say so */
                if (!strncmp(line, "!dump", 5)) rx_request_frame_dump();
                extern volatile int hos_nvn_sync_log_on;   /* nvn_native.c: "!synclog" */
                if (!strncmp(line, "!synclog", 8)) hos_nvn_sync_log_on = 1;
                void rx_set_screenshot_ms(int64_t ms);   /* (as !dump): "!shots <ms>" */
                if (!strncmp(line, "!shots ", 7)) rx_set_screenshot_ms(atoll(line + 7));
                void rx_request_rdoc_capture(int frames);   /* (as !dump): "!rdoc [frames]" */
                if (!strncmp(line, "!rdoc", 5)) rx_request_rdoc_capture(atoi(line + 5));
                void rx_flash_dark_arm(void);   /* (as !dump): armed RX_FLASH_DARK_DUMP (RX_FLASH_DARK_AFTER=-1) */
                if (!strncmp(line, "!flasharm", 9)) rx_flash_dark_arm();
                if (!strncmp(line, "!cheat ", 7)) game_live_cheat(atoi(line + 7));
                /* "!bind <HOS_SW_*> <HOS_PAD_*>", as the Controls page */
                int bind_b = -1, bind_pad = -2;
                if (!strncmp(line, "!bind ", 6) && sscanf(line + 6, "%d %d", &bind_b, &bind_pad) == 2 &&
                    bind_b >= 0 && bind_b < HOS_SW_N)
                    game_bind(HOS_BIND_PAD, bind_b, 0, bind_pad);
                extern volatile int hos_prompts_row;   /* host/prompts.c: "!prompts <0 Auto, HOS_PROMPT_* + 1>", as the row */
                if (!strncmp(line, "!prompts ", 9)) __atomic_store_n(&hos_prompts_row, atoi(line + 9), __ATOMIC_RELAXED);
                hos_log("hid: live command at %.1f s: %.*s", at / 1000.0, (int)(n > 1 ? n - 1 : 0), line);
                continue;
            }
            const int got = parse_presses(line, at, 1);
            hos_log("hid: live input at %.1f s: %d presses (%.*s)", at / 1000.0, got, (int)(n > 1 ? n - 1 : 0), line);
        }
    }
    fclose(f);
}

static int parse_presses(const char *s, int64_t base_ms, int live) {
    static const struct { const char *name; int b; int axis; int dir; } names[] = {
        {"A", B_A}, {"B", B_B}, {"X", B_X}, {"Y", B_Y}, {"LS", B_LS}, {"RS", B_RS}, {"L", B_L}, {"R", B_R},
        {"ZL", B_ZL}, {"ZR", B_ZR}, {"PLUS", B_PLUS}, {"MINUS", B_MINUS}, {"LEFT", B_LEFT}, {"UP", B_UP},
        {"RIGHT", B_RIGHT}, {"DOWN", B_DOWN}, {"LUP", -1, 1, 1}, {"LDOWN", -1, 1, -1}, {"LLEFT", -1, 0, -1},
        {"LRIGHT", -1, 0, 1}, {"RUP", -1, 3, 1}, {"RDOWN", -1, 3, -1}, {"RLEFT", -1, 2, -1}, {"RRIGHT", -1, 2, 1},
        {"SPRINT", B_SPRINT}};
    int got = 0;
    const int64_t now_ms = script_elapsed_ms(hos_now_ns());
    while (s && *s) {
        while (*s == ' ' || *s == '\t') s++;
        Press p;
        memset(&p, 0, sizeof p);
        char *end;
        double t = strtod(s, &end);
        if (end == s || *end != ':') break;
        s = end + 1;
        int64_t hold = 200;
        for (;;) {
            size_t n = strcspn(s, "+/,\r\n");
            /* (MX=<counts>, MY=<counts>: the mouse's motion each frame while it is held, for the native mouse camera's tests:
               hos_script_mouse_take) */
            if (n > 3 && s[0] == 'M' && (s[1] == 'X' || s[1] == 'Y') && s[2] == '=')
                p.mouse[s[1] == 'Y'] = (int32_t)strtol(s + 3, NULL, 10);
            for (unsigned i = 0; i < sizeof names / sizeof *names; i++)
                if (strlen(names[i].name) == n && !strncmp(s, names[i].name, n)) {
                    if (names[i].b >= 0) p.buttons |= 1ULL << names[i].b;
                    else p.stick[names[i].axis] = names[i].dir * 32767;
                }
            s += n;
            if (*s != '+') break;
            s++;
        }
        if (*s == '/') hold = strtol(s + 1, (char **)&s, 10);
        p.start_ms = base_ms + (int64_t)(t * 1000);
        p.end_ms = p.start_ms + hold;
        p.host = live == 2;
        int slot = npresses < MAX_PRESSES ? npresses : -1;
        if (slot < 0)   /* full: reuse a press that is over */
            for (int i = 0; i < MAX_PRESSES && slot < 0; i++)
                if (presses[i].end_ms < now_ms) slot = i;
        if (slot < 0) break;
        if (!live && p.end_ms > script_end_ms) script_end_ms = p.end_ms;
        presses[slot] = p;
        if (slot == npresses) npresses++;
        got++;
        if (*s == ',') s++;
    }
    return got;
}

/* the host's own presses and stick (game-core's menus.rs: the game's menus' mouse), below: taken with the script's */
static void host_taps(void);
static void host_stick_read(int32_t stick[4]);
static void host_drag_read(int32_t stick[4]);   /* (above) */

/* (the host's taps go to *taps, not *buttons: they are the game's menus' mouse clicks, not the player's presses, so
   hold-to-toggle does not latch them) */
/* (the script's mouse motion, MX= and MY=, as counts the native mouse camera takes with the window's: host/mouse_native.c) */
static int32_t script_mouse[2];   /* (the controller's thread adds, the camera's update takes) */
int hos_script_mouse_take(int32_t *dx, int32_t *dy) {
    *dx = __atomic_exchange_n(&script_mouse[0], 0, __ATOMIC_RELAXED);
    *dy = __atomic_exchange_n(&script_mouse[1], 0, __ATOMIC_RELAXED);
    return *dx || *dy;
}

static void scripted_input(uint64_t *buttons, uint64_t *taps, int32_t stick[4]) {
    if (npresses < 0) parse_script();
    live_input();
    host_taps();
    const int64_t ms = script_elapsed_ms(hos_now_ns());
    for (int i = 0; i < npresses; i++)
        if (ms >= presses[i].start_ms && ms < presses[i].end_ms) {
            *(presses[i].host ? taps : buttons) |= presses[i].buttons;
            for (int k = 0; k < 4; k++)
                if (presses[i].stick[k]) stick[k] = presses[i].stick[k];
            if (presses[i].mouse[0]) __atomic_fetch_add(&script_mouse[0], presses[i].mouse[0], __ATOMIC_RELAXED);
            if (presses[i].mouse[1]) __atomic_fetch_add(&script_mouse[1], presses[i].mouse[1], __ATOMIC_RELAXED);
        }
    host_stick_read(stick);
    host_drag_read(stick);
}

/* (game-core's menus.rs) presses from the host, in the script's syntax ("0:A/100"), from now: the game's pause
   menu's clicks. Any thread; the next read takes them */
static SRWLOCK tap_lock = SRWLOCK_INIT;
static char tap_text[256];
void hos_hid_tap(const char *press) {
    AcquireSRWLockExclusive(&tap_lock);
    const size_t n = strlen(tap_text);
    if (n + strlen(press) + 2 < sizeof tap_text) snprintf(tap_text + n, sizeof tap_text - n, "%s%s", n ? "," : "", press);
    ReleaseSRWLockExclusive(&tap_lock);
}
/* a stick from the host (the pause menu's map: a drag pans, the wheel zooms): the four axes (left x, y,
   right x, y; +-32767) until hold_ms from now, the latest call's */
static volatile LONG host_stick[4];
static volatile LONG64 host_stick_until;
void hos_hid_stick(int lx, int ly, int rx, int ry, int hold_ms) {
    InterlockedExchange(&host_stick[0], lx), InterlockedExchange(&host_stick[1], ly);
    InterlockedExchange(&host_stick[2], rx), InterlockedExchange(&host_stick[3], ry);
    InterlockedExchange64(&host_stick_until, hos_now_ns() + (int64_t)hold_ms * 1000000);
}
static void host_stick_read(int32_t stick[4]) {
    if (hos_now_ns() >= InterlockedCompareExchange64(&host_stick_until, 0, 0)) return;
    {   /* (HOS_MENU_TRACE: the stick as the game reads it, at most 4 a second) */
        static int trace = -1;
        static int64_t logged;
        if (trace < 0) trace = env_on("HOS_MENU_TRACE");
        if (trace && hos_now_ns() - logged > 250000000)
            logged = hos_now_ns(), hos_log("hid: the host's stick %ld %ld %ld %ld read", (long)host_stick[0], (long)host_stick[1],
                                          (long)host_stick[2], (long)host_stick[3]);
    }
    for (int i = 0; i < 4; i++) {
        const int32_t v = (int32_t)host_stick[i];
        if ((v < 0 ? -v : v) > (stick[i] < 0 ? -stick[i] : stick[i])) stick[i] = v;
    }
}
static void host_taps(void) {
    char text[sizeof tap_text];
    AcquireSRWLockExclusive(&tap_lock);
    memcpy(text, tap_text, sizeof text);
    tap_text[0] = 0;
    ReleaseSRWLockExclusive(&tap_lock);
    if (text[0]) parse_presses(text, script_elapsed_ms(hos_now_ns()), 2);
}

/* ---- (longshot) the controls: the gamepad inputs (by position, HOS_PAD_*) and the keys (Windows key codes) that press
   each control (HOS_SW_*, then HOS_KEY_*). They are the game's (game/crates/binds, longshot-game's binds): it loads them
   from the settings, changes them (the Insert menu's Controls page, Sprint's row, the Layout preset) and saves them.
   Here only a copy is read, taken again when the game's count moves (game_binds_generation); a read of the controllers
   keeps the one it began with. Keys only, after the Switch's buttons: the left stick's and the camera's directions, and
   Walk; the ocarina's five note controls take a gamepad input too, and so do the HUD shortcut and Sprint. A key can be a
   mouse button (1 2 4 5 6: left, right, middle, 4, 5), which counts from a press made while the mouse is captured,
   until it is let go; 4 and 5 also from a press made while one of the game's menus has the mouse
   (mouse_buttons_arm) ---- */
_Static_assert(sizeof((GameBinds *)0)->pad / sizeof(((GameBinds *)0)->pad[0]) == HOS_KEY_N, "the game's controls are these");
#ifndef VK_XBUTTON1
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#endif
static volatile LONG toggle_reset, hud_bind_generation;
static HoldToggle toggles;
void hos_input_clear_toggles(void) { InterlockedExchange(&toggle_reset, 1); }
/* (input_source, longshot: where this read_input took the game's input from, headset_pad.h HS_SOURCE_*: the Hookshot's) */
static _Thread_local int sprint_frame, sprint_toggle_frame, sprint_excluded, input_in_front, input_source;
static _Thread_local GameBinds binds;   /* (each reading thread's copy) */
static _Thread_local uint32_t binds_taken;
static _Thread_local int input_snapshot_active;

/* The copy brought up to date. A change releases the toggled buttons and arms the HUD shortcut again, once. */
static void binds_load(void) {
    const uint32_t now = game_binds_generation();
    if (now == binds_taken) return;
    game_binds_read(&binds);
    binds_taken = now;
    static volatile LONG seen;
    if (InterlockedExchange(&seen, (LONG)now) != (LONG)now) {
        __atomic_add_fetch(&hud_bind_generation, 1, __ATOMIC_RELEASE);
        hos_input_clear_toggles();
    }
}
/* Outside a read of the controllers (which keeps the copy it began with), the copy is brought up to date. */
static void binds_fresh(void) {
    if (!input_snapshot_active) binds_load();
}
static int sampled_key(int i, int k) {
    binds_fresh();
    return binds.key[i][k];
}
static int sampled_pad(int i, int k) {
    binds_fresh();
    return binds.pad[i][k];
}

/* ---- (longshot) the ocarina's five note controls, driven by the wait the hook sites ocarina.wait* set (game/game.h game_note_wait) ---- */
volatile uint64_t hos_oc_note_bits;
volatile uint64_t hos_oc_note_pad_bits;   /* (the notes the pads alone play: behind other windows, oc_pad_word) */
static LONG oc_consumed_keys[256];
static uint64_t oc_consumed_pads;
/* (the keys the In play controls took from their Switch buttons at this read, and the game's buttons they press: act_step) */
static unsigned char act_taken_keys[256];
static uint64_t act_pressed;
static unsigned act_reads;   /* (the reads so far: one that asked the In play controls nothing ends their presses) */
/* (the note buttons whose row replaces an input of theirs, and the Toggle latches the wait began with and still holds:
   oc_notes; such a latch plays no note, oc_pad_word) */
static uint64_t oc_replaced_sw, oc_latched_in;
static int oc_waited;

/* The shortcut owns its physical inputs. Keep the other assignments so clearing the shortcut restores them. */
static uint64_t hud_pad_mask(void) {
    const int a = sampled_pad(HOS_KEY_TOGGLE_HUD, 0), b = sampled_pad(HOS_KEY_TOGGLE_HUD, 1);
    return (a >= 0 ? 1ULL << a : 0) | (b >= 0 ? 1ULL << b : 0);
}

static uint64_t bound_pad_buttons(uint64_t raw) {
    binds_fresh();
    uint64_t buttons = 0;
    raw &= ~hud_pad_mask();
    for (int i = 0; i < HOS_SW_N; i++) {
        const int a = sampled_pad(i, 0), alt = sampled_pad(i, 1);
        if ((a >= 0 && (raw >> a & 1) && !(oc_consumed_pads >> a & 1)) ||
            (alt >= 0 && (raw >> alt & 1) && !(oc_consumed_pads >> alt & 1))) buttons |= 1ULL << i;
    }
    return buttons;
}

static volatile LONG pad_raw_now;   /* the gamepads' inputs at the last read, 1 << HOS_PAD_* */
static uint64_t pad_after_menu;     /* (the pads' inputs the Insert menu had, 1 << HOS_PAD_*: each waits until let go) */
static uint64_t pad_raw_game;       /* (pads_read: the last read's inputs without the menu's Back+Start chord) */
uint32_t hos_pad_raw(void) { return (uint32_t)pad_raw_now; }
/* (longshot) What the mods' chords read (input.action), as the game's input took it at the last read: the pads' own
   inputs (HOS_PAD_*) while they were the game's source (in front, or behind as Controller in background lets them),
   kind PAD_PLAYER_PADS; a replay's word given to the game (the Switch's buttons, HOS_SW_*), kind PAD_PLAYER_GIVEN; none
   while an exclusive source (the control bridge's, HOS_INPUT_EXCLUSIVE's script) gave it, or behind with the pads left
   out, whose buttons the mods' controller read has. One word, so the value and its kind are of one read. */
enum { PAD_PLAYER_NONE, PAD_PLAYER_PADS, PAD_PLAYER_GIVEN };
static volatile LONG64 pad_raw_player;
static void pad_raw_player_set(uint64_t value, int kind) {
    InterlockedExchange64(&pad_raw_player, (LONG64)((value & 0xffffffffULL) | (uint64_t)kind << 32));
}
uint32_t hos_pad_raw_player(int *kind) {
    const uint64_t v = (uint64_t)InterlockedCompareExchange64(&pad_raw_player, 0, 0);
    if (kind) *kind = (int)(v >> 32 & 3);
    return (uint32_t)v;
}

/* Apply the Insert menu's Stick range to a pad's two sticks (left x, y, right x, y), for XInput and SDL, once, after the
   dead zone: percent of the pad's own range at which a stick counts as fully tilted, 70 to 100 (100, the default: as the
   pad reports it). Some pads read short of +-32767 on an ordinary full push (a Switch Pro Controller over Bluetooth
   through SDL read 89 to 98%; why is not known), and the game needs nearly the whole way for some moves: Link rolls only
   from a full tilt and otherwise keeps running (#88). The player lowers it for such a pad; 90% was enough there.
   Each stick is scaled along its own direction, and one past an axis's end is brought back along it, so the angle the
   player holds is the angle the game gets. The left stick as the pad gave it is kept for stick_witness. */
static volatile LONG pad_left_raw[2];
void hos_stick_range(int percent, int32_t v[4]) {
    if (v[0] || v[1])   /* (a second pad at rest leaves the moving one's, for the log's "the pad gave") */
        InterlockedExchange(&pad_left_raw[0], v[0]), InterlockedExchange(&pad_left_raw[1], v[1]);
    if (percent < 70 || percent >= 100) return;
    for (int s = 0; s < 4; s += 2) {
        const int64_t x = v[s], y = v[s + 1], ax = x < 0 ? -x : x, ay = y < 0 ? -y : y, top = ax > ay ? ax : ay;
        /* (past an axis's end at this range: from the pad's own values, so that rounding never gives less than they were) */
        const int past = top * 100 > (int64_t)32767 * percent;
        v[s] = (int32_t)(past ? x * 32767 / top : x * 100 / percent);
        v[s + 1] = (int32_t)(past ? y * 32767 / top : y * 100 / percent);
    }
}

/* HOS_STICK_LOG=1: a press of Action with the left stick held, as the game got it and as the pad gave it, in percent of
   the whole way: what a report of a roll that became a run needs (#88). The first 300 of a run, a press each. */
static void stick_witness(uint64_t buttons, const int32_t stick[4]) {
    static uint64_t was;
    static int logged, on = -1;
    if (on < 0) on = env_on("HOS_STICK_LOG");
    if (!on) return;
    const uint64_t pressed = buttons & ~was & (1ULL << B_A);
    was = buttons;
    if (!pressed || logged >= 300 || (!stick[0] && !stick[1])) return;
    const int32_t rx = (int32_t)pad_left_raw[0], ry = (int32_t)pad_left_raw[1];
    logged++;
    hos_log("hid: Action pressed with the left stick at %d, %d (%.0f%% of the way); the pad gave %d, %d (%.0f%%), Stick range %d%%",
            stick[0], stick[1], sqrt((double)stick[0] * stick[0] + (double)stick[1] * stick[1]) * 100 / 32767, (int)rx, (int)ry,
            sqrt((double)rx * rx + (double)ry * ry) * 100 / 32767, HOS_SETTING(stick_range, 100));
}


static volatile LONG xinput_pads_now;   /* (xinput_poll: the controllers XInput has, while it is polled) */
int hos_xinput_pads(void) { return (int)__atomic_load_n(&xinput_pads_now, __ATOMIC_ACQUIRE); }   /* (host/prompts.c: Auto's face) */

/* (longshot) XInput's controllers, read on a thread of their own (xinput_main), never on the game's: XInputGetState on
   a slot with no controller in it is slow (it looks for the device again, a millisecond or more, longer with Bluetooth
   or a virtual pad's driver installed), and with no controller SDL reads, the game's input read asked all four empty
   slots each second, in one read. Players on a keyboard and mouse got that hitch every second, and a controller
   plugged in "raised the frame rate". pads_read now takes the thread's last reading. */
static int xinput_poll(int64_t now, uint64_t *out_raw, int32_t s[4]) {
    static int64_t retry[XUSER_MAX_COUNT];
    static int was_connected[XUSER_MAX_COUNT];
    uint64_t raw = 0;
#ifdef __EMSCRIPTEN__
    xinput_get = XInputGetState;
#endif
    if (!xinput_get) {
        static int64_t load_retry;
        if (now >= load_retry) {
            load_retry = now + 5000000000LL;
#ifdef _WIN32   /* (longshot: System32's, not one beside the game, in the current folder or on PATH) */
            HMODULE x = LoadLibraryExA("xinput1_4.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if (!x) x = LoadLibraryExA("xinput9_1_0.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
#else
            HMODULE x = LoadLibraryA("xinput1_4.dll");
            if (!x) x = LoadLibraryA("xinput9_1_0.dll");
#endif
            if (x) xinput_get = (XInputGetStateFn)GetProcAddress(x, "XInputGetState");
        }
    }
    static const struct { WORD x; int b; } map[] = {
        {XINPUT_GAMEPAD_A, HOS_PAD_SOUTH}, {XINPUT_GAMEPAD_B, HOS_PAD_EAST}, {XINPUT_GAMEPAD_X, HOS_PAD_WEST},
        {XINPUT_GAMEPAD_Y, HOS_PAD_NORTH}, {XINPUT_GAMEPAD_LEFT_THUMB, HOS_PAD_LSTICK},
        {XINPUT_GAMEPAD_RIGHT_THUMB, HOS_PAD_RSTICK}, {XINPUT_GAMEPAD_LEFT_SHOULDER, HOS_PAD_LSHOULDER},
        {XINPUT_GAMEPAD_RIGHT_SHOULDER, HOS_PAD_RSHOULDER}, {XINPUT_GAMEPAD_START, HOS_PAD_START},
        {XINPUT_GAMEPAD_BACK, HOS_PAD_BACK}, {XINPUT_GAMEPAD_DPAD_LEFT, HOS_PAD_LEFT},
        {XINPUT_GAMEPAD_DPAD_UP, HOS_PAD_UP}, {XINPUT_GAMEPAD_DPAD_RIGHT, HOS_PAD_RIGHT},
        {XINPUT_GAMEPAD_DPAD_DOWN, HOS_PAD_DOWN}};
    for (int p = 0; p < XUSER_MAX_COUNT && xinput_get; p++) {
        if (now < retry[p]) continue;
        XINPUT_STATE xs;
        if (xinput_get((DWORD)p, &xs) != ERROR_SUCCESS) {
            if (was_connected[p]) hos_log("hid: controller %d disconnected", p);
            was_connected[p] = 0;
            retry[p] = now + 1000000000LL;
            continue;
        }
        if (!was_connected[p]) hos_log("hid: controller %d connected", p);
        was_connected[p] = 1;
        const WORD w = xs.Gamepad.wButtons;
        for (unsigned i = 0; i < sizeof map / sizeof *map; i++)
            if (w & map[i].x) raw |= 1ULL << map[i].b;
        if (xs.Gamepad.bLeftTrigger > 64) raw |= 1ULL << HOS_PAD_LTRIGGER;
        if (xs.Gamepad.bRightTrigger > 64) raw |= 1ULL << HOS_PAD_RTRIGGER;
        const int16_t thumb[4] = {xs.Gamepad.sThumbLX, xs.Gamepad.sThumbLY, xs.Gamepad.sThumbRX, xs.Gamepad.sThumbRY};
        int32_t v[4];
        const int zone = HOS_SETTING(stick_dead_zone_percent, 20);   /* (the menu's Stick dead zone, in percent) */
        hos_filter_stick(thumb[0], thumb[1], zone, v);
        hos_filter_stick(thumb[2], thumb[3], zone, v + 2);
        hos_stick_range(HOS_SETTING(stick_range, 100), v);
        if (HOS_SETTING(invert_camera_x, 0)) v[2] = -v[2];
        if (HOS_SETTING(invert_camera_y, 0)) v[3] = -v[3];
        stick_max(s, v);
    }
    int live = 0;
    for (int q = 0; q < XUSER_MAX_COUNT; q++) live += was_connected[q] != 0;
    __atomic_store_n(&xinput_pads_now, (LONG)live, __ATOMIC_RELEASE);
    *out_raw |= raw;
    return live;
}

static SRWLOCK xinput_lock = SRWLOCK_INIT;
static uint64_t xinput_raw;              /* (xinput_main's last reading, by position: 1 << HOS_PAD_*) */
static int32_t xinput_stick[4];
static volatile int64_t xinput_wanted_ns;   /* (pads_read wanted XInput's pads then: SDL had none, or HOS_XINPUT=1) */
#define XINPUT_WANTED_NS 100000000LL        /* (wanted this recently: the thread reads) */

static int xinput_connected;   /* (the controllers XInput has, published with its readings) */
static void xinput_publish(uint64_t raw, const int32_t s[4], int connected) {
    AcquireSRWLockExclusive(&xinput_lock);
    xinput_raw = raw;
    memcpy(xinput_stick, s, sizeof xinput_stick);
    xinput_connected = connected;
    ReleaseSRWLockExclusive(&xinput_lock);
}

/* every 2 ms while a controller is there (pads_read's own pace), every 100 ms while none is (an empty slot is asked
   again each second); nothing while SDL has the pads */
static DWORD WINAPI xinput_main(void *arg) {
    (void)arg;
    void hos_host_thread_register_self(const char *name);   /* (mkw_glue.c: the thread's name) */
    hos_host_thread_register_self("gamepads (XInput)");
    for (;;) {
        const int64_t now = hos_now_ns();
        uint64_t raw = 0;
        int32_t s[4] = {0};
        static int last_live;
        const int wanted = now - __atomic_load_n(&xinput_wanted_ns, __ATOMIC_RELAXED) < XINPUT_WANTED_NS;
        const int live = wanted ? xinput_poll(now, &raw, s) : last_live;
        if (wanted) last_live = live;
        xinput_publish(raw, s, live);   /* (not wanted: nothing held, so a reading from before SDL took over never
                                           comes back; the count is the last one read, so it does not flap to none
                                           while nothing is asking) */
        Sleep(wanted && __atomic_load_n(&xinput_pads_now, __ATOMIC_RELAXED) ? 2 : 100);
    }
    return 0;
}

/* XInput's pads into raw and s: the thread's last reading (started at the first ask), or read here where there are
   no threads */
static void xinput_read(int64_t now, uint64_t *raw, int32_t s[4], int *pads) {
    __atomic_store_n(&xinput_wanted_ns, now, __ATOMIC_RELAXED);
#ifdef __EMSCRIPTEN__
    *pads = xinput_poll(now, raw, s);
#else
    static volatile LONG started;
    if (!started && !InterlockedExchange(&started, 1)) {
        HANDLE h = CreateThread(NULL, 0, xinput_main, NULL, 0, NULL);
        if (h) CloseHandle(h);
    }
    int32_t v[4];
    AcquireSRWLockShared(&xinput_lock);
    *raw |= xinput_raw;
    memcpy(v, xinput_stick, sizeof v);
    *pads = xinput_connected;
    ReleaseSRWLockShared(&xinput_lock);
    stick_max(s, v);
#endif
}

/* (longshot) Whether Windows' Xbox mode (its gaming full screen experience) is on, asked of Windows at most once a
   second. In it a controller's input goes only to the process in front: the builder reads the pads from the background,
   and its SDL3 opens them but reads them at rest whichever way it asks (XInput, Windows.Gaming.Input, GameInput), so
   nothing pressed reached the game (#3399: an MSI Claw 8 EX; an Xbox pad the same). The game, in front, gets XInput's
   presses, so pads_read reads XInput beside SDL while it is on. Through its API set, loaded once: a Windows without it is
   never in Xbox mode. On pads_read's thread, as its own statics. host/tests/input/xinput_xbox_mode.c */
typedef int(WINAPI *XboxModeFn)(void);
#define XBOX_MODE_ASK_NS 1000000000LL
static int xbox_mode_on(int64_t now) {
#ifdef __EMSCRIPTEN__
    (void)now;
    return 0;
#else
    static XboxModeFn active;
    static int looked, on;
    static int64_t asked;
    if (asked && now - asked < XBOX_MODE_ASK_NS) return on;
    asked = now;
    if (!looked) {
        looked = 1;
#ifdef _WIN32   /* (System32's) */
        HMODULE m = LoadLibraryExA("api-ms-win-gaming-experience-l1-1-0.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
#else
        HMODULE m = LoadLibraryA("api-ms-win-gaming-experience-l1-1-0.dll");
#endif
        if (m) active = (XboxModeFn)GetProcAddress(m, "IsGamingFullScreenExperienceActive");
    }
    const int was = on;
    on = active && active();
    if (on != was)
        hos_log(on ? "hid: Windows' Xbox mode is on: XInput's controllers are read in the game too (Windows gives their "
                     "input only to the window in front, not to the builder's SDL)"
                   : "hid: Windows' Xbox mode is off: XInput's controllers are left to SDL again");
    return on;
#endif
}

/* (longshot) A stick pushed one way, as an input of its own: the bit of up, down, left or right from `up` on (HOS_PAD_LS_UP
   or HOS_PAD_RS_UP, both in that order). x and y as the player holds it (y up). A way is taken once the stick is past
   half its travel, the way it leans most, and held (held: the last read's) until that axis comes back under 30 percent,
   so a stick resting near the line or turning toward a diagonal does not press again */
static uint64_t stick_way(int32_t x, int32_t y, uint64_t held, int up) {
    enum { ON = 16384, OFF = 9830 };
    const int down = up + 1, left = up + 2, right = up + 3;
    if (held & 1ULL << up && y > OFF) return 1ULL << up;
    if (held & 1ULL << down && y < -OFF) return 1ULL << down;
    if (held & 1ULL << left && x < -OFF) return 1ULL << left;
    if (held & 1ULL << right && x > OFF) return 1ULL << right;
    const int32_t ax = x < 0 ? -x : x, ay = y < 0 ? -y : y;
    if (ax <= ON && ay <= ON) return 0;
    return 1ULL << (ax > ay ? (x > 0 ? right : left) : (y > 0 ? up : down));
}

/* (longshot) The right stick's ways (HOS_PAD_RS_*), as the player holds it: the Invert camera rows undone, so up is up.
   Only the Ocarina note rows bind them (game/crates/binds: pad_takes), and they play the notes (oc_notes); held: the
   last read's (pad_raw_now) */
static uint64_t pad_right_stick_way(const int32_t s[4]) {
    int32_t x = s[2], y = s[3];
    if (HOS_SETTING(invert_camera_x, 0)) x = -x;
    if (HOS_SETTING(invert_camera_y, 0)) y = -y;
    return stick_way(x, y, (uint64_t)(uint32_t)pad_raw_now & HOS_PAD_RS_MASK, HOS_PAD_RS_UP);
}

/* (longshot) The left stick's ways (HOS_PAD_LS_*), which the Insert menu moves on as on the D-pad (gpu/vk/vk_ui_keys.h
   pad_ways); no control binds them. x and y as the game has them (dead zone and range applied, y up) */
static uint64_t pad_left_stick_way(int32_t x, int32_t y, uint64_t held) { return stick_way(x, y, held, HOS_PAD_LS_UP); }

/* (longshot) On a mod's page of the pause or Select menu the arrow keys are the left stick, as W, A, S and D are by their
   bindings: in play they are the camera's, which a page has none of. The stick itself, if pushed, stays. */
static void page_arrows(int32_t s[4], int up, int down, int left, int right) {
    if (!(up | down | left | right)) return;
    s[2] = s[3] = 0;
    if (s[0] || s[1]) return;
    s[0] = 32767 * (right - left);
    s[1] = 32767 * (up - down);
}

static void ff_pad_poll(uint64_t raw);   /* (Fast-forward toggle's pad presses, below hos_fast_forward_held's latch) */
/* (longshot) the pads open (SDL's or XInput's, the VR controllers apart) at pads_read's reading, as it gave their buttons:
   what could hold ZR, for the Hookshot's assist (a pad gone, or the builder's stalled, drops its ZR with it) */
static int pads_open_seen;
static int pads_r2_seen;   /* (and their R2's pull, 0 to 1000, read with their buttons: the Hookshot's) */
static int pads_touch_seen;   /* (and a touchpad's Map and Pause press, 1 Minus, 2 Plus, read with them: read_input's) */

static void pads_read(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input) {
    static int64_t next_read;
    static uint64_t cached_buttons;
    static LONG cached_hud_generation;
    static int32_t cached_stick[4];
    static int cached_deck_builtin;
    const int64_t now = hos_now_ns();
    binds_fresh();
    const LONG generation = __atomic_load_n(&hud_bind_generation, __ATOMIC_ACQUIRE);
    if (now < next_read && generation == cached_hud_generation) {
        *buttons |= bound_pad_buttons(pad_raw_game);
        stick_max(stick, cached_stick);
        if (deck_builtin_input) *deck_builtin_input = cached_deck_builtin;   /* (the same poll as the buttons) */
        return;
    }
    next_read = now + 2000000;
    uint64_t raw = 0;   /* (by position: 1 << HOS_PAD_*) */
    int32_t s[4] = {0};
    int sdl_pads = 0;
    int deck_builtin = 0;   /* (the Deck's built-in controls give gameplay input: its mouse must not) */
    int controlled = 0;   /* connected controllers, including idle ones */
    {   /* every controller SDL knows (DualSense, DualShock 4, Switch Pro, ...: hos/pad_sdl.c) */
        int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses);
        static int was;
        int r2 = 0, touch = 0;
        const int n = hos_sdl_pads(&raw, s, &deck_builtin, &r2, &touch);
        pads_r2_seen = r2, pads_touch_seen = touch;
        if (n != was) hos_log("hid: %d controller%s through SDL", n, n == 1 ? "" : "s");
        was = n;
        sdl_pads = n;
        controlled = n;
    }
    /* Polling XInput alongside SDL causes double-reads and conflicting button mappings when Steam Input
       or controller wrappers emulate an XInput controller for a pad SDL is already reading.
       Only poll XInput when SDL has no open controllers, unless HOS_XINPUT=1 is explicitly requested, or in Windows'
       Xbox mode, where SDL's read at rest and only the game, in front, gets XInput's presses (xbox_mode_on, #3399). */
    static int poll_xinput_env = -1;
    if (poll_xinput_env < 0) poll_xinput_env = env_on("HOS_XINPUT");
    int xinput_pads = 0;
    if (!sdl_pads || poll_xinput_env || xbox_mode_on(now)) xinput_read(now, &raw, s, &xinput_pads);
    if (!sdl_pads && xinput_pads > 0) controlled = xinput_pads;   /* (XInput-only: no SDL pad to count it) */
    pads_open_seen = sdl_pads | xinput_pads << 16;   /* (each reader's apart: headset_pad.h HsZrSeen) */
    {   /* (longshot) the headset's controllers, one more pad (host/headset_pad.c; the Headset row off: one test) */
        int hos_headset_pads(uint64_t *raw, int32_t stick[4]);
        controlled += hos_headset_pads(&raw, s);
    }
    raw |= pad_right_stick_way(s);
    raw |= pad_left_stick_way(s[0], s[1], (uint64_t)(uint32_t)pad_raw_now & HOS_PAD_LS_MASK);
    /* (while the ocarina waits for a note and a note row is on a way of the right stick: the stick is the notes', not the
       camera's, as on the N64, whose C buttons played them) */
    if (oc_consumed_pads & HOS_PAD_RS_MASK) s[2] = s[3] = 0;
    InterlockedExchange(&pad_raw_now, (LONG)raw);
    ff_pad_poll(raw);   /* (a trigger going down at this poll is a press of Fast-forward toggle's) */
    __atomic_store_n(&pad_count_now, (LONG)controlled, __ATOMIC_RELEASE);
    /* Back and Start together open the Insert menu (gpu/vk/settings/, for pads whose Home button the system
       keeps): they reach the game only one at a time */
    const uint64_t chord = 1ULL << HOS_PAD_BACK | 1ULL << HOS_PAD_START;
    if ((raw & chord) == chord) raw &= ~chord;
    pad_raw_game = raw;
    memcpy(cached_stick, s, sizeof s);
    cached_hud_generation = generation;
    cached_buttons = bound_pad_buttons(raw);
    cached_deck_builtin = deck_builtin;
    if (deck_builtin_input) *deck_builtin_input = deck_builtin;
    *buttons |= cached_buttons;
    stick_max(stick, s);
}

/* (longshot) a DualSense's or DualShock 4's touchpad as Map and Pause (pad_sdl.c; the Controls page's row): held as Minus
   and Plus while the click is, from pads_read's reading (with the buttons it was read with), where the pads were read for
   the game and not over the Insert menu (read_input) */
static uint64_t pads_touch_buttons(void) {
    if (!pads_touch_seen || hos_input_held()) return 0;
    return (pads_touch_seen & 1 ? 1ULL << B_MINUS : 0) | (pads_touch_seen & 2 ? 1ULL << B_PLUS : 0);
}

/* Whether the controllers count while another window is in front: HOS_INPUT_BACKGROUND=1 or 0 decides when it is set,
   otherwise the Insert menu's "Controller in background" row, or (longshot) the headset's controllers being there: the
   player is in the headset, not at the desktop, so they count, with the pads (host/headset_pad.c). A pop-out window of the
   game's in front always leaves them to the game: a click in a tracker beside it must not stop Link */
static int pads_in_background(const char *env, int menu) {
    int hos_headset_live(void);
    int hos_popout_focused(void);
    if (hos_popout_focused()) return 1;
    return env ? !env_value_off(env) : menu != 0 || hos_headset_live();
}

/* Fast-forward toggle's latch (gameplay's Fast-forward toggle row, on with the Fast-forward keybind bound): a press of
   the trigger (its key, or its chord) turns fast-forward on, the next one turns it off. It is driven by the trigger's own presses as they come, not by sampling
   it at a present, so a tap within one long frame still counts and a focus lost and won back between two presents
   still clears it. ff_events is one word so the present that reads it knows which came last: its high half counts the
   game window's focus losses (host/display.c's WM_KILLFOCUS, host/posix/display_sdl.c's focus-lost event), its low
   half the presses since the last one, with the trigger they were made for (FF_FOR) and how many times that changed
   (FF_ERA): the present counts only those for its trigger, so a press made just before another trigger is chosen
   never counts for it, and one made just after does. The trigger is the keybind as it is (ff_trigger: its key and its
   chord, another of either another trigger). A press is its key's first key-down in the game window (WM_KEYDOWN, SDL's
   key-down: never a held key's repeats) or the poll of the pads where its chord is complete, its last input going down
   (ff_pad_poll, from pads_read), so a key or chord held through a clear or across a focus regained is no press. One
   counts only while it is gameplay's: the toggle on with that trigger bound, Enable cheats on, neither the menu nor a
   mod holding input, and the trigger the game's (the Keyboard row for a key alone; for a pad, the hold's own masks and
   the pads read at all, so behind another window only with Controller in background).
   host/tests/input/fast_forward_toggle.c */
static uint64_t ff_events;
#define FF_COUNT(low) ((low) & 0xFFFFFu)     /* (the presses: parity is all the present reads) */
#define FF_ERA(low) ((low) >> 20 & 0xFu)     /* (the times the trigger changed since the last focus loss, wrapping) */
#define FF_FOR(low) ((low) >> 24)            /* (the trigger they were made for, 1 to 255: ff_trigger) */
/* A press for trigger t (any thread): counted, or the first for a new trigger, in its new era */
static void ff_press(uint32_t t) {
    uint64_t was = __atomic_load_n(&ff_events, __ATOMIC_RELAXED), now;
    do {
        const uint32_t low = (uint32_t)was;
        now = FF_FOR(low) == t ? (was & ~0xFFFFFull) | FF_COUNT(low + 1)
                               : (was >> 32 << 32) | t << 24 | ((FF_ERA(low) + 1) & 0xFu) << 20 | 1u;
    } while (!__atomic_compare_exchange_n(&ff_events, &was, now, 0, __ATOMIC_RELEASE, __ATOMIC_RELAXED));
}
/* (Fast-forward is one of the cheats (its rows are on Debug's Cheats page, after Movement speed): it works only while
   Enable cheats is on, as Damage taken; the cheats system mod's setting, game/game.h by key) */
static int ff_cheats_on(void) { return game_setting_get("debug_tools") != 0; }
/* The Fast-forward keybind (system/gameplay's fast_forward_trigger, the Bindings page's): its key, a virtual-key code (0
   none), and its chord, 1 << HOS_PAD_* each, the controller's own inputs (0 none) */
static int ff_key(void) {
    const int vk = HOS_SETTING(fast_forward_trigger, 0);
    return vk > 0 && vk < 256 ? vk : 0;
}
static uint64_t ff_chord(void) { return (uint64_t)(uint32_t)HOS_SETTING(fast_forward_trigger_pad, 0); }
/* The keybind as one trigger, 1 to 255 (0: none bound): the presses its key and its chord make count for it, and a
   change of either is another trigger. A mix of the two, so any thread finds it from the settings alone (two keybinds
   one in 255 apart might share it: the latch is then not cleared by that change) */
static int ff_trigger(void) {
    const uint64_t vk = (uint64_t)ff_key(), chord = ff_chord();
    if (!vk && !chord) return 0;
    uint64_t h = (vk << 32 | chord) * 0x9E3779B97F4A7C15ull;
    h ^= h >> 31;
    return 1 + (int)(h % 255u);
}
static int ff_toggle_trigger(void) {   /* (the trigger the toggle is on for, 0 none: none bound, the row off, or cheats off) */
    const int trigger = ff_trigger();
    return trigger && HOS_SETTING(fast_forward_toggle, 0) && ff_cheats_on() ? trigger : 0;
}
/* Whether a key-down's code is the keybind's key: the same, or Shift, Ctrl or Alt by either side. The capture keeps
   the generic one where SDL's queue gives it (Shift) and the sided one where Windows' does (RShift), and the
   key-downs come the other way (SDL's sided, ui_key_vk; WM_KEYDOWN's generic) */
static int ff_key_is(int vk, int bound) {
    if (vk == bound) return 1;
    for (int g = 0x10; g <= 0x12; g++) {   /* (VK_SHIFT, VK_CONTROL, VK_MENU; their sides VK_LSHIFT 0xA0 on) */
        const int left = 0xA0 + 2 * (g - 0x10);
        const int is_g = vk == g || vk == left || vk == left + 1;
        if (is_g && (bound == g || ((vk == g) && (bound == left || bound == left + 1)))) return 1;
    }
    return 0;
}
void hos_fast_forward_key_down(int vk) {   /* (a key's first key-down in the game window, the window's thread) */
    const int trigger = ff_toggle_trigger();
    if (!trigger || !ff_key_is(vk, ff_key()) || hos_input_held()) return;
    ff_press((uint32_t)trigger);
}
void hos_fast_forward_focus_lost(void) {   /* (the presses before it are dropped with it) */
    uint64_t was = __atomic_load_n(&ff_events, __ATOMIC_RELAXED);
    while (!__atomic_compare_exchange_n(&ff_events, &was, ((was >> 32) + 1) << 32, 0, __ATOMIC_RELEASE, __ATOMIC_RELAXED)) {
    }
}
/* A poll of the pads (pads_read, the input thread; raw: 1 << HOS_PAD_*): the keybind's chord complete is a press. Its
   held state is followed whatever the rows say, so turning the toggle on, or choosing the trigger, with it held is no
   press: it has to be let go and pressed. So is the first poll after a focus loss (the pads aren't read behind
   another window without Controller in background: a trigger pressed meanwhile, or held while coming back, is no
   press) and the first after the menu let go of the input (read_input keeps what was down then from the game until it
   is let go, as it is here). */
static void ff_pad_poll(uint64_t raw) {
    static int was, menu_was;
    static uint64_t was_want, was_lost;   /* (the inputs was is for, and the focus losses it has seen) */
    const int mode = ff_toggle_trigger(), menu = hos_input_held();
    const uint64_t want = ff_chord();
    const uint64_t lost = __atomic_load_n(&ff_events, __ATOMIC_ACQUIRE) >> 32;
    raw &= ~(__atomic_load_n(&pad_after_menu, __ATOMIC_RELAXED) | hud_pad_mask());
    const int held = want && (raw & want) == want;
    if (want != was_want) was = held, was_want = want;
    if (lost != was_lost) was = held, was_lost = lost;
    if (menu_was) was = held;
    if (held && !was && mode && !menu) ff_press((uint32_t)mode);
    was = held, menu_was = menu;
}
/* The latch, stepped by the game thread alone, once a present (nn_vi.c, through hos_fast_forward_percent). clear: the
   trigger can't be the game's now (the menu or a mod holding input, the Keyboard row dropping the keyboard for F3): off,
   and the presses so far are dropped. Choosing another trigger, or turning the toggle on, turns it off too; the presses
   since the last present made for this trigger still count (one made at once after the change), those for the one
   before never do. A focus loss since the last present turns it off too, and only the
   presses after it count. So it never stays on behind the menu or another window, and a menu closed or a window come
   back finds it off. */
static int ff_toggle_on, ff_toggle_for, ff_on_key;
static uint64_t ff_events_seen, ff_on_chord;   /* (the keybind that turned it on, for the log) */
static int ff_toggle(int trigger, int clear) {
    const uint64_t now = __atomic_load_n(&ff_events, __ATOMIC_ACQUIRE), seen = ff_events_seen;
    ff_events_seen = now;
    const int was_on = ff_toggle_on, lost = (now >> 32) != (seen >> 32);
    const int changed = trigger != ff_toggle_for;
    if (changed) ff_toggle_for = trigger;
    if (clear || lost || changed) ff_toggle_on = 0;
    const uint32_t low = (uint32_t)now, low_seen = (uint32_t)seen;
    const uint32_t presses = clear || FF_FOR(low) != (uint32_t)trigger ? 0
                             : lost || low >> 20 != low_seen >> 20  ? FF_COUNT(low)
                                                                    : FF_COUNT(low - low_seen);
    if (presses & 1) ff_toggle_on = !ff_toggle_on;
    if (ff_toggle_on && !was_on) ff_on_key = ff_key(), ff_on_chord = ff_chord();
    if (ff_toggle_on != was_on)
        hos_log("hid: fast-forward %s (toggle, key 0x%02x, chord 0x%llx%s)", ff_toggle_on ? "on" : "off", ff_on_key,
                (unsigned long long)ff_on_chord,
                ff_toggle_on ? "" : clear || changed ? ", cleared" : lost ? ", cleared: the window lost the focus" : "");
    return ff_toggle_on;
}

/* Fast-forward trigger/key state (#2800). Defined here, after pads_in_background(), so it can share the same
   background-pad gate as read_input() and motion_counts() without a forward declaration.
   The Fast-forward keybind: its key (ff_key) and its chord (ff_chord), either; bound, with the Fast-forward toggle row
   on: ff_toggle's latch.
   Returns 1 while the keybind's key or whole chord is held (or, with the toggle, while the latch is on), the menu/mods
   are not holding input, and the input counts in the current window-focus state. */
int hos_fast_forward_held(void) {
    const int vk = ff_key(), toggled = ff_toggle_trigger();
    const uint64_t chord = ff_chord();
    /* (the toggle: the latch, stepped by the trigger's presses as they came; a key alone only while the Keyboard row
       gives the game the keyboard) */
    if (toggled) return ff_toggle(toggled, hos_input_held() || (!chord && !keyboard_counts(vk)));
    ff_toggle(0, 1);   /* (no toggle, or cheats off: off, its presses dropped) */
    /* Suppress fast-forward while the menu or a mod owns input (replaces the
       pre-mod-api rx_option(1, 0) check), and while Enable cheats is off. */
    if ((!vk && !chord) || hos_input_held() || !ff_cheats_on()) return 0;
    const int front = game_in_front();
    /* A key is a keyboard shortcut, so it only counts while the game window is in
       front (avoid triggering fast-forward from another application). */
    if (vk && front && key(vk)) return 1;
    if (!chord) return 0;
    /* Controller triggers follow the same foreground / Controller-in-background
       gate as read_input(); otherwise pad_raw_now retains stale bits from
       before the window lost focus. */
    if (!front && !pads_in_background(getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING))
        return 0;
    /* Load pad_after_menu atomically: read_input() updates it on the input
       thread while this runs on the game thread, and no lock guards it
       (pad_bind_lock was removed in #3108), so a plain read would be a data race. */
    const uint64_t after_menu = __atomic_load_n(&pad_after_menu, __ATOMIC_RELAXED);
    const uint64_t raw = (uint64_t)(uint32_t)pad_raw_now & ~(after_menu | hud_pad_mask());
    return (raw & chord) == chord;
}

/* Effective fast-forward speed multiplier in percent (100 = normal, 150..400 while held or toggled on). */
int hos_fast_forward_percent(void) {
    if (!hos_fast_forward_held()) return 100;
    const int pct = HOS_SETTING(fast_forward_speed, 200);
    return pct >= 150 && pct <= 400 ? pct : 200;
}

/* (longshot) Whether a pad's motion counts: when its buttons do, with the game's window in front, or behind another
   window when the player asked for the pads there. Otherwise GetSixAxisSensorStates hands out the pad at rest, so a
   gyro moved while the player is in another window does not turn the camera. host/tests/input/motion_background.cpp */
static int motion_counts(int front, const char *env, int menu) {
    return front || pads_in_background(env, menu);
}

int hos_gyro_aim_input_counts(void) {
    return !hos_input_held() && !hos_input_movie_active() &&
           motion_counts(game_in_front(), getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING);
}

#ifndef VK_XBUTTON1
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#endif
/* A mouse button counts from a press made while the mouse is captured, and one held when the capture began only after it
   was let go (the click that captures never reaches the game). Once it counts it does until it is let go, as a key
   does, also when the capture ends meanwhile: one of the game's menus taking the mouse (game-core's menus.rs). The
   ocarina's song sheet is one, shown while ZL is held: dropped as the capture ended, the right button (ZL) that opened
   it closed it again at once. A press made while the mouse is free is that menu's click, never the game's. menu: one
   of the game's menus has the mouse (host/display.c hos_mouse_in_game_menu; Windows). Its left, right and middle
   buttons are that menu's clicks there; the side buttons are no menu's, so they stay their controls' as a key does
   (Mouse 4 on A must confirm in the text box's choices) */
static int mouse_vk_slot(int vk) {
    return vk == VK_LBUTTON ? 0 : vk == VK_RBUTTON ? 1 : vk == VK_MBUTTON ? 2 : vk == VK_XBUTTON1 ? 3 : vk == VK_XBUTTON2 ? 4 : -1;
}
static int mouse_armed[5], mouse_counts[5];   /* (counts: down, from a press the game got) */
static uint32_t mouse_carried;   /* (the presses that counted on a Linux game screen as it closed: mouse_buttons_arm_screen) */
/* screen: one of the game's screens on Linux has the mouse let go, with no pointing of its own (host/posix/display_sdl.c
   hos_mouse_screen_buttons). There the window's own events alone say which presses are the game's (screen_down,
   HOS_MOUSE_* bits, each from its down to its up): a press it names counts from the first read that sees it, a button
   down it does not name (a click the UI took) never does, and the system's button state is not asked. A press held
   from play as the screen opens is named too, so it goes on counting till let go (the ocarina's song sheet, ZL held).
   held: the game's input is held (the Insert menu, a mod window with the focus): nothing counts, and a press made
   meanwhile never does, till let go and pressed again (screen_ok: the presses named since a read with the input free).
   Nothing is armed for the capture after: a button still down as the screen closes counts on only if it counted, and
   only while the window still names that same press (screen_down stays told for it after the screen, till its up), so
   one let go and pressed again on a mod window before the screen closed is never its control (mouse_carried).
   told: those names in its low bits, and shifted by 8 the buttons whose press the UI took, till the window's up: never
   armed nor counting meanwhile, as the system's state, read apart and later, may still show the press before (Linux) */
static void mouse_buttons_arm_screen(int captured, int menu, int screen, uint32_t told, int held) {   /* (once a read) */
    static const int vks[5] = {VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2};
    const uint32_t screen_down = told & 0x1Fu, ui_down = told >> 8 & 0x1Fu;
    static uint32_t screen_was, screen_ok;
    uint32_t counted = 0;
    for (int i = 0; i < 5; i++) {
        const uint32_t bit = 1u << i;
        if (screen) {
            if (!(screen_down & bit)) screen_ok &= ~bit;
            else if (!(screen_was & bit) && !held) screen_ok |= bit;   /* (named first with the input free: the game's) */
            mouse_counts[i] = !held && (screen_ok & bit) != 0;
            mouse_armed[i] = 0;
            if (mouse_counts[i]) counted |= bit;
            continue;
        }
        const int down = key(vks[i]), game = captured || (menu && i >= 3);   /* (game: the mouse's press is the game's) */
        if (ui_down & bit) {   /* (the UI's press: nobody's control, armed only once the window says it is let go) */
            mouse_carried &= ~bit, mouse_counts[i] = mouse_armed[i] = 0;
            continue;
        }
        if (mouse_carried & bit) {   /* (the screen's press, carried past it while the window names it: on till its up) */
            if (screen_down & bit) {
                mouse_counts[i] = down, mouse_armed[i] = 0;
                continue;
            }
            mouse_carried &= ~bit, mouse_counts[i] = 0;   /* (its up came: a button down now is a later press) */
        }
        mouse_armed[i] = game && (mouse_armed[i] || !down || mouse_counts[i]);   /* (a press that counts: still armed) */
        mouse_counts[i] = down && (game ? mouse_armed[i] : mouse_counts[i]);
    }
    screen_was = screen ? screen_down : 0;
    if (!screen) screen_ok = 0;
    else mouse_carried = counted;
}
static void mouse_buttons_arm(int captured, int menu) { mouse_buttons_arm_screen(captured, menu, 0, 0, 0); }
/* The pause reorder chord reserves Space even for the HUD shortcut, which normally owns its bindings. */
static int pause_space_reserved;
/* whether a control's key is down: a key always (kmap_down: not Enter with Alt), a mouse button only with mouse (after
   mouse_buttons_arm, when it counts) */
static int bound_down(int i, int mouse) {
    for (int k = 0; k < 2; k++) {
        const int vk = sampled_key(i, k);
        if (vk <= 0) continue;
        if (vk == 0x20 && pause_space_reserved) continue;
        if (i != HOS_KEY_TOGGLE_HUD &&
            (oc_consumed_keys[vk] || vk == sampled_key(HOS_KEY_TOGGLE_HUD, 0) || vk == sampled_key(HOS_KEY_TOGGLE_HUD, 1)))
            continue;
        if (i < HOS_SW_N && act_taken_keys[vk]) continue;   /* (an In play control's press) */
        const int m = mouse_vk_slot(vk);
        if (m >= 0 ? mouse && mouse_counts[m] : kmap_down(vk, key)) return 1;
    }
    return 0;
}

static uint64_t flight_input;
static uint64_t free_camera_axes;
static int free_camera_height;
static int move_stick_held;   /* (the left stick pushed as the game got it: hos_move_stick_held) */
static int sprint_now;   /* (Sprint as read_input last read it, SPRINT_KEY | SPRINT_PAD | SPRINT_L3) */
enum { SPRINT_KEY = 1, SPRINT_PAD = 2, SPRINT_L3 = 4 };   /* (L3: the gamepad input held is the left stick's press) */

/* Sprint's gamepad input held at the last read of the pads (pad_raw_now): SPRINT_PAD, and SPRINT_L3 when it is the left
   stick's press. (Not an input the HUD shortcut
   has: the shortcut owns its inputs, as in bound_pad_buttons) */
static int pad_sprint_down(void) {
    int down = 0;
    const uint64_t raw = (uint64_t)(uint32_t)pad_raw_now & ~(pad_after_menu | hud_pad_mask());
    for (int k = 0; k < 2; k++) {
        const int p = sampled_pad(HOS_KEY_SPRINT, k);
        if (p >= 0 && p < HOS_PAD_N && (raw >> p & 1)) down |= SPRINT_PAD | (p == HOS_PAD_LSTICK ? SPRINT_L3 : 0);
    }
    return down;
}

/* Sprint itself is the sprint-walk system mod's (game/mods/sprint-walk): it sets the game's dash input in Link's flags (the run after a roll) while Sprint
   runs, and never touches A. npad_states hands it Sprint's input each read; it hands back the buttons, with LS while a
   press of the left stick that is not Sprint's (a conversation's, which hides the text box) is held. */
enum { SPRINT_BLOCKED = 1, SPRINT_AWAY = 2, SPRINT_PAUSE = 4 };   /* (its blocked: game/game.h hos_sprint_input's) */

uint64_t hos_flight_input(void) {
    return __atomic_load_n(&flight_input, __ATOMIC_RELAXED);
}

/* The left stick as the game got it is pushed (the Debug tab's Movement speed scales Link only while the player steers him: not a
   scene's walk) */
int hos_move_stick_held(void) { return __atomic_load_n(&move_stick_held, __ATOMIC_RELAXED); }

uint64_t hos_free_camera_input(int *height) {
    *height = __atomic_load_n(&free_camera_height, __ATOMIC_RELAXED);
    return __atomic_load_n(&free_camera_axes, __ATOMIC_RELAXED);
}

/* (the cheats system mod's settings, game/game.h by key: No-clip flight 0 or 1, -1 while the Debug tools are off and its
   row is not there; the Free camera) */
static int flight_mode(void) {
    return game_setting_get("debug_tools") ? game_setting_get("no-clip_flight") != 0 : -1;
}
static int free_camera_on(void) {
    return game_setting_get("debug_tools") && game_setting_get("free_camera");
}

/* Two presses of Jump (X, or B with the game's Swap Jump Controls on: game_jump_button) within 300 ms take off or
   land, only while the player turned Double-tap to fly on: Enable cheats alone must not arm it (a double press in play
   is easy to make by accident). Nor while the game waits for notes (the ocarina's notes and its Cancel are its own),
   nor with a game menu up (game_flight_shortcut_ready). mode: flight_mode(). Returns whether Link flies, however the
   flight was switched on */

static int flight_jump_shortcut(uint64_t *buttons, int mode, int menu_open, int free_camera) {
    static int64_t first_press;
    static int held, consume_jump;
    int hos_popout_focused(void);   /* (beside a pop-out window the controller plays on) */
    if (mode < 0 || !game_setting_get("double-tap_to_fly") || menu_open || free_camera || game_note_wait() ||
        !game_flight_shortcut_ready() || !(game_in_front() || hos_popout_focused())) {
        first_press = 0;
        held = 1;
        consume_jump = 0;
        return mode > 0;
    }
    /* (asked only with the shortcut armed and Link in play) */
    const uint64_t jump = game_jump_button();
    const int down = !!(*buttons & jump);
    if (down && !held) {
        const int64_t now = hos_now_ns();
        if (first_press && now - first_press <= 300000000) {
            mode = !mode;
            game_setting_set("no-clip_flight", mode);   /* (made at the game's next frame, as the menu's change) */
            hos_log("hid: double-tap of Jump: no-clip flight %s", mode ? "on" : "off");
            first_press = 0;
            consume_jump = mode == 0;
        } else {
            first_press = now;
        }
    } else if (!down) {
        consume_jump = 0;
    }
    held = down;
    if (consume_jump) *buttons &= ~jump;
    return mode > 0;
}

/* The flight's climb: Jump (X, or B with the game's Swap Jump Controls on) or R, taken from what the game is given */
static uint64_t flight_climb(void) {
    return game_jump_button() | (1ULL << B_R);
}

/* Whether the flight takes its buttons and the left stick this read: flying with neither menu up (the Insert menu's or
   the game's: its Back, B with the swap on, its page turns on L and R and its stick are the menu's) and no wait for the
   ocarina's notes (its notes and its Cancel are the ocarina's) */
static int flight_takes_input(int flying, int menu_open) {
    return flying && !menu_open && !game_note_wait() && !game_menu_screen_up();
}

/* Menu, capture, focus and rebinding can all hand back an already-held shortcut. Wait for release before toggling. */
static void hud_shortcut(int readable, int mouse) {
    static LONG last_generation;
    static int armed;
    if (!readable) {
        armed = 0;
        return;
    }
    binds_fresh();   /* (a rebind moves the generation here, before it is read) */
    const LONG generation = __atomic_load_n(&hud_bind_generation, __ATOMIC_ACQUIRE);
    int pad_down = 0;
    if (pad_raw_game) pad_down = (pad_raw_game & hud_pad_mask()) != 0;
    const int down = pad_down || bound_down(HOS_KEY_TOGGLE_HUD, mouse);
    if (down && armed && generation == last_generation) {
        hos_gameplay_hud_toggle();
    }
    armed = !down;
    last_generation = generation;
}

/* (the ocarina's note layer, rebuilt every read_input(): the note rows' held state, then their inputs marked consumed) */
static void oc_notes(void) {
    binds_fresh();
    /* (the wait the game's ocarina sites left, game/game.h: a wait nobody ticks is not a wait, so an action a pause
       cancelled does not keep eating the shared keys; the game side ends it and logs the change) */
    const int wait = game_note_wait_poll();
    memset(oc_consumed_keys, 0, sizeof oc_consumed_keys);
    oc_consumed_pads = oc_replaced_sw = 0;
    uint64_t bits = 0, pad_bits = 0;
    if (wait != 1) {
        hos_oc_note_bits = hos_oc_note_pad_bits = 0;
        oc_latched_in = 0, oc_waited = 0;
        return;
    }
    /* (the last read's latches, hold_toggle_apply: at the wait's first read those it began with, then those still held) */
    oc_latched_in = oc_waited ? oc_latched_in & toggles.latched : toggles.latched;
    oc_waited = 1;
    /* (a row's pad input may be a way of the right stick, HOS_PAD_RS_*: only the note rows take one, binds pad_takes) */
    const uint64_t raw = pad_raw_now & ~(pad_after_menu | hud_pad_mask());
    for (int i = 0; i < 5; i++) {
        const int row = HOS_KEY_OC_NOTE_L + i;
        int pad = 0;
        for (int k = 0; k < 2 && !pad; k++)
            if (sampled_pad(row, k) >= 0 && (raw >> sampled_pad(row, k) & 1)) pad = 1;
        if (pad || bound_down(row, 0)) bits |= 1ULL << i;
        if (pad) pad_bits |= 1ULL << i;
    }
    /* (a row's column replaces its note's Switch button in that column alone, in every wait, the song lesson's too: a pad
       input set takes the button's pad inputs, a key set its keys, the mouse's buttons among them; the other column's
       inputs of the button play its note on, oc_pad_word) */
    static const int note_sw[5] = {HOS_SW_L, HOS_SW_R, HOS_SW_A, HOS_SW_Y, HOS_SW_X};
    for (int i = 0; i < 5; i++) {
        const int row = HOS_KEY_OC_NOTE_L + i;
        const int pads = sampled_pad(row, 0) >= 0 || sampled_pad(row, 1) >= 0;
        const int keys = sampled_key(row, 0) > 0 || sampled_key(row, 1) > 0;
        if (pads || keys) oc_replaced_sw |= 1ULL << note_sw[i];
        for (int k = 0; k < 2; k++) {
            if (sampled_pad(row, k) >= 0) oc_consumed_pads |= 1ULL << sampled_pad(row, k);
            const int vk = sampled_key(row, k);
            if (vk > 0 && mouse_vk_slot(vk) < 0) oc_consumed_keys[vk] = 1;
            const int sw_pad = sampled_pad(note_sw[i], k), sw_vk = sampled_key(note_sw[i], k);
            if (pads && sw_pad >= 0) oc_consumed_pads |= 1ULL << sw_pad;
            if (keys && sw_vk > 0) oc_consumed_keys[sw_vk] = 1;
        }
    }
    hos_oc_note_bits = bits, hos_oc_note_pad_bits = pad_bits;
}

/* (longshot) How the ocarina's songs are played (game/game.h game_ocarina_notes): the five note buttons of the word the game
   reads, and during a wait for the note buttons whether the game listens on the microphone (host/nn_audio_in.c). The
   controller's, the keyboard's, Longshot's note controls and a mod's presses all reach the game as these five */
int hos_mic_listening(void);   /* (host/nn_audio_in.c) */
static void oc_track(uint64_t word) {
    static const uint64_t notes = 1ULL << HOS_SW_L | 1ULL << HOS_SW_R | 1ULL << HOS_SW_A | 1ULL << HOS_SW_Y | 1ULL << HOS_SW_X;
    game_ocarina_notes(word & notes, game_note_wait() == 1 && hos_mic_listening());
}

/* (npad_states writes the game's one merged word: during a button wait its five note buttons are the note controls) */
static uint64_t oc_pad_word(uint64_t buttons) {
    if (game_note_wait() != 1) return buttons;
    /* (no notes where read_input gives the game no player input either: menu open, background unless the pads count
       there, and then the pads' notes alone, not the keyboard's; the pads' inputs still held after the menu are left
       out in oc_notes) */
    if (hos_input_held()) return buttons;
    /* (an exclusive source's word as it gave it: the control bridge's or HOS_INPUT_EXCLUSIVE's script, read_input keeping
       the player's devices out; the bridge's read skips oc_notes, so its note bits would be the last read's) */
    if (sprint_excluded) return buttons;
    const int front = game_in_front();
    if (!front && !pads_in_background(getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING)) return buttons;
    const uint64_t notes = front ? hos_oc_note_bits : hos_oc_note_pad_bits;
    static const uint64_t note_to[5] = {1ULL << HOS_SW_L, 1ULL << HOS_SW_R, 1ULL << HOS_SW_A,
                                        1ULL << HOS_SW_Y, 1ULL << HOS_SW_X};
    /* (the Switch buttons' inputs a row replaces never reached buttons: oc_notes marked them consumed, so the rows' notes
       go over the rest. A Toggle latched on such a button before the wait, which the toggles put back after, plays no
       note: it was no press of the note) */
    uint64_t w = buttons & ~(oc_latched_in & oc_replaced_sw);
    for (int i = 0; i < 5; i++)
        if (notes & (1ULL << i)) w |= note_to[i];
    return w;
}

/* (longshot #1084) The pads' right stick as read_input took it in (0: none, or the pads not read): aim_invert turns an
   axis only while the game is given just that, never a scripted, bridge, mouse or key tilt that went past it */
static int32_t pad_aim[2];

/* The pads' stick ps into stick (stick_max), their right stick kept in pad_aim */
static void pads_stick_in(int32_t stick[4], const int32_t ps[4]) {
    pad_aim[0] = ps[2], pad_aim[1] = ps[3];
    stick_max(stick, ps);
}

/* (longshot #1084) Invert aiming: while the game is given ZR (held, or kept by the Controls page's Toggle: buttons is
   after hold_toggle_apply) with an aiming item on it (the slingshot or bow, the hookshot or longshot), the pads' right
   stick's axis goes as its row says: Same as camera (0) keeps the pad threads' Invert camera flip, Off (1) and On (2)
   give it as they say, so it is flipped once more where they differ. Only an axis still the pads' (pad_aim): a mouse or
   key tilt that went past theirs is left as it is */
static void aim_invert(uint64_t buttons, int32_t stick[4]) {
    const int aim_x = HOS_SETTING(invert_aim_x, 0), aim_y = HOS_SETTING(invert_aim_y, 0);
    int zr_item = RENHDRUM_ITEM_NONE;
    if (!(aim_x || aim_y) || !(buttons >> B_ZR & 1) || !game_trigger_state(&zr_item, NULL, NULL) ||
        (zr_item != RENHDRUM_ITEM_BOW && zr_item != RENHDRUM_ITEM_AIM_TOOL))
        return;
    const int flip[2] = {aim_x && (aim_x == 2) != (HOS_SETTING(invert_camera_x, 0) != 0),
                         aim_y && (aim_y == 2) != (HOS_SETTING(invert_camera_y, 0) != 0)};
    for (int i = 0; i < 2; i++)
        if (flip[i] && pad_aim[i] && stick[2 + i] == pad_aim[i]) stick[2 + i] = -stick[2 + i];
}

/* (longshot) Walking on the keyboard: the sprint-walk system mod's (game/game.h game_walk_read, game_walk_stick). The
   movement keys push the left stick to its edge, or, while Link walks (the Walk control's key held, or toggled with the
   Controls tab's Walk mode on Toggle), to the Walk speed row's share of the way. Only the movement keys: the camera keys,
   the mouse, the controllers and scripted input keep their tilt. The host reads the key (readable 0 while the keys are
   not the game's: the menu open, the window behind another one) and hands it over; the mod decides */
/* (longshot) The In play controls (HOS_KEY_ACT_*, game_core::in_play): their inputs, the gamepads' (`raw`, 1 << HOS_PAD_*)
   or the keyboard's, given to the game side, which says what each press is while Link is in play. The buttons they press
   go in act_pressed, put in the game's word past the toggles (npad_states), so a button's Toggle never latches one.
   Returns the pads' inputs taken; the keys taken are in act_taken_keys. None bound: nothing is asked */
static uint64_t act_step(int keys, uint64_t raw) {
    GameInPlayInput in[2 * (HOS_KEY_N - HOS_KEY_ACT_JUMP)];
    int n = 0;
    for (int i = HOS_KEY_ACT_JUMP; i < HOS_KEY_N; i++)
        for (int k = 0; k < 2; k++) {
            const int id = keys ? sampled_key(i, k) : sampled_pad(i, k);
            if (keys ? id <= 0 : id < 0 || id >= HOS_PAD_N) continue;
            int at = 0;
            while (at < n && in[at].id != (uint32_t)id) at++;
            if (at == n) {
                const int hud = id == sampled_key(HOS_KEY_TOGGLE_HUD, 0) || id == sampled_key(HOS_KEY_TOGGLE_HUD, 1);
                in[n].id = (uint32_t)id, in[n].rows = 0;
                in[n++].down = keys ? !hud && !(id == 0x20 && pause_space_reserved) && kmap_down(id, key) : raw >> id & 1;
            }
            in[at].rows |= 1u << (i - HOS_KEY_ACT_JUMP);
        }
    unsigned char was[sizeof act_taken_keys];
    if (keys) memcpy(was, act_taken_keys, sizeof was), memset(act_taken_keys, 0, sizeof act_taken_keys);
    if (!n) return 0;
    uint32_t taken = 0;
    /* (a read left out, the window behind another one, the menu open or none bound: what was down then may have been let
       go and pressed again since, so each input still down is a press of its own) */
    static unsigned asked_at[2];
    if (act_reads - asked_at[keys] > 1) game_in_play_input(keys, NULL, 0, &taken);
    asked_at[keys] = act_reads;
    act_pressed |= game_in_play_input(keys, in, n, &taken);
    uint64_t pads = 0;
    for (int i = 0; i < n; i++)
        if (taken >> i & 1) {
            if (keys) {
                act_taken_keys[in[i].id] = 1;
                if (!was[in[i].id]) player_used();   /* (as it goes down: held, it kept the menus' cursor hidden, #1253) */
            }
            else pads |= 1ULL << in[i].id;
        }
    return pads;
}

/* (longshot) The pads read for the game: into *buttons and stick, but not while the Insert menu or a mod's window has
   them, as the keyboard (key()). After it closes each input it had waits until it is let go (the press that closed it
   never reaches the game); the others and the sticks count again at once, so one input that stays down (a worn trigger, a
   second pad) no longer keeps the rest from the game. Returns the buttons read, ps their sticks */
static uint64_t pads_for_game(uint64_t *buttons, int32_t stick[4], int32_t ps[4], int *deck_builtin_input) {
    uint64_t pb = 0;
    pads_read(&pb, ps, deck_builtin_input);
    pad_raw_player_set((uint32_t)pad_raw_now, PAD_PLAYER_PADS);
    static int menu_was;
    const int menu = hos_input_held();
    uint64_t next_after = __atomic_load_n(&pad_after_menu, __ATOMIC_RELAXED);
    if (menu || menu_was) next_after |= (uint32_t)pad_raw_now;   /* (the first read after the close too) */
    else next_after &= (uint32_t)pad_raw_now;
    /* Publish pad_after_menu atomically so readers on other threads, such as
       hos_fast_forward_held(), can inspect it without a data race (no lock
       guards it since #3108 removed pad_bind_lock). */
    __atomic_store_n(&pad_after_menu, next_after, __ATOMIC_RELAXED);
    menu_was = menu;
    if (!menu) {
        const uint64_t left_out = next_after | act_step(0, pad_raw_game & ~(next_after | hud_pad_mask()));
        *buttons |= left_out ? bound_pad_buttons(pad_raw_game & ~left_out) : pb;
        pads_stick_in(stick, ps);   /* (the axes the pads win: Invert aiming's, once the toggles are applied; a scripted or
                                       bridge tilt already in stick stays as it is) */
        sprint_now = pad_sprint_down();
    }
    return pb;
}

/* *taps: the host's own presses (hos_hid_tap), apart from the rest */
static void read_input(uint64_t *buttons, uint64_t *taps, int32_t stick[4], int *reorder) {
    static int pause_chord_held;
    *buttons = *taps = 0;
    *reorder = 0;
    memset(stick, 0, 4 * sizeof *stick);
    item_row_live = item_mouse_live = 0;   /* (set below, where the player's mouse and keys are the game's) */
    sprint_now = 0;
    act_pressed = 0;
    act_reads++;
    sprint_excluded = 0;
    input_in_front = 0;
    input_source = HS_SOURCE_NONE;
    pad_raw_player_set(0, PAD_PLAYER_NONE);   /* (set again below where the pads are the game's) */
    pad_aim[0] = pad_aim[1] = 0;
    scripted_input(buttons, taps, stick);
    input_snapshot_active = 0;
    binds_load();
    input_snapshot_active = 1;   /* (this read, and the report after it, keep this copy) */
    sprint_frame = binds.sprint != 0;   /* (the row and its Toggle, taken with the bindings they go with) */
    sprint_toggle_frame = binds.sprint_toggle != 0;
    void hos_mouse_native_stick(int held);
    /* (longshot) HOS_CONTROL: the control bridge's presses (host/control.c); one that asked to be exclusive keeps the
       player's devices out while it lasts */
    const int control_exclusive = hos_control_input(buttons, stick);
    if (control_exclusive) {
        sprint_excluded = 1;
        input_source = HS_SOURCE_BRIDGE;
        hud_shortcut(0, 0);
        memset(mouse_counts, 0, sizeof mouse_counts);   /* (the player's mouse is not read in this one: no press counts, and the click that brings it back is nobody's) */
        memset(mouse_armed, 0, sizeof mouse_armed);
        mouse_carried = 0;
        oc_consumed_pads = 0;   /* (no notes read in this one: the right stick the camera's again, pads_read) */
        goto done;
    }
    oc_notes();   /* (marks the note rows' inputs consumed before the pads and keys below are read) */
    /* A scripted run (a test) takes no input from the player's devices until 5 s after its last press (a variable
       left set in a shell no longer leaves the game without controls), and otherwise the pads count only
       while the game's window is in front, like the keyboard: XInput is global, so a test run in the background
       used to follow the player's pad (and pressed things in its own menus). */
    /* (longshot) The player's devices count during a script too (the user plays along in test runs):
       the presses add to theirs. HOS_INPUT_EXCLUSIVE=1: the script alone until 5 s after its last press */
    static int exclusive = -1;
    if (exclusive < 0) exclusive = env_on("HOS_INPUT_EXCLUSIVE");
    if (exclusive && npresses > 0 && script_elapsed_ms(hos_now_ns()) < script_end_ms + 5000) {
        sprint_excluded = 1;
        input_source = HS_SOURCE_SCRIPT;
        hud_shortcut(0, 0);
        memset(mouse_counts, 0, sizeof mouse_counts);
        memset(mouse_armed, 0, sizeof mouse_armed);
        mouse_carried = 0;
        goto done;
    }
    /* (longshot) A scripted press (HOS_INPUT_SCRIPT, HOS_INPUT_LIVE) and the control bridge's are the test's
       own: scripted_input() and hos_control_input() put them in above, so they count with the game's window behind
       another one, and a test run can drive the game on one monitor while the player works in the front window.
       HOS_INPUT_SCRIPT_BACKGROUND=1 used to skip the gate below, which let only the player's devices through: the
       keyboard (GetAsyncKeyState, whatever window is in front) and the mouse, so typing in another window reached the
       test run. The gate now holds with it set; it is only said in the log. */
    static int scripted_background = -1;
    if (scripted_background < 0) {
        scripted_background = env_on("HOS_INPUT_SCRIPT_BACKGROUND");
        if (scripted_background)
            hos_log("hid: HOS_INPUT_SCRIPT_BACKGROUND is no longer needed: scripted and control-bridge presses count with "
                    "the game's window behind another one, and the player's keyboard and mouse stay out");
    }
    int hos_popout_focused(void);
    input_in_front = game_in_front();
    if (!input_in_front) {   /* (the pads alone, when the player asked for them behind other windows) */
        static const char *env;
        static int looked;
        if (!looked) looked = 1, env = getenv("HOS_INPUT_BACKGROUND");
        if (pads_in_background(env, PADS_IN_BACKGROUND_SETTING)) {
            int32_t ps[4] = {0};
            input_source = HS_SOURCE_BEHIND;
            pads_for_game(buttons, stick, ps, NULL);
            *buttons |= pads_touch_buttons();
        }
        hud_shortcut(hos_popout_focused() && !hos_input_held(), 0);   /* (its controller input, beside a pop-out window) */
        memset(mouse_counts, 0, sizeof mouse_counts);   /* (behind: a held press stops counting; the click that brings the window back is nobody's) */
        memset(mouse_armed, 0, sizeof mouse_armed);
        mouse_carried = 0;
        game_walk_read(0, 0);   /* (behind: a toggled walk is kept) */
        goto done;
    }
    /* Record the held chord so playback can sample it after a skipped frame.
       Losing Ctrl or keyboard focus ends the chord, but only a physical Space
       release frees the binding and allows another pickup. */
    if (pause_space_reserved) {
        pause_space_reserved = (GetAsyncKeyState(0x20) & 0x8000) != 0;
        *reorder = pause_chord_held && pause_space_reserved && key(0x11) && game_pause_page_interactive();
    } else if (key(0x20) && key(0x11) && game_pause_page_interactive()) {
        pause_space_reserved = *reorder = 1;
    }
    int deck_builtin_input = 0;   /* (longshot) the Deck's built-in controls give gameplay input: its mouse must not */
    uint64_t down = 0;   /* (the pads' buttons and the bound keys down at this read) */
    input_source = HS_SOURCE_FRONT;   /* (longshot) in front: the pads read for the game just below, and the keys */
    {
        int32_t ps[4] = {0};
        down = pads_for_game(buttons, stick, ps, &deck_builtin_input);
        if (ps[0] > 12000 || ps[0] < -12000 || ps[1] > 12000 || ps[1] < -12000 || ps[2] > 12000 || ps[2] < -12000 ||
            ps[3] > 12000 || ps[3] < -12000)
            player_used();
    }
    act_step(1, 0);
    *buttons |= pads_touch_buttons();   /* (longshot) the touchpad's Map and Pause, from the pads' reading just above */
    for (int i = 0; i < HOS_SW_N; i++)
        if (bound_down(i, 0)) *buttons |= 1ULL << i, down |= 1ULL << i;
    /* (a button or a key counts as the player's input when it goes down, not at every read while it stays down: held, as
       ZL is for the ocarina's song sheet, it kept the game menus' cursor hidden, which the mouse shows by moving: Longshot
       #1253) */
    static uint64_t down_was;
    if (down & ~down_was) player_used();
    down_was = down;
    int32_t mouse[4] = {0};
    /* the mouse's motion: the camera itself (mouse_native.c) with the menu's Mouse camera on Native, else the right
       stick; also the stick while the game does not give the camera free control (a menu, a lock-on, the pause menu,
       other cameras: mouse_native.c) and while a button it takes the stick for is held: ZR (the bow's aim), L (the
       item wheel) or R, where the mouse points as it does in As the stick */
    const int mode = HOS_SETTING(mouse_camera, 0);   /* (2: Off, the mouse never captured) */
    /* (longshot) The Deck's built-in controls expose a mouse as well as a pad, and Steam's Desktop layout drives it
       with their right stick too, so while those controls give gameplay input the mouse's motion must steer nothing:
       Native's camera hook is not asked for, and the stick path's motion is dropped below. The mouse is still taken
       in (mouse_stick) so its pointer stays held at the center and never flies across the window. */
    const int native = mode == 1 && !deck_builtin_input;
    int hos_mouse_native(void);
    void hos_mouse_native_free(int free);
    void hos_mouse_native_held(int zr, int wheel);
    /* (ZR, the aim, is not among them: the aiming camera takes the mouse's motion itself, game_core::camera::mouse's
       nodes. The mouse's buttons are bound only after the capture below: the last read's count too, so R on a mouse
       button still gives the camera back to the game) */
    const uint64_t game_stick = (1ULL << B_L) | (1ULL << B_R);
    static uint64_t last_buttons;
    int captured = 0, as_stick = mode == 0 || deck_builtin_input;
    if (native) {
        mouse_setup();
        mouse_sens_keys();
        /* (a button held by the hold-to-toggle counts as held: ZR's aim and L's wheel too) */
        const uint64_t held = *buttons | *taps | toggles.latched | last_buttons;
        hos_mouse_native_free(!(held & game_stick));
        hos_mouse_native_held((int)(held >> B_ZR & 1), (int)(held >> B_L & 1));
        captured = hos_mouse_native();
        if (captured < 0) captured = 0, as_stick = 1;
    }
    if (as_stick) {
        captured = mouse_stick(&mouse[2], &mouse[3], (int)((*buttons | *taps | toggles.latched) >> B_L & 1));
        if (deck_builtin_input) mouse[2] = mouse[3] = 0;   /* (taken for the pointer's sake, never the camera's) */
        int hos_mouse_item_choice(void);
        if (hos_mouse_item_choice()) mouse[2] = mouse[3] = 0;   /* (the item carousel: the motion steps it, never holds the stick) */
        if (captured) stick_max(stick, mouse);
    }
    /* (the side buttons in the game's menus; not with Mouse camera Off, where no button of the mouse is a control) */
    int hos_mouse_in_game_menu(void);   /* display.c */
    const int menu_mouse = mode != 2 && hos_mouse_in_game_menu();
    /* (the Deck's built-in controls put gameplay actions on the mouse's buttons as well: in its desktop layout R2 is
       a left click and L2 a right one, and the pad's own buttons already carry those actions, so the mouse interface
       must not fire them too. Menus keep their pointer and clicks. Arm every read, so a button held while this
       applies is let go before counting again: a press that counted is forgotten too, which a key never has to be.) */
    if (deck_builtin_input) memset(mouse_counts, 0, sizeof mouse_counts);
    /* (a game screen on Linux with the mouse let go: its buttons its controls outside the UI's windows; not with Mouse
       camera Off, nor the Deck's built-in controls, as above) */
    int hos_mouse_screen_buttons(uint32_t *down);   /* display.c, host/posix/display_sdl.c */
    uint32_t screen_down = 0;   /* (asked after the screen too: a press carried past it, mouse_carried; the UI's presses) */
    const int screen = hos_mouse_screen_buttons(&screen_down) && mode != 2 && !deck_builtin_input;
    if (mode == 2 || deck_builtin_input) screen_down = 0;
    if (screen || screen_down || mouse_carried)
        mouse_buttons_arm_screen(captured && !deck_builtin_input, menu_mouse, screen, screen_down, hos_input_held());
    else mouse_buttons_arm(captured && !deck_builtin_input, menu_mouse);
    hud_shortcut(!hos_input_held(), 1);   /* (as for the other controls: the held presses decide, mouse_counts) */
    for (int i = 0; i < HOS_SW_N; i++)   /* (captured or not: a press held as the capture ended still counts) */
        if (bound_down(i, 1)) *buttons |= 1ULL << i;
    last_buttons = *buttons;   /* (the mouse's bound buttons included: the next read's native camera gate) */
    /* (the item carousel: the motion only from a mouse captured here, not the Deck's own or one a mod holds) */
    int hos_mouse_item_choice(void);
    item_row_live = !hos_input_held() && hos_mouse_item_choice();
    int hos_mouse_captured_now(void);   /* display.c: now, not at mouse_stick's last tick: Esc lets it go between two */
    item_mouse_live = as_stick && captured && hos_mouse_captured_now() && !deck_builtin_input && !hos_pointer_held();
    if (bound_down(HOS_KEY_SPRINT, 1)) sprint_now |= SPRINT_KEY, player_used();
    /* (the left stick's and the camera's keys: WASD and the arrows or IJKL by default; the movement keys tilt the stick
       less while Link walks: game_walk_read) */
    const int walk = game_walk_read(bound_down(HOS_KEY_WALK, 1), !hos_input_held());
    int32_t move[2];
    game_walk_stick(bound_down(HOS_KEY_MOVE_RIGHT, 1) - bound_down(HOS_KEY_MOVE_LEFT, 1),
                    bound_down(HOS_KEY_MOVE_UP, 1) - bound_down(HOS_KEY_MOVE_DOWN, 1), walk, move);
    const int cx = bound_down(HOS_KEY_CAM_RIGHT, 1) - bound_down(HOS_KEY_CAM_LEFT, 1),
              cy = bound_down(HOS_KEY_CAM_UP, 1) - bound_down(HOS_KEY_CAM_DOWN, 1);
    const int32_t keys[4] = {move[0], move[1], cx * 32767, cy * 32767};
    stick_max(stick, keys);
    if (keys[0] || keys[1] || keys[2] || keys[3]) player_used();
done:
    pause_chord_held = *reorder;
    /* (longshot, mouse_native.c) the keys and the pads are the right stick too: while they turn the camera, its angles are
       the native mouse's new start, so the two do not undo each other. On every way out, behind another window too: there
       the pads alone (Controller in background) turned it, and the native camera put its angles back each frame, so the
       stick only wiggled it (Longshot #3334). The stick as the game will be given it: one a mod's transform holds at rest
       (input.pad.transform, both factors 0) turns nothing, so it leaves the mouse its camera */
    int32_t given_stick[4] = {stick[0], stick[1], stick[2], stick[3]};
    hos_pad_transform_sticks(given_stick);
    hos_mouse_native_stick(given_stick[2] != 0 || given_stick[3] != 0);
    return;   /* (the report still needs this snapshot for oc_pad_word) */
}

static void vibration_send(uint64_t handle, uint64_t value);
volatile int64_t hos_hid_last_read;
volatile uint64_t hos_hid_buttons;   /* (the player's buttons at the last read, before the taps and toggles: cheats.c) */
/* (the word the game was last given, HidNpadButton bits: the player's, the taps (the menus' mouse, a mod's presses), the
   toggles, the mods' controller and a recording all in, as the game reads it; host_sys::input::buttons_given) */
volatile uint64_t hos_hid_given;

/* GetNpadStates(State* out, int count, unsigned int const& npadId): the latest state first */
static void npad_states(Ctx *c) {
    uint64_t out = ARG(0);
    /* (longshot) at most the 16 states a console keeps, all in guest memory: a count from the game's arguments wrote
       0x28 bytes a state past any buffer, and past the guest window */
    int count = (int)ARG(1) < 0 ? 0 : (int)ARG(1) > 16 ? 16 : (int)ARG(1);
    if (!hos_guest_range(out, (uint64_t)count * STATE_SIZE) || !hos_guest_range(ARG(2), 4)) {
        RET(0);
        return;
    }
    uint32_t id = G32(ARG(2));
    uint64_t buttons = 0, taps = 0;
    int32_t stick[4] = {0};
    int connected = id == NPAD_NO1;
    {
        static int64_t last_read;
        static uint32_t seen_ids[16];
        static int nseen;
        const int64_t now = hos_now_ns();
        if (connected && last_read && now - last_read > 2000000000LL)
            hos_log("hid: the game read no controller for %.1f s (lr %#llx)", (now - last_read) / 1e9,
                    (unsigned long long)c->x[30]);
        if (connected) last_read = hos_hid_last_read = now;
        void hos_prompts_live(void);   /* (longshot, prompts.c: a new face or new controls shown at once) */
        if (connected) hos_prompts_live();
        int known = 0;
        for (int i = 0; i < nseen; i++) known |= seen_ids[i] == id;
        if (!known && nseen < 16) {
            seen_ids[nseen++] = id;
            hos_log("hid: the game reads npad %#x (%s, lr %#llx)", id, connected ? "No.1" : "not connected",
                    (unsigned long long)c->x[30]);
        }
    }
    /* (longshot, issue 1113) HOS_INPUT_PLAY: a recording's read is the recording's alone (host/input_movie.c): none of the
       merge below runs, so neither the player's devices, the script, the bridge nor the toggles reach the game.
       HOS_INPUT_RECORD: a game frame has one pad, its first read's (its later reads are given the same: an input that
       changed between two reads of a frame reached the game's jobs or not as their race went) */
    int hos_input_movie_active(void);
    int hos_input_movie_begin(MoviePad *given);
    void hos_input_movie_end(const MoviePad *p);
    MoviePad given;
    /* Decide the source inside the handoff. A live read already merging when playback
       starts must publish before the first recorded read can touch the menu's edge history.
       Never hold the movie's own lock across game callbacks. */
    static SRWLOCK movie_read_lock = SRWLOCK_INIT;
    static uint64_t movie_word;
    static int movie_consume_left;
    static uint64_t stick_way[2];   /* live and recorded hysteresis are independent */
    if (connected) AcquireSRWLockExclusive(&movie_read_lock);
    const int movie = connected && hos_input_movie_active();
    const int played = movie ? hos_input_movie_begin(&given) : MOVIE_MERGE;
    uint64_t axes = 0, flight = 0;   /* (the free camera and flight cheats' inputs, taken from the sticks) */
    int height = 0, chord = 0;
    if (connected && played) {   /* (a recording given to the game, or a recorded frame's later read: the pads still read for
                                    the Insert menu (hos_pad_raw), not the game's input; behind other windows only as the
                                    player's Controller in background row lets them) */
        static const char *env;
        static int looked;
        if (!looked) looked = 1, env = getenv("HOS_INPUT_BACKGROUND");
        if (game_in_front() || pads_in_background(env, PADS_IN_BACKGROUND_SETTING)) {
            uint64_t menu_buttons = 0;
            int32_t menu_stick[4] = {0, 0, 0, 0};
            pads_read(&menu_buttons, menu_stick, NULL);
        }
        /* (longshot) the Hookshot's assist sees none of a replay's frames: what it had under way is forgotten at each
           frame given, and the first live read after them starts it again rather than read a held ZR's end as a let-go.
           Not at a frame's later reads (MOVIE_REPEAT_PAD), which a recording's are too: the assist goes on there */
        if (played == MOVIE_PLAY_PAD) {
            int hos_headset_hookshot(int pad, int pads, int source, int zr_held, int *fell);   /* (headset_pad.c) */
            int fell;
            (void)hos_headset_hookshot(0, 0, HS_SOURCE_NONE, 0, &fell);
            (void)game_hookshot_input(0, -1, 0, 0, 1);
        }
    }
    if (connected && !played) {
        read_input(&buttons, &taps, stick, &chord);
        const int sprint_enabled = sprint_frame;
        const int synthetic_sprint = buttons >> B_SPRINT & 1;
        buttons &= ~(1ULL << B_SPRINT);
        hos_hid_buttons = buttons | act_pressed;   /* (cheats.c: the cheats' button conditions) */
        stick_witness(buttons, stick);
        const int menu_open = hos_input_held();
        const int minimap = HOS_SETTING(minimap_button, 0);
        /* The shortcut owns Down before the latch. A tap must never become a latched hold. */
        const uint64_t enabled = hos_hold_toggles(game_settings()) &
                                 ~((1ULL << B_PLUS) | (1ULL << B_MINUS) | (minimap ? 1ULL << B_DOWN : 0));
        /* (the pads behind other windows as this read took them: read_input's record, not the row asked again; an
           exclusive source's read has none, so there the row as it is) */
        const int pads_behind = sprint_excluded ? pads_in_background(getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING)
                                                : input_source == HS_SOURCE_BEHIND;
        const int reset = InterlockedExchange(&toggle_reset, 0) || menu_open || (enabled && !(sprint_excluded ? game_in_front() : input_in_front) &&
                          !pads_behind);
        /* Pause/map must release shield/aim before the game's menu reads input. */
        const uint64_t pause = buttons & ~toggles.previous & ((1ULL << B_PLUS) | (1ULL << B_MINUS));
        /* A change of source cancels a pending Down even when background pads are enabled and the keyboard drops. */
        const int source = menu_open ? HS_SOURCE_NONE : input_source;   /* (read_input's record: each source its own) */
        buttons = game_minimap_input(buttons, minimap, HOS_SETTING(minimap, 0), source);
        buttons = hold_toggle_apply(&toggles, buttons, enabled, reset || pause) | taps;
        if (!menu_open) buttons |= act_pressed;   /* (the In play controls: act_step) */
        /* (the item carousel's presses, by the L and R the game is given: a Toggle's second press closes the row in this
           report, with no press in it. After the toggles, so none latches them) */
        const int item_row = item_row_live && (buttons & ((1ULL << B_L) | (1ULL << B_R))) != 0;
        buttons |= item_choice_buttons(item_row, item_row && item_mouse_live, hos_now_ns());
        aim_invert(buttons, stick);   /* (#1084: the ZR the game is given, a Toggle's latch and its release included) */
        const int free_camera = free_camera_on();
        const int flying = flight_jump_shortcut(&buttons, flight_mode(), menu_open, free_camera);
        /* (the free camera: L and R its height, the sticks its turn and move, with neither menu up: in the game's, its
           page turns on L and R and its stick are the menu's) */
        if (free_camera && !menu_open && !game_menu_screen_up()) {
            for (int i = 0; i < 4; i++) axes |= (uint64_t)(uint16_t)stick[i] << (16 * i);
            height = (int)(buttons >> B_R & 1) - (int)(buttons >> B_L & 1);
            memset(stick, 0, sizeof stick);
            buttons &= ~((1ULL << B_L) | (1ULL << B_R));
        } else if (!free_camera && flight_takes_input(flying, menu_open)) {   /* (the camera on: none of it the flight's) */
            const uint64_t climb = flight_climb();
            const int vertical = !!(buttons & climb) - (int)(buttons >> B_L & 1);
            flight = (uint16_t)stick[0] | (uint64_t)(uint16_t)stick[1] << 16 |
                     (uint64_t)(uint16_t)vertical << 32;
            stick[0] = stick[1] = 0;
            buttons &= ~(climb | (1ULL << B_L));
        }
        __atomic_store_n(&flight_input, flight, __ATOMIC_RELAXED);
        const int steered = abs(stick[0]) > 4096 || abs(stick[1]) > 4096;
        __atomic_store_n(&move_stick_held, steered, __ATOMIC_RELAXED);
        /* Sprint (the Controls page's line; the Controls tab's Sprint row on gives it Shift and the left stick's press):
           game/mods/sprint-walk, the game's dash input while Sprint's key or button is held, or from a press to the next with
           its Toggle (the Controls page, on by default). The Toggle's sprint is Link's state's to end, not the buttons'
           toggles': opening Insert or the game's pause and the focus lost hold it as it is (away), and only the row turned
           off or the bindings laid out again end it here. The row off (the default): its key and button do nothing */
        const int sprint_toggle = sprint_enabled && sprint_toggle_frame;
        const int sprint_front = sprint_excluded ? game_in_front() : input_in_front;
        /* (a toggled sprint ends when Sprint's control is reset) */
        static uint32_t sprint_resets;
        const int sprint_reset = binds.sprint_resets != sprint_resets;
        sprint_resets = binds.sprint_resets;
        /* (away: the player's input does not reach the game, Insert open or the focus lost with no pads behind other
           windows; a test run's own input, which keeps the player out, reaches it behind them) */
        const int sprint_away = menu_open || (!sprint_excluded && !sprint_front && !pads_behind);
        const int sprint_down = (sprint_enabled ? sprint_now : 0) | (sprint_enabled && synthetic_sprint ? SPRINT_KEY : 0);
        /* (the ocarina's note wait, as oc_notes left it this read: Sprint holds nothing there) */
        const int sprint_blocked = (menu_open || game_note_wait() == 1 || (sprint_excluded && !synthetic_sprint) ? SPRINT_BLOCKED : 0) |
                                   (sprint_toggle && sprint_away ? SPRINT_AWAY : 0) | (pause ? SPRINT_PAUSE : 0);
        buttons = hos_sprint_input(buttons, sprint_enabled, sprint_down & (SPRINT_KEY | SPRINT_PAD),
                                   (sprint_down & SPRINT_L3) && !(sprint_down & SPRINT_KEY), sprint_toggle, sprint_reset,
                                   sprint_blocked);
        __atomic_store_n(&free_camera_axes, axes, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_height, height, __ATOMIC_RELAXED);
        /* (longshot) the Hookshot's squeeze to fire and let go to cancel (game-core's triggers; both off by default) */
        _Static_assert(B_ZR == 9 && B_B == 1 && B_X == 2,
                       "longshot-game's triggers.rs ZR, game-core's controls.rs B and X");
        int hos_headset_hookshot(int pad, int pads, int source, int zr_held, int *fell);   /* (headset_pad.c) */
        /* (longshot) the pull: the deeper of a pad's R2 and the right VR controller's, where the player's pads reach the
           game (read_input read them: none of theirs with an exclusive source's word, or behind with them not counting);
           ZR falling as what could hold it changed (the input's source, a VR hand gone) is no let-go. The source as this
           read took it: read_input's own record (input_source), not the background rows asked again */
        int fell;
        const int r2 = hos_headset_hookshot(pads_r2_seen, pads_open_seen, input_source, (int)(buttons >> B_ZR & 1), &fell);
        buttons = game_hookshot_input(buttons, r2, HOS_SETTING(hookshot_deep_fire, 0),
                                      HOS_SETTING(hookshot_cancel, 0), menu_open || fell);
    }
    uint64_t hos_title_input(uint64_t buttons);   /* totk_title.c: the title menu's credits entries */
    if (connected && !played) buttons = hos_title_input(buttons);
    uint64_t hos_frame_step_buttons(uint64_t buttons);   /* nn_vi.c: the frame step of the wheel and quick menus */
    if (connected && !played) buttons = hos_frame_step_buttons(buttons);
    if (connected && !played && game_pause_page_interactive())
        page_arrows(stick, key(VK_UP), key(VK_DOWN), key(VK_LEFT), key(VK_RIGHT));
    /* (the mods' controller, host/pad_mods.c: the player's read recorded, then the mods' filters, consumed buttons and
       presses; with no mod using input, one relaxed load) */
    hos_pad_hook(connected, played, &buttons, stick);
    /* (no stick direction bits 16-23 in the state: the game's own controllers take bits 16-19 as the D-pad, so the left
       stick pushed forward, bit 17, held one and A pressed while running forward did not roll. They work out the
       sticks' directions from the axes themselves) */
    /* (what the game is given: recorded here, or the recording's; HOS_INPUT_RECORD / HOS_INPUT_PLAY) */
    uint64_t word = played ? 0 : oc_pad_word(buttons);   /* (while the game waits for a note button, the five are the controls: oc_notes) */
    const int reorder = played ? given.reorder : chord;
    if (played) {   /* (the frame's pad, with the cheats' inputs as it had them) */
        word = hos_pad_menu_played(given.bits, given.stick);
        pad_raw_player_set(word & 0xffff, PAD_PLAYER_GIVEN);   /* (the recording's buttons are the chords', each read) */
        memcpy(stick, given.stick, sizeof given.stick);
        __atomic_store_n(&flight_input, given.flight, __ATOMIC_RELAXED);
        __atomic_store_n(&move_stick_held, abs(stick[0]) > 4096 || abs(stick[1]) > 4096, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_axes, given.axes, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_height, given.height, __ATOMIC_RELAXED);
        /* (a replay's frame once: a frame's later read while recording would begin the roll's time again) */
        if (played == MOVIE_PLAY_PAD) game_in_play_play_rolls(given.rolls);
    } else if (movie) {
        const MoviePad pad = {word, {stick[0], stick[1], stick[2], stick[3]}, flight, axes, height, 0, reorder, game_in_play_rolls()};
        hos_input_movie_end(&pad);   /* (recording: the frame's pad) */
    }
    if (connected) {
        oc_track(word);   /* (the note buttons of the try, for the songs: game-core's ocarina) */
        int consume_left;
        if (played == MOVIE_REPEAT_PAD) {
            word = movie_word;
            consume_left = movie_consume_left;
        } else {
            /* Apply the Insert menu's stick thresholds to the actual pad, including movement keys and playback.
               Only the page receives this direction. The native controller never gets synthetic D-pad bits. */
            const int playback = played == MOVIE_PLAY_PAD;
            if (!playback) stick_way[1] = 0;
            const uint64_t way = pad_left_stick_way(stick[0], stick[1], stick_way[playback]);
            stick_way[playback] = way;
            const uint64_t left = way >> HOS_PAD_LS_UP & 1 ? 1ULL << B_UP :
                                  way >> HOS_PAD_LS_DOWN & 1 ? 1ULL << B_DOWN :
                                  way >> HOS_PAD_LS_LEFT & 1 ? 1ULL << B_LEFT :
                                  way >> HOS_PAD_LS_RIGHT & 1 ? 1ULL << B_RIGHT : 0;
            const GameMenuInput routed = game_menu_input(word, playback, played == MOVIE_PLAY_PAD ? given.pause_cancel : 0,
                                                         left, reorder);
            word = routed.buttons;
            consume_left = routed.consume_left;
            if (movie) movie_word = word, movie_consume_left = consume_left;
        }
        if (consume_left) stick[0] = stick[1] = 0;
        __atomic_store_n(&hos_hid_given, word, __ATOMIC_RELAXED);   /* (host-sys's buttons_given) */
    }
    int64_t s = ++sampling;
    for (int i = 0; i < count; i++) {
        uint64_t e = out + (uint64_t)i * STATE_SIZE;
        memset(GP(e), 0, STATE_SIZE);
        G64(e) = (uint64_t)(s - i);
        G64(e + 8) = word;
        memcpy(GP(e + 16), stick, 16);
        G32(e + 32) = connected ? ATTR_CONNECTED : 0;
    }
    if (connected) {
        input_snapshot_active = 0;
        ReleaseSRWLockExclusive(&movie_read_lock);
    }
    RET(count);
}
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadFullKeyStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_17NpadHandheldStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadJoyDualStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadJoyLeftStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_17NpadJoyRightStateEiRKj) { npad_states(c); }
/* GetNpadStyleSet(unsigned int const&) -> BitFlagSet<32, NpadStyleTag> */
HLE(_ZN2nn3hid15GetNpadStyleSetERKj) { RET(G32(ARG(0)) == NPAD_NO1 ? STYLE_FULLKEY : 0); }

HLE(_ZN2nn3hid14InitializeNpadEv) {}
HLE(_ZN2nn3hid18InitializeKeyboardEv) {}
HLE(_ZN2nn3hid15InitializeMouseEv) {}
HLE(_ZN2nn3hid14DisconnectNpadERKj) {}
HLE(_ZN2nn3hid18SetNpadJoyHoldTypeENS0_15NpadJoyHoldTypeE) {}
HLE(_ZN2nn3hid22SetSupportedNpadIdTypeEPKjm) {}
HLE(_ZN2nn3hid24SetSupportedNpadStyleSetENS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {}
HLE(_ZN2nn3hid18StartSixAxisSensorERKNS0_19SixAxisSensorHandleE) {}

/* ShowControllerSupport(ControllerSupportResultInfo*, ControllerSupportArg const&) -> Result: one player, No.1 */
HLE(_ZN2nn3hid21ShowControllerSupportEPNS0_27ControllerSupportResultInfoERKNS0_20ControllerSupportArgE) {
    memset(GP(ARG(0)), 0, 8);
    *(uint8_t *)GP(ARG(0)) = 1;
    G32(ARG(0) + 4) = NPAD_NO1;
    RET(0);
}

/* Handles: six-axis ones are opaque u32s; a vibration handle is {u8 style type (3 = full key), u8 npad id, u8 device
   index (0 left, 1 right), u8 reserved}, which the SDK's vibration classes read. Vibration goes nowhere yet. */
HLE(_ZN2nn3hid23GetSixAxisSensorHandlesEPNS0_19SixAxisSensorHandleEiRKjNS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {
    /* (longshot) the game asks for two (a Joy-Con pair) but runs its motion path only when three come back: at two its
       third source (the console's own, through JCMS) stays dead, and that branch is what marks motion active for the
       aim. The count says three; only the handles asked for are written, so a caller's array
       sized for two is never written past (the handles are opaque: GetSixAxisSensorStates does not read them). */
    const int asked = (int)ARG(1) < 0 ? 0 : (int)ARG(1) > 16 ? 16 : (int)ARG(1);
    static int logged;
    if (!logged) logged = 1, hos_log("hid: six-axis handles: %d asked for, %d reported", asked, asked < 3 ? 3 : asked);
    for (int i = 0; i < asked; i++) G32(ARG(0) + 4 * (uint64_t)i) = 0x100u + (uint32_t)i;
    RET(asked < 3 ? 3 : asked);
}
/* SixAxisSensorState, 0x60 bytes: {i64 delta time (ns), i64 sampling number, f32 acceleration[3] (G), angular velocity[3]
   (revolutions a second), angle[3] (revolutions), direction[3][3], u32 attributes (1 connected), pad}. Newest first.
   (longshot) With Motion controls on and a pad with a gyroscope (host/pad_sdl.c), the state the game aims with
   (host/hos_motion.h: the full state, as the console and Eden build it); else a pad lying still. */
HLE(_ZN2nn3hid22GetSixAxisSensorStatesEPNS0_18SixAxisSensorStateEiRKNS0_19SixAxisSensorHandleE) {
    /* (the sampling number goes up once per reading, as the hardware's does: while live it is the readings' own count,
       moved on past the last number handed out; each entry is its own reading, with the time since the one before) */
    static int64_t six_sampling, six_base;
    static int was_live;
    static HosMotionRenumber renumber;
    const uint64_t out = ARG(0);
    int count = (int)ARG(1) < 1 ? 0 : (int)ARG(1) > HOS_MOTION_HISTORY ? HOS_MOTION_HISTORY : (int)ARG(1);
    if (!hos_guest_range(out, (uint64_t)count * 0x60)) count = 0;   /* (longshot: the states in guest memory, or none) */
    static const float at_rest[18] = {0, 0, -1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1};
    int hos_sdl_motion_history(HosMotionSample *out, int max);   /* pad_sdl.c */
    HosMotionSample h[HOS_MOTION_HISTORY];
    static const char *background_env;
    static int background_looked;
    if (!background_looked) background_looked = 1, background_env = getenv("HOS_INPUT_BACKGROUND");
    int hos_input_movie_gyro(MovieMotion *h, int max, int live);
    const int counts = motion_counts(game_in_front(), background_env, PADS_IN_BACKGROUND_SETTING) &&
                       !hos_gyro_aim_owns_sensor() && !hos_input_movie_playing();
    int live = count && counts ? hos_sdl_motion_history(h, count) : 0;
    int sign[3], reflect = 0;   /* (a mod's transform reverses some of the controller's axes: the readings as a mirror shows
                                   them, before a recording takes them, so a replay hands out what was handed out;
                                   host/pad_mods.c, host/hos_motion.h) */
    if (live && hos_pad_transform_motion(sign)) {
        for (int i = 0; i < live; i++) hos_motion_reflect(&h[i].st, sign);
        reflect = (sign[0] < 0) | (sign[1] < 0) << 1 | (sign[2] < 0) << 2;
    }
    if (live) hos_motion_renumber(&renumber, reflect, h, live);
    if (hos_input_movie_active()) {   /* (HOS_INPUT_RECORD / HOS_INPUT_PLAY: the readings handed out, recorded, or the recording's) */
        MovieMotion mm[HOS_MOTION_HISTORY];
        for (int i = 0; i < live; i++) {
            mm[i].n = h[i].n, mm[i].dt = h[i].dt_ns;
            memcpy(mm[i].v, &h[i].st, sizeof mm[i].v);
        }
        const int was = live;
        live = hos_input_movie_gyro(mm, count, live);
        if (live != was || hos_input_movie_playing())
            for (int i = 0; i < live; i++) {
                h[i].n = mm[i].n, h[i].dt_ns = mm[i].dt;
                memcpy(&h[i].st, mm[i].v, sizeof mm[i].v);
            }
    }
    /* (each switch between live and at rest moves the numbers a whole history past the last ones given out, so no entry
       of one ever has a number an entry of the other had; a change of a mod's reflection is moved on before (renumber)) */
    if (live) {
        if (!was_live || six_base + h[0].n < six_sampling) six_base = six_sampling + HOS_MOTION_HISTORY - h[0].n;
        six_sampling = six_base + h[0].n;
    } else {
        six_sampling += was_live ? HOS_MOTION_HISTORY : 1;
    }
    was_live = live > 0;
    const int n = live ? live : count;
    for (int i = 0; i < n; i++) {
        const uint64_t e = out + (uint64_t)i * 0x60;
        float v[18];
        memset(GP(e), 0, 0x60);
        if (live) {
            const HosMotionState *m = &h[i].st;
            memcpy(v, m->accel, 12), memcpy(v + 3, m->gyro, 12), memcpy(v + 6, m->rotation, 12), memcpy(v + 9, m->direction, 36);
            G64(e) = (uint64_t)(h[i].dt_ns > 0 ? h[i].dt_ns : 5000000);
            G64(e + 8) = (uint64_t)(six_base + h[i].n);
        } else {
            memcpy(v, at_rest, sizeof v);
            G64(e) = 5000000;
            G64(e + 8) = (uint64_t)(six_sampling - i);
        }
        memcpy(GP(e + 0x10), v, sizeof v);
        G32(e + 0x58) = 1;
    }
    RET(n);
}
/* (longshot) The mods' pad state's gyro (game_host.h): the newest live reading, by the rule GetSixAxisSensorStates hands
   it out with (Motion controls on, a pad with a gyroscope, its motion counting now); an input recording's is not
   looked at, as the mods see the player's controller, not a replay's */
int hos_pad_motion(float accel[3], float gyro[3]) {
    int hos_sdl_motion_history(HosMotionSample *out, int max);   /* pad_sdl.c */
    HosMotionSample h;
    if (!motion_counts(game_in_front(), getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING) || hos_sdl_motion_history(&h, 1) != 1)
        return 0;
    memcpy(accel, h.st.accel, sizeof h.st.accel);
    memcpy(gyro, h.st.gyro, sizeof h.st.gyro);
    return 1;
}
HLE(_ZN2nn3hid25GetVibrationDeviceHandlesEPNS0_21VibrationDeviceHandleEiRKjNS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {
    int n = (int)ARG(1) < 2 ? (int)ARG(1) : 2;
    for (int i = 0; i < n; i++) G32(ARG(0) + 4 * (uint64_t)i) = 3u | (G32(ARG(2)) & 0xFF) << 8 | (uint32_t)i << 16;
    RET(n);
}
HLE(_ZN2nn3hid25InitializeVibrationDeviceERKNS0_21VibrationDeviceHandleE) {}
HLE(_ZN2nn3hid18SendVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) { vibration_send(ARG(0), ARG(1)); }

/* nn::hid::detail vibration: what the SDK's own classes (VibrationNode, VibrationTarget, VibrationPlayer) call; on
   hardware each is an IPC to hid. A device is an LRA on its side of the controller, always mounted and permitted. */
/* A vibration value for one of the two motors of the pad (handle +2 = device index): the pads that rumble (SDL) get
   the stronger of the two sides' heavy and light motor strengths. (the game sends both sides the same values.) */
/* An HD rumble amplitude is not a motor's: the game asks for 0.02-0.06 for most effects, a few percent of a DualSense's or an
   Xbox pad's motor, nothing you feel. Eden's SDL driver's mapping (Eglantine src/input_common/drivers/sdl_driver.cpp, GPL-3.0):
   (a + a^0.35) / 2, then less for higher frequencies, to give some feel of them */
static float rumble_motor(float amp, float freq, float start, float width) {
    if (amp <= 0.0f) return 0.0f;
    float scale = 1.0f;
    if (freq > start) {
        scale = 1.0f - (freq - start) / width;
        if (scale < 0.3f) scale = 0.3f;
    }
    const float boosted = (amp + powf(amp, 0.35f)) * 0.5f;
    return boosted * scale > 1.0f ? 1.0f : boosted * scale;
}
/* How much of a band at this frequency the heavy (low-frequency) motor plays, 0 to 1; the light motor plays the rest.
   The Switch's HD rumble bands overlap (low about 41-626 Hz, high about 82-1253 Hz, 160 and 320 Hz by default; the game asks
   for about 100-130 Hz low and 250-300 Hz high), so the band a value came in says less than its frequency: up to 160 Hz
   is all heavy, from 200 Hz all light, and between them a crossfade on a log scale (log2(1.25), about a third of an
   octave). The defaults and what the game sends land on the same motors as before, with room below the game's high band; a high
   band played low reaches the heavy motor, a low band played high the light one. */
#define RUMBLE_HEAVY_TOP 160.0f
#define RUMBLE_LIGHT_BOTTOM 200.0f
static float rumble_heavy_share(float freq) {
    if (!(freq > RUMBLE_HEAVY_TOP)) return 1.0f;   /* (also a NaN or a 0 Hz value: the heavy motor, as the low band went) */
    if (freq >= RUMBLE_LIGHT_BOTTOM) return 0.0f;
    const float s = 1.0f - log2f(freq / RUMBLE_HEAVY_TOP) / log2f(RUMBLE_LIGHT_BOTTOM / RUMBLE_HEAVY_TOP);
    return s < 0.0f ? 0.0f : s > 1.0f ? 1.0f : s;   /* (rounding: sqrtf below takes 1 - s) */
}
/* One VibrationValue {amp_low, freq_low, amp_high, freq_high} -> the motors' strengths, 0 to 1: motor[0] heavy, motor[1]
   light. Each band keeps its strength (rumble_motor, with its band's falloff) and is split between the motors by its
   frequency with constant power (sqrt of the shares), so a band in the crossfade is not felt weaker; each motor takes
   the stronger of the two bands' parts. */
static void rumble_map(const float v[4], float motor[2]) {
    const float low = rumble_motor(v[0], v[1], 140.0f, 400.0f), high = rumble_motor(v[2], v[3], 200.0f, 700.0f);
    const float lh = rumble_heavy_share(v[1]), hh = rumble_heavy_share(v[3]);
    const float heavy[2] = {low * sqrtf(lh), high * sqrtf(hh)}, light[2] = {low * sqrtf(1.0f - lh), high * sqrtf(1.0f - hh)};
    motor[0] = heavy[0] > heavy[1] ? heavy[0] : heavy[1];
    motor[1] = light[0] > light[1] ? light[0] : light[1];
}
static SRWLOCK vibration_send_lock = SRWLOCK_INIT;
static volatile LONG vibration_permitted = 1;
static float vibration_amp[2][2];

static void vibration_send(uint64_t handle, uint64_t value) {
    AcquireSRWLockExclusive(&vibration_send_lock);
    if (!vibration_permitted) {
        ReleaseSRWLockExclusive(&vibration_send_lock);
        return;
    }
    float v[4];
    memcpy(v, GP(value), sizeof v);
    const int dev = (G32(handle) >> 16) & 1;
    rumble_map(v, vibration_amp[dev]);
    void hos_headset_rumble_side(int side, float amp);   /* (longshot) the headset's controller in that hand: host/headset_pad.c */
    hos_headset_rumble_side(dev, fmaxf(vibration_amp[dev][0], vibration_amp[dev][1]));
    {   /* (longshot) what the game asks for: the first values, then a count now and then */
        static long long n, strong;
        static float peak;
        if (v[0] > peak) peak = v[0];
        if (v[2] > peak) peak = v[2];
        if ((v[0] > 0.01f || v[2] > 0.01f) && strong++ < 6)
            hos_log("hid: vibration #%lld: handle %08x, low %.2f @ %.0f Hz, high %.2f @ %.0f Hz", n, G32(handle), v[0], v[1], v[2], v[3]);
        if ((++n & 4095) == 0) hos_log("hid: %lld vibration values, strongest %.2f since the last count", n, peak), peak = 0;
    }
    void hos_sdl_rumble_hd(int side, const float value[4]);   /* pad_sdl.c: the value as it is, for HD rumble */
    hos_sdl_rumble_hd(dev, v);
    /* (longshot) the same four values, as they are, to RenHDrum's backends (host/rumble_renhdrum.c): they keep the
       bands apart, which rumble_map above has just flattened for the motors */
    void rh_push(int side, const float value[4]);
    rh_push(dev, v);
    void hos_sdl_rumble(float low, float high);   /* pad_sdl.c */
    hos_sdl_rumble(fmaxf(vibration_amp[0][0], vibration_amp[1][0]), fmaxf(vibration_amp[0][1], vibration_amp[1][1]));
    ReleaseSRWLockExclusive(&vibration_send_lock);
}
static void vibration_value_idle(uint64_t v) {   /* VibrationValue {f32 amp_low, freq_low, amp_high, freq_high} */
    float idle[4] = {0.0f, 160.0f, 0.0f, 320.0f};
    memcpy(GP(v), idle, sizeof idle);
}
HLE(_ZN2nn3hid6detail15PermitVibrationEb) {
    const int permit = (ARG(0) & 1) != 0;
    AcquireSRWLockExclusive(&vibration_send_lock);
    if (!permit) {
        const float idle[4] = {0.0f, 160.0f, 0.0f, 320.0f};
        void hos_sdl_rumble(float low, float high);
        void hos_sdl_rumble_hd(int side, const float value[4]);
        void rh_push(int side, const float value[4]);
        memset(vibration_amp, 0, sizeof vibration_amp);
        hos_sdl_rumble(0, 0);
        void hos_headset_rumble_side(int side, float amp);
        hos_headset_rumble_side(0, 0), hos_headset_rumble_side(1, 0);
        for (int side = 0; side < 2; side++) {
            hos_sdl_rumble_hd(side, idle);
            rh_push(side, idle);
        }
    }
    InterlockedExchange(&vibration_permitted, permit);
    ReleaseSRWLockExclusive(&vibration_send_lock);
    RET(0);
}
HLE(_ZN2nn3hid6detail20IsVibrationPermittedEPb) {
    *(uint8_t *)GP(ARG(0)) = (uint8_t)InterlockedCompareExchange(&vibration_permitted, 0, 0);
    RET(0);
}
HLE(_ZN2nn3hid29IsOunceVibrationDeviceMountedERKNS0_21VibrationDeviceHandleE) { RET(1); }
HLE(_ZN2nn3hid6detail29IsOunceVibrationDeviceMountedEPbRKNS0_21VibrationDeviceHandleE) {
    *(uint8_t *)GP(ARG(0)) = 1;
    RET(0);
}
HLE(_ZN2nn3hid6detail27BeginPermitVibrationSessionEv) { RET(0); }
HLE(_ZN2nn3hid6detail25EndPermitVibrationSessionEv) { RET(0); }
HLE(_ZN2nn3hid6detail25InitializeVibrationDeviceERKNS0_21VibrationDeviceHandleE) { RET(0); }
/* GetVibrationDeviceInfo(VibrationDeviceInfo* {u32 type; u32 position}, handle const&): LRA (1), left 1 / right 2 */
HLE(_ZN2nn3hid6detail22GetVibrationDeviceInfoEPNS0_19VibrationDeviceInfoERKNS0_21VibrationDeviceHandleE) {
    G32(ARG(0)) = 1;
    G32(ARG(0) + 4) = ((G32(ARG(1)) >> 16) & 1) + 1;
    RET(0);
}
HLE(_ZN2nn3hid6detail18SendVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) {
    vibration_send(ARG(0), ARG(1));
    RET(0);
}
HLE(_ZN2nn3hid6detail19SendVibrationValuesEPKNS0_21VibrationDeviceHandleEPKNS0_14VibrationValueEi) {
    for (int i = 0; i < (int)ARG(2) && i < 8; i++) vibration_send(ARG(0) + 4 * (uint64_t)i, ARG(1) + 16 * (uint64_t)i);
    RET(0);
}
HLE(_ZN2nn3hid6detail23GetActualVibrationValueEPNS0_14VibrationValueERKNS0_21VibrationDeviceHandleE) {
    vibration_value_idle(ARG(0));
    RET(0);
}
HLE(_ZN2nn3hid6detail25SendVibrationGcErmCommandERKNS0_21VibrationDeviceHandleERKNS0_21VibrationGcErmCommandE) { RET(0); }
HLE(_ZN2nn3hid6detail30GetActualVibrationGcErmCommandEPNS0_21VibrationGcErmCommandERKNS0_21VibrationDeviceHandleE) {
    G32(ARG(0)) = 0;   /* Stop */
    RET(0);
}
HLE(_ZN2nn3hid6detail24IsVibrationDeviceMountedEPbRKNS0_21VibrationDeviceHandleE) { *(uint8_t *)GP(ARG(0)) = 1; RET(0); }
HLE(_ZN2nn3hid6detail21EnqueueVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) {
    vibration_send(ARG(0), ARG(1));
    RET(0);
}
HLE(_ZN2nn3hid6detail28FlushEnqueuedVibrationValuesEv) { RET(0); }

/* ---- (mkw-recomp) the touch screen: none touched. GetTouchScreenStates<16>(TouchScreenState<16>*, int count) ->
   states written: one, with no touches (the lifted SDK version read the touch screen's shared memory, which this
   runtime does not have). TouchScreenState<16>: {s64 sampling number, s32 count, s32 reserved, TouchState[16]}. */
HLE(_ZN2nn3hid21InitializeTouchScreenEv) {}
HLE(_ZN2nn3hid20GetTouchScreenStatesILm16EEEiPNS0_16TouchScreenStateIXT_EEEi) {
    static volatile LONG64 sampling;
    if ((int)ARG(1) < 1) { RET(0); return; }
    memset(GP(ARG(0)), 0, 16 + 16 * 0x28);
    G64(ARG(0)) = (uint64_t)InterlockedIncrement64(&sampling);
    RET(1);
}
