/* Game controllers through SDL (host/hos_sdl.c: SDL3, else SDL2, third_party/sdl2/SDL2.dll; zlib license, loaded at
   run time): DualSense, DualShock 4, Switch Pro, Xbox and most other pads, over USB or Bluetooth. XInput alone sees
   only Xbox-style pads.

   A thread of its own (on Linux the window's, which runs SDL there too) opens every controller SDL knows (and ones
   plugged in later), polls them every 4 ms and keeps
   the merged state; nn_hid.c ORs it into the input with XInput, keyboard and mouse. Without SDL nothing
   changes. HOS_NO_SDL=1 leaves SDL out. The inputs go by position (HOS_PAD_*: the bottom face button
   first, cross on a DualSense, A on an Xbox pad); nn_hid.c's controls make them the Switch's buttons.

   (longshot) Motion: with the Insert menu's Motion controls on (the default), the open pad with a gyroscope and an
   accelerometer (Switch Pro and pads in Switch mode, DualSense, DualShock 4, others) that was used last has them read
   each poll and turned into the six-axis state the game aims with (host/hos_motion.h), which nn_hid.c's
   GetSixAxisSensorStates gives the game; Motion sensitivity X/Y and Invert motion X/Y apply there. Off, or with no such pad, the game sees the pad
   lying still, as before.

   (longshot) A controller's own sensors under Steam Input: started from Steam, SDL opens only Steam Input's stand-in
   pad, which has none, so the controller behind it is read from its HID device instead, by the builder
   (build_core::hid_imu, on the pads' connection: game_builder_hid_imu; the game opens no hidraw node): the Steam Deck's
   built-in controls, the Steam Controller, the DualSense. The same filter; beside a pad with a gyroscope, whichever
   had its own buttons or sticks moved last is read (host/hid_imu.h). */
#include "hos.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include "hos_sdl.h"
#include "hd_rumble.h"
#include "vibration.h"
#include "rumble_renhdrum.h"
#include "stick_filter.h"   /* (hos_filter_stick: the sticks' dead zone) */
#include "pad_trigger.h"    /* (HOS_PAD_TRIGGER_PRESSED: a trigger as a press) */
#include "../third_party/renhdrum/include/renhdrum.h"   /* (RENHDRUM_ITEM_*) */
#include "pad_speaker.h"
#include "hos_motion.h"
#include "hid_imu.h"
#include "gyro_aim.h"
#include "steam_pads.h"
#include "sandbox.h"
#include "../game/game.h"   /* (game_builder_pads_remote: the pads are the builder's when it serves them, builder_link/pads.rs) */
#include "../gpu/vk/vk_api.h"   /* (HOS_PAD_*) */
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include "game_settings.h"   /* the game's settings snapshot */
#include "prompts_parts.h"   /* (hos_prompts_type_of_pad: the type Auto's icons go by) */

void hos_host_thread_register_self(const char *name);   /* hos_prof.c */

/* (BTN_A ... BTN_RIGHT are HOS_PAD_SOUTH ... HOS_PAD_RIGHT) */
enum { BTN_A, BTN_B, BTN_X, BTN_Y, BTN_BACK, BTN_GUIDE, BTN_START, BTN_LSTICK, BTN_RSTICK, BTN_LSHOULDER, BTN_RSHOULDER,
       BTN_UP, BTN_DOWN, BTN_LEFT, BTN_RIGHT, BTN_MISC1, BTN_RPADDLE1, BTN_LPADDLE1, BTN_RPADDLE2, BTN_LPADDLE2,
       BTN_TOUCHPAD = 20, BTN_N = 21 };
enum { AX_LX, AX_LY, AX_RX, AX_RY, AX_LT, AX_RT };

/* Serializes SDL pad initialization, polling and teardown, on either SDL owner thread. */
static SRWLOCK pad_poll_lock = SRWLOCK_INIT;
static volatile LONG pads_stopped;

#define MAX_PADS 8
#define MOTION_STARTUP_GRACE_NS 10000000000LL   /* (a fresh pad's sensor read is all zeros until its first report) */
#define MOTION_SRC_HEADSET (-3)   /* (longshot) motion_pad's value while a headset's controller is the source (host/headset_pad.c) */
int hos_headset_motion(int64_t now, float accel[3], float gyro[3], float *dt, int64_t *used_ns, int *hand,
                       int64_t *pose_ns);   /* host/headset_pad.c */
void hos_headset_rumble_poll(int64_t now, int testing, float mod, int strength, int off);   /* host/headset_pad.c */
#define MOTION_SRC_HID (-2)   /* (motion_pad's value while a controller read from its HID device is the source: no pad;
                                  its serial is the builder's reader's, game_builder_hid_imu) */
/* (motion: whether it has the sensors, whether they are on, when to try again after they would not turn on; used_ns:
   its last button or stick change; serial: which opening this is, so a pad reconnecting into the slot is a new one;
   bias: its gyroscope's learned resting rate, kept while another pad has motion) */
static struct {
    void *gc;
    int32_t id;
    uint16_t rumble_lo, rumble_hi;
    int64_t rumble_ns;
    uint8_t hd, hd_kind, hd_ever, virtual_pad;   /* HD rumble (hd_rumble.h): HD_RUMBLE_UNKNOWN / ON / OFF, the pad's kind, sent once */
    /* (longshot) what plays its vibration (host/vibration.h: -1 not chosen yet), the kind of pad and its transport for
       that; a backend that would not open, and when to try it again; an Xbox pad's four motors as last sent */
    int8_t vib, vib_kind, wireless, vib_failed;
    int64_t vib_retry_ns, four_ns;
    int usb_token;        /* its four-channel sound card at the last look, or -1 */
    int64_t usb_next_look;
    uint16_t four[4];
    uint8_t hd_sent[HD_RUMBLE_PACKET_SIZE], rh_switch_packet[HD_RUMBLE_PACKET_SIZE];
    int64_t hd_ns;
    int motion, motion_on, motion_enabled;
    int64_t motion_retry_ns, used_ns;
    int64_t motion_on_ns;   /* (longshot) when its sensors were last turned on: SDL reads all zeros until the first report */
    int64_t motion_rearm_ns; /* (longshot) earliest next enable after the frozen-sensor watchdog turned them off */
    int motion_live;        /* (longshot) a nonzero sensor reading has arrived since they were turned on */
    uint64_t input_sig;
    unsigned rested;   /* (longshot) the sticks' axes seen at rest since it was opened, a bit each (AX_LX ... AX_RY):
                          only those steer; and its triggers seen let go (AX_LT, AX_RT): only those press */
    signed char held[4];   /* (the way each axis was last held, -1, 0 or 1: one held the other way has passed its rest) */
    int64_t opened_ns;        /* (longshot) when it was opened; since when each trigger has read held, and let go, */
    int64_t trig_held_ns[2];  /* without a break (0: not now); what the log said of them, and how many of their */
    int64_t trig_rest_ns[2];  /* changes it gave at debug (trigger_pull) */
    uint8_t trig_said, trig_changes[2];
    uint32_t serial;
    float bias[3], bias_t;
    int has_bias;
    uint16_t vendor;      /* (longshot) its USB vendor and product, and its Steam Input handle: not 0 for a Steam stand-in pad */
    uint16_t product;     /* (longshot) its USB product id (host/vibration.h: a Steam Controller (2026); the Deck's built-in controls, host/steam_pads.h) */
    uint64_t steam;
    int motion_only;      /* (host/steam_pads.h) a real Valve pad while a Steam stand-in pad is open: motion, no input */
    /* (longshot) a DualSense's light bar and microphone light as last told (told: we changed them), and when next to look */
    uint8_t bar[3], bar_told, mic, mic_told;
    int64_t light_ns;
    uint8_t xbox_direct;   /* (the Xbox mix it was opened with) */
    uint8_t touch_was, touch_press;   /* (the touchpad's click last poll; Map and Pause's press: 1 Minus, 2 Plus) */
    float deck_sent[8];   /* (longshot) the Deck's haptics (VIB_DECK): the values last sent, their strength, when */
    int deck_percent;
    int64_t deck_ns;
} pads[MAX_PADS];
static uint32_t pads_opened;
static SRWLOCK state_lock = SRWLOCK_INIT;
static CONDITION_VARIABLE pad_available = CONDITION_VARIABLE_INIT;
static int64_t pad_ready_ns;   /* under state_lock: -1 during the greeting, 0 without a poller, then the time it can scan */
static uint64_t state_buttons;
static int32_t state_stick[4];
static int state_r2;   /* (longshot) R2's pull, 0 to 1000, the deepest of the pads' (the Hookshot's squeeze, nn_hid.c) */
static int state_touch;   /* (longshot) the touchpad's Map and Pause press held (1 Minus, 2 Plus) */
static int state_count;
/* The builder's exchange can stall; readers must not keep using its last sample. */
static int64_t state_sample_ns, motion_sample_ns;
static int state_deck_builtin;   /* (longshot) the Deck's built-in controls gave gameplay input in that poll */
static char state_name[128];   /* the first controller's name (host/prompts.c: the button prompts' Auto) */
static int state_type, state_sdl;   /* and its type (hos_prompts_type_of_pad), and the SDL its numbers are (3, 2; 0 none) */
static int state_switch2_pro;   /* the controller used last is a Switch 2 Pro Controller */
static volatile LONG rumble_low, rumble_high;   /* 0..65535, set by the vibration HLE */
/* (the Insert menu's Rumble strength row, changed: a short rumble at the new strength, so the player feels what the row
   does, and that the controller rumbles at all) until when, hos_now_ns */
static int64_t rumble_test_until;
/* (what plays the controller used last, host/vibration.h: its VIB_PAD_* times 16 plus its VIB_SAY_*; no controller until
   a poll says) */
static int vibration_status_now;
int hos_vibration_status(void) { return __atomic_load_n(&vibration_status_now, __ATOMIC_RELAXED); }
void hos_sdl_rumble_test(void) { __atomic_store_n(&rumble_test_until, hos_now_ns() + 400000000LL, __ATOMIC_RELAXED); }
/* (longshot) A controller's own sensors, read by the builder from its HID device (game_builder_hid_imu): wanted while
   want (Motion controls on), of the families whose switch is on (HOS_DECK_IMU, HOS_STEAM_CONTROLLER_IMU,
   HOS_DUALSENSE_IMU; HOS_STEAM_CONTROLLER_IMU_ON=0 leaves a Steam Controller's sensors as Steam set them), prefer the
   Steam Input pad used last (vendor << 16 | product, 0 none); not wanted, let go (a Deck's setting put back, a Steam
   Controller's sensors left as they are: Steam's). 1 with a reading: its family, the builder's serial, when its own
   buttons or sticks last moved on now's clock (0: not since it was found), the device's id (the same while it stays
   plugged in, never 0) and the id of the pad SDL opened on the same node (hos_sdl_pad_id's: the same controller; 0
   none) */
static int hid_poll(int want, uint32_t prefer, int64_t now, float accel[3], float gyro[3], int *family,
                    uint32_t *serial, int64_t *input_ns, uint32_t *device, uint32_t *pad) {
    static const char *const sw[HID_IMU_FAMILIES] = {"HOS_DECK_IMU", "HOS_STEAM_CONTROLLER_IMU", "HOS_DUALSENSE_IMU"};
    static int known;
    static uint32_t families, options;   /* (each switch read once) */
    if (!known) {
        known = 1;
        for (int f = 0; f < HID_IMU_FAMILIES; f++)
            if (env_on_or(sw[f], 1)) families |= 1u << f;
        options = env_on_or("HOS_STEAM_CONTROLLER_IMU_ON", 1) ? 1u : 0u;
    }
    if (!game_builder_pads_remote()) return 0;
    uint32_t fam = 0, ser = 0, age = UINT32_MAX, dev = 0, pd = 0;
    if (!game_builder_hid_imu(want ? families : 0, options, prefer, accel, gyro, &fam, &ser, &age, &dev, &pd)) return 0;
    if (family) *family = (int)fam;
    if (serial) *serial = ser;
    if (device) *device = dev;
    if (pad) *pad = pd;
    /* (the age is at the builder's reply: on this poll's clock, a moment late at most) */
    if (input_ns) *input_ns = age == UINT32_MAX ? 0 : now - (int64_t)age * 1000000LL;
    return 1;
}

/* (a mod's rumble, host/game_host.h hos_rumble_mod: the game side's input.rumble) a level (0..65535, before the player's
   Vibration strength) until when (ms of hos_now_ns), in one word so the poll never reads one's level with another's end:
   over the game's own, which comes back after it. ms 0 ends it (the mod stopped) */
static uint64_t rumble_mod;   /* until_ms << 16 | level; 0 none */
void hos_rumble_mod(double strength, int ms) {
    const double s = strength > 0 ? (strength < 1 ? strength : 1) : 0;   /* (a NaN: none) */
    const uint64_t until_ms = ms > 0 ? (uint64_t)(hos_now_ns() / 1000000LL + ms) : 0;
    __atomic_store_n(&rumble_mod, until_ms ? until_ms << 16 | (uint64_t)(s * 65535.0) : 0, __ATOMIC_RELAXED);
}
/* (longshot) the Controls page's Vibration (Auto, Basic, Off) and Vibration strength (percent of the game's, every
   backend's: host/vibration.h; an options file's Rumble strength of 0 is Off), Test vibration (or a strength just
   changed: three quarters of the motors, as the game's is scaled) and a mod's rumble (while it lasts and no test plays:
   both motors, and RenHDrum's pads, at its level, over the game's), now: the pads' poll's, and the VR controllers'
   (headset_rumble) */
