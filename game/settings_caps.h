/* What the renderer alone knows, for the game's settings (#2434): its capabilities (what this PC can run, which the area
   mods' declarations name in "needs" and "choiceNeeds", and the lists "choicesFrom" names) and its status (what it does
   now). The game owns every setting and their values (game/settings_abi.h, LsSettings); the renderer reports these
   through MkwVkRenderer.capabilities and .renderer_status (gpu/vk/vk_api.h, version 71), takes the game's actions through
   .renderer_action and lists a mod's screen effects through .renderer_effects (version 74), and the game reads them through
   host_sys::settings_link. Hand-written: host-sys's settings_link.rs mirrors it, and its tests hold the two together
   and LS_CAP_*'s order to api::settings::decl::CAPABILITIES. */
#pragma once
#include <stdint.h>

#define LS_CAPS_LAYOUT 30u   /* moves on with any change below: a mirror of another is refused */

/* (each a bit of LsCapabilities.has, in api::settings::decl::CAPABILITIES' order) */
enum {
    LS_CAP_DLSS = 1u << 0,
    LS_CAP_FSR3 = 1u << 1,
    LS_CAP_FSR4 = 1u << 2,
    LS_CAP_XESS = 1u << 3,
    LS_CAP_DLSS_FG = 1u << 4,
    LS_CAP_BUILTIN_FG = 1u << 5,
    LS_CAP_FSR3_FG = 1u << 6,
    LS_CAP_FRAMEGEN = 1u << 7,
    LS_CAP_HDR = 1u << 8,
    LS_CAP_REFLEX = 1u << 9,
    LS_CAP_ANTI_LAG = 1u << 10,
    LS_CAP_INTEL = 1u << 11,
    LS_CAP_PRESENT_QUEUE = 1u << 12,
    LS_CAP_GYRO = 1u << 13,
    LS_CAP_NFC = 1u << 14,
    LS_CAP_MICROPHONE = 1u << 15,
    LS_CAP_LAPTOP = 1u << 16,
    /* (FSR 4's Lite network runs here: the FSR 4 model setting has a choice) */
    LS_CAP_FSR4_LITE = 1u << 17,
    /* (DLSS 5 runs here: NVIDIA's nvngx_dlssnr.dll found, an NVIDIA GPU, a build with DLSS: gpu/vk/settings/dlss5.cpp) */
    LS_CAP_DLSS5 = 1u << 18,
    /* (the DLSS 5 model has a choice: an RTX 50 with both files, NVIDIA's and the FP16 one) */
    LS_CAP_DLSS5_MODEL = 1u << 19,
    /* (the renderer's simulated turf around Link can run: push descriptors and the turf's pools, gpu/vk/settings/sim_turf.cpp) */
    LS_CAP_SIM_TURF = 1u << 20,
    /* (Snapdragon GSR 2 runs here: gpu/vk/vk_sgsr2.h) */
    LS_CAP_SGSR2 = 1u << 21,
    /* (the Ray tracing rows are offered: the device traces (acceleration structures and ray queries enabled), and it is not an
       NVIDIA GTX card, whose driver traces in software: gpu/vk/rt_offered.h) */
    LS_CAP_RAY_TRACING = 1u << 22,
    /* (Variable Rate Shading (VRS): VK_KHR_fragment_shading_rate attachment shading + R8_UINT storage image supported) */
    LS_CAP_VRS = 1u << 23,
    /* (AMD FSR 4 Frame Generation runs here: gpu/vk/vk_fsr4_fg.h) */
    LS_CAP_FSR4_FG = 1u << 24,
};

#define LS_CAPS_SIZES 64     /* output sizes, at most */
#define LS_CAPS_NAMES 8      /* monitors, GPUs, at most */
#define LS_CAPS_NAME_BYTES 128
#define LS_CAPS_ID_BYTES 512   /* a device\'s id, its NUL included (LS_SETTINGS_ID_BYTES): a longer one is not listed */
#define LS_STATUS_TEXT_BYTES 256   /* a status line's text (a device's id or name), its NUL included */

typedef struct LsSize {
    uint16_t w, h;                  /* the output size */
    uint16_t picture_w, picture_h;  /* the picture it makes: the Aspect ratio's widening to the monitor's shape */
    uint8_t native;                 /* 1: the monitor's own size, "(native)" */
    uint8_t reduced;                /* 1: the game's own reduced size, "(reduced)" */
    uint8_t custom;                 /* 1: the player's own, Custom output size's */
    uint8_t reserved;
} LsSize;

