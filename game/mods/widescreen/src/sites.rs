//! The mod at its hook sites: each after one of the game's instructions, over
//! [`crate::wide`]'s register logic, with the values the picture and the planner publish. Every value is
//! 0 for a 16:9 picture, so the game runs as shipped then.
//!
//! The sites and what each does come from NX2navi's recomp/patches-v111.txt, where they are credited to Ivan0xFF (MIT,
//! "The matrix-update, UI and movie sites: Copyright (c) 2026 Ivan0xFF"); the picture and scene size sites are the
//! same constants that file names; the save picture's site is Longshot's own. The HUD's layout sites are from
//! <https://github.com/NotRexed/Hookshot/pull/2843>.

use std::cell::Cell;
use std::sync::atomic::Ordering;

use crate::layout as at;
use crate::wide;
use game_sites::{SiteCx, SiteFn};

use crate::panes::{GameMem, PaneMem, Scope};
use crate::state::{PANES_PLANNED, RUNNING, forced, ui_scales, with_ui};
use crate::{bg, picture, screen, title};

thread_local! {
    /// The parent the pane whose transform this thread is making multiplies by (0: none), from `ui.paneParent` or
    /// `ui.paneNoParent` to `ui.panePlaced` in the same function.
    static PARENT: Cell<u64> = const { Cell::new(0) };
    /// Whether that pane has no parent because it is in a capture ([`wide::site_captured`]).
    static CAPTURED: Cell<bool> = const { Cell::new(false) };
}

/// `wide.outSize`, `wide.outSizeOther`: the picture's size.
fn out_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::size(cx.guest(), picture::out_word());
    cx.next()
}

/// `wide.sceneSize`: the scene the game's upscaler takes in.
fn scene_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::size(cx.guest(), picture::scene_word());
    cx.next()
}

/// A ratio site: a 16:9 ratio just loaded becomes the picture's.
fn ratio_at(cx: &mut SiteCx<'_, '_>, site: at::RatioSite) -> i32 {
    wide::ratio(cx.guest(), site, picture::ratio());
    cx.next()
}

/// `wide.cameraRatio`: the camera's ratio, copied into the projection the renderer reads.
fn camera_ratio(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::CAMERA_RATIO)
}

/// `wide.projectionRatio`: sead's perspective projection's matrix update.
fn projection_ratio(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_SITE)
}

/// `wide.projectionRatioCopy`: its first inlined copy.
fn projection_ratio_copy(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY)
}

/// `wide.projectionRatioCopy2`.
fn projection_ratio_copy2(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY2)
}

/// `wide.projectionRatioCopy3`.
fn projection_ratio_copy3(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY3)
}

/// `wide.clearance`: the camera's near-plane clearance keeps the game's ratio (issue 1703).
fn clearance(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::clearance(cx.guest(), at::CLEARANCE, picture::ratio());
    cx.next()
}

/// `wide.clearanceFollow`: its follow-up branch's.
fn clearance_follow(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::clearance(cx.guest(), at::CLEARANCE_FOLLOW, picture::ratio());
    cx.next()
}

/// `wide.hud`: every 2D screen not kept whole drawn with the UI projection scaled for the picture's shape.
fn hud(cx: &mut SiteCx<'_, '_>) -> i32 {
    let (qx, qy) = ui_scales();
    wide::hud(cx.guest(), picture::squeeze(), qx, qy, picture::keep_mask());
    cx.next()
}

/// `wide.bubble`: the speech bubble over a talking NPC lands over its speaker.
fn bubble(cx: &mut SiteCx<'_, '_>) -> i32 {
    let (qx, qy) = ui_scales();
    wide::bubble(cx.guest(), qx, qy);
    cx.next()
}

/// `wide.movie`: pre-rendered movies in the middle 16:9, the title screen's at the picture's width (Fill title screen).
fn movie(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::movie(cx.guest(), picture::margin(), picture::ratio(), crate::state::title_fill_now());
    cx.next()
}

/// `wide.savePicture`: the picture a save keeps shows the middle 16:9.
fn save_picture(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::save_picture(cx.guest(), picture::ratio());
    cx.next()
}

/// `ui.calcDirty`: while forced, a pane with no dirty bits still reaches its transform's remake.
fn calc_dirty(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::calc_dirty(cx.guest(), forced());
    cx.next()
}

