//! Position the pause overlay's native tab parts. Moving the whole part keeps the game's text, animation and
//! selection graphics together. Partly visible captions use a separate fade at the viewport edge.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use guest::GuestCtx;

use crate::call::{Caller, menus as calls};
use crate::layout::menus as at;
use crate::locations::Location;
use crate::mem::{self, Field};
use crate::pause_buttons::{
    layout::{TAB_NAMES, TAB_ROW},
    set_tab_label,
};

use super::{
    PageId, STOCK_PAGES, Tab,
    canvas::{HALF_HEIGHT, OverlayProjection, menu_projection},
    panes::{
        DIRTY_RECT, NATIVE_HEIGHT, NATIVE_SCALE_Y, NATIVE_WIDTH, PaneTable, mark, move_x, resize, set_alpha,
        set_visible,
    },
    registered::{self, Entry},
    strip,
};
use crate::menus::{MENU_UP_NS, lock, tab_spread};

static HEADER: Mutex<Header> = Mutex::new(Header::new());
static HIGHLIGHTS: AtomicBool = AtomicBool::new(false);
// The picture hook runs for every native picture. Publish the layout's identities once
// instead of reading two guest strings on every lookup, without taking HEADER in a draw.
struct HighlightPanes {
    ids: Vec<u64>,
    pixels: [f32; 2],
}
static HIGHLIGHT_PANES: Mutex<HighlightPanes> = Mutex::new(HighlightPanes { ids: Vec::new(), pixels: [0.0; 2] });
/// Each stock caption's pane and where the strip has it (its own x): the game's opening animation writes its x after the
/// strip does, so [`caption_offset`] puts it right as the pane is placed. Pane 0: not held.
static CAPTION_AT: [(AtomicU64, AtomicU32); STOCK_PAGES.len()] =
    [const { (AtomicU64::new(0), AtomicU32::new(0)) }; STOCK_PAGES.len()];
static PARCHMENT_DRAWER: AtomicU64 = AtomicU64::new(0);
/// The Minus menu's panel's overlay and its parchment (`P_MenuHeader_00`) while it shows a mod page.
static PANEL_PARCHMENT: Mutex<Option<(u64, u64)>> = Mutex::new(None);

/// The pause menu no longer draws the body before its parchment; the panel's mod page still can.
fn clear_drawer() {
    if !registered::panel_page_shown() {
        PARCHMENT_DRAWER.store(0, Ordering::Relaxed);
    }
}
thread_local! {
    static HEADER_MARKED: Cell<bool> = const { Cell::new(false) };
}
const PICTURE_DRAWER: Field<u64> = Field::new(8);
const HIGHLIGHT_FADE_NS: i64 = 100_000_000;
/// A pause body made this long ago that never ran is none that opens (one the game keeps ready).
const BODY_COMES_NS: i64 = 1_000_000_000;
const HIGHLIGHT_HEIGHT: f32 = 130.0;
const NATIVE_SCALE_X: Field<f32> = Field::new(0x60);
// The TextBox's laid-out text width, distinct from its box's width at +0x58.
const TEXT_ADVANCE: Field<f32> = Field::new(0x8c);
const TEXT_LAYOUT_HEIGHT: Field<f32> = Field::new(0x90);
const TEXT_LINK: Field<u64> = Field::new(8);
const TEXT_LINK_BOX: Field<u64> = Field::new(8);
const BOX_PANE: Field<u64> = Field::new(8);
const BOX_FONT_SIZE: Field<f32> = Field::new(0x188);
// The native TextBox's laid-out ink rectangle: X, Y, width and height in the text pane.
const BOX_INK_X: Field<f32> = Field::new(0x148);
const BOX_INK_Y: Field<f32> = Field::new(0x14c);
const BOX_INK_WIDTH: Field<f32> = Field::new(0x150);
const BOX_INK_HEIGHT: Field<f32> = Field::new(0x154);
const TEXT_BOX_WIDTH: f32 = 3200.0;
const MEASUREMENT_DELAY_NS: i64 = 50_000_000;

fn cells() -> &'static [strip::Cell] {
    static CELLS: OnceLock<Vec<strip::Cell>> = OnceLock::new();
    CELLS.get_or_init(|| STOCK_PAGES.iter().map(|page| page.tab).collect())
}

fn stock_view() -> &'static strip::View {
    static STOCK: OnceLock<strip::View> = OnceLock::new();
    STOCK.get_or_init(|| strip::View::new(cells(), strip::Space::centered(strip::STOCK_WIDTH), 0))
}

struct Header {
    body: u64,
    body_seen: Option<i64>,
    /// When the body was made, until it first runs.
    body_made: Option<i64>,
    selected: Option<usize>,
    follow_selection: bool,
    anchor: usize,
    space: Option<strip::Space>,
    live: Option<Native>,
    view: Option<strip::View>,
    order: Option<Arc<Vec<Entry>>>,
    caption_revision: u64,
    tabs: Vec<Tab>,
    preview_labels: [Option<String>; 2],
    masked_highlight: Option<u64>,
    custom: Option<u64>,
    outgoing: Option<u64>,
    highlight_started: i64,
    /// The mod captions' measures as each menu's row (the pause menu's, the Minus menu's) had them when it went: the next
    /// opening starts from them, so its highlight and places don't change once its own come.
    kept: [Measures; 2],
}

impl Header {
    const fn new() -> Self {
        Self {
            body: 0,
            body_seen: None,
            body_made: None,
            selected: None,
            follow_selection: true,
            anchor: 0,
            space: None,
            live: None,
            view: None,
            order: None,
            caption_revision: 0,
            tabs: Vec::new(),
            preview_labels: [None, None],
            masked_highlight: None,
            custom: None,
            outgoing: None,
            highlight_started: 0,
            kept: [None, None],
        }
    }

    fn last_body(&self, gameplay: Option<i64>) -> Option<i64> {
        self.body_seen.filter(|&seen| self.body != 0 && gameplay.is_none_or(|played| played <= seen))
    }

    fn body_is_up(&self, now: i64, gameplay: Option<i64>) -> bool {
        self.last_body(gameplay).is_some_and(|seen| now - seen < MENU_UP_NS)
    }

    /// The pause menu is opening: its body made a moment ago, its first update to come. The overlay it shares with the
    /// Minus menu's panel still names the panel's last page then.
    fn body_is_coming(&self, now: i64) -> bool {
        self.body != 0 && self.body_seen.is_none() && self.body_made.is_some_and(|made| now - made < BODY_COMES_NS)
    }

    fn restore(&mut self, screen: u64, table: Option<u64>) {
        // The layout can be replaced while its screen survives. Only the original table owns these panes.
        for (held, _) in &CAPTION_AT {
            held.store(0, Ordering::Release);
        }
        let mask = self.masked_highlight.take();
        if let Some(live) = &mut self.live {
            self.kept[usize::from(live.minus)] = Some(std::mem::take(&mut live.measured));
        }
        if let Some(mut live) = self.live.take().filter(|live| table.is_some_and(|table| live.matches(screen, table))) {
            live.restore();
            if let Some(mask) = mask {
                set_visible(mask, true);
            }
        }
        HIGHLIGHTS.store(false, Ordering::Relaxed);
        clear_drawer();
        self.view = None;
        self.space = None;
    }

    // The body can refresh before a replaced overlay has supplied its new panes.
    fn current_native(&self) -> Option<&Native> {
        self.live.as_ref().filter(|live| live.is_current())
    }

    fn update_overlay(&mut self, screen: u64, now: i64) -> Vec<CaptionWrite> {
        // (the Minus menu's panel with mod pages after its Map: its row, on the same panes, while it is open)
        let panel = registered::panel_tabs();
        // (the panel closed: its row goes with it, though the pause menu that takes its place has yet to run again)
        if panel.is_none() && self.live.as_ref().is_some_and(|live| live.minus) {
            let table = at::SCREEN_LAYOUT.read_ptr(screen).and_then(|layout| at::OVERLAY_TABLE.read_ptr(layout));
            self.restore(screen, table);
            self.order = None;
            self.tabs.clear();
            self.custom = None;
            self.outgoing = None;
            self.follow_selection = true;
        }
        let state = if panel.is_some() {
            OverlayState::Visible
        } else {
            body_state(self.last_body(crate::player::seen_ns()), now)
        };
        if state == OverlayState::Stalled {
            // Keep the logical strip and queued input, but never restore old
            // masks or use the previous drawer after a layout replacement.
            if self.live.as_ref().is_some_and(|live| live.screen != screen || !live.is_current()) {
                self.live = None;
                self.masked_highlight = None;
                self.space = None;
                HIGHLIGHTS.store(false, Ordering::Relaxed);
                clear_drawer();
            }
            return Vec::new();
        }
        let table = at::SCREEN_LAYOUT.read_ptr(screen).and_then(|layout| at::OVERLAY_TABLE.read_ptr(layout));
        let native = panel.as_ref().map(|&(_, native)| native);
        let (tabs, stock) = match panel {
            Some((tabs, _)) => (tabs, registered::PANEL_STOCK),
            None => (registered::tabs(), STOCK_PAGES.len()),
        };
        let Some(table) = table.filter(|_| state == OverlayState::Visible && tabs.order.len() > stock) else {
            self.restore(screen, table);
            self.order = None;
            self.tabs.clear();
            self.custom = None;
            self.outgoing = None;
            registered::header_ready(false);
            self.follow_selection = true;
            self.anchor = 0;
            return Vec::new();
        };
        if let Some(native) = native
            && self.selected != Some(native)
        {
            self.selected = Some(native);
            self.follow_selection = true;
        }
        // (the overlay is the same for both menus: its captions are bound again in the other menu's look)
        let minus = native.is_some();
        if self.live.as_ref().is_none_or(|live| !live.matches(screen, table) || live.minus != minus) {
            self.restore(screen, Some(table));
            registered::header_ready(false);
            let Some(mut live) = Native::bind(screen, table, minus) else {
                if minus {
                    registered::panel_unhosted();
                }
                return Vec::new();
            };
            live.measured = self.kept[usize::from(minus)].take().unwrap_or_default();
            self.live = Some(live);
            self.follow_selection = true;
        }
        let opened = minus && registered::take_panel_opened();
        let Some(live) = &mut self.live else { return Vec::new() };
        // (kept since the panel closed, as nothing updates its overlay then)
        live.fresh |= opened;
        let drawer = live.parchment.and_then(|pane| PICTURE_DRAWER.read_ptr(pane)).unwrap_or_default();
        PARCHMENT_DRAWER.store(drawer, Ordering::Relaxed);
        // A resize can temporarily invalidate the projection. Keep the last applied view
        // until the row is measured again so stock input never takes over a modded strip.
        let Some(space) = live.layout_space() else {
            if minus && live.rowless() {
                registered::panel_unhosted();
            }
            return Vec::new();
        };
        if native.is_none() {
            registered::header_ready(true);
        }
        self.fit_tabs(&tabs, space, now);
        let (Some(live), Some(view)) = (&mut self.live, &self.view) else { return Vec::new() };
        HIGHLIGHTS.store(true, Ordering::Relaxed);
        live.apply(view, &self.tabs);
        let custom = tabs.custom;
        let mask = custom.and(self.selected).and_then(|i| live.stock_labels[i].as_ref().map(|label| label.background));
        if self.masked_highlight != mask
            && let Some(previous) = self.masked_highlight.take()
        {
            set_visible(previous, true);
        }
        if let Some(mask) = mask {
            set_visible(mask, false);
        }
        self.masked_highlight = mask;
        let progress = ((now - self.highlight_started) as f32 / HIGHLIGHT_FADE_NS as f32).clamp(0.0, 1.0);
        let fade = HighlightFade { selected: custom, outgoing: self.outgoing, progress };
        live.apply_extra(view, &tabs.order, &tabs.pages, fade)
    }