typedef struct {
    int strength, mode, testing, modding;
    uint16_t mod_level;
} VibNow;
static VibNow vib_now(int64_t now) {
    VibNow v;
    v.strength = HOS_SETTING(rumble_strength, 100);
    v.mode = HOS_SETTING(vibration, VIB_MODE_AUTO);
    if (v.mode < VIB_MODE_AUTO || v.mode > VIB_MODE_OFF) v.mode = VIB_MODE_AUTO;
    if (v.strength <= 0) v.mode = VIB_MODE_OFF, v.strength = 100;
    v.testing = now < __atomic_load_n(&rumble_test_until, __ATOMIC_RELAXED);
    const uint64_t mod_word = __atomic_load_n(&rumble_mod, __ATOMIC_RELAXED);
    v.modding = !v.testing && mod_word && now / 1000000LL < (int64_t)(mod_word >> 16);
    v.mod_level = (uint16_t)(mod_word & 0xffffu);
    return v;
}
/* (longshot) the headset's controllers' vibration: the game's on each side, as the Controls page plays it
   (host/headset_pad.c) */
static void headset_rumble(int64_t now, const VibNow *v) {
    hos_headset_rumble_poll(now, v->testing, v->modding ? v->mod_level / 65535.0f : -1.0f, v->strength,
                            v->mode == VIB_MODE_OFF);
}

/* the game's own vibration values per side (0 left, 1 right: {amp_low, freq_low, amp_high, freq_high}), for the pads
   that play HD rumble; silence until the game sends one */
static SRWLOCK hd_lock = SRWLOCK_INIT;
static float hd_values[2][4] = {{0.0f, 160.0f, 0.0f, 320.0f}, {0.0f, 160.0f, 0.0f, 320.0f}};
static int64_t hd_values_ns[2];   /* (longshot) when each side's came (the Deck's haptics let a side the game left go) */
/* (motion) the pad read and its filter (the polling thread's own), then what the game is handed (under state_lock): the
   last HOS_MOTION_HISTORY readings, newest at motion_hist[motion_head]; gyro_status for the menu */
static HosMotion motion;
static int64_t motion_ns, motion_reading_ns, motion_log_ns, motion_readings, motion_start_ns;
static int motion_warned;
static int motion_pad = -1;
static uint32_t motion_serial;
static HosMotionSample motion_hist[HOS_MOTION_HISTORY];
/* (longshot) a controller read from its HID device keeps what the filter learned of its gyroscope's bias by device (the
   builder's device id: the same while the device stays plugged in, another for the next device on its node), as a pad
   keeps it in its slot: switching to another controller and back needs no new setting down, and a second controller
   of the same kind, or another one given a node a controller left, starts unlearned. The last 8 kept, the one kept
   longest ago replaced */
#define MOTION_HID_BIASES 8
static uint32_t motion_hid_device;   /* (the device read now, 0 none) */
static struct { uint32_t device; float bias[3], t; uint64_t kept; } motion_hid_bias[MOTION_HID_BIASES];
static uint64_t motion_hid_kept;
/* a device's entry (0 none, nothing then), or with add the one to keep it in: its own, else an empty or the oldest */
static int motion_hid_bias_slot(uint32_t device, int add) {
    int old = 0;
    for (int i = 0; i < MOTION_HID_BIASES; i++) {
        if (device && motion_hid_bias[i].device == device) return i;
        if (motion_hid_bias[i].kept < motion_hid_bias[old].kept) old = i;
    }
    return device && add ? old : -1;
}
static void motion_keep_hid_bias(void) {
    const int i = motion.learned_t > 0 ? motion_hid_bias_slot(motion_hid_device, 1) : -1;
    if (i < 0) return;
    motion_hid_bias[i].device = motion_hid_device, motion_hid_bias[i].kept = ++motion_hid_kept;
    memcpy(motion_hid_bias[i].bias, motion.bias, sizeof motion.bias), motion_hid_bias[i].t = motion.learned_t;
}
static int motion_head, motion_count, motion_live;
static unsigned motion_hist_epoch;   /* (the Custom gyro ownership epoch motion_hist belongs to, under state_lock) */
static int motion_headset;   /* (longshot) the readings are a VR controller's: its hand + 1 (0 none), under state_lock */
static int64_t motion_pose_ns;   /* (longshot) and the time of the pose the newest is from (the headset's clock) */
static volatile LONG gyro_status;   /* 0 no controller, 1 controllers but none with a gyro, 2 one with a gyro */
static volatile LONG motion_src_now = -1, motion_src_serial_now;   /* (the source the pad thread last read, for binding a recalibration request) */

/* (the source's ownership and epoch at the start of a pad poll: a reading whose acquisition crosses a change is cut) */
static void motion_history_acquire(int *custom_owned, unsigned *epoch) {
    *custom_owned = hos_gyro_aim_owns_sensor();
    *epoch = hos_gyro_aim_ownership_epoch();
}
/* (Custom gyro handoff boundary, under state_lock) A reading the Custom gyro owns (at its read's start, or at its
   publication), or one whose acquisition crossed an ownership change, never enters the Original history: the history is
   cut there, and the first Original reading after the boundary starts a fresh one. Returns 1 when this reading is cut. */
static int motion_history_cut(int custom_at_read, unsigned acquire_epoch, int owns_now, unsigned now_epoch) {
    const int boundary = custom_at_read || owns_now || acquire_epoch != now_epoch;
    if (boundary || motion_hist_epoch != now_epoch) {
        motion_count = 0;
        motion_live = 0;
        motion_hist_epoch = now_epoch;
    }
    return boundary;
}
/* the pad thread's live-history publication: a fresh Original reading after a boundary (or none while Custom owns it) */
static int motion_history_publish(HosMotionSample r, int custom_at_read, unsigned acquire_epoch, int fresh, int64_t now,
                                  int headset, int64_t pose_ns) {
    AcquireSRWLockExclusive(&state_lock);
    const int owns_now = hos_gyro_aim_owns_sensor();
    const unsigned now_epoch = hos_gyro_aim_ownership_epoch();
    if (motion_history_cut(custom_at_read, acquire_epoch, owns_now, now_epoch)) {
        ReleaseSRWLockExclusive(&state_lock);
        return 0;
    }
    r.n = ++motion_readings;
    motion_head = (motion_head + 1) % HOS_MOTION_HISTORY;
    motion_hist[motion_head] = r;
    if (fresh) motion_count = 0;
    if (motion_count < HOS_MOTION_HISTORY) motion_count++;
    motion_live = 1;
    motion_headset = headset, motion_pose_ns = pose_ns;
    motion_sample_ns = now;
    ReleaseSRWLockExclusive(&state_lock);
    return 1;
}

/* (the SDL pad opened on the same node as the builder's HID device, or -1) The builder names the pad on its node, so the
   HID reader's controller pairs with that pad's touchpad even when the pad's own sensors are not on. */
static int hid_sdl_pad_index(uint32_t hid_pad) {
    for (int i = 0; hid_pad && i < MAX_PADS; i++)
        if (pads[i].gc && (uint32_t)pads[i].id == hid_pad) return i;
    return -1;
}
/* The pad whose touchpad pauses the gyro: the source pad itself, or for a HID reading the matching SDL pad. When the
   HID fallback has no matching SDL pad (or that pad reports no touch), touched stays false and touchpad pause is not
   available for that reading. A VR controller is not a pad and has no SDL touchpad to pair with. */
static int motion_touch_source(int src, uint32_t hid_pad) {
    return src >= 0 ? src : src == MOTION_SRC_HID ? hid_sdl_pad_index(hid_pad) : -1;
}
static int motion_touched(int src, uint32_t hid_pad) {
    const int i = motion_touch_source(src, hid_pad);
    return i >= 0 && i < MAX_PADS && pads[i].gc && hos_sdl_pad_touched(pads[i].gc);
}

void hos_stick_range(int percent, int32_t v[4]);                         /* nn_hid.c */