#define LS_CAPS_LIST 16       /* a longer list's entries, at most (the ReShade presets' files) */
#define LS_CAPS_LANGS 32      /* the languages, at most (the menu's, the game's) */
#define LS_CAPS_WHY_BYTES 128 /* a reason's text key, its NUL included */
#define LS_CAPS_LOCKS 12      /* the settings a lock reason is given for, at most */
#define LS_CAPS_KEY_BYTES 32

/* A setting the renderer cannot change here now, and why: its .ini key and the reason, a text key the game translates
   (the renderer gives a reason code, the game puts its text there: api services/renderer_reasons.rs) */
typedef struct LsLocked {
    char key[LS_CAPS_KEY_BYTES];
    char why[LS_CAPS_WHY_BYTES];
} LsLocked;

/* (the device lists, monitors, outputs, mics and NFC tags and their ids, and the status's microphone test, NFC scan,
   vibration and device bits are the game's: api services/devices.rs fills them in the game; the renderer leaves them 0) */
typedef struct LsCapabilities {
    uint32_t size;            /* sizeof(LsCapabilities) */
    uint32_t layout;          /* LS_CAPS_LAYOUT */
    uint64_t generation;      /* moves on when any of it changes (the card chosen, a monitor plugged, HDR turned on in Windows) */
    uint32_t has;             /* LS_CAP_* */
    uint32_t vendor;          /* the GPU's PCI vendor id, 0 before the card is chosen */
    uint32_t vram_mb;
    uint32_t refresh_mhz;     /* the display's refresh, for Frame generation's Auto */
    uint8_t framegen_most;    /* the most made frames a frame (Frame generation's 8x at most) */
    uint8_t auto_tier;        /* the Quality preset Auto (this PC)'s tier for the card: 1 Minimum ... 5 Ultra, 0 not known */
    uint8_t auto_upscaler;    /* that tier's Upscaler row value (upscaler_rows.h): the game's Quality preset Auto applies it */
    uint8_t auto_resolution;  /* its Render resolution row value, 0 for the tier's own */
    uint16_t n_sizes;         /* the Output resolution's sizes after the game's own, smallest first */
    uint16_t n_monitors;
    uint16_t n_gpus;
    uint8_t low_spec;         /* 1: the renderer runs a low-VRAM profile (RX_VK_LOW_SPEC): a first start takes its rows */
    uint8_t auto_preset_off;  /* 1: a first start keeps the defaults, not Auto (this PC) (RX_VK_AUTO_PRESET=0) */
    LsSize sizes[LS_CAPS_SIZES];
    char monitors[LS_CAPS_NAMES][LS_CAPS_NAME_BYTES];   /* names as the system gives them: data, never a sentence */
    char gpus[LS_CAPS_NAMES][LS_CAPS_NAME_BYTES];
    /* what the renderer's rows knew alone, as data the game formats */
    uint8_t fg_maker_most;    /* the most frames the selected Fixed frame generation maker (DLSS FG or FSR 4 FG, 1 = 2x; may differ from the maker producing frames during Auto or fallback) makes a frame here, 0 no maker cap */
    uint8_t framegen_by_fixed;   /* 1: RX_VK_DLSS_FG=1 chose DLSS FG; 2: RX_VK_FSR4_FG=1 chose FSR 4 FG */
    uint16_t n_reshade_files; /* the ReShade user presets' files (reshade/presets), in the User preset file's order */
    uint16_t n_outputs;       /* the audio output devices, in the Output device's order after Default */
    uint16_t n_mics;          /* the microphones, in the Microphone's order after Off and Default */
    uint16_t n_locked;
    uint16_t reserved4;
    char reshade_files[LS_CAPS_LIST][LS_CAPS_NAME_BYTES];
    char outputs[LS_CAPS_NAMES][LS_CAPS_NAME_BYTES];
    char mics[LS_CAPS_NAMES][LS_CAPS_NAME_BYTES];
    char upscaler_why[3][LS_CAPS_WHY_BYTES];   /* why DLSS, FSR and XeSS are not offered ("" offered): the renderer's
                                                  reason codes, their text keys once the game has them */
    LsLocked locked[LS_CAPS_LOCKS];            /* the settings locked now, and why */
    /* the choice lists the rows made alone: the choices' own data, which the game names */
    uint16_t n_aspects;       /* the Aspect ratio's values past its own Game's 16:9: the monitor's shape, then the shapes */
    uint16_t aspect_monitors; /* a bit a value: that aspect is the monitor's own shape (the first's) */
    uint16_t n_menu_langs;    /* the Menu language's languages, after its Auto */
    uint16_t n_game_langs;    /* the Game language's */
    uint16_t n_nfc_tags;      /* the NFC folder's tags, in the NFC tag's order */
    uint16_t reserved5[3];    /* (to the lists' 8: no padding the mirror must guess) */
    char aspects[LS_CAPS_LIST][LS_CAPS_NAME_BYTES];   /* the monitor's shape ("21:9", "" when it is not known), then the
                                                         Output resolution's other shapes, narrowest first (values 2 on) */
    char menu_langs[LS_CAPS_LANGS][LS_CAPS_NAME_BYTES];   /* each by its own name */
    char game_langs[LS_CAPS_LANGS][LS_CAPS_NAME_BYTES];
    char nfc_tags[LS_CAPS_LIST][LS_CAPS_NAME_BYTES];  /* names as the files have them */
    /* facts the game's rules go by (longshot-game engine_rules): this PC for Auto (this PC), the start's size */
    uint64_t auto_fingerprint; /* the hardware Auto (this PC) chooses for (auto_settings.h fingerprint): the game chooses
                                  again when its auto_for setting is another, 0 not known */
    uint32_t boot_output_w;   /* the Output resolution the run started at with none chosen (hos_output_default: the game's */
    uint32_t boot_output_h;   /* 2560x1440, or the main screen's where it has fewer pixels): a new install's, 0 none */
    /* the devices' ids, each beside its name above: the game keeps the chosen one's id (and name) */
    char output_ids[LS_CAPS_NAMES][LS_CAPS_ID_BYTES];
    char monitor_ids[LS_CAPS_NAMES][LS_CAPS_ID_BYTES];
    char gpu_ids[LS_CAPS_NAMES][LS_CAPS_ID_BYTES];   /* gpu_choice.h card_id: "vendor:device:index" */
} LsCapabilities;