    fn fit_tabs(&mut self, tabs: &registered::Tabs, space: strip::Space, now: i64) {
        let Some(live) = &mut self.live else { return };
        let (pages, order, custom) = (&tabs.pages, &tabs.order, tabs.custom);
        let resized = self.space != Some(space);
        let selection_changed = self.custom != custom;
        // A caption edit refits the row and its edge previews without moving the wheel anchor.
        let order_changed = self.order.as_ref().is_none_or(|old| !Arc::ptr_eq(old, order));
        let captions_changed = self.caption_revision != tabs.caption_revision;
        let recenter = order_changed || selection_changed || resized || self.follow_selection;
        if selection_changed {
            self.outgoing = self.custom;
            self.highlight_started = now;
        }
        self.custom = custom;
        if order_changed {
            self.order = Some(Arc::clone(order));
            self.tabs = order.iter().map(|entry| entry.tab(pages)).collect();
        }
        if order_changed || captions_changed {
            self.caption_revision = tabs.caption_revision;
            live.measured.retain(|key, _| pages.iter().any(|page| page.caption_key() == *key));
        }
        let metrics_changed = live.refresh_widths(now);
        if recenter
            || captions_changed
            || metrics_changed
            || self.view.as_ref().is_none_or(|view| view.anchor != self.anchor)
        {
            if recenter {
                let selected = custom.map(Tab::Custom).or_else(|| self.selected.map(|i| Tab::Page(STOCK_PAGES[i].id)));
                self.anchor = self.tabs.iter().position(|&tab| Some(tab) == selected).unwrap_or_default();
            }
            let cells: Vec<_> = order
                .iter()
                .map(|&entry| match entry {
                    Entry::Stock(page) => live.stock_widths[super::index(page)],
                    Entry::Custom(i) => {
                        let page = &pages[i];
                        live.measured.get(&page.caption_key()).map_or(page.label_width, |m| m.width)
                    }
                })
                .map(|text| strip::Cell::caption(text, space.tab_width()))
                .collect();
            let view = strip::View::new(&cells, space, self.anchor);
            self.anchor = view.anchor;
            self.space = Some(space);
            self.preview_labels = std::array::from_fn(|edge| {
                let Entry::Custom(index) = order[view.clipped[edge].as_ref()?.index] else { return None };
                Some(pages[index].label.clone())
            });
            self.follow_selection = false;
            self.view = Some(view);
        }
    }
}

/// The pause body is being constructed. The overlay lives separately and can outlast the body.
pub(in crate::menus) fn scene_started(screen: u64) {
    let mut header = lock(&HEADER);
    HIGHLIGHTS.store(false, Ordering::Relaxed);
    header.body = screen;
    header.body_seen = None;
    header.body_made = Some(host_sys::time::now_ns());
    header.selected = None;
    header.follow_selection = true;
    header.anchor = 0;
    header.view = None;
    header.order = None;
    header.tabs.clear();
    header.custom = None;
    header.outgoing = None;
}

/// Forget guest addresses as their screen is destroyed.
pub(in crate::menus) fn scene_gone(screen: u64) {
    super::footer::gone(screen);
    let mut header = lock(&HEADER);
    if header.body == screen {
        if let Some(native) = &header.live {
            let overlay = native.screen;
            let table = at::SCREEN_LAYOUT.read_ptr(overlay).and_then(|layout| at::OVERLAY_TABLE.read_ptr(layout));
            let current = table.filter(|_| mem::read::<u64>(overlay, 0) == Some(at::PAUSE_OVERLAY_VTABLE));
            header.restore(overlay, current);
        }
        HIGHLIGHTS.store(false, Ordering::Relaxed);
        header.body = 0;
        header.body_seen = None;
        header.view = None;
    }
    if header.live.as_ref().is_some_and(|native| native.screen == screen) {
        header.restore(screen, None);
        registered::header_ready(false);
    }
}

pub(super) fn highlights_active() -> bool {
    HIGHLIGHTS.load(Ordering::Relaxed)
}

/// The Minus menu's strip is drawn no more, its overlay at rest: its highlights and captions are not looked for in play.
pub(in crate::menus) fn rest(now: i64) {
    if highlights_active()
        && registered::panel_at_rest(now)
        && lock(&HEADER).live.as_ref().is_some_and(|live| live.minus)
    {
        HIGHLIGHTS.store(false, Ordering::Relaxed);
    }
}

/// Where `pane`, just placed, goes from its own x, in its parent's units: a stock caption the game moved off the strip.
pub(super) fn caption_offset(pane: u64) -> Option<f32> {
    if pane == 0 || !highlights_active() {
        return None;
    }
    let (_, x) = CAPTION_AT.iter().find(|(held, _)| held.load(Ordering::Acquire) == pane)?;
    let offset = f32::from_bits(x.load(Ordering::Relaxed)) - at::OVERLAY_LOCAL_X.read(pane)?;
    (offset.is_finite() && offset.abs() > 0.01).then_some(offset)
}

/// Native render-target pixels per world unit for a picture owned by the active tab row.
#[must_use]
pub fn tab_highlight_scale(pane: u64) -> Option<[f32; 2]> {
    if !highlights_active() {
        return None;
    }
    let panes = lock(&HIGHLIGHT_PANES);
    panes.ids.binary_search(&pane).ok().map(|_| panes.pixels)
}

pub(in crate::menus) fn focus(screen: u64, page: PageId) {
    let mut header = lock(&HEADER);
    if screen != header.body {
        return;
    }
    let selected = Some(super::index(page));
    if selected != header.selected {
        header.selected = selected;
        header.follow_selection = true;
    }
}

/// A direct change of category isn't a tab turn. There is no outgoing highlight to fade.
pub(super) fn refocus(screen: u64, page: PageId) {
    let mut header = lock(&HEADER);
    if header.body == screen {
        header.selected = Some(super::index(page));
        header.follow_selection = true;
        header.custom = None;
        header.outgoing = None;
    }
}

pub(in crate::menus) fn update(c: &mut impl Caller, screen: u64, vtable: u64, now: i64) {
    match vtable {
        at::PAUSE_BODY_VTABLE => {
            let mut header = lock(&HEADER);
            if header.body == screen {
                header.body_seen = Some(now);
                header.body_made = None;
            }
        }
        at::PAUSE_OVERLAY_VTABLE => {
            let labels = lock(&HEADER).update_overlay(screen, now);
            registered::panel_row_ready(panel_row());
            // (the panel's mod page draws before the panel's parchment, as the pause menu's before its own)
            let parchment = registered::panel_page_shown()
                .then(|| at::SCREEN_LAYOUT.read_ptr(screen).and_then(|layout| at::OVERLAY_TABLE.read_ptr(layout)))
                .flatten()
                .and_then(|table| PaneTable::read(table, "MenuOverlay_00"))
                .and_then(|layout| layout.pane("P_MenuHeader_00"));
            let had = std::mem::replace(&mut *lock(&PANEL_PARCHMENT), parchment.map(|pane| (screen, pane))).is_some();
            // (the pause menu's drawer is the header's own, set above: only one the panel set is taken back)
            match parchment.and_then(|pane| PICTURE_DRAWER.read_ptr(pane)) {
                Some(drawer) => PARCHMENT_DRAWER.store(drawer, Ordering::Relaxed),
                None if had => clear_drawer(),
                None => {}
            }
            // Guest calls may re-enter the menu. Publish only successful writes to the same live slot.
            for job in labels {
                if lock(&HEADER)
                    .current_native()
                    .is_none_or(|live| live.screen != screen || live.pending_slot(&job).is_none())
                {
                    break;
                }
                match set_tab_label(c, job.text, job.slot, &job.label) {
                    Ok(true) => {
                        if let Some(live) =
                            lock(&HEADER).live.as_mut().filter(|live| live.screen == screen && live.is_current())
                        {
                            live.finish_caption(&job, now);
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        static WARNED: std::sync::Once = std::sync::Once::new();
                        WARNED
                            .call_once(|| host_sys::log::warn(&format!("menu: retrying a mod pause caption: {error}")));
                    }
                }
            }
            if let Some(right) = registered::take_cue() {
                calls::pause_tab_sound(c, screen, right);
            }
        }

        _ => {}
    }
}

/// The Minus menu's panel's row is the header's, with its mod tabs: its clicks are the header's (`hit`).
pub(in crate::menus) fn panel_row() -> bool {
    let header = lock(&HEADER);
    header.view.is_some() && header.live.as_ref().is_some_and(|live| live.minus)
}

pub(in crate::menus) fn hit(x: f32, y: f32) -> Option<Tab> {
    let header = lock(&HEADER);
    let Some(view) = &header.view else {
        return stock_view().hit(x / tab_spread(), y).map(Tab::from);
    };
    let live = header.current_native()?;
    let [x, y] = live.row_space()?.point(x, y);
    match view.hit(x, y)? {
        strip::Hit::Tab(i) => {
            let tab = *header.tabs.get(i)?;
            // The two faded edge previews draw their own text, independent of the native slots.
            if let Tab::Custom(key) = tab
                && (view.first..view.first + view.tabs.len()).contains(&i)
                && !live.extra.iter().any(|caption| caption.key.is_some_and(|k| k.0 == key))
            {
                return None;
            }
            Some(tab)
        }
        hit => Some(Tab::from(hit)),
    }
}

/// A wheel notch over the overflow area scrolls the strip without changing the selected page.
pub(in crate::menus) fn scroll(x: f32, y: f32, wheel: i32) -> bool {
    let mut header = lock(&HEADER);
    let Some(space) = header.current_native().and_then(Native::row_space) else { return false };
    let [x, y] = space.point(x, y);
    let Some(view) = &header.view else { return false };
    if !view.overflow() || !view.over_tabs(x, y) {
        return false;
    }
    let steps = wheel.saturating_neg() as isize;
    header.anchor = view.scroll_anchor(header.anchor, steps);
    true
}

/// At ui.pictureDraw, mark the native header's draw or the layout batch that flushes it.
pub fn mark_header_draw(guest: &GuestCtx<'_>) {
    let drawer = guest.x(0);
    let page = if drawer != 0 && drawer == PARCHMENT_DRAWER.load(Ordering::Relaxed) {
        registered::displayed_page()
    } else {
        0
    };
    let header = page != 0 && !crate::menus::pause_page_covered();
    let was_marked = HEADER_MARKED.with(|marked| marked.replace(header));
    if header || was_marked {
        host_sys::devices::mark_pause_header_draw(if header { guest.x(29) } else { 0 }, page);
    }
}

/// Canvas position of the parchment's top edge, including the menu root's scale and animation.
pub fn header_y() -> Option<f32> {
    if registered::panel_page_shown()
        && let Some((screen, parchment)) = *lock(&PANEL_PARCHMENT)
    {
        let y = at::OVERLAY_WORLD_Y.read(parchment)? * OverlayProjection::current(screen)?.y;
        return y.is_finite().then_some(y);
    }
    let header = lock(&HEADER);
    let live = header.current_native()?;
    let y = at::OVERLAY_WORLD_Y.read(live.parchment?)? * OverlayProjection::current(live.screen)?.y;
    y.is_finite().then_some(y)
}

/// A partly visible caption, measured against the native text still on the row.
pub struct TabPreview {
    /// Localized stock caption or the mod's registered caption.
    pub label: String,
    /// The whole label's horizontal bounds, in centered canvas units.
    pub text_edges: [f32; 2],
    /// The visible fragment's horizontal bounds, in centered canvas units.
    pub clip_edges: [f32; 2],
    /// Whether this fragment fades toward the left shoulder prompt.
    pub fade_left: bool,
    /// The visible caption's optical center, in canvas units.
    pub center_y: f32,
    /// The native caption's nominal font size in canvas units.
    pub font_size: f32,
    /// The opacity of the animated native text row.
    pub alpha: f32,
}

/// Whether the registered layout belongs to a pause body still on screen.
#[must_use]
pub fn template_visible() -> bool {
    overlay_visible(false)
}

/// The fitted picture can need an overlay even with the original tabs alone.
/// Keep the registered template's input and lifecycle checks independent.
#[must_use]
pub fn overlay_visible(include_stock: bool) -> bool {
    if registered::panel_page_shown() {
        return true;
    }
    let header = lock(&HEADER);
    (include_stock || header.view.is_some()) && header.body_is_up(host_sys::time::now_ns(), crate::player::seen_ns())
}

/// The pause menu's body ran lately, or is about to: the overlay is the pause menu's, not the Minus menu's panel's.
pub(in crate::menus) fn pause_body_up() -> bool {
    let now = host_sys::time::now_ns();
    let header = lock(&HEADER);
    header.body_is_up(now, crate::player::seen_ns()) || header.body_is_coming(now)
}

/// The pause menu's body was made a moment ago and has not run: that menu is opening.
pub(in crate::menus) fn pause_body_coming() -> bool {
    lock(&HEADER).body_is_coming(host_sys::time::now_ns())
}

pub(super) fn body_visible(screen: u64) -> bool {
    let header = lock(&HEADER);
    header.body == screen && header.body_is_up(host_sys::time::now_ns(), crate::player::seen_ns())
}

/// The pause overlay can stop drawing while the manager still owns the same visit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlayState {
    /// Closed, replaced or no longer the active screen.
    Hidden,
    /// The native body was drawn recently.
    Visible,
    /// Keep the page's input pending until the next native draw.
    Stalled,
}