/* SDL's controller support started; 0 when it could not be */
static int pads_start(void) {
    /* Device access belongs to the builder (build_core::pads) whenever it gives the game its pads slot, every start it
       makes, confined or not: no local controller backend is started here, so no pad is read twice (and a confined game
       could not: WGI enumerates a Switch Pro in an AppContainer without delivering its input, Landlock gives no
       /dev/input). hos_sdl.c routes the poller's calls to the builder. */
    if (game_builder_pads_remote()) {
        hos_log("hid: controller support through the builder");
        return 1;
    }
    /* poll in the background, whatever window is in front (nn_hid.c decides when input counts) */
    hos_sdl_hint("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
    /* (SDL2: PlayStation pads' rumble asked for; SDL3 turns it on when a rumble is first sent) */
    hos_sdl_hint("SDL_JOYSTICK_HIDAPI_PS5_RUMBLE", "1");
    hos_sdl_hint("SDL_JOYSTICK_HIDAPI_PS4_RUMBLE", "1");
    /* (the map below is by position; SDL2 reports Nintendo pads by their labels unless told not to, which put a Switch Pro
       Controller's A, on the right, at the bottom button's place: A acted as B and X as Y: SkyboundTotk issue 12. SDL3's
       are by position always) */
    hos_sdl_hint("SDL_GAMECONTROLLER_USE_BUTTON_LABELS", "0");
    /* (headless, SDL's SIGINT/SIGTERM handlers are off before any subsystem starts: hos_sdl_load, host/hos_sdl.c) */
    /* (longshot) Valve's own pads taken out of the ignore list Steam sets for the games it starts, so that their motion
       sensors are read (host/steam_pads.h). Only with an SDL that tells Steam's stand-in pads apart: without
       that, a real pad and its stand-in would both play. A list emptied or unset in Steam's launch options is left as
       it is */
    {
        const char *list = getenv("SDL_GAMECONTROLLER_IGNORE_DEVICES");
        char kept[4096];
        if (list && *list && hos_sdl_knows_steam_pads() && steam_pads_without_valve(list, kept, sizeof kept) > 0 &&
            hos_sdl_hint_override("SDL_GAMECONTROLLER_IGNORE_DEVICES", kept))
            hos_log("hid: Valve's controllers (not the Steam Deck's) taken out of Steam's ignore list, for their motion sensors");
    }
    if (!hos_sdl_init(HOS_SDL_GAMEPAD)) {
        hos_log("hid: SDL could not start its controller support: %s", hos_sdl_error());
        return 0;
    }
    hos_log("hid: SDL controller support ready (DualSense, DualShock 4, Switch Pro, Xbox and others)");
    return 1;
}

/* SDL_GameControllerRumble runs only for the duration it is given, then stops, and a repeat of the same numbers was
   skipped. A rumble the game holds, and one that was already playing when this controller opened, never reached it. */
static int rumble_due(unsigned lo, unsigned hi, unsigned sent_lo, unsigned sent_hi, long long now, long long sent_ns) {
    if (lo != sent_lo || hi != sent_hi) return 1;
    if ((lo || hi) && now - sent_ns >= 500000000LL) return 1;   /* (half of the 1 s effect, so it does not lapse) */
    return 0;
}

/* The Insert menu's Rumble strength (percent; 0 Off) on the motors' 0..65535, heavy and light together: up to 100 each
   motor is scaled on its own (100 sends them as they are); above, when the stronger would pass the motor's top, both
   are scaled by the same factor so that it just reaches it, keeping the balance between the motors that the frequency
   split chose. Off stops a rumble that is playing (the poll sends the change). */
static void rumble_strength(unsigned heavy, unsigned light, int percent, uint16_t out[2]) {
    if (percent <= 0) {
        out[0] = out[1] = 0;
        return;
    }
    unsigned long long h = (unsigned long long)heavy * (unsigned)percent / 100u;
    unsigned long long l = (unsigned long long)light * (unsigned)percent / 100u;
    if (h > 0xFFFFu || l > 0xFFFFu) {   /* (from the motors' own values: the same factor for both, the stronger at the top) */
        const unsigned long long top = heavy > light ? heavy : light;
        h = heavy * 0xFFFFull / top;
        l = light * 0xFFFFull / top;
    }
    out[0] = (uint16_t)h;
    out[1] = (uint16_t)l;
}

/* The SDL whose numbers a pad's type is in: the builder's SDL3 when it reads the pads, else the game's own */
static int pad_types_sdl(void) { return game_builder_pads_remote() ? 3 : hos_sdl_load(); }

/* A pad SDL just opened: HD rumble when it is a Switch Pro Controller or a Joy-Con and the SDL has the effect call
   (HOS_HD_RUMBLE=0: never); whether SDL's driver takes it shows with the first packet. */
static void hd_open(int i, void *gc) {
    static int env_off = -1;
    if (env_off < 0) {
        const char *e = getenv("HOS_HD_RUMBLE");
        env_off = e && !strcmp(e, "0");
    }
    pads[i].hd_kind = (uint8_t)hd_rumble_kind(pad_types_sdl(), hos_sdl_pad_type(gc));
    pads[i].hd = (uint8_t)hd_rumble_start(pads[i].hd_kind, hos_sdl_pad_has_effect(), env_off);
    pads[i].hd_ever = 0;
    pads[i].hd_ns = 0;
    const uint8_t n[4] = {0x00, 0x01, 0x40, 0x40};
    hd_rumble_packet(HD_RUMBLE_PRO, n, n, pads[i].hd_sent);
}

/* A pad's HD rumble, each poll: its packet when due (hd_rumble_due). 1 when the pad plays HD rumble (the motor rumble
   is not sent to it); 0 when it does not, or SDL just refused it (then it gets the motor rumble from now on). side:
   the left side's bytes, the right's, and both merged (for a single Joy-Con, which has only one). */
static int hd_poll(int i, const uint8_t side[3][4], long long now) {
    if (pads[i].hd == HD_RUMBLE_OFF) return 0;
    uint8_t packet[HD_RUMBLE_PACKET_SIZE];
    const int single = pads[i].hd_kind == HD_RUMBLE_JOYCON_LEFT || pads[i].hd_kind == HD_RUMBLE_JOYCON_RIGHT;
    hd_rumble_packet(pads[i].hd_kind, single ? side[2] : side[0], single ? side[2] : side[1], packet);
    if (!hd_rumble_due(packet, pads[i].hd_sent, pads[i].hd_ever, now, pads[i].hd_ns)) return 1;
    const int was = pads[i].hd;
    pads[i].hd = (uint8_t)hd_rumble_after_send(hos_sdl_pad_effect(pads[i].gc, packet, sizeof packet));
    if (pads[i].hd == HD_RUMBLE_OFF) {   /* (refused: HD rumble off for this pad until it is closed and opened again.
                                           SDL3 queues the write, so false means the driver does not support the effect,
                                           not a write that failed once) */
        hos_log("hid: \"%s\" did not take HD rumble (%s): its rumble goes to its motors", hos_sdl_pad_name(pads[i].gc),
                hos_sdl_error());
        pads[i].rumble_lo = pads[i].rumble_hi = 0;   /* (the motor path sends what is playing at once) */
        pads[i].rumble_ns = 0;
        return 0;
    }
    if (was == HD_RUMBLE_UNKNOWN) hos_log("hid: HD rumble on \"%s\"", hos_sdl_pad_name(pads[i].gc));
    memcpy(pads[i].hd_sent, packet, sizeof packet);
    pads[i].hd_ns = now;
    pads[i].hd_ever = 1;
    return 1;
}

static volatile LONG gyro_recalibrate_requested;
static volatile LONG gyro_calibration;
static volatile LONG recalibrate_req_src = -1, recalibrate_req_serial;
static int recalibrating;
static int calibration_src = -1;
static uint32_t calibration_serial;

int hos_sdl_gyro_calibration(void) { return (int)InterlockedCompareExchange(&gyro_calibration, 0, 0); }

/* (a request binds to the source and serial reading when it is asked for: if a controller takes over before it starts,
   it is interrupted, never transferred to the other controller) */
void hos_sdl_gyro_recalibrate(void) {
    InterlockedExchange(&recalibrate_req_src, InterlockedCompareExchange(&motion_src_now, 0, 0));
    InterlockedExchange(&recalibrate_req_serial, InterlockedCompareExchange(&motion_src_serial_now, 0, 0));
    InterlockedExchange(&gyro_recalibrate_requested, 1);
}

/* one calibration step (host/pad_sdl.c motion_poll): the request starts only on the source+serial it was made for; an
   active calibration whose source or serial changed, or whose sensor stopped being read, is interrupted (status 5) and
   never clears the other controller's learned state */
static void motion_calibration_no_read(int want, int recalibrate) {
    if (recalibrating) {
        recalibrating = 0;
        InterlockedExchange(&gyro_calibration, want ? 5 : 4);
    } else if (recalibrate) {
        InterlockedExchange(&gyro_calibration, want ? 3 : 4);
    }
}
static void motion_calibration_start(int src, uint32_t src_serial, int64_t now, const char *src_name) {
    motion.learned_t = motion.still_t = 0;
    if (src >= 0) pads[src].has_bias = 0;
    recalibrating = 1;
    calibration_src = src, calibration_serial = src_serial;
    motion_start_ns = now, motion_warned = 0;
    InterlockedExchange(&gyro_calibration, 1);
    hos_log("hid: motion: recalibrating \"%s\": waiting for it to be set down", src_name);
}
static void motion_calibration_check(int want, int recalibrate, int request_src, uint32_t request_serial, int src,
                                     uint32_t src_serial, int64_t now, const char *src_name) {
    if (recalibrating && (src != calibration_src || src_serial != calibration_serial)) {
        recalibrating = 0;
        InterlockedExchange(&gyro_calibration, want ? 5 : 4);
    }
    if (!recalibrate) return;
    if (want && request_src == src && request_serial == src_serial) {
        if (src == MOTION_SRC_HEADSET) {
            /* (a VR controller's orientation comes from the headset's poses, with no resting gyro drift to learn) */
            recalibrating = 0;
            InterlockedExchange(&gyro_calibration, 2);
            hos_log("hid: motion: \"%s\" has no resting drift to learn: nothing to recalibrate", src_name);
        } else {
            motion_calibration_start(src, src_serial, now, src_name);
        }
    } else {
        InterlockedExchange(&gyro_calibration, !want ? 4 : request_src >= 0 ? 5 : 3);
    }
}
static int motion_calibration_complete(const char *src_name) {
    if (!recalibrating || motion.learned_t < 2) return 0;
    recalibrating = 0;
    InterlockedExchange(&gyro_calibration, 2);
    hos_log("hid: motion: \"%s\" recalibrated, bias (%+.4f, %+.4f, %+.4f)", src_name,
            motion.bias[0], motion.bias[1], motion.bias[2]);
    return 1;
}

/* (motion) the sensors on while Motion controls is on (motion_controls, on without the game's settings), off otherwise; the pad with
   them that was used last read into the filter. count: the pads open */
static void motion_poll(int64_t now, int count) {
    int custom_at_read;
    unsigned acquire_epoch;
    motion_history_acquire(&custom_at_read, &acquire_epoch);
    const int recalibrate = InterlockedExchange(&gyro_recalibrate_requested, 0);
    const int request_src = recalibrate ? (int)InterlockedCompareExchange(&recalibrate_req_src, 0, 0) : -1;
    const uint32_t request_serial = recalibrate ? (uint32_t)InterlockedCompareExchange(&recalibrate_req_serial, 0, 0) : 0;
    static int debug = -1;   /* (HOS_MOTION_DEBUG, read once) */
    if (debug < 0) debug = env_on("HOS_MOTION_DEBUG");
    const int want = HOS_SETTING(motion_controls, 1) != 0;
    int pick = -1, any = 0;
    for (int i = 0; i < MAX_PADS; i++) {
        if (!pads[i].gc || !pads[i].motion) continue;
        any = 1;
        if ((pads[i].motion_on != want || (!want && pads[i].motion_enabled)) && now >= pads[i].motion_retry_ns &&
            (want == 0 || now >= pads[i].motion_rearm_ns)) {
            int ok = 1;
            for (int t = 1; t <= 2; t++) {
                const int bit = 1 << (t - 1);
                if (hos_sdl_pad_sensor_enable(pads[i].gc, t, want)) {
                    if (want) pads[i].motion_enabled |= bit; else pads[i].motion_enabled &= ~bit;
                } else ok = 0;
            }
            if (want && !ok) {   /* (both off again, and another try in two seconds: a pad over Bluetooth may still be
                                     starting) */
                for (int t = 1; t <= 2; t++)
                    if (hos_sdl_pad_sensor_enable(pads[i].gc, t, 0)) pads[i].motion_enabled &= ~(1 << (t - 1));
                pads[i].motion_on = 0;
                if (!pads[i].motion_retry_ns)
                    hos_log("hid: \"%s\": its motion sensors could not be turned on yet, trying again",
                            hos_sdl_pad_name(pads[i].gc));
                pads[i].motion_retry_ns = now + 2000000000LL;
            } else if (ok) {
                if (want && !pads[i].motion_on) pads[i].motion_on_ns = now, pads[i].motion_live = 0;
                pads[i].motion_on = want;
                pads[i].motion_retry_ns = 0;
            } else {
                pads[i].motion_on = 0;
                pads[i].motion_retry_ns = now + 2000000000LL;
            }
        }
        if (want && pads[i].motion_on && (pick < 0 || pads[i].used_ns > pads[pick].used_ns)) pick = i;
    }
    /* (longshot) the builder's HID reader runs while Motion controls is on, beside a pad SDL reads the sensors of
       (Windows' SDL opens a Steam Controller itself, its gyro its own, beside Steam's stand-in pads), and whichever had
       its own buttons or sticks moved last is read: a DualSense picked up while SDL has the Steam Controller's gyro is
       the one aimed with. Motion controls off lets it go (a Deck's setting goes back) */
    uint32_t prefer = 0;
    {   /* (longshot) the controller Steam's stand-in pad used last stands for (Steam gives SDL its ids): the reader's
           hint until a controller's own buttons or sticks move (then that one is read); a stand-in that doesn't say
           (28de:11ff) is another controller than the Deck's own (build_core::hid_imu) */
        int stand = -1;
        for (int i = 0; i < MAX_PADS; i++)
            if (pads[i].gc && steam_pads_stand_in(pads[i].vendor, pads[i].product, pads[i].steam) &&
                (stand < 0 || pads[i].used_ns > pads[stand].used_ns))
                stand = i;
        static int said_stand = -1;   /* (the log: which stand-in is the one used last, when that changes) */
        static uint32_t said_serial;
        if (stand >= 0 && (stand != said_stand || pads[stand].serial != said_serial)) {
            said_stand = stand, said_serial = pads[stand].serial;
            hos_log("hid: motion: \"%s\" (%04x:%04x) is the Steam Input pad used last", hos_sdl_pad_name(pads[stand].gc),
                    pads[stand].vendor, pads[stand].product);
        }
        if (stand >= 0) prefer = (uint32_t)pads[stand].vendor << 16 | pads[stand].product;
    }
    float hid_a[3], hid_g[3];   /* (read from the controller's HID device: SDL's frame and units too) */
    int hid_family = -1;
    uint32_t hid_serial = 0;
    int64_t hid_input_ns = 0;
    uint32_t hid_device = 0, hid_pad = 0;
    const int hid_ok =
        hid_poll(want, prefer, now, hid_a, hid_g, &hid_family, &hid_serial, &hid_input_ns, &hid_device, &hid_pad);
    /* (the reader's controller over SDL's pad only when its own input is the newer, and never when it is a pad SDL reads
       the sensors of: the builder names the pad on its node, host/hid_imu.h) */
    const int hid_pad_index = hid_sdl_pad_index(hid_pad);
    const int hid_sdl = hid_pad_index >= 0 && pads[hid_pad_index].motion_on;
    const int hid_same = pick >= 0 && hid_sdl;
    const int hid_newer = hid_imu_over_pad(hid_ok, pick >= 0, hid_same, hid_input_ns, pick >= 0 ? pads[pick].used_ns : 0);
    /* (longshot) the Aim hand's VR controller stands for a pad's motion sensors (host/headset_pad.c), read over a pad or the
       HID reader while the VR controllers were used last, as the pads with motion take turns: only a source that gives
       motion counts (a pad with its sensors on, the HID reader's controller), so a press on a pad without a gyroscope
       leaves the aim with the VR controller, not with a gyroscope nobody touched */
    float vr_a[3], vr_g[3], vr_dt = 0;
    int64_t vr_used = 0;
    int vr_hand = -1;
    int64_t vr_pose_ns = 0;
    const int vr_state = want ? hos_headset_motion(now, vr_a, vr_g, &vr_dt, &vr_used, &vr_hand, &vr_pose_ns) : -1;
    int64_t other_used = hid_ok ? hid_input_ns : 0;
    for (int i = 0; vr_state >= 0 && i < MAX_PADS; i++)
        if (pads[i].gc && pads[i].motion_on && pads[i].used_ns > other_used) other_used = pads[i].used_ns;
    const int vr_read = vr_state >= 0 && vr_used >= other_used;
    float a[3], g[3];
    const int read = !vr_read && pick >= 0 && !hid_newer && hos_sdl_pad_sensor(pads[pick].gc, HOS_SDL_SENSOR_ACCEL, a, 3) &&
                     hos_sdl_pad_sensor(pads[pick].gc, HOS_SDL_SENSOR_GYRO, g, 3);
    const int hid_read = !vr_read && hid_ok && !read;
    /* (the row's status follows a reading: no pad with sensors and no report read is still "the pad has no gyro") */
    InterlockedExchange(&gyro_status, (any || hid_read || vr_read) ? 2 : count ? 1 : 0);
    /* (a gyroscope reading the very same values for over a second has stopped when its accelerometer does too: a real
       accelerometer always moves a little, while a gyroscope may read exactly 0 at rest, as a Steam Deck's in its dock
       does. Seen with a Steam Controller under Steam after Alt+Tab, when Steam's layout switch left its sensors off while
       SDL still had them on. Off and on again, as the menu's Motion controls row does, brings it back. A fresh pad's SDL
       sensor read is all zeros until its first report arrives: a Bluetooth Switch Pro takes about five seconds, so do
       not count all-zero readings as frozen for 10 s while no nonzero reading has arrived; its toggle drops the pad) */
    {
        static float last_a[3], last_g[3];
        static int64_t same_since, same_on_ns;
        static int same_pick = -1;
        if (pick >= 0 && (pick != same_pick || pads[pick].motion_on_ns != same_on_ns)) {
            same_pick = pick, same_on_ns = pads[pick].motion_on_ns;
            same_since = 0;
            memset(last_a, 0, sizeof last_a), memset(last_g, 0, sizeof last_g);
        }
        const int all_zero = read && !a[0] && !a[1] && !a[2] && !g[0] && !g[1] && !g[2];
        if (read && !all_zero) pads[pick].motion_live = 1;   /* (any real sample, even one identical to the last) */
        if (all_zero && !pads[pick].motion_live && now - pads[pick].motion_on_ns < MOTION_STARTUP_GRACE_NS) {
            same_since = 0;   /* (waiting for the first IMU report) */
        } else if (read && !memcmp(g, last_g, sizeof g) && !memcmp(a, last_a, sizeof a)) {
            if (!same_since) same_since = now;
            else if (now - same_since > 1200000000LL && now >= pads[pick].motion_rearm_ns) {
                for (int t = 1; t <= 2; t++)
                    if (hos_sdl_pad_sensor_enable(pads[pick].gc, t, 0)) pads[pick].motion_enabled &= ~(1 << (t - 1));
                pads[pick].motion_on = 0;   /* (turned on again by the loop above on the next poll) */
                pads[pick].motion_live = 0;
                hos_log("hid: \"%s\": its gyroscope and accelerometer stopped changing: motion sensors turned off "
                        "and on again", hos_sdl_pad_name(pads[pick].gc));
                same_since = 0;
                pads[pick].motion_rearm_ns = hos_now_ns() + 3000000000LL;
            }
        } else {
            if (read) memcpy(last_a, a, sizeof a), memcpy(last_g, g, sizeof g);
            same_since = 0;
        }
    }
    /* (the pad that had motion keeps what its filter learned of its gyroscope's bias, for when it has motion again) */
    if (motion_pad >= 0 && (!read || pick != motion_pad) && pads[motion_pad].gc && pads[motion_pad].serial == motion_serial &&
        motion.learned_t > 0) {
        memcpy(pads[motion_pad].bias, motion.bias, sizeof motion.bias);
        pads[motion_pad].bias_t = motion.learned_t, pads[motion_pad].has_bias = 1;
    }
    if (!read && !hid_read && !vr_read) {
        if (motion_pad == MOTION_SRC_HID) motion_keep_hid_bias();
        motion_calibration_no_read(want, recalibrate);
        motion_pad = -1;
        InterlockedExchange(&motion_src_now, -1);
        InterlockedExchange(&motion_src_serial_now, 0);
        AcquireSRWLockExclusive(&state_lock);
        motion_live = 0, motion_count = 0;
        ReleaseSRWLockExclusive(&state_lock);
        return;
    }
    int fresh = 0;
    /* (motion_pad: the pad's index, or MOTION_SRC_HID while a controller's HID device is read: no pad, so the serial is
       the builder's reader's, which changes with each device it reads) */
    const int src = vr_read ? MOTION_SRC_HEADSET : hid_read ? MOTION_SRC_HID : pick;
    const uint32_t src_serial = src >= 0 ? pads[src].serial : vr_read ? (uint32_t)vr_hand + 1 : hid_serial;
    const char *src_name = src >= 0 ? hos_sdl_pad_name(pads[src].gc)
                         : vr_read ? (vr_hand ? "the right VR controller" : "the left VR controller")
                                   : hid_imu_family_name(hid_family);
    if (src != motion_pad || src_serial != motion_serial) {   /* (another pad, or one reconnected: a fresh filter) */
        if (motion_pad == MOTION_SRC_HID) motion_keep_hid_bias();
        hos_motion_reset(&motion);
        if (src >= 0 && pads[src].has_bias)
            memcpy(motion.bias, pads[src].bias, sizeof motion.bias), motion.learned_t = pads[src].bias_t;
        motion_hid_device = src == MOTION_SRC_HID ? hid_device : 0;
        const int kept = motion_hid_bias_slot(motion_hid_device, 0);
        if (kept >= 0)
            memcpy(motion.bias, motion_hid_bias[kept].bias, sizeof motion.bias), motion.learned_t = motion_hid_bias[kept].t;
        motion_pad = src, motion_serial = src_serial, motion_ns = now;
        InterlockedExchange(&motion_src_now, src);
        InterlockedExchange(&motion_src_serial_now, (LONG)src_serial);
        fresh = 1;
        motion_start_ns = now, motion_warned = 0;
        /* (a VR controller's readings have no drift to learn: learned already, so the "not set down" note is not given) */
        if (vr_read) motion.learned_t = 1e6f;
        if (src >= 0)
            hos_log("hid: motion controls from \"%s\"", src_name);
        else if (vr_read)
            hos_log("hid: motion controls from %s (Aim hand)", src_name);
        else
            hos_log("hid: motion controls from %s, read from the controller", src_name);
    }
    motion_calibration_check(want, recalibrate, request_src, request_serial, src, src_serial, now, src_name);
    if (vr_read && vr_state == 0 && !fresh) return;   /* (a VR controller's pose comes once a headset frame: between, none) */
    /* the filter runs outside the lock (the game's input calls take it); a repeat of the last reading is no reading */
    const int64_t dt_ns = now - motion_ns;
    motion_ns = now;
    {   /* (the Motion deadzone row: the console's tight, standard and loose zero-drift thresholds, turns a second) */
        static const float zone[3] = {HOS_MOTION_THRESHOLD_TIGHT, HOS_MOTION_THRESHOLD, HOS_MOTION_THRESHOLD_LOOSE};
        const int z = HOS_SETTING(motion_deadzone, 1);
        motion.threshold = zone[z < 0 ? 0 : z > 2 ? 2 : z];
    }
    const float *ma = vr_read ? vr_a : hid_read ? hid_a : a, *mg = vr_read ? vr_g : hid_read ? hid_g : g;
    /* (a VR controller's readings have no resting rate: no bias is learned from them, or a slow steady turn would be taken
       for one and faded out of the aim) */
    if (vr_read) motion.bias[0] = motion.bias[1] = motion.bias[2] = 0;
    /* (a VR controller's turn is over the poses' own time, which the aim integrates too: the poll's clock is coarser;
       and each new pose is a reading of its own, the same values or not: one held still reads the same each frame) */
    const float motion_dt = vr_read && vr_dt > 0 ? vr_dt : (float)(dt_ns / 1e9);
    if (!hos_motion_update_at(&motion, ma, mg, motion_dt, HOS_SETTING(motion_sensitivity_x, 100) / 100.0f,
                              HOS_SETTING(motion_sensitivity_y, 100) / 100.0f, HOS_SETTING(invert_motion_x, 0),
                              HOS_SETTING(invert_motion_y, 0), vr_read && vr_state == 1) && !fresh)
        return;
    if (vr_read) motion.bias[0] = motion.bias[1] = motion.bias[2] = 0;
    if (hos_gyro_aim_on()) {
        static int64_t last_feed;
        float rate[3] = {mg[0] / HOS_MOTION_TAU - motion.bias[0], -mg[2] / HOS_MOTION_TAU - motion.bias[1],
                         mg[1] / HOS_MOTION_TAU - motion.bias[2]};
        float direction[9];
        hos_motion_direction(motion.quat, direction);
        const float up[3] = {direction[2], direction[5], direction[8]};
        const int touched = motion_touched(src, hid_pad);
        hos_gyro_aim_feed(rate, up, touched, fresh || !last_feed ? 0 : (now - last_feed) / 1e9);
        last_feed = now;
    }
    motion_calibration_complete(src_name);
    if (!motion_warned && motion.learned_t <= 0 && now - motion_start_ns > 30000000000LL) {
        motion_warned = 1;   /* (a pad noisier than the stillness test allows: its drift is never taken off) */
        hos_log("hid: motion: \"%s\" has not been set down yet, so its gyroscope's drift is not learned: set it on a "
                "table for a second (if it is on a table and this stays, its sensor may be noisier than the stillness "
                "test allows)", src_name);
    }
    if (debug && now >= motion_log_ns) {   /* (twice a second: what the game gets) */
        motion_log_ns = now + 500000000LL;
        hos_log("hid: motion: accel (%+.2f, %+.2f, %+.2f) G, gyro (%+.3f, %+.3f, %+.3f) turns/s, direction rows "
                "(%+.2f %+.2f %+.2f / %+.2f %+.2f %+.2f / %+.2f %+.2f %+.2f), bias (%+.4f, %+.4f, %+.4f)", motion.out.accel[0],
                motion.out.accel[1], motion.out.accel[2], motion.out.gyro[0], motion.out.gyro[1], motion.out.gyro[2],
                motion.out.direction[0], motion.out.direction[1], motion.out.direction[2], motion.out.direction[3],
                motion.out.direction[4], motion.out.direction[5], motion.out.direction[6], motion.out.direction[7],
                motion.out.direction[8], motion.bias[0], motion.bias[1], motion.bias[2]);
    }
    HosMotionSample r;
    r.st = motion.out;
    /* (the time since the reading before, capped as the filter caps it: a stalled pad's next reading is no jump; a VR
       controller's, the poses' own time its turn was taken over) */
    r.dt_ns = hos_motion_sample_ns(fresh, now - motion_reading_ns, vr_read ? vr_dt : 0);
    motion_reading_ns = now;
    (void)motion_history_publish(r, custom_at_read, acquire_epoch, fresh, now, vr_read ? vr_hand + 1 : 0, vr_pose_ns);
}

/* (longshot) a pad's input at this poll: its buttons (bits 0 to 31), which way its sticks are pushed once halfway (a worn
   one drifts in and out of the dead zone by itself) and which of its triggers press. One that changed marks it the pad
   used last, which gives the motion and names the Controller page's back buttons */
static void pad_used(int i, uint64_t buttons, const int32_t v[4], const int pull[2], int64_t now) {
    uint64_t sig = buttons;
    for (int k = 0; k < 4; k++) sig |= (uint64_t)(v[k] > 16384 ? 1 : v[k] < -16384 ? 2 : 0) << (32 + 2 * k);
    for (int t = 0; t < 2; t++) sig |= (uint64_t)HOS_PAD_TRIGGER_PRESSED(pull[t]) << (40 + t);
    if (sig != pads[i].input_sig) pads[i].input_sig = sig, pads[i].used_ns = now;
}

/* (longshot) a motion-only pad's own presses (host/steam_pads.h): they are not the game's input, but they still mark it
   the pad used last, which motion_poll reads motion from */
static void motion_only_used(int i, int64_t now) {
    const int z = HOS_SETTING(stick_dead_zone_percent, 20);   /* (the menu's Stick dead zone, in percent) */
    uint64_t sig = 0;
    for (int k = BTN_A; k <= BTN_RIGHT; k++)
        if (hos_sdl_pad_button(pads[i].gc, k)) sig |= 1ULL << k;
    int32_t v[4];
    hos_filter_stick(hos_sdl_pad_axis(pads[i].gc, AX_LX), hos_sdl_pad_axis(pads[i].gc, AX_LY), z, v);
    hos_filter_stick(hos_sdl_pad_axis(pads[i].gc, AX_RX), hos_sdl_pad_axis(pads[i].gc, AX_RY), z, v + 2);
    const int pull[2] = {hos_sdl_pad_axis(pads[i].gc, AX_LT), hos_sdl_pad_axis(pads[i].gc, AX_RT)};
    pad_used(i, sig, v, pull, now);
}

/* ---- (longshot) what plays each pad's vibration (host/vibration.h); RenHDrum's backends are host/rumble_renhdrum.c ---- */
static int vib_force = -1;   /* HOS_RUMBLE_BACKEND, read once */
/* RenHDrum for a pad of this kind: set up (once) only for a pad it would play */
static int vib_rh_for(int kind) {
    if (vib_force == VIB_FORCE_HD || vib_force == VIB_FORCE_MOTORS || kind == VIB_PAD_OTHER || kind == VIB_PAD_DECK) return 0;
    return rh_load();
}
/* what played pad i lets go of it, and its motors are stopped (whatever plays next sends what is playing) */
static void vib_leave(int i, int64_t now) {
    (void)now;
    void *gc = pads[i].gc;
    switch (pads[i].vib) {
    case VIB_RH_DS_USB: rh_usb_close(gc); break;
    case VIB_RH_DS_BT: rh_bt_close(gc); break;
    case VIB_RH_XBOX:
        rh_pad_close(gc);
        hos_sdl_pad_rumble_triggers(gc, 0, 0, 0);
        break;
    case VIB_RH_SWITCH:
        rh_pad_close(gc);
        /* fall through */
    case VIB_HD:
        if (pads[i].hd_ever) {
            uint8_t neutral[4], packet[HD_RUMBLE_PACKET_SIZE];
            hd_rumble_neutral(neutral);
            hd_rumble_packet(HD_RUMBLE_PRO, neutral, neutral, packet);
            hos_sdl_pad_effect(gc, packet, sizeof packet);
            memcpy(pads[i].hd_sent, packet, sizeof packet);
        }
        break;
    case VIB_RH_STEAM: rh_steam_close(); break;
    case VIB_RH_SWITCH2: rh_pad_close(gc); break;
    case VIB_DECK: {   /* (silence now, not when the builder's last tone runs out) */
        static const float rest[8] = {0, 160, 0, 320, 0, 160, 0, 320};
        hos_sdl_pad_deck_haptics(gc, rest, 0);
        pads[i].deck_percent = -1, pads[i].deck_ns = 0;
        break;
    }
    default: break;
    }
    if (pads[i].vib >= 0) hos_sdl_pad_rumble(gc, 0, 0, 0);
    pads[i].rumble_lo = pads[i].rumble_hi = 0, pads[i].rumble_ns = 0;
    pads[i].hd_ever = 0;
    memset(pads[i].four, 0, sizeof pads[i].four), pads[i].four_ns = 0;
    pads[i].vib = -1;
}
/* (longshot) a DualSense's light bar following Link (game_pad_light; rgb NULL: leave it, or give back SDL's blue) and its
   microphone light breathing on a battery of 20 % or less: each sent only when it changes, as part of the pad's effects
   block, and only given back where we changed it */
static void lights_send(int i, const uint8_t *rgb, int mic) {
    static const uint8_t base[3] = {0, 0, 64};   /* (SDL's colour for the first player) */
    uint8_t block[47] = {0};
    /* (nothing to show: the pad's colour is left as it is until a flash or a breath, and goes back after one) */
    if (rgb && !memcmp(rgb, base, 3)) rgb = NULL;
    const uint8_t *want = rgb ? rgb : pads[i].bar_told ? base : NULL;
    if (want && (!pads[i].bar_told || memcmp(want, pads[i].bar, 3))) {
        block[1] |= 0x04;
        memcpy(block + 44, want, 3);
    }
    if (mic != pads[i].mic && (mic || pads[i].mic_told)) {
        block[1] |= 0x01;
        block[8] = (uint8_t)mic;
    }
    if (!block[1] || !hos_sdl_pad_effect(pads[i].gc, block, sizeof block)) return;
    if (block[1] & 0x04) memcpy(pads[i].bar, want, 3), pads[i].bar_told = rgb != NULL;
    if (block[1] & 0x01) pads[i].mic = (uint8_t)mic, pads[i].mic_told = mic != 0;
}
static void lights_poll(int i, int on, const uint8_t *rgb, int64_t now) {
    if (pads[i].vib_kind != VIB_PAD_DUALSENSE || pads[i].vendor != 0x054c || pads[i].virtual_pad || pads[i].steam ||
        !hos_sdl_pad_has_effect() || now < pads[i].light_ns)
        return;
    pads[i].light_ns = now + 20000000LL;
    int mic = 0;
    if (on) {   /* (on at 20 % or less on its battery, off above 25 %, on a cable or not known) */
        const int battery = hos_sdl_pad_battery(pads[i].gc);
        mic = battery < 0 || battery > 25 ? 0 : battery <= 20 ? 2 : pads[i].mic;
    }
    lights_send(i, on ? rgb : NULL, mic);
}
/* (longshot) the Steam Deck's built-in controls found by the builder for their haptics (build_core::deck_haptics): -1 not
   asked yet, 0 not (yet), 1 found; asked again every 2 s until found, with the game's rest (nothing plays) */
static int deck_found = -1;
static int64_t deck_next_ns;
static int deck_ask(void *gc, int64_t now) {
    if (deck_found != 1 && now >= deck_next_ns) {
        static const float rest[8] = {0, 160, 0, 320, 0, 160, 0, 320};
        const int r = hos_sdl_pad_deck_haptics(gc, rest, 100);
        if (r != deck_found && r == 1) hos_log("vibration: the builder found the Steam Deck's built-in controls for their haptics");
        deck_found = r == 1;
        deck_next_ns = now + 2000000000LL;
    }
    return deck_found == 1;
}
static void vib_choose(int i, int mode, int64_t now) {
    void *gc = pads[i].gc;
    /* (Steam's stand-in learns its handle and the pad behind it after it opens: the Deck's controls by the ids it gives
       now, whatever it was taken for at open, its old backend let go first) */
    if (!pads[i].steam) pads[i].steam = hos_sdl_pad_steam_handle(gc);
    if (pads[i].steam && pads[i].vib_kind != VIB_PAD_DECK &&
        vibration_steam_deck(hos_sdl_pad_vendor(gc), hos_sdl_pad_product(gc))) {
        vib_leave(i, now);
        pads[i].vib_kind = VIB_PAD_DECK;
    }
    const int kind = pads[i].vib_kind;
    /* (Xbox direct rumble turned on or off: motors stopped and the pad opened again, neither mix's values left on) */
    const int direct = HOS_SETTING(xbox_rumble_direct, 0) != 0;
    if (pads[i].vib == VIB_RH_XBOX && pads[i].xbox_direct != direct) vib_leave(i, now);
    pads[i].xbox_direct = (uint8_t)direct;
    /* (one that stopped playing: let go, and chosen again below) */
    if (pads[i].vib == VIB_RH_DS_USB && !rh_usb_plays(gc)) {
        hos_log("vibration: the DualSense's sound card went away: its motors until it is back");
        vib_leave(i, now);
        pads[i].usb_token = -1, pads[i].usb_next_look = now + 2000000000LL;
    } else if (pads[i].vib == VIB_RH_DS_BT && !rh_bt_plays(gc)) {
        vib_leave(i, now);
        pads[i].vib_failed = VIB_RH_DS_BT, pads[i].vib_retry_ns = now + 10000000000LL;
    } else if (pads[i].vib == VIB_RH_STEAM && !rh_steam_alive()) {
        vib_leave(i, now);
        pads[i].vib_failed = VIB_RH_STEAM, pads[i].vib_retry_ns = now + 30000000000LL;
    }
    const int hd = !pads[i].virtual_pad && !pads[i].steam &&
                   pads[i].hd_kind != HD_RUMBLE_NONE && pads[i].hd != HD_RUMBLE_OFF;
    int eligible = 1;
    if (kind == VIB_PAD_SWITCH)
        eligible = hd && pads[i].hd_kind == HD_RUMBLE_PRO &&
                   vibration_switch_pro(pads[i].vendor, pads[i].product, pads[i].virtual_pad, pads[i].steam != 0);
    else if (kind == VIB_PAD_XBOX)
        eligible = pads[i].vendor == 0x045e;
    const int rh = eligible && vib_rh_for(kind);
    int ds_usb = 0, ds_hid = 0;
    if (rh && kind == VIB_PAD_DUALSENSE && mode == VIB_MODE_AUTO) {
        if (rh_usb_owns(gc)) ds_usb = 1;
        else if (rh_usb_room() && pads[i].wireless != 1) {
            if (now >= pads[i].usb_next_look) {
                pads[i].usb_token = rh_usb_find(gc), pads[i].usb_next_look = now + 2000000000LL;
            }
            ds_usb = pads[i].usb_token >= 0;
        }
        ds_hid = rh_bt_owns(gc) || (rh_bt_room() && hos_sdl_pad_hid_can(gc));
    } else if (rh && kind == VIB_PAD_STEAM && mode == VIB_MODE_AUTO) {   /* (its grips: its HID device, one pad at a time) */
        void *owner = rh_steam_owner();
        ds_hid = owner == gc || (!owner && hos_sdl_pad_hid_can(gc));
    } else if (kind == VIB_PAD_DECK && mode == VIB_MODE_AUTO && vib_force != VIB_FORCE_MOTORS) {
        ds_hid = deck_ask(gc, now);   /* (the builder's writer on the Deck's own node) */
    }
    int want = vibration_pick(mode, vib_force, kind, pads[i].wireless, hd, rh, ds_usb, ds_hid);
    /* (a Switch 2 Pro through RenHDrum's HD Rumble 2: experimental, so asked for) */
    if (mode == VIB_MODE_AUTO && pads[i].hd != HD_RUMBLE_OFF && vibration_switch2_pro(pads[i].vendor, pads[i].product) &&
        env_on("HOS_SWITCH2_HD") && vib_force != VIB_FORCE_MOTORS && vib_force != VIB_FORCE_HD && rh_load())
        want = VIB_RH_SWITCH2;
    if (want == pads[i].vib_failed && now < pads[i].vib_retry_ns) want = VIB_MOTORS;   /* (it would not open: not yet) */
    if (want == pads[i].vib) return;
    vib_leave(i, now);
    int ok = 1;
    if (want == VIB_RH_DS_USB) ok = rh_usb_open(gc, pads[i].usb_token);
    else if (want == VIB_RH_DS_BT) ok = rh_bt_open(gc);
    else if (want == VIB_RH_STEAM) ok = rh_steam_open(gc, pads[i].product == VIB_STEAM_CABLE);
    else if (want == VIB_RH_XBOX || want == VIB_RH_SWITCH || want == VIB_RH_SWITCH2)
        /* (an Xbox pad SDL cannot classify is paced as on Bluetooth, as RenHDrum's guide says; a Switch pad as before) */
        ok = rh_pad_open(gc, want, want == VIB_RH_XBOX ? pads[i].wireless != 0 : pads[i].wireless == 1,
                         pads[i].hd_kind == HD_RUMBLE_PRO);
    if (!ok) {
        pads[i].vib_failed = (int8_t)want, pads[i].vib_retry_ns = now + 5000000000LL;
        want = VIB_MOTORS;
    }
    if (want != VIB_MOTORS || pads[i].vib_kind != VIB_PAD_OTHER)
        hos_log("vibration: \"%s\": %s", hos_sdl_pad_name(gc),
                want == VIB_NONE ? "off" : want == VIB_MOTORS ? "its motors" : want == VIB_HD ? "its own HD rumble" :
                want == VIB_RH_DS_USB ? "fine haptics on its cable (RenHDrum)" :
                want == VIB_RH_DS_BT ? "fine haptics over Bluetooth (RenHDrum)" :
                want == VIB_RH_XBOX ? "four motors (RenHDrum)" :
                want == VIB_RH_STEAM ? "its grips (RenHDrum, experimental)" :
                want == VIB_DECK ? "the Steam Deck's trackpad haptics, each side at its own pitch" : "HD rumble (RenHDrum)");
    pads[i].vib = (int8_t)want;
}
/* an Xbox pad's four motors (RenHDrum): sent when RenHDrum says, and every 100 ms while they turn
   (SDL's trigger rumble expires after 200 ms) */
static void four_poll(int i, int64_t now) {
    uint16_t m[4];
    int due = rh_xbox_poll(pads[i].gc, now, m);
    if (!due) {
        if (!(pads[i].four[0] | pads[i].four[1] | pads[i].four[2] | pads[i].four[3]) || now - pads[i].four_ns < 100000000LL)
            return;
        memcpy(m, pads[i].four, sizeof m);
    }
    const int on = m[0] || m[1] || m[2] || m[3];
    hos_sdl_pad_rumble(pads[i].gc, m[0], m[1], on ? 1000 : 0);
    hos_sdl_pad_rumble_triggers(pads[i].gc, m[2], m[3], on ? 200 : 0);
    memcpy(pads[i].four, m, sizeof m), pads[i].four_ns = now;
}

/* (longshot) the Steam Deck's trackpad haptics (VIB_DECK): the game's values to the builder when they or the strength
   change, and every 50 ms while they play (the builder lets values go 200 ms after the last, a tone 150 ms later). The Deck's controls no
   longer found: their motors (Steam's) from here, asked again in 5 s */
static int deck_haptics_poll(int i, const float v[8], int strength, int64_t now) {
    const int on = v[0] > 0.0f || v[2] > 0.0f || v[4] > 0.0f || v[6] > 0.0f;
    if (!memcmp(v, pads[i].deck_sent, sizeof pads[i].deck_sent) && strength == pads[i].deck_percent &&
        (!on || now - pads[i].deck_ns < 50000000LL))
        return 1;
    const int r = hos_sdl_pad_deck_haptics(pads[i].gc, v, strength);
    memcpy(pads[i].deck_sent, v, sizeof pads[i].deck_sent);
    pads[i].deck_percent = strength, pads[i].deck_ns = now;
    if (r == 1) return 1;
    hos_log("vibration: the Steam Deck's haptics are no longer played (%s); its motors instead", r ? "refused" : "its controls not found");
    deck_found = 0, deck_next_ns = now + 5000000000LL;
    pads[i].vib = VIB_MOTORS;
    pads[i].vib_failed = VIB_DECK, pads[i].vib_retry_ns = now + 5000000000LL;
    return 0;
}

/* A Switch 2 Pro's HD Rumble 2 (RenHDrum paces it); a report the builder or SDL refuses: its motors from here on */
static int switch2_poll(int i, int64_t now) {
    uint8_t report[64];
    if (rh_switch2_poll(pads[i].gc, now, report) && !hos_sdl_pad_effect(pads[i].gc, report, sizeof report)) {
        hos_log("vibration: \"%s\": its HD Rumble 2 report was refused; its motors instead", hos_sdl_pad_name(pads[i].gc));
        vib_leave(i, now);
        pads[i].hd = HD_RUMBLE_OFF;
        pads[i].vib = VIB_MOTORS;
        /* (RenHDrum's Switch packets would be picked next, which the builder refuses for it too: not again) */
        pads[i].vib_failed = VIB_RH_SWITCH, pads[i].vib_retry_ns = INT64_MAX;
        return 0;
    }
    return 1;
}

/* Stock SDL does not refresh raw wired Switch reports. The core already schedules Bluetooth resends. */
static int switch_poll(int i, int64_t now, int strength) {
    void *gc = pads[i].gc;
    uint8_t *packet = pads[i].rh_switch_packet;
    const int fresh = rh_switch_poll(gc, now, packet);
    uint8_t output[HD_RUMBLE_PACKET_SIZE];
    if (fresh || pads[i].hd_ever) {
        memcpy(output, packet, sizeof output);
        hd_rumble_scale_standard(output + 2, strength);
        hd_rumble_scale_standard(output + 6, strength);
        if (pads[i].wireless == 1) {
            if (!fresh) return 1;
        } else if (pads[i].hd_ever) {
            const int64_t elapsed = now - pads[i].hd_ns;
            const int changed = memcmp(output + 2, pads[i].hd_sent + 2, sizeof output - 2) != 0;
            /* Keep resends and new wired packets at least one core USB interval apart. */
            if (elapsed < 15000000LL ||
                (!changed && (hd_rumble_silent(output) || elapsed < HD_RUMBLE_REFRESH_NS)))
                return 1;
        }
        if (!hos_sdl_pad_effect(gc, output, sizeof output)) {
            hos_log("vibration: \"%s\": SDL refused the Switch rumble report; its motors instead", hos_sdl_pad_name(gc));
            pads[i].hd_ever = 0;   /* the effect call just refused this pad */
            vib_leave(i, now);
            pads[i].hd = HD_RUMBLE_OFF;
            pads[i].vib = VIB_MOTORS;
            return 0;
        }
        memcpy(pads[i].hd_sent, output, sizeof output);
        pads[i].hd_ever = 1;
        pads[i].hd_ns = now;
    }
    return 1;
}

static void pad_log_disconnect(const char *name, int32_t id, uint32_t serial, int wireless,
                               int64_t opened_ns, int64_t now, int remote) {
    const int64_t dur_ns = now > opened_ns ? now - opened_ns : 0;
    hos_log("hid: controller \"%.128s\" disconnected (%s); id=%d; serial=%u; transport=%s; connected=%.1fs",
            name ? name : "?", remote ? "SDL in the builder" : "SDL",
            (int)id, (unsigned)serial, hos_sdl_pad_transport(wireless), (double)dur_ns / 1e9);
}

/* Rate-limited open-failure log per SDL joystick id: logs immediately on first failure, then at most once per 30 s. */
#define PAD_OPEN_FAIL_CAP 8
#define PAD_OPEN_FAIL_COOLDOWN_NS 30000000000LL
static struct { int32_t id; int64_t next_ns; uint32_t suppressed; } pad_open_fail[PAD_OPEN_FAIL_CAP];
static int64_t pad_open_fail_overflow_next_ns;
static uint32_t pad_open_fail_overflow_suppressed;
static void pad_log_open_failure(int32_t id, int open_what, int64_t now, int remote, const char *err) {
    int slot = -1, oldest = 0;
    for (int i = 0; i < PAD_OPEN_FAIL_CAP; i++) {
        if (pad_open_fail[i].next_ns && pad_open_fail[i].id == id) { slot = i; break; }
        if (!pad_open_fail[i].next_ns && slot < 0) slot = i;
        if (pad_open_fail[i].next_ns < pad_open_fail[oldest].next_ns) oldest = i;
    }
    const char *why = err && *err ? err : "unknown";
    if (slot < 0) {
        if (now < pad_open_fail[oldest].next_ns) {
            if (pad_open_fail_overflow_next_ns && now < pad_open_fail_overflow_next_ns) {
                pad_open_fail_overflow_suppressed++;
                return;
            }
            const uint32_t suppressed = pad_open_fail_overflow_suppressed;
            pad_open_fail_overflow_next_ns = now + PAD_OPEN_FAIL_COOLDOWN_NS;
            pad_open_fail_overflow_suppressed = 0;
            if (suppressed)
                hos_log("hid: failed to open controller id=%d (open=%d, %s): %.256s (%u overflow suppressed)",
                        (int)id, open_what, remote ? "SDL in the builder" : "SDL", why, (unsigned)suppressed);
            else
                hos_log("hid: failed to open controller id=%d (open=%d, %s): %.256s (open-failure table full)",
                        (int)id, open_what, remote ? "SDL in the builder" : "SDL", why);
            return;
        }
        slot = oldest;
    }
    if (pad_open_fail[slot].next_ns && pad_open_fail[slot].id == id && now < pad_open_fail[slot].next_ns) {
        pad_open_fail[slot].suppressed++;
        return;
    }
    const uint32_t suppressed =
        (pad_open_fail[slot].next_ns && pad_open_fail[slot].id == id) ? pad_open_fail[slot].suppressed : 0;
    pad_open_fail[slot].id = id;
    pad_open_fail[slot].next_ns = now + PAD_OPEN_FAIL_COOLDOWN_NS;
    pad_open_fail[slot].suppressed = 0;
    if (suppressed)
        hos_log("hid: failed to open controller id=%d (open=%d, %s): %.256s (%u suppressed)",
                (int)id, open_what, remote ? "SDL in the builder" : "SDL", why, (unsigned)suppressed);
    else
        hos_log("hid: failed to open controller id=%d (open=%d, %s): %.256s",
                (int)id, open_what, remote ? "SDL in the builder" : "SDL", why);
}

/* (longshot) Pad i's trigger t (0 left, 1 right) at its reading a (SDL's 0 to 32767): what it gives the game, a, or 0
   until it counts. It counts once it has read let go (8000 or below) for a second without a break since the pad was
   opened, as a stick steers once seen at rest. A device whose trigger reads held for good held ZL and ZR from every pad
   (#2327: a ShanWan USB receiver, 2563:0575), kept the Controls page from listening for a binding (it waits for every
   input to be let go) and, once the Insert menu closed, kept the player's own triggers from the game (nn_hid.c: an
   input down at the close waits to be let go). One let-go reading was not enough: with that receiver plugged in,
   "seen let go once" still let its triggers through (a let-go reading as it opens, or for a moment now and then). A
   real trigger rests when its pad opens, so it counts after a second. The log says, once each: still not counting 3 s
   after the pad opened, counting after that, and held 30 s without a break once it counts, with the pad's name and the
   reading; and, at debug, its first reading and its first changes between let go and held, so a log shows how a
   device's trigger reads. */
#define TRIGGER_REST_NS 1000000000LL
enum { TRIG_SAID_HELD = 1, TRIG_SAID_COUNTS = 4, TRIG_SAID_LONG = 16 };   /* (<< t: the left's bit, then the right's) */
static int trigger_pull(int i, int t, int a, int64_t now) {
    const char *side = t ? "right" : "left";
    const int held = HOS_PAD_TRIGGER_PRESSED(a);
    if (!pads[i].trig_changes[t] || (held != (pads[i].trig_held_ns[t] != 0) && pads[i].trig_changes[t] < 9)) {
        pads[i].trig_changes[t]++;
        hos_log_at(HOS_LOG_DEBUG, "hid: \"%s\": its %s trigger reads %d of 32767 (%s), %.3f s after it was opened",
                   hos_sdl_pad_name(pads[i].gc), side, a, held ? "held" : "let go",
                   (double)(now - pads[i].opened_ns) / 1e9);
    }
    if (held) {
        pads[i].trig_rest_ns[t] = 0;
        if (!pads[i].trig_held_ns[t]) pads[i].trig_held_ns[t] = now;
    } else {
        pads[i].trig_held_ns[t] = 0;
        if (!pads[i].trig_rest_ns[t]) pads[i].trig_rest_ns[t] = now;
        if (now - pads[i].trig_rest_ns[t] >= TRIGGER_REST_NS) pads[i].rested |= 1u << (AX_LT + t);
    }
    const int counts = pads[i].rested >> (AX_LT + t) & 1;
    if (!counts && now - pads[i].opened_ns >= 3000000000LL && !(pads[i].trig_said & TRIG_SAID_HELD << t)) {
        pads[i].trig_said |= TRIG_SAID_HELD << t;
        hos_log("hid: \"%s\": its %s trigger reads %d of 32767 and has not read let go for a second since it was "
                "opened, so it does not count until it does", hos_sdl_pad_name(pads[i].gc), side, a);
    }
    if (counts && (pads[i].trig_said & TRIG_SAID_HELD << t) && !(pads[i].trig_said & TRIG_SAID_COUNTS << t)) {
        pads[i].trig_said |= TRIG_SAID_COUNTS << t;
        hos_log("hid: \"%s\": its %s trigger has read let go for a second (%d of 32767): it counts from now",
                hos_sdl_pad_name(pads[i].gc), side, a);
    }
    if (counts && pads[i].trig_held_ns[t] && now - pads[i].trig_held_ns[t] >= 30000000000LL &&
        !(pads[i].trig_said & TRIG_SAID_LONG << t)) {
        pads[i].trig_said |= TRIG_SAID_LONG << t;
        hos_log("hid: \"%s\": its %s trigger has read held (%d of 32767) for 30 s without a break",
                hos_sdl_pad_name(pads[i].gc), side, a);
    }
    return counts ? a : 0;
}

/* one poll: controllers plugged in or gone (each second), then every open one's buttons, sticks and rumble */
static void pads_poll(void) {
    static int64_t next_scan = 0;
    if (vib_force < 0) vib_force = vibration_force(getenv("HOS_RUMBLE_BACKEND"));
    hos_sdl_pads_update();
        const int64_t now = hos_now_ns();
        if (now >= next_scan || game_builder_pads_remote()) {   /* new controllers (and ones that went away) */
            next_scan = now + 1000000000LL;
            for (int i = 0; i < MAX_PADS; i++)
                if (pads[i].gc && !hos_sdl_pad_connected(pads[i].gc)) {
                    pad_log_disconnect(hos_sdl_pad_name(pads[i].gc), pads[i].id, pads[i].serial,
                                       pads[i].wireless, pads[i].opened_ns, now, game_builder_pads_remote());
                    hos_pad_speaker_forget(pads[i].gc);
                    vib_leave(i, now);   /* (longshot) what played its vibration lets go of it first */
                    hos_sdl_pad_close(pads[i].gc);
                    pads[i].gc = NULL;
                    pads[i].rumble_lo = pads[i].rumble_hi = 0;
                    pads[i].rumble_ns = 0;
                    pads[i].motion = pads[i].motion_on = pads[i].motion_enabled = 0;
                    pads[i].motion_retry_ns = pads[i].motion_on_ns = pads[i].motion_rearm_ns = 0;
                    pads[i].motion_live = 0;
                }
            int32_t ids[32];
            int opens[32];
            const int nj = hos_sdl_pads_list(ids, opens, 32);
            for (int j = 0; j < nj; j++) {
                const int32_t id = ids[j];
                int have = 0, slot = -1;
                for (int i = 0; i < MAX_PADS; i++) {
                    if (pads[i].gc && pads[i].id == id) have = 1;
                    if (!pads[i].gc && slot < 0) slot = i;
                }
                if (have || slot < 0) continue;
                void *gc = hos_sdl_pad_open(opens[j]);
                if (!gc) {
                    const int remote = game_builder_pads_remote();
                    pad_log_open_failure(id, opens[j], now, remote, remote ? "builder open failed" : hos_sdl_error());
                    continue;
                }
                for (int i = 0; i < PAD_OPEN_FAIL_CAP; i++)
                    if (pad_open_fail[i].next_ns && pad_open_fail[i].id == id) pad_open_fail[i].next_ns = 0;
                pads[slot].gc = gc;
                pads[slot].id = hos_sdl_pad_id(gc);
                pads[slot].virtual_pad = hos_sdl_pad_virtual(id, opens[j]);
                pads[slot].rumble_lo = pads[slot].rumble_hi = 0;
                pads[slot].rumble_ns = 0;
                hd_open(slot, gc);
                /* (longshot) what plays its vibration is chosen by the poll below (host/vibration.h) */
                pads[slot].vib = -1, pads[slot].vib_failed = -1, pads[slot].vib_retry_ns = 0;
                pads[slot].usb_token = -1, pads[slot].usb_next_look = 0;
                pads[slot].bar_told = pads[slot].mic = pads[slot].mic_told = 0, pads[slot].light_ns = 0;
                pads[slot].touch_was = pads[slot].touch_press = 0;
                memset(pads[slot].deck_sent, 0, sizeof pads[slot].deck_sent);
                pads[slot].deck_percent = -1, pads[slot].deck_ns = 0;
                pads[slot].product = hos_sdl_pad_product(gc);
                pads[slot].vib_kind = (int8_t)vibration_pad_kind(pad_types_sdl(), hos_sdl_pad_type(gc), hos_sdl_pad_name(gc),
                                                                 hos_sdl_pad_vendor(gc), pads[slot].product);
                pads[slot].wireless = (int8_t)hos_sdl_pad_wireless(gc);
                pads[slot].motion = hos_sdl_pad_has_sensor(gc, HOS_SDL_SENSOR_GYRO) && hos_sdl_pad_has_sensor(gc, HOS_SDL_SENSOR_ACCEL);
                pads[slot].motion_on = pads[slot].motion_enabled = 0;
                pads[slot].motion_retry_ns = 0;
                pads[slot].motion_on_ns = pads[slot].motion_rearm_ns = 0;
                pads[slot].motion_live = 0;
                pads[slot].used_ns = now, pads[slot].input_sig = 0;   /* (just connected: the one about to be used) */
                pads[slot].rested = 0;
                memset(pads[slot].held, 0, sizeof pads[slot].held);
                pads[slot].opened_ns = now;
                pads[slot].trig_held_ns[0] = pads[slot].trig_held_ns[1] = 0;
                pads[slot].trig_rest_ns[0] = pads[slot].trig_rest_ns[1] = 0;
                pads[slot].trig_said = 0;
                pads[slot].trig_changes[0] = pads[slot].trig_changes[1] = 0;
                pads[slot].serial = ++pads_opened;
                pads[slot].has_bias = 0;
                pads[slot].vendor = hos_sdl_pad_vendor(gc);
                pads[slot].product = hos_sdl_pad_product(gc);
                pads[slot].steam = hos_sdl_pad_steam_handle(gc);
                pads[slot].motion_only = 0;   /* (the poll below decides, and says so) */
                hos_sdl_pad_log_connection(gc, &(HosSdlPadDiag){
                    pads[slot].id, pads[slot].serial, pads[slot].vendor, pads[slot].product,
                    pads[slot].wireless, pads[slot].virtual_pad, hos_sdl_pad_type(gc), pads[slot].vib_kind,
                    hos_sdl_pad_battery(gc), pads[slot].motion, pads[slot].steam != 0,
                });
            }
            {   /* (longshot) the controller speaker follows the DualSense that is open (host/pad_speaker.c) */
                void *dualsense = NULL;
                int wired = 0;
                /* Prefer the first known wired pad; otherwise try the first with an unknown transport. */
                for (int i = 0; i < MAX_PADS; i++) {
                    const char *name = pads[i].gc ? hos_sdl_pad_name(pads[i].gc) : NULL;
                    if (!name || pads[i].vendor != 0x054c || (!strstr(name, "DualSense") && !strstr(name, "PS5"))) continue;
                    const int wireless = hos_sdl_pad_wireless(pads[i].gc);
                    if (wireless == 0) { dualsense = pads[i].gc; wired = 1; break; }
                    if (wireless < 0 && !dualsense) { dualsense = pads[i].gc; wired = 1; }
                }
                if (rh_usb_owner()) dualsense = rh_usb_owner(), wired = 1;   /* (the first cable stream's: they follow it) */
                if (!dualsense) dualsense = rh_bt_owner();   /* (over Bluetooth, through RenHDrum's reports) */
                hos_pad_speaker_pad(dualsense, wired);
                /* (headphones in any other Bluetooth DualSense's jack too: the builder reads each pad's, where our own
                   reader holds one pad's at a time) */
                if (game_builder_pads_remote())
                    for (int i = 0; i < MAX_PADS; i++)
                        if (pads[i].gc && rh_bt_owns(pads[i].gc) && !(pads[i].gc == dualsense && !wired))
                            rh_bt_jack(pads[i].gc, hos_sdl_pad_headphones(pads[i].gc) > 0);
            }
        }
        uint64_t b = 0;
        int32_t s[4] = {0};
        int count = 0;
        const VibNow vn = vib_now(now);
        int strength = vn.strength, mode = vn.mode;
        const int testing = vn.testing, modding = vn.modding;
        const uint16_t mod_level = vn.mod_level;
        uint16_t motors[2];
        /* (RenHDrum's backends: the test, a side gone quiet, the strength, and the Controls page's DualSense HD Haptics) */
        headset_rumble(now, &vn);   /* (longshot) the headset's controllers, as the pads: the game's vibration */
        rh_tick(now, testing, modding ? mod_level / 65535.0f : -1.0f, strength,
                strength * hos_pad_speaker_pad_rumble_percent(rh_usb_owner()) / 100,
                HOS_SETTING(dualsense_hd_haptics, 1) != 0);
        const RhOptions options = {
            HOS_SETTING(dualsense_crisp_notes, 1) != 0, HOS_SETTING(rumble_low_boost, 0),
            HOS_SETTING(xbox_rumble_direct, 0) != 0,    strength,
            HOS_SETTING(xbox_rumble_detail, 50),        HOS_SETTING(xbox_rumble_accents, 50),
            HOS_SETTING(xbox_trigger_mix, 20)};
        rh_options(&options);
        const int lights = HOS_SETTING(dualsense_light_bar, 1) != 0;
        uint8_t rgb[3];
        const int have_rgb = lights && game_pad_light(rgb);
        const int zones = HOS_SETTING(touchpad_map_pause, 0) != 0;
        int pulled = 0, presses = 0;   /* (R2's deepest pull; the touchpad's Map and Pause) */
        /* (game-aware R2: what Link holds on ZR, host/rumble_renhdrum.c's trigger director; let go in the Insert menu) */
        static int hits;   /* (Link's hits so far: kept through a menu, so none pulses on the way back) */
        RhGame aim = {HOS_SETTING(dualsense_hd_triggers, 1) != 0, 1, RENHDRUM_ITEM_NONE, -1, 0};
        if (aim.aware && !hos_input_held()) {
            int item = 0, ammo = -1;
            if (game_trigger_state(&item, &ammo, &hits)) aim.quiet = 0, aim.item = item, aim.ammo = ammo;
            static int said = -1;   /* (what is on ZR, for a report: when it changes, in play) */
            if (!aim.quiet && aim.item != said) {
                said = aim.item;
                hos_log_at(HOS_LOG_DEBUG, "vibration: R2: RenHDrum item %d on ZR, ammunition %d", aim.item, aim.ammo);
            }
        }
        rumble_strength(testing ? 0xC000 : modding ? mod_level : (uint16_t)rumble_low,
                        testing ? 0xC000 : modding ? mod_level : (uint16_t)rumble_high, strength, motors);
        uint8_t side[3][4];   /* (the HD rumble pads': each side's bytes, then both merged for a single Joy-Con) */
        float deck_v[8];      /* (longshot) the Deck's haptics: each side's value as the game gave it */
        {
            float hv[2][4], felt[3][4];
            int64_t hv_ns[2];
            AcquireSRWLockShared(&hd_lock);
            memcpy(hv, hd_values, sizeof hv);
            memcpy(hv_ns, hd_values_ns, sizeof hv_ns);
            ReleaseSRWLockShared(&hd_lock);
            if (testing) hv[0][0] = hv[0][2] = hv[1][0] = hv[1][2] = 0.5f;   /* (HD rumble pads: both bands, at their frequencies) */
            memcpy(deck_v, hv, sizeof deck_v);
            /* (a side the game stopped sending to, 250 ms on, as RenHDrum's RH_STALE_NS: silent, so a stalled game
               leaves the Deck still though the poll goes on) */
            for (int k = 0; k < 2; k++)
                if (now - hv_ns[k] > 250000000LL) deck_v[k * 4] = deck_v[k * 4 + 2] = 0.0f;
            /* (the test, and a mod's rumble over the game's: the same tone on both pads, at the game's default
               frequencies; each side's last frequency from the game would make the two pads play different tones) */
            if (testing || modding)
                for (int k = 0; k < 8; k += 4)
                    deck_v[k] = deck_v[k + 2] = testing ? 0.5f : mod_level / 65535.0f, deck_v[k + 1] = 160.0f,
                    deck_v[k + 3] = 320.0f;
            hd_rumble_felt(hv[0], felt[0]);   /* (the game's small amplitudes, as the motors get them) */
            hd_rumble_felt(hv[1], felt[1]);
            hd_rumble_encode(felt[0], strength, side[0]);
            hd_rumble_encode(felt[1], strength, side[1]);
            hd_rumble_merge(felt[0], felt[1], felt[2]);
            hd_rumble_encode(felt[2], strength, side[2]);
        }
        int stand_in = 0;   /* (longshot) a Steam stand-in pad open (host/steam_pads.h) */
        int64_t status_used = -1;   /* (longshot) the Controls page's vibration line: the pad used last */
        int status_pad = -1;
        int deck_builtin = 0;   /* (longshot) the Deck's built-in controls give gameplay input: its mouse must not */
        for (int i = 0; i < MAX_PADS; i++)
            stand_in |= pads[i].gc && steam_pads_stand_in(pads[i].vendor, pads[i].product, pads[i].steam);
        for (int i = 0; i < MAX_PADS; i++) {
            void *gc = pads[i].gc;
            if (!gc) continue;
            /* (longshot) a real Valve pad beside its Steam stand-in: its motion is read (motion_poll), its buttons and
               sticks come through the stand-in as the player's Steam layout maps them, so they are not merged twice,
               and its rumble goes through Steam too. Its own presses still mark it the pad used last, for motion */
            const int motion_only = steam_pads_motion_only(pads[i].vendor, pads[i].product, pads[i].steam, stand_in);
            if (motion_only != pads[i].motion_only) {
                pads[i].motion_only = motion_only;
                /* (its rumble goes through Steam's stand-in now: what played it here lets go, or it would play twice) */
                if (motion_only && pads[i].vib >= 0) vib_leave(i, now);
                if (motion_only && (pads[i].bar_told || pads[i].mic_told)) lights_send(i, NULL, 0);
                /* (a real Valve pad this SDL opens with no gyroscope: an SDL with no driver for it, so the loosened
                   list gives no motion, said once so the player sees why) */
                if (motion_only && !pads[i].motion)
                    hos_log("hid: \"%s\": no motion sensors through this SDL, so Motion controls can't read it; "
                            "its buttons come through Steam Input's pad", hos_sdl_pad_name(gc));
                else
                    hos_log(motion_only ? "hid: \"%s\": motion only, its buttons come through Steam Input's pad"
                                        : "hid: \"%s\": its buttons count again (no Steam Input pad is open)",
                            hos_sdl_pad_name(gc));
            }
            if (motion_only) {
                motion_only_used(i, now);
                continue;
            }
            if (steam_pads_deck_builtin(pads[i].vendor, pads[i].product, pads[i].steam)) deck_builtin = 1;
            count++;
            uint64_t sig = 0;
            for (int k = BTN_A; k <= BTN_RIGHT; k++)   /* (SDL3's gamepad buttons are in SDL2's order) */
                if (hos_sdl_pad_button(gc, k)) sig |= 1ULL << k;
            /* The paddle buttons follow MISC1 in SDL, and the triggers in HOS_PAD_*. */
            for (int k = BTN_RPADDLE1; k <= BTN_LPADDLE2; k++)
                if (hos_sdl_pad_button(gc, k)) sig |= 1ULL << (HOS_PAD_RPADDLE1 + k - BTN_RPADDLE1);
            b |= sig;
            /* (longshot) a DualShock 4's or DualSense's touchpad click: it opens the Insert menu as F1 does when it is the
               Controller menu button (api services/menu_input.rs). SDL numbers it 20, past the buttons above; an SDL without
               it answers 0 */
            if (hos_sdl_pad_button(gc, BTN_TOUCHPAD)) b |= 1ULL << HOS_PAD_TOUCHPAD;
            /* (longshot) A trigger presses once it has read let go for a second since the pad was opened (trigger_pull,
               #2327). */
            int pull[2];   /* (each trigger's axis, 0 until it counts: HD Haptics' triggers below too) */
            for (int t = 0; t < 2; t++) {
                pull[t] = trigger_pull(i, t, hos_sdl_pad_axis(gc, AX_LT + t), now);
                if (HOS_PAD_TRIGGER_PRESSED(pull[t])) b |= 1ULL << (t ? HOS_PAD_RTRIGGER : HOS_PAD_LTRIGGER);
            }
            const int inv_x = HOS_SETTING(invert_camera_x, 0);
            const int inv_y = HOS_SETTING(invert_camera_y, 0);
            const int z = HOS_SETTING(stick_dead_zone_percent, 20);   /* (the menu's Stick dead zone, in percent) */
            int32_t v[4];
            hos_filter_stick(hos_sdl_pad_axis(gc, AX_LX), hos_sdl_pad_axis(gc, AX_LY), z, v);
            hos_filter_stick(hos_sdl_pad_axis(gc, AX_RX), hos_sdl_pad_axis(gc, AX_RY), z, v + 2);
            v[1] = -v[1];   /* SDL's Y axes point down */
            v[3] = -v[3];
            /* (longshot) An axis steers once it has been seen at rest (inside the dead zone) since the pad was opened. The sticks are
               the strongest of all the pads', so a device whose axis reads held for good (a mapping that puts a trigger or an
               unused axis on a stick, a second virtual pad) would turn the camera or walk Link in circles on its own, with the
               player's pad at rest. A real stick rests at the start. */
            /* (a worn stick resting just past a small dead zone counts once it is pushed the other way: it went past its rest) */
            /* Rest is judged per axis, as before the circle: a phantom axis held past the dead zone keeps its partner
               outside the circle, and the partner must still rest at its own center. */
            for (int k = 0; k < 4; k++) {
                int32_t alone[2];
                hos_filter_stick((int16_t)v[k], 0, z, alone);
                const signed char way = (signed char)(alone[0] > 0 ? 1 : alone[0] < 0 ? -1 : 0);
                if (!way || (pads[i].held[k] && way != pads[i].held[k])) pads[i].rested |= 1u << k;
                pads[i].held[k] = way;
                if (!(pads[i].rested >> k & 1)) v[k] = 0;
            }
            /* An axis held back above no longer counts toward its stick's circle, so its partner's drift stays inside
               the dead zone. Values are already clamped and the circle keeps them, so this changes nothing otherwise. */
            hos_filter_stick((int16_t)v[0], (int16_t)v[1], z, v);
            hos_filter_stick((int16_t)v[2], (int16_t)v[3], z, v + 2);
            pad_used(i, sig, v, pull, now);   /* (by the stick's own travel: not Stick range's, nor an inverted camera's) */
            hos_stick_range(HOS_SETTING(stick_range, 100), v);   /* (the menu's Stick range: once, after the dead zone) */
            /* Camera inversion changes output, not whether the physical stick crossed its rest position. Otherwise
               toggling the setting admits a held phantom axis, which stays admitted after the setting is restored. */
            if (inv_x) v[2] = -v[2];
            if (inv_y) v[3] = -v[3];
            for (int k = 0; k < 4; k++)
                if ((v[k] < 0 ? -v[k] : v[k]) > (s[k] < 0 ? -s[k] : s[k])) s[k] = v[k];
            /* (longshot) what plays its vibration: chosen again each poll (host/vibration.h), then played */
            if (pull[1] * 1000 / 32767 > pulled) pulled = pull[1] * 1000 / 32767;
            lights_poll(i, lights, have_rgb ? rgb : NULL, now);
            {   /* (the touchpad as Map and Pause, when asked: the half the finger is on as the click begins, held as the
                   click is, and the click then no longer the Insert menu's) */
                const int click = hos_sdl_pad_button(gc, BTN_TOUCHPAD) != 0;
                if (!zones || !click) {
                    pads[i].touch_press = 0;
                } else if (!pads[i].touch_was) {
                    const int x = hos_sdl_pad_touch(gc);
                    pads[i].touch_press = x < 0 ? 0 : x < 500 ? 1 : 2;
                }
                pads[i].touch_was = (uint8_t)click;
                presses |= pads[i].touch_press;
                if (pads[i].touch_press) b &= ~(1ULL << HOS_PAD_TOUCHPAD);   /* (no finger read: the menu's, as before) */
            }
            vib_choose(i, mode, now);
            if (pads[i].used_ns >= status_used) status_used = pads[i].used_ns, status_pad = i;
            if (pads[i].vib == VIB_NONE) continue;
            if (pads[i].vib == VIB_HD && hd_poll(i, side, now)) continue;   /* (refused: its motors, and chosen again) */
            if (pads[i].vib == VIB_RH_DS_USB || pads[i].vib == VIB_RH_DS_BT) {   /* (their own threads play) */
                /* (HD Haptics' triggers: how far each is pulled, 0 to 255, and whether another button is held) */
                const int lt = pull[0], rt = pull[1];
                aim.hits = hits;
                rh_ds_triggers(gc, now, lt > 0 ? lt * 255 / 32767 : 0, rt > 0 ? rt * 255 / 32767 : 0,
                               (sig & 0xFFFFFFFFULL) != 0, &aim);
                continue;
            }
            if (pads[i].vib == VIB_RH_STEAM) continue;   /* (its own thread plays) */
            if (pads[i].vib == VIB_RH_SWITCH2 && switch2_poll(i, now)) continue;
            if (pads[i].vib == VIB_DECK && deck_haptics_poll(i, deck_v, strength, now)) continue;
            if (pads[i].vib == VIB_RH_XBOX) {
                four_poll(i, now);
                continue;
            }
            if (pads[i].vib == VIB_RH_SWITCH && switch_poll(i, now, strength)) continue;
            uint16_t pad_motors[2] = {motors[0], motors[1]};
            const int pad_percent = hos_pad_speaker_pad_rumble_percent(gc);
            if (pad_percent != 100)
                rumble_strength(testing ? 0xC000 : modding ? mod_level : (uint16_t)rumble_low,
                                testing ? 0xC000 : modding ? mod_level : (uint16_t)rumble_high, strength * pad_percent / 100,
                                pad_motors);
            const uint16_t lo = pad_motors[0], hi = pad_motors[1];
            if (rumble_due(lo, hi, pads[i].rumble_lo, pads[i].rumble_hi, now, pads[i].rumble_ns)) {
                hos_sdl_pad_rumble(gc, lo, hi, lo || hi ? 1000 : 0);
                pads[i].rumble_lo = lo;
                pads[i].rumble_hi = hi;
                pads[i].rumble_ns = now;
            }
        }
        {   /* (longshot) the Controls page's vibration line: what plays the pad used last (host/vibration.h) */
            int st = vibration_status(VIB_PAD_OTHER, VIB_SAY_NO_PAD);
            if (status_pad >= 0) {
                const int k = pads[status_pad].vib_kind;
                st = vibration_status(k, vibration_say(pads[status_pad].vib, k, pads[status_pad].wireless, vib_rh_for(k),
                                                       mode));
            }
            __atomic_store_n(&vibration_status_now, st, __ATOMIC_RELAXED);
        }
        motion_poll(now, count);
        /* A sensor exchange can lose the session after the buttons were read. */
        if (game_builder_pads_remote()) for (int i = 0; i < MAX_PADS; i++)
            if (pads[i].gc && !hos_sdl_pad_connected(pads[i].gc)) {
                b = 0; memset(s, 0, sizeof s); count = pulled = presses = 0; break;
            }
        AcquireSRWLockExclusive(&state_lock);
        state_buttons = b;
        state_r2 = pulled, state_touch = presses;   /* (with the buttons: one poll's, read together, hos_sdl_pads) */
        memcpy(state_stick, s, sizeof s);
        state_count = count;
        state_sample_ns = now;
        state_deck_builtin = deck_builtin;
        const int had_pad = state_name[0] != 0;
        state_name[0] = 0;
        state_type = state_sdl = 0;
        state_switch2_pro = status_pad >= 0 && vibration_switch2_pro(pads[status_pad].vendor, pads[status_pad].product);
        for (int i = 0; i < MAX_PADS; i++)
            if (pads[i].gc && !pads[i].motion_only) {   /* (the stand-in's name, not its motion-only pad's) */
                const char *name = hos_sdl_pad_name(pads[i].gc);
                snprintf(state_name, sizeof state_name, "%s", name ? name : "");
                static int sdl;   /* (loaded already: a pad is open; the same SDL the whole run) */
                if (!sdl) sdl = pad_types_sdl();
                /* (read each time, as the name: Steam Input's stand-in learns the pad behind it after it opens, and can
                   change to another) */
                const int type = hos_sdl_pad_type(pads[i].gc);
                state_type = hos_prompts_type_of_pad(sdl, type, pads[i].vendor, pads[i].product, pads[i].steam != 0);
                state_sdl = sdl;
                break;
            }
        if (!had_pad && state_name[0]) WakeAllConditionVariable(&pad_available);
        ReleaseSRWLockExclusive(&state_lock);
}

/* (longshot) the VR controllers' Aim hand and vibration with no SDL controllers (HOS_NO_SDL, no SDL found, or its
   controller support not starting): their buttons and sticks are nn_hid.c's and need none, and these two read the
   headset, not SDL. Polled on a thread of their own, as the pads' poll would, while the VR Headset row was on at the
   start */
static DWORD WINAPI headset_main(void *arg) {
    (void)arg;
    hos_host_thread_register_self("VR controllers (no SDL)");
    while (!InterlockedCompareExchange(&pads_stopped, 0, 0)) {
        AcquireSRWLockExclusive(&pad_poll_lock);
        const int64_t now = hos_now_ns();
        const VibNow v = vib_now(now);
        headset_rumble(now, &v);
        motion_poll(now, 0);
        ReleaseSRWLockExclusive(&pad_poll_lock);
        Sleep(4);
    }
    return 0;
}
static void headset_without_sdl(void) {
    static volatile LONG started;
    if (!HOS_SETTING_START(headset, 0) || InterlockedExchange(&started, 1)) return;
    hos_log("hid: no SDL controllers: the VR controllers' Aim hand and vibration polled on their own");
    const HANDLE t = CreateThread(NULL, 0, headset_main, NULL, 0, NULL);
    if (t) CloseHandle(t);   /* (it stops by pads_stopped, never joined) */
}

static int pads_step(int state) {
    AcquireSRWLockExclusive(&pad_poll_lock);
    if (InterlockedCompareExchange(&pads_stopped, 0, 0)) state = -1;
    if (!state && (state = pads_start() ? 1 : -1) < 0) headset_without_sdl();
    if (state > 0) pads_poll();
    ReleaseSRWLockExclusive(&pad_poll_lock);
    return state;
}

#ifndef _WIN32
int hos_display_owns_sdl(void);   /* host/posix/display_sdl.c */
/* (linux) SDL also runs the window (host/posix/display_sdl.c), and its event queue is not for two threads. Polled
   from the window's thread, between its events. Two threads pumping it corrupted the heap once a controller was
   attached. */
static volatile LONG pads_loaded;
void hos_sdl_pads_pump(void) {
    static int state;   /* 0 not started, 1 polling, -1 not available */
    if (state >= 0 && __atomic_load_n(&pads_loaded, __ATOMIC_ACQUIRE)) state = pads_step(state);
}
#endif

static void pad_readiness(int64_t when) {
    AcquireSRWLockExclusive(&state_lock);
    pad_ready_ns = when;
    if (when >= 0) WakeAllConditionVariable(&pad_available);
    ReleaseSRWLockExclusive(&state_lock);
}

static DWORD WINAPI pad_main(void *arg) {
    (void)arg;
    /* The builder's greeting can block. Only local SDL needs the window thread to pump events. */
    const int remote = game_builder_pads_remote();
    pad_readiness(hos_now_ns());
#ifdef _WIN32
    (void)remote;
#else
    if (!remote && hos_display_owns_sdl()) {
        __atomic_store_n(&pads_loaded, 1, __ATOMIC_RELEASE);
        return 0;
    }
#endif
    hos_host_thread_register_self("gamepads (SDL)");
    for (int state = 0; (state = pads_step(state)) > 0;) Sleep(4);
    return 0;
}

/* The last poll's state as one (hos_sdl_pads): under its lock, by its own time, the buttons ORed in, the larger sticks
   kept, the Deck's built-in input and (longshot) R2's pull (0 to 1000, the Hookshot's) and the touchpad's Map and Pause
   press (1 Minus, 2 Plus) when asked; how many controllers are open. The builder's pads, stalled, give nothing; SDL's own
   their last read, but for the touchpad's press, which lets go with any poll stale past 100 ms */
static int pads_state_take(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses) {
    AcquireSRWLockShared(&state_lock);
    /* (the poll's age, from this snapshot's own time: stale past 100 ms) */
    const int stale = state_sample_ns && hos_now_ns() - state_sample_ns > 100000000LL;
    int fresh = 1;
    if (game_builder_pads_remote()) fresh = state_sample_ns && !stale;
    const int n = fresh ? state_count : 0;
    if (fresh) *buttons |= state_buttons;
    for (int k = 0; k < 4; k++)
        if (fresh && (state_stick[k] < 0 ? -state_stick[k] : state_stick[k]) > (stick[k] < 0 ? -stick[k] : stick[k]))
            stick[k] = state_stick[k];
    if (deck_builtin_input) *deck_builtin_input = fresh && state_deck_builtin;
    if (r2_pull) *r2_pull = fresh ? state_r2 : 0;
    /* (a touchpad's press lets go with a stale poll, SDL's own pads' too, as it always has: a click held through a stall is
       not held on) */
    if (touch_presses) *touch_presses = fresh && !stale ? state_touch : 0;
    ReleaseSRWLockShared(&state_lock);
    return n;
}

/* Start discovery without waiting for the builder or reading any input on the calling thread. */
void hos_sdl_pads_start(void) {
    static volatile LONG started;
    if (!__atomic_load_n(&started, __ATOMIC_ACQUIRE) && !InterlockedExchange(&started, 1)) {
        if (env_on("HOS_NO_SDL")) {
            headset_without_sdl();
            return;
        }
        if (!hos_sdl_load()) {
            hos_log("hid: no SDL beside the exe or on the system: only XInput controllers (Xbox pads) work");
            headset_without_sdl();
            return;
        }
        pad_readiness(-1);
        const HANDLE t = CreateThread(NULL, 0, pad_main, NULL, 0, NULL);
        if (t) CloseHandle(t);
        else {
            pad_readiness(0);
            InterlockedExchange(&started, 0);   /* The next input read can try again. */
        }
    }
}

/* The controllers' merged state (nn_hid.c): ORs their inputs in (1 << HOS_PAD_*), keeps the larger stick
   deflections; returns how many controllers SDL has open. When
   deck_builtin_input is not NULL it is set to whether the Deck's built-in controls gave gameplay input in that same
   poll (host/steam_pads.h), and (longshot) r2_pull to R2's pull (0 to 1000, the Hookshot's) and touch_presses to the
   touchpad's Map and Pause press (1 Minus, 2 Plus) when not NULL: read under this lock, so they and the buttons describe one
   poll (pads_state_take) */
int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input, int *r2_pull, int *touch_presses) {
    if (deck_builtin_input) *deck_builtin_input = 0;
    if (r2_pull) *r2_pull = 0;
    if (touch_presses) *touch_presses = 0;
    hos_sdl_pads_start();
    return pads_state_take(buttons, stick, deck_builtin_input, r2_pull, touch_presses);
}