/* (LsRendererStatus.auto_load: gpu/vk/auto_settings.h measure, the middle of 8 play windows of 120 presents; the cap the
   game runs to, or the display's refresh uncapped) */
enum {
    LS_LOAD_NONE = 0,      /* nothing measured yet */
    LS_LOAD_OVER = 1,      /* frames missed (under 95% of the cap), the GPU over 90% of the cap's frame time, and a smaller
                              picture (two steps down) would reach the cap */
    LS_LOAD_CPU = 2,       /* else frames missed, the GPU idle a quarter of the frame shown: the CPU holds it */
    LS_LOAD_ROOM = 3,      /* the cap held, the GPU under 50% of its frame time */
    LS_LOAD_HELD = 4       /* none of them (the GPU the limit where no smaller picture reaches the cap among them) */
};

/* (LsRendererStatus.upscaler: the vendor's upscaler that runs now) */
enum { LS_RUNNING_NONE = 0, LS_RUNNING_DLSS = 1, LS_RUNNING_FSR = 2, LS_RUNNING_XESS = 3 };

typedef struct LsRendererStatus {
    uint32_t size;            /* sizeof(LsRendererStatus) */
    uint32_t layout;          /* LS_CAPS_LAYOUT */
    uint8_t upscaler;         /* LS_RUNNING_* (the About page's trademark line goes by it) */
    uint8_t memory_tier;      /* the tier the settings go by, 1 Minimum ... 5 Ultra, 0 not known (memory_tier_now) */
    uint8_t measured_tier;    /* Auto (this PC) measured in play, 0 not yet (auto_tune_measure) */
    uint8_t render_thread;    /* Threaded rendering as this run resolved it: bit 0 the render thread, bit 1 the recorder's */
    uint8_t hdr_native;       /* the game presents in native HDR now: an HDR display, HDR set to Native (host/nn_vi.c) */
    uint8_t vibration;        /* what plays the controller used last (menu_vibration_status_option) */
    uint8_t menu_open;
    uint8_t input_held;       /* the Insert menu or the mods' UI holds the game's input: the host's presses go nowhere */
    uint8_t dynres;           /* dynamic resolution runs now (an Auto resolution, not a full-scale upscaler) */
    uint8_t native_zstd;      /* host/hos_zstd.c's GPU zstd answer: 0 until the device is made, then 1 or 2 */
    uint8_t render_state;     /* HOS_RENDER_* bits (gpu/vk/vk_api.h): longshot/gfx's renderer() */
    int32_t dynres_scale;     /* the render scale now, in 1/10000 (10000 at full scale) */
    int32_t jitter[3];        /* the upscaler's jitter: the scene's width and height in pixels, its sequence's length */
    int32_t preview_seconds;  /* the Output resolution preview's seconds left to keep it (the menu mod's countdown), 0 none */
    int32_t question;         /* the menu's question the renderer waits on: 0 none, 1 Restart Needed, 2 keep the output */
    int32_t mic_state;        /* the microphone test: 0 off, then the host's states */
    int32_t mic_levels[2];    /* its incoming and adjusted levels, 0 to 1000 */
    char menu_lang[16];       /* the menu's language now, its BCP-47 code (Auto worked out to the game's), NUL-ended */
    uint8_t close_asked;      /* the player closed the menu while the game holds its close (LS_ACTION_HOLD_CLOSE): it is
                                 still open, the game's question next */
    uint8_t pipeline_list;    /* Save my pipeline list: 0 not saved this run, 1 saving, 2 saved, 3 not saved (its press) */
    uint8_t auto_load;        /* LS_LOAD_*: what the last play windows measured, under the Quality preset Auto (this PC):
                                 the game's tuning steps the Render resolution by it (engine_rules auto_tune) */
    uint32_t auto_load_serial; /* moves on with each measurement: the game takes each once */
    /* (the rows' lines the game words, #2434: the renderer's state, each by its own enum) */
    uint8_t fg_maker;         /* who makes the frames now: vk_framegen.h FgMaker (0 none, 1 built-in, 2 DLSS, 3 FSR 3.1,
                                 4 DLSS paused, 5 FSR 4) */
    uint8_t fg_unavailable;   /* why DLSS FG cannot run this run: vk_dlss.h FG_SKIP_* (0 it can), bit 7 RX_VK_DLSS_FG=1 chooses */
    uint8_t fg_skip;          /* why DLSS FG does not make the frames now: FG_SKIP_* (dlss_fg_skip) */
    uint8_t fg_most;          /* and its runtime's most made frames (FG_SKIP_TOO_MANY) */
    uint8_t dlss_why;         /* why DLSS does not run here: vk_dlss.h DlssWhy */
    uint8_t hdr_sdr_why;      /* why the picture stays SDR with HDR on: vk_internal.h HdrSdrWhy, 0 it does not */
    uint8_t nfc_scan;         /* the NFC Scan row's scan: host/nn_nfp.c SCAN_* (0 none ... 6 not read or not written) */
    uint8_t gyro_calibration; /* 0 idle, 1 learning, 2 done, 3 no sensor reading, 4 motion disabled, 5 interrupted */
    uint8_t running_upscaler; /* the exact resolved upscaler that runs now (upscaler() + 1; 0 not known) */
    char nfc_scan_name[LS_STATUS_TEXT_BYTES];   /* the scanned tag's file name (nfc_scan 2: saved), cut */
    uint32_t row_bits;        /* LS_ROW_*: the rows' state the game words (a device not connected, the filter not needed) */
    uint8_t dlss_env_preset;  /* RX_VK_DLSS_PRESET for the DLSS model now: 0 not set, '0' NVIDIA's default, else its letter */
    uint8_t fg_bits;          /* LS_FG_*: NVIDIA Streamline and the restarts of the Frame generation rows */
    uint8_t fg_running;       /* Frame generation as it runs now (vk_framegen.cpp framegen_running): the row's value, or the
                                 start's while a change waits for a restart */
    uint8_t fg_through;       /* what the DLSS FG through row shows: gpu/vk/dlssg_rules.h ThroughRow (0 hidden, 1 RX_VK_DLSSG=0,
                                 2 Frame generation's Auto, 3 an Upscaler Streamline is not started with, 4 the choice) */
    uint16_t picture_size[2]; /* the picture's whole output size (w, h), from which Rust facts.rs computes fixed twelfth
                                 and Dynamic res. min. render sizes */
} LsRendererStatus;
/* (LsRendererStatus.fg_bits) */
enum {
    LS_FG_STREAMLINE = 1u << 0,         /* NVIDIA Streamline makes DLSS FG's frames in this run (vk_dlssg.h dlssg_active) */
    LS_FG_STREAMLINE_RESTART = 1u << 1, /* the Frame generation rows as they are want Streamline started or stopped, which
                                           takes a restart (dlssg_restart_needed) */
    LS_FG_UPSCALER_KEEPS_OUT = 1u << 2, /* the Upscaler alone keeps Streamline out: NGX makes DLSS FG's frames
                                           (dlssg_upscaler_keeps_out) */
    LS_FG_WAITS_RESTART = 1u << 3,      /* Frame generation's change waits for a restart: the replay's queue's global
                                           priority follows it (vk_main.cpp create_device, row_takes_restart) */
    LS_FG_THROUGH_RESTART = 1u << 4,    /* the DLSS FG through row alone takes a restart (dlssg_through_restart): its own
                                           restart, which LS_FG_STREAMLINE_RESTART then leaves out */
    LS_FG_AUTO_DLSS = 1u << 5,          /* Frame generation's Auto runs DLSS FG at a fixed multiplier (vk_framegen.cpp framegen_now) */
    LS_FG_AUTO_NO_FIT = 1u << 6,        /* Auto is the renderer's own: DLSS FG's 2x is past the display at the game's frame rate
                                           cap (framegen_auto_dlss_why 1) */
    LS_FG_AUTO_SWITCH = 1u << 7,        /* ... or RX_VK_FG_AUTO_DLSS=0 (framegen_auto_dlss_why 2) */
};
/* (LsRendererStatus.row_bits) */
enum {
    LS_ROW_OUTPUT_MISSING = 1u << 0,    /* the chosen audio output is not connected: Default stands in */
    LS_ROW_MONITOR_MISSING = 1u << 1,   /* the chosen fullscreen monitor is not connected */
    LS_ROW_MIC_MISSING = 1u << 2,       /* the chosen microphone is not connected */
    LS_ROW_OUTPUT_FORCED = 1u << 3,     /* HOS_AUDIO_DEVICE chooses the audio output for this run */
    LS_ROW_FILTER_UNNEEDED = 1u << 4,   /* the window is the Output resolution's size: no Window scaling filter */
    LS_ROW_DLSS_SMALL_VRAM = 1u << 5,   /* the heap and active DLSS mode make the model row's K draw as CNN (E) */
    LS_ROW_HANDHELD = 1u << 6,          /* Steam Deck / handheld APU: handheld frame-rate divisor hints apply */
    LS_ROW_REFLEX_FG = 1u << 7,         /* frame generation holds NVIDIA Reflex at On over the row's Off (vk_reflex.cpp) */
    LS_ROW_MFG_UNLOCKER_FROM_2X = 1u << 8,   /* MFG Unlocker, a community mod (NVIDIA GPU only), is loaded beside the
                                                game's program while DLSS FG can run on an RTX 20 or 30, whose own DLSS FG
                                                makes no frames: the Frame gen. multiplier's 2x and up are tagged
                                                experimental (mfg_unlocker_rules.h experimental_from) */
    LS_ROW_MFG_UNLOCKER_FROM_3X = 1u << 9,   /* the same on an RTX 40, whose own DLSS FG makes 2x: 3x and up are tagged */
    LS_ROW_GAME_UPSCALE_FALLBACK = 1u << 10, /* Game's own upscaler runs fallback upscaling on this GPU (vk_shader.cpp, vk_draw.cpp) */
    LS_ROW_GAME_UPSCALE_SOFTWARE = 1u << 11, /* Game's own upscaler runs software matrix multiplies on this GPU (vk_coopmat.cpp, vk_shader.cpp) */
    LS_ROW_VRS_ATTACH_ACTIVE = 1u << 12,     /* adaptive or foveated attachment VRS is active now */
    LS_ROW_VRS_BOOTED = 1u << 13             /* device booted with attachment VRS enabled (live switching ready) */
};