/// Decide whether to host the page without extending the life of its graphics.
#[must_use]
pub fn overlay_state(include_stock: bool) -> OverlayState {
    if registered::panel_page_shown() {
        return OverlayState::Visible;
    }
    let header = lock(&HEADER);
    if !include_stock && header.view.is_none() {
        return OverlayState::Hidden;
    }
    let seen = header.last_body(crate::player::seen_ns());
    drop(header);
    body_state(seen, host_sys::time::now_ns())
}

fn body_state(seen: Option<i64>, now: i64) -> OverlayState {
    let Some(seen) = seen else { return OverlayState::Hidden };
    if now - seen < MENU_UP_NS {
        OverlayState::Visible
    } else if registered::manager_open() == Some(true) {
        OverlayState::Stalled
    } else {
        OverlayState::Hidden
    }
}

// The first pad read after a stall can precede the next draw. Keep the menu's
// input while the manager still holds it, without extending the overlay's lifetime.
pub(super) fn input_active(now: i64) -> bool {
    let seen = lock(&HEADER).last_body(crate::player::seen_ns());
    body_state(seen, now) != OverlayState::Hidden
}

/// The cropped captions at the left and right edges of the active pause strip.
#[must_use]
pub fn tab_previews() -> [Option<TabPreview>; 2] {
    let header = lock(&HEADER);
    let Some(view) = &header.view else { return [None, None] };
    if !header.body_is_up(host_sys::time::now_ns(), crate::player::seen_ns())
        || view.clipped.iter().all(Option::is_none)
    {
        return [None, None];
    }
    let Some(live) = header.current_native() else { return [None, None] };
    let style = match header.tabs.get(view.first) {
        Some(Tab::Page(page)) => live.stock_labels.get(super::index(*page)).and_then(Option::as_ref),
        _ => live.extra.first().map(|caption| &caption.label),
    };
    let Some((center_y, font_size, alpha)) = style.and_then(Label::line_metrics) else { return [None, None] };
    let Some(space) = live.row_space() else { return [None, None] };
    std::array::from_fn(|edge| {
        let tab = view.clipped[edge].as_ref()?;
        let label = match header.tabs.get(tab.index)? {
            Tab::Page(page) => live.stock_labels.get(super::index(*page))?.as_ref()?.caption()?,
            _ => header.preview_labels[edge].as_ref()?.clone(),
        };
        Some(TabPreview {
            label,
            text_edges: [tab.text.start, tab.text.end].map(|x| space.x(x)),
            clip_edges: [tab.visible.start, tab.visible.end].map(|x| space.x(x)),
            fade_left: edge == 0,
            center_y: space.world_y(center_y),
            font_size: space.world_y(font_size),
            alpha,
        })
    })
}

/// A mod caption as the game laid it out: its advance, and its ink once read.
struct Measure {
    width: f32,
    ink: Option<HighlightInk>,
}
/// A row's captions' measures by their keys (None: that row has not shown).
type Measures = Option<HashMap<(u64, u64), Measure>>;

struct Native {
    /// Bound in the Minus menu's panel's look (its captions' Minus-menu text and highlight), else the pause menu's.
    minus: bool,
    screen: u64,
    table: u64,
    parchment: Option<u64>,
    panes: u64,
    captions: Vec<Pane>,
    stock_labels: Vec<Option<Label>>,
    stock_widths: Vec<f32>,
    measured: HashMap<(u64, u64), Measure>,
    /// Just bound, or the panel just opened again on it: the stock row's place and fade read from its panes are still the last opening's.
    fresh: bool,
    row: Option<Row>,
    extra: Vec<Caption>,
    prompts: [Pane; 2],
}

struct HighlightFade {
    selected: Option<u64>,
    outgoing: Option<u64>,
    progress: f32,
}

impl HighlightFade {
    fn alpha(&self, key: u64) -> f32 {
        // The stock highlight rises quickly, then reaches full alpha over the rest of its six frames.
        let curve = |p: f32| (3.0 * p).min(0.4 + 0.6 * p);
        if self.selected == Some(key) {
            curve(self.progress)
        } else if self.outgoing == Some(key) {
            curve(1.0 - self.progress)
        } else {
            0.0
        }
    }
}

struct Row {
    stock: u64,
    group: u64,
    parent: u64,
}

/// Map the native tab row into the pause canvas used by the renderer and pointer.
/// Strip cells are local to the row. The visible label's line metrics are already in world space.
struct RowSpace {
    width: f32,
    origin_x: f32,
    scale: [f32; 2],
    top: f32,
    projection: OverlayProjection,
}

impl RowSpace {
    fn read(screen: u64, parent: u64, paper: u64, canvas: [f32; 2], spread: f32) -> Option<Self> {
        let top = at::OVERLAY_WORLD_Y.read(paper)?;
        let origin_x = at::OVERLAY_WORLD_X.read(parent)?;
        let scale = [at::OVERLAY_WORLD_SCALE_X.read(parent)?, at::OVERLAY_WORLD_SCALE_Y.read(parent)?];
        if !origin_x.is_finite() || !top.is_finite() || !scale.iter().all(|s| s.is_finite() && *s > 0.0) {
            return None;
        }
        let projection = OverlayProjection::read(screen, canvas)?;
        // The header group's nominal size is only a pivot. Its parchment gives the real span,
        // including the native narrow-screen fit. Extended menus widen it at draw time.
        let half_paper = NATIVE_WIDTH.read(paper)? * at::OVERLAY_WORLD_SCALE_X.read(paper)? * spread * 0.5;
        let paper_x = at::OVERLAY_WORLD_X.read(paper)?;
        if !half_paper.is_finite() || !paper_x.is_finite() {
            return None;
        }
        let half = (half_paper - (paper_x - origin_x).abs()).min(projection.half_width - origin_x.abs());
        // Match the native caption measurements. Matrix roundoff must not reset wheel scrolling.
        let width = (2.0 * half / scale[0]).round();
        (width.is_finite() && width > 0.0).then_some(Self { width, origin_x, scale, top, projection })
    }

    fn x(&self, x: f32) -> f32 {
        (self.origin_x + x * self.scale[0]) * self.projection.x
    }

    fn world_y(&self, y: f32) -> f32 {
        y * self.projection.y
    }

    fn point(&self, x: f32, y: f32) -> [f32; 2] {
        let [x, y] = self.projection.point(x, y);
        [(x - self.origin_x) / self.scale[0], HALF_HEIGHT + (y - self.top) / self.scale[1]]
    }
}

impl Row {
    fn bind(layout: &PaneTable) -> Option<Self> {
        Some(Self {
            group: layout.pane(TAB_ROW)?,
            stock: layout.parent(super::stock_page(PageId::System).tab_pane)?,
            parent: layout.parent(TAB_ROW)?,
        })
    }

