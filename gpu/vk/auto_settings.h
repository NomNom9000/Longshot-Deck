// The Quality preset "Auto (this PC)": the settings a PC starts with, from what it reports about itself (vk_auto.cpp,
// auto_for_gpu). gpu/vk/tests/settings/auto_settings.cpp
//
// One rule table, no list of GPU models: the facts a card reports reliably (its video memory, integrated or not, mesh shaders,
// NVIDIA RTX or AMD RDNA 4 for the upscalers) and the screen's size. How fast the card is, which a model list would only guess,
// is left to the measured tuning in play. Each choice says why, for the log line a bug report carries.
#pragma once
#include <cstdint>
#include <cstdio>
#include <cstring>

#include "gpu_clock.h"   // (DeckVariant: which Deck the reported name is, the one place those names live)
#include "upscaler_spec.h"

namespace auto_settings {

enum Vendor : int { OTHER = 0, NVIDIA = 1, AMD = 2, INTEL = 3 };

struct Hardware {
    int vendor = OTHER;
    bool integrated = false;
    bool handheld = false;      // (a Steam Deck or another handheld PC: its own small screen and a shared memory budget)
    gpu_clock::DeckVariant deck = gpu_clock::kNotDeck;
                                // (which Steam Deck the PC is, as gpu_clock.h deck_variant weighed it: from the model the
                                // machine names for itself (the LCD's Jupiter, the OLED's Galileo, host/deck_identity.h)
                                // or, where that is not to be read, from the name its graphics chip reports (the LCD's
                                // Custom GPU 0405, the OLED's 0932). kNotDeck for any other PC, handheld or not, and
                                // compared against kNotDeck, never as a bool. The two Decks report the same memory and
                                // the same screen, so only this answer tells them apart)
    bool mesh_native = true;    // (the card has mesh shaders, by its feature query; false: the fallback, the mesh programs as compute)
    bool mesh_as_compute = false;   // (this run runs them as compute all the same: RX_VK_MESH_SHADERS=compute, or Linux AMD's
                                    // Automatic. The card's tier is its own: not for the choice nor the fingerprint)
    bool rtx = false;           // (an NVIDIA RTX card: DLSS's tensor cores)
    bool rdna4 = false;         // (an AMD RDNA 4 card, an RX 9000 or Radeon AI PRO: FSR 4)
    bool dlss_built = false;    // (the game was built with NVIDIA's DLSS SDK)
    bool fsr4_built = false;    // (with AMD's FSR 4 runtime)
    bool xess_ready = false;    // (Intel's libxess.dll found and loaded: Intel XeSS on the Upscaler row. Only said in the
                                // choice's why, never chosen, and not part of the fingerprint)
    uint32_t vram_mb = 0;
    uint32_t ram_mb = 0;        // (0: not known)
    int threads = 0;            // (0: not known)
    int screen_w = 0, screen_h = 0;   // (the desktop's size in pixels; 0: not known)
    int refresh_hz = 0;
};

// What the profile sets. Indices are the menu's own: the Upscaler (upscaler_rows.h, ur::GAME...) and the Render resolution
// (canonical twelfth 0 or 4..=12). Not the Output resolution: it stays a new install's (hos_output_default) or the player's own. host/hos_main.c reads it
// at boot, before the card is known, so a size chosen here only applied at the next start, and a new install's first close of
// the menu asked to restart for it
struct Choice {
    int tier = 0;               // (the preset whose scaling holds: 1 Minimum ... 5 Ultra; VRAM budgets: texture_budget.h)
    int upscaler = 0;
    int resolution = 0;         // (0: the tier's own, as the preset sets it)
    gpu_clock::DeckVariant deck = gpu_clock::kNotDeck;
                                // (gpu_clock.h's DeckVariant: kDeckLcd / kDeckOled, kNotDeck for any other PC. Its picture
                                // holds at the panel's own size: its measured verdict is never made into a step in play
                                // (publish_load below, vk_auto.cpp auto_tune_measure))
    char why[480] = {};
};

// (generated from game/upscalers.toml via upscaler_spec.h so IDs never drift)
constexpr int GAME = static_cast<int>(mkwvk::upscaler_spec::Upscaler::Game);
constexpr int DLSS = static_cast<int>(mkwvk::upscaler_spec::Upscaler::Dlss);
constexpr int FSR4 = static_cast<int>(mkwvk::upscaler_spec::Upscaler::Fsr4);
constexpr int SGSR2 = static_cast<int>(mkwvk::upscaler_spec::Upscaler::Sgsr2);
constexpr int OFF = static_cast<int>(mkwvk::upscaler_spec::Upscaler::Off);
// (RES_FULL is the Render resolution's 100%: canonical twelfths 4..=12)
enum { RES_FULL = 12, RES_QUALITY = 8, RES_BALANCED = 7, RES_PERFORMANCE = 6, RES_ULTRA_PERFORMANCE = 4 };

// The Render resolution each preset sets (longshot-game engine_rules PRESETS; gpu/vk/tests/settings/auto_settings.cpp checks they agree):
// the tier's own, with the game's own upscaler (in twelfths)
constexpr int kTierResolution[] = {0, 6, 9, 12, 12, 12};

// The memory tier: the presets' own steps (Minimum 4 GB, Low 6, Balanced 8, High 12, Ultra 16+). High from 11.5 GB: chosen when
// High's 7.5 GB of textures and 2 GB of mirrors left a 10 or 11 GB card (RTX 3080, RX 6700, RTX 2080 Ti) too little for its
// targets and the upscaler, and 12 GB cards report 12,000-12,288 MB. An integrated GPU, a handheld or a card without mesh shaders starts at
// Minimum whatever its memory says: the memory it reports is shared with the system, or the fallback costs the frame more than
// the memory saves. The tier sets the scaling rows only: the VRAM budgets are the card's own (texture_budget.h, mirror_budget.h),
// the sizes these presets gave the cards they were for
inline int tier_of(const Hardware& h) {
    if (h.integrated || h.handheld || !h.mesh_native) return 1;
    const uint32_t mb = h.vram_mb;
    int t = mb <= 4608 ? 1 : mb <= 6656 ? 2 : mb <= 11776 ? 3 : mb <= 13312 ? 4 : 5;
    // (under 12 GB of RAM the game's memory and the copies the driver keeps of its textures leave little: a lower tier's
    // lighter rows, and texture_budget.h's smaller texture budget for such a PC)
    if (h.ram_mb && h.ram_mb < 12288 && t > 2) t = 2;
    return t;
}

inline void add(Choice& c, const char* text) {
    const size_t n = std::strlen(c.why);
    std::snprintf(c.why + n, sizeof c.why - n, "%s%s", n ? "; " : "", text);
}

inline Choice choose(const Hardware& h) {
    Choice c;
    c.tier = tier_of(h);
    char b[160];
    if (h.integrated) add(c, "integrated GPU: Minimum");
    else if (h.handheld) add(c, "handheld: Minimum");
    else if (!h.mesh_native) add(c, "no mesh shaders (the compute fallback): Minimum");
    else {
        std::snprintf(b, sizeof b, "%u MB of video memory: tier %d", (unsigned)h.vram_mb, c.tier);
        add(c, b);
        if (h.ram_mb && h.ram_mb < 12288 && c.tier == 2 && h.vram_mb > 6656) add(c, "under 12 GB of RAM: held at Low");
        if (h.mesh_as_compute) add(c, "mesh shaders run as compute this run (the card has them: its tier all the same)");
    }
    // The upscaler: the one the card has hardware for, else the game's own (on every card, and what the presets were tuned
    // on). At Minimum the game's own at its lowest share is the lightest
    // (an integrated GPU beside 4 threads or fewer, not a Steam Deck (which reports 4 with SMT off and has its own rule
    // below): Minimum's 50% was 60-220 ms of GPU time a frame in Kokiri Forest on an i3-1115G4's UHD Graphics (2 cores,
    // 4 threads, 16 GB), 3-5 fps. A third of each side is a ninth of the pixels. The game's own network has no 33% step
    // (game/upscalers.toml manual_twelfths starts at 6: the renderer would snap it to 50%), so no upscaler: Off's steps hold
    // 33%, the game's picture stretched as it comes, #3714)
    const bool few_threads = h.integrated && h.threads > 0 && h.threads <= 4 && h.deck == gpu_clock::kNotDeck;
    if (few_threads) {
        c.upscaler = OFF;
        c.resolution = RES_ULTRA_PERFORMANCE;
        add(c, "4 threads or fewer: no upscaler at 33%");
    } else if (c.tier >= 2 && h.rtx && h.dlss_built) {
        c.upscaler = DLSS;
        c.resolution = c.tier == 2 ? RES_PERFORMANCE : c.tier == 3 ? RES_BALANCED : RES_QUALITY;
        add(c, c.tier == 2 ? "NVIDIA RTX: DLSS Performance" : c.tier == 3 ? "NVIDIA RTX: DLSS Balanced" : "NVIDIA RTX: DLSS Quality");
    } else if (c.tier >= 2 && h.rdna4 && h.fsr4_built) {
        c.upscaler = FSR4;
        c.resolution = c.tier == 2 ? RES_PERFORMANCE : c.tier == 3 ? RES_BALANCED : RES_QUALITY;
        add(c, c.tier == 2 ? "AMD RDNA 4: FSR 4 Performance" : c.tier == 3 ? "AMD RDNA 4: FSR 4 Balanced" : "AMD RDNA 4: FSR 4 Quality");
    } else {
        // (Intel XeSS is never chosen here: it runs only with Intel's own DLL beside the game, whose version the player picked,
        // it has not been measured against the game's own network on Intel's GPUs, and the network was what the presets were
        // tuned on. A PC that has it is told it is there)
        add(c, h.rtx && !h.dlss_built ? "the game's own upscaler (this build has no DLSS)"
               : h.rdna4 && !h.fsr4_built ? "the game's own upscaler (this build has no FSR 4)"
               : h.vendor == INTEL && h.xess_ready ? "the game's own upscaler (Intel XeSS is there: choose it in the Upscaler row)"
                                                   : "the game's own upscaler");
    }
    // (the Steam Deck, LCD and OLED alike: the row at 100% of its Output resolution, which is what Deck players pick by
    // hand. Minimum's 50% is 640x400 on the Deck's 1280x800 screen, which Deck players read as a blurry game and work
    // around by picking 100% themselves, and asking which settings to use (issue #1377). What 100% lands on is the Output
    // resolution's business, not this row's: output.rs default_size gives a Deck its screen's own size whenever that has
    // fewer pixels than the game's 2560x1440, and settings_now.rs output_fact leaves a handheld start's Output resolution
    // the host's, so at its own screen 100% is the panel's 1280x800 - both panels are 1280x800 (Valve's spec for the LCD
    // and the OLED), so the one row covers both variants. Started docked to a bigger display, hos_output_default gives the
    // game's own docked start size instead (2560x1440, or a saved output_res), and 100% is that size: the row is a share of
    // the Output resolution, never a cap on a monitor the player chose.
    // Measured on both rows on an LCD Deck at nightly-1354 in the scene that runs worst on it here (Kokiri Forest's turn
    // and move cell): 44 fps at 50% against 35 at 100%, about 18% of the frame, no frame over 60 ms in either arm, and the
    // sharper picture is what the Deck's players ask for (pull request #3502; the OLED is asked for). Only the Deck, by
    // its model or its reported name: another handheld keeps Minimum's own, which has not been measured here)
    if (h.deck != gpu_clock::kNotDeck) {
        c.deck = h.deck;
        c.upscaler = SGSR2;
        c.resolution = RES_PERFORMANCE;   // (50%: canonical twelfth 6 for the Steam Deck Ultra Performance profile)
        add(c, h.deck == gpu_clock::kDeckOled
                   ? "Steam Deck OLED: SGSR2 at 50% of its Output resolution"
                   : "Steam Deck LCD: SGSR2 at 50% of its Output resolution");
    }
    return c;
}

// The hardware's fingerprint (LsCapabilities.auto_fingerprint): the game chooses again when its auto_for setting is another
// (longshot-game settings_now start_facts). What is in it, and what that costs a Deck:
// - the card's reported ids and its bucketed video memory, the screen's size, and whether the build has DLSS or FSR 4 and the
//   card has mesh shaders. A driver update that reports different ids, or a Deck docked to another display before it
//   launches, changes it, and the game runs Auto's choice again for that screen. That is main's rule, unchanged here. The
//   re-choice is not free on any PC: it re-applies the preset's rows and clears the tuning's history (settings_now.rs
//   start_facts and its auto_steps/auto_tuned clearing), so a Deck that had stepped its row by the old rule gets the row
//   this rule picks. What this change makes harmless is the outcome, not the cost: the row is the menu's 100% whatever the
//   screen is (choose below, and the docked arms in gpu/vk/tests/settings/auto_settings.cpp).
// - not the thread count: an integrated GPU on 4 threads or fewer that already chose by the old rule keeps its Game's own
//   at 50% until its hardware changes or its player sets the Quality preset row to another preset and back to Auto, which
//   chooses again and gives Off at 33% (#3714)
// - not which Deck it is, not even being a Deck: a Deck that already has settings for its hardware is not made to choose
//   again by this change. So a Deck that picked Auto before it existed keeps the row it was given until its hardware
//   changes or its player sets the Quality preset row to another preset and back to Auto, which chooses again. A player who
//   changed the Render resolution by hand is on Custom by then and keeps their own (settings_now.rs), which is the group
//   that already fixed this for themselves (pull request #3502, and the owner's call of 2026-12-08 that the re-pick is the
//   way to reach the rest)
inline uint64_t fingerprint(const Hardware& h, uint32_t vendor_id, uint32_t device_id) {
    uint64_t f = 1469598103934665603ull;
    const uint64_t parts[] = {vendor_id, device_id, h.vram_mb >> 8, (uint64_t)h.screen_w, (uint64_t)h.screen_h,
                              (uint64_t)h.dlss_built, (uint64_t)h.fsr4_built, (uint64_t)h.mesh_native};
    for (uint64_t p : parts) f = (f ^ p) * 1099511628211ull;
    return f;
}

// Measured in play, for the game's tuning (longshot-game engine_rules auto_tune, which steps the Render resolution): each
// window is the replay's 120 presents (vk_replay.cpp): the GPU's time a frame, the draws a frame and the frame rate. Only
// windows of play count (150 draws a frame or more, as the control bridge's "play"; menus and loading screens draw fewer).
// After kWindows of them, their middle values say (LsRendererStatus.auto_load, game/settings_caps.h LS_LOAD_*):
// - frames missed (under 95% of the cap) and the GPU over 90% of the cap's frame time: OVER, a smaller picture would help,
//   where it would reach the cap: the frame shown less the GPU's time, plus that time at the smallest picture two steps down
//   (lightest_share: its pixels' share of now's, as engine_rules auto_tune steps), within the cap's frame time again. A
//   165 Hz screen with no cap (an RTX 3060 laptop at 75 fps, the GPU at 9.4 ms of 13.3) went 75% -> 67% -> 50% for 88 fps,
//   far from 165
// - else, frames missed with the GPU idle for a quarter of the frame shown or more: CPU, the game's threads or the replay
//   hold it, and a smaller picture would not help (that laptop)
// - the cap held and the GPU under 50% of its frame time: ROOM
// - else: HELD (the GPU busy the whole frame where no smaller picture reaches the cap among them)
constexpr int kWindows = 8;
enum Load : int { LOAD_NONE = 0, LOAD_OVER = 1, LOAD_CPU = 2, LOAD_ROOM = 3, LOAD_HELD = 4 };
struct Tuning {
    float gpu_ms[kWindows] = {}, fps[kWindows] = {};
    int n = 0;          // (play windows gathered since the last verdict, or since the picture changed)
    float gpu_mid = 0, fps_mid = 0;   // (the middle values the last verdict was made on: for the log)
};
inline float middle(float* v, int n) {   // (the median; sorts v)
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0 && v[j] < v[j - 1]; j--) { const float t = v[j]; v[j] = v[j - 1]; v[j - 1] = t; }
    return n % 2 ? v[n / 2] : (v[n / 2 - 1] + v[n / 2]) / 2;
}
// One window: LOAD_NONE while gathering, else what the windows say. cap_fps: the cap the game runs to (the display's refresh
// when uncapped)
inline Load measure(Tuning& t, float gpu_ms, float draws, float fps, float cap_fps, float lightest_share) {
    if (draws < 150 || !(gpu_ms > 0) || !(fps > 0) || !(cap_fps > 0)) return LOAD_NONE;
    t.gpu_ms[t.n] = gpu_ms, t.fps[t.n] = fps;
    if (++t.n < kWindows) return LOAD_NONE;
    const float g = middle(t.gpu_ms, t.n), f = middle(t.fps, t.n), budget = 1000.0f / cap_fps;
    t.n = 0, t.gpu_mid = g, t.fps_mid = f;
    const bool missed = f < cap_fps * 0.95f;
    const float frame = 1000.0f / f, rest = frame > g ? frame - g : 0.0f;
    if (missed && g > 0.9f * budget && rest + g * lightest_share <= budget / 0.95f) return LOAD_OVER;
    if (missed && g < 0.75f * frame) return LOAD_CPU;
    if (!missed && g < 0.5f * budget) return LOAD_ROOM;
    return LOAD_HELD;
}

// Whether this run's measured verdict becomes a fact the game can step on (LsRendererStatus.auto_load, which
// longshot-game settings_now takes as engine_rules auto_tune: a step lighter or heavier). LOAD_NONE never does anywhere:
// it means the windows are still gathering. A Steam Deck's picture is its own panel's, and from there the ladder has one
// way to go, back to Minimum's blur (auto_settings.h choose's Deck rule, pull request #1377), so on a Deck the verdict is
// measured and logged for the bug report and never published. A player who wants the smaller picture sets the row
// themselves, which leaves Auto for Custom, and the step is theirs (gpu/vk/tests/settings/auto_settings.cpp runs these arms)
inline bool publish_load(gpu_clock::DeckVariant deck, Load load) {
    return load != LOAD_NONE && deck == gpu_clock::kNotDeck;
}

} // namespace auto_settings