/* (LsRendererAction.kind) what the game asks the renderer to do: typed, never a key with a prefix */
enum {
    LS_ACTION_PRESS = 1,    /* a button of the renderer's by its key (Restart now, Test microphone, Save my pipeline list...) */
    LS_ACTION_ANSWER = 2,   /* the menu's question (LsRendererStatus.question) answered: value 0 the one Back gives, 1 yes */
    LS_ACTION_EFFECT = 3,   /* a mod's screen effect's player switch: key the mod's id, value the effect's index, on */
    LS_ACTION_DEBUG = 4,    /* a mod's debug page opened in play: key the mod's id; the menu closes */
    LS_ACTION_HOLD_CLOSE = 5,   /* value 1: closing the menu asks the game first (close_asked), 0: it closes */
    LS_ACTION_CLOSE = 6,    /* the menu closed, as the player closes it (its question answered) */
    LS_ACTION_SAVE_CACHE = 7,  /* the pipeline cache saved now, whole (Restart now: before the window closes) */
    LS_ACTION_PAGE = 8,        /* the page the menu shows now: key its id (a tab's or a link's page); the mic test's, taken
                                  by the game itself (api services/devices.rs), never the renderer */
    LS_ACTION_OPEN = 9         /* the menu opened, as its key opens it (settingsHost.open); nothing when it is open; taken by the
                                  game itself, never the renderer */
};
/* (MkwVkRenderer.output_preview's op, version 76) the Output resolution's live preview, which the game drives */
enum {
    LS_PREVIEW_REQUEST = 1,   /* asked for, of w x h: 1 taken (the renderer and the host can stage it now), 0 not */
    LS_PREVIEW_SECONDS = 2,   /* -1 waiting, positive the seconds left to keep it, -2 ended (shown, then over), 0 none or
                                 refused before it was shown */
    LS_PREVIEW_KEEP = 3,      /* kept: 1 taken, 0 too late (then revert) */
    LS_PREVIEW_REVERT = 4     /* put back, or the request dropped */
};
typedef struct LsRendererAction {
    uint32_t size;      /* sizeof(LsRendererAction) */
    uint32_t layout;    /* LS_CAPS_LAYOUT */
    uint32_t kind;      /* LS_ACTION_* */
    int32_t value;
    int32_t on;
    int32_t reserved;
    const char *key;    /* UTF-8, NUL-ended; valid during the call alone */
} LsRendererAction;