/// `ui.paneDirty`: while forced, every pane remakes its transform.
fn pane_dirty(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::pane_dirty(cx.guest(), forced());
    cx.next()
}

/// `ui.paneNoParent`: the transform being made has no parent, or is made in a capture's own space.
pub(crate) fn pane_no_parent(cx: &mut SiteCx<'_, '_>) -> i32 {
    PARENT.with(|p| p.set(0));
    CAPTURED.with(|c| c.set(wide::site_captured(cx.guest())));
    cx.next()
}

/// `ui.paneParent`: the parent it multiplies by.
pub(crate) fn pane_parent(cx: &mut SiteCx<'_, '_>) -> i32 {
    let parent = wide::site_parent(cx.guest()).0;
    PARENT.with(|p| p.set(parent));
    cx.next()
}

/// The stock guide backgrounds are windows, separate from the prompt text and
/// the picture drawer. Keep their top edge in place and trim only the bottom.
fn fit_guide(pane: wide::Pane, half: f32) {
    let Some(y) = pane.y().filter(|y| *y < 0.0) else { return };
    let (Some((_, anchor)), Some(h), Some(sy)) = (pane.anchors(), pane.h(), pane.yy()) else { return };
    let height = h * sy;
    let top = y + anchor.back(height);
    let visible = top + half;
    if visible > 0.0
        && visible < height
        && let Some(name) = pane.name_ptr()
        && (wide::guest_is(name, "W_GuideBg_00") || wide::guest_is(name, "W_GuideBg_01"))
        && at::PANE_YY.write(pane.0, visible / h)
    {
        pane.set_y(top - anchor.back(visible));
    }
}

/// `ui.panePlaced`: the pane's translation stored: noted, and moved by the plan.
pub(crate) fn pane_placed(cx: &mut SiteCx<'_, '_>) -> i32 {
    let pane = wide::site_placed(cx.guest()).0;
    let parent = PARENT.with(|p| p.replace(0));
    let captured = CAPTURED.with(|c| c.replace(false));
    let extra = if RUNNING.load(Ordering::Acquire) {
        let scope = Scope { captured, ..screen::scope() };
        if let Some(half) = scope.pause_half_height() {
            fit_guide(wide::Pane(pane), half);
        }
        if PANES_PLANNED.load(Ordering::Acquire) {
            with_ui(|ui| {
                ui.placed(&mut GameMem, pane, parent, scope);
                ui.shape.mex
            })
        } else {
            // (nothing moved, nothing to put back: no lock on this hot site, and a plan that is off moves nothing out)
            0.0
        }
    } else {
        0.0
    };
    if let Some(offset) = game_core::menus::pause_pages::page_slide_offset(pane, extra) {
        GameMem.set_x(pane, GameMem.x(pane) + offset * GameMem.xx(parent));
    }
    cx.next()
}

/// `ui.paneSize`: a pane the plan widens drawn the screen's width.
fn pane_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !PANES_PLANNED.load(Ordering::Acquire) {
        return cx.next(); // (the plan off: every pane at the game's size)
    }
    let (pane, _, _) = wide::site_size(cx.guest());
    let (w, h) = with_ui(|ui| ui.size(pane.0));
    if w.is_some() || h.is_some() {
        wide::scale_drawn_size(cx.guest(), w, h);
    }
    cx.next()
}

/// `ui.pictureConstants`: the area title card's frame packed in strips, the pause menu's background in pieces.
pub(crate) fn picture_constants(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !RUNNING.load(Ordering::Acquire) || !title::constants(cx.guest()) {
        bg::constants(cx.guest());
    }
    cx.next()
}

/// `ui.pictureDraw`: their strips and pieces drawn before the drawer's own.
pub(crate) fn picture_draw(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !bg::drawing(wide::draw_site(cx.guest()).0) && (!RUNNING.load(Ordering::Acquire) || !title::draw(cx.guest())) {
        bg::draw(cx.guest());
    }
    game_core::menus::pause_pages::mark_header_draw(cx.guest());
    cx.next()
}

/// `ui.layoutBuilt`: a list given the shape's width as it is built.
fn layout_built(cx: &mut SiteCx<'_, '_>) -> i32 {
    let layout = wide::site_built(cx.guest()).0;
    let lists = crate::state::LISTS_WIDE.load(std::sync::atomic::Ordering::Acquire);
    with_ui(|ui| {
        ui.note_squeezed(&GameMem, layout);
        if lists {
            ui.built(&mut GameMem, layout);
        }
    });
    cx.next()
}

