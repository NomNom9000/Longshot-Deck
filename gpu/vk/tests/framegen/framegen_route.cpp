// Frame generation maker-routing invariants (gpu/vk/framegen_route.h): active maker selection,
// scene-input and HUD-less capture gates, per-maker frame cap, and launch-switch forcing.
#include "check.h"
#include "gpu/vk/framegen_route.h"

namespace fgrt = mkwvk::framegen_route;

TEST_CASE("fg_forced_maker reports launch-switch forcing") {
    CHECK(fgrt::fg_forced_maker(false) == fgrt::Maker::None);
    CHECK(fgrt::fg_forced_maker(true) == fgrt::Maker::Dlss);
    CHECK(fgrt::fg_forced_maker(false, true) == fgrt::Maker::Fsr4);
    CHECK(fgrt::fg_forced_maker(true, true) == fgrt::Maker::Dlss);
}

TEST_CASE("fg_max_made_frames clamps non-positive values and honors maker precedence") {
    CHECK(fgrt::fg_max_made_frames(-2) == 0);
    CHECK(fgrt::fg_max_made_frames(0) == 0);
    CHECK(fgrt::fg_max_made_frames(1) == 1);
    CHECK(fgrt::fg_max_made_frames(5) == 5);
    CHECK(fgrt::fg_max_made_frames(0, 1) == 1);
    CHECK(fgrt::fg_max_made_frames(5, 1, false, true) == 1);
    CHECK(fgrt::fg_max_made_frames(5, 1, true, true) == 5);
    CHECK(fgrt::fg_max_made_frames(5, 1, false, false) == 5);
}

TEST_CASE("active_fg_maker matches Streamline and rolling-window semantics") {
    // Streamline making state: 1 -> Dlss, 2 -> DlssPaused, 0 -> None (ignores rolling window).
    CHECK(fgrt::active_fg_maker(true, 0, true, {10, 0, 0, 0, 0}) == fgrt::Maker::None);
    CHECK(fgrt::active_fg_maker(true, 1, false, {}) == fgrt::Maker::Dlss);
    CHECK(fgrt::active_fg_maker(true, 2, false, {}) == fgrt::Maker::DlssPaused);

    // Stale window (> 500 ms) or all-zero counts -> None.
    CHECK(fgrt::active_fg_maker(false, 0, false, {10, 10, 10, 10, 10}) == fgrt::Maker::None);
    CHECK(fgrt::active_fg_maker(false, 0, true, {0, 0, 0, 0, 0}) == fgrt::Maker::None);

    // DlssPaused wins only when strictly greater than every other maker.
    CHECK(fgrt::active_fg_maker(false, 0, true, {1, 1, 1, 2, 1}) == fgrt::Maker::DlssPaused);
    CHECK(fgrt::active_fg_maker(false, 0, true, {1, 2, 1, 2, 1}) == fgrt::Maker::Dlss);

    // Tie-breaking order: Fsr4 >= Dlss/Fsr3/BuiltIn (when > 0), then Dlss >= BuiltIn/Fsr3, then Fsr3 >= BuiltIn, else BuiltIn.
    CHECK(fgrt::active_fg_maker(false, 0, true, {3, 3, 3, 0, 3}) == fgrt::Maker::Fsr4);
    CHECK(fgrt::active_fg_maker(false, 0, true, {3, 3, 3, 0, 0}) == fgrt::Maker::Dlss);
    CHECK(fgrt::active_fg_maker(false, 0, true, {3, 0, 3, 0, 0}) == fgrt::Maker::Fsr3);
    CHECK(fgrt::active_fg_maker(false, 0, true, {4, 0, 3, 0, 0}) == fgrt::Maker::BuiltIn);
}

TEST_CASE("fg_needs_scene_inputs reflects non-DLSS scene-input makers and short-circuits") {
    CHECK(!fgrt::fg_needs_scene_inputs(false, false));
    CHECK(fgrt::fg_needs_scene_inputs(true, false));
    CHECK(fgrt::fg_needs_scene_inputs(false, true));

    int calls = 0;
    CHECK(fgrt::fg_needs_scene_inputs(
        [&] { ++calls; return true; },
        [&] { ++calls; return false; }));
    CHECK(calls == 1);

    calls = 0;
    CHECK(fgrt::fg_needs_scene_inputs(
        [&] { ++calls; return false; },
        [&] { ++calls; return true; }));
    CHECK(calls == 2);
}

TEST_CASE("fg_needs_hudless covers FSR 3.1, FSR 4, NGX DLSS, Streamline, and short-circuiting") {
    // Direct bool overload.
    CHECK(!fgrt::fg_needs_hudless(false, false, false, false));
    CHECK(fgrt::fg_needs_hudless(true, false, false, false));
    CHECK(fgrt::fg_needs_hudless(false, true, false, false));
    CHECK(fgrt::fg_needs_hudless(false, false, true, false));
    CHECK(fgrt::fg_needs_hudless(false, false, false, true));

    // NGX DLSS needs hudless switch, max_made > 0, and effective_mult >= 2.
    CHECK(fgrt::dlss_ngx_needs_hudless(true, 1, 2));
    CHECK(!fgrt::dlss_ngx_needs_hudless(false, 1, 2));
    CHECK(!fgrt::dlss_ngx_needs_hudless(true, 0, 2));
    CHECK(!fgrt::dlss_ngx_needs_hudless(true, 1, 1));

    // Streamline needs hudless switch, making == 1, and no modal UI.
    CHECK(fgrt::dlssg_needs_hudless(true, 1, false));
    CHECK(!fgrt::dlssg_needs_hudless(false, 1, false));
    CHECK(!fgrt::dlssg_needs_hudless(true, 2, false));
    CHECK(!fgrt::dlssg_needs_hudless(true, 1, true));

    // Short-circuiting overload must not evaluate later callbacks once an earlier one returns true.
    int calls = 0;
    CHECK(fgrt::fg_needs_hudless(
        [&] { ++calls; return true; },
        [&] { ++calls; return false; },
        [&] { ++calls; return false; },
        [&] { ++calls; return false; }));
    CHECK(calls == 1);

    calls = 0;
    CHECK(fgrt::fg_needs_hudless(
        [&] { ++calls; return false; },
        [&] { ++calls; return true; },
        [&] { ++calls; return false; },
        [&] { ++calls; return false; }));
    CHECK(calls == 2);

    calls = 0;
    CHECK(fgrt::fg_needs_hudless(
        [&] { ++calls; return false; },
        [&] { ++calls; return false; },
        [&] { ++calls; return true; },
        [&] { ++calls; return false; }));
    CHECK(calls == 3);
}
