//! The HUD screens' update (`host/hos_wide_ui.c`'s `hos_gameplay_hud_screen`, which the builder wraps around the
//! game's 0x802f1380): the map screen tells the planner which map it draws and where the custom placement puts the
//! minimap, and the HUD toggle hides the gameplay HUD by collapsing its draw. The minimap's, the text boxes' and the
//! ocarina screen's draws are collapsed for a mod's `hideGameHud` too, with this mod on or off: the 2D layer that call
//! hides does not draw them. Their input still runs: the player advances the text and plays the ocarina.
//!
//! The host's wrap calls [`hud_update_begin`] before the game's update and [`hud_update_end`] after it, on the same
//! thread. The update both draws and runs the HUD's animation and input: hidden, only its draw is collapsed, and the
//! game's values are back after it, so the next draw can show the HUD.

use std::cell::Cell;
use std::sync::atomic::Ordering;

use crate::wide::{
    collapse_projection, is_conversation_hidden_screen, is_gameplay_hud_screen, is_map_screen, is_minimap,
    is_mod_hidden_screen, restore_projection,
};

use crate::hud::{DEFAULT_PLACEMENT, IDENTITY};
use crate::panes::Scope;
use crate::state::{RUNNING, with_ui};
use crate::ui::MapMode;

/// An object's vtable: its first word.
const VTABLE: u64 = 0;

/// The minimap's frame at 16:9, across (left, right) and up (bottom, top), its labels and direction marker just
/// outside it: what its custom placement moves.
pub(crate) const MINIMAP_FRAME: [f32; 4] = [1200.0, 1860.0, -1040.0, -360.0];

thread_local! {
    /// The PlayerStatus screen owns its item text calculations on this thread.
    static PLAYER_STATUS: Cell<bool> = const { Cell::new(false) };
    /// Placement overrides for the duration of a screen's update.
    static SCOPE: Cell<Scope> = const {
        Cell::new(Scope { map: MapMode::Unscoped, minimap: IDENTITY, pause_fit: None, captured: false })
    };
    /// The map screens this thread updated last, and the map each drew (`refresh_map_mode`'s ring).
    static SEEN: Cell<([(u64, MapMode); 4], usize)> = const { Cell::new(([(0, MapMode::Unscoped); 4], 0)) };
}

/// Whether this thread is updating UIPlayerStatusScreen.
pub(crate) fn in_player_status() -> bool {
    PLAYER_STATUS.with(Cell::get)
}

/// The scope the panes placed on this thread are in.
#[must_use]
pub fn scope() -> Scope {
    SCOPE.with(Cell::get)
}

/// The HUD toggle's key was pressed (`hos_gameplay_hud_toggle`): whether the gameplay HUD is hidden now. Nothing
/// while the mod is off.
pub fn toggle_hud() -> bool {
    if !RUNNING.load(Ordering::Acquire) {
        return false;
    }
    let hidden = game_core::hud::toggle_gameplay();
    crate::log::say(format!("hud: gameplay HUD {}", if hidden { "hidden" } else { "visible" }));
    hidden
}

/// The HUD shown again (the mod stopped).
pub(crate) fn show_hud() {
    game_core::hud::show_gameplay();
}

/// What [`hud_update_begin`] changed, for [`hud_update_end`] to put back.
#[derive(Debug, Clone, Copy, Default)]
#[must_use = "the update's end puts back what its begin changed"]
pub struct HudUpdate {
    collapsed: Option<(u64, [u32; 4])>,
    previous: Option<Scope>,
    previous_player_status: bool,
}

/// A map screen's mode changed on this thread: its panes' cached transforms are made again. One thread may update
/// both the minimap's and the pause map's screens in a frame, without making both dirty at every draw.
fn refresh_map_mode(screen: u64, mode: MapMode) {
    let (mut seen, next) = SEEN.with(Cell::get);
    let force = if let Some(s) = seen.iter_mut().find(|s| s.0 == screen) {
        let changed = s.1 != mode;
        s.1 = mode;
        SEEN.with(|c| c.set((seen, next)));
        changed
    } else {
        seen[next] = (screen, mode);
        SEEN.with(|c| c.set((seen, (next + 1) % seen.len())));
        true
    };
    if force {
        with_ui(|ui| ui.force = 3);
    }
}