/// `ui.listSetup`: a list kept at the screen's width widened before its engine counts its item slots (on a wider
/// picture, whatever Ultrawide menus is).
fn list_setup(cx: &mut SiteCx<'_, '_>) -> i32 {
    if crate::state::LISTS_WIDE.load(std::sync::atomic::Ordering::Acquire)
        && let Some((l, i)) = wide::site_list_setup(cx.guest())
        && let Some(pane) = l.pane(i)
    {
        with_ui(|ui| ui.list_setup(&mut GameMem, l.0, pane.0));
    }
    cx.next()
}

/// Sites installed only while the mod is running. Shared sites live in [`crate::hooks`].
pub const HANDLERS: [(&str, SiteFn); 19] = [
    ("wide.outSize", out_size),
    ("wide.outSizeOther", out_size),
    ("wide.sceneSize", scene_size),
    ("wide.cameraRatio", camera_ratio),
    ("wide.projectionRatio", projection_ratio),
    ("wide.projectionRatioCopy", projection_ratio_copy),
    ("wide.projectionRatioCopy2", projection_ratio_copy2),
    ("wide.projectionRatioCopy3", projection_ratio_copy3),
    ("wide.clearance", clearance),
    ("wide.clearanceFollow", clearance_follow),
    ("wide.hud", hud),
    ("wide.bubble", bubble),
    ("wide.movie", movie),
    ("wide.savePicture", save_picture),
    ("ui.calcDirty", calc_dirty),
    ("ui.paneDirty", pane_dirty),
    ("ui.paneSize", pane_size),
    ("ui.layoutBuilt", layout_built),
    ("ui.listSetup", list_setup),
];

