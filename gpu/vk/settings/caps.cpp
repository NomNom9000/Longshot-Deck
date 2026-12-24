// What only the renderer knows, for the game (#2434): what this PC can run (fill_capabilities, game/settings_caps.h) and
// what the renderer does now (fill_renderer_status). Plain facts and reason codes: the words are the game's.
#include "settings/internal.h"
#include "settings/settings_apply.h"
#include "framegen_route.h"   // (fg_max_made_frames: active maker's per-frame cap)
#include "vk_rt.h"   // (rt::scene_supported: whether the Ray tracing rows are offered)
#include "rt_offered.h"
#include "vk_reflex.h"   // (reflex_fg_holds_on: the NVIDIA Reflex row's hint)
#include "vk_shader.h"   // (program_upscale_flags: cached left-out and software-multiply networks)
#include "game_upscale_policy.h"   // (shared gameplay upscaling fallback decision)
#include "shader_recompiler/backend/spirv/mma_layout.h"   // (mma_software, mma_wmma16: Game's own fallback hint)
#include "vk_fsr4_fg.h"   // (fsr4_fg_forced: RX_VK_FSR4_FG=1)

namespace mkwvk {

namespace {
/// A name copied into a fixed field, NUL-ended, cut at a character's end (caps_name)
void put_name(char* out, size_t cap, const std::string& name) { caps_name(out, cap, name.c_str()); }
/// Gameplay upscaling path for `Game's own` on this GPU (shared with vk_shader.cpp / vk_draw.cpp).
game_upscale_policy::Path game_upscale_path() {
    if (!dev.coopmat_ready.load(std::memory_order_acquire)) return game_upscale_policy::Path::Native;
    const uint64_t key = game_upscale_policy::gameplay_key_for_resolution(effective_resolution_id());
    static const bool no_f16 = env_on("RX_VK_NO_F16");
    static const char* const env_network_keep = getenv("RX_VK_NETWORK_KEEP");
    static const char* const env_taau_keys = getenv("RX_VK_TAAU_KEYS");
    game_upscale_policy::Inputs in{};
    in.native_mma = dev.native_mma;
    in.mma_software = Shader::Backend::SPIRV::mma_software;
    in.networks_left_out = dev.policy.networks_left_out;
    in.mma_wmma16 = Shader::Backend::SPIRV::mma_wmma16;
    const ProgramUpscaleFlags flags = program_upscale_flags(key);
    in.wmma16_fits = !flags.software;
    in.cached_left_out = flags.left_out;
    in.no_f16 = no_f16;
    in.shader_f16 = dev.vk12.shaderFloat16;
    in.push_descriptor = dev.push_descriptor && vkCmdPushDescriptorSetKHR != nullptr;
    in.env_network_keep = env_network_keep;
    in.env_taau_keys = env_taau_keys;
    return game_upscale_policy::classify(key, in);
}
}  // namespace

namespace {
// (the game's picture and the window it is shown in, as the last present had them: note_present_sizes)
std::atomic<uint64_t> present_sizes{0};
}  // namespace
bool filter_needed() {
    const uint64_t v = present_sizes.load(std::memory_order_relaxed);
    return upscaler_rows::filter_needed((unsigned)(v >> 48), (unsigned)(v >> 32) & 0xffff, (unsigned)(v >> 16) & 0xffff,
                                        (unsigned)v & 0xffff);
}

void note_present_sizes(uint32_t picture_w, uint32_t picture_h, uint32_t window_w, uint32_t window_h) {
    const auto c = [](uint32_t v) { return (uint64_t)std::min(v, 0xffffu); };
    present_sizes.store(c(picture_w) << 48 | c(picture_h) << 32 | c(window_w) << 16 | c(window_h), std::memory_order_relaxed);
}

/// (the upscalers' answers asked for first: the capabilities say what runs)
void probe_upscalers_first() { (void)upscalers_available(), (void)dlss_why(); }

bool intel_compiler_row();
void caps_reshade(LsCapabilities* out);    // (settings/reshade.cpp: #2434)
void caps_upscaler(LsCapabilities* out);   // (settings/upscaler.cpp: why DLSS, FSR and XeSS are not offered)

int fill_capabilities(LsCapabilities* out) {
    if (!out) return 0;
    *out = LsCapabilities{};
    out->size = sizeof(LsCapabilities);
    out->layout = LS_CAPS_LAYOUT;
    if (!dev.props.vendorID) return 0;   // (the card not chosen yet)
    probe_upscalers_first();
    const unsigned up = upscalers_available();
    const auto has = [&](int upscaler, uint32_t bit) { return (up & ur::bit(upscaler)) ? bit : 0u; };
    uint32_t bits = has(ur::DLSS, LS_CAP_DLSS) | has(ur::FSR3, LS_CAP_FSR3) |
                    has(ur::FSR4, LS_CAP_FSR4) | has(ur::XESS, LS_CAP_XESS) |
                    has(ur::SGSR2, LS_CAP_SGSR2);
    if (framegen_by_dlss_offered()) bits |= LS_CAP_DLSS_FG;
    if (framegen_by_fsr4_offered()) bits |= LS_CAP_FSR4_FG;
    bits |= LS_CAP_BUILTIN_FG | LS_CAP_FSR3_FG | LS_CAP_FRAMEGEN | LS_CAP_PRESENT_QUEUE | LS_CAP_MICROPHONE;
    if (dev.hdr || (dev.hdr_sdr_why != hdr_sdr_no_extension && dev.hdr_sdr_why != hdr_sdr_driver)) bits |= LS_CAP_HDR;
    if (reflex_available()) bits |= LS_CAP_REFLEX;
    if (antilag_available()) bits |= LS_CAP_ANTI_LAG;
    if (intel_compiler_row()) bits |= LS_CAP_INTEL;
    if (dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) bits |= LS_CAP_LAPTOP;   // (integrated graphics: a declaration's needs = "laptop")
    if (fsr4_why() == FSR_OK && fsr4_lite_available()) bits |= LS_CAP_FSR4_LITE;   // (the FSR 4 model: ur::fsr4_model_shown)
    if (dlss5_offered()) bits |= LS_CAP_DLSS5;   // (DLSS 5 and its rows: settings/dlss5.cpp)
    if (dlss5_offered() && dlss5_model_offered()) bits |= LS_CAP_DLSS5_MODEL;   // (the DLSS 5 model's choice)
    if (sim_turf_pools_available()) bits |= LS_CAP_SIM_TURF;   // (#2772: the simulated turf around Link, settings/sim_turf.cpp)
    if (rt_rows_offered(rt::scene_supported(), dev.props.vendorID, dev.props.deviceName)) bits |= LS_CAP_RAY_TRACING;   // (the Ray tracing rows)
    if (dev.vrs_capable) bits |= LS_CAP_VRS;   // (Variable Rate Shading (VRS) rows: VK_KHR_fragment_shading_rate + R8_UINT storage)
    out->has = bits;
    out->vendor = dev.props.vendorID;
    out->refresh_mhz = (uint32_t)std::max(0, display_refresh_mhz());
    out->framegen_most = 8;   // (Frame generation's 8x: DLSS FG's own most is the row's line, framegen_capped)
    out->auto_tier = (uint8_t)std::clamp(auto_choice.tier, 0, 5);
    out->auto_upscaler = (uint8_t)std::clamp(auto_choice.upscaler, 0, (int)ur::kUpscalers - 1);   // (the game's Auto, #2434)
    out->auto_resolution = scale_twelfth::is_valid_twelfth(auto_choice.resolution) ? (uint8_t)auto_choice.resolution : 0u;
    std::lock_guard lk(settings_mu);
    // (each list's ids beside its names: the game keeps the chosen device's id, and its name for while it is unplugged;
    // the audio, monitor and NFC lists are the game's own, api services/devices.rs)
    for (size_t i = 0; i < gpu_device_names.size() && out->n_gpus < LS_CAPS_NAMES; i++) {
        put_name(out->gpu_ids[out->n_gpus], LS_CAPS_ID_BYTES, gpu_choice::card_id(gpu_device_cards, (int)i));
        put_name(out->gpus[out->n_gpus++], LS_CAPS_NAME_BYTES, gpu_device_names[i]);
    }
    // (the facts the game's rules go by: Auto (this PC)'s hardware, the switches that keep a first start off it,)
    out->auto_fingerprint = auto_fp;
    out->low_spec = env_on("RX_VK_LOW_SPEC") ? 1 : 0;
    out->auto_preset_off = env_int("RX_VK_AUTO_PRESET", 1) ? 0 : 1;
    // (#2434: what the rows knew alone: the lists, the reasons, Frame generation's ends)
    out->fg_maker_most = (uint8_t)std::clamp(framegen_most(), 0, 255);
    const auto forced = framegen_route::fg_forced_maker(dlss_fg_forced(), fsr4_fg_forced());
    out->framegen_by_fixed = forced == framegen_route::Maker::Dlss ? 1 : forced == framegen_route::Maker::Fsr4 ? 2 : 0;
    caps_reshade(out);
    out->n_menu_langs = 0, out->n_game_langs = 0;   // (the languages by their own names: the Menu language's after Auto)
    for (int i = 0; i < i18n::lang_count() && out->n_menu_langs < LS_CAPS_LANGS; i++)
        caps_name(out->menu_langs[out->n_menu_langs++], LS_CAPS_NAME_BYTES, i18n::lang_name(i));
    for (int i = 0; i < i18n::game_lang_count() && out->n_game_langs < LS_CAPS_LANGS; i++)
        caps_name(out->game_langs[out->n_game_langs++], LS_CAPS_NAME_BYTES, i18n::game_lang_name(i));
    caps_upscaler(out);
    // (the settings locked now and why: the modules' lock functions, RENDERER_LOCK, apart from the rows)
    for (const settings_reg::Lock& lock : settings_reg::locks()) {
        const char* why = lock.why();
        if (!why || out->n_locked >= LS_CAPS_LOCKS) continue;
        LsLocked& l = out->locked[out->n_locked++];
        snprintf(l.key, sizeof l.key, "%s", lock.key);
        snprintf(l.why, sizeof l.why, "%s", why);
    }
    // (moves on when a list or a lock does: the game reads them again)
    uint64_t lists = 1469598103934665603ull;
    const auto mix = [&](const void* p, size_t n) {
        for (size_t i = 0; i < n; i++) lists = (lists ^ ((const unsigned char*)p)[i]) * 1099511628211ull;
    };
    mix(out->reshade_files, sizeof out->reshade_files);
    mix(out->upscaler_why, sizeof out->upscaler_why), mix(out->locked, sizeof out->locked);
    mix(out->aspects, sizeof out->aspects), mix(&out->aspect_monitors, sizeof out->aspect_monitors);
    mix(&out->n_menu_langs, sizeof out->n_menu_langs);
    mix(&out->refresh_mhz, sizeof out->refresh_mhz);
    mix(&out->has, sizeof out->has);   // (hashed: shifted into the high bits, a 25th capability fell off the end)
    out->generation = ((uint64_t)out->n_sizes << 32 ^ out->n_gpus) ^ lists;

    return 1;
}

int fill_renderer_status(LsRendererStatus* out) {
    if (!out || (out->size != 0 && out->size < sizeof(LsRendererStatus))) return 0;
    *out = LsRendererStatus{};
    out->size = sizeof(LsRendererStatus);
    out->layout = LS_CAPS_LAYOUT;
    const int family = upscaler_family_now();
    out->upscaler = family == HOS_UPSCALER_DLSS ? LS_RUNNING_DLSS
                    : family == HOS_UPSCALER_FSR ? LS_RUNNING_FSR
                    : family == HOS_UPSCALER_XESS ? LS_RUNNING_XESS : LS_RUNNING_NONE;
    out->running_upscaler = (uint8_t)(std::clamp(upscaler(), 0, (int)ur::kUpscalers - 1) + 1);
    out->memory_tier = (uint8_t)std::clamp(memory_tier_now(), 0, 5);
    out->render_thread = (uint8_t)((render_thread_wanted() ? 1 : 0) | (recorder_thread_wanted() ? 2 : 0));
    // (hdr_native, the rest: vk_replay.cpp renderer_status)
    // (menu_open, close_asked, preview_seconds, question and pipeline_list are the game's own: api services)
    snprintf(out->menu_lang, sizeof out->menu_lang, "%s", i18n::lang_code());
    {   // (the rows' lines the game words: Frame generation's and its maker's, HDR's)
        unsigned most = 0;
        out->fg_maker = (uint8_t)framegen_maker();
        out->fg_unavailable = (uint8_t)((dlss_fg_unavailable() & 0x7f) | (dlss_fg_forced() ? 0x80 : 0));
        out->fg_skip = (uint8_t)std::clamp(dlss_fg_skip(&most), 0, 255);
        out->fg_most = (uint8_t)std::min(most, 255u);
        out->dlss_why = (uint8_t)dlss_why();
        out->hdr_sdr_why = (uint8_t)dev.hdr_sdr_why;
        // (the devices' bits, the NFC scan, the microphone test and the vibration are the game's: api services/devices.rs)
        // (MFG Unlocker: only on an RTX 20, 30 or 40 where DLSS FG can run, so no other GPU's DLLs are ever looked at)
        const int mfg_from = mfg_unlocker_experimental_from();
        const bool mfg = mfg_from != 0 && dlss_fg_unavailable() == 0 && mfg_unlocker_loaded();
        const game_upscale_policy::Path upscale_path = game_upscale_path();
        out->row_bits = (filter_needed() ? 0u : LS_ROW_FILTER_UNNEEDED) |
                        (ur::cnn_for_vram(ur::MODEL_K, device_vram_bytes(), dlss_feature_quality()) ? LS_ROW_DLSS_SMALL_VRAM : 0u) |
                        (auto_hw_handheld.load(std::memory_order_relaxed) ? LS_ROW_HANDHELD : 0u) |
                        (reflex_fg_holds_on() ? LS_ROW_REFLEX_FG : 0u) |
                        (mfg && mfg_from == 2 ? LS_ROW_MFG_UNLOCKER_FROM_2X : 0u) |
                        (mfg && mfg_from == 3 ? LS_ROW_MFG_UNLOCKER_FROM_3X : 0u) |
                        (upscale_path == game_upscale_policy::Path::Fallback ? LS_ROW_GAME_UPSCALE_FALLBACK : 0u) |
                        (upscale_path == game_upscale_policy::Path::Software ? LS_ROW_GAME_UPSCALE_SOFTWARE : 0u) |
                        (vrs_attach_overlay_ready() ? LS_ROW_VRS_ATTACH_ACTIVE : 0u) |
                        (dev.vrs_attach && dev.vrs_attach_storage ? LS_ROW_VRS_BOOTED : 0u);
        if (const char* e = dlss_preset_env())
            out->dlss_env_preset = (uint8_t)ur::preset_letter(ur::dlss_preset(opts.dlss_model, e));
        // (NVIDIA Streamline and the Frame generation rows' restarts: settings/framegen.cpp framegen_status_bits)
        out->fg_bits = (uint8_t)framegen_status_bits();
        out->fg_running = (uint8_t)std::clamp(framegen_running(), 0, 8);
        out->fg_through = (uint8_t)framegen_through_row();   // (the DLSS FG through row's state: settings/framegen.cpp)
    }
    // (what Auto (this PC) measured in play, for the game's tuning: auto_tune_measure)
    out->auto_load = auto_load.load(std::memory_order_relaxed);
    out->auto_load_serial = auto_load_serial.load(std::memory_order_acquire);
    // (picture_size holds the picture's whole output size; Rust facts.rs computes fixed twelfth and DRS floor sizes from it)
    {
        uint32_t w = 0, h = 0;
        game_size(1.0f, w, h);
        out->picture_size[0] = (uint16_t)std::min(w, 65535u);
        out->picture_size[1] = (uint16_t)std::min(h, 65535u);
    }
    return 1;
}

// (the Window scaling filter while the window is the Output resolution's size: nothing to scale, its choice kept)
static const char* lock_upscaling() {
    if (filter_needed()) return nullptr;
    return "window_is_output";   // (reason code)
}
RENDERER_LOCK(lock_upscaling, "upscaling")

// (#2434: the Controls page's Reset to defaults, by its key apart from the rows)

} // namespace mkwvk