/// Whether a mod's `hideGameHud` leaves a screen undrawn: the gameplay HUD (the HUD toggle's screens, drawn on the 2D
/// layer that call hides, which is let go while a conversation's log is there), the text boxes and the ocarina; and
/// while the layer is let go, the HUD's other screens too.
fn mod_hides(screen: u64, vtable: u64) -> bool {
    is_gameplay_hud_screen(vtable)
        || is_mod_hidden_screen(vtable)
        || log_guide(screen, vtable)
        || (game_core::pause::hud_let_go_for_log() && is_conversation_hidden_screen(vtable))
}

/// Whether `screen` is the conversation log's, closed or closing: it draws the text box's button guide then ("Hide",
/// "Conversation Log"), and the log with its backdrop once the player opens it.
fn log_guide(screen: u64, vtable: u64) -> bool {
    use game_core::layout::pause as lp;
    vtable == lp::MESSAGE_LOG_VTABLE
        && (lp::MESSAGE_LOG_FLAGS.read(screen).is_some_and(|f| f & lp::MESSAGE_LOG_SHOWN == 0)
            || lp::MESSAGE_LOG_STATE.read(screen) == Some(lp::MESSAGE_LOG_CLOSING))
}

/// Before a HUD screen's update (`screen`, the update's x0).
pub fn hud_update_begin(screen: u64) -> HudUpdate {
    let running = RUNNING.load(Ordering::Acquire);
    let by_a_mod = screen != 0 && game_core::pause::hud_hidden();
    // (a mod hides the lock-on cursor: its 2D screen is undrawn too, the mod on or off, the rest of the HUD as it is)
    let lock_on_hidden = screen != 0 && game_core::hud::lock_on::hidden();
    let vtable = if screen != 0 && (running || by_a_mod || lock_on_hidden) {
        game_core::mem::read::<u64>(screen, VTABLE).unwrap_or(0)
    } else {
        0
    };
    let lock_on = lock_on_hidden && vtable == crate::layout::LOCK_ON_VTABLE;
    let previous_player_status = PLAYER_STATUS.with(|scope| {
        scope.replace(running && vtable == crate::layout::PLAYER_STATUS_VTABLE && game_core::prompts::live_font_ready())
    });
    let mut u = HudUpdate { previous_player_status, ..HudUpdate::default() };
    if screen == 0 {
        return u;
    }
    if by_a_mod {
        game_core::pause::hud_screen_updated(vtable);
    }
    if !running {
        if lock_on || (by_a_mod && ((is_map_screen(screen) && is_minimap(screen)) || mod_hides(screen, vtable))) {
            u.collapsed = collapse_projection(screen).map(|saved| (screen, saved));
        }
        return u;
    }
    // The common backdrop, page and overlay retain their own projections across HUD layout
    // changes. Fit each against its actual projection so all three keep the same edges.
    if matches!(vtable, game_core::layout::menus::PAUSE_BODY_VTABLE | game_core::layout::menus::PAUSE_OVERLAY_VTABLE)
        || (vtable != 0 && vtable == game_core::locations::Location::wide_keepCommon.addr())
    {
        let pause_fit = game_core::mem::read::<f32>(screen, crate::layout::HUD_PROJECTION)
            .filter(|&mx| mx.is_finite() && mx >= crate::layout::UI_M00)
            .map(|mx| crate::layout::UI_M00 / mx);
        u.previous = Some(SCOPE.with(|c| c.replace(Scope { pause_fit, ..c.get() })));
        return u;
    }
    let hidden = game_core::hud::player_hidden();
    if !game_core::map::is_map_vtable(vtable) {
        if lock_on || (hidden && is_gameplay_hud_screen(vtable)) || (by_a_mod && mod_hides(screen, vtable)) {
            u.collapsed = collapse_projection(screen).map(|saved| (screen, saved));
        }
        return u;
    }
    // (UIMapMenuScreen runs both maps: IsMiniMap scopes the minimap's clip, contents and small-key counter to their
    // shared transform; the full map's badges stay in its equipment strip)
    let mini = is_minimap(screen);
    let (packed, placed) = with_ui(|ui| (ui.minimap_placement, ui.minimap_transform()));
    let mode = if mini { MapMode::Minimap } else { MapMode::Page };
    let previous = scope();
    refresh_map_mode(screen, mode);
    let minimap = if mini && packed != DEFAULT_PLACEMENT { placed } else { IDENTITY };
    SCOPE.with(|c| c.set(Scope { map: mode, minimap, pause_fit: None, captured: false }));
    u.previous = Some(previous);
    if mini && (hidden || by_a_mod) {
        u.collapsed = collapse_projection(screen).map(|saved| (screen, saved));
    }
    u
}