#define LS_FX_WHY_BYTES 128
/* One of a mod's screen effects as the renderer runs it, in the order they run */
typedef struct LsEffectStatus {
    uint8_t point;        /* where it runs: gpu/vk/mod_gfx.h MKWVK_FX_BEFORE_UPSCALE ... */
    uint8_t on;           /* the mod's switch */
    uint8_t player_on;    /* the player's switch */
    uint8_t state;        /* MKWVK_FX_WAITING, _RUNNING, _STOPPED, _UNSUPPORTED (mod_gfx.h) */
    uint32_t gpu_us;      /* its GPU time a frame, in microseconds, 0 not measured */
    char why[LS_FX_WHY_BYTES];   /* why it is stopped or not drawn, "" none (English, cut to fit) */
} LsEffectStatus;

/* Save my pipeline list (MkwVkRenderer.pipeline_list): the renderer writes its list out and says what it alone knows;
   the game makes and saves the zip (longshot-game pipeline_share.rs). Texts UTF-8, NUL-ended */
typedef struct LsPipelineList {
    uint32_t size;          /* sizeof(LsPipelineList) */
    uint32_t layout;        /* LS_CAPS_LAYOUT */
    char path[1024];        /* longshot_pipeline_states.bin, written out; it may not be there yet */
    char version[64];       /* the renderer's version */
    char device[320];       /* "<GPU>, driver <driver>" */
    int32_t upscaler;       /* the upscaler that runs (gpu/vk/upscaler_rows.h) */
    int32_t resolution;     /* the Render resolution's value */
    uint32_t render[2];     /* the 3D's size at it, 0 x 0 dynamic */
    uint32_t output[2];     /* the picture's size */
    int32_t framegen;       /* 0 off, 1 Auto, else Fixed */
    int32_t hdr;            /* 0 off, 1 Expanded, 2 Native */
} LsPipelineList;

