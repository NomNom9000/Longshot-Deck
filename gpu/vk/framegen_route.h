// Single frame-generation maker-routing boundary (no Vulkan, no drawing): active maker resolution,
// scene-input and HUD-less capture gates, maker-specific frame cap, and launch-switch forcing.
// Shared by vk_framegen.cpp, vk_fsr3_inputs.cpp, vk_temporal.cpp, settings/framegen.cpp,
// settings/caps.cpp, and C++ tests (gpu/vk/tests/framegen/framegen_route.cpp).
#pragma once

#include <cstdint>
#include <type_traits>

namespace mkwvk::framegen_route {

/// Frame generation makers supported on this branch (matches vk_framegen.h FgMaker values).
enum class Maker : uint8_t {
    None = 0,
    BuiltIn = 1,
    Dlss = 2,
    Fsr3 = 3,
    DlssPaused = 4,
    Fsr4 = 5,
};

/// Recent per-maker frame counts from the rolling window in vk_framegen.cpp.
struct ObservedCounts {
    int builtin = 0;
    int dlss = 0;
    int fsr3 = 0;
    int dlss_paused = 0;
    int fsr4 = 0;
};

/// Maker forced for the run by a launch switch (RX_VK_DLSS_FG=1 or RX_VK_FSR4_FG=1), or Maker::None.
inline Maker fg_forced_maker(bool dlss_forced, bool fsr4_forced = false) {
    return dlss_forced ? Maker::Dlss : fsr4_forced ? Maker::Fsr4 : Maker::None;
}

/// Selected Fixed maker's per-game-frame made-frame ceiling (0: no maker-specific cap; global 8x applies).
inline int fg_max_made_frames(int dlss_most, int fsr4_most = 0, bool dlss_forced = false, bool fsr4_forced = false) {
    if (fsr4_forced && !dlss_forced) return fsr4_most > 0 ? fsr4_most : 0;
    if (dlss_most > 0) return dlss_most;
    return fsr4_most > 0 ? fsr4_most : 0;
}

/// Active frame generation maker for Streamline or the renderer's recent rolling window.
inline Maker active_fg_maker(bool dlssg_active, int dlssg_making, bool recent, const ObservedCounts& c) {
    if (dlssg_active) {
        return dlssg_making == 1 ? Maker::Dlss : dlssg_making == 2 ? Maker::DlssPaused : Maker::None;
    }
    if (!recent || (!c.builtin && !c.dlss && !c.fsr3 && !c.dlss_paused && !c.fsr4)) return Maker::None;
    if (c.dlss_paused > c.builtin && c.dlss_paused > c.dlss && c.dlss_paused > c.fsr3 && c.dlss_paused > c.fsr4)
        return Maker::DlssPaused;
    if (c.fsr4 >= c.dlss && c.fsr4 >= c.fsr3 && c.fsr4 >= c.builtin && c.fsr4 > 0) return Maker::Fsr4;
    return c.dlss >= c.builtin && c.dlss >= c.fsr3 ? Maker::Dlss : c.fsr3 >= c.builtin ? Maker::Fsr3 : Maker::BuiltIn;
}

/// Whether a non-DLSS frame generation maker requires shared scene inputs (depth, motion, camera).
inline bool fg_needs_scene_inputs(bool fsr3_wanted, bool fsr4_wanted = false) {
    return fsr3_wanted || fsr4_wanted;
}

/// Short-circuiting overload so callers skip fsr4_wanted when fsr3_wanted is already true.
template <class Fsr3Fn, class Fsr4Fn, std::enable_if_t<!std::is_same_v<std::decay_t<Fsr3Fn>, bool>, int> = 0>
inline bool fg_needs_scene_inputs(Fsr3Fn&& fsr3_wanted, Fsr4Fn&& fsr4_wanted) {
    return fsr3_wanted() || fsr4_wanted();
}

/// Whether NVIDIA DLSS Frame Generation through NGX needs the HUD-less picture this present.
inline bool dlss_ngx_needs_hudless(bool hudless_wanted, int dlss_max_made, int effective_mult) {
    return hudless_wanted && dlss_max_made > 0 && effective_mult >= 2;
}

/// Whether NVIDIA DLSS Frame Generation through Streamline needs the HUD-less picture this present.
inline bool dlssg_needs_hudless(bool hudless_wanted, int dlssg_making, bool ui_modal) {
    return hudless_wanted && dlssg_making == 1 && !ui_modal;
}

/// Whether any frame generation maker needs HUD-less copies captured before HUD draws.
inline bool fg_needs_hudless(bool fsr3_wanted, bool dlss_ngx_takes, bool dlssg_takes, bool fsr4_wanted = false) {
    return fsr3_wanted || fsr4_wanted || dlss_ngx_takes || dlssg_takes;
}

/// Short-circuiting overload for hot-path callers (e.g. per-dispatch HUD capture gate).
template <class Fsr3Fn, class Fsr4Fn, class DlssNgxFn, class DlssgFn,
          std::enable_if_t<!std::is_same_v<std::decay_t<Fsr3Fn>, bool>, int> = 0>
inline bool fg_needs_hudless(Fsr3Fn&& fsr3_wanted, Fsr4Fn&& fsr4_wanted, DlssNgxFn&& dlss_ngx_takes, DlssgFn&& dlssg_takes) {
    return fsr3_wanted() || fsr4_wanted() || dlss_ngx_takes() || dlssg_takes();
}

} // namespace mkwvk::framegen_route