/// After the update: what its begin changed put back.
pub fn hud_update_end(u: HudUpdate) {
    PLAYER_STATUS.with(|scope| scope.set(u.previous_player_status));
    if let Some((screen, saved)) = u.collapsed {
        restore_projection(screen, saved);
    }
    if let Some(previous) = u.previous {
        SCOPE.with(|c| c.set(previous));
    }
}

#[cfg(test)]
mod tests {
    use game_core::layout::pause as lp;
    use game_core::locations::{Location, fake as locations};
    use game_core::lock;
    use game_sites::MainThread;
    use host_sys::fake;

    use super::*;
    use crate::layout;
    use crate::state::MOD_SWITCH;

    const MAP: u64 = 0x9100_0000;
    /// UIMapMenuScreen's vtable, as the location `minimap.class` names it in these tests.
    const MAP_SCREEN_VTABLE: u64 = 0x84c0_8300;

    /// The map screen, as the minimap or the pause menu's map, its two projections as the game has them; and the 2D
    /// layer a mod's `hideGameHud` hides, with the game's action that hides it, on a guest thread.
    fn make_map_screen(minimap: bool) {
        const SLOTS: u64 = 0x9200_0000;
        const LAYER: u64 = 0x9200_1000;
        const SET: u64 = 0x9200_2000;
        fake::reset();
        locations::reset();
        fake::map(MAP, 0x3000);
        locations::set(Location::minimap_class, MAP_SCREEN_VTABLE);
        fake::write_u64(MAP, MAP_SCREEN_VTABLE);
        fake::write(MAP + game_core::layout::map::SCREEN_IS_MINIMAP.offset(), &[u8::from(minimap)]);
        for (i, v) in layout::HUD_PROJECTION_SCALES.into_iter().zip([0.5f32, 0.9, 0.5, -0.9]) {
            fake::write_u32(MAP + layout::HUD_PROJECTION + 4 * i, v.to_bits());
        }
        fake::map(SLOTS, 0x1000);
        fake::map(LAYER, 0x1000);
        let (holder, names, list, hashes) = (SLOTS + 0x100, SLOTS + 0x200, SLOTS + 0x400, SLOTS + 0x500);
        fake::write_u64(SLOTS, holder);
        fake::write_u64(holder + lp::NAMES.offset(), names);
        fake::write_u32(names + lp::NAMES_LIVE.offset(), 1);
        fake::write_u64(names + lp::NAMES_LISTS_AT, list);
        fake::write_u32(list + lp::LIST_CAP.offset(), 1);
        fake::write_u64(list + lp::LIST_HASHES.offset(), hashes);
        fake::write_u32(list + lp::LIST_COUNT.offset(), 1);
        fake::write_u32(hashes, lp::LAYER_2D);
        let (layers, array) = (SLOTS + 0x600, SLOTS + 0x700);
        fake::write_u64(SLOTS + 8, layers);
        fake::write_u32(layers + lp::LAYERS_COUNT.offset(), 1);
        fake::write_u64(layers + lp::LAYERS_ARRAY.offset(), array);
        fake::write_u64(array, LAYER);
        fake::write(LAYER + lp::LAYER_FLAGS.offset(), &1u16.to_le_bytes());
        fake::add_function(SET, |a| {
            let shown = fake::read(a[0] + lp::EVENT_VISIBLE.offset(), 1)[0] & 1;
            fake::write(LAYER + lp::LAYER_FLAGS.offset(), &u16::from(shown).to_le_bytes());
            host_sys::call::CallResult::default()
        });
        locations::set(Location::pause_layerNames, SLOTS);
        locations::set(Location::pause_layerList, SLOTS + 8);
        locations::set(Location::pause_layerSetVisible, SET);
        fake::map(0x9300_0000, 0x1000);
        fake::set_own_sp(Some(0x9300_0800));
    }