/* (motion) the latest readings for nn_hid.c's GetSixAxisSensorStates, newest first: up to max, how many there are; 0
   when there are none (Motion controls off, or no pad with a gyroscope) */
int hos_sdl_motion_history(HosMotionSample *out, int max) {
    int hos_headset_aim_live(int hand, int64_t pose_ns);   /* (host/headset_pad.c) */
    AcquireSRWLockShared(&state_lock);
    const unsigned epoch = hos_gyro_aim_ownership_epoch();
    int fresh = 1;
    /* (the builder's pads' readings drop with their stalled exchange: their freshness is theirs, by its clock. A VR
       controller's are the headset's, by its own word on the readings' own hand and pose (hos_headset_aim_live: still
       the Aim hand, there, its aim tracked, the pose recent by the headset's clock), whatever any poll is doing; asked
       under this lock, with the readings it judges (the renderer's lock it takes is taken under none of ours)) */
    if (motion_headset)
        fresh = hos_headset_aim_live(motion_headset - 1, motion_pose_ns);
    else if (game_builder_pads_remote())
        fresh = motion_sample_ns && hos_now_ns() - motion_sample_ns <= 100000000LL;
    const int n = !motion_live || !fresh || epoch != motion_hist_epoch ? 0 : motion_count < max ? motion_count : max;
    for (int i = 0; i < n; i++) out[i] = motion_hist[(motion_head - i + HOS_MOTION_HISTORY) % HOS_MOTION_HISTORY];
    ReleaseSRWLockShared(&state_lock);
    return n;
}
/* (the Insert menu's Motion controls row) 0 no controller, 1 controllers with no gyroscope, 2 one with a gyroscope */
int hos_sdl_gyro_status(void) { return (int)gyro_status; }
/* Wait until the first pad arrives or the deadline passes. A zero deadline reads the current state at once.
   The first open controller's name into out ("" with none), its type into *type (hos_prompts_type_of_pad; 0 with none, or
   unknown) and that SDL into *sdl (3, 2; 0 with none), each when not NULL */
