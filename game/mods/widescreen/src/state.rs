//! What the mod's threads share: the planner behind its lock, the numbers the sites read without it, the rows'
//! values published from the main thread, and the present's tick (`host/rx_backend.c`'s `host_wide_sides` and
//! `hos_wide_ui_tick`'s caller), which the renderer's present reaches through `game.h`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::hud::DEFAULT_PLACEMENT;
use crate::panes::GameMem;
use crate::picture;
use crate::settings::WIDE_MENUS_EXTENDED;
use crate::sides::{self, Sides};
use crate::ui::{TickIn, Ui};
use game_core::lock;

static UI: LazyLock<Mutex<Ui>> = LazyLock::new(|| Mutex::new(Ui::new()));

/// The panes remake their transforms while this is above 0 (`hos_wide_ui_force`, read by the sites `ui.calcDirty`
/// and `ui.paneDirty`).
pub(crate) static FORCE: AtomicU32 = AtomicU32::new(0);
/// The menus are placed (Extended): the menu-only sites take the lock only then.
pub(crate) static MENUS_FAST: AtomicBool = AtomicBool::new(false);
/// The picture is wider than 16:9: a list kept at the screen's width is set up at the widest shape's width, and the
/// list sites take the lock.
pub(crate) static LISTS_WIDE: AtomicBool = AtomicBool::new(false);
/// The pane sites have anything to do ([`Ui::panes_planned`], at each present): without it they take no lock (16:9 and
/// narrower, nothing moved).
pub(crate) static PANES_PLANNED: AtomicBool = AtomicBool::new(false);
/// The UI projection's scale across (`hos_ui_qx`, a float's bits; 0 before the first present).
static QX: AtomicU32 = AtomicU32::new(0);
/// ... and up.
static QY: AtomicU32 = AtomicU32::new(0);

/// The menu sides the last present gave the renderer (its log line at each change).
static TOLD_SIDE: AtomicI32 = AtomicI32::new(0);
/// The mod runs.
pub(crate) static RUNNING: AtomicBool = AtomicBool::new(false);
/// Held by the tests that read or set whether the mod runs: the switch is the process's.
#[cfg(test)]
pub(crate) static MOD_SWITCH: Mutex<()> = Mutex::new(());
/// The shape changed at a present: the main thread's next frame marks the noted layouts' panes ([`remake_changed`]).
static REMAKE: AtomicBool = AtomicBool::new(false);
/// The HUD layout row.
pub(crate) static HUD_LAYOUT: AtomicI64 = AtomicI64::new(0);
/// The Ultrawide menus row.
pub(crate) static WIDE_MENUS: AtomicI64 = AtomicI64::new(1);
/// The Fill title screen row.
pub(crate) static TITLE_FILL: AtomicBool = AtomicBool::new(true);
/// The movie the game opened last is one of the title screen's ([`movie_opened`]): written by the thread that opens
/// the file, read by the movie draw's (relaxed: it guards no other data).
static TITLE_MOVIE: AtomicBool = AtomicBool::new(false);
/// The custom placements, packed: the hearts and magic, the buttons, the minimap.
pub(crate) static PLACEMENTS: [AtomicI32; 3] =
    [AtomicI32::new(DEFAULT_PLACEMENT), AtomicI32::new(DEFAULT_PLACEMENT), AtomicI32::new(DEFAULT_PLACEMENT)];

/// Runs `f` with the planner, then publishes what the lock-free readers take of it.
pub(crate) fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> R {
    let mut ui: MutexGuard<'_, Ui> = lock(&UI);
    let r = f(&mut ui);
    FORCE.store(ui.force, Ordering::Relaxed);
    MENUS_FAST.store(ui.shape.menus, Ordering::Release);
    LISTS_WIDE.store(ui.shape.list_wx > 1.0, Ordering::Release);
    r
}

/// The UI projection's scales: across and up (0 before the first present).
#[must_use]
pub fn ui_scales() -> (f32, f32) {
    (f32::from_bits(QX.load(Ordering::Relaxed)), f32::from_bits(QY.load(Ordering::Relaxed)))
}

/// The Equipment scene is rendered behind the pause panes and fills a 4:3
/// picture. Keep the margins black throughout page turns, including captures.
#[must_use]
pub fn pause_letterbox() -> bool {
    RUNNING.load(Ordering::Acquire) && four_three(picture::out_word())
}

fn four_three(size: u64) -> bool {
    let (w, h) = (size & u64::from(u32::MAX), size >> 32);
    // The picture width is aligned to eight pixels, including on capped outputs.
    h != 0 && (3 * w).abs_diff(4 * h) < 3 * 8
}

/// Whether the panes remake their transforms now.
#[must_use]
pub(crate) fn forced() -> bool {
    FORCE.load(Ordering::Relaxed) != 0
}