    /// The copied group sits under the last shared ancestor so native indices stay stable.
    /// Map the animated stock row into that ancestor once. All of the copies inherit it.
    /// `fade`: the captions' own, their parents' included; none, the row's.
    fn sync(&self, space: &RowSpace, fade: Option<f32>) -> Option<()> {
        let sx = at::OVERLAY_WORLD_SCALE_X.read(self.parent)?;
        let sy = at::OVERLAY_WORLD_SCALE_Y.read(self.parent)?;
        let x = (space.origin_x - at::OVERLAY_WORLD_X.read(self.parent)?) / sx;
        let y = (at::OVERLAY_WORLD_Y.read(self.stock)? - at::OVERLAY_WORLD_Y.read(self.parent)?) / sy;
        let scale_x = space.scale[0] / sx;
        let scale_y = space.scale[1] / sy;
        let fade = fade.or_else(|| mem::read::<f32>(self.stock, at::GUIDE_PANE_ALPHA))?;
        let alpha = fade / mem::read::<f32>(self.parent, at::GUIDE_PANE_ALPHA)?;
        if ![x, y, scale_x, scale_y, alpha].into_iter().all(f32::is_finite) {
            return None;
        }
        resize(self.group, at::OVERLAY_LOCAL_X, x, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.group, at::OVERLAY_LOCAL_Y, y, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.group, NATIVE_SCALE_X, scale_x, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.group, NATIVE_SCALE_Y, scale_y, at::OVERLAY_DIRTY_TRANSFORM);
        set_alpha(self.group, alpha.clamp(0.0, 1.0));
        Some(())
    }
}

impl Native {
    fn is_current(&self) -> bool {
        at::SCREEN_LAYOUT
            .read_ptr(self.screen)
            .and_then(|layout| at::OVERLAY_TABLE.read_ptr(layout))
            .is_some_and(|table| self.matches(self.screen, table))
    }

    fn row_space(&self) -> Option<RowSpace> {
        RowSpace::read(self.screen, self.row.as_ref()?.stock, self.parchment?, menu_projection(), tab_spread())
    }

    fn matches(&self, screen: u64, table: u64) -> bool {
        self.screen == screen && self.table == table && at::OVERLAY_PANES.read_ptr(table) == Some(self.panes)
    }

    fn bind(screen: u64, table: u64, minus: bool) -> Option<Self> {
        let layout = PaneTable::read(table, "MenuOverlay_00")?;
        let pane = |wanted| Pane::new(layout.pane(wanted)?);
        let captions: Vec<_> = STOCK_PAGES.iter().map(|page| pane(page.tab_pane)).collect::<Option<_>>()?;
        let stock_labels: Vec<_> =
            captions.iter().map(|pane| category(pane.address).and_then(|table| Label::bind(&table, minus))).collect();
        let stock_widths = vec![405.0; captions.len()];
        let row = Row::bind(&layout);
        let prompts = [pane("T_BtnL_00")?, pane("T_BtnR_00")?];
        Some(Self {
            minus,
            screen,
            table,
            parchment: layout.pane("P_MenuHeader_00"),
            panes: layout.panes,
            captions,
            stock_labels,
            stock_widths,
            measured: HashMap::new(),
            fresh: true,
            row,
            extra: Vec::new(),
            prompts,
        })
    }

    fn layout_space(&mut self) -> Option<strip::Space> {
        let row = self.row.as_ref()?;
        let space = self.row_space()?;
        if self.extra.is_empty() {
            let layout = PaneTable::read(self.table, "MenuOverlay_00")?;
            self.extra = TAB_NAMES
                .iter()
                .enumerate()
                .map(|(slot, name)| Caption::new(slot, Pane::new(layout.pane(name)?)?, self.minus))
                .collect::<Option<_>>()?;
            let ids = &mut lock(&HIGHLIGHT_PANES).ids;
            ids.clear();
            ids.extend(self.stock_labels.iter().flatten().map(|label| label.highlight));
            ids.extend(self.extra.iter().map(|caption| caption.label.highlight));
            ids.sort_unstable();
        }
        lock(&HIGHLIGHT_PANES).pixels = space.projection.pixels();
        let fade = self.minus.then(|| if self.fresh { 0.0 } else { self.stock_fade() });
        set_visible(row.group, row.sync(&space, fade).is_some());
        self.fresh = false;
        Some(strip::Space::from_pane(space.width))
    }

    /// The layout has the game's captions but no row, parchment or spare captions for a mod's tab: not a projection a
    /// resize has not set yet, which the next updates have.
    fn rowless(&self) -> bool {
        self.row.is_none() || self.parchment.is_none() || self.extra.is_empty() && self.row_space().is_some()
    }

    /// How far the stock captions on the row have faded in, their parents' fade included: the Minus menu fades each
    /// caption's own text, not the row (1 with none of them on it).
    fn stock_fade(&self) -> f32 {
        let shown = |pane: &Pane| at::OVERLAY_VISIBILITY.read(pane.address).is_some_and(|flags| flags & 1 != 0);
        let fades = self.captions.iter().zip(&self.stock_labels).filter(|(pane, _)| shown(pane));
        fades
            .filter_map(|(_, label)| mem::read::<f32>(label.as_ref()?.text, at::GUIDE_PANE_ALPHA))
            .filter(|alpha| alpha.is_finite())
            .reduce(f32::max)
            .unwrap_or(1.0)
    }

    fn refresh_widths(&mut self, now: i64) -> bool {
        let mut changed = false;
        for (label, width) in self.stock_labels.iter().zip(&mut self.stock_widths) {
            if let Some(measured) = label.as_ref().and_then(Label::width)
                && *width != measured
            {
                *width = measured;
                changed = true;
            }
        }
        for caption in &mut self.extra {
            if caption.measure_after.is_some_and(|after| now >= after)
                && let Some(key) = caption.key
                && let Some(width) = caption.label.width()
            {
                caption.measure_after = None;
                let was = self.measured.insert(key, Measure { width, ink: None });
                changed |= was.is_none_or(|was| was.width != width);
            }
        }
        changed
    }

    fn apply(&mut self, view: &strip::View, order: &[Tab]) {
        for (i, caption) in self.captions.iter_mut().enumerate() {
            let tab = order
                .iter()
                .skip(view.first)
                .take(view.tabs.len())
                .position(|tab| *tab == Tab::Page(STOCK_PAGES[i].id))
                .and_then(|i| view.tabs.get(i));
            if let Some(tab) = tab {
                caption.move_to(tab.x);
                CAPTION_AT[i].1.store(tab.x.to_bits(), Ordering::Relaxed);
                CAPTION_AT[i].0.store(caption.address, Ordering::Release);
                if let Some(label) = &self.stock_labels[i] {
                    label.fit(tab, self.stock_widths[i]);
                }
            }
            if tab.is_none() {
                CAPTION_AT[i].0.store(0, Ordering::Release);
            }
            caption.cull(tab.is_none());
        }
        for (prompt, x) in self.prompts.iter().zip(view.prompt_x()) {
            prompt.move_to(x);
        }
    }

    fn apply_extra(
        &mut self,
        view: &strip::View,
        order: &[Entry],
        pages: &[registered::Page],
        fade: HighlightFade,
    ) -> Vec<CaptionWrite> {
        let mut jobs = Vec::new();
        let mut visible = view.tabs.iter().zip(order.iter().skip(view.first)).filter_map(|(tab, entry)| {
            let Entry::Custom(i) = *entry else { return None };
            Some((tab, &pages[i]))
        });
        order_captions(&mut self.extra, visible.clone().map(|(_, page)| page.caption_key()), |caption| caption.key);
        for caption in &mut self.extra {
            caption.pending = None;
            if let Some((tab, page)) = visible.next() {
                caption.pane.move_to(tab.x);
                let key = page.caption_key();
                let mut measure = self.measured.get_mut(&key);
                let width = measure.as_ref().map_or(page.label_width, |m| m.width);
                set_visible(caption.pane.address, caption.key == Some(key));
                if caption.key != Some(key) {
                    caption.key = None;
                    caption.measure_after = None;
                    caption.pending = Some(key);
                    jobs.push(CaptionWrite {
                        slot: caption.slot,
                        text: caption.label.text,
                        key,
                        label: page.label.clone(),
                    });
                }
                // A pooled pane can keep its previous caption's ink until the replacement has been laid out: until then,
                // this caption's own from the last opening.
                let laid_out = caption.key.is_some() && caption.measure_after.is_none();
                let ink = laid_out.then(|| caption.label.highlight_ink()).flatten();
                if let Some(measure) = measure.as_mut()
                    && ink.is_some()
                {
                    measure.ink = ink;
                }
                caption.label.fit_to(tab, width, ink.or_else(|| measure.and_then(|m| m.ink)));
                let alpha = fade.alpha(page.key);
                caption.show_highlight(alpha);
            } else if caption.key.is_some() {
                // Unused slots start hidden in the layout. Only previously bound captions need culling.
                caption.show_highlight(0.0);
                set_visible(caption.pane.address, false);
            }
        }
        jobs
    }

    fn pending_slot(&self, job: &CaptionWrite) -> Option<usize> {
        self.extra.iter().position(|c| c.slot == job.slot && c.label.text == job.text && c.pending == Some(job.key))
    }

    fn finish_caption(&mut self, job: &CaptionWrite, now: i64) {
        if let Some(index) = self.pending_slot(job) {
            let caption = &mut self.extra[index];
            caption.key = caption.pending.take();
            caption.measure_after = Some(now + MEASUREMENT_DELAY_NS);
            set_visible(caption.pane.address, true);
        }
    }

    fn restore(&mut self) {
        if let Some(row) = &self.row {
            set_visible(row.group, false);
        }
        for caption in &self.extra {
            caption.restore();
        }
        for label in self.stock_labels.iter().flatten() {
            label.restore();
        }
        for pane in self.captions.iter_mut().chain(&mut self.prompts) {
            pane.move_to(pane.stock_x);
            pane.cull(false);
        }
    }
}

/// The part of a caption's ink under its baseline when a letter reaches under it.
const DESCENT: f32 = 0.24;

/// Whether a letter of the caption reaches under the baseline.
fn descends(caption: &str) -> bool {
    caption.chars().any(|c| "gjpqyQçşţąęýÿруфдцщ,;()".contains(c))
}

/// Native ink bounds expressed relative to the picture's parent pane.
#[derive(Clone, Copy)]
struct HighlightInk {
    x: f32,
    y: f32,
    width: f32,
}

struct Label {
    text: u64,
    background: u64,
    highlight: u64,
    highlight_parent: Option<u64>,
    stock_width: f32,
    stock_height: f32,
    stock_x: f32,
    stock_y: f32,
    stock_scale: f32,
}

impl Label {
    /// The caption's text and highlight in the pause menu's look, or the Minus menu's (`minus`).
    fn bind(table: &PaneTable, minus: bool) -> Option<Self> {
        let [text, highlight] =
            if minus { ["T_Text_00", "P_MinusMenuBg_00"] } else { ["T_Text_01", "P_PlusMenuBg_00"] };
        let text = table.pane(text)?;
        let background = table.pane("N_Bg_00")?;
        let highlight_parent = table.parent(highlight);
        let highlight = table.pane(highlight)?;
        let stock_width = NATIVE_WIDTH.read(highlight)?;
        let stock_height = NATIVE_HEIGHT.read(highlight)?;
        let stock_x = at::OVERLAY_LOCAL_X.read(highlight)?;
        let stock_y = at::OVERLAY_LOCAL_Y.read(highlight)?;
        let stock_scale = NATIVE_SCALE_X.read(text)?;
        Some(Self {
            text,
            background,
            highlight,
            highlight_parent,
            stock_width,
            stock_height,
            stock_x,
            stock_y,
            stock_scale,
        })
    }