void hos_sdl_pad_wait(int64_t deadline_ns, char *out, size_t cap, int *type, int *sdl) {
    AcquireSRWLockShared(&state_lock);
    while (deadline_ns && !state_name[0]) {
        /* Before discovery moved to the worker, the builder greeting finished before the 1.5 s wait.
           Bound a pending greeting by its three-second timeout (builder_link/pads.rs). Its wake gives
           us the actual start of scanning, even if the font request came in first. */
        int64_t end = deadline_ns;
        if (pad_ready_ns < 0) end += 3000000000LL;
        else if (pad_ready_ns + HOS_PAD_DISCOVERY_NS > end) end = pad_ready_ns + HOS_PAD_DISCOVERY_NS;
        const int64_t left = end - hos_now_ns();
        if (left <= 0) break;
        const DWORD ms = (DWORD)((left + 999999) / 1000000);
        if (!SleepConditionVariableSRW(&pad_available, &state_lock, ms, CONDITION_VARIABLE_LOCKMODE_SHARED)) break;
    }
    snprintf(out, cap, "%s", state_name);
    if (type) *type = state_type;
    if (sdl) *sdl = state_sdl;
    ReleaseSRWLockShared(&state_lock);
}

void hos_sdl_pad_first(char *out, size_t cap, int *type, int *sdl) {
    hos_sdl_pad_wait(0, out, cap, type, sdl);
}

