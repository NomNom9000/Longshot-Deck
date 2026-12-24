// The start-up screen while the shaders are prepared: the view vk_main.cpp keeps, handed to the game side, which draws it
// (longshot-game screens/startup.rs); the upscalers asked in the background meanwhile.
#include "thread_stack.h"   // (macOS: a thread with the renderer's stack, not the 512 KiB default)
#include "settings/internal.h"
#include "vk_fsr4_fg.h"

namespace mkwvk {

std::mutex startup_mu;   // (the start-up screen's view, set from its own thread)
StartupView startup;
std::atomic<bool> startup_on{false};
std::atomic<float> startup_fade{0};   // (the start-up screen's fade to black at its end, 0 to 1: startup_fade_to)

std::string startup_text(const ProgressText& t) {
    if (t.empty()) return "";
    return fill_format(i18n::engine(t.key.c_str()), t.vars);
}


const char* renderer_version() { return LONGSHOT_VERSION; }

void startup_fade_to(float f) { startup_fade.store(f, std::memory_order_relaxed); }

// (longshot) The Upscaler row's one-time questions: NVIDIA's NGX started (dlss_probe), AMD's FSR 4 loaded
// (fsr4_probe), Intel's XeSS context made once (xess_probe), FSR 3.1's GPU check. Asked at the menu's first open, on the
// frame's thread, NGX's start alone holds that frame about 3 s: the game stands still and its sound runs on, out of
// step with a cutscene. So they are asked once on a thread of their own while the start-up screen shows, where nobody waits on
// them (and by the start-up's worker, vk_main.cpp prepare_with_screen: a start the launcher shows never sets this screen);
// each is locked and asked once (ngx_init, fsr4's load, fsr3::supported's static), so the menu's own calls at its
// open return at once, or wait for the rest of the one under way.
static void probe_upscalers_soon() {
    static std::once_flag once;
    std::call_once(once, [] {
        if (!dev.device) return;
        thread_stack::thread([] {
            const auto t0 = std::chrono::steady_clock::now();
            dlss_probe();
            dlss_fg_probe();   // (after DLSS's own answer: whether the Frame generation by row offers DLSS FG)
            fsr4_probe();
            fsr4_fg_probe();   // (whether the Frame generation by row offers AMD FSR 4 FG)
            xess_probe();
            (void)fsr3::supported();
            drs_probe_dirty.store(true, std::memory_order_release);
            logf("menu: the upscalers asked in the background while the start-up screen shows (%.0f ms)",
                 std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count());
        }).detach();
    });
}

void upscalers_probe_start() { probe_upscalers_soon(); }

/// (version 78) The start-up screen as it is now, for the game side, which draws it on UI (longshot-game
/// screens/startup.rs): its texts in the menu's language, its serial moved on whenever they or the bar or the fade change
int fill_startup_view(LsStartupView* out) {
    if (!out) return 0;
    *out = LsStartupView{};
    out->size = sizeof(LsStartupView);
    out->layout = LS_CAPS_LAYOUT;
    const std::string& run_name = test_run_name();
    static const std::string version = version_text(LONGSHOT_VERSION);
    const auto put = [](char* to, size_t cap, const std::string& t) {
        // (cut at a character, never inside one: UTF-8)
        size_t n = std::min(t.size(), cap - 1);
        while (n > 0 && n < t.size() && ((unsigned char)t[n] & 0xc0) == 0x80) n--;
        memcpy(to, t.data(), n), to[n] = 0;
    };
    // (the build's name and a run's, always: the menu's banner shows them too)
    put(out->version, sizeof out->version, version);
    put(out->run_name, sizeof out->run_name, run_name);
    put(out->menu_lang, sizeof out->menu_lang, i18n::lang_code());
    if (!startup_on.load(std::memory_order_acquire)) return 1;
    StartupView v;
    {
        std::lock_guard lk(startup_mu);
        v = startup;
    }
    out->on = 1;
    out->fraction = v.fraction >= 0 ? (float)std::min(v.fraction, 1.0) : -1.0f;
    out->fade = std::clamp(startup_fade.load(std::memory_order_relaxed), 0.0f, 1.0f);
    if (!v.version.empty()) put(out->version, sizeof out->version, v.version);
    if (!v.step.empty()) {   // ("STEP 2 OF 2" as "Step 2 of 2", in the menu's language)
        std::string step = v.step;
        for (size_t i = 1; i < step.size(); i++) step[i] = (char)tolower((unsigned char)step[i]);
        put(out->step, sizeof out->step, i18n::engine(step.c_str()));
    }
    put(out->title, sizeof out->title, startup_text(v.title));
    put(out->pct, sizeof out->pct, v.pct);
    put(out->left, sizeof out->left, startup_text(v.left));
    put(out->right, sizeof out->right, startup_text(v.right));
    put(out->hint, sizeof out->hint, startup_text(v.hint));
    // (the serial: a hash of what is shown, so the game side builds again only on a change)
    uint32_t h = 2166136261u;
    for (const unsigned char ch : std::string_view((const char*)out + 24, sizeof *out - 24)) h = (h ^ ch) * 16777619u;
    for (const float f : {out->fraction, out->fade}) {
        uint32_t bits;
        memcpy(&bits, &f, 4);
        h = (h ^ bits) * 16777619u;
    }
    out->serial = h | 1u;
    return 1;
}

void startup_screen(const StartupView* view) {
    if (!view) {
        startup_on.store(false, std::memory_order_release);
        startup_fade.store(0, std::memory_order_relaxed);
        return;
    }
    StartupView v = *view;
    if (v.version.empty()) v.version = version_text(LONGSHOT_VERSION);   // ("v2.0.5"; "v2.0.5 dev" between releases)
    {
        std::lock_guard lk(startup_mu);
        startup = v;
    }
    startup_on.store(true, std::memory_order_release);
    probe_upscalers_soon();
}

} // namespace mkwvk