    fn text_box(&self) -> Option<u64> {
        let text_box = TEXT_LINK_BOX.read_ptr(TEXT_LINK.read_ptr(self.text)?)?;
        (BOX_PANE.read_ptr(text_box) == Some(self.text)).then_some(text_box)
    }

    fn caption(&self) -> Option<String> {
        let text_box = self.text_box()?;
        // (its text and its bytes where the core's table puts them: none on a build it gives none, and no caption)
        let addr = Location::ui_textBoxText.field::<u64>()?.read_ptr(text_box)?;
        let len = Location::ui_textBoxBytes.field::<u32>()?.read(text_box)? as usize;
        let mut bytes = vec![0; len.min(256)];
        mem::read_bytes(addr, 0, &mut bytes).then_some(())?;
        let value = std::str::from_utf8(&bytes).ok()?.trim_end_matches('\0');
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn line_metrics(&self) -> Option<(f32, f32, f32)> {
        let text_box = self.text_box()?;
        let scale = at::OVERLAY_WORLD_SCALE_Y.read(self.text)?;
        let alpha = mem::read::<f32>(self.text, at::GUIDE_PANE_ALPHA)?;
        let ink = BOX_INK_Y.read(text_box)? + BOX_INK_HEIGHT.read(text_box)? * 0.5;
        let y = at::OVERLAY_WORLD_Y.read(self.text)? + ink * scale;
        let size = BOX_FONT_SIZE.read(text_box)? * scale;
        (y.is_finite() && (1.0..512.0).contains(&size) && alpha > 0.0).then_some((y, size, alpha.min(1.0)))
    }

    fn width(&self) -> Option<f32> {
        TEXT_ADVANCE.read(self.text).filter(|w| w.is_finite() && *w > 0.0).map(f32::ceil)
    }

    fn fit(&self, tab: &strip::Placed, advance: f32) {
        self.fit_to(tab, advance, self.highlight_ink());
    }

    fn fit_to(&self, tab: &strip::Placed, advance: f32, ink: Option<HighlightInk>) {
        let scale = self.stock_scale * (tab.label_room() / advance.max(1.0)).min(1.0);
        resize(self.text, NATIVE_SCALE_X, scale, at::OVERLAY_DIRTY_TRANSFORM);
        let x = ink.as_ref().map_or(self.stock_x, |ink| ink.x);
        let y = ink.as_ref().map(|ink| ink.y).or_else(|| self.highlight_line()).unwrap_or(self.stock_y);
        let width = tab.highlight_width(x - self.stock_x, ink.map(|ink| ink.width));
        resize(self.highlight, NATIVE_WIDTH, width, DIRTY_RECT);
        resize(self.highlight, NATIVE_HEIGHT, HIGHLIGHT_HEIGHT, DIRTY_RECT);
        resize(self.highlight, at::OVERLAY_LOCAL_X, x, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.highlight, at::OVERLAY_LOCAL_Y, y, at::OVERLAY_DIRTY_TRANSFORM);
    }

    fn highlight_ink(&self) -> Option<HighlightInk> {
        let background = self.highlight_parent?;
        let text_box = self.text_box()?;
        let left = BOX_INK_X.read(text_box)?;
        let bottom = BOX_INK_Y.read(text_box)?;
        let width = BOX_INK_WIDTH.read(text_box)?;
        let height = BOX_INK_HEIGHT.read(text_box)?;
        let origin_x = at::OVERLAY_WORLD_X.read(background)?;
        let origin_y = at::OVERLAY_WORLD_Y.read(background)?;
        let scale_x = at::OVERLAY_WORLD_SCALE_X.read(background)?;
        let scale_y = at::OVERLAY_WORLD_SCALE_Y.read(background)?;
        let text_x = at::OVERLAY_WORLD_X.read(self.text)?;
        let text_y = at::OVERLAY_WORLD_Y.read(self.text)?;
        let text_scale_x = at::OVERLAY_WORLD_SCALE_X.read(self.text)?;
        let text_scale_y = at::OVERLAY_WORLD_SCALE_Y.read(self.text)?;
        let x = (text_x - origin_x + (left + width * 0.5) * text_scale_x) / scale_x;
        // (centred on the letters over the baseline: a "g" or a "p" in one caption doesn't push its letters up)
        let under = if self.caption().is_some_and(|text| descends(&text)) { DESCENT } else { 0.0 };
        let y = (text_y - origin_y + (bottom + height * (1.0 + under) * 0.5) * text_scale_y) / scale_y;
        let ink_width = width * (text_scale_x / scale_x).abs();
        // A newly recycled caption can still have a transform from its earlier row.
        (width > 0.0
            && height > 0.0
            && ink_width > 0.0
            && ink_width.is_finite()
            && x.is_finite()
            && y.is_finite()
            && (x - self.stock_x).abs() < self.stock_width * 0.5
            && (y - self.stock_y).abs() < self.stock_height * 0.5)
            .then_some(HighlightInk { x, y, width: ink_width })
    }

    fn highlight_line(&self) -> Option<f32> {
        let background = self.highlight_parent?;
        let height = NATIVE_HEIGHT.read(self.text)?;
        let leading = (TEXT_LAYOUT_HEIGHT.read(self.text)? - height).max(0.0);
        let origin = at::OVERLAY_WORLD_Y.read(background)?;
        let scale = at::OVERLAY_WORLD_SCALE_Y.read(background)?;
        let text_y = at::OVERLAY_WORLD_Y.read(self.text)?;
        let text_scale = at::OVERLAY_WORLD_SCALE_Y.read(self.text)?;
        // The text box's origin is above the visual line centre by half its leading.
        let y = (text_y - origin - leading * 0.5 * text_scale) / scale;
        y.is_finite().then_some(y)
    }

    fn restore(&self) {
        resize(self.highlight, NATIVE_WIDTH, self.stock_width, DIRTY_RECT);
        resize(self.highlight, NATIVE_HEIGHT, self.stock_height, DIRTY_RECT);
        resize(self.highlight, at::OVERLAY_LOCAL_X, self.stock_x, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.highlight, at::OVERLAY_LOCAL_Y, self.stock_y, at::OVERLAY_DIRTY_TRANSFORM);
        resize(self.text, NATIVE_SCALE_X, self.stock_scale, at::OVERLAY_DIRTY_TRANSFORM);
    }
}

/// Put the visible page bindings first while leaving each page assigned to its native pane.
fn order_captions<T, K: Copy + Eq>(
    pool: &mut [T],
    visible: impl Iterator<Item = K> + Clone,
    key: impl Fn(&T) -> Option<K>,
) {
    for (i, page) in visible.clone().take(pool.len()).enumerate() {
        let available = &pool[i..];
        if key(&available[0]) == Some(page) {
            continue;
        }
        let slot = available
            .iter()
            .position(|caption| key(caption) == Some(page))
            .or_else(|| available.iter().position(|caption| key(caption).is_none()))
            .or_else(|| {
                available.iter().position(|caption| {
                    let bound = key(caption);
                    !visible.clone().any(|page| Some(page) == bound)
                })
            });
        if let Some(slot) = slot {
            pool.swap(i, i + slot);
        }
    }
}

struct CaptionWrite {
    slot: usize,
    text: u64,
    key: (u64, u64),
    label: String,
}

struct Caption {
    slot: usize,
    pane: Pane,
    label: Label,
    key: Option<(u64, u64)>,
    pending: Option<(u64, u64)>,
    measure_after: Option<i64>,
}

impl Caption {
    fn new(slot: usize, pane: Pane, minus: bool) -> Option<Self> {
        let table = category(pane.address)?;
        let label = Label::bind(&table, minus)?;
        let highlight = label.background;
        // A surviving overlay may still have the previous session's caption in this slot.
        set_visible(pane.address, false);
        resize(label.text, NATIVE_WIDTH, TEXT_BOX_WIDTH, DIRTY_RECT);
        // The layout starts with its Minus-menu graphics. A stock category controller normally
        // switches these panes to their Plus-menu state and fades the text in; in the Minus menu, they stay.
        set_visible(table.pane("P_MinusMenuBg_00")?, minus);
        set_visible(table.pane("P_PlusMenuBg_00")?, !minus);
        set_visible(table.pane("T_Text_00")?, minus);
        set_visible(table.pane("T_Text_01")?, !minus);
        set_alpha(table.pane("N_MenuChangeTextIn_00")?, 1.0);
        // The text fades with its own row. A culled stock tab can keep its last alpha after closing.
        set_alpha(table.pane("N_Text_00")?, 1.0);
        if let Some(bits) = mem::read::<u32>(highlight, at::GUIDE_PANE_FLAGS) {
            let _ = mem::write(highlight, at::GUIDE_PANE_FLAGS, bits | 8);
        }
        Some(Self { slot, pane, label, key: None, pending: None, measure_after: None })
    }

    fn show_highlight(&self, alpha: f32) {
        if alpha > 0.0 {
            if at::OVERLAY_VISIBILITY.read(self.label.background).is_some_and(|flags| flags & 1 == 0) {
                // A returning tab's picture may still hold the strips packed before it scrolled off screen.
                mark(self.label.highlight, DIRTY_RECT | at::OVERLAY_DIRTY_TRANSFORM);
            }
            set_alpha(self.label.background, alpha);
        }
        set_visible(self.label.background, alpha > 0.0);
    }

    fn restore(&self) {
        self.show_highlight(0.0);
        set_visible(self.pane.address, false);
        // The overlay can survive the pause body, so the next bind must see the authored geometry.
        self.label.restore();
    }
}

fn category(pane: u64) -> Option<PaneTable> {
    let tree = mem::read_ptr(pane, 8)? + 0xa8;
    PaneTable::read(tree, "PaMenuCategory_00")
}

struct Pane {
    address: u64,
    stock_x: f32,
    culled: bool,
}

impl Pane {
    fn new(address: u64) -> Option<Self> {
        let stock_x = at::OVERLAY_LOCAL_X.read(address)?;
        stock_x.is_finite().then_some(Self { address, stock_x, culled: false })
    }

    fn move_to(&self, x: f32) {
        if at::OVERLAY_LOCAL_X.read(self.address).is_some_and(|current| current != x) {
            move_x(self.address, x);
        }
    }