    /// The map screen's projection scales.
    fn scales() -> [f32; 4] {
        layout::HUD_PROJECTION_SCALES.map(|i| {
            let at = MAP + layout::HUD_PROJECTION + 4 * i;
            f32::from_bits(u32::from_le_bytes(fake::read(at, 4).try_into().unwrap()))
        })
    }

    /// The scales during a map screen's update, and after it.
    fn update() -> ([f32; 4], [f32; 4]) {
        let u = hud_update_begin(MAP);
        let during = scales();
        hud_update_end(u);
        (during, scales())
    }

    #[test]
    fn the_hud_a_mod_hides_takes_the_minimap_with_it() {
        const DRAWN: [f32; 4] = [0.5, 0.9, 0.5, -0.9];
        let _switch = lock(&MOD_SWITCH);
        let main = MainThread::for_tests();
        for running in [false, true] {
            RUNNING.store(running, Ordering::Release);
            make_map_screen(true);
            assert_eq!(update(), (DRAWN, DRAWN), "nothing hides it (the mod on: {running})");
            assert!(game_core::pause::hud_hide(&main, true));
            let minimap = update();
            make_map_screen(false);
            let pause_map = update();
            assert!(game_core::pause::hud_hide(&main, false));
            make_map_screen(true);
            let shown_again = update();
            RUNNING.store(false, Ordering::Release);
            assert_eq!(minimap, ([0.0; 4], DRAWN), "hidden, its values back after (the mod on: {running})");
            assert_eq!(pause_map, (DRAWN, DRAWN), "the pause menu's map is left alone (the mod on: {running})");
            assert_eq!(shown_again, (DRAWN, DRAWN), "drawn again once given back (the mod on: {running})");
        }
    }

    /// Another screen beside the map screen: its vtable, and its two projections as the game has them.
    const OTHER: u64 = 0x9400_0000;

    fn make_other_screen(vtable: u64) {
        fake::map(OTHER, 0x1000);
        fake::write_u64(OTHER, vtable);
        for (i, v) in layout::HUD_PROJECTION_SCALES.into_iter().zip([0.5f32, 0.9, 0.5, -0.9]) {
            fake::write_u32(OTHER + layout::HUD_PROJECTION + 4 * i, v.to_bits());
        }
    }

    /// The other screen's scales during its update, and after it.
    fn update_other() -> ([f32; 4], [f32; 4]) {
        let read = || {
            layout::HUD_PROJECTION_SCALES.map(|i| {
                let at = OTHER + layout::HUD_PROJECTION + 4 * i;
                f32::from_bits(u32::from_le_bytes(fake::read(at, 4).try_into().unwrap()))
            })
        };
        let u = hud_update_begin(OTHER);
        let during = read();
        hud_update_end(u);
        (during, read())
    }

