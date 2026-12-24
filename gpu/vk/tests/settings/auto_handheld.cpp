// The Quality preset Auto (this PC)'s handheld detection (vk_main.cpp auto_profile, cut) given to auto_settings.h's choose():
// Steam's SteamDeck=1 makes a handheld only of an integrated GPU (Gaming Mode desktops with a discrete card choose by their
// card); the Steam Deck (Jupiter, Galileo; Custom GPU 0405 and 0932) is Minimum at 50% with SGSR2, another handheld
// keeps Minimum's own resolution.
#include "check.h"
#include "std_all.h"
#include "gpu/vk/auto_settings.h"
#include "gpu/vk/gpu_clock.h"   // (deck_variant: the one place the Deck's reported names live)
#include "gpu/vk/deck_ultra.h"
#ifdef _WIN32   // (no setenv or unsetenv in Windows' C runtime: _putenv_s, an empty value taking the variable away)
static int setenv(const char* name, const char* value, int) { return _putenv_s(name, value); }
static int unsetenv(const char* name) { return _putenv_s(name, ""); }
#endif
enum { VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU = 1, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU = 2 };
struct Props { int deviceType; char deviceName[256]; unsigned vendorID; };
// (what the machine itself names its model - the Deck LCD's Jupiter, the OLED's Galileo - is read once by the game and
// asked for here as a stub, so an arm can say which machine it is pretending to be. DECK_ID_UNKNOWN: no such folder, which
// is a Windows PC or a container, where the reported GPU name is the only answer)
static DeckIdentity g_identity = DECK_ID_UNKNOWN;
static DeckIdentity deck_identity() { return g_identity; }
static ::auto_settings::Hardware detect(const Props& p) {
    ::auto_settings::Hardware hw;
    hw.vendor = ::auto_settings::AMD;
#include "cut/settings_handheld.inc"
    return hw;
}
static void check(const char* what, int type, const char* name, const char* steamdeck, int handheld, int tier, int res,
                  unsigned vram, ::gpu_clock::DeckVariant deck_want = ::gpu_clock::kNotDeck, int out_w = 0, int out_h = 0,
                  DeckIdentity identity = DECK_ID_UNKNOWN) {
    // (handheld -1: either; an integrated GPU is Minimum whichever. res: the Render resolution Auto chooses, 0 the tier's
    // own, pinned as the menu's number rather than the constant the rule assigns. deck_want: gpu_clock.h's DeckVariant the
    // detection reaches choose() with. out_w/out_h: the screen it opens on, which is what the Output resolution starts at.
    // identity: what the machine names its model, which is the first answer deck_variant weighs and the name the fallback)
    g_identity = identity;
    Props p{type, {}, 0x1002};
    std::snprintf(p.deviceName, sizeof p.deviceName, "%s", name);
    if (steamdeck) setenv("SteamDeck", steamdeck, 1); else unsetenv("SteamDeck");
    ::auto_settings::Hardware hw = detect(p);
    hw.vram_mb = vram, hw.ram_mb = 32768, hw.mesh_native = true, hw.screen_w = out_w, hw.screen_h = out_h;
    const ::auto_settings::Choice c = ::auto_settings::choose(hw);
    if ((handheld >= 0 && (int)hw.handheld != handheld) || c.tier != tier || c.resolution != res || c.deck != deck_want ||
        (deck_want != ::gpu_clock::kNotDeck && c.upscaler != ::auto_settings::SGSR2)) {
        char failed[512];
        std::snprintf(failed, sizeof failed, "%s: handheld %d (want %d), tier %d (want %d), render resolution %d (want %d), deck %d (want %d), upscaler %d: %s",
                      what, hw.handheld, handheld, c.tier, tier, c.resolution, res, (int)c.deck, (int)deck_want, c.upscaler, c.why);
        FAIL_CHECK(failed);
    }
}
TEST_CASE("Steam Deck Ultra Performance profile uses SGSR2 at 50 percent") {
    const ::mkwvk::deck_ultra::Profile lcd =
        ::mkwvk::deck_ultra::choose(true, ::gpu_clock::kDeckLcd);
    const ::mkwvk::deck_ultra::Profile oled =
        ::mkwvk::deck_ultra::choose(true, ::gpu_clock::kDeckOled);
    CHECK(lcd.active && lcd.render_twelfth == 6 &&
          lcd.upscaler == ::mkwvk::upscaler_rows::SGSR2 && lcd.world_lod_bias == 1.75f);
    CHECK(oled.active && oled.render_twelfth == 6 &&
          oled.upscaler == ::mkwvk::upscaler_rows::SGSR2 && oled.world_lod_bias == 1.75f);
    CHECK(!::mkwvk::deck_ultra::choose(true, ::gpu_clock::kNotDeck).active);
}