    fn cull(&mut self, hide: bool) {
        let Some(flags) = mem::read::<u32>(self.address, at::GUIDE_PANE_FLAGS) else { return };
        if hide && flags & 1 != 0 {
            self.culled |= mem::write(self.address, at::GUIDE_PANE_FLAGS, flags & !1);
        } else if !hide && self.culled && mem::write(self.address, at::GUIDE_PANE_FLAGS, flags | 1) {
            self.culled = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn tab_width_uses_the_fitted_header_once_and_clips_to_the_live_projection() {
        const SCREEN: u64 = 0x8460_0000;
        const ROW: u64 = SCREEN + 0x400;
        const PAPER: u64 = SCREEN + 0x600;
        fake::reset();
        fake::map(SCREEN, 0x1000);
        let matrix = SCREEN + at::SCREEN_PROJECTION;
        fake::write_u32(matrix + 20, (1.0_f32 / 1080.0).to_bits());
        fake::write_u32(PAPER + NATIVE_WIDTH.offset(), 3840.0_f32.to_bits());
        let width = |half_window: f32, scale: f32, spread: f32| {
            fake::write_u32(matrix, (1.0 / half_window).to_bits());
            for pane in [ROW, PAPER] {
                fake::write_u32(pane + at::OVERLAY_WORLD_SCALE_X.offset(), scale.to_bits());
                fake::write_u32(pane + at::OVERLAY_WORLD_SCALE_Y.offset(), scale.to_bits());
            }
            RowSpace::read(SCREEN, ROW, PAPER, [1.0; 2], spread).unwrap().width
        };
        assert_eq!(width(1920.0, 1.0, 1.0), 3840.0);
        assert_eq!(width(1620.0, 0.84375, 1.0), 3840.0);
        assert_eq!(width(1728.0, 0.9, 1.0), 3840.0);
        assert_eq!(width(1620.0, 1.0, 1.0), 3240.0);
        assert_eq!(width(2580.0, 1.0, 1.0), 3840.0);
        assert_eq!(width(2580.0, 1.0, 1.5), 5160.0);
        fake::write_u32(PAPER + NATIVE_WIDTH.offset(), 3200.0_f32.to_bits());
        assert_eq!(width(1920.0, 1.0, 1.0), 3200.0);
        fake::reset();
    }

    #[test]
    fn faded_tabs_and_clicks_follow_the_native_row_when_the_hud_changes() {
        const SCREEN: u64 = 0x8460_0000;
        const ROW: u64 = SCREEN + 0x400;
        const PAPER: u64 = SCREEN + 0x600;
        let matrix = SCREEN + at::SCREEN_PROJECTION;
        fake::reset();
        fake::map(SCREEN, 0x1000);
        // The 4:3 overlay retains its projection while the HUD changes the row's parent scale.
        fake::write_u32(matrix, (1.0_f32 / 1620.0).to_bits());
        fake::write_u32(matrix + 20, (1.0_f32 / 1215.0).to_bits());
        for (scale, canvas, expected_y) in
            [(0.84375_f32, [32.0 / 27.0, 8.0 / 9.0], 139.375), (1.0, [1.0, 0.75], 81.85185)]
        {
            fake::write_u32(ROW + at::OVERLAY_WORLD_SCALE_X.offset(), scale.to_bits());
            fake::write_u32(ROW + at::OVERLAY_WORLD_SCALE_Y.offset(), scale.to_bits());
            fake::write_u32(PAPER + at::OVERLAY_WORLD_Y.offset(), (1080.0 * scale).to_bits());
            fake::write_u32(PAPER + at::OVERLAY_WORLD_SCALE_X.offset(), scale.to_bits());
            fake::write_u32(PAPER + NATIVE_WIDTH.offset(), 3840.0_f32.to_bits());
            let space = RowSpace::read(SCREEN, ROW, PAPER, canvas, 1.0).unwrap();
            let line = space.world_y(994.0 * scale);
            let y = 450.0 - line * canvas[1] * 900.0 / 2160.0;
            assert!((y - expected_y).abs() < 0.001, "caption at {y}, native row at {expected_y}");
            for x in [-540.0, 840.0] {
                let column = space.x(x);
                assert!((column * canvas[0] - x * scale * 32.0 / 27.0).abs() < 0.001);
                let [local_x, local_y] = space.point(column, line);
                assert!((local_x - x).abs() < 0.001);
                assert!((local_y - 994.0).abs() < 0.001);
            }
        }
    }

    fn test_row(base: u64) -> Native {
        Native {
            minus: false,
            screen: 1,
            table: base,
            parchment: None,
            panes: base,
            captions: vec![],
            stock_labels: vec![],
            stock_widths: vec![200.0; STOCK_PAGES.len()],
            measured: HashMap::new(),
            fresh: false,
            row: None,
            extra: vec![],
            prompts: [Pane::new(base + 0x400).unwrap(), Pane::new(base + 0x500).unwrap()],
        }
    }

    #[test]
    fn a_caption_the_games_animation_moves_is_placed_on_the_strip() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const PANE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(PANE, 0x1000);
        HIGHLIGHTS.store(true, Ordering::Relaxed);
        let local = |x: f32| fake::write_u32(PANE + at::OVERLAY_LOCAL_X.offset(), x.to_bits());
        local(-520.0);
        assert_eq!(caption_offset(PANE), None, "not the strip's");
        CAPTION_AT[2].1.store((-460.0_f32).to_bits(), Ordering::Relaxed);
        CAPTION_AT[2].0.store(PANE, Ordering::Release);
        assert_eq!(caption_offset(PANE), Some(60.0), "the animation's x");
        local(-460.0);
        assert_eq!(caption_offset(PANE), None, "where the strip put it");
        local(-520.0);
        let mut header = Header::new();
        header.restore(1, None);
        assert_eq!(caption_offset(PANE), None, "the strip gone: the game's own");
        fake::reset();
    }

    #[test]
    fn the_minus_menus_row_goes_as_soon_as_its_panel_closes() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        assert!(registered::panel_tabs().is_none());
        let live = Native { minus: true, ..test_row(BASE) };
        let mut header = Header { live: Some(live), custom: Some(21), outgoing: Some(20), ..Header::new() };
        header.update_overlay(1, 0);
        assert!(header.live.is_none(), "its panes are the pause menu's again");
        assert_eq!((header.custom, header.outgoing), (None, None));
        assert!(header.tabs.is_empty() && header.follow_selection);
        fake::reset();
    }

    #[test]
    fn a_minus_menu_opened_again_starts_its_row_anew() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        fake::write_u64(BASE + at::SCREEN_LAYOUT.offset(), BASE + 0x200);
        fake::write_u64(BASE + 0x200 + at::OVERLAY_TABLE.offset(), BASE + 0x400);
        fake::write_u64(BASE + 0x400 + at::OVERLAY_PANES.offset(), BASE + 0x800);
        assert!(registered::add_page(151, "test", "kept", "Kept", 100.0, registered::PagePlacement::AfterMap));
        let live = Native { minus: true, screen: BASE, table: BASE + 0x400, panes: BASE + 0x800, ..test_row(BASE) };
        let mut header = Header { live: Some(live), ..Header::new() };
        let now = host_sys::time::now_ns();
        registered::panel_update(None, 0);
        registered::panel_update(Some(3), now);
        header.update_overlay(BASE, now);
        let live = header.live.as_mut().expect("the last opening's row");
        assert!(std::mem::take(&mut live.fresh), "its tab waits for its neighbours' fade");
        registered::panel_update(Some(3), now + 1);
        header.update_overlay(BASE, now + 1);
        assert!(!header.live.as_ref().unwrap().fresh, "once an opening");
        registered::remove_page(151);
        registered::panel_update(None, 0);
        fake::reset();
    }