    #[test]
    fn the_hud_a_mod_hides_takes_the_text_boxes_and_the_ocarina_with_it() {
        const DRAWN: [f32; 4] = [0.5, 0.9, 0.5, -0.9];
        // (the game's screens by vtable: the screen update's slot-88 table below each type name's table)
        const HIDDEN: [(&str, u64); 7] = [
            ("MessageDialogScreen", 0x84c0_91f8),
            ("UIDemoNicknameScreen", 0x84c0_56b8),
            ("UIMessageInGameScreen", 0x84c0_9678),
            ("UIMessageDemoScreen", 0x84c0_8e60),
            ("UIBalloonMessageScreen", 0x84c0_42e8),
            ("UITalkScreen", 0x84c0_ffb0),
            ("UIOcarinaScreen", 0x84c0_a4f8),
        ];
        // (the system window asks about saves; the conversation log's screen has a test of its own: it draws the text
        // box's button guide while closed, undrawn, and the log, drawn, once the player opens it)
        const LEFT: [(&str, u64); 1] = [("UISystemWindowScreen", 0x84c0_fbf8)];
        let _switch = lock(&MOD_SWITCH);
        let main = MainThread::for_tests();
        for running in [false, true] {
            RUNNING.store(running, Ordering::Release);
            for (name, vtable) in HIDDEN.into_iter().chain(LEFT) {
                make_map_screen(true);
                make_other_screen(vtable);
                assert_eq!(update_other(), (DRAWN, DRAWN), "{name}: nothing hides it (the mod on: {running})");
                assert!(game_core::pause::hud_hide(&main, true));
                let hidden = update_other();
                assert!(game_core::pause::hud_hide(&main, false));
                let shown_again = update_other();
                let want = if HIDDEN.iter().any(|h| h.1 == vtable) { [0.0; 4] } else { DRAWN };
                assert_eq!(hidden, (want, DRAWN), "{name}: while a mod hides the HUD (the mod on: {running})");
                assert_eq!(shown_again, (DRAWN, DRAWN), "{name}: drawn again once given back (the mod on: {running})");
            }
        }
        RUNNING.store(false, Ordering::Release);
    }

    #[test]
    fn a_conversation_during_a_hide_keeps_the_log_s_backdrop_and_its_guide_hidden() {
        // (make_map_screen's 2D layer; the conversation log's screen, UIMessageLogScreen01, at OTHER: its flags word at
        // +0x1b0, 0x9 closed and 0x29 open, and its state at +0x384, 0 closed, 2 open, 3 closing)
        const DRAWN: [f32; 4] = [0.5, 0.9, 0.5, -0.9];
        const LAYER: u64 = 0x9200_1000;
        const HEARTS: u64 = 0x9600_0000;
        const LOCK_ON: u64 = 0x9700_0000;
        let shown = || fake::read(LAYER + lp::LAYER_FLAGS.offset(), 1)[0] & 1 != 0;
        // (whether a screen's update draws it: its first scale not collapsed during the update)
        let drawn = |screen: u64| {
            let u = hud_update_begin(screen);
            let drawn = fake::read(screen + layout::HUD_PROJECTION, 4) != 0f32.to_bits().to_le_bytes();
            hud_update_end(u);
            drawn
        };
        // (one frame: the log's screen updates, as it does through the whole conversation, then the acquire phase:
        // whether the log's screen was drawn, and whether the layer is shown after)
        let frame = |main: &MainThread, flags: u32, state: u32| {
            fake::write_u32(OTHER + 0x1b0, flags);
            fake::write_u32(OTHER + 0x384, state);
            let (during, _) = update_other();
            game_core::pause::hud_frame(main);
            fake::advance(16_000_000);
            (during == DRAWN, shown())
        };
        let _switch = lock(&MOD_SWITCH);
        let main = MainThread::for_tests();
        for (i, running) in [false, true].into_iter().enumerate() {
            RUNNING.store(running, Ordering::Release);
            make_map_screen(true);
            make_other_screen(0x84c0_9a10);
            // (the hearts' screen, UIPlayerStatusScreen, and the lock-on's, UIAttentionLockOnScreen, with the game's
            // projections)
            for (at, vtable) in [(HEARTS, 0x84c0_b710), (LOCK_ON, 0x84c0_3f50)] {
                fake::map(at, 0x1000);
                fake::write_u64(at, vtable);
                for (i, v) in layout::HUD_PROJECTION_SCALES.into_iter().zip(DRAWN) {
                    fake::write_u32(at + layout::HUD_PROJECTION + 4 * i, v.to_bits());
                }
            }
            // (the host's clock goes on between the runs, as it does in the game)
            fake::set_now(10_000_000_000 * (i as i64 + 1));
            assert!(game_core::pause::hud_hide(&main, true));
            let before = shown();
            let lock_on_before = drawn(LOCK_ON);
            let talking = [frame(&main, 0x9, 0), frame(&main, 0x9, 0)];
            let hearts = !drawn(HEARTS);
            let lock_on = !drawn(LOCK_ON);
            let open = [frame(&main, 0x29, 2), frame(&main, 0x29, 2)];
            let closing = frame(&main, 0x29, 3);
            let closed = frame(&main, 0x9, 0);
            // (the conversation over: no update of the log's screen for 300 ms)
            fake::advance(300_000_000);
            game_core::pause::hud_frame(&main);
            let after = shown();
            let lock_on_after = drawn(LOCK_ON);
            assert!(game_core::pause::hud_hide(&main, false));
            let given_back = shown();
            RUNNING.store(false, Ordering::Release);
            let m = format!("(the mod on: {running})");
            assert!(!before, "hidden before the conversation {m}");
            assert_eq!(talking, [(false, true); 2], "the layer let go, the log's button guide undrawn {m}");
            assert!(hearts && lock_on, "the HUD undrawn screen by screen meanwhile {m}");
            assert!(lock_on_before && lock_on_after, "the lock-on left to the layer outside a conversation {m}");
            assert_eq!(open, [(true, true); 2], "the open log drawn, its backdrop on the layer {m}");
            assert_eq!(closing, (false, true), "undrawn as it closes: no flash of the guide {m}");
            assert_eq!(closed, (false, true), "closed again: the guide undrawn {m}");
            assert!(!after, "the layer hidden again once the conversation is over {m}");
            assert!(given_back, "shown after the release {m}");
        }
    }