TEST_CASE("Auto (this PC) tells a handheld, and which Deck, from the machine and its GPU") {
    const int I = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, D = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;
    // (which Deck it is, before it reaches choose(): the machine's own model name first, the reported GPU name as the
    // fallback. Jupiter is the LCD, Galileo the OLED, and either wins over a name that says nothing; a name says a Deck on
    // its own where the machine's identity cannot be read)
    if (::gpu_clock::deck_variant(::DECK_ID_LCD, "AMD Radeon RX 6600 (RADV NAVI23)") != ::gpu_clock::kDeckLcd ||
        ::gpu_clock::deck_variant(::DECK_ID_OLED, "") != ::gpu_clock::kDeckOled ||
        ::gpu_clock::deck_variant(::DECK_ID_UNKNOWN, "AMD Radeon RX 6600 (RADV NAVI23)") != ::gpu_clock::kNotDeck ||
        ::gpu_clock::deck_variant(::DECK_ID_UNKNOWN, "AMD Custom GPU 0932 (RADV VANGOGH)") != ::gpu_clock::kDeckOled) {
        FAIL_CHECK("deck_variant: which Deck the machine's name and the GPU's name say together");
    }
    // (which Deck the reported name is, on its own: the one place the names are read. LCD 0405, OLED 0932,
    // anything else no Deck; any case, and the model's digits must end there)
    if (::gpu_clock::deck_variant("AMD Custom GPU 0405 (RADV VANGOGH)") != ::gpu_clock::kDeckLcd ||
        ::gpu_clock::deck_variant("AMD Custom GPU 0932 (RADV VANGOGH)") != ::gpu_clock::kDeckOled ||
        ::gpu_clock::deck_variant("AMD Radeon RX 6600 (RADV NAVI23)") != ::gpu_clock::kNotDeck ||
        ::gpu_clock::deck_variant("amd custom gpu 0405 (radv vangogh)") != ::gpu_clock::kDeckLcd ||
        ::gpu_clock::deck_variant("AMD Custom GPU 04050 (RADV VANGOGH)") != ::gpu_clock::kNotDeck ||
        ::gpu_clock::deck_variant("AMD Custom GPU 093 (RADV VANGOGH)") != ::gpu_clock::kNotDeck) {
        FAIL_CHECK("deck_variant: which Deck the reported name is");
    }
    // (the two Decks: Minimum's tier, and the picture at 50% with SGSR2, by the name each reports; the memory
    // figures are the Deck's own log: "VRAM 6144 MB ... RAM 14798 MB" on the LCD, Mesa 26.2.0-devel). The row is the
    // menu's 50%: twelfth 6. Docked, it remains a share of the Output resolution.
    check("Steam Deck OLED", I, "AMD Custom GPU 0932 (RADV VANGOGH)", "1", 1, 1, 6,     6144, ::gpu_clock::kDeckOled, 1280, 800,
          ::DECK_ID_OLED);
    // (a Deck whose driver answers by a name this build has never seen - a Mesa version that renames the APU, or a build
    // string we do not match - is still a Deck, because the machine says so: the panel's own 100% either way)
    check("Steam Deck OLED, its GPU under a name we do not know", I, "AMD Radeon Graphics (RADV VANGOGH)", "1", 1, 1, 6,
          6144, ::gpu_clock::kDeckOled, 1280, 800, ::DECK_ID_OLED);
    check("Steam Deck LCD outside Steam", I, "AMD Custom GPU 0405 (RADV VANGOGH)", nullptr, 1, 1, 6, 6144, ::gpu_clock::kDeckLcd, 1280, 800,
          ::DECK_ID_LCD);
    check("Steam Deck LCD docked at 1440p", I, "AMD Custom GPU 0405 (RADV VANGOGH)", "1", 1, 1, 6, 6144, ::gpu_clock::kDeckLcd, 2560, 1440,
          ::DECK_ID_LCD);
    check("Steam Deck OLED docked at 4K", I, "AMD Custom GPU 0932 (RADV VANGOGH)", "1", 1, 1, 6, 6144, ::gpu_clock::kDeckOled, 3840, 2160,
          ::DECK_ID_OLED);
    // (a machine whose firmware says Jupiter is a handheld whatever its renderer answers by, integrated or not: the model
    // name is the device's own answer, so a Deck whose APU is passed through or reported as some other card still gets
    // Minimum's tier with the panel's 100%, and not a desktop's tier with a Deck's row bolted onto it)
    check("Jupiter by firmware, its renderer reporting a discrete card", D, "AMD Radeon RX 6600 (RADV NAVI23)", nullptr, 1, 1,
          6, 8176, ::gpu_clock::kDeckLcd, 2560, 1440, ::DECK_ID_LCD);
    // (a handheld that is not a Deck keeps Minimum's own Render resolution: the rule is measured on Decks. Steam's flag on an
    // integrated GPU still makes it a handheld, which is what the SteamDeck=1 branch is for, so its answer is pinned)
    check("another integrated GPU under Steam's Gaming Mode", I, "AMD Radeon 780M (RADV PHOENIX)", "1", 1, 1, 0, 8192, ::gpu_clock::kNotDeck, 1280, 800);
    check("RX 7900 XTX under Steam's Gaming Mode (SteamDeck=1)", D, "AMD Radeon RX 7900 XTX (RADV NAVI31)", "1", 0, 5, 0, 24560, ::gpu_clock::kNotDeck, 2560, 1440);
    check("RX 7900 XTX on the desktop", D, "AMD Radeon RX 7900 XTX (RADV NAVI31)", nullptr, 0, 5, 0, 24560, ::gpu_clock::kNotDeck, 2560, 1440);
    check("RX 6600 under Steam's Gaming Mode (SteamDeck=1)", D, "AMD Radeon RX 6600 (RADV NAVI23)", "1", 0, 3, 0, 8176, ::gpu_clock::kNotDeck, 2560, 1440);
}

#include "source_text.h"

TEST_CASE("the machine's answers are read once a run") {
    const std::string profile = src_block(read_repo_file("gpu/vk/vk_main.cpp"), "void auto_profile() {");
    const std::string before = profile.substr(0, src_at(profile, "hw.integrated = "));
    CHECK((src_has(before, "static bool done") && src_has(before, "if (done) return;")));
}