/* (longshot) whether the controller used last is a Switch 2 Pro Controller: the Controller page names the back buttons
   for it, whatever order the controllers connected in */
int hos_sdl_pad_used_is_switch2_pro(void) {
    AcquireSRWLockShared(&state_lock);
    const int is_pro = state_switch2_pro;
    ReleaseSRWLockShared(&state_lock);
    return is_pro;
}

/* Vibration from the game (0..1 amplitudes of the low and high bands), for the pads that rumble. */
void hos_sdl_rumble(float low, float high) {
    if (low < 0) low = 0;
    if (low > 1) low = 1;
    if (high < 0) high = 0;
    if (high > 1) high = 1;
    InterlockedExchange(&rumble_low, (LONG)(low * 65535));
    InterlockedExchange(&rumble_high, (LONG)(high * 65535));
}

/* The game's own vibration value for one side (0 left, 1 right; {amp_low, freq_low, amp_high, freq_high}), for the
   pads that play HD rumble (hd_rumble.h); nn_hid.c's vibration_send, beside hos_sdl_rumble. */
void hos_sdl_rumble_hd(int side, const float value[4]) {
    AcquireSRWLockExclusive(&hd_lock);
    memcpy(hd_values[side & 1], value, sizeof hd_values[0]);
    hd_values_ns[side & 1] = hos_now_ns();
    ReleaseSRWLockExclusive(&hd_lock);
}