/* (#2434) The start-up screen as the renderer has it now (MkwVkRenderer.startup_view, version 78): the game side draws it
   (longshot-game screens/startup.rs, on UI). Its texts are in the menu's language already, UTF-8, NUL-ended */
typedef struct LsStartupView {
    uint32_t size;            /* sizeof(LsStartupView) */
    uint32_t layout;          /* LS_CAPS_LAYOUT */
    uint32_t on;              /* 1 while the start-up screen shows; 0: only version and run_name are filled */
    float fraction;           /* the bar, 0 to 1; negative: none */
    float fade;               /* its end's fade to black, 0 to 1 */
    uint32_t serial;          /* moves on whenever any field below changes */
    char version[64];         /* "v2.0.5", "Nightly 46 · 434712bb" */
    char run_name[96];        /* a development run's name for what it tests (LONGSHOT_BUILD_NAME), "" none */
    char step[48];            /* "Step 1 of 2", "" none */
    char title[128];          /* "Preparing shaders"; "" the wordmark alone */
    char pct[16];             /* "32%" */
    char left[128];           /* under the bar, left: "12,345 / 38,809 shaders" */
    char right[128];          /* and right: "about 40 s left" */
    char hint[256];
    char menu_lang[16];       /* the menu's language now (its BCP-47 code, as LsRendererStatus.menu_lang): always filled */
} LsStartupView;