/// Each present (`host_wide_sides`, on the presenting thread): the screens kept whole by the Ultrawide menus row (or
/// `forced`: the host's `HOS_WIDE_KEEP`), the HUD's layout planned for the picture's shape, and the menu sides the
/// renderer shows ([`sides::decide`], with `world`: the scene mod's; [`Sides::NONE`] while the mod is off).
#[must_use]
pub fn present(forced: Option<u32>, world: Option<bool>) -> Sides {
    if !RUNNING.load(Ordering::Acquire) {
        game_core::hud::dpad::projection(1.0, 1.0);
        return Sides::NONE;
    }
    let ratio = picture::ratio();
    let wide_menus = WIDE_MENUS.load(Ordering::Relaxed);
    let inp = TickIn {
        ratio,
        hud_layout: HUD_LAYOUT.load(Ordering::Relaxed),
        menus_extended: wide_menus == WIDE_MENUS_EXTENDED,
        keep_mask: picture::present_mask(sides::keep_mask(wide_menus), forced, ratio),
        keep_forced: forced.is_some(),
        placements: [0, 1, 2].map(|g| PLACEMENTS[g].load(Ordering::Relaxed)),
        hud_area: picture::hud_area(),
    };
    // (RUNNING again under the planner's lock: `release` resets the prompt scales under it, so a present that
    //  began before the stop cannot install a scale after it)
    let Some(out) = with_ui(|ui| {
        RUNNING.load(Ordering::Acquire).then(|| {
            let out = ui.tick(&inp, &GameMem);
            // (the shape changes only here: published for the pane sites until the next present)
            PANES_PLANNED.store(ui.panes_planned(), Ordering::Release);
            out
        })
    }) else {
        return Sides::NONE;
    };
    if out.changed {
        REMAKE.store(true, Ordering::Release);
    }
    picture::set_keep_mask(out.keep_mask);
    QX.store(out.qx.to_bits(), Ordering::Relaxed);
    QY.store(out.qy.to_bits(), Ordering::Relaxed);
    let menu_scale = if out.keep_mask & picture::KEEP_COMMON == 0 { [out.qx, out.qy] } else { [1.0; 2] };
    game_core::menus::pause_pages::set_menu_projection(menu_scale);
    game_core::hud::dpad::projection(out.qx, out.qy);
    if let Some(line) = out.line {
        crate::log::say(line);
    }
    let s = sides::decide(wide_menus, picture::margin(), sides::seen_now(world));
    // (each change logged: a report of blurred sides in play says when they came and went)
    if TOLD_SIDE.swap(s.side, Ordering::Relaxed) != s.side {
        crate::log::say(format!("wide ui: ultrawide menu sides {}", if s.side != 0 { "on" } else { "off" }));
    }
    s
}

/// The main thread's frame (the mod's `frame`, between the game's frames): after a present that changed the shape,
/// every pane of the layouts noted marked to make its transform again ([`Ui::remake_all`]), so a menu not drawn now
/// takes the new shape when it next is.
pub(crate) fn remake_changed() {
    if REMAKE.swap(false, Ordering::AcqRel) {
        with_ui(|ui| ui.remake_all(&mut GameMem));
    }
}

/// The title screen's movies: `Event/Movie/Dm_Title_*.webm` (Link riding across Hyrule Field, 0005, and the
/// scenes the title loops through after it). They are scenery under the title's own layout, placed as the menus are.
const TITLE_MOVIES: &str = "Event/Movie/Dm_Title_";

/// A movie file the game opened (`host/nn_fs.c`'s OpenFile, once the file is open: one that fails to open changes
/// nothing): whether the movie site draws one of the title screen's ([`title_fill_now`]). Logged at each change.
pub fn movie_opened(guest: &str) {
    let title = guest.contains(TITLE_MOVIES);
    if TITLE_MOVIE.swap(title, Ordering::Relaxed) != title {
        let what = if title { "the title screen's movies" } else { "a story movie" };
        crate::log::say(format!("wide: {what} ({guest})"));
    }
}

/// Whether the movie site zooms the movie it draws to the picture's width: one of the title screen's, with Fill
/// title screen on.
#[must_use]
pub(crate) fn title_fill_now() -> bool {
    TITLE_MOVIE.load(Ordering::Relaxed) && TITLE_FILL.load(Ordering::Relaxed)
}

/// The mod stopped: the panes put back, nothing noted, the screens kept whole and the projection the game's.
pub(crate) fn release() {
    with_ui(|ui| {
        ui.release(&mut GameMem);
        game_core::menus::set_system_overlay_units(1.0);
        game_core::menus::set_system_overlay_up(1.0);
        game_core::menus::set_system_overlay_footer_squeeze(1.0);
    });
    // (the planner made new: nothing planned until the next start's first present)
    PANES_PLANNED.store(false, Ordering::Release);
    picture::set_keep_mask(picture::KEEP_ALL);
    game_core::menus::set_tab_spread(1.0);
    game_core::menus::pause_pages::set_menu_projection([1.0; 2]);
    QX.store(0, Ordering::Relaxed);
    QY.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_letterboxing_uses_the_game_picture_only_at_four_three() {
        use crate::wide::size_words;
        for (w, h) in [(1920, 1440), (1200, 900), (1368, 1024)] {
            assert!(four_three(size_words(w, h)));
        }
        for (w, h) in [(0, 0), (1280, 1024), (1440, 900), (1920, 1080), (3440, 1440)] {
            assert!(!four_three(size_words(w, h)));
        }
    }

    #[test]
    fn the_title_screen_s_movies_are_told_by_their_files() {
        TITLE_FILL.store(true, Ordering::Relaxed);
        movie_opened("content:/Event/Movie/Dm_Title_0005.webm");
        assert!(title_fill_now(), "a title movie opened");
        movie_opened("content:/Event/Movie/Dm_Title_0095.webm");
        assert!(title_fill_now(), "the title's next movie");
        TITLE_FILL.store(false, Ordering::Relaxed);
        assert!(!title_fill_now(), "Fill title screen off");
        TITLE_FILL.store(true, Ordering::Relaxed);
        movie_opened("content:/Event/Movie/Dm_Kokiri_0000.webm");
        assert!(!title_fill_now(), "a story movie opened");
        movie_opened("content:/Event/Movie/Dm_Title_0005.webm");
        assert!(title_fill_now(), "the title's again");
        movie_opened("content:/Event/Movie/Dm_Kokiri_0000.webm");
    }
}