    /// A mod's hide of the lock-on cursor leaves its 2D screen (UIAttentionLockOnScreen) undrawn, the mod on or off,
    /// and every other screen as the game draws it; given back, it is drawn again.
    #[test]
    fn a_hidden_lock_on_cursor_leaves_its_screen_undrawn_and_the_rest_drawn() {
        const DRAWN: [f32; 4] = [0.5, 0.9, 0.5, -0.9];
        const HEARTS: u64 = 0x9600_0000;
        const LOCK_ON: u64 = 0x9700_0000;
        let drawn = |screen: u64| {
            let u = hud_update_begin(screen);
            let drawn = fake::read(screen + layout::HUD_PROJECTION, 4) != 0f32.to_bits().to_le_bytes();
            hud_update_end(u);
            let after = fake::read(screen + layout::HUD_PROJECTION, 4) == DRAWN[0].to_bits().to_le_bytes();
            assert!(after, "the projection put back after the update");
            drawn
        };
        let _switch = lock(&MOD_SWITCH);
        for running in [false, true] {
            RUNNING.store(running, Ordering::Release);
            make_map_screen(true);
            for (at, vtable) in [(HEARTS, layout::PLAYER_STATUS_VTABLE), (LOCK_ON, layout::LOCK_ON_VTABLE)] {
                fake::map(at, 0x1000);
                fake::write_u64(at, vtable);
                for (i, v) in layout::HUD_PROJECTION_SCALES.into_iter().zip(DRAWN) {
                    fake::write_u32(at + layout::HUD_PROJECTION + 4 * i, v.to_bits());
                }
            }
            let m = format!("(the mod on: {running})");
            assert!(drawn(LOCK_ON) && drawn(HEARTS), "nothing hides either {m}");
            game_core::hud::lock_on::hide(true);
            let (lock_on, hearts, map) = (drawn(LOCK_ON), drawn(HEARTS), drawn(MAP));
            game_core::hud::lock_on::hide(false);
            let lock_on_again = drawn(LOCK_ON);
            RUNNING.store(false, Ordering::Release);
            assert!(!lock_on, "the lock-on's screen undrawn while hidden {m}");
            assert!(hearts, "the hearts drawn all the same {m}");
            assert!(map, "the minimap drawn all the same {m}");
            assert!(lock_on_again, "drawn again once given back {m}");
        }
    }