/* (#2434) The frame statistics a mod reads (MkwVkRenderer.frame_stats, version 79; longshot/stats, permission stats.read):
   what the FPS counter showed, measured only while a mod asks (detail, LS_STATS_*: what is measured is the most asked
   within the last second). The renderer writes them four times a second, the graph's columns sixty times */
#define LS_STATS_FPS 1         /* the frame rate */
#define LS_STATS_FRAME_TIME 2  /* and the frame time, its 1% low */
#define LS_STATS_GRAPH 3       /* and the graph's columns */
#define LS_STATS_BREAKDOWN 4   /* and the frame's parts, the render thread's, the GPU's time, shaders built, draws left out */
#define LS_STATS_DEV 5         /* and the renderer's counters */
#define LS_STATS_RENDER 16     /* a bit over the others: and the render lines (the drawing paths note them only while asked) */
#define LS_STATS_PARTS 7       /* gpu/vk/fps_stats.h Part */
#define LS_STATS_RT_PARTS 3    /* fps_stats.h RenderPart */
#define LS_STATS_DEV_LINES 11  /* fps_stats.h DevLine */
#define LS_STATS_COLUMNS 64    /* the graph's 4 s, a column each 62.5 ms */
#define LS_STATS_SAMPLES 4096  /* MkwVkRenderer.frame_samples (version 87): the most frames one read gives */
typedef struct LsStatsColumn {
    int64_t at_ns;            /* its slowest frame's present (the frame's own id while it scrolls by), 0 none */
    float ms;                 /* that frame's time, 0 none */
    float part[LS_STATS_PARTS];
    float rt[LS_STATS_RT_PARTS];
    uint32_t marked;          /* one of its frames built shaders or left draws out */
} LsStatsColumn;
typedef struct LsFrameStats {
    uint32_t size;            /* sizeof(LsFrameStats) */
    uint32_t layout;          /* LS_CAPS_LAYOUT */
    uint32_t detail;          /* what was measured for these (LS_STATS_*, 0 nothing yet) */
    uint32_t frames;          /* frames in the last half second */
    uint32_t framegen;        /* frame generation on */
    uint32_t render_thread;   /* a render thread was measured */
    uint32_t vram_over;       /* the VRAM in use past what the driver allows */
    int32_t shaders_built;    /* over the graph's 4 s */
    int32_t draws_left_out;   /* likewise */
    uint32_t framegen_with;   /* what the frame generation shown runs with (gpu/vk/mfg_unlocker_rules.h): 0 nothing, 1 MFG
                                 Unlocker (a community mod beside the game's program, which DLSS FG runs through) */
    double fps;               /* the frames shown a second, over the last half second */
    double game_fps;          /* the game's own (fps without frame generation) */
    double target_ms;         /* the frame time aimed for (the cap's, or V-Sync's), 0 none */
    double frame_ms;          /* the mean frame time over the last half second, 0 no frames */
    double low_fps;           /* the 1% low over 10 s, 0 none */
    double gpu_ms;            /* the GPU's own time a frame */
    double part[LS_STATS_PARTS];
    double rt[LS_STATS_RT_PARTS];
    double scroll;            /* how far into its slot the newest column is, 0 to 1 */
    LsStatsColumn columns[LS_STATS_COLUMNS];   /* oldest first */
    char framegen_by[32];     /* who makes the frames ("DLSS FG"), "" none */
    char dev[LS_STATS_DEV_LINES][32];   /* the Dev lines' values, as the counter wrote them ("5.2 of 7.8 GB", "2481", "-") */
    char version[64];         /* "Longshot v2.0.5" */
    char cpu[96];
    char gpu[96];
    char driver[96];
    char render[2][128];      /* the render size, and the upscaler and anti-aliasing, as the last frame drew them */
    char nr[2][32];           /* at Dev while DLSS 5 evaluates: its GPU time a frame ("1.84 ms", "-" not measured) and its
                                 VRAM ("0.42 GB"); "" otherwise */
    int64_t slot_ns;          /* the newest column's slot's start on the host's clock (hos_now_ns), ns; 0 none: column i's
                                 slot starts (LS_STATS_COLUMNS - 1 - i) slots of 62.5 ms before it */
} LsFrameStats;
/* (MkwVkRenderer.frame_samples, version 87: longshot/stats history's raw frames) Each frame is an LsStatsColumn: at_ns its
   present on the host's clock (hos_now_ns), ms present to present, its parts and the render thread's when measured
   (Breakdown), marked: it built shaders or left draws out */