/// The sites' names, as the manifest lists them.
pub const SITES: [&str; HANDLERS.len()] = {
    let mut out = [""; HANDLERS.len()];
    let mut i = 0;
    while i < HANDLERS.len() {
        out[i] = HANDLERS[i].0;
        i += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_guide_trims_the_bottom_while_keeping_its_top_edge() {
        use host_sys::fake;

        fake::reset();
        let layout = 0x9000_0000;
        let (res, names, name, pane) = (layout + 0x200, layout + 0x300, layout + 0x400, wide::Pane(layout + 0x600));
        fake::map(layout, 0x1000);
        assert!(at::PANE_LAYOUT.write(pane.0, layout));
        assert!(at::LAYOUT_RES.write(layout, res));
        assert!(at::LAYOUT_PANES.write(layout, pane.0));
        assert!(at::RES_PANE_NAMES.write(res, names));
        fake::write_u64(names, name);
        fake::write(name, b"W_GuideBg_00\0");
        assert!(at::PANE_H.write(pane.0, 126.0));
        for (origin, y) in [(0, -960.0), (3, -1023.0), (6, -1086.0)] {
            assert!(at::PANE_FLAGS.write(pane.0, origin << at::PANE_ORIGIN_SHIFT));
            assert!(at::PANE_YY.write(pane.0, 0.84375));
            assert!(pane.set_y(y * 0.84375));
            fit_guide(pane, 1080.0 * 0.84375);
            let h = pane.h().unwrap() * pane.yy().unwrap();
            let top = pane.y().unwrap() + pane.anchors().unwrap().1.back(h);
            assert!((top + 960.0 * 0.84375).abs() < 0.001);
            assert!((top - h + 1080.0 * 0.84375).abs() < 0.001);
        }
        fake::reset();
    }

    #[test]
    fn below_16_9_what_a_menu_draws_into_a_capture_is_drawn_at_the_games_size() {
        // (a save card on the Load screen: its plate is drawn into a capture's texture, and a picture in the card shows
        // that. The game makes the plate with no parent, in the capture's own space. Taken for a layout's root there, it
        // was drawn smaller to fit, and smaller again with the picture, inside its frame, Longshot #4078)
        use crate::state::MOD_SWITCH;
        use crate::ui::{TickIn, Ui};
        use game_sites::{Handler, SiteId};
        use host_sys::fake;

        const LAYOUT: u64 = 0x9000_0000;
        const ROOT: u64 = LAYOUT + 0x600;
        const CARD: u64 = ROOT + at::PANE_SIZE;
        const CAPTURE: u64 = CARD + at::PANE_SIZE;
        const PLATE: u64 = CAPTURE + at::PANE_SIZE;
        let run = |site: &str, register: usize, value: u64| {
            let handler = crate::hooks::ENGINE_CALLBACKS.iter().find(|&&(name, _)| name == site).unwrap().1;
            let mut raw = guest::Ctx::zeroed();
            raw.x[register] = value;
            Handler::Fn(handler).run_for_test(SiteId::by_name(site).unwrap(), &mut raw);
        };
        let _switch = game_core::lock(&MOD_SWITCH);
        fake::reset();
        fake::map(LAYOUT, 0x1000);
        let (res, name) = (LAYOUT + 0x200, LAYOUT + 0x300);
        assert!(at::LAYOUT_RES.write(LAYOUT, res) && at::LAYOUT_PANES.write(LAYOUT, ROOT));
        assert!(at::LAYOUT_COUNT.write(LAYOUT, 4) && at::RES_NAME.write(res, name));
        fake::write(name, b"SaveLoad_00\0");
        for (pane, kind) in [(ROOT, 0), (CARD, 0), (CAPTURE, crate::ui::TYPE_CAPTURE), (PLATE, 1)] {
            assert!(at::PANE_LAYOUT.write(pane, LAYOUT) && at::PANE_FLAGS.write(pane, kind << at::PANE_TYPE_SHIFT));
        }
        // (a pane as the game has just made it, at the game's size 100 across, then the sites: its fit)
        let made = |pane: u64, site: &str, x0: u64| {
            assert!(at::PANE_XX.write(pane, 1.0) && at::PANE_YY.write(pane, 1.0) && at::PANE_X.write(pane, 100.0));
            run(site, 0, x0);
            run("ui.panePlaced", at::PLACED_REG, pane);
            let pane = wide::Pane(pane);
            (pane.xx().unwrap(), pane.yy().unwrap(), pane.x().unwrap())
        };
        for ratio in [16.0 / 10.0, 4.0 / 3.0] {
            let fit = with_ui(|ui| {
                *ui = Ui::new();
                let shape = TickIn {
                    ratio,
                    hud_layout: 0,
                    menus_extended: false,
                    keep_mask: 0,
                    keep_forced: false,
                    placements: [crate::hud::DEFAULT_PLACEMENT; 3],
                    hud_area: picture::HudArea::WHOLE,
                };
                ui.tick(&shape, &GameMem);
                ui.shape().fit
            });
            assert!(fit < 1.0);
            RUNNING.store(true, Ordering::Release);
            PANES_PLANNED.store(true, Ordering::Release);
            // (the root: null, or the -1 the game's look for a parent answers)
            let roots = [0, 0xffff_ffff].map(|none| made(ROOT, "ui.paneNoParent", none));
            let card = made(CARD, "ui.paneParent", ROOT);
            let plate = made(PLATE, "ui.paneNoParent", CAPTURE);
            let root_after = made(ROOT, "ui.paneNoParent", 0);
            RUNNING.store(false, Ordering::Release);
            PANES_PLANNED.store(false, Ordering::Release);
            for root in [roots[0], roots[1], root_after] {
                assert_eq!(root, (fit, fit, 100.0 * fit), "{ratio}: the menu's root, drawn smaller to fit");
            }
            assert_eq!(card, (1.0, 1.0, 100.0), "{ratio}: a pane in it is made from it: not fitted by itself");
            assert_eq!(plate, (1.0, 1.0, 100.0), "{ratio}: what the capture holds, at the game's size and place");
        }
        with_ui(|ui| *ui = Ui::new());
        fake::reset();
    }

    #[test]
    fn every_wide_and_ui_site_of_the_list_is_handled() {
        let mut wanted: Vec<&str> = game_sites::SiteId::all()
            .map(game_sites::SiteId::name)
            .filter(|n| n.starts_with("wide.") || n.starts_with("ui."))
            .collect();
        wanted.sort_unstable();
        let mut handled: Vec<&str> = SITES.to_vec();
        handled.extend(crate::hooks::ENGINE_CALLBACKS.iter().map(|&(site, _)| site));
        handled.sort_unstable();
        assert_eq!(handled, wanted);
    }
}