    #[test]
    fn a_minus_menu_with_the_games_tabs_but_no_room_for_a_mods_gets_its_map_back() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        fake::write_u64(BASE + at::SCREEN_LAYOUT.offset(), BASE + 0x200);
        fake::write_u64(BASE + 0x200 + at::OVERLAY_TABLE.offset(), BASE + 0x400);
        fake::write_u64(BASE + 0x400 + at::OVERLAY_PANES.offset(), BASE + 0x800);
        assert!(registered::add_page(152, "test", "kept", "Kept", 100.0, registered::PagePlacement::AfterMap));
        let now = host_sys::time::now_ns();
        registered::panel_update(Some(3), now);
        // (row and parchment there, the projection not set yet after a resize: the page stays)
        for (parts, stays) in [((true, true), true), ((false, true), false), ((true, false), false)] {
            registered::panel_click(Some(152));
            let row = parts.0.then_some(Row { stock: BASE + 0x900, group: BASE + 0xa00, parent: BASE + 0x900 });
            let parchment = parts.1.then_some(BASE + 0xb00);
            let place = test_row(BASE);
            let live =
                Native { minus: true, screen: BASE, table: BASE + 0x400, panes: BASE + 0x800, row, parchment, ..place };
            let mut header = Header { live: Some(live), ..Header::new() };
            header.update_overlay(BASE, now);
            assert_eq!(registered::panel_page_shown(), stays, "row, parchment: {parts:?}");
        }
        // (row, parchment and a projection, but none of the layout's spare captions)
        fake::map(BASE + 0x1000, 0x2000);
        let (overlay, stock, paper) = (BASE + 0x1000, BASE + 0x2400, BASE + 0x2600);
        fake::write_u64(overlay + at::SCREEN_LAYOUT.offset(), BASE + 0x200);
        for (at, value) in [
            (overlay + at::SCREEN_PROJECTION, 1.0_f32 / 1920.0),
            (overlay + at::SCREEN_PROJECTION + 20, 1.0 / 1080.0),
            (stock + at::OVERLAY_WORLD_SCALE_X.offset(), 1.0),
            (stock + at::OVERLAY_WORLD_SCALE_Y.offset(), 1.0),
            (paper + at::OVERLAY_WORLD_Y.offset(), 1080.0),
            (paper + at::OVERLAY_WORLD_SCALE_X.offset(), 1.0),
            (paper + NATIVE_WIDTH.offset(), 3840.0),
        ] {
            fake::write_u32(at, value.to_bits());
        }
        registered::panel_click(Some(152));
        assert!(registered::panel_page_shown());
        let live = Native {
            minus: true,
            screen: overlay,
            table: BASE + 0x400,
            panes: BASE + 0x800,
            row: Some(Row { stock, group: BASE + 0x2800, parent: stock }),
            parchment: Some(paper),
            ..test_row(BASE)
        };
        assert!(live.row_space().is_some(), "measured: only the captions are missing");
        let mut header = Header { live: Some(live), ..Header::new() };
        header.update_overlay(overlay, now);
        assert!(!registered::panel_page_shown(), "no caption for its tab");
        registered::remove_page(152);
        registered::panel_update(None, 0);
        fake::reset();
    }

    #[test]
    fn a_minus_menu_layout_with_no_row_for_a_mod_page_gets_its_map_back() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        assert!(registered::add_page(149, "test", "kept", "Kept", 100.0, registered::PagePlacement::AfterMap));
        let now = host_sys::time::now_ns();
        registered::panel_update(Some(3), now);
        registered::panel_click(Some(149));
        assert!(registered::panel_tabs().is_some() && registered::panel_page_shown());
        // (an overlay whose layout has none of the row's panes)
        fake::write_u64(BASE + at::SCREEN_LAYOUT.offset(), BASE + 0x400);
        fake::write_u64(BASE + 0x400 + at::OVERLAY_TABLE.offset(), BASE + 0x800);
        let mut header = Header::new();
        header.update_overlay(BASE, now);
        assert!(header.live.is_none());
        assert!(!registered::panel_page_shown(), "the Map, not a page with no tab");
        registered::remove_page(149);
        registered::panel_update(None, 0);
        fake::reset();
    }

    #[test]
    fn a_row_keeps_its_captions_measures_for_the_menus_next_opening() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        let mut live = Native { minus: true, ..test_row(BASE) };
        live.measured.insert((21, 0), Measure { width: 240.0, ink: None });
        let mut header = Header { live: Some(live), ..Header::new() };
        header.restore(1, None);
        assert!(header.kept[0].is_none(), "the pause menu's are its own");
        assert_eq!(header.kept[1].as_ref().and_then(|kept| kept.get(&(21, 0))).map(|m| m.width), Some(240.0));
        fake::reset();
    }

    #[test]
    fn a_pickup_clears_the_cached_highlight_without_a_tab_fade() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        scene_started(7);
        {
            let mut header = lock(&HEADER);
            header.custom = Some(21);
            header.outgoing = Some(20);
            header.follow_selection = false;
        }
        refocus(7, PageId::Collection);
        {
            let header = lock(&HEADER);
            assert_eq!(header.selected, Some(super::super::index(PageId::Collection)));
            assert!(header.follow_selection);
            assert_eq!((header.custom, header.outgoing), (None, None));
        }
        scene_gone(7);
    }

    #[test]
    fn renaming_a_clipped_tab_refreshes_its_preview_without_undoing_a_wheel_scroll() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        let gap = registered::PagePlacement::After(PageId::System);
        assert!(registered::add_page(21, "test", "clock", "Time 1", 200.0, gap));
        registered::started(7);
        registered::native(7, Some(PageId::Collection), Some(PageId::Collection), None, 0);
        let mut header = Header { live: Some(test_row(BASE)), selected: Some(0), ..Header::new() };
        let space = strip::Space::centered(500.0);
        header.fit_tabs(&registered::tabs(), space, 0);
        let view = header.view.as_ref().unwrap();
        assert!(view.overflow());
        header.anchor = view.scroll_anchor(header.anchor, 3);
        header.fit_tabs(&registered::tabs(), space, 1);
        assert_eq!(header.preview_labels[1].as_deref(), Some("Time 1"));
        for (text, width) in [("Time 2", 200.0), ("Time 123", 320.0)] {
            registered::set_page_label(21, text, width);
            header.fit_tabs(&registered::tabs(), space, 2);
            let view = header.view.as_ref().unwrap();
            assert_eq!(view.anchor, 3);
            assert_eq!(header.preview_labels[1].as_deref(), Some(text));
            let range = &view.clipped[1].as_ref().unwrap().text;
            assert_eq!(range.end - range.start, width);
        }
        registered::gone(7);
        registered::remove_page(21);
        fake::reset();
    }

    #[test]
    fn a_failed_pause_caption_is_hidden_and_retried_before_measuring() {
        let _alone = lock(&crate::menus::PAUSE_TESTS);
        const BASE: u64 = 0x8460_0000;
        fake::reset();
        fake::map(BASE, 0x1000);
        let pane = |offset| Pane::new(BASE + offset).unwrap();
        let caption = Caption {
            slot: 1,
            pending: None,
            pane: pane(0),
            key: Some((19, 0)),
            measure_after: Some(0),
            label: Label {
                text: BASE + 0x100,
                background: BASE + 0x200,
                highlight: BASE + 0x300,
                highlight_parent: None,
                stock_width: 540.0,
                stock_height: 260.0,
                stock_x: 0.0,
                stock_y: 0.0,
                stock_scale: 1.0,
            },
        };
        let mut live = Native { extra: vec![caption], ..test_row(BASE) };
        let gap = registered::PagePlacement::After(PageId::System);
        assert!(registered::add_page(20, "test", "notes", "Notes", 180.0, gap));
        let pages = registered::tabs().pages;
        registered::remove_page(20);
        let order = [Entry::Custom(pages.iter().position(|p| p.key == 20).unwrap())];
        let view = strip::View::new(&[strip::Cell::caption(180.0, 700.0)], strip::Space::centered(700.0), 0);
        let apply = |row: &mut Native| {
            let fade = HighlightFade { selected: Some(20), outgoing: None, progress: 1.0 };
            row.apply_extra(&view, &order, &pages, fade)
        };
        // The first guest call fails. The previous text must never be shown or measured as Notes.
        assert_eq!(apply(&mut live).len(), 1);
        let retry = apply(&mut live);
        assert_eq!(retry.len(), 1);
        assert_eq!(live.extra[0].key, None);
        assert_eq!(live.extra[0].measure_after, None);
        assert_eq!(at::OVERLAY_VISIBILITY.read(BASE).unwrap() & 1, 0);
        live.finish_caption(&retry[0], MEASUREMENT_DELAY_NS);
        assert_eq!(live.extra[0].key, Some((20, 0)));
        assert_eq!(live.extra[0].measure_after, Some(2 * MEASUREMENT_DELAY_NS));
        assert_eq!(at::OVERLAY_VISIBILITY.read(BASE).unwrap() & 1, 1);
        assert!(apply(&mut live).is_empty());
        fake::reset();
    }

    #[test]
    fn captions_keep_their_bindings_when_the_strip_scrolls_away_and_back() {
        let mut pool = [(0, Some(1)), (1, Some(2)), (2, Some(3)), (3, None)];
        order_captions(&mut pool, [3, 4].into_iter(), |caption| caption.1);
        assert_eq!(pool[..2], [(2, Some(3)), (3, None)]);
        pool[1].1 = Some(4);

        order_captions(&mut pool, [1, 2].into_iter(), |caption| caption.1);
        assert_eq!(pool[..2], [(0, Some(1)), (1, Some(2))]);

        // With the pool full, an incoming page can borrow an offscreen pane.
        order_captions(&mut pool, [4, 5, 2].into_iter(), |caption| caption.1);
        assert_eq!(pool[0], (3, Some(4)));
        assert_eq!(pool[2], (1, Some(2)));
        assert!([Some(1), Some(3)].contains(&pool[1].1));
    }

    #[test]
    fn a_stale_pause_body_cannot_show_chrome_after_gameplay_resumes() {
        let header = Header { body: 1, body_seen: Some(50), ..Header::new() };
        assert!(header.body_is_up(51, Some(49)));
        assert!(!header.body_is_up(52, Some(51)));
        assert!(!header.body_is_up(50 + MENU_UP_NS, None));
    }

    #[test]
    fn a_copied_caption_exposes_its_plus_menu_label_on_the_animated_row() {
        const BASE: u64 = 0x8460_0000;
        const PARENT: u64 = BASE + 0x100;
        const ROW_PARENT: u64 = BASE + 0x200;
        const PART: u64 = BASE + 0x400;
        const TREE: u64 = PART + 0xa8;
        const RESOURCE: u64 = BASE + 0x800;
        const NAMES: u64 = BASE + 0xa00;
        const STRINGS: u64 = BASE + 0xc00;
        const RECORDS: u64 = BASE + 0xe00;
        const PICTURE_RECORD: u64 = BASE + 0xf00;
        const PANES: u64 = BASE + 0x1000;
        const TEXT_ATTACHMENT: u64 = BASE + 0x1800;
        const TEXT_BOX: u64 = BASE + 0x1900;
        let names = [
            "N_Bg_00",
            "P_MinusMenuBg_00",
            "P_PlusMenuBg_00",
            "T_Text_00",
            "T_Text_01",
            "N_MenuChangeTextIn_00",
            "N_Text_00",
        ];
        let pane = |i| PANES + i * at::OVERLAY_PANE_SIZE;
        fake::reset();
        fake::map(BASE, 0x2000);
        fake::write_u64(BASE + 8, PART);
        fake::write_u64(TREE + at::OVERLAY_RESOURCE.offset(), RESOURCE);
        fake::write_u64(TREE + at::OVERLAY_PANES.offset(), PANES);
        fake::write_u32(TREE + at::OVERLAY_PANE_COUNT.offset(), names.len() as u32);
        fake::write_u64(RESOURCE + at::OVERLAY_NAME.offset(), STRINGS);
        fake::write_u64(RESOURCE + at::OVERLAY_PANE_NAMES.offset(), NAMES);
        fake::write_u64(RESOURCE + 0x28, RECORDS);
        fake::write_u64(RECORDS + 2 * 8, PICTURE_RECORD);
        fake::write_u32(PICTURE_RECORD + 0x28, 0);
        fake::write(STRINGS, b"PaMenuCategory_00\0");
        for (i, name) in names.into_iter().enumerate() {
            let i = i as u64;
            let text = STRINGS + 32 * (i + 1);
            fake::write(text, name.as_bytes());
            fake::write_u64(NAMES + 8 * i, text);
        }
        fake::write_u32(pane(1) + at::GUIDE_PANE_FLAGS, 1);
        fake::write_u32(pane(3) + at::GUIDE_PANE_FLAGS, 1);
        fake::write_u32(pane(0) + at::OVERLAY_WORLD_Y.offset(), 966.0_f32.to_bits());
        fake::write_u32(pane(0) + at::OVERLAY_WORLD_SCALE_Y.offset(), 1.0_f32.to_bits());
        fake::write_u32(pane(2) + NATIVE_WIDTH.offset(), 540.0_f32.to_bits());
        fake::write_u32(pane(2) + NATIVE_HEIGHT.offset(), 260.0_f32.to_bits());
        fake::write_u32(pane(4) + NATIVE_HEIGHT.offset(), 60.0_f32.to_bits());
        fake::write_u32(pane(4) + NATIVE_SCALE_X.offset(), 1.0_f32.to_bits());
        fake::write_u32(pane(4) + at::OVERLAY_WORLD_Y.offset(), 1000.0_f32.to_bits());
        fake::write_u32(pane(4) + at::OVERLAY_WORLD_SCALE_Y.offset(), 1.0_f32.to_bits());
        fake::write_u32(pane(4) + TEXT_ADVANCE.offset(), 119.0_f32.to_bits());
        fake::write_u32(pane(4) + TEXT_LAYOUT_HEIGHT.offset(), 77.16_f32.to_bits());
        const GROUP: u64 = BASE + 0x300;
        fake::write_u32(PARENT + at::OVERLAY_WORLD_X.offset(), 50.0_f32.to_bits());
        fake::write_u32(PARENT + at::OVERLAY_WORLD_SCALE_X.offset(), 0.75_f32.to_bits());
        fake::write_u32(PARENT + at::OVERLAY_WORLD_Y.offset(), 100.0_f32.to_bits());
        fake::write_u32(PARENT + at::OVERLAY_WORLD_SCALE_Y.offset(), 2.0_f32.to_bits());
        fake::write_u32(PARENT + at::GUIDE_PANE_ALPHA, 1.0_f32.to_bits());
        fake::write_u32(ROW_PARENT + at::OVERLAY_WORLD_Y.offset(), 1000.0_f32.to_bits());
        fake::write_u32(ROW_PARENT + at::GUIDE_PANE_ALPHA, 0.75_f32.to_bits());

        let caption = Caption::new(0, Pane::new(BASE).unwrap(), false).unwrap();
        let projection = OverlayProjection { x: 1.0, y: 1.0, half_width: 1920.0 };
        let space = RowSpace { width: 3840.0, origin_x: 35.0, scale: [0.75, 1.0], top: 1080.0, projection };
        Row { stock: ROW_PARENT, group: GROUP, parent: PARENT }.sync(&space, None).unwrap();
        let shown = |i| mem::read::<u32>(pane(i), at::GUIDE_PANE_FLAGS).unwrap() & 1 != 0;
        assert_eq!([shown(1), shown(2), shown(3), shown(4)], [false, true, false, true]);
        assert_eq!(at::OVERLAY_LOCAL_ALPHA.read(pane(5)), Some(1.0));
        assert_eq!(at::OVERLAY_LOCAL_ALPHA.read(pane(6)), Some(1.0));
        assert_eq!(at::OVERLAY_LOCAL_X.read(GROUP), Some(-20.0));
        assert_eq!(at::OVERLAY_LOCAL_Y.read(GROUP), Some(450.0));
        assert_eq!(NATIVE_SCALE_X.read(GROUP), Some(1.0));
        assert_eq!(NATIVE_SCALE_Y.read(GROUP), Some(0.5));
        assert_eq!(at::OVERLAY_LOCAL_ALPHA.read(GROUP), Some(0.75));
        assert_eq!(at::OVERLAY_LOCAL_Y.read(BASE), Some(0.0));
        let advance = caption.label.width().unwrap();
        let view = strip::View::new(&[strip::Cell::caption(advance, 700.0)], strip::Space::centered(700.0), 0);
        caption.label.fit_to(&view.tabs[0], advance, None);
        assert_eq!(NATIVE_WIDTH.read(pane(2)), Some(219.0), "the caption has 50 units of padding on each side");
        assert_eq!(NATIVE_HEIGHT.read(pane(2)), Some(130.0), "the line has 35 units of padding above and below");
        assert!((at::OVERLAY_LOCAL_Y.read(pane(2)).unwrap() - 25.42).abs() < 1e-4);
        assert_eq!(NATIVE_SCALE_X.read(pane(4)), Some(1.0));

        fake::write_u32(pane(0) + at::OVERLAY_WORLD_SCALE_X.offset(), 1.0_f32.to_bits());
        fake::write_u32(pane(4) + at::OVERLAY_WORLD_SCALE_X.offset(), 1.0_f32.to_bits());
        fake::write_u64(pane(4) + TEXT_LINK.offset(), TEXT_ATTACHMENT);
        fake::write_u64(TEXT_ATTACHMENT + TEXT_LINK_BOX.offset(), TEXT_BOX);
        fake::write_u64(TEXT_BOX + BOX_PANE.offset(), pane(4));
        fake::write_u32(TEXT_BOX + BOX_INK_X.offset(), (-60.891_f32).to_bits());
        fake::write_u32(TEXT_BOX + BOX_INK_Y.offset(), (-27.044_f32).to_bits());
        fake::write_u32(TEXT_BOX + BOX_INK_WIDTH.offset(), 121.392_f32.to_bits());
        fake::write_u32(TEXT_BOX + BOX_INK_HEIGHT.offset(), 48.0_f32.to_bits());
        caption.label.fit(&view.tabs[0], advance);
        assert!((at::OVERLAY_LOCAL_X.read(pane(2)).unwrap() + 0.195).abs() < 1e-4);
        assert!((at::OVERLAY_LOCAL_Y.read(pane(2)).unwrap() - 30.956).abs() < 1e-4);
        assert_eq!(NATIVE_HEIGHT.read(pane(2)), Some(130.0), "the shorter lettering uses the same highlight height");
        // ("Map": its p reaches under the baseline, so the box is centred higher in its ink)
        const CAPTION_TEXT: u64 = TEXT_BOX + 0x200;
        crate::locations::fake::set_fields(crate::layout::queries::BUILD);
        fake::write_u64(TEXT_BOX + 0xf0, CAPTION_TEXT);
        fake::write_u32(TEXT_BOX + 0x124, 4);
        for (text, y) in [("Bow\0", 30.956), ("Map\0", 30.956 + 48.0 * DESCENT * 0.5)] {
            fake::write_u32(CAPTION_TEXT, u32::from_le_bytes(text.as_bytes().try_into().unwrap()));
            caption.label.fit(&view.tabs[0], advance);
            let at = at::OVERLAY_LOCAL_Y.read(pane(2)).unwrap();
            assert!((at - y).abs() < 1e-3, "{text}: {at}, {y} wanted");
        }

        // A projection change scales the text and its parent equally. A fitted text pane adds its own scale.
        fake::write_u32(pane(0) + at::OVERLAY_WORLD_SCALE_X.offset(), 0.75_f32.to_bits());
        fake::write_u32(pane(4) + at::OVERLAY_WORLD_SCALE_X.offset(), 0.5625_f32.to_bits());
        caption.label.fit(&view.tabs[0], advance);
        let width = NATIVE_WIDTH.read(pane(2)).unwrap();
        assert!((width - (121.392 * 0.75 + 100.0)).abs() < 1e-4);
        assert!((at::OVERLAY_LOCAL_X.read(pane(2)).unwrap() + 0.14625).abs() < 1e-4);

        caption.restore();
        let rebound = Caption::new(0, Pane::new(BASE).unwrap(), false).unwrap();
        assert_eq!(rebound.label.stock_width, 540.0);
        assert_eq!(rebound.label.stock_height, 260.0);
        assert_eq!((rebound.label.stock_x, rebound.label.stock_y), (0.0, 0.0));
        assert_eq!(rebound.label.stock_scale, 1.0);
        assert!(!shown(0));
        fake::reset();
    }

    #[test]
    fn narrow_layout_moves_native_parts_culls_hidden_tabs_and_restores_stock() {
        const BASE: u64 = 0x8460_0000;
        const RESOURCE: u64 = BASE + 0x200;
        const NAMES: u64 = BASE + 0x400;
        const STRINGS: u64 = BASE + 0x500;
        const PANES: u64 = BASE + 0x800;
        fake::reset();
        fake::map(BASE, 0x2000);
        fake::write_u64(BASE + at::OVERLAY_RESOURCE.offset(), RESOURCE);
        fake::write_u64(BASE + at::OVERLAY_PANES.offset(), PANES);
        fake::write_u32(BASE + at::OVERLAY_PANE_COUNT.offset(), 6);
        fake::write_u64(RESOURCE + at::OVERLAY_NAME.offset(), STRINGS);
        fake::write_u64(RESOURCE + at::OVERLAY_PANE_NAMES.offset(), NAMES);
        fake::write(STRINGS, b"MenuOverlay_00\0");
        let panes = |i| PANES + i * at::OVERLAY_PANE_SIZE;
        let names = STOCK_PAGES.iter().map(|p| p.tab_pane).chain(["T_BtnL_00", "T_BtnR_00"]);
        let stock_x = [-690.0f32, -230.0, 230.0, 690.0, -990.0, 990.0];
        for (i, (name, x)) in names.zip(stock_x).enumerate() {
            let i = i as u64;
            let text = STRINGS + 32 * (i + 1);
            fake::write(text, name.as_bytes());
            fake::write_u64(NAMES + 8 * i, text);
            fake::write_u32(panes(i) + at::OVERLAY_LOCAL_X.offset(), x.to_bits());
            fake::write_u32(panes(i) + at::GUIDE_PANE_FLAGS, u32::from(i != 3));
        }

        const SCREEN: u64 = BASE + 0x1600;
        const LAYOUT: u64 = BASE + 0x1a00;
        fake::write_u64(SCREEN + at::SCREEN_LAYOUT.offset(), LAYOUT);
        fake::write_u64(LAYOUT + at::OVERLAY_TABLE.offset(), BASE);
        let mut native = Native::bind(SCREEN, BASE, false).unwrap();
        let narrow = strip::View::new(cells(), strip::Space::centered(1250.0), 2);
        native.apply(&narrow, &STOCK_PAGES.iter().map(|page| Tab::Page(page.id)).collect::<Vec<_>>());
        let x = |i| at::OVERLAY_LOCAL_X.read(panes(i)).unwrap();
        let shown = |i| mem::read::<u32>(panes(i), at::GUIDE_PANE_FLAGS).unwrap() & 1 != 0;
        assert_eq!(x(2), narrow.tabs[0].x);
        assert_eq!([x(4), x(5)], narrow.prompt_x());
        assert!(!shown(0) && !shown(1) && shown(2) && !shown(3));
        assert_eq!(at::OVERLAY_DIRTY.read(panes(2)), Some(at::OVERLAY_DIRTY_TRANSFORM));

        native.restore();
        assert_eq!((0..6).map(x).collect::<Vec<_>>(), stock_x);
        assert!(shown(0) && shown(1) && shown(2) && !shown(3), "restore only the visibility the strip changed");

        // A replaced overlay can reuse the previous pane addresses for unrelated controls.
        let mut header =
            Header { live: Some(native), view: Some(narrow), masked_highlight: Some(panes(3)), ..Header::new() };
        assert!(header.current_native().is_some());
        fake::write_u64(BASE + at::OVERLAY_PANES.offset(), PANES + 0x100);
        assert!(header.current_native().is_none(), "the pane array changed under the same table");
        fake::write_u64(BASE + at::OVERLAY_PANES.offset(), PANES);
        fake::write_u64(LAYOUT + at::OVERLAY_TABLE.offset(), BASE + 0x100);
        assert!(header.current_native().is_none(), "the old table is still readable after a stall");
        header.restore(SCREEN, Some(BASE + 0x100));
        assert!(!shown(3), "the previous mask no longer belongs to this layout");
        assert!(header.live.is_none());
        fake::reset();
    }

    #[test]
    fn a_pause_body_just_made_takes_the_overlay_from_the_minus_menu_before_it_runs() {
        let mut header = Header::new();
        assert!(!header.body_is_coming(5), "no body: the Minus menu's");
        header.body = 7;
        header.body_made = Some(10);
        assert!(header.body_is_coming(11) && !header.body_is_up(11, None), "made, not run yet");
        assert!(!header.body_is_coming(10 + BODY_COMES_NS), "kept ready, not opening");
        header.body_seen = Some(20);
        assert!(!header.body_is_coming(21) && header.body_is_up(21, None), "run: up by its updates");
    }
}