/* Each struct's size and a few offsets, as host-sys's settings_link.rs mirrors them (its tests compare the fields by name
   and order): a change here that moves one fails to compile until the mirror and LS_CAPS_LAYOUT follow */
#include <stddef.h>
#ifdef __cplusplus
#define LS_CAPS_ASSERT(c, m) static_assert(c, m)
#else
#define LS_CAPS_ASSERT(c, m) _Static_assert(c, m)
#endif
LS_CAPS_ASSERT(sizeof(LsSize) == 12, "LsSize");
LS_CAPS_ASSERT(sizeof(LsLocked) == 160, "LsLocked");
LS_CAPS_ASSERT(sizeof(LsCapabilities) == 33880, "LsCapabilities");
LS_CAPS_ASSERT(offsetof(LsCapabilities, sizes) == 44, "LsCapabilities.sizes");
LS_CAPS_ASSERT(offsetof(LsCapabilities, nfc_tags) == 19528, "LsCapabilities.nfc_tags");
LS_CAPS_ASSERT(offsetof(LsCapabilities, auto_fingerprint) == 21576, "LsCapabilities.auto_fingerprint");
LS_CAPS_ASSERT(sizeof(LsRendererStatus) == 360, "LsRendererStatus");
LS_CAPS_ASSERT(offsetof(LsRendererStatus, mic_levels) == 48, "LsRendererStatus.mic_levels");
LS_CAPS_ASSERT(offsetof(LsRendererStatus, nfc_scan_name) == 89, "LsRendererStatus.nfc_scan_name");
LS_CAPS_ASSERT(sizeof(LsRendererAction) == 32, "LsRendererAction (64-bit targets alone)");
LS_CAPS_ASSERT(offsetof(LsRendererAction, key) == 24, "LsRendererAction.key");
LS_CAPS_ASSERT(sizeof(LsEffectStatus) == 136, "LsEffectStatus");
LS_CAPS_ASSERT(offsetof(LsEffectStatus, why) == 8, "LsEffectStatus.why");
LS_CAPS_ASSERT(sizeof(LsStartupView) == 904, "LsStartupView");
LS_CAPS_ASSERT(offsetof(LsStartupView, version) == 24, "LsStartupView.version");
LS_CAPS_ASSERT(offsetof(LsStartupView, menu_lang) == 888, "LsStartupView.menu_lang");
LS_CAPS_ASSERT(sizeof(LsStatsColumn) == 56, "LsStatsColumn");
LS_CAPS_ASSERT(offsetof(LsStatsColumn, part) == 12, "LsStatsColumn.part");
LS_CAPS_ASSERT(offsetof(LsStatsColumn, marked) == 52, "LsStatsColumn.marked");
LS_CAPS_ASSERT(sizeof(LsFrameStats) == 4824, "LsFrameStats");
LS_CAPS_ASSERT(offsetof(LsFrameStats, slot_ns) == 4816, "LsFrameStats.slot_ns");
LS_CAPS_ASSERT(offsetof(LsFrameStats, fps) == 40, "LsFrameStats.fps");
LS_CAPS_ASSERT(offsetof(LsFrameStats, columns) == 176, "LsFrameStats.columns");
LS_CAPS_ASSERT(offsetof(LsFrameStats, framegen_by) == 3760, "LsFrameStats.framegen_by");
LS_CAPS_ASSERT(offsetof(LsFrameStats, version) == 4144, "LsFrameStats.version");
LS_CAPS_ASSERT(offsetof(LsFrameStats, render) == 4496, "LsFrameStats.render");
#undef LS_CAPS_ASSERT