/* Give a poll already in progress time to finish before releasing its SDL objects. */
void hos_sdl_vibration_shutdown(void) {
    if (InterlockedExchange(&pads_stopped, 1)) return;
    const int64_t deadline = hos_now_ns() + 250000000LL;
    while (!TryAcquireSRWLockExclusive(&pad_poll_lock)) {
        if (hos_now_ns() >= deadline) {
            hos_log("vibration: SDL pad poll did not stop in time for controller cleanup");
            return;
        }
        Sleep(1);
    }
    for (int i = 0; i < MAX_PADS; i++)   /* (the light bar and microphone light given back) */
        if (pads[i].gc && (pads[i].bar_told || pads[i].mic_told)) lights_send(i, NULL, 0);
    for (int i = 0; i < MAX_PADS; i++) {
        if (!pads[i].gc || pads[i].vib == VIB_RH_DS_BT || pads[i].vib == VIB_RH_STEAM) continue;
        vib_leave(i, hos_now_ns());
    }
    rh_shutdown();
    for (int i = 0; i < MAX_PADS; i++) {
        if (!pads[i].gc) continue;
        hos_pad_speaker_forget(pads[i].gc);
        hos_sdl_pad_close(pads[i].gc);
        pads[i].gc = NULL;
    }
    /* (a controller's HID device, if it was being read: the builder puts a Deck's setting back) */
    hid_poll(0, 0, 0, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
    ReleaseSRWLockExclusive(&pad_poll_lock);
}