    #[test]
    fn pause_body_backdrop_and_hearts_keep_the_same_frame_when_the_hud_layout_changes() {
        use crate::panes::fake::FakeMem;
        use crate::ui::{TickIn, Ui};
        use game_core::layout::menus::{PAUSE_BODY_VTABLE, PAUSE_OVERLAY_VTABLE};

        let _switch = lock(&MOD_SWITCH);
        fake::reset();
        fake::map(MAP, 0x3000);
        let common = 0x9200_0000;
        locations::set(Location::wide_keepCommon, common);
        for (vtable, name) in
            [(PAUSE_OVERLAY_VTABLE, "MenuOverlay_00"), (PAUSE_BODY_VTABLE, "PlusMenu_00"), (common, "Common_00")]
        {
            fake::write_u64(MAP, vtable);
            let mut ui = Ui::new();
            let mut mem = FakeMem::default();
            let root = 0x1_0000;
            for ratio in [4.0 / 3.0, 16.0 / 10.0] {
                let input = |hud_layout| TickIn {
                    ratio,
                    hud_layout,
                    menus_extended: false,
                    keep_mask: 0,
                    keep_forced: false,
                    placements: [DEFAULT_PLACEMENT; 3],
                    hud_area: crate::picture::HudArea::WHOLE,
                };
                for (before, after) in [(0, 1), (1, 0), (1, 2)] {
                    // The screen retains its original projection when the planner rebuilds the menu.
                    let old = ui.tick(&input(before), &mem);
                    fake::write_u32(MAP + layout::HUD_PROJECTION, (layout::UI_M00 * old.qx).to_bits());
                    ui.tick(&input(after), &mem);
                    mem.add(root, 0x3000, (name, "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
                    let prior = scope();
                    RUNNING.store(true, Ordering::Release);
                    let update = hud_update_begin(MAP);
                    ui.placed(&mut mem, root, 0, scope());
                    hud_update_end(update);
                    RUNNING.store(false, Ordering::Release);
                    assert_eq!(scope(), prior, "the next screen keeps its own fit");
                    let pane = mem.get(root);
                    assert!((pane.xx * old.qx - 1.0).abs() < 1e-5, "{name} width at {ratio}, HUD {before} to {after}");
                    assert!((pane.yy * old.qy - ratio / (16.0 / 9.0)).abs() < 1e-5);
                    let disabled = hud_update_begin(MAP);
                    assert_eq!(scope(), prior, "no pause override when Widescreen is off");
                    hud_update_end(disabled);
                }
            }
        }
        locations::reset();
        fake::reset();
    }

    #[test]
    fn while_the_mod_is_off_an_update_changes_nothing() {
        let _switch = lock(&MOD_SWITCH);
        let u = hud_update_begin(0x9000_0000);
        assert!(u.collapsed.is_none() && u.previous.is_none());
        hud_update_end(u);
        assert_eq!(scope(), Scope { map: MapMode::Unscoped, minimap: IDENTITY, pause_fit: None, captured: false });
        assert!(!toggle_hud(), "no toggle while off");
    }

    #[test]
    fn a_nested_update_clears_and_restores_the_item_owner_scope() {
        assert!(!in_player_status());
        PLAYER_STATUS.with(|scope| scope.set(true));
        let update = hud_update_begin(0);
        assert!(!in_player_status());
        hud_update_end(update);
        assert!(in_player_status());
        PLAYER_STATUS.with(|scope| scope.set(false));
    }

    #[test]
    fn a_map_screen_seen_again_in_the_same_mode_forces_nothing_new() {
        refresh_map_mode(0x1234, MapMode::Minimap);
        let (seen, _) = SEEN.with(Cell::get);
        assert!(seen.contains(&(0x1234, MapMode::Minimap)));
        refresh_map_mode(0x1234, MapMode::Page);
        let (seen, _) = SEEN.with(Cell::get);
        assert!(seen.contains(&(0x1234, MapMode::Page)), "its mode noted again");
    }
}
