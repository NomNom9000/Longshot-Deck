//! Everything the UI thread does, synchronously: the main thread's changes applied ([`Core::apply`]), and once a
//! present ([`Core::tick`]) the input acted on, what changed laid out and painted, and the frame assembled. The tests
//! and `mod test` drive it directly; [`crate::thread::UiThread`] runs it on its own thread.
//!
//! **What an idle tree costs.** A root is laid out and painted again only when it changed (its tree, a style or
//! state of its nodes, the screen), and its draw list is kept until then; a present with no change and no input
//! returns `None` (the renderer draws its last frame again, uploading nothing).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::anim::{Group, Look, Motion, NodeAnim, prop};
use crate::atlas::{Atlas, Miss};
use crate::canvas::CanvasCache;
use crate::doc::{ImageRef, ModDoc, Node};
use crate::draw::{DrawList, Frame, ImageInfo, RootGroup, Texture, Transform, root};
use crate::events::{Event, Kind as Ev, Payload};
use crate::input::{Input, Output, PauseNavigation, PopoutAsk, button, flag, nav as navb, out, vk};
use crate::layout::{self, LayoutCx, RootLayout, TITLE_BAR, TextCache};
use crate::nav::{self, Dir, Item};
use crate::ops::{Action, Change, Kind, Surface, WINDOW_SIZE, want};
use crate::paint::{self, Hit, PaintCx, Painted, Scrollers};
use crate::pause_body::PauseBody;
use crate::pause_footer::{Footer, Spec as PauseFooter};
use crate::style::{Computed, Direction, Inherited, Theme, state};
use crate::text::{EditOutcome, Editor, Fonts};
use crate::widgets::{
    Drag, Grip, Key, POPUP_ROW, Place, Popup, Widgets, choice_value, key_name, popup_row_at, slider_value,
};

/// Whether the control under the pointer takes the focus as the pointer moves onto it (as many game menus do), or
/// only shows its hover while the focus stays where the keys or the controller left it (as a web page does: a click
/// moves it). Off: a mouse resting on the menu never pulls the focus from under a player on the keys or the pad, and
/// a page scrolled under a still pointer does not move the focus as the rows pass under it.
const HOVER_FOCUSES: bool = false;
/// How far past a row the pointer keeps its help, virtual px: the gap to the next row.
const HELP_GAP: f32 = 16.0;
/// A resizable window's grip, virtual px: the square at its bottom-right corner that a drag resizes it by.
const GRIP: f32 = 28.0;
/// The least a popped-out window is laid out at when the player resizes its system window, virtual px of its own: its
/// title bar's two boxes (the host keeps its system window bigger: host/posix/display_sdl.c's `POP_MIN_W`).
const POP_MIN: [f32; 2] = [2.0 * TITLE_BAR, TITLE_BAR];
/// How long a popped-out window's size stays still before its `onResize` is told, seconds: the desktop resizes its
/// system window step by step while the player drags its edge, and the mod hears the size the player let go at.
const POP_SETTLE: f64 = 0.3;

/// A popped-out window's size as the player gave its system window (the desktop's edges, Alt+drag).
#[derive(Debug, Clone, Copy, PartialEq)]
struct PopSized {
    /// The number of the player's resize its host said last (`Popout::size_gen`): another one is the player's new
    /// size, even one they gave before, and the ask says it ([`PopoutAsk::size_gen`]).
    size_gen: u32,
    /// The size it is laid out at, virtual px of its own (at least [`POP_MIN`]); none: its own, as its props say.
    size: Option<[f32; 2]>,
    /// Its `width` and `height` props when the player sized it: when its mod gives others, those win again.
    against: [Option<f32>; 2],
    /// When its `onResize` is told, on the clock: once the player's resize has settled ([`POP_SETTLE`]).
    tell_at: Option<f64>,
}

/// What the main thread sends the UI thread.
#[derive(Debug, Clone)]
pub enum Msg {
    /// A batch a mod committed and the main thread kept.
    Batch {
        /// The mod's UI's serial.
        mod_serial: u32,
        /// Its mod's id.
        id: Arc<str>,
        /// Its name (its windows' title bars).
        name: Arc<str>,
        /// What changed.
        changes: Vec<Change>,
    },
    /// A mod's UI gone (it stopped), the images its document holds let go with it.
    Gone(u32),
    /// An image a mod's tree or its map layers name is ready (one a layer names can come before the mod's first batch).
    Image {
        /// The mod's.
        mod_serial: u32,
        /// Its src.
        src: Arc<str>,
        /// Its id, never used again in a run.
        id: u32,
        /// Texels across.
        width: u32,
        /// Down.
        height: u32,
        /// RGBA8, straight alpha, sRGB-encoded.
        rgba: Arc<[u8]>,
    },
    /// An image no longer named.
    ImageGone {
        /// The mod's.
        mod_serial: u32,
        /// Its src.
        src: Arc<str>,
    },
    /// The Menu theme: its place in the themes' list ([`Msg::Themes`]; 0 Modern dark, 1 Classic, 2 Modern blue, then
    /// the mods').
    Theme(i32),
    /// The themes there are, in the Menu theme setting's order: the built-in three, then the mods'.
    Themes(Arc<[Theme]>),
    /// The menu's language (its code): the theme's text sizes follow it ([`Theme::for_language`]), and the texts' locale,
    /// which font draws a Han letter first ([`crate::text::Fonts::set_language`]).
    Language(String),
    /// A font for the fallbacks.
    Font(Vec<u8>),
    /// The game hides its HUD (the mods' HUD roots hide with it).
    HudHidden(bool),
    /// A mod's action pressed while the player's input is taken: it closes the mod's focused Window whose `closeOn`
    /// names it, and does nothing else.
    CloseOn {
        /// The mod's UI's serial.
        mod_serial: u32,
        /// The action's id.
        action: Arc<str>,
    },
    /// A World root placed for this frame by the main thread (none: hidden).
    World {
        /// Its mod's.
        mod_serial: u32,
        /// Its root's id.
        id: u32,
        /// Where (none: not shown: behind the camera, off the picture, too far, its actor gone).
        place: Option<WorldPlace>,
    },
    /// Where the map screens and everything on them are this frame (the main thread's placing, `crate::map`): sent when
    /// anything moved.
    Map(Arc<crate::map::MapFrame>),
    /// Where the player put a HUD root (the Mods tab's HUD layout): another region, or hidden.
    HudPlace {
        /// Its mod's.
        mod_serial: u32,
        /// Its root's id.
        id: u32,
        /// Its region (none: the mod's own).
        region: Option<u8>,
        /// Hidden.
        hidden: bool,
    },
}

/// Where a World root is this frame (the main thread's projection of its point).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldPlace {
    /// Its point on the game's picture, 0 to 1 across.
    pub fx: f32,
    /// Likewise, 0 its top.
    pub fy: f32,
    /// Metres along the view.
    pub depth: f32,
    /// Its fade by its distance, 0 to 1.
    pub alpha: f32,
    /// Its `metres` as virtual px at its point (0: its own size).
    pub metres_px: f32,
    /// Its point, metres.
    pub point: [f32; 3],
}

/// A mod's settings, debug or pause page laid into a rectangle for this present.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Host {
    /// Where, pixels: left, top, right, bottom.
    pub rect: [f32; 4],
    /// Whose (its mod id).
    pub mod_id: String,
    /// Which: 1 its settings page, 2 its debug page, 3 its pause page.
    pub surface: u32,
    /// The mod's pause page id, if this host shows one.
    pub pause_page: Option<u64>,
    /// Opaque identity of the body being drawn, including during its exit.
    pub pause_display: u64,
    /// Visit key of the pause page accepting input this frame.
    pub pause_input_page: Option<u64>,
    /// Native control routing for the pause body, separate from a floating window's input.
    pub pause_nav: Option<u32>,
    /// A replayed editor cancellation, ignored when no page control is capturing.
    pub pause_cancel: bool,
    /// Binding present when Confirm was pressed. The UI resolves it after earlier navigation.
    pub pause_confirm: Option<u64>,
    /// Other action keys from the same controller read.
    pub pause_shortcuts: Vec<u64>,
    /// Only the recording's controls reach the hosted page during playback.
    pub pause_playback: bool,
    /// Keep the visit mounted during a drawing stall, without interactive graphics.
    pub pause_stalled: bool,
    /// The native pause transition's opacity (absent for other hosts).
    pub pause_alpha: Option<f32>,
    /// The fixed body viewport in target pixels, through which the moving pause page is visible.
    pub pause_viewport: Option<[f32; 4]>,
    /// Where a page mounted `underFrame` paints, in target pixels: the menu's frame from its header's top to its foot,
    /// which the game's frame and footer row draw over (absent: its viewport).
    pub pause_paint: Option<[f32; 4]>,
    /// Footer owned by the shared pause template.
    pub pause_footer: Option<PauseFooter>,
    /// The host's banner, pixels (left, top, right, bottom): the page's top Tabs' titles go there.
    pub bar: Option<[f32; 4]>,
    /// A tree hosted in `mod_id`'s place while it has a root of the surface (the engine's fallback menu page,
    /// `engine:menu-fallback`, in `system/menu`'s while a menu system mod does not run).
    pub fallback: Option<String>,
    /// An engine tree whose screens show only in a tick that hosts no page (the menu's frame's "The menu is
    /// starting.", `engine:menu-starting`): decided with the page, so it is never drawn over one.
    pub unhosted: Option<String>,
    /// The height of the host's hint bar along the page's bottom while it shows (pixels; the keys' and the pad's mode):
    /// the page's room ends at its top, eased with its slide, so no row is under it (or, [`Host::lift`], the page
    /// moves up by it).
    pub hint_bar: f32,
    /// The hint bar pushes the page up instead of ending it (the Insert menu's compact: its card, the page's height
    /// fixed, moves up above the bar while the bar shows, eased with the bar's slide).
    pub lift: bool,
    /// The banner's action's place, pixels (left, top, right, bottom): a `banner` Choice of the hosted page is drawn
    /// and clicked there (the Insert menu's power menu).
    pub action: Option<[f32; 4]>,
    /// Room under the banner action for a settings root with `banner`, in pixels (left, top, right, bottom).
    pub banner_dialog: Option<[f32; 4]>,
    /// The page's density: everything in it and in the banner's titles at this scale (0: 1, the full size; the Insert
    /// menu's compact: [`COMPACT_DENSITY`]). Insert menu changes ease. Pause pages follow the fitted canvas immediately.
    pub density: f32,
}

impl Host {
    /// The registered pause page's body and the current visit, if it accepts input.
    #[must_use]
    pub fn pause(mod_id: String, id: &str, input_page: Option<u64>) -> Self {
        Self {
            mod_id,
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", id)),
            pause_input_page: input_page,
            ..Self::default()
        }
    }

    fn layout_density(&self) -> f32 {
        if self.density > 0.0 { self.density.clamp(0.25, 4.0) } else { 1.0 }
    }
}

/// The compact Insert menu's density: its card a quarter of the window wide is the full size's two fifths at this
/// scale, so a page lays out in it as it does at the full size (at the Large Menu size, whose card is wider than two
/// fifths, in less room).
pub const COMPACT_DENSITY: f32 = 0.625;
/// The built-in themes, first in the themes' list: a place past them is a mod's theme.
pub const BUILTIN_THEMES: i32 = 3;

/// The root a node is under (its topmost ancestor, it if it has none), while it is in a tree; `None` for a node not
/// in one (created, not inserted yet).
fn top_of(doc: &ModDoc, id: u32) -> Option<u32> {
    let mut at = id;
    for _ in 0..crate::caps::DEPTH {
        let n = doc.nodes.get(&at)?;
        if n.parent == 0 {
            return (at != id || doc.roots.contains(&at)).then_some(at);
        }
        at = n.parent;
    }
    None
}

/// The topmost ancestor of a node (it if it has none).
fn topmost(doc: &ModDoc, id: u32) -> u32 {
    let mut at = id;
    for _ in 0..crate::caps::DEPTH {
        match doc.nodes.get(&at) {
            Some(n) if n.parent != 0 => at = n.parent,
            _ => break,
        }
    }
    at
}

/// Whether a control asks for the focus as it shows (`autoFocus`); a List too, as the window's first may be one: an
/// autoFocus table drawn a flush after the window opened.
fn asks_focus(h: &Hit) -> bool {
    h.props.auto_focus && !h.props.disabled && (h.kind.focusable() || h.kind == Kind::List)
}

/// The control of `hits` that a page's focus starts at: its first past a tab strip, its title and Back.
fn first_of(hits: &[Hit]) -> Option<Key> {
    let takes = |h: &&Hit| h.kind.focusable() && !h.props.disabled && h.kind != Kind::Tabs && !h.props.banner;
    let first = hits
        .iter()
        .find(|h| takes(h) && !h.is_heading())
        .or_else(|| hits.iter().find(|h| takes(h) && !h.is_search()))
        .or_else(|| hits.iter().find(takes));
    first.map(|h| (h.serial, h.id))
}

/// The passes over the roots in one frame, at most: down through the slots ([`Core::out_of`]'s four) and up again.
const PASSES: usize = 8;

/// Roots no longer shown kept laid out to be shown again ([`Core`]'s `parked`), at most.
const PARKED_ROOTS: usize = 16;
/// The way back from a mod's theme that cannot be read: this key in the Insert menu (F10), or the compact key or button
/// pressed [`WAY_BACK_PRESSES`] times within [`WAY_BACK_SECONDS`].
const WAY_BACK_KEY: u16 = 0x79;
const WAY_BACK_PRESSES: usize = 5;
const WAY_BACK_SECONDS: f64 = 3.0;
/// How long a pad Keybind listens with nothing pressed before it stops, ns: a controller's way out, since every one of
/// its buttons is one to take.
const PAD_LISTEN_NS: i64 = 5_000_000_000;

/// How long the hosted page's density eases, seconds (the menu's frame's transitions are the same).
pub const DENSITY_EASE: f32 = 0.18;

impl Dense {
    /// Where its page shows at `p` (0 to 1) on its way to `at`, pixels.
    fn rect_at(&self, at: [f32; 4], p: f32) -> [f32; 4] {
        std::array::from_fn(|i| self.from[i] + (at[i] - self.from[i]) * p)
    }

    /// How much larger than it is laid out its page shows at `p`.
    fn scale_at(&self, p: f32) -> f32 {
        self.ratio + (1.0 - self.ratio) * p
    }
}

/// The hosted page's density easing: from where and at which scale it was, over its new place's.
#[derive(Debug, Clone, Copy)]
struct Dense {
    /// When it began, on the clock.
    start: f64,
    /// The page's rect before, pixels: left, top, right, bottom.
    from: [f32; 4],
    /// The page's density before over its density now.
    ratio: f32,
}

/// Where a slot's fillers go: its painted box and what of it shows (pixels), and the Scrolls it is in.
#[derive(Debug, Clone, Default, PartialEq)]
struct SlotAt {
    rect: [f32; 4],
    visible: [f32; 4],
    scrollers: Scrollers,
    /// It is in an `inert` Box: so are its fillers.
    inert: bool,
}

/// A `page`'s place, kept while the game runs: where its Scroll was, and the control focused last in it.
#[derive(Debug, Default)]
struct PagePlace {
    scroll: f32,
    /// A slot filler's: where the Scrolls round its slots were ([`Core::scrolls_round`]), the ones that move while the
    /// page is as tall as its rows (a mod's page in the Mods tab, in the menu's).
    around: Vec<f32>,
    focus: Option<Arc<str>>,
}

/// A `page`: its mod's serial and its name.
type PageKey = (u32, Arc<str>);

/// A page of a root: the root and the page's name.
type RootPage = (Key, Arc<str>);

/// A root that turned to a page it was at before, and where the Scrolls that page is in were then.
#[derive(Debug)]
struct Turn {
    page: RootPage,
    to: Vec<(Key, f32)>,
    /// The page's own Scroll, not the ones round the slot its root fills.
    own: bool,
}

/// How long a page come back to waits for content that stopped growing, on the clock.
const HOLD: f64 = 1.0;

/// A Scroll on its way back to where a page was.
#[derive(Debug)]
struct Back {
    /// The page it was there for (its root, its name), and whether this is that page's own Scroll ([`Turn::own`]).
    page: RootPage,
    own: bool,
    sc: Key,
    to: f32,
    /// Where it was put last: elsewhere, something else moved it.
    at: f32,
    /// The furthest its content let it go so far.
    most: f32,
}

/// The Scrolls of the page come back to that cannot reach their places yet, its content still growing (a Section's
/// ease, a height its script tells late, rows that load): put as near as they go in each frame painted, until they are
/// there, their page shows no more ([`Core::awaits`]), something else moves them ([`Core::moved_on`]) or nothing has
/// grown for [`HOLD`].
#[derive(Debug, Default)]
struct Held {
    /// The slot filler's page the focus went back into (its root, its name): the wait lasts while it stays in it.
    page: Option<RootPage>,
    focus: Option<Key>,
    /// Its focus key: a list drawn anew has the same row under another id.
    focus_key: Option<Arc<str>>,
    back: Vec<Back>,
    grown: f64,
}

#[derive(Debug)]
struct Root {
    surface: Option<Surface>,
    /// Its taffy tree, kept between layouts.
    tree: layout::RootTree,
    layout: RootLayout,
    painted: Painted,
    /// Where its top-left is, virtual px of the screen.
    at: [f32; 2],
    /// Its density: its own virtual px are this many of the screen's (its layout's sizes, its styles' lengths).
    density: f32,
    dirty: bool,
    /// Painted again this tick, not laid out (an animation steps).
    repaint: bool,
    /// The glyphs that found no room in its last paint, each once: its lists lack them until it is painted again with
    /// room ([`Atlas::finish_frame`]'s `short`).
    short: Vec<Miss>,
    shown: bool,
    /// A window laid out with its title bar, and with room for its pop-out box (`titleBar` not false, `popOut` true), as
    /// it was last painted: what a click is tested against until its new props are laid out and painted.
    titled: bool,
    poppable: bool,
    /// A slot filler's: the width it was last laid out to (its slot's), which a slot only moved or scrolled keeps.
    laid_width: Option<f32>,
    /// A slot filler's: its pages as last painted ([`Core::turn_filler`]).
    pages: Vec<Arc<str>>,
}

impl Default for Root {
    fn default() -> Self {
        Self {
            surface: None,
            tree: layout::RootTree::default(),
            layout: RootLayout::default(),
            painted: Painted::default(),
            at: [0.0; 2],
            density: 1.0,
            dirty: false,
            repaint: false,
            short: Vec::new(),
            shown: false,
            titled: true,
            poppable: true,
            laid_width: None,
            pages: Vec::new(),
        }
    }
}

impl Root {
    /// Its size, virtual px of the screen.
    fn size(&self) -> [f32; 2] {
        self.layout.size.map(|v| v * self.density)
    }

    /// Its box at `s` pixels a virtual px of the screen: left, top, right, bottom.
    fn frame(&self, s: f32) -> [f32; 4] {
        let [w, h] = self.size();
        [self.at[0] * s, self.at[1] * s, (self.at[0] + w) * s, (self.at[1] + h) * s]
    }
}

/// A root gone that plays its exit: its last list, faded, moved and scaled as the exit says, until it ends.
#[derive(Debug)]
struct Ghost {
    key: Key,
    /// A HUD root's (else a window's): drawn after the HUD roots, else after the windows.
    hud: bool,
    list: DrawList,
    /// Its box as painted, pixels.
    rect: [f32; 4],
    /// Its layout, for `mod test`'s look.
    layout: RootLayout,
    start: f64,
    exit: Motion,
    /// What the exit does now.
    now: Group,
    /// The images its list draws, held until it ends.
    images: Vec<u32>,
}

#[derive(Debug)]
struct Img {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
    uploaded: bool,
    users: u32,
}

/// The UI, synchronous.
pub struct Core {
    theme: Theme,
    fonts: Fonts,
    atlas: Atlas,
    pause_footer: Footer,
    pause_selections: Vec<pause_input::Selection>,
    texts: TextCache,
    canvases: CanvasCache,
    mods: BTreeMap<u32, ModDoc>,
    roots: HashMap<Key, Root>,
    /// Windows front last.
    z: Vec<Key>,
    window_focus: Option<Key>,
    focus: Option<Key>,
    /// The page control to return to when a floating window gives the game back its input.
    pause_return_focus: Option<Key>,
    ring: bool,
    hover: Option<Key>,
    /// The List's row under the pointer (the List, its row).
    hover_row: Option<(Key, u32)>,
    /// The tab title under the pointer, when `hover` is a Tabs.
    hover_tab: Option<usize>,
    hover_part: Option<paint::FieldPart>,
    /// Where the pointer is this tick (target px).
    pointer_at: [f32; 2],
    /// This present's seconds (a touchpad's speed is its delta over them).
    last_dt: f32,
    /// A Tabs switched to a tab by the player (its key and the tab): its panel's first control takes the focus once
    /// the panel shows it, unless the player moves the focus first.
    tab_focus: Option<(Key, u32)>,
    /// The controls the focus left as the slot each is in was hidden, the newest last, one for each root: come back to,
    /// its page has the focus there again ([`Core::remembered`]).
    hidden_focus: Vec<Key>,
    /// The window whose focus is chosen once this frame is whole: the fillers of a slot it shows anew come in the next
    /// pass ([`Core::refocus`]).
    focus_waits: Option<Key>,
    /// How much of the hosted page's bottom the hint bar takes now (pixels), easing to its height or to none.
    bar_in: f32,
    /// The row the focus lights (keys and pad mode), as last painted: its mod's serial and id.
    lit_row: Option<Key>,
    /// The control lit ([`Self::lit_focus`]) as its look last followed it ([`Self::relight`]).
    lit: Option<Key>,
    /// The `focusEnter` row the player entered with Confirm, the focus in it; `None` while the focus is on no such row or
    /// on one as a whole.
    entered: Option<Key>,
    /// Where on a Slider's thumb the drag grabbed it (target px from its centre).
    slider_grab: f32,
    /// Where it eases to.
    bar_to: f32,
    /// The Canvas with `onPointer` the pointer is over: told "move" as the pointer moves over it, "leave" as it goes.
    canvas_over: Option<Key>,
    press: Option<Key>,
    /// The List with `clickSelectsFirst` the held click went down on, and the row it may press: the selected row the
    /// button went down on, none when it went down off it (another row, or no row). Its release presses that row only
    /// if it is still the selected one. Cleared as the left button goes down.
    list_chose: Option<(Key, Option<u32>)>,
    /// Briefly show the pressed style when a pause page's button is confirmed by keys or a pad.
    pause_confirm: Option<(Key, f32)>,
    editor: Option<(Key, Editor, Arc<str>)>,
    widgets: Widgets,
    events: Vec<Event>,
    /// Events dropped past the cap.
    pub dropped: u64,
    images: BTreeMap<u32, Img>,
    image_drops: Vec<u32>,
    /// A shown root went with its mod ([`Msg::Gone`]) since the last tick: a frame without it is owed.
    roots_gone: bool,
    size: [u32; 2],
    scale: f32,
    screen: [f32; 2],
    serial: u64,
    hud_hidden: bool,
    /// A page was hosted in this tick (the host opened it by a key or a button): the pointer's place this tick is no
    /// move of the player's (the host may show it elsewhere as the menu opens), so the keys' look stays.
    hosted_now: bool,
    /// A window mounted with the focus since the last input, by no click: its focus shows at once.
    opened_now: bool,
    /// The presents since the mouse's last press or release.
    clicked_at: f64,
    /// The controller's glyphs this tick's prompts show and are laid out for (`Input::glyphs`).
    glyphs: u32,
    /// The previous and next tab keys' names the keys' prompts show ("Q R" on a US keyboard: [`tab_keys`]).
    tab_keys: String,
    /// The places `tab_keys` was named from (`Input::places`' last two), so it is named again only when they change.
    tab_places: [u16; 2],
    /// The corresponding glyphs for roots outside Insert.
    gameplay_glyphs: u32,
    /// The game's icons of the controls the `gameIcon` ButtonPrompts show and are laid out for (`Input::prompt_icons`).
    prompt_icons: Option<Arc<crate::input::PromptIcons>>,
    last: Input,
    caret_t: f32,
    out: Output,
    /// A field's selection copied or cut, for the next output.
    copied: Option<Arc<str>>,
    /// The hosted page's asks for the next output, once: [`out::BACK`], [`out::CLOSE`].
    host_asks: u32,
    cascade: u32,
    /// A window let go by its grip this tick, and its place when it was taken ([`Grip::before`]): its onResize once it
    /// is laid out.
    resize_settle: Option<(Key, Option<Place>, [f32; 2])>,
    /// The windows (and the hosted page) that asked for the focus as they opened, and whether each took the window's
    /// focus already: one painted with no control yet (a page still loading) keeps its ask until a control shows.
    want_focus: Vec<(Key, bool)>,
    /// The World roots' places.
    world: HashMap<Key, WorldPlace>,
    /// The maps and their roots' and anchors' places ([`Msg::Map`]).
    map: Arc<crate::map::MapFrame>,
    /// The built-in map cursor's reticle moved, came or went: a frame is owed.
    map_cursor_moved: bool,
    /// What the pointer did over the pause map this tick for the built-in cursor, for the next output.
    map_feed: Option<crate::map::CursorFeed>,
    /// The player's places for HUD roots: (region, hidden).
    hud_places: HashMap<Key, (Option<u8>, bool)>,
    /// The root the renderer hosts now, and its rect (virtual px: x, y, width, height).
    hosted: Option<(Key, [f32; 4])>,
    /// The host's banner (target px), where the hosted page's top Tabs' titles go.
    hosted_bar: Option<[f32; 4]>,
    /// The host's banner action's place (`Host::action`), while it hosts a page.
    hosted_action: Option<[f32; 4]>,
    /// The hosted page draws its own card under the banner action this tick.
    banner_dialog: bool,
    hosted_alpha: f32,
    pause_body: Option<PauseBody>,
    pause_coverage: std::cell::RefCell<Option<pause_input::Coverage>>,
    /// The hosted page's density (`Host::density`).
    hosted_density: f32,
    /// Its density easing.
    dense: Option<Dense>,
    /// Its density changed: the focused control is kept in view once it is laid out anew.
    dense_reveal: bool,
    /// How many times the player asked for the compact menu, or the full one ([`navb::COMPACT`]).
    compacts: u32,
    /// The last present's input was the controller's (a `"grab"` hint is its Y).
    pad: bool,
    /// The controllers' inputs held in the last present ([`Input::pad`]): those held as a pad Keybind starts listening.
    pad_held: u32,
    /// A pad Keybind listening: the inputs pressed since it began (its chord so far), and those held as it began,
    /// each left out until let go ([`Core::listen_pad`]).
    chord: [u32; 2],
    /// Since when (the host's clock, ns) a pad Keybind has listened with nothing pressed: [`PAD_LISTEN_NS`] of it
    /// stops it.
    chord_quiet_since: Option<i64>,
    /// The themes there are and the player's place in them.
    themes: Arc<[Theme]>,
    chosen: i32,
    language: String,
    /// How many times the player asked for Modern dark back ([`WAY_BACK_KEY`]).
    theme_resets: u32,
    /// When the compact key or button was last pressed, on the clock, while a mod's theme shows.
    way_back: Vec<f64>,
    /// Each slot node's place, as its owner last painted it.
    slot_at: HashMap<Key, SlotAt>,
    /// Each slot node's fillers' size, virtual px (what it measures).
    slot_size: HashMap<Key, [f32; 2]>,
    /// Each filler root's slot this tick.
    filler_of: HashMap<Key, Key>,
    /// Each filled slot's `epoch` as last seen.
    slot_epochs: HashMap<Key, u32>,
    /// Each `page`'s place.
    pages: HashMap<PageKey, PagePlace>,
    /// The `page` each Scroll shows.
    page_in: HashMap<Key, PageKey>,
    /// The roots that turned to a page they were at before, in this tick's paint ([`Core::settle_pages`]).
    turned: Vec<Turn>,
    held: Option<Held>,
    /// The window whose focus was lit last.
    lit_in: Option<Key>,
    /// Laid out and painted once more this tick: a slot came or went, or a Scroll turned to another page.
    again: bool,
    /// The control under the pointer, its row's included (its help is shown: [`Output::help`]).
    help_over: Option<Key>,
    /// The last control reported to `onHelp`, with the pause visit that owns its clear notification.
    helped: Option<(Key, Option<u64>)>,
    /// Its label and help as they were told: told again when they change while the player stays at it.
    helped_texts: (String, String),
    /// The Boxes that came to ask (`onHelp`) since the last tell: told what shows now though it did not change.
    help_new: Vec<Key>,
    /// The Boxes a change of the help had no room for in the event queue: told what their root shows once there is.
    /// Each with the pause visit of the help its root showed when it was owed: a clear belongs to that visit, as the
    /// clear told at once does.
    help_owed: Vec<(Key, Option<u64>)>,
    /// The Scrolls and Lists that follow their end the player scrolled away from it.
    unfollowed: std::collections::HashSet<Key>,
    /// Each Scroll's `selected` child last scrolled into view.
    revealed: HashMap<Key, u32>,
    /// Layouts and paints done (the metrics).
    pub work: Work,
    /// Roots whose nodes' states moved, to be restyled ([`Self::restyle_pending`]).
    restyle: HashSet<Key>,
    /// Roots no longer shown whose nodes are still there (a window closed), kept to be shown again
    /// ([`Self::mark_dirty`]), oldest first in `parked_order`.
    parked: HashMap<Key, Root>,
    parked_order: Vec<Key>,
    /// The roots a node moved out of since the last tick ([`Self::note_change`]): none of them is parked at it.
    left: Vec<Key>,
    /// The animations' clock: the presents' seconds added up.
    clock: f64,
    /// The present clock, ms (`Input::now_ns`): what a style's drift moves by.
    clock_ms: f64,
    /// The nodes with a transition or an enter, by key.
    anims: HashMap<Key, NodeAnim>,
    /// The roots with some of those.
    moving: HashSet<Key>,
    /// The roots animating now, and whether a size of theirs is (laid out again each tick, else painted again).
    animating: HashMap<Key, bool>,
    /// The roots gone that play their exits.
    ghosts: Vec<Ghost>,
    /// The roots mounted `for` seconds: when each goes, on the clock.
    lifetimes: HashMap<Key, f64>,
    /// The roots whose time ran out, their exit playing, until their mod unmounts them.
    expired: HashSet<Key>,
    /// The windows the player popped out (asked of the host while mounted, until popped back in or their mod goes),
    /// each with its place in the game's picture to come back to.
    pop_want: HashMap<Key, [f32; 2]>,
    /// Those the host shows popped out now (`Input::popouts`), each at its system window's scale.
    popped: HashMap<Key, f32>,
    /// Those of them whose system window the player resized: laid out at that size, and asked it back.
    pop_sized: HashMap<Key, PopSized>,
    /// The popped-out window the pointer is in this tick (`Input::pointer_in`): its pixels are the pointer's.
    pointer_in: Option<Key>,
    /// The pointer is in a system window that is no popped-out window of ours this tick (one just brought back): its
    /// buttons and wheel are dropped, its points being that window's pixels.
    stray_pointer: bool,
    /// The system's focus is in a system window that is no popped-out window of ours this tick (one just brought
    /// back): its keys, typed text and Back are dropped, as that window's own (Back there was a pop-in, not a close).
    stray_focus: bool,
    /// The host can pop windows out ([`flag::POPOUTS`]): each window's title bar has its box.
    can_pop: bool,
}

/// What a tick did, for the metrics and the tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    /// Roots laid out.
    pub layouts: u64,
    /// Roots painted.
    pub paints: u64,
    /// Frames made.
    pub frames: u64,
    /// Ticks that changed nothing.
    pub idle: u64,
    /// Roots whose state moved (hover, focus, press) given their new styles in place, painted again, not laid out.
    pub restyles: u64,
}

/// How long after a click a window opens by it, seconds: the press's event, the mod's render and its commit.
const CLICK_OPENS: f64 = 0.25;

/// The state bits a mod's nodes are laid out and painted in now (hover, focus, press, a Keybind listening, the keys'
/// mode): `of(id)`, without the node's own (disabled, selected) and those inherited from a control it is in.
#[derive(Debug, Clone, Copy)]
struct NodeStates {
    serial: u32,
    hover: Option<Key>,
    focus: Option<Key>,
    press: Option<Key>,
    listening: Option<Key>,
    /// The List's item the focus is on (its selected one, the List having the focus) and the one under the pointer.
    focus_item: Option<Key>,
    hover_item: Option<Key>,
    keys: u8,
}

impl NodeStates {
    fn of(&self, id: u32) -> u8 {
        let key = (self.serial, id);
        let mut s = self.keys;
        if self.hover == Some(key) || self.hover_item == Some(key) {
            s |= state::HOVER;
        }
        if self.focus == Some(key) || self.focus_item == Some(key) {
            s |= state::FOCUS;
        }
        if self.press == Some(key) {
            s |= state::PRESS;
        }
        // (a Keybind waiting for its key is selected: its look says so)
        if self.listening == Some(key) {
            s |= state::SELECTED;
        }
        s
    }
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

/// The virtual screen for a target of `w` x `h` px: px per virtual px, and its size (1080 high, wider on wide
/// screens; 1920 wide, taller on narrow ones), as the old UI's `screen_for`.
#[must_use]
pub fn screen_for(w: u32, h: u32) -> (f32, [f32; 2]) {
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = screen_scale(w, h);
    (scale, [w / scale, h / scale])
}

/// Target pixels per virtual pixel, for the screen and its hosted menu banner.
pub(crate) fn screen_scale(w: f32, h: f32) -> f32 {
    if w / h >= 16.0 / 9.0 { h / 1080.0 } else { w / 1920.0 }
}

/// The picture the UI was last laid out for, pixels (width in the high half, height in the low; 0: none yet): what
/// `longshot/ui`'s `screen()` reads on the main thread ([`picture`]).
static PICTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The picture the UI was last laid out for, `[width, height]` in pixels; `None` before the first present.
#[must_use]
pub fn picture() -> Option<[u32; 2]> {
    let v = PICTURE.load(std::sync::atomic::Ordering::Relaxed);
    #[allow(clippy::cast_possible_truncation, reason = "the two halves")]
    let (w, h) = ((v >> 32) as u32, v as u32);
    (w > 0 && h > 0).then_some([w, h])
}

/// The keys at a US keyboard's W, A, S, D, Q and R places on the Keyboard layout's keyboard (`places`, 0: that letter).
fn placed(places: [u16; 6]) -> [u16; 6] {
    const US: [u16; 6] = [0x57, 0x41, 0x53, 0x44, 0x51, 0x52];
    std::array::from_fn(|i| if places[i] == 0 { US[i] } else { places[i] })
}

/// The previous and next tab keys' names, as the keys' prompts and a hosted page's banner show them: the keys at a US
/// keyboard's Q and R places on the Keyboard layout's keyboard ([`placed`]), "A R" on AZERTY.
fn tab_keys(places: [u16; 6]) -> String {
    let [.., prev, next] = placed(places);
    let name = |vk: u16, us: &str| crate::widgets::key_name(vk).unwrap_or_else(|| us.to_owned());
    format!("{} {}", name(prev, "Q"), name(next, "R"))
}

/// A focused control's name for a host's status: its `label`, else a Tabs' shown title, else its `focusKey`.
fn focus_name(p: &crate::ops::NodeProps) -> Option<Arc<str>> {
    p.label
        .clone()
        .or_else(|| p.selected_index.and_then(|i| p.options.get(usize::try_from(i).ok()?).cloned()))
        .or_else(|| p.focus_key.clone())
}

/// The way a navigation's bits move the focus, if they do.
fn nav_dir(nav: u32) -> Option<Dir> {
    if nav & navb::UP != 0 {
        Some(Dir::Up)
    } else if nav & navb::DOWN != 0 {
        Some(Dir::Down)
    } else if nav & navb::LEFT != 0 {
        Some(Dir::Left)
    } else if nav & navb::RIGHT != 0 {
        Some(Dir::Right)
    } else {
        None
    }
}

/// A laid-out node's values that animate, as its style gives them.
fn look_of(l: &crate::layout::Laid) -> Look {
    let v = &l.computed.visual;
    let size = l.computed.layout.size;
    let mut k = Look::default();
    k.0[prop::OPACITY][0] = v.opacity;
    k.0[prop::BACKGROUND] = v.background;
    k.0[prop::COLOR] = l.inh.color;
    k.0[prop::BORDER_COLOR] = v.border_color;
    k.0[prop::TRANSLATE] = [v.translate[0], v.translate[1], 0.0, 0.0];
    k.0[prop::SCALE][0] = v.scale;
    k.0[prop::ROTATE][0] = v.rotate;
    k.0[prop::SIZE] =
        [size.width.into_option().unwrap_or(f32::NAN), size.height.into_option().unwrap_or(f32::NAN), 0.0, 0.0];
    k
}

/// The atlas pages a painted root draws from: its list's, and its titles' drawn in the host's banner (`bar`).
fn pages_of(p: &Painted) -> impl Iterator<Item = u32> + '_ {
    p.list.textures.iter().chain(&p.bar.textures).filter_map(|t| match t {
        Texture::Page(id) => Some(*id),
        _ => None,
    })
}

/// The atlas pages held by exits, whose lists cannot be painted again.
fn exit_pages(ghosts: &[Ghost]) -> impl Iterator<Item = u32> + Clone + '_ {
    ghosts.iter().flat_map(|g| &g.list.textures).filter_map(|t| match t {
        Texture::Page(id) => Some(*id),
        _ => None,
    })
}

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[2] && p[1] >= r[1] && p[1] < r[3]
}

/// The Boxes a change of the help had no room for (`owed`), each told what its root shows now: `now`'s label and help
/// in the root of the control shown, with its visit; nothing elsewhere, with the visit the Box was owed under (a pause
/// page's clear is dropped with its visit, as one told at once is). One `told` this frame, gone or no longer asking is
/// let go; the ones the queue still has no room for are given back.
fn tell_owed(
    mods: &BTreeMap<u32, ModDoc>,
    events: &mut Vec<Event>,
    owed: Vec<(Key, Option<u64>)>,
    now: Option<(Key, Option<u64>)>,
    (label, help): (&str, &str),
    told: &[Key],
) -> Vec<(Key, Option<u64>)> {
    let mut left: Vec<(Key, Option<u64>)> = Vec::new();
    for (k, owed_visit) in owed {
        if told.contains(&k) || left.iter().any(|(l, _)| *l == k) {
            continue;
        }
        let Some(d) = mods.get(&k.0) else { continue };
        if !d.nodes.get(&k.1).is_some_and(|n| n.props.want & want::HELP != 0) {
            continue;
        }
        if events.len() >= crate::caps::EVENTS {
            left.push((k, owed_visit));
            continue;
        }
        let shows = now.filter(|(w, _)| w.0 == k.0 && d.root_of(w.1) == d.root_of(k.1));
        let ((label, help), pause_visit) = shows.map_or((("", ""), owed_visit), |(_, visit)| ((label, help), visit));
        let payload = Payload::Help(label.to_owned(), help.to_owned());
        events.push(Event { mod_serial: k.0, node: k.1, kind: Ev::Help, payload, pause_visit });
    }
    left
}

impl Core {
    /// An empty UI, the Modern dark theme, the bundled fonts.
    #[must_use]
    pub fn new() -> Self {
        Self {
            theme: Theme::default(),
            fonts: Fonts::new(),
            atlas: Atlas::new(),
            pause_footer: Footer::default(),
            pause_selections: Vec::new(),
            texts: TextCache::new(),
            canvases: CanvasCache::new(),
            mods: BTreeMap::new(),
            roots: HashMap::new(),
            z: Vec::new(),
            window_focus: None,
            focus: None,
            pause_return_focus: None,
            // (the keys' mode until the pointer moves: the menu opens by a key or a button, its hints showing)
            ring: true,
            hover: None,
            hover_row: None,
            hover_tab: None,
            hover_part: None,
            pointer_at: [0.0; 2],
            last_dt: 0.0,
            tab_focus: None,
            hidden_focus: Vec::new(),
            focus_waits: None,
            bar_in: 0.0,
            lit_row: None,
            lit: None,
            entered: None,
            slider_grab: 0.0,
            bar_to: 0.0,
            canvas_over: None,
            press: None,
            list_chose: None,
            pause_confirm: None,
            editor: None,
            widgets: Widgets::default(),
            events: Vec::new(),
            dropped: 0,
            images: BTreeMap::new(),
            image_drops: Vec::new(),
            roots_gone: false,
            size: [0, 0],
            scale: 1.0,
            screen: [1920.0, 1080.0],
            serial: 0,
            hud_hidden: false,
            hosted_now: false,
            opened_now: false,
            clicked_at: f64::NEG_INFINITY,
            glyphs: 0,
            tab_keys: tab_keys([0; 6]),
            tab_places: [0; 2],
            gameplay_glyphs: 0,
            prompt_icons: None,
            last: Input::default(),
            caret_t: 0.0,
            out: Output::default(),
            copied: None,
            host_asks: 0,
            cascade: 0,
            resize_settle: None,
            want_focus: Vec::new(),
            world: HashMap::new(),
            map: Arc::default(),
            map_feed: None,
            map_cursor_moved: false,
            hud_places: HashMap::new(),
            hosted: None,
            hosted_bar: None,
            hosted_action: None,
            banner_dialog: false,
            hosted_alpha: 1.0,
            pause_body: None,
            pause_coverage: std::cell::RefCell::default(),
            hosted_density: 1.0,
            dense: None,
            dense_reveal: false,
            compacts: 0,
            pad: false,
            pad_held: 0,
            chord: [0; 2],
            chord_quiet_since: None,
            themes: Theme::built_in().into(),
            chosen: 0,
            language: String::new(),
            theme_resets: 0,
            way_back: Vec::new(),
            slot_at: HashMap::new(),
            slot_size: HashMap::new(),
            filler_of: HashMap::new(),
            slot_epochs: HashMap::new(),
            pages: HashMap::new(),
            page_in: HashMap::new(),
            turned: Vec::new(),
            held: None,
            lit_in: None,
            again: false,
            help_over: None,
            helped: None,
            helped_texts: (String::new(), String::new()),
            help_new: Vec::new(),
            help_owed: Vec::new(),
            unfollowed: std::collections::HashSet::new(),
            revealed: HashMap::new(),
            work: Work::default(),
            restyle: HashSet::new(),
            parked: HashMap::new(),
            parked_order: Vec::new(),
            left: Vec::new(),
            clock: 0.0,
            clock_ms: 0.0,
            anims: HashMap::new(),
            moving: HashSet::new(),
            animating: HashMap::new(),
            ghosts: Vec::new(),
            lifetimes: HashMap::new(),
            expired: HashSet::new(),
            pop_want: HashMap::new(),
            popped: HashMap::new(),
            pop_sized: HashMap::new(),
            pointer_in: None,
            stray_pointer: false,
            stray_focus: false,
            can_pop: false,
        }
    }

    /// The fonts (the metrics add the system's).
    pub fn fonts(&mut self) -> &mut Fonts {
        &mut self.fonts
    }

    /// The atlas (the metrics read its size).
    #[must_use]
    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    /// The row the focus lights now (the keys' and the pad's mode; none with the pointer or without a row).
    #[must_use]
    pub fn lit_row(&self) -> Option<Key> {
        let f = self.lit_focus()?;
        if !self.ring {
            return None;
        }
        self.lit_row.filter(|r| r.0 == f.0)
    }

    /// The hints the host's controller bar shows from the page now (`hints`, the focus's nearest), as of the last tick.
    #[must_use]
    pub fn hints(&self) -> Option<Arc<[crate::ops::Hint]>> {
        self.out.hints.clone()
    }

    /// What the UI asks of the renderer, as of the last tick (a copy, Back and close asked once: taken here).
    pub fn output(&mut self) -> Output {
        let mut o = self.out.clone();
        o.copy = self.out.copy.take();
        o.map_cursor = self.out.map_cursor.take();
        o.pause_actions = std::mem::take(&mut self.out.pause_actions);
        o.pause_navigation = self.out.pause_navigation.take();
        o.pause_cancelled = self.out.pause_cancelled.take();
        self.out.flags &= !(out::BACK | out::CLOSE);
        o
    }

    /// The events posted since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn input_visit(&self, key: Key) -> Option<u64> {
        self.pause_body.and_then(|body| body.input_page).filter(|_| self.in_pause_body(key))
    }

    fn post(&mut self, mod_serial: u32, node: u32, kind: Ev, payload: Payload) {
        if self.events.len() >= crate::caps::EVENTS {
            self.dropped += 1;
            return;
        }
        // A retained list needs the release to clear its grip even after a tab change.
        // Pickups and moves stay visit-bound. The API still checks the grant for every grab.
        let release = kind == Ev::Grab && matches!(payload, Payload::Number(-1.0));
        let pause_visit = if kind.for_retained_tree() || release { None } else { self.input_visit((mod_serial, node)) };
        self.events.push(Event { mod_serial, node, kind, payload, pause_visit });
    }

    fn props_want(&self, k: Key, w: u32) -> bool {
        self.mods.get(&k.0).and_then(|m| m.nodes.get(&k.1)).is_some_and(|n| n.props.want & w != 0)
    }

    // A batch can disable or remove a control before input runs against the last painted hits.
    fn node_enabled(&self, k: Key) -> bool {
        self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).is_some_and(|n| !n.props.disabled)
    }

    fn hit_enabled(&self, w: Key, h: &Hit) -> bool {
        !h.props.disabled && (self.pause_clip(w).is_none() || self.node_enabled((h.serial, h.id)))
    }

    fn post_if(&mut self, k: Key, w: u32, kind: Ev, payload: Payload) {
        if self.props_want(k, w) {
            self.post(k.0, k.1, kind, payload);
        }
    }

    /// The keys' and the pad's mode (`ring`) or the pointer's: every root repainted, the focus's root and those whose
    /// styles have a `keys` block laid out again (their look is the mode's).
    fn set_ring(&mut self, ring: bool) {
        if ring == self.ring {
            return;
        }
        self.ring = ring;
        for r in self.roots.values_mut() {
            r.repaint = true;
        }
        if let Some(f) = self.focus {
            self.restyle_root_of(f); // (its style's focus block)
        }
        if let Some((k, _)) = self.hover_row {
            self.restyle_root_of(k); // (its row's hover block)
        }
        let keyed: Vec<Key> = self
            .roots
            .keys()
            .filter(|k| self.mods.get(&k.0).is_some_and(|m| m.styles.uses(state::KEYS)))
            .copied()
            .collect();
        self.restyle.extend(keyed);
    }

    /// The Keybind waiting for a key (none: none): its look and the one before's laid out again.
    fn set_listening(&mut self, k: Option<Key>) {
        for was in [self.widgets.listening, k].into_iter().flatten() {
            self.restyle_root_of(was);
        }
        self.widgets.listening = k;
        // (a pad Keybind's chord starts empty; the inputs held now, the A that started it, wait to be let go)
        self.chord = [0, self.pad_held];
        self.chord_quiet_since = None;
    }

    fn dirty_root_of(&mut self, k: Key) {
        if let Some(m) = self.mods.get_mut(&k.0) {
            m.touch(k.1);
        }
    }

    /// `k`'s root painted again, not laid out: what moved changes no size (a Scroll's offset, an open dropdown's list
    /// and its cursor), so its layout stands. A root not shown yet is laid out as [`Self::dirty_root_of`] does.
    fn repaint_root_of(&mut self, k: Key) {
        let Some(m) = self.mods.get(&k.0) else { return };
        let root = m.root_of(k.1);
        match self.roots.get_mut(&(k.0, root)) {
            Some(r) if r.shown => r.repaint = true,
            _ => self.dirty_root_of(k),
        }
    }

    /// List `k`'s item `row`'s node, when it is rendered.
    fn list_item(&self, k: Key, row: u32) -> Option<Key> {
        let n = self.mods.get(&k.0)?.nodes.get(&k.1).filter(|n| n.kind == Kind::List)?;
        let at = usize::try_from(row.checked_sub(n.props.first)?).ok()?;
        n.children.get(at).map(|c| (k.0, *c))
    }

    /// List hit `h`'s row at `p`, target px.
    fn list_row_at(&self, h: &Hit, p: [f32; 2]) -> Option<u32> {
        self.list_item_at(h, p).filter(|r| !h.props.headings.contains(r))
    }

    /// Whether List `h` has one of its `headings` at `p`.
    fn list_heading_at(&self, h: &Hit, p: [f32; 2]) -> bool {
        self.list_item_at(h, p).is_some_and(|r| h.props.headings.contains(&r))
    }

    /// The item of List `h` at `p`, a heading too.
    fn list_item_at(&self, h: &Hit, p: [f32; 2]) -> Option<u32> {
        let y = (p[1] - h.inside[1]) / h.scale + self.scroll_now((h.serial, h.id));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (h.props.item_size > 0.0 && y >= 0.0)
            .then(|| (y / h.props.item_size).floor() as u32)
            .filter(|r| *r < h.props.count)
    }

    /// The states mod `serial`'s nodes are in now.
    fn node_states(&self, serial: u32) -> NodeStates {
        // (the focus's look is the keys' and the pad's, and a field's typed into: a click's is the pointer's)
        let editing = self.editor.as_ref().map(|e| e.0);
        let focus = self.lit_focus().filter(|f| self.ring || editing == Some(*f));
        NodeStates {
            serial,
            hover: self.hover,
            focus,
            focus_item: focus.and_then(|k| {
                let p = &self.mods.get(&k.0)?.nodes.get(&k.1).filter(|n| n.kind == Kind::List)?.props;
                self.list_item(k, self.widgets.selected_of(k, p)?)
            }),
            hover_item: self.hover_row.filter(|_| !self.ring).and_then(|(k, row)| self.list_item(k, row)),
            press: self.press.or_else(|| self.pause_confirm.map(|(key, _)| key)),
            listening: self.widgets.listening,
            keys: if self.ring { state::KEYS } else { 0 },
        }
    }

    /// `k`'s root given its nodes' styles in their states now: in place when no size changes, else laid out again
    /// (the next [`Self::mark_dirty`] does it, [`Self::restyle_in_place`]).
    fn restyle_root_of(&mut self, k: Key) {
        if let Some(m) = self.mods.get(&k.0) {
            let root = m.root_of(k.1);
            self.restyle.insert((k.0, root));
        }
    }

    /// The roots whose state moved restyled in place, or marked to be laid out again where that is not enough.
    fn restyle_pending(&mut self) {
        if self.restyle.is_empty() {
            return;
        }
        let pending: Vec<Key> = self.restyle.drain().collect();
        for k in pending {
            let laid_anyway = self.mods.get(&k.0).is_none_or(|d| d.all_dirty || d.dirty.contains(&k.1))
                || self.roots.get(&k).is_none_or(|r| r.dirty || !r.shown);
            if laid_anyway {
                self.dirty_root_of(k);
            } else if self.restyle_in_place(k) {
                self.work.restyles += 1;
            } else {
                self.dirty_root_of(k);
            }
        }
    }

    /// Root `k`'s laid-out nodes given their styles in the states they are in now, when no layout changes with them:
    /// each node's taffy style and what its text is laid out by (all it inherits but its colour) are the same as laid
    /// out. Then it is painted again (its looks eased by [`Self::retarget`]) and true; false, nothing changed: it is to
    /// be laid out again.
    fn restyle_in_place(&mut self, k: Key) -> bool {
        let states = self.node_states(k.0);
        let Some(r) = self.roots.get(&k) else { return false };
        let Some(doc) = self.mods.get_mut(&k.0) else { return false };
        let nodes = &r.layout.nodes;
        if nodes.is_empty() {
            return false;
        }
        let builtin_root = self.chosen >= BUILTIN_THEMES && &*doc.id == "engine:startup";
        let mut new: Vec<(Rc<Computed>, Inherited, u8)> = Vec::with_capacity(nodes.len());
        let mut downs: Vec<u8> = Vec::with_capacity(nodes.len());
        for l in nodes {
            let (mut inh, up, outer_builtin) = if l.parent == usize::MAX {
                (Inherited::root(if builtin_root { Theme::builtin() } else { &self.theme }), 0, builtin_root)
            } else {
                let Some((_, p_inh, _)) = new.get(l.parent) else { return false };
                (*p_inh, downs[l.parent], nodes[l.parent].builtin)
            };
            if l.builtin && !outer_builtin {
                let root = Inherited::root(Theme::builtin());
                inh.color = root.color;
                inh.font_size = root.font_size;
            }
            let theme = if l.builtin { Theme::builtin() } else { &self.theme };
            let Some(n) = doc.nodes.get(&l.id) else { return false };
            let disabled = if n.props.disabled { state::DISABLED } else { 0 };
            let selected = if n.props.selected { state::SELECTED } else { 0 };
            let st = states.of(l.id) | disabled | selected | up;
            downs.push(if matches!(n.kind, Kind::Pressable | Kind::Choice | Kind::Slider | Kind::Keybind) {
                st
            } else {
                up
            });
            let ids = n.props.style.clone().unwrap_or_else(|| Arc::from([]));
            let c = doc.styles.resolve(&ids, st, theme);
            let mine = inh.child(&c);
            if !Rc::ptr_eq(&c, &l.computed) {
                let rtl = mine.direction == Direction::Rtl;
                let old_rtl = l.inh.direction == Direction::Rtl;
                let sizes = |c: &Computed| c.transition.is_some_and(|t| t.sizes());
                if layout::taffy_style(&c, rtl, l.kind) != layout::taffy_style(&l.computed, old_rtl, l.kind)
                    || sizes(&c) != sizes(&l.computed)
                {
                    return false;
                }
            }
            if (Inherited { color: l.inh.color, ..mine }) != l.inh {
                return false;
            }
            new.push((c, mine, st));
        }
        let Some(r) = self.roots.get_mut(&k) else { return false };
        for (l, (c, inh, st)) in r.layout.nodes.iter_mut().zip(new) {
            l.computed = c;
            l.inh = inh;
            l.state = st;
        }
        r.repaint = true;
        // (a look that eases eases from where it was; a size that would start easing needs the layout after all)
        !self.retarget(k)
    }

    /// Root `k` unmounted or removed: its exit plays, if its style has one and it shows (a HUD root's, a window's),
    /// unless its time ran out and it plays already.
    fn leave(&mut self, k: Key) {
        self.lifetimes.remove(&k);
        if self.expired.remove(&k) {
            return;
        }
        self.ghost(k, self.clock);
    }

    /// Root `k`'s exit started at `start` (on the clock), from its last list.
    fn ghost(&mut self, k: Key, start: f64) {
        // (one exit a root: an unmount and a remove in one commit both end it, and it leaves once)
        if self.ghosts.iter().any(|g| g.key == k) {
            return;
        }
        let Some(r) = self.roots.get(&k).filter(|r| r.shown && !r.painted.list.is_empty()) else { return };
        let hud = match r.surface {
            Some(Surface::Hud { .. }) => true,
            Some(Surface::Window { .. }) => false,
            _ => return,
        };
        if self.widgets.closed.get(&k).copied().unwrap_or(false) {
            return;
        }
        let Some(exit) = r.layout.nodes.first().and_then(|n| n.computed.exit) else { return };
        let rect = r.frame(self.scale);
        let images: Vec<u32> = r
            .painted
            .list
            .textures
            .iter()
            .filter_map(|t| if let Texture::Image(i) = t { Some(*i) } else { None })
            .collect();
        let g = Ghost {
            key: k,
            hud,
            list: r.painted.list.clone(),
            rect,
            layout: r.layout.clone(),
            start,
            exit,
            now: exit.at(self.clock - start).0,
            images,
        };
        for i in &g.images {
            if let Some(img) = self.images.get_mut(i) {
                img.users += 1;
            }
        }
        self.ghosts.push(g);
        self.serial += 1;
    }

    /// The images an exit or a stopped mod held let go of.
    fn release_images(&mut self, ids: &[u32]) {
        for id in ids {
            if let Some(img) = self.images.get_mut(id) {
                img.users = img.users.saturating_sub(1);
                if img.users == 0 {
                    self.images.remove(id);
                    self.image_drops.push(*id);
                }
            }
        }
    }

    /// The clock moved on by `dt`: the roots whose time ran out play their exits (their mods told to unmount them),
    /// the exits step (those over end), and the roots animating are painted again (or laid out again, a size
    /// animating). True when the frame changes for it.
    fn step_clock(&mut self, dt: f32) -> bool {
        self.clock += f64::from(dt.max(0.0));
        let now = self.clock;
        let mut changed = false;
        if !self.lifetimes.is_empty() {
            let due: Vec<(Key, f64)> =
                self.lifetimes.iter().filter(|(_, at)| **at <= now).map(|(k, at)| (*k, *at)).collect();
            for (k, at) in due {
                self.lifetimes.remove(&k);
                // (from when it ran out: a long present is part of its exit)
                self.ghost(k, at);
                self.expired.insert(k);
                // (heard whatever the mod's handlers: the reconciler unmounts it)
                self.post(k.0, k.1, Ev::Expire, Payload::None);
                self.serial += 1;
                changed = true;
            }
        }
        if !self.ghosts.is_empty() {
            let mut over = Vec::new();
            for (i, g) in self.ghosts.iter_mut().enumerate() {
                let (now_g, done) = g.exit.at(now - g.start);
                g.now = now_g;
                if done {
                    over.push(i);
                }
            }
            for i in over.into_iter().rev() {
                let g = self.ghosts.remove(i);
                self.release_images(&g.images);
            }
            changed = true;
        }
        // (the scrolls moving: a reveal's spring, a fling's glide, an end's pull back; by the real dt)
        if !self.widgets.easing.is_empty() {
            let keys: Vec<Key> = self.widgets.easing.keys().copied().collect();
            let mut eased = Vec::new();
            for k in keys {
                let (now, most) = (self.scroll_now(k), self.scroll_most(k));
                let most = if most.is_finite() { most } else { f32::MAX / 4.0 };
                if let Some(m) = self.widgets.easing.get_mut(&k) {
                    let (y, done) = m.step(now, dt, most);
                    eased.push((k, y));
                    if done {
                        self.widgets.easing.remove(&k);
                    }
                }
            }
            for (k, y) in eased {
                if let Some(o) = self.widgets.scroll.get_mut(&k) {
                    o[1] = y;
                } else if self.mods.get(&k.0).is_some_and(|d| d.nodes.contains_key(&k.1)) {
                    self.widgets.scroll.insert(k, [0.0, y]);
                }
                self.repaint_root_of(k);
            }
            changed = true;
        }
        // Refresh the hosted titles and hitboxes during the slide without laying out the page again.
        if let Some((host, _)) = self.hosted
            && self.widgets.banner.as_mut().is_some_and(|b| b.step(dt))
            && let Some(root) = self.roots.get_mut(&host)
        {
            root.repaint = true;
        }
        // (the open dropdown's list easing to its cursor)
        if let Some(pp) = self.widgets.popup.as_mut()
            && pp.ease(dt)
        {
            let k = pp.key;
            self.repaint_root_of(k);
            changed = true;
        }
        // (stepped before they are laid out: a size animating is laid out at this present's)
        let keys: Vec<(Key, bool)> = self.animating.iter().map(|(k, s)| (*k, *s)).collect();
        for (k, sizing) in keys {
            self.step_root(k);
            if let Some(r) = self.roots.get_mut(&k) {
                if sizing {
                    r.dirty = true;
                } else {
                    r.repaint = true;
                }
            }
        }
        changed
    }

    /// Root `k` laid out again: each node of it that animates has its style's values now (a new one's enter starts),
    /// and those no longer in it are let go of. True when a size began to animate (laid out again, from its start).
    fn retarget(&mut self, k: Key) -> bool {
        let Some(r) = self.roots.get(&k) else { return false };
        if !self.moving.contains(&k) && !r.layout.nodes.iter().any(|l| l.computed.animates()) {
            return false;
        }
        let mut resize = false;
        let now = self.clock;
        let mut seen = HashSet::new();
        for l in &r.layout.nodes {
            let c = &l.computed;
            if !c.animates() {
                continue;
            }
            let target = look_of(l);
            seen.insert(l.id);
            match self.anims.entry((k.0, l.id)) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    let a = e.insert(NodeAnim::new(k.1, target, c.enter.as_ref(), now));
                    a.drift = c.drift.map(|d| d.settle(None, self.clock_ms));
                    a.drift_to(self.clock_ms);
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let a = e.get_mut();
                    a.root = k.1;
                    a.drift = c.drift.map(|d| d.settle(a.drift, self.clock_ms));
                    let was = a.sizing().is_some();
                    a.retarget(target, c.transition.as_ref(), now);
                    resize |= !was && a.sizing().is_some();
                }
            }
        }
        self.anims.retain(|key, a| key.0 != k.0 || a.root != k.1 || seen.contains(&key.1));
        if seen.is_empty() {
            self.moving.remove(&k);
            self.animating.remove(&k);
        } else {
            self.moving.insert(k);
        }
        resize
    }

    /// Root `k`'s animations at the clock's now: whether it still animates.
    fn step_root(&mut self, k: Key) {
        let now = self.clock;
        let (mut running, mut sizing) = (false, false);
        for (key, a) in &mut self.anims {
            if key.0 == k.0 && a.root == k.1 {
                let (r, s) = a.step(now);
                running |= r | a.drift_to(self.clock_ms);
                sizing |= s;
            }
        }
        if running {
            self.animating.insert(k, sizing);
        } else {
            self.animating.remove(&k);
        }
    }

    /// The player's theme of the list; Modern dark for a place past it (a mod's theme that is not there).
    fn chosen_theme(&self) -> Theme {
        let at = usize::try_from(self.chosen).ok().and_then(|i| self.themes.get(i));
        at.or_else(|| self.themes.first()).cloned().unwrap_or_default().for_language(&self.language)
    }

    /// The player's theme from now: everything resolved and laid out anew.
    fn retheme(&mut self) {
        let generation = self.theme.generation + 1;
        self.theme = self.chosen_theme();
        self.theme.generation = generation;
        for d in self.mods.values_mut() {
            d.all_dirty = true;
        }
    }

    /// The player's way back from a mod's theme that cannot be read, in the Insert menu: F10, or the compact key or
    /// button five times within three seconds, asks the host for Modern dark ([`Output::theme_resets`]). The input
    /// without it when it was that.
    fn theme_way_back(&mut self, inp: &Input) -> Option<Input> {
        let menu = inp.host.as_ref().is_some_and(|h| h.surface == 1) && self.hosted.is_some();
        if !menu || self.chosen < BUILTIN_THEMES || self.editor.is_some() || self.widgets.listening.is_some() {
            self.way_back.clear();
            return None;
        }
        let key = inp.keys.contains(&WAY_BACK_KEY);
        // (a Y a reorderable list takes, to grab or drop, is no press towards the way back)
        if !key && (inp.nav & navb::COMPACT == 0 || self.reorder_takes_compact(inp)) {
            return None;
        }
        if !key {
            let now = self.clock;
            self.way_back.retain(|t| now - t <= WAY_BACK_SECONDS);
            self.way_back.push(now);
            if self.way_back.len() < WAY_BACK_PRESSES {
                return None;
            }
        }
        self.way_back.clear();
        self.theme_resets = self.theme_resets.wrapping_add(1);
        self.close_popup();
        self.serial += 1;
        let mut rest = inp.clone();
        rest.keys.retain(|k| *k != WAY_BACK_KEY);
        if !key {
            rest.nav &= !navb::COMPACT;
        }
        Some(rest)
    }

    /// One message of the main thread's.
    pub fn apply(&mut self, m: Msg) {
        match m {
            Msg::Batch { mod_serial, id, name, changes } => self.apply_batch(mod_serial, id, name, changes),
            Msg::Gone(s) => self.mod_gone(s),
            Msg::Image { mod_serial, src, id, width, height, rgba } => {
                let img =
                    self.images.entry(id).or_insert_with(|| Img { width, height, rgba, uploaded: false, users: 0 });
                img.users += 1;
                // (a PNG the mod's map layers name can be ready before its first batch: its document made here, #3999)
                let d = self.mods.entry(mod_serial).or_insert_with(|| ModDoc::new(mod_serial, Arc::from("")));
                d.images.insert(src, ImageRef { id, width, height });
                d.all_dirty = true;
            }
            Msg::ImageGone { mod_serial, src } => {
                if let Some(r) = self.mods.get_mut(&mod_serial).and_then(|d| d.images.remove(&src))
                    && let Some(img) = self.images.get_mut(&r.id)
                {
                    img.users = img.users.saturating_sub(1);
                    if img.users == 0 {
                        self.images.remove(&r.id);
                        self.image_drops.push(r.id);
                    }
                }
            }
            Msg::Theme(n) => {
                self.chosen = n;
                self.retheme();
            }
            Msg::Language(code) => {
                // (another language: a Han letter may be drawn by another font, so every text is laid out again, #3075)
                if self.fonts.set_language(&code) {
                    self.pause_footer.invalidate_metrics();
                    self.texts.clear();
                    self.canvases.clear();
                    for d in self.mods.values_mut() {
                        d.all_dirty = true;
                    }
                }
                self.language = code;
                if !self.chosen_theme().same_values(&self.theme) {
                    self.retheme();
                }
            }
            Msg::Themes(list) => {
                self.themes = list;
                // (another theme's change leaves what is drawn as it is)
                let now = self.chosen_theme();
                if !now.same_values(&self.theme) {
                    self.retheme();
                }
            }
            Msg::Font(bytes) => {
                self.fonts.add(bytes);
                self.pause_footer.invalidate_metrics();
                self.texts.clear();
                self.canvases.clear();
                for d in self.mods.values_mut() {
                    d.all_dirty = true;
                }
            }
            Msg::CloseOn { mod_serial, action } => {
                if let Some(w) = self.window_focus.filter(|w| w.0 == mod_serial)
                    && self
                        .mods
                        .get(&w.0)
                        .and_then(|d| d.nodes.get(&w.1))
                        .is_some_and(|n| n.props.close_on.as_deref() == Some(&*action))
                {
                    self.close_window(w);
                }
            }
            Msg::HudHidden(h) => {
                if h != self.hud_hidden {
                    self.hud_hidden = h;
                    self.serial += 1;
                }
            }
            Msg::World { mod_serial, id, place } => self.set_world((mod_serial, id), place),
            Msg::Map(m) => self.set_map(m),
            Msg::HudPlace { mod_serial, id, region, hidden } => {
                let k = (mod_serial, id);
                if self.hud_places.get(&k) != Some(&(region, hidden)) {
                    if region.is_none() && !hidden {
                        self.hud_places.remove(&k);
                    } else {
                        self.hud_places.insert(k, (region, hidden));
                    }
                    self.serial += 1;
                }
            }
        }
    }

    /// A mod's batch of changes: its name and id, then each change, seen here (`note_change`) and then by its document.
    fn apply_batch(&mut self, mod_serial: u32, id: Arc<str>, name: Arc<str>, changes: Vec<Change>) {
        let doc = self.mods.entry(mod_serial).or_insert_with(|| ModDoc::new(mod_serial, Arc::clone(&name)));
        doc.name = name;
        doc.id = id;
        for c in changes {
            self.note_change(mod_serial, &c);
            let Some(doc) = self.mods.get_mut(&mod_serial) else { continue };
            doc.apply(c);
        }
    }

    /// What a change of a mod's means here before its document takes it: a window mounted is raised (and focused
    /// when it asks), a root gone leaves, a reset forgets the mod's lifetimes and windows; a mount is no longer
    /// expired.
    fn note_change(&mut self, mod_serial: u32, c: &Change) {
        // (a node moved out of a parked root: that root's tree no longer holds what it measured (its text may be
        //  wrapped again elsewhere, in the cache all roots share): laid out from nothing when shown again)
        //  (one parked already let go now; one closed in this batch, not parked yet, is not parked at the next tick)
        if let Change::Insert { id, parent, .. } = c
            && let Some(d) = self.mods.get(&mod_serial)
            && let Some(top) = top_of(d, *id)
            && topmost(d, *parent) != top
        {
            let k = (mod_serial, top);
            self.unpark(|p| p == k);
            if !self.left.contains(&k) {
                self.left.push(k);
            }
        }
        match c {
            Change::Mount(id, Surface::Window { focus }) => {
                let k = (mod_serial, *id);
                self.widgets.closed.remove(&k);
                self.z.retain(|x| *x != k);
                self.z.push(k);
                if *focus {
                    // (opened by a key or a button, not by a click a moment ago: the keys' look, as a page the host opens)
                    self.opened_now |= self.clock - self.clicked_at > CLICK_OPENS;
                    self.want_focus.retain(|w| w.0 != k);
                    self.want_focus.push((k, false));
                }
            }
            Change::Mount(id, _) => {
                self.widgets.closed.remove(&(mod_serial, *id));
            }
            // (a Box that asks now and did not before: a HelpLine drawn after the focus settled, as a debug page draws
            //  its rows once open; its props set again as it is drawn again ask nothing new)
            Change::Create(id, _, p) | Change::Props(id, p) if p.want & want::HELP != 0 => {
                let k = (mod_serial, *id);
                let asked = matches!(c, Change::Props(..)) && self.props_want(k, want::HELP);
                if !asked && !self.help_new.contains(&k) {
                    self.help_new.push(k);
                }
            }
            Change::Lifetime(id, secs) => {
                self.lifetimes.insert((mod_serial, *id), self.clock + f64::from(*secs));
            }
            Change::Unmount(id) | Change::Remove(id) => {
                let k = (mod_serial, *id);
                self.cancel_resize(k);
                if matches!(c, Change::Remove(_)) {
                    self.unpark(|p| p == k); // (its node gone: nothing to show again)
                }
                self.leave(k);
                self.z.retain(|x| *x != k);
                if self.window_focus == Some(k) {
                    self.window_focus = None;
                }
                // (a window removed for good leaves no place behind; one unmounted keeps it for when it is back)
                if matches!(c, Change::Remove(_)) {
                    self.widgets.places.remove(&k);
                }
            }
            Change::Reset => {
                if let Some(Drag::Resize(k, _)) = self.widgets.drag
                    && k.0 == mod_serial
                {
                    self.cancel_resize(k);
                }
                if let Some((k, ..)) = self.resize_settle
                    && k.0 == mod_serial
                {
                    self.cancel_resize(k);
                }
                // (its windows' places go with them: an id is free again)
                self.widgets.places.retain(|k, _| k.0 != mod_serial);
                self.unpark(|k| k.0 == mod_serial); // (its ids may be made again for other nodes)
                self.lifetimes.retain(|k, _| k.0 != mod_serial);
                self.expired.retain(|k| k.0 != mod_serial);
                self.z.retain(|x| x.0 != mod_serial);
                if self.window_focus.is_some_and(|k| k.0 == mod_serial) {
                    self.window_focus = None;
                }
            }
            _ => {}
        }
        if let Change::Mount(id, _) = c {
            self.expired.remove(&(mod_serial, *id));
            self.lifetimes.remove(&(mod_serial, *id));
        }
    }

    /// Lets go of the parked roots `gone` names ([`Self::mark_dirty`]'s `parked`).
    fn unpark(&mut self, gone: impl Fn(Key) -> bool) {
        self.parked.retain(|k, _| !gone(*k));
        self.parked_order.retain(|k| !gone(*k));
    }

    /// A mod stopped: everything of its goes at once, its exits too.
    fn mod_gone(&mut self, s: u32) {
        if let Some(d) = self.mods.remove(&s) {
            let ids: Vec<u32> = d.images.into_values().map(|r| r.id).collect();
            self.release_images(&ids);
        }
        let gone: Vec<Ghost> = self.ghosts.extract_if(.., |g| g.key.0 == s).collect();
        self.roots_gone |= !gone.is_empty();
        for g in gone {
            self.release_images(&g.images);
        }
        self.anims.retain(|k, _| k.0 != s);
        self.moving.retain(|k| k.0 != s);
        self.animating.retain(|k, _| k.0 != s);
        self.lifetimes.retain(|k, _| k.0 != s);
        self.expired.retain(|k| k.0 != s);
        self.pop_want.retain(|k, _| k.0 != s);
        self.help_new.retain(|k| k.0 != s);
        self.help_owed.retain(|(k, _)| k.0 != s);
        self.popped.retain(|k, _| k.0 != s);
        self.pop_sized.retain(|k, _| k.0 != s);
        self.world.retain(|k, _| k.0 != s);
        self.hud_places.retain(|k, _| k.0 != s);
        self.slot_at.retain(|k, _| k.0 != s);
        self.slot_size.retain(|k, _| k.0 != s);
        self.hidden_focus.retain(|k| k.0 != s);
        self.pages.retain(|k, _| k.0 != s);
        self.page_in.retain(|k, p| k.0 != s && p.0 != s);
        if let Some(h) = &mut self.held {
            h.back.retain(|b| b.sc.0 != s);
        }
        let shown = self.roots.len();
        self.roots.retain(|k, _| k.0 != s);
        self.unpark(|k| k.0 == s);
        self.roots_gone |= self.roots.len() != shown;
        self.texts.retain(|k, _| k.0 != s);
        self.canvases.prune();
        self.z.retain(|k| k.0 != s);
        self.widgets.forget_mod(s);
        for k in [&mut self.window_focus, &mut self.focus, &mut self.hover, &mut self.press, &mut self.help_over] {
            if k.is_some_and(|x| x.0 == s) {
                *k = None;
            }
        }
        if self.tab_focus.is_some_and(|t| t.0.0 == s) {
            self.tab_focus = None;
        }
        if self.hover.is_none() {
            self.hover_tab = None;
        }
        if self.editor.as_ref().is_some_and(|(k, _, _)| k.0 == s) {
            self.editor = None;
        }
        self.serial += 1;
    }

    /// The maps placed anew: the map roots painted again where their anchors are now (none laid out again); a root
    /// shown or hidden changes the frame.
    fn set_map(&mut self, m: Arc<crate::map::MapFrame>) {
        if !m.differs(&self.map) {
            return;
        }
        let shown_changed = m.roots != self.map.roots;
        let cursor = |f: &crate::map::MapFrame| {
            f.views[usize::from(crate::map::view::PAUSE)].and_then(|v| v.cursor.map(|c| (c, v.alpha)))
        };
        self.map_cursor_moved |= cursor(&m) != cursor(&self.map);
        self.map = m;
        for (k, r) in &mut self.roots {
            if matches!(r.surface, Some(Surface::Map { .. })) || self.map.roots.contains_key(k) {
                r.repaint = true;
            }
        }
        self.serial += u64::from(shown_changed);
    }

    /// A map root's map as painting reads it, target px, with its anchors' points in `anchors`; none while it is not
    /// shown.
    fn map_paint<'a>(&self, k: Key, anchors: &'a mut HashMap<u32, [f32; 2]>) -> Option<paint::MapPaint<'a>> {
        let v = *self.map.roots.get(&k)?;
        let view = self.map.views.get(usize::from(v)).copied().flatten()?;
        #[allow(clippy::cast_precision_loss)]
        let size = [self.size[0] as f32, self.size[1] as f32];
        anchors.clear();
        for ((s, id), p) in self.map.anchors.range((k.0, 0)..=(k.0, u32::MAX)) {
            debug_assert_eq!(*s, k.0);
            anchors.insert(*id, [p[0] * size[0], p[1] * size[1]]);
        }
        let clip = crate::map::to_px(view.clip, size);
        Some(paint::MapPaint { clip, anchors, screen: size, sides: v == crate::map::view::PAUSE })
    }

    /// Root `k`'s place in the world, `None` none (on the HUD).
    fn set_world(&mut self, k: Key, place: Option<WorldPlace>) {
        let had = self.world.get(&k).copied();
        if had != place {
            match place {
                Some(p) => self.world.insert(k, p),
                None => self.world.remove(&k),
            };
            // (moved: painted again where it is now; shown or hidden: the frame changes)
            if let Some(r) = self.roots.get_mut(&k) {
                r.dirty = true;
            }
            self.serial += u64::from(had.is_some() != place.is_some());
        }
    }

    /// A root's Scrolls and Lists that follow their end kept there (unless the player scrolled away from it), and each
    /// Scroll's `selected` child scrolled into view when it changed. True when one moved.
    fn keep_in_view(&mut self, k: Key) -> bool {
        let Some(r) = self.roots.get(&k) else { return false };
        let Some(d) = self.mods.get(&k.0) else { return false };
        let mut moves: Vec<(Key, f32)> = Vec::new();
        for (id, view, content) in &r.painted.extents {
            let Some(n) = d.nodes.get(id) else { continue };
            let sk = (k.0, *id);
            let off = self.widgets.scroll.get(&sk).map_or(0.0, |o| o[1]);
            let most = (content[1] - view[1]).max(0.0);
            // (its content shorter than where it was: a Section shut at the page's end)
            // (one on its way back to a page's place is put right once the frame is whole: Self::settle_pages)
            let held = matches!(self.widgets.drag, Some(Drag::Scroll(..)))
                || self.widgets.easing.contains_key(&sk)
                || self.held.as_ref().is_some_and(|h| h.back.iter().any(|b| b.sc == sk));
            if off > most + 0.5 && !held {
                moves.push((sk, most));
                continue;
            }
            let easing_there = self.widgets.easing.get(&sk).is_some_and(|e| (e.rest(off) - most).abs() <= 0.5);
            if n.props.follow_end && !self.unfollowed.contains(&sk) && (off - most).abs() > 0.5 && !easing_there {
                moves.push((sk, most));
                continue;
            }
            if n.kind == Kind::Scroll
                && let Some(sel) = n.props.selected_index
                && self.revealed.get(&sk) != Some(&sel)
                && let Some(si) = r.layout.index.get(id).copied()
                && let Some(child) = r.layout.nodes.iter().filter(|c| c.parent == si).nth(sel as usize)
            {
                let me = &r.layout.nodes[si];
                let top = child.rect[1] - me.rect[1] - me.border[2];
                let to = (off + nav::reveal_delta(top, child.rect[3], off, view[1])).clamp(0.0, most);
                moves.push((sk, to));
                self.revealed.insert(sk, sel);
            }
            // (a List's `selected` the mod moved past the row the player stepped to, as a heading skipped: its row in view)
            if n.kind == Kind::List
                && let Some(sel) = n.props.selected_index
                && n.props.item_size > 0.0
                && self.revealed.get(&sk) != Some(&sel)
            {
                self.revealed.insert(sk, sel);
                #[allow(clippy::cast_precision_loss)]
                let top = sel as f32 * n.props.item_size;
                let at = self.widgets.easing.get(&sk).map_or(off, |e| e.rest(off));
                let to = (at + nav::reveal_delta(top, n.props.item_size, at, view[1])).clamp(0.0, most);
                if (to - at).abs() > 0.5 {
                    moves.push((sk, to));
                }
            }
        }
        let moved = !moves.is_empty();
        for (sk, to) in moves {
            self.widgets.easing.remove(&sk);
            self.widgets.scroll.entry(sk).or_insert([0.0; 2])[1] = to;
        }
        moved
    }

    /// A World root's group for the renderer (its box as painted).
    fn world_group(&self, k: Key, at: [f32; 2], size: [f32; 2]) -> RootGroup {
        let s = self.scale;
        let p = self.world.get(&k).copied().unwrap_or_default();
        let w = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| n.props.world).unwrap_or_default();
        #[allow(clippy::cast_precision_loss)]
        let (tw, th) = (self.size[0] as f32, self.size[1] as f32);
        RootGroup {
            kind: root::WORLD,
            occlude: u32::from(w.occlude),
            key: u64::from(k.0) << 32 | u64::from(k.1),
            anchor: [p.fx * tw, p.fy * th],
            frac: [p.fx, p.fy],
            rect: [at[0] * s, at[1] * s, (at[0] + size[0]) * s, (at[1] + size[1]) * s],
            point: p.point,
            metres: w.metres,
            scale: if p.metres_px > 0.0 && size[1] > 0.0 { p.metres_px / size[1] } else { 1.0 },
            alpha: p.alpha.clamp(0.0, 1.0),
            depth: p.depth,
            ..RootGroup::default()
        }
    }

    /// The fillers shown in the slots of `k` (a root shown, or a filler), each slot's in mount order, and theirs after
    /// them. A slot with no place (not painted yet, or in what is hidden) has none shown, nor has any slot inside them,
    /// whatever place that had last.
    fn fillers_in(&self, k: Key, depth: usize, out: &mut Vec<(Key, Key)>) {
        if depth > 3 {
            return;
        }
        let mut mine: Vec<(Key, Key)> = self
            .filler_of
            .iter()
            .filter(|(_, slot)| slot.0 == k.0 && self.mods.get(&k.0).is_some_and(|d| d.root_of(slot.1) == k.1))
            .filter(|(_, slot)| self.slot_at.contains_key(slot))
            .map(|(f, s)| (*f, *s))
            .collect();
        mine.sort_unstable();
        for (f, s) in mine {
            out.push((f, s));
            self.fillers_in(f, depth + 1, out);
        }
    }

    /// Where a `MapAnchor` or a `MapSide` was last drawn: its box where its map put it, target px (left, top, right,
    /// bottom); `None` while it is hidden (for `mod test`'s `game.ui.maps`).
    #[must_use]
    pub fn map_box(&self, k: Key) -> Option<[f32; 4]> {
        self.roots
            .iter()
            .filter(|(rk, r)| rk.0 == k.0 && r.shown)
            .find_map(|(_, r)| r.painted.map_boxes.iter().find(|b| b.0 == k.1).map(|b| b.1))
    }

    /// The box of a node as last laid out: x, y, width, height, virtual px of the screen (for `mod test`).
    #[must_use]
    pub fn layout_of(&self, mod_serial: u32, id: u32) -> Option<[f32; 4]> {
        for (k, r) in &self.roots {
            if k.0 != mod_serial || !r.shown {
                continue;
            }
            if let Some(i) = r.layout.index.get(&id) {
                let l = r.layout.nodes.get(*i)?;
                let d = r.density;
                return Some([r.at[0] + l.rect[0] * d, r.at[1] + l.rect[1] * d, l.rect[2] * d, l.rect[3] * d]);
            }
        }
        None
    }

    /// How a node is drawn as last laid out, for `mod test` (`game.ui.look`): its text's colour, its background (each
    /// linear light, premultiplied, as [`Core::color`] gives one), its text's size and weight, and its opacity.
    #[must_use]
    pub fn look_of(&self, mod_serial: u32, id: u32) -> Option<serde_json::Value> {
        let live = self
            .roots
            .iter()
            .filter(|(k, r)| k.0 == mod_serial && r.shown && !self.expired.contains(k))
            .find_map(|(_, r)| r.layout.index.get(&id).and_then(|i| r.layout.nodes.get(*i)));
        // (a root gone that plays its exit: as its exit has it now, its opacity and scale multiplied)
        let (l, group) = match live {
            Some(l) => (l, Group::NONE),
            None => self
                .ghosts
                .iter()
                .rev()
                .filter(|g| g.key.0 == mod_serial)
                .find_map(|g| g.layout.index.get(&id).and_then(|i| g.layout.nodes.get(*i)).map(|l| (l, g.now)))?,
        };
        let look = self.anims.get(&(mod_serial, id)).map_or_else(|| look_of(l), |a| a.out).with(group);
        Some(serde_json::json!({ "color": look.0[prop::COLOR], "background": look.0[prop::BACKGROUND],
            "fontSize": l.inh.font_size, "fontWeight": l.inh.font_weight, "opacity": look.opacity(),
            "translate": look.translate(), "scale": look.scale(), "rotate": look.rotate(), "leaving": live.is_none() }))
    }

    /// A colour's text (`"#rrggbb"`, `"#rrggbbaa"`, `"$token"`) as the theme draws it: linear light, premultiplied.
    #[must_use]
    pub fn color(&self, text: &str) -> Option<[f32; 4]> {
        crate::style::parse_color(text).ok().map(|c| self.theme.color(c))
    }

    /// The window with the focus, and the control with it.
    #[must_use]
    pub fn focused(&self) -> (Option<Key>, Option<Key>) {
        (self.window_focus, self.focus)
    }

    /// The `focusEnter` row the focus is in, entered by Confirm, for `mod test`.
    #[must_use]
    pub fn entered(&self) -> Option<Key> {
        self.entered
    }

    /// The control under the pointer (its hover state), for `mod test`.
    #[must_use]
    pub fn hovered(&self) -> Option<Key> {
        self.hover
    }

    /// The Choice open as a dropdown, and its list's box and row height (target px), for `mod test`.
    #[must_use]
    pub fn dropdown(&self) -> Option<(Key, [f32; 4], f32)> {
        let pk = self.widgets.popup?;
        self.popup_at().map(|(r, row)| (pk.key, r, row))
    }

    /// The open dropdown's cursor (its row), for `mod test`.
    #[must_use]
    pub fn dropdown_cursor(&self) -> Option<usize> {
        self.widgets.popup.map(|pp| pp.cursor)
    }

    /// Where the pointer clicks the open dropdown's option `i` (target px): none when it is not open or that option is
    /// scrolled out of its list's view.
    #[must_use]
    pub fn dropdown_option_at(&self, i: usize) -> Option<[f32; 2]> {
        let pk = self.widgets.popup?;
        let (r, row) = self.popup_at()?;
        #[allow(clippy::cast_precision_loss)]
        let y = r[1] + (i as f32 + 0.5) * row - pk.scroll * self.scale_of(pk.key);
        (y > r[1] && y < r[3]).then_some([(r[0] + r[2]) * 0.5, y])
    }

    /// Whether the pointer was the last input (no focus ring).
    #[must_use]
    pub fn pointer_mode(&self) -> bool {
        !self.ring
    }

    /// A Scroll's or List's offset now and where it eases to (virtual px), for `mod test`.
    #[must_use]
    pub fn scroll_of(&self, k: Key) -> (f32, f32) {
        (self.scroll_now(k), self.scroll_target(k))
    }

    /// One present: the input acted on, what changed laid out and painted; a new frame, or `None` when the last one
    /// stands.
    pub fn tick(&mut self, input: &Input, w: u32, h: u32) -> Option<Frame> {
        self.pause_selections.clear();
        self.atlas.advance_tick();
        if [w, h] != self.size {
            self.size = [w, h];
            PICTURE.store(u64::from(w) << 32 | u64::from(h), std::sync::atomic::Ordering::Relaxed);
            let (scale, screen) = screen_for(w, h);
            self.scale = scale;
            self.screen = screen;
            for d in self.mods.values_mut() {
                d.all_dirty = true;
            }
        }
        let gameplay_glyphs = input.gameplay_glyphs.unwrap_or(input.glyphs & 0xff);
        let same_icons = match (&input.prompt_icons, &self.prompt_icons) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        };
        let tab_places = [input.places[4], input.places[5]];
        if input.glyphs != self.glyphs
            || gameplay_glyphs != self.gameplay_glyphs
            || !same_icons
            || tab_places != self.tab_places
        {
            // (each ButtonPrompt is as wide as its cap's text, which the glyphs and the tab keys' names choose, or as the
            //  game's icons it shows; the names are made only when their places change, not each tick)
            self.glyphs = input.glyphs;
            self.gameplay_glyphs = gameplay_glyphs;
            self.prompt_icons.clone_from(&input.prompt_icons);
            if tab_places != self.tab_places {
                self.tab_places = tab_places;
                self.tab_keys = tab_keys(input.places);
            }
            for d in self.mods.values_mut() {
                d.all_dirty = true;
            }
        }
        self.pad = input.has(flag::PAD);
        self.pad_held = input.pad;
        // (a field disabled while typed into, as a SettingRow's row locking: the edit ends, so the keys type no more
        //  into it and it shows its value again)
        if self.editor.as_ref().is_some_and(|(k, _, _)| !self.node_enabled(*k)) {
            self.end_edit(true);
        }
        let bar_moved = self.ease_hint_bar(input);
        let previous_host = (self.hosted, self.hosted_alpha, self.pause_body);
        let had_footer_focus = self.pause_footer.focus().is_some();
        self.pause_footer.sync(input.host.as_ref().and_then(|h| h.pause_footer.as_ref()), &mut self.fonts);
        let hosted = self.host_page(input);
        if self.pause_body.is_some() {
            let covers = self.floating_covers().collect();
            self.pause_footer.set_covers(covers);
        }
        // A Confirm aimed at a newly disabled or hidden footer action must not reach the body.
        let lost_footer_focus = had_footer_focus && self.pause_footer.focus().is_none();
        let host_changed = previous_host != (self.hosted, self.hosted_alpha, self.pause_body);
        // Opening for input or exposing a control can change only the clip, not its layout.
        if host_changed
            && self.pause_body.is_some_and(|body| body.input_page.is_some())
            && let Some(h) = hosted
            && self.want_focus.iter().any(|w| w.0 == h)
            && let Some(root) = self.roots.get_mut(&h)
        {
            root.repaint = true;
        }
        self.pop_sync(input);
        let pause_input = self.pause_controls(input, lost_footer_focus);
        let input = pause_input.as_ref().unwrap_or(input);
        self.last_dt = input.dt.max(0.0);
        if let Some((key, left)) = self.pause_confirm.as_mut() {
            *left -= self.last_dt;
            if *left <= 0.0 || previous_host.0.map(|h| h.0) != hosted {
                let key = *key;
                self.pause_confirm = None;
                self.dirty_root_of(key);
            }
        }
        if bar_moved {
            // (the page's room changed: laid out again, the focus kept in view in it)
            if let Some(h) = hosted {
                self.dirty_root_of(h);
            }
            if let Some(f) = self.focus {
                self.reveal(f);
            }
        }
        // (the present clock, ms: what a style's drift moves by, longshot/time's now(); none where the renderer
        //  gives none: a drift then stays still, its `since` being on a clock the UI lacks)
        #[allow(clippy::cast_precision_loss, reason = "ns of a run, far under 2^52")]
        let ms = input.now_ns as f64 / 1e6;
        self.clock_ms = if input.now_ns > 0 { ms } else { 0.0 };
        let clocked = self.step_clock(input.dt);
        let before = (self.hover, self.focus, self.press, self.window_focus, self.serial);
        // (a window dragged by its title bar whose mod takes the bar away: the drag ends where it is, before this tick's
        //  moves and release, so no onMove; the bar's new prop, not its painting, since the drag is already under way)
        if let Some(Drag::Move(w, _)) = self.widgets.drag
            && (!self.has_title_bar(w)
                || self.mods.get(&w.0).and_then(|d| d.nodes.get(&w.1)).is_some_and(|n| n.props.no_title_bar))
        {
            self.end_drag();
        }
        // (likewise a window resized by its grip that loses it (its mod makes it no longer `resizable` or
        //  `fullscreen`, closes or unmounts it), or whose mod gives it another place or size: the mod's win, no
        //  onResize, and its place back to the one it had when it was taken)
        if let Some(Drag::Resize(w, g)) = self.widgets.drag
            && (!self.has_grip(w) || self.geometry(w) != Some(g.props))
        {
            self.cancel_resize(w);
        }
        let stray;
        let input = if self.stray_pointer || self.stray_focus {
            let mut s = input.clone();
            if self.stray_pointer {
                s.pressed = 0;
                s.released = 0;
                s.buttons = 0;
                s.wheel = [0.0; 2];
                s.flags &= !flag::POINTER_IN;
            }
            if self.stray_focus {
                s.nav = 0;
                s.keys.clear();
                s.repeat_keys.clear();
                s.text.clear();
                s.compose.clear();
                s.compose_caret = None;
                s.early = crate::input::Typed::default();
            }
            stray = s;
            &stray
        } else {
            input
        };
        // (typing merged from presents before this one's press: taken first, where the pointer and the buttons were, so it
        //  reaches the field being typed into before the press may move the editing to another)
        let early = (!input.early.is_empty()).then(|| Input {
            nav: input.early.nav,
            keys: input.early.keys.clone(),
            repeat_keys: input.early.repeat_keys.clone(),
            text: input.early.text.clone(),
            pressed: 0,
            released: 0,
            buttons: self.last.buttons,
            wheel: [0.0; 2],
            pointer: self.last.pointer,
            early: crate::input::Typed::default(),
            ..input.clone()
        });
        self.check_pause_captures(previous_host.2.and(previous_host.0).map(|h| h.0));
        if !input.has(flag::MENU_OPEN) || (hosted.is_some() && input.has(flag::HOSTED)) {
            for inp in early.iter().chain(std::iter::once(input)) {
                match self.menu_keys(inp, hosted) {
                    Some(moved) => self.input(&moved),
                    None => self.input(inp),
                }
            }
        }
        self.caret_t += input.dt.max(0.0);
        let blink_was = self.caret_on_at(self.caret_t - input.dt.max(0.0));
        if blink_was != self.caret_on()
            && let Some(k) = self.editor.as_ref().map(|e| e.0)
        {
            self.dirty_root_of(k);
        }
        let after = (self.hover, self.focus, self.press, self.window_focus, self.serial);
        if before != after {
            // (a state moved: the roots it is in restyled, laid out again where their style changes a size)
            for k in [before.0, before.1, before.2, after.0, after.1, after.2].into_iter().flatten() {
                self.restyle_root_of(k);
            }
            for k in [before.3, after.3].into_iter().flatten() {
                self.restyle_root_of(k);
            }
        }
        let unhosted = input.host.as_ref().and_then(|h| h.unhosted.as_deref());
        self.find_filler_slots(hosted);
        let (mut order, mut hud_end, mut fillers) = self.order_filled(hosted, unhosted);
        // (a held item moved on: its list painted again)
        self.reorder_step(input, &order);
        self.relight();
        let hidden = self.mark_dirty(&order);
        // (a repack due: its frame comes, or a glyph that found no room stays missing)
        let any_dirty = self.roots.values().any(|r| r.dirty || r.repaint) || self.atlas.repack_due();
        // (the density easing: the same lists, moved and scaled again, and once more as it ends)
        let dense = self.dense.is_some();
        if dense && self.dense_now().is_none() {
            self.dense = None;
        }
        let footer_changed = std::mem::take(&mut self.pause_footer.dirty);
        let shown_changed = std::mem::take(&mut self.map_cursor_moved)
            || hidden
            || clocked
            || dense
            || host_changed
            || footer_changed
            || self.last.pause_overlay != input.pause_overlay
            || before.4 != after.4
            || !self.image_drops.is_empty()
            || self.images.values().any(|i| !i.uploaded);
        if !any_dirty && !shown_changed && self.serial_frame_ok() {
            self.work.idle += 1;
            self.finish_output(input);
            self.last = input.clone();
            return None;
        }
        self.touch_kept_pages();
        let left = self.hidden_focus.clone();
        // (the frame is whole: a slot first painted has its fillers in this frame, at their size, and a page turned to is
        //  at its own offset)
        for pass in 0..PASSES {
            self.again = false;
            self.place_and_paint(&order, &fillers, hosted);
            self.relight();
            // (a filler's height reaches the Scrolls round it a slot a pass: all of them before a page is put back there)
            if !self.again || pass + 1 == PASSES || (pass >= 2 && self.turned.is_empty()) {
                break;
            }
            (order, hud_end, fillers) = self.order_filled(hosted, unhosted);
            self.mark_dirty(&order);
        }
        if self.refocus() {
            self.relight();
            self.mark_dirty(&order);
            self.place_and_paint(&order, &fillers, hosted);
        }
        self.release_hidden();
        let came_back = self.focus.is_some_and(|f| left.contains(&f));
        self.settle_pages(&order, &fillers, hosted, came_back);
        if std::mem::take(&mut self.dense_reveal)
            && let Some(f) = self.focus
        {
            self.reveal(f);
        }
        // (the resize correction and its repaint end before the atlas updates are taken: a glyph drawn by that repaint
        //  has its upload in this frame)
        self.settle_resize(&order, &fillers, hosted);
        let (back, footer_background) = self.pause_footer.paint_backgrounds();
        let footer = self.pause_footer.paint(&mut self.fonts, &mut self.atlas);
        let overlay = crate::pause_tab_preview::paint(&input.pause_overlay, &mut self.fonts, &mut self.atlas);
        let (pages, dropped_pages) = self.take_pages();
        self.events_after_paint();
        let pause_layers = [
            (root::PAUSE, &footer_background),
            (root::PAUSE_BACK, &back),
            (root::PAUSE_FOOTER, &footer),
            (root::PAUSE_HEADER, &overlay),
        ];
        let f = self.build_frame(w, h, &order, &fillers, hud_end, hosted, pause_layers, pages, dropped_pages);
        self.atlas.finish_frame(&f.list, exit_pages(&self.ghosts), self.roots.values().map(|r| r.short.as_slice()));
        self.work.frames += 1;
        self.finish_output(input);
        self.last = input.clone();
        Some(f)
    }

    /// The roots shown, in order, with the fillers of their slots (each with its slot; one whose slot was not painted
    /// yet waits until it is) after them; and where the HUD roots end.
    fn order_filled(&self, hosted: Option<Key>, unhosted: Option<&str>) -> (Vec<Key>, usize, Vec<(Key, Key)>) {
        let (mut order, hud_end) = self.shown_order(hosted, unhosted);
        let mut fillers: Vec<(Key, Key)> = Vec::new();
        for k in &order {
            self.fillers_in(*k, 0, &mut fillers);
        }
        order.extend(fillers.iter().map(|f| f.0));
        (order, hud_end, fillers)
    }

    /// The keys of a page: Home and End the tab keys; on a hosted page (the Insert menu) W, A, S and D the arrows, Q and
    /// R the tab keys (the game's own keys for L and R) and Space Enter, by the key's place as the game's keys are
    /// (AZERTY's Z, Q, S, D and A, R: the input's `places`). The
    /// input with their moves, or None when there are none or the keys are another's now (a text field typed into, a
    /// Keybind listening; an open dropdown, Home's and End's). A window with the focus has a hosted page's keys too, Q and R
    /// when its Tabs shows their caps (`prompts`).
    fn menu_keys(&self, input: &Input, hosted: Option<Key>) -> Option<Input> {
        if self.editor.is_some() || self.widgets.listening.is_some() || input.keys.is_empty() {
            return None;
        }
        // The game resolved the page's controls. A window above it still has its ordinary window keys.
        let hosted = if self.pause_body.is_some() {
            if !self.pause_window_focused() {
                return None;
            }
            None
        } else {
            hosted
        };
        let mut nav = input.nav;
        // (a window that leaves the game its keys takes none of them)
        let window = self.window_focus.filter(|&w| hosted.is_none() && !self.passes_input(w));
        let tab_caps = self.widgets.popup.is_none()
            && window.is_some_and(|w| self.hits_of(w).iter().any(|h| h.kind == Kind::Tabs && h.props.prompts));
        for k in &input.keys {
            nav |= if window.is_some() && !tab_caps && placed(input.places)[4..].contains(k) {
                0
            } else {
                self.menu_key_nav(*k, hosted.is_some() || window.is_some(), input.places)
            };
        }
        (nav != input.nav).then(|| Input { nav, ..input.clone() })
    }

    /// A key's move on a page (menu_keys), a pop-out's held key too: W A S D Q R by their places on the Keyboard layout's
    /// keyboard ([`placed`]), then Space
    fn menu_key_nav(&self, key: u16, page: bool, places: [u16; 6]) -> u32 {
        const MOVES: [u32; 6] = [navb::UP, navb::LEFT, navb::DOWN, navb::RIGHT, navb::TAB_PREV, navb::TAB_NEXT];
        match key {
            vk::HOME if self.widgets.popup.is_none() => navb::TAB_PREV,
            vk::END if self.widgets.popup.is_none() => navb::TAB_NEXT,
            _ if !page => 0,
            0x20 => navb::CONFIRM,
            k => placed(places).iter().position(|&p| p == k).map_or(0, |i| MOVES[i]),
        }
    }

    /// The hosted page's room above the host's hint bar, eased with the bar's slide (0.18 s, ease-out: about three time
    /// constants of 60 ms): the page laid out again each step, and the focused control kept in view in the room left
    /// (its reveal's spring follows the shrinking view, so nothing jumps).
    fn ease_hint_bar(&mut self, input: &Input) -> bool {
        const TAU: f32 = 0.06;
        // A pause page has its own footer. The Insert menu's hint bar must not resize its content as it leaves.
        let hosted = input.host.as_ref().is_some_and(|h| h.pause_page.is_none());
        let full = input.host.as_ref().map_or(0.0, |h| h.hint_bar.max(0.0));
        // (the bar shows only with something to say: the keys' or the pad's mode, a control focused)
        self.bar_to = if hosted && self.ring && self.focus.is_some() { full } else { 0.0 };
        let to = self.bar_to;
        // (a page just hosted: its room ends at the bar from its first frame, as the host shows the bar from its first,
        //  the keys' mode: host_page)
        if hosted && self.hosted.is_none() && input.host.as_ref().is_some_and(|h| h.surface == 1) {
            self.bar_to = full;
            self.bar_in = full;
            return false;
        }
        // (its density changes this tick: the room is the new layout's at once, so the page is laid out once and its
        //  picture eased, host_density)
        let density = input.host.as_ref().map_or(1.0, Host::layout_density);
        if self.hosted.is_some() && (density - self.hosted_density).abs() > f32::EPSILON {
            let moved = (self.bar_in - to).abs() > f32::EPSILON;
            self.bar_in = to;
            return moved;
        }
        if (self.bar_in - to).abs() < f32::EPSILON {
            return false;
        }
        let k = 1.0 - (-input.dt.max(0.0) / TAU).exp();
        let mut now = self.bar_in + (to - self.bar_in) * k;
        if (now - to).abs() < 0.5 || !hosted {
            now = to;
        }
        self.bar_in = now;
        true
    }

    fn passes_input(&self, k: Key) -> bool {
        self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).is_some_and(|n| n.props.pass_input)
    }

    fn pause_window_focused(&self) -> bool {
        self.pause_body.is_some()
            && self.window_focus.is_some_and(|w| {
                self.z.contains(&w) && !self.passes_input(w) && !self.widgets.closed.get(&w).copied().unwrap_or(false)
            })
    }

    /// The focused control while the window with the focus holds it, itself or in a filler of its slots (the hosted
    /// page's Mods tab, a mod's own page in that), or while it is a field typed into or a Keybind that listens: that
    /// takes the keys whichever window has the focus, but one that leaves them to the game. The one lit.
    fn lit_focus(&self) -> Option<Key> {
        let w = self.window_focus?;
        let takes = |f| self.editor.as_ref().map(|e| e.0) == Some(f) || self.widgets.listening == Some(f);
        self.focus.filter(|f| self.contains_control(w, *f) || takes(*f) && !self.passes_input(w))
    }

    /// The look of the control lit follows it, whatever moved it (another window with the focus, or the same one that
    /// now leaves the keys to the game): the roots of the one before and of the one now restyled and painted again in the
    /// same frame (a root not shown is, when it is shown again).
    fn relight(&mut self) {
        let now = self.lit_focus();
        // (in it: a field typed into is lit whichever window has the focus)
        if self.lit_in != self.window_focus
            && now.is_some_and(|f| self.window_focus.is_some_and(|w| self.contains_control(w, f)))
        {
            self.lit_in = self.window_focus;
        }
        if self.lit == now {
            return;
        }
        let was = std::mem::replace(&mut self.lit, now);
        for k in [was, now].into_iter().flatten() {
            self.restyle_root_of(k);
            self.again = true;
        }
    }

    /// The focus was in a slot filler that shows no more (a mod's page, Back pressed to the Mods tab's list, or the menu's
    /// tab switched), or went with a question as the slot under it showed again: the window's page takes it as for a
    /// control of its own that went, the row a hidden one was left at, else the one that asks for it, else the row it had
    /// last, else its first. Whether it did.
    fn refocus(&mut self) -> bool {
        let waits = self.focus_waits.take().filter(|w| self.window_focus == Some(*w));
        if waits.is_some_and(|w| self.focus_new_tab(w)) {
            return true;
        }
        let lost = waits.filter(|_| self.focus.is_some_and(|f| self.hit(f).is_none()));
        // (not a control its mod took away, whose page may draw it anew; nor another window than the one it was lit in)
        let hidden = |f: Key| self.there(f) && !self.root_shown(f);
        let lit_in = self.window_focus.filter(|w| self.lit_in == Some(*w) && self.roots.contains_key(w));
        let Some(w) = lost.or_else(|| lit_in.filter(|_| self.focus.is_some_and(hidden))) else { return false };
        // (a hidden panel's controls are painted with no size: not those)
        let mut shown = self.hits_of(w);
        shown.retain(|h| h.rect[2] > h.rect[0] && h.rect[3] > h.rect[1]);
        // (a question's default, or what the menu's search led to in the Mods tab; not another mod's, which could pull the
        //  player's focus to its button)
        let own = |s: u32| s == w.0 || self.mods.get(&s).is_some_and(|d| d.id.starts_with("system/"));
        let asks = shown.iter().find(|h| asks_focus(h) && own(h.serial)).map(|h| (h.serial, h.id));
        let left = self.left_at(&shown);
        if let Some(to) = left.or_else(|| self.remembered(w).filter(|_| asks.is_none())) {
            self.set_focus_still(to);
        } else if let Some(to) = asks.or_else(|| first_of(&shown)) {
            self.set_focus(Some(to));
        } else {
            return false;
        }
        true
    }

    fn focus_window(&mut self, w: Key) {
        if self.pause_body.is_some() && self.hosted.is_some_and(|h| h.0 != w && self.window_focus == Some(h.0)) {
            self.pause_return_focus = self.focus;
            self.release_page_captures();
        }
        self.window_focus = Some(w);
        // A window can open from a footer action without a pointer press to blur the footer.
        if self.pause_footer.focus().is_some() && self.pause_window_focused() {
            self.pause_footer.blur();
            self.set_ring(true);
            // A newly mounted window takes focus during paint. Show its keys style in this frame.
            self.again = true;
        }
    }

    // Returning keyboard focus to a page must not cancel an independent window's
    // pointer interaction, even when the new page has a different root.
    fn release_window_input(&mut self) {
        self.enter(None);
        if let Some(key) = self.press.filter(|&k| !self.pass_through_control(k)) {
            self.press = None;
            self.dirty_root_of(key);
        }
        if self.drag_target().is_none_or(|(k, _)| !self.pass_through_control(k)) {
            self.end_drag();
            self.reorder_cancel();
        }
        if self.widgets.popup.is_some_and(|p| !self.pass_through_control(p.key)) {
            self.close_popup();
        }
        self.set_listening(None);
        self.end_edit(true);
    }

    fn pass_through_control(&self, key: Key) -> bool {
        self.z.iter().any(|&w| self.passes_input(w) && self.contains_control(w, key))
    }

    /// The page the renderer hosts this tick (its root, laid into its rect), and what changes with it: its bar, the
    /// window focus, a debug page's onOpen and onClose; the menu's input is its own while it says so.
    fn host_page(&mut self, input: &Input) -> Option<Key> {
        let was_hosted = self.hosted.map(|h| h.0);
        self.hosted_alpha = input.host.as_ref().and_then(|h| h.pause_alpha).unwrap_or(1.0);
        let previous_page = self.pause_body.and_then(|body| body.input_page);
        let next_body = input.host.as_ref().filter(|h| h.pause_page.is_some()).map(|h| PauseBody {
            rect: h.rect,
            viewport: h.pause_viewport.unwrap_or(h.rect),
            paint: h.pause_paint.or(h.pause_viewport).unwrap_or(h.rect),
            density: h.layout_density(),
            display: h.pause_display,
            input_page: h.pause_input_page.filter(|_| self.hosted_alpha > 0.0),
        });
        // Resolve captures against the outgoing root, including its slots. A passInput
        // window can own the pointer while this page still owns the keyboard.
        if previous_page.is_some() && previous_page != next_body.and_then(|body| body.input_page) {
            self.release_page_captures();
        }
        self.pause_body = next_body;
        let was_dialog = std::mem::take(&mut self.banner_dialog);
        self.hosted = input.host.as_ref().and_then(|h| {
            let want = match h.pause_page {
                Some(id) => Surface::Pause { id, under: false },
                None if h.surface == 2 => Surface::Debug,
                None => Surface::Settings,
            };
            let root_of = |id: &str| {
                let (s, d) = self.mods.iter().find(|(_, d)| &*d.id == id)?;
                d.roots.iter().find_map(|r| {
                    let n = d.nodes.get(r)?;
                    // (a pause page's root by its id, whether or not it paints under the frame)
                    let mounted = match (n.mount, want) {
                        (Some(Surface::Pause { id, .. }), Surface::Pause { id: page, .. }) => id == page,
                        (mount, want) => mount == Some(want),
                    };
                    mounted.then_some(((*s, *r), n.kind == Kind::Box && n.props.banner))
                })
            };
            let (root, banner) = h.fallback.as_deref().and_then(root_of).or_else(|| root_of(&h.mod_id))?;
            let dialog = h.banner_dialog.filter(|_| want == Surface::Settings && banner);
            self.banner_dialog = dialog.is_some();
            let rect = self.pause_body.map_or(dialog.unwrap_or(h.rect), |body| body.inner(self.scale));
            let v = |i: usize| rect[i] / self.scale.max(1e-3);
            // (its bottom at the hint bar's top while the bar shows: the rows scroll above it, never under it; or the
            //  whole page moved up by it, its card with it)
            let bar = self.bar_in / self.scale.max(1e-3);
            let top = if h.lift && !self.banner_dialog { v(1) - bar } else { v(1) };
            let bottom = v(3) - bar;
            Some((root, [v(0), top, (v(2) - v(0)).max(0.0), (bottom - top).max(0.0)]))
        });
        let hosted = self.hosted.map(|h| h.0);
        if self.banner_dialog || was_dialog {
            // Never ease a dialog across the screen from the previous page's card.
            self.dense = None;
        }
        self.host_density(input, was_hosted.filter(|_| !self.banner_dialog && !was_dialog));
        let bar = input.host.as_ref().and_then(|h| h.bar).filter(|_| hosted.is_some());
        let action = input.host.as_ref().and_then(|h| h.action).filter(|_| hosted.is_some());
        if action != self.hosted_action {
            self.hosted_action = action;
            if let Some(h) = hosted {
                self.dirty_root_of(h);
            }
        }
        // This tick's input still sees the previous paint, even on a resize.
        // The next paint refits the strip when its room or scale changes.
        if hosted != was_hosted || bar.is_none() {
            self.widgets.banner = None;
        }
        if bar != self.hosted_bar {
            self.hosted_bar = bar;
            if let Some(h) = hosted {
                self.dirty_root_of(h);
            }
        }
        if self.pause_body.is_some() && self.window_focus.is_some_and(|w| self.passes_input(w)) {
            self.window_focus = None;
        }
        if hosted != was_hosted {
            self.pause_coverage.get_mut().take();
            self.pause_return_focus = None;
            if self.glyphs != self.gameplay_glyphs {
                for d in self.mods.values_mut() {
                    d.all_dirty = true;
                }
            }
            if let Some(w) = was_hosted
                && self.window_focus == Some(w)
            {
                self.window_focus = None;
            }
            // (a debug page opened and closed by its host: the player's, as its onOpen and onClose hear it)
            let debug = |c: &Self, k: Key| {
                c.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).and_then(|n| n.mount) == Some(Surface::Debug)
            };
            if let Some(w) = was_hosted
                && debug(self, w)
            {
                self.post_if(w, want::CLOSE, Ev::Close, Payload::None);
            }
            if let Some(h) = hosted
                && debug(self, h)
            {
                self.post_if(h, want::OPEN, Ev::Open, Payload::None);
            }
            // (a page the host opens, by a key or a button (Insert, Home): the keys' mode, its hints showing, until
            //  the pointer moves)
            self.hosted_now = hosted.is_some();
            if hosted.is_some() {
                self.set_ring(true);
            }
            if let Some(h) = hosted {
                if !self.pause_window_focused() {
                    self.want_focus.retain(|w| w.0 != h);
                    self.want_focus.push((h, false));
                }
                self.widgets.closed.remove(&h);
            }
            self.serial += 1;
        }
        // A focused window can unmount or switch to passInput even on a footer-only page.
        let orphaned = self.pause_body.is_some()
            && hosted.is_none()
            && (self.focus.is_some() || self.editor.is_some() || self.widgets.listening.is_some());
        let returning = hosted.is_some() && self.window_focus != hosted;
        if input.has(flag::HOSTED) && (returning || orphaned) && !self.pause_window_focused() {
            if self.pause_body.is_some() {
                self.release_window_input();
            }
            if orphaned || (self.pause_body.is_some() && hosted == was_hosted) {
                self.restore_pause_focus();
            } else {
                self.window_focus = hosted;
            }
        }
        hosted
    }

    // Both closing a window and clicking an exposed part of the page return control to the page.
    // Restore only a control that is still exposed, or let the page choose its first one at layout.
    fn restore_pause_focus(&mut self) {
        self.window_focus = self.hosted.map(|h| h.0);
        let Some(h) = self.window_focus else {
            self.pause_return_focus = None;
            self.set_focus(None);
            return;
        };
        let target = self.pause_return_focus.take().or(self.focus).filter(|&k| {
            self.hits_of(h).iter().any(|hit| {
                (hit.serial, hit.id) == k && !hit.props.disabled && (hit.kind.focusable() || hit.kind == Kind::List)
            })
        });
        if let Some(k) = target {
            self.set_focus_still(k);
        } else {
            self.set_focus(None);
            self.want_focus.retain(|w| w.0 != h);
            self.want_focus.push((h, false));
            self.dirty_root_of(h);
        }
    }

    /// The windows popped out as the host shows them this present: one it shows that the player popped out is laid out
    /// at its system window's scale with its top-left at 0, 0; one it no longer shows, or whose system window the player
    /// closed, is back in the game's picture where it was. The pointer and the keys of a popped-out window are its own.
    fn pop_sync(&mut self, input: &Input) {
        #[allow(clippy::cast_possible_truncation, reason = "a key's two halves")]
        let key = |k: u64| -> Key { ((k >> 32) as u32, k as u32) };
        let can = input.has(flag::POPOUTS);
        if can != self.can_pop {
            // (every window's title bar with its box, or without it)
            self.can_pop = can;
            for k in self.z.clone() {
                self.dirty_root_of(k);
            }
        }
        if !can {
            self.pop_want.clear();
        }
        // (a window its mod gave `titleBar={false}` or took its `popOut` away since it popped out: back in the picture, where
        //  it was, as its pop-in box brings it back; its place is kept in `pop_want` until it is put back below)
        let kept_in: Vec<Key> = self
            .pop_want
            .keys()
            .copied()
            .filter(|k| {
                self.mods
                    .get(&k.0)
                    .and_then(|d| d.nodes.get(&k.1))
                    .is_some_and(|n| n.props.no_title_bar || !n.props.pop_out)
            })
            .collect();
        for p in input.popouts.iter().filter(|p| p.close) {
            self.pop_want.remove(&key(p.key));
        }
        let now: HashMap<Key, f32> = input
            .popouts
            .iter()
            .filter(|p| !p.close && p.scale.is_finite() && p.scale > 0.0)
            .map(|p| (key(p.key), p.scale))
            .filter(|(k, _)| self.pop_want.contains_key(k) && self.roots.contains_key(k) && !kept_in.contains(k))
            .collect();
        if now != self.popped {
            let mut moved: Vec<Key> = now.keys().chain(self.popped.keys()).copied().collect();
            moved.sort_unstable();
            moved.dedup();
            for k in moved {
                if now.get(&k) == self.popped.get(&k) {
                    continue;
                }
                if !now.contains_key(&k)
                    && let Some(back) = self.pop_want.get(&k).copied().or_else(|| self.roots.get(&k).map(|r| r.at))
                    && let Some(r) = self.roots.get_mut(&k)
                {
                    r.at = back; // (back where it was in the game's picture)
                }
                if let Some(r) = self.roots.get_mut(&k) {
                    r.dirty = true;
                }
            }
            self.popped = now;
            self.serial += 1;
        }
        for k in kept_in {
            self.pop_want.remove(&k);
        }
        self.pop_resized(input);
        self.pointer_in = Some(key(input.pointer_in)).filter(|k| input.pointer_in != 0 && self.popped.contains_key(k));
        // (the pointer in a system window that is no popped-out window of ours now, as one just brought back: its
        //  points are that window's pixels, not the game picture's, so this tick takes none of its buttons or wheel, and
        //  a press or a drag it held ends)
        self.stray_pointer = input.pointer_in != 0 && self.pointer_in.is_none();
        if self.stray_pointer {
            self.end_drag();
            self.press = None;
        }
        // (the keys: a popped-out window's while its system window has the system's focus, and the game's once it is
        //  gone from it; while that system window is one just brought back, its keys are dropped: an Esc pressed there
        //  as it came back was a pop-in, and the window stays open and focused, so the next Back in the game closes it)
        let focus_in = Some(key(input.focus_in)).filter(|k| input.focus_in != 0 && self.popped.contains_key(k));
        self.stray_focus = input.focus_in != 0 && focus_in.is_none();
        if let Some(w) = focus_in
            && self.window_focus != focus_in
            && (self.pause_body.is_none() || !self.passes_input(w))
        {
            self.focus_window(w);
            self.z.retain(|x| Some(*x) != focus_in);
            self.z.extend(focus_in);
        } else if focus_in.is_none() && self.window_focus.is_some_and(|w| self.popped.contains_key(&w)) {
            self.window_focus = None;
        }
    }

    /// The sizes the player gave the popped-out windows' system windows this present: a new one is laid out at (no less
    /// than [`POP_MIN`]) and asked back, so the host keeps it, and its `onResize` told once it has settled; its mod's
    /// `width` or `height` changed since wins again. A window brought back forgets it: back in the picture, and popped
    /// out again, it has its own size.
    fn pop_resized(&mut self, input: &Input) {
        #[allow(clippy::cast_possible_truncation, reason = "a key's two halves")]
        let key = |k: u64| -> Key { ((k >> 32) as u32, k as u32) };
        let popped = &self.popped;
        self.pop_sized.retain(|k, _| popped.contains_key(k));
        // (this present's time: the clock steps by its dt later in the tick)
        let clock = self.clock + f64::from(input.dt.max(0.0));
        let mods = &self.mods;
        let props = |k: Key| {
            mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map_or([None; 2], |n| [n.props.width, n.props.height])
        };
        // (its mod's own size given again: it wins, the window laid out at it)
        let mut back: Vec<Key> = Vec::new();
        for (k, e) in &mut self.pop_sized {
            let now = props(*k);
            if e.size.is_some() && now != e.against {
                e.size = None;
                e.tell_at = None;
                back.push(*k);
            }
            e.against = now;
        }
        for p in input.popouts.iter().filter(|p| !p.close) {
            let k = key(p.key);
            if !self.popped.contains_key(&k) {
                continue;
            }
            let against = props(k);
            let laid = self.pop_laid_size(k);
            let e = self.pop_sized.entry(k).or_insert(PopSized { size_gen: 0, size: None, against, tell_at: None });
            // (a resize of the player's it has not seen: by its number, so the same size given again, after its mod's,
            //  is one too)
            if e.size_gen == p.size_gen {
                continue;
            }
            e.size_gen = p.size_gen;
            let Some(told) = p.size.filter(|s| s.iter().all(|v| v.is_finite() && *v > 0.0)) else { continue };
            // (the size it is laid out at already, as a system window just made says: nothing the player did)
            if laid.is_some_and(|l| (l[0] - told[0]).abs() < 0.5 && (l[1] - told[1]).abs() < 0.5) {
                continue;
            }
            e.size = Some([told[0].max(POP_MIN[0]), told[1].max(POP_MIN[1])]);
            e.against = against;
            e.tell_at = Some(clock + POP_SETTLE);
            back.push(k);
        }
        for k in back {
            if let Some(r) = self.roots.get_mut(&k) {
                r.dirty = true;
            }
        }
        // (settled: its mod told the size the player let go at)
        let due: Vec<Key> =
            self.pop_sized.iter().filter(|(_, e)| e.tell_at.is_some_and(|t| clock >= t)).map(|(k, _)| *k).collect();
        for k in due {
            if let Some(e) = self.pop_sized.get_mut(&k) {
                e.tell_at = None;
            }
            self.tell_resize(k);
        }
    }

    /// Popped-out window `k`'s own density: what it is laid out at, over its system window's scale (its virtual px are
    /// its layout's units times this).
    fn pop_own(&self, k: Key) -> f32 {
        self.roots.get(&k).map_or(1.0, |r| r.density) / self.popped.get(&k).map_or(1.0, |s| s / self.scale.max(1e-3))
    }

    /// Popped-out window `k`'s size as laid out now, virtual px of its own (none: not laid out yet).
    fn pop_laid_size(&self, k: Key) -> Option<[f32; 2]> {
        let own = self.pop_own(k);
        self.roots.get(&k).filter(|r| r.layout.size != [0.0; 2]).map(|r| r.layout.size.map(|v| v * own))
    }

    /// The size popped-out window `k` is laid out at, its layout's units, where the player resized its system window.
    fn pop_size_of(&self, k: Key) -> Option<[f32; 2]> {
        let size = self.pop_sized.get(&k)?.size.filter(|_| self.popped_out(k))?;
        let own = self.pop_own(k).max(1e-3);
        Some(size.map(|v| v / own))
    }

    /// Window `k`'s `onResize`: its size now, its height under its title bar as its `height` prop says it (all of it with
    /// no title bar).
    fn tell_resize(&mut self, k: Key) {
        if let Some(r) = self.roots.get(&k) {
            let size = r.layout.size;
            let bar = if r.titled { TITLE_BAR } else { 0.0 };
            self.post_if(k, want::RESIZE, Ev::Resize, Payload::Size(size[0], size[1] - bar));
        }
    }

    /// A drag ended before its release (its window brought back, its bar taken away): a slider's value shown while it
    /// was dragged goes back to the mod's, with no change told.
    /// A window's resize by its grip stops with no onResize, the one under way or the one let go and waiting for its
    /// settling, and its place goes back to the one it had when it was taken.
    fn cancel_resize(&mut self, w: Key) {
        let mut back = None;
        if let Some(Drag::Resize(k, g)) = self.widgets.drag
            && k == w
        {
            self.widgets.drag = None;
            back = Some(g.before);
        }
        if let Some((k, before, _)) = self.resize_settle
            && k == w
        {
            self.resize_settle = None;
            back = Some(before);
        }
        if let Some(before) = back {
            match before {
                Some(pl) => self.widgets.places.insert(w, pl),
                None => self.widgets.places.remove(&w),
            };
            if let Some(r) = self.roots.get_mut(&w) {
                r.dirty = true;
            }
        }
    }

    /// What the player holds of a page ends as the slot it is in is hidden, before the frame is told of it: a button, a
    /// drag (a slider shows its mod's value again, a row goes back to its place), an open dropdown. A field typed into
    /// and a Keybind that listens end in any root not shown (a window closed too).
    fn release_hidden(&mut self) {
        let away = |k: Key| self.root_key(k).is_some_and(|r| !self.placed(r));
        let press = self.press.is_some_and(away);
        let drag = self.drag_target().is_some_and(|(k, _)| away(k));
        let row = self.reorder_held().is_some_and(|r| away(r.list));
        let popup = self.widgets.popup.is_some_and(|p| away(p.key));
        let edit = self.editor.as_ref().is_some_and(|(k, _, _)| !self.root_shown(*k));
        let listens = self.widgets.listening.is_some_and(|k| !self.root_shown(k));
        if press {
            self.press = None;
        }
        if drag {
            self.end_drag();
        }
        if row {
            self.reorder_cancel();
        }
        if popup {
            self.close_popup();
        }
        if edit {
            self.end_edit(true);
        }
        if listens {
            self.set_listening(None);
        }
    }

    fn end_drag(&mut self) {
        if let Some(Drag::Slider(k)) = self.widgets.drag.take()
            && self.widgets.pending.remove(&k).is_some()
        {
            self.dirty_root_of(k);
        }
    }

    /// Where a click in the game's picture is the UI's now ([`Output::hits`]): the windows open there, as drawn, and an
    /// open dropdown's options (its list may hang past its window); not the hosted page, nor a window popped out, nor a
    /// dropdown of one.
    fn window_hits(&self, mut hits: Vec<[f32; 4]>, pause: Option<Key>, holds_input: bool) -> Vec<[f32; 4]> {
        hits.clear();
        for k in &self.z {
            if !self.widgets.closed.get(k).copied().unwrap_or(false)
                && !self.popped_out(*k)
                && !self.hosted.is_some_and(|h| h.0 == *k)
                && let Some(f) = self.window_frame(*k)
            {
                hits.push(f);
            }
        }
        // A floating window holding the input takes outside clicks to dismiss its focus.
        if holds_input && self.window_focus != pause {
            hits.push([f32::MIN, f32::MIN, f32::MAX, f32::MAX]);
        }
        if let Some(r) = self.floating_popup_hit() {
            hits.push(r);
        }
        // (the map roots' controls the pointer reaches, and the pause map itself while the built-in cursor is on: a click
        //  there is the UI's, which gives what no control took to the cursor (`Output::map_cursor`), never the game's
        //  bound mouse button as well). Each control's rect is where its presses are taken
        //  ([`Self::map_click_rect`]), the same whatever the pointer: the host tests each click at its own point
        //  against it, so it and the UI agree on whose every click is
        for k in self.map.roots.keys() {
            if let Some(r) = self.roots.get(k) {
                for h in r.painted.hits.iter().filter(|h| {
                    !h.props.disabled
                        && (h.kind == Kind::Pressable || h.kind == Kind::Canvas && h.props.want & want::POINTER != 0)
                }) {
                    hits.extend(self.map_click_rect(*k, h.visible));
                }
            }
        }
        if let Some(v) = self.map.views[usize::from(crate::map::view::PAUSE)].filter(|v| v.cursor.is_some()) {
            #[allow(clippy::cast_precision_loss)]
            hits.push(crate::map::to_px(v.clip, [self.size[0] as f32, self.size[1] as f32]));
        }
        hits
    }

    /// The cursor's shape at `p` (target px) under no window: a map root's control's (its own `cursor`, else a hand on a
    /// Pressable, the arrow on a Canvas), else none over the pause map while the built-in map cursor is on (its reticle
    /// is the pointer there: the system's beside it was a second one), else the arrow.
    fn map_cursor_at(&self, p: [f32; 2]) -> u32 {
        use crate::input::cursor as c;
        if let Some(h) = self.map_hit_at(p) {
            return h.props.cursor.unwrap_or(if h.kind == Kind::Pressable { c::POINTER } else { c::DEFAULT });
        }
        match self.map.views[usize::from(crate::map::view::PAUSE)].filter(|v| v.cursor.is_some()) {
            #[allow(clippy::cast_precision_loss)]
            Some(v) if crate::map::inside(crate::map::to_px(v.clip, [self.size[0] as f32, self.size[1] as f32]), p) => {
                c::NONE
            }
            _ => c::DEFAULT,
        }
    }

    /// The top control of the map roots shown at `p` (target px) the pointer reaches: a Pressable, or a Canvas hearing
    /// the pointer, not disabled. The map roots take no focus and no keys: only these, by the pointer.
    fn map_hit_at(&self, p: [f32; 2]) -> Option<paint::Hit> {
        let reaches = |h: &paint::Hit| {
            !h.props.disabled
                && (h.kind == Kind::Pressable || h.kind == Kind::Canvas && h.props.want & want::POINTER != 0)
        };
        let mut top = None;
        for k in self.map.roots.keys() {
            if let Some(r) = self.roots.get(k)
                && let Some(h) = r.painted.hits.iter().rev().find(|h| {
                    reaches(h) && self.map_click_rect(*k, h.visible).is_some_and(|r| crate::map::in_rect(r, p))
                })
            {
                top = Some(h.clone());
            }
        }
        top
    }

    /// The visible area (target px) of the map that map root `k` shows on; none for a root on no map.
    fn map_clip(&self, k: Key) -> Option<[f32; 4]> {
        let v = self.map.roots.get(&k).and_then(|&v| self.map.views[usize::from(v)])?;
        #[allow(clippy::cast_precision_loss)]
        Some(crate::map::to_px(v.clip, [self.size[0] as f32, self.size[1] as f32]))
    }

    /// Where a control of map root `k` with box `b` (target px) takes clicks: the rect the host is told, and the UI's
    /// own test of a press and its release ([`crate::map::click_rect`]: the box cut to the map's rect). None for a root
    /// on no map, or a box with nothing on its map.
    fn map_click_rect(&self, k: Key, b: [f32; 4]) -> Option<[f32; 4]> {
        crate::map::click_rect(self.map_clip(k)?, b)
    }

    /// A map root's control pressed: a Pressable held (its `onPress` as it is let go over it), a Canvas told "down".
    fn map_press(&mut self, p: [f32; 2], h: &paint::Hit) {
        let k = (h.serial, h.id);
        if h.kind == Kind::Canvas {
            let s = self.scale_of(k);
            self.post(k.0, k.1, Ev::Pointer, Payload::Pointer((p[0] - h.rect[0]) / s, (p[1] - h.rect[1]) / s, "down"));
        } else {
            self.press = Some(k);
            self.dirty_root_of(k);
        }
    }

    /// The pause map's pointer, wheel and left click for the built-in cursor while it is on, kept for the output:
    /// `free` when the pointer is on the picture under no window and no mod's control; `took_press` and `took_wheel`
    /// when another took them (an open dropdown, a Scroll).
    fn feed_map_cursor(&mut self, inp: &Input, free: bool, took_press: bool, took_wheel: bool) {
        let Some(v) = self.map.views[usize::from(crate::map::view::PAUSE)].filter(|v| v.cursor.is_some()) else {
            return;
        };
        #[allow(clippy::cast_precision_loss)]
        let clip = crate::map::to_px(v.clip, [self.size[0] as f32, self.size[1] as f32]);
        let over = |p: [f32; 2]| crate::map::inside(clip, p);
        let p = inp.pointer;
        let on = free && over(p);
        let wp = inp.wheel_point();
        let wheel = if !took_wheel && free && over(wp) { crate::map::wheel_steps(inp.wheel[1]) } else { 0 };
        let click = on && !took_press && inp.pressed & button::LEFT != 0;
        // (the pointer only as it moves, or with a click: a mouse resting over the map leaves the cursor to the stick)
        let moved = p != self.last.pointer;
        let feed = crate::map::CursorFeed { mouse: (on && (moved || click)).then_some(p), wheel, click };
        self.map_feed = Some(match self.map_feed.take() {
            Some(a) => a.then(feed),
            None => feed,
        });
    }

    /// Window `w` is popped out: the host shows it in a system window.
    fn popped_out(&self, w: Key) -> bool {
        self.popped.contains_key(&w)
    }

    /// Window `w` fills the screen now: `fullscreen`, and not popped out (its system window has its own size then).
    fn fills_screen(&self, w: Key) -> bool {
        self.mods.get(&w.0).and_then(|d| d.nodes.get(&w.1)).is_some_and(|n| n.props.fullscreen)
            && !self.pop_want.contains_key(&w)
    }

    /// Window `w`'s pop-out (or pop-in) box, target px, while the host can pop windows out.
    fn pop_box(&self, w: Key) -> Option<[f32; 4]> {
        if !self.can_pop || self.hosted.is_some_and(|h| h.0 == w) {
            return None;
        }
        let n = self.mods.get(&w.0).and_then(|d| d.nodes.get(&w.1))?;
        // (as it was laid out and painted: a click is tested against what the player sees)
        if !matches!(n.mount, Some(Surface::Window { .. })) || !self.roots.get(&w).is_some_and(|r| r.poppable) {
            return None;
        }
        let s = self.scale_of(w);
        let f = self.window_frame(w)?;
        Some([f[2] - 2.0 * TITLE_BAR * s, f[1], f[2] - TITLE_BAR * s, f[1] + TITLE_BAR * s])
    }

    /// Window `w` has its title bar (and its close box): not one laid out with `titleBar={false}`, and of the hosted
    /// pages only one that is a Window drawn with its bar (a mod's debug page; the Insert menu's page is none, its host
    /// draws its frame). As it was last laid out and painted, so a click that comes in the same tick as a change of
    /// the prop is tested against the bar the player saw.
    #[must_use]
    pub fn has_title_bar(&self, w: Key) -> bool {
        let Some(r) = self.roots.get(&w) else { return false };
        (!self.hosted.is_some_and(|h| h.0 == w) || r.painted.title_bar.is_some()) && r.titled
    }

    /// Window `w` has a grip the player resizes it by: mounted as a window and open, `resizable`, not `fullscreen`, not
    /// the hosted page (its host draws its frame), and in the game's picture (a popped-out window's system window has
    /// no frame and takes its picture's size).
    #[must_use]
    pub fn has_grip(&self, w: Key) -> bool {
        self.mods.get(&w.0).and_then(|d| d.nodes.get(&w.1)).is_some_and(|n| {
            n.props.resizable && !n.props.fullscreen && matches!(n.mount, Some(Surface::Window { .. }))
        }) && !self.widgets.closed.get(&w).copied().unwrap_or(false)
            && !self.hosted.is_some_and(|h| h.0 == w)
            && !self.popped_out(w)
    }

    /// Window `w`'s x, y, width and height props.
    fn geometry(&self, w: Key) -> Option<[Option<f32>; 4]> {
        let n = self.mods.get(&w.0)?.nodes.get(&w.1)?;
        Some([n.props.x, n.props.y, n.props.width, n.props.height])
    }

    /// What window `w`'s frame, as last laid out, has beyond its `width` and `height` props (its own virtual px): its
    /// title bar, and its padding and borders when its style sizes its content (`boxSizing: "contentBox"`; the bar
    /// is in its top padding then too, as the layout puts it).
    fn grip_extra(&self, w: Key) -> Option<[f32; 2]> {
        let r = self.roots.get(&w)?;
        let n = r.layout.nodes.get(*r.layout.index.get(&w.1)?)?;
        let bar = if r.titled { TITLE_BAR } else { 0.0 };
        if n.computed.layout.box_sizing == taffy::style::BoxSizing::ContentBox {
            let (p, b) = (n.padding, n.border);
            Some([p[0] + p[1] + b[0] + b[1], bar + p[2] + p[3] + b[2] + b[3]])
        } else {
            Some([0.0, bar])
        }
    }

    /// The pop-out box pressed: window `w` asked of the host popped out, or popped back in.
    fn toggle_pop(&mut self, w: Key) {
        match self.pop_want.remove(&w) {
            None => {
                // (a click on the box as painted, in the tick its mod took it away: taken, and nothing asked of the host)
                if self
                    .mods
                    .get(&w.0)
                    .and_then(|d| d.nodes.get(&w.1))
                    .is_some_and(|n| !n.props.pop_out || n.props.no_title_bar)
                {
                    return;
                }
                let at = self.roots.get(&w).map_or([0.0; 2], |r| r.at);
                self.pop_want.insert(w, at);
            }
            Some(back) => {
                if self.popped.remove(&w).is_some()
                    && let Some(r) = self.roots.get_mut(&w)
                {
                    r.at = back;
                }
            }
        }
        if let Some(r) = self.roots.get_mut(&w) {
            r.dirty = true;
        }
        self.serial += 1;
    }

    /// The hosted page's density now, its change eased from where the page was (a page just hosted, or left: at once).
    fn host_density(&mut self, input: &Input, was: Option<Key>) {
        // The native pause animation already moves the frame. Easing its contents separately
        // would leave them behind their hit boxes during a change of picture shape.
        if let Some(body) = self.pause_body {
            self.hosted_density = body.density;
            self.dense = None;
            return;
        }
        let now = input.host.as_ref().filter(|_| self.hosted.is_some()).map_or(1.0, Host::layout_density);
        if (now - self.hosted_density).abs() < f32::EPSILON {
            return;
        }
        // (an ease still under way goes on from what it shows)
        let eased = self.dense_now();
        let before = std::mem::replace(&mut self.hosted_density, now);
        self.dense = None;
        if let Some((k, _)) = self.hosted.filter(|h| was == Some(h.0))
            && let Some(r) = self.roots.get(&k).filter(|r| r.shown && !r.painted.list.is_empty())
        {
            let at = r.frame(self.scale);
            let (from, shown) = eased.map_or((at, 1.0), |(d, p)| (d.rect_at(at, p), d.scale_at(p)));
            self.dense = Some(Dense { start: self.clock, from, ratio: before * shown / now });
            self.dense_reveal = true;
        }
    }

    /// The hosted page's density easing at the clock's now: how far (0 to 1), eased out as the menu's frame eases.
    fn dense_now(&self) -> Option<(Dense, f32)> {
        let d = self.dense?;
        let t = crate::anim::Timing {
            duration: DENSITY_EASE,
            delay: 0.0,
            easing: crate::anim::Easing::Bezier([0.0, 0.0, 0.58, 1.0]),
        };
        let (p, done) = t.progress(self.clock - d.start);
        (!done).then_some((d, p))
    }

    /// The density root `k` is laid out at: the hosted page's, a slot filler's its slot's root's, else its own
    /// `density` (a window's, a HUD root's).
    fn density_of(&self, k: Key, fillers: &[(Key, Key)], hosted: Option<Key>) -> f32 {
        if Some(k) == hosted {
            return self.hosted_density;
        }
        if let Some((_, slot)) = fillers.iter().find(|f| f.0 == k) {
            let owner = self.mods.get(&slot.0).map(|d| (slot.0, d.root_of(slot.1)));
            return owner.and_then(|o| self.roots.get(&o)).map_or(1.0, |r| r.density);
        }
        let n = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1));
        let own = n
            .filter(|n| matches!(n.mount, Some(Surface::Window { .. } | Surface::Hud { .. })))
            .and_then(|n| n.props.density)
            .unwrap_or(1.0);
        // (a popped-out window: its own density at its system window's scale, not the game picture's)
        match self.popped.get(&k) {
            Some(s) => own * s / self.scale.max(1e-3),
            None => own,
        }
    }

    /// Pixels a virtual px of node `k`'s root.
    fn scale_of(&self, k: Key) -> f32 {
        let root = self.mods.get(&k.0).map(|d| (k.0, d.root_of(k.1)));
        self.scale * root.and_then(|r| self.roots.get(&r)).map_or(1.0, |r| r.density)
    }

    /// The roots shown, in order: World roots far to near, HUD roots by mod and mount, then windows back to front,
    /// then the hosted page, then the engine's screens; and where the HUD roots end.
    fn shown_order(&self, hosted: Option<Key>, unhosted: Option<&str>) -> (Vec<Key>, usize) {
        let mut order: Vec<Key> = Vec::new();
        let mut worlds: Vec<(Key, f32)> = Vec::new();
        for (s, d) in &self.mods {
            for r in &d.roots {
                if d.nodes.get(r).and_then(|n| n.mount) == Some(Surface::World)
                    && !self.hud_hidden
                    && !self.expired.contains(&(*s, *r))
                    && let Some(p) = self.world.get(&(*s, *r))
                {
                    worlds.push(((*s, *r), p.depth));
                }
            }
        }
        worlds.sort_by(|a, b| b.1.total_cmp(&a.1));
        order.extend(worlds.iter().map(|w| w.0));
        // (the map roots while their map is up: over the World labels, under every HUD root and window)
        for (s, d) in &self.mods {
            for r in &d.roots {
                if matches!(d.nodes.get(r).and_then(|n| n.mount), Some(Surface::Map { .. }))
                    && self.map.roots.contains_key(&(*s, *r))
                    && !self.expired.contains(&(*s, *r))
                {
                    order.push((*s, *r));
                }
            }
        }
        for (s, d) in &self.mods {
            for r in &d.roots {
                let surf = d.nodes.get(r).and_then(|n| n.mount);
                if let Some(Surface::Hud { alone, stack, .. }) = surf
                    && (!self.hud_hidden || alone)
                    && (!stack || !self.hud_places.get(&(*s, *r)).is_some_and(|p| p.1))
                    && !self.expired.contains(&(*s, *r))
                {
                    order.push((*s, *r));
                }
            }
        }
        let hud_end = order.len();
        for k in &self.z {
            if !self.widgets.closed.get(k).copied().unwrap_or(false)
                && !self.expired.contains(k)
                && self.mods.get(&k.0).is_some_and(|d| {
                    d.roots.contains(&k.1)
                        && matches!(d.nodes.get(&k.1).and_then(|n| n.mount), Some(Surface::Window { .. }))
                })
            {
                order.push(*k);
            }
        }
        if let Some(h) = hosted {
            order.push(h);
        }
        // (the engine's screens over everything: the start-up screen; `unhosted`'s only while no page is hosted)
        for (s, d) in &self.mods {
            if hosted.is_some() && unhosted == Some(&*d.id) {
                continue;
            }
            for r in &d.roots {
                let surface = d.nodes.get(r).and_then(|n| n.mount);
                if matches!(surface, Some(Surface::Screen | Surface::ScreenOverHost))
                    || (surface == Some(Surface::MenuCards) && !self.banner_dialog)
                {
                    order.push((*s, *r));
                }
            }
        }
        (order, hud_end)
    }

    /// Each filler root's slot: a slot of its name, or a ModPage's of its mod's settings page.
    fn find_filler_slots(&mut self, hosted: Option<Key>) {
        self.filler_of.clear();
        {
            let mut named: HashMap<u64, Key> = HashMap::new();
            let mut pages: HashMap<Arc<str>, Key> = HashMap::new();
            for (s, d) in &self.mods {
                let (n, p) = d.slots();
                for (h, id) in n {
                    named.entry(h).or_insert((*s, id));
                }
                for (of, id) in p {
                    pages.entry(of).or_insert((*s, id));
                }
            }
            for (s, d) in &self.mods {
                for r in &d.roots {
                    let slot = match d.nodes.get(r).and_then(|n| n.mount) {
                        Some(Surface::Slot { hash }) => named.get(&hash).copied(),
                        Some(Surface::Settings) if Some((*s, *r)) != hosted => pages.get(&d.id).copied(),
                        _ => None,
                    };
                    // (never into a slot inside itself)
                    if let Some(slot) = slot
                        && !(slot.0 == *s && d.root_of(slot.1) == *r)
                    {
                        self.filler_of.insert((*s, *r), slot);
                    }
                }
            }
        }
        // (a slot whose epoch moved on: its fillers hear onOpen, at their roots)
        let slots: std::collections::HashSet<Key> = self.filler_of.values().copied().collect();
        let mut moved = std::collections::HashSet::new();
        for slot in slots {
            let e = self.mods.get(&slot.0).and_then(|d| d.nodes.get(&slot.1)).map_or(0, |n| n.props.epoch);
            if self.slot_epochs.insert(slot, e).is_some_and(|w| w != e) {
                moved.insert(slot);
            }
        }
        let opened: Vec<Key> = self.filler_of.iter().filter(|(_, s)| moved.contains(*s)).map(|(f, _)| *f).collect();
        for f in opened {
            self.post_if(f, want::OPEN, Ev::Open, Payload::None);
        }
    }

    /// Marks the roots to lay out and paint again: those of the documents that changed, and those newly shown; forgets
    /// those no longer shown. True when the frame changes though nothing is dirty (a root hidden).
    fn mark_dirty(&mut self, order: &[Key]) -> bool {
        self.restyle_pending();
        let mut dirty: Vec<Key> = Vec::new();
        for (s, d) in &mut self.mods {
            let all = std::mem::take(&mut d.all_dirty);
            for r in &d.roots {
                if all || d.dirty.contains(r) {
                    dirty.push((*s, *r));
                }
            }
            d.dirty.clear();
        }
        for k in order {
            // (a root shown again (a window reopened): its taffy tree, its layout and its texts' kept, laid out again
            //  from them, so what did not change while it was away costs nothing)
            if !self.roots.contains_key(k)
                && let Some(mut r) = self.parked.remove(k)
            {
                // (its layout kept, its last paint not: what it hit and drew is made again, so a control it brings
                //  back (an autoFocus one) is new to it, as when it first opened)
                r.painted = Painted::default();
                r.pages.clear();
                r.short.clear();
                r.shown = false;
                r.repaint = false;
                self.roots.insert(*k, r);
            }
            let r = self.roots.entry(*k).or_default();
            if !r.shown {
                r.dirty = true;
            }
        }
        for k in &dirty {
            self.roots.entry(*k).or_default().dirty = true;
        }
        let was_shown = self.roots.len();
        // (a root no longer shown whose node its mod still has (a window closed, a page not hosted): parked, a few at
        //  most, the newest kept)
        let gone: Vec<Key> = self.roots.keys().filter(|k| !order.contains(k)).copied().collect();
        for k in gone {
            let Some(r) = self.roots.remove(&k) else { continue };
            if r.layout.nodes.is_empty() || !self.mods.get(&k.0).is_some_and(|d| d.nodes.contains_key(&k.1)) {
                continue;
            }
            self.parked_order.retain(|p| *p != k);
            self.parked_order.push(k);
            self.parked.insert(k, r);
        }
        let left = std::mem::take(&mut self.left);
        let mods = &self.mods;
        self.parked.retain(|k, _| !left.contains(k) && mods.get(&k.0).is_some_and(|d| d.nodes.contains_key(&k.1)));
        while self.parked.len() > PARKED_ROOTS {
            let oldest = self.parked_order.remove(0);
            self.parked.remove(&oldest);
        }
        let parked = &self.parked;
        self.parked_order.retain(|k| parked.contains_key(k));
        // (a root no longer shown, a HUD root hidden with the game's HUD: the frame changes though nothing is dirty)
        let hidden = std::mem::take(&mut self.roots_gone) || self.roots.len() != was_shown;
        for r in self.roots.values_mut() {
            r.shown = true;
        }
        if hidden && !self.anims.is_empty() {
            let roots = &self.roots;
            self.anims.retain(|k, a| roots.contains_key(&(k.0, a.root)));
            self.moving.retain(|k| roots.contains_key(k));
            self.animating.retain(|k, _| roots.contains_key(k));
        }
        hidden
    }

    /// The atlas pages every exit's list and every kept list (its banner titles' too) draws from: this frame's too. A
    /// repack due lets go of the pages no exit draws from (an exit's list is not painted again) first; then every kept
    /// root is painted again in this frame, those whose glyphs all found no room too.
    fn touch_kept_pages(&mut self) {
        self.atlas.begin_frame();
        for p in exit_pages(&self.ghosts) {
            self.atlas.touch(p);
        }
        let repacked = !self.atlas.repack().is_empty();
        for r in self.roots.values_mut() {
            if r.dirty {
                continue;
            }
            if repacked {
                r.repaint = true;
                continue;
            }
            for p in pages_of(&r.painted) {
                self.atlas.touch(p);
            }
        }
    }

    /// Each shown root laid out, placed and painted where it must be, in order.
    fn place_and_paint(&mut self, order: &[Key], fillers: &[(Key, Key)], hosted: Option<Key>) {
        let mut cascade = self.cascade;
        let mut hud_stack: HashMap<u8, f32> = HashMap::new();
        for k in order {
            // (a filler whose slot, or one round it, lost its place in this pass: there is no width to lay it out to, and
            //  the next pass leaves it out)
            if !self.placed(*k) {
                continue;
            }
            let Some(r) = self.roots.get(k) else { continue };
            let surface = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).and_then(|n| n.mount);
            let was_dirty = r.dirty;
            let density = self.density_of(*k, fillers, hosted);
            let r = self.roots.entry(*k).or_default();
            let was_dirty = was_dirty || (r.density - density).abs() > f32::EPSILON;
            r.density = density;
            r.dirty |= was_dirty;
            self.layout_root(*k, surface, was_dirty, fillers, hosted, &mut cascade);
            self.position_root(k, surface, &mut hud_stack);
            self.paint_root(k, fillers);
        }
        self.cascade = cascade;
    }

    /// Lays root `k` out again where it must be: a filler in its slot, the hosted page in its rect, an engine screen
    /// or a fullscreen window over the whole screen, any other dirty root where it was.
    fn layout_root(
        &mut self,
        k: Key,
        surface: Option<Surface>,
        was_dirty: bool,
        fillers: &[(Key, Key)],
        hosted: Option<Key>,
        cascade: &mut u32,
    ) {
        let filler = fillers.iter().find(|f| f.0 == k).map(|f| f.1);
        if let Some(slot) = filler {
            // (in its slot: as wide as it, where its owner painted it)
            let sa = self.slot_at.get(&slot).cloned().unwrap_or_default();
            let s = self.scale.max(1e-3);
            let at = [sa.rect[0] / s, sa.rect[1] / s];
            let r = self.roots.entry(k).or_default();
            let width = ((sa.rect[2] - sa.rect[0]) / (s * r.density)).max(0.0);
            // (the width it was laid out to, not the one it came out at: one of its own may be narrower, and a slot
            //  narrower by a hair can wrap a line elsewhere)
            if !was_dirty && r.laid_width.is_some_and(|w| (w - width).abs() <= 1e-3) {
                // (its slot moved, scrolled with its owner, and is as wide: painted where it is now, its layout kept)
                if r.at != at {
                    r.at = at;
                    r.repaint = true;
                }
            } else {
                self.relayout_in(k, surface, [Some(width), None]);
                let r = self.roots.entry(k).or_default();
                r.at = at;
                r.dirty = true;
                r.laid_width = Some(width);
                let size = r.layout.size;
                if self.slot_size.get(&slot) != Some(&size) {
                    self.slot_size.insert(slot, size);
                    self.dirty_root_of(slot); // (its owner measures it again)
                    self.again = true;
                }
            }
        } else if Some(k) == hosted {
            let rect = self.hosted.map(|h| h.1).unwrap_or_default();
            let r = self.roots.entry(k).or_default();
            let size = [rect[2] / r.density, rect[3] / r.density];
            if !was_dirty && r.layout.size == size {
                // (moved alone, as the menu slides in: painted where it is now, its layout kept)
                if r.at != [rect[0], rect[1]] {
                    r.at = [rect[0], rect[1]];
                    r.repaint = true;
                }
            } else {
                self.relayout_in(k, surface, [Some(size[0]), Some(size[1])]);
                let r = self.roots.entry(k).or_default();
                r.at = [rect[0], rect[1]];
                r.layout.size = size;
                r.dirty = true;
            }
        } else if self.popped_out(k) {
            // (popped out: its top-left at its system window's, laid out as it was and nowhere moved; at the size the
            //  player gave its system window when they resized it, `pop_resized` marking it dirty, `relayout_avail`
            //  laying it out at `pop_size_of`)
            let r = self.roots.entry(k).or_default();
            if was_dirty || r.at != [0.0, 0.0] {
                self.relayout_in(k, surface, [None, None]);
                if let Some(r) = self.roots.get_mut(&k) {
                    r.at = [0.0, 0.0];
                    r.dirty = true;
                }
            }
        } else if matches!(
            surface,
            Some(Surface::Screen | Surface::MenuCards | Surface::ScreenOverHost | Surface::Map { .. })
        ) {
            // (an engine screen, a map root: the whole screen, laid out again when it changes or the screen does)
            let r = self.roots.entry(k).or_default();
            if was_dirty || r.layout.size != self.screen {
                self.relayout_in(k, surface, [Some(self.screen[0]), Some(self.screen[1])]);
                let r = self.roots.entry(k).or_default();
                r.at = [0.0, 0.0];
                r.layout.size = self.screen;
                r.dirty = true;
            }
        } else if was_dirty && matches!(surface, Some(Surface::Window { .. })) && self.fills_screen(k) {
            // (a fullscreen window: the whole screen, where nothing moves it)
            let d = self.roots.get(&k).map_or(1.0, |r| r.density);
            let size = self.screen.map(|v| v / d);
            self.relayout_in(k, surface, [Some(size[0]), Some(size[1])]);
            if let Some(r) = self.roots.get_mut(&k) {
                r.at = [0.0, 0.0];
                r.layout.size = size;
            }
        } else if was_dirty {
            self.relayout(k, surface, cascade);
        }
    }

    /// Root `k` placed on the screen: a World root centred above its point, as the main thread placed it; HUD roots of
    /// a region stacked (`hud_stack`), the player's region for it first.
    fn position_root(&mut self, k: &Key, surface: Option<Surface>, hud_stack: &mut HashMap<u8, f32>) {
        // (a World root: centred above its point, as the main thread placed it)
        if surface == Some(Surface::World)
            && let Some(p) = self.world.get(k).copied()
            && let Some(r) = self.roots.get_mut(k)
        {
            let size = r.layout.size;
            let at = [p.fx * self.screen[0] - size[0] * 0.5, p.fy * self.screen[1] - size[1]];
            if r.at != at {
                r.at = at;
                r.dirty = true;
            }
        }
        // (HUD roots of a region stacked; the player's region for it first)
        if let Some(Surface::Hud { region, anchor, margin, stack, .. }) = surface
            && let Some(r) = self.roots.get_mut(k)
        {
            // A screen-space replacement already includes the native HUD's placement.
            if !stack {
                if r.at != [0.0, 0.0] {
                    r.at = [0.0, 0.0];
                    r.dirty = true;
                }
                return;
            }
            let region = self.hud_places.get(k).and_then(|p| p.0).filter(|r| *r < 9).unwrap_or(region);
            let size = r.size();
            let m = f32::from(margin);
            let col = f32::from(anchor.unwrap_or(region % 3));
            let row = region / 3;
            let x = m + (self.screen[0] - 2.0 * m - size[0]) * col * 0.5;
            let used = hud_stack.entry(region).or_insert(0.0);
            let y = match row {
                0 => m + *used,
                1 => (self.screen[1] - size[1]) * 0.5 + *used,
                _ => self.screen[1] - m - size[1] - *used,
            };
            *used += size[1] + 12.0;
            if r.at != [x, y] {
                r.at = [x, y];
                r.dirty = true;
            }
        }
    }

    /// Paints root `k` again when it is dirty, and marks dirty the fillers of its slots that moved.
    fn paint_root(&mut self, k: &Key, fillers: &[(Key, Key)]) {
        if self.roots.get(k).is_some_and(|r| r.dirty || r.repaint) {
            if self.moving.contains(k) {
                self.step_root(*k);
            }
            self.repaint(*k);
            self.turn_pages(*k);
            if self.keep_in_view(*k) {
                self.repaint(*k); // (a Scroll moved to its end, to its selected child, or back inside its content)
            }
            // (its slots where they are now: their fillers follow)
            let slots = self.roots.get(k).map(|r| r.painted.slots.clone()).unwrap_or_default();
            for (id, rect, visible, scrollers, inert) in slots {
                let sk = (k.0, id);
                let now = SlotAt { rect, visible, scrollers, inert };
                let moved = self.slot_at.get(&sk) != Some(&now);
                if moved {
                    self.again |= self.slot_at.insert(sk, now).is_none();
                }
                // (painted again where it is now: `layout_root` lays it out again only when its slot's width changed;
                //  and one in a Scroll again right where it was, for its page's turn, or one's inside it, in this frame)
                for (f, s) in fillers {
                    let turns = |g: Key| self.turns_when_painted(g) && (g == *f || self.fills(*f, g));
                    if *s == sk
                        && (moved || fillers.iter().any(|g| turns(g.0)))
                        && let Some(fr) = self.roots.get_mut(f)
                    {
                        fr.repaint = true;
                    }
                }
            }
        }
    }

    /// The atlas's pages, with what changed of them, and those let go. A page let go that a kept list still draws from:
    /// that root painted again first (until no more go), so the one take has every page this frame made or changed.
    fn take_pages(&mut self) -> (Vec<crate::draw::PageInfo>, Vec<u32>) {
        let mut seen = 0;
        while self.atlas.dropped().len() > seen {
            let gone = self.atlas.dropped()[seen..].to_vec();
            seen += gone.len();
            let again: Vec<Key> = self
                .roots
                .iter()
                .filter(|(_, r)| pages_of(&r.painted).any(|p| gone.contains(&p)))
                .map(|(k, _)| *k)
                .collect();
            for k in again {
                self.repaint(k);
            }
        }
        self.atlas.take()
    }

    /// The frame: each shown root's lists and group (the exits of HUD roots after the HUD roots, the windows' last),
    /// the atlas pages and the images.
    #[allow(clippy::too_many_arguments)]
    fn build_frame(
        &mut self,
        w: u32,
        h: u32,
        order: &[Key],
        fillers: &[(Key, Key)],
        hud_end: usize,
        hosted: Option<Key>,
        pause_layers: [(u32, &DrawList); 4],
        pages: Vec<crate::draw::PageInfo>,
        dropped_pages: Vec<u32>,
    ) -> Frame {
        self.serial += 1;
        let mut f = Frame {
            width: w,
            height: h,
            serial: self.serial,
            pause_display: self.pause_body.map_or(0, |body| body.display),
            ..Frame::default()
        };
        f.list = DrawList::new();
        // Snapshots draw batches in order. Match the renderer's pause passes below floating
        // windows without changing the order in which roots are laid out and take focus.
        self.push_pause_chrome(&mut f);
        let pause = self.pause_body.and(hosted);
        if let Some(page) = pause {
            self.push_root(&mut f, &page, hosted);
        }
        for (kind, list) in pause_layers {
            if !list.batches.is_empty() {
                let first = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX);
                f.push_list(list);
                let count = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX) - first;
                let rect = if kind == root::PAUSE_BACK { list.quads[0].rect } else { [0.0; 4] };
                f.roots.push(RootGroup { kind, first, count, rect, ..RootGroup::default() });
            }
        }
        let mut ghosts_hud = false;
        let mut reticle = false;
        for (at, k) in order.iter().enumerate() {
            if at == hud_end {
                self.push_ghosts(&mut f, true);
                ghosts_hud = true;
            }
            if Some(*k) == pause || fillers.iter().any(|x| x.0 == *k) {
                continue; // Already emitted in the pause pass or in its owner's group.
            }
            // (the map cursor's reticle over the World labels and the map roots, under everything else)
            let surface = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).and_then(|n| n.mount);
            if !reticle && !matches!(surface, Some(Surface::World | Surface::Map { .. })) {
                self.push_map_cursor(&mut f);
                reticle = true;
            }
            self.push_root(&mut f, k, hosted);
        }
        if !reticle {
            self.push_map_cursor(&mut f);
        }
        if !ghosts_hud {
            self.push_ghosts(&mut f, true);
        }
        self.push_ghosts(&mut f, false);
        f.pages = pages;
        f.dropped_pages = dropped_pages;
        for (id, img) in &mut self.images {
            f.images.push(ImageInfo {
                id: *id,
                width: img.width,
                height: img.height,
                fresh: if img.uploaded { None } else { Some(Arc::clone(&img.rgba)) },
            });
            img.uploaded = true;
        }
        f.dropped_images = std::mem::take(&mut self.image_drops);
        f
    }

    fn push_pause_chrome(&self, frame: &mut Frame) {
        let Some(body) = self.pause_body else { return };
        let list = body.paint(self.hosted_alpha);
        let first = u32::try_from(frame.list.batches.len()).unwrap_or(u32::MAX);
        frame.push_list_in(&list, Some(crate::draw::intersect(body.rect, body.viewport)));
        let count = u32::try_from(frame.list.batches.len()).unwrap_or(u32::MAX) - first;
        if count > 0 {
            frame.roots.push(RootGroup { kind: root::PAUSE, first, count, ..RootGroup::default() });
        }
    }

    /// Root `k`'s lists in the frame (its fillers' inside it) and its group, and the hosted page's bar its own.
    fn push_root(&self, f: &mut Frame, k: &Key, hosted: Option<Key>) {
        let Some(r) = self.roots.get(k) else { return };
        let mark = f.list.marks();
        let first = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX);
        let pause_clip = self.pause_paint_clip(*k);
        // (the hosted page's density easing: its picture, laid out at the new density, scaled and moved from where it
        //  was, cut to the card's rect on its way)
        let easing = self.dense_now().filter(|_| Some(*k) == hosted);
        // (a map root fades with its map)
        let map_alpha = self
            .map
            .roots
            .get(k)
            .and_then(|v| self.map.views.get(usize::from(*v)).copied().flatten())
            .map(|v| v.alpha.clamp(0.0, 1.0))
            .filter(|a| *a < 0.999);
        let mut pushed = Frame::default();
        let to = if easing.is_some() || map_alpha.is_some() { &mut pushed } else { &mut *f };
        let push = |to: &mut Frame, list: &DrawList, clip: Option<[f32; 4]>| {
            let view = pause_clip.map_or(clip, |view| Some(clip.map_or(view, |r| crate::draw::intersect(r, view))));
            to.push_list_in(list, view);
        };
        push(to, &r.painted.list, None);
        let mut inside = Vec::new();
        self.fillers_in(*k, 0, &mut inside);
        for (fk, slot) in inside {
            // (cut to every slot it is in: a filler's filler to its owner's slot's view too)
            if let (Some(fr), Some(view)) = (self.roots.get(&fk), self.slot_view(slot)) {
                push(to, &fr.painted.list, Some(view));
            }
        }
        if let Some((d, p)) = easing {
            let at = r.frame(self.scale);
            let now = d.rect_at(at, p);
            let t = Transform {
                about: [at[0], at[1]],
                scale: d.scale_at(p),
                translate: [now[0] - at[0], now[1] - at[1]],
                alpha: 1.0,
            };
            pushed.list.transform_since(crate::draw::Marks::default(), &t);
            f.push_list_in(&pushed.list, Some(now));
        } else if let Some(alpha) = map_alpha {
            let t = Transform { about: [0.0; 2], scale: 1.0, translate: [0.0; 2], alpha };
            pushed.list.transform_since(crate::draw::Marks::default(), &t);
            f.push_list(&pushed.list);
        }
        if Some(*k) == hosted && self.hosted_alpha < 1.0 {
            f.list.transform_since(
                mark,
                &Transform { about: [0.0; 2], scale: 1.0, translate: [0.0; 2], alpha: self.hosted_alpha },
            );
        }
        let count = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX) - first;
        let surface = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).and_then(|n| n.mount);
        let mut g = if surface == Some(Surface::World) {
            self.world_group(*k, r.at, r.layout.size)
        } else {
            let s = self.scale;
            RootGroup {
                kind: if pause_clip.is_some() {
                    root::PAUSE
                } else if Some(*k) == hosted {
                    root::HOSTED
                } else if self.popped_out(*k) {
                    root::POPOUT
                } else if surface == Some(Surface::ScreenOverHost) {
                    root::OVER_HOSTED
                } else {
                    root::SCREEN
                },
                key: u64::from(k.0) << 32 | u64::from(k.1),
                rect: r.frame(s),
                scale: 1.0,
                alpha: 1.0,
                ..RootGroup::default()
            }
        };
        g.first = first;
        g.count = count;
        f.roots.push(g);
        // (the hosted page's top Tabs' titles: a group of their own, which its host draws in its banner)
        if Some(*k) == hosted
            && let Some(b) = self.hosted_bar
            && !r.painted.bar.is_empty()
        {
            let first = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX);
            match easing {
                // (the banner's titles at their new size fade in as the page eases)
                Some((_, p)) => {
                    let mut bar = r.painted.bar.clone();
                    let t = Transform { about: [0.0; 2], scale: 1.0, translate: [0.0; 2], alpha: p };
                    bar.transform_since(crate::draw::Marks::default(), &t);
                    f.push_list(&bar);
                }
                None => f.push_list(&r.painted.bar),
            }
            let count = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX) - first;
            f.roots.push(RootGroup {
                kind: root::HOSTED_BAR,
                key: u64::from(k.0) << 32 | u64::from(k.1),
                rect: b,
                scale: 1.0,
                alpha: 1.0,
                first,
                count,
                ..RootGroup::default()
            });
        }
    }

    /// The built-in map cursor's reticle, while it is on and the pause map is up: a group of its own, uncut, in the
    /// theme's focus colour outlined in its shade, faded with the map ([`crate::map::cursor_reticle`]).
    fn push_map_cursor(&self, f: &mut Frame) {
        let Some(v) = self.map.views[usize::from(crate::map::view::PAUSE)] else { return };
        let Some(c) = v.cursor else { return };
        #[allow(clippy::cast_precision_loss)]
        let p = [c[0] * self.size[0] as f32, c[1] * self.size[1] as f32];
        let ink = self.theme.color(crate::style::Color::Token(crate::style::ColorToken::Focus));
        let shade = self.theme.color(crate::style::Color::Token(crate::style::ColorToken::Shade));
        let list = crate::map::cursor_reticle(p, self.scale, ink, shade, v.alpha);
        let first = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX);
        f.push_list(&list);
        let count = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX) - first;
        let r = crate::map::RETICLE[0] * self.scale * 1.2;
        f.roots.push(RootGroup {
            kind: root::SCREEN,
            key: u64::MAX,
            rect: [p[0] - r, p[1] - r, p[0] + r, p[1] + r],
            scale: 1.0,
            alpha: 1.0,
            first,
            count,
            ..RootGroup::default()
        });
    }

    /// The exits playing of HUD roots (`hud`) or of windows, each its last list as its exit has it now.
    fn push_ghosts(&self, f: &mut Frame, hud: bool) {
        let s = self.scale;
        for g in self.ghosts.iter().filter(|g| g.hud == hud && !(hud && self.hud_hidden)) {
            let about = [(g.rect[0] + g.rect[2]) * 0.5, (g.rect[1] + g.rect[3]) * 0.5];
            let t = Transform {
                about,
                scale: g.now.scale,
                translate: [g.now.translate[0] * s, g.now.translate[1] * s],
                alpha: g.now.opacity,
            };
            let mut list = g.list.clone();
            list.transform_since(crate::draw::Marks::default(), &t);
            let first = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX);
            f.push_list(&list);
            let count = u32::try_from(f.list.batches.len()).unwrap_or(u32::MAX) - first;
            f.roots.push(RootGroup {
                kind: root::SCREEN,
                key: u64::from(g.key.0) << 32 | u64::from(g.key.1),
                rect: t.rect(g.rect),
                scale: 1.0,
                alpha: 1.0,
                first,
                count,
                ..RootGroup::default()
            });
        }
    }

    fn serial_frame_ok(&self) -> bool {
        self.work.frames > 0
    }

    fn caret_on_at(&self, t: f32) -> bool {
        let _ = self;
        (t * 2.0).floor().rem_euclid(2.0) < 1.0
    }

    fn caret_on(&self) -> bool {
        self.caret_on_at(self.caret_t)
    }

    /// The system cursor's shape for the pointer at `p` (`input::cursor`): what a press there would do, as
    /// [`Self::left_press`] decides it; a node's own `cursor` over its kind's. The arrow in the keys' and the
    /// controller's mode and with the pointer away.
    fn cursor_at(&self, input: &Input) -> u32 {
        use crate::input::cursor as c;
        if self.ring || !input.has(flag::POINTER_IN) {
            return c::DEFAULT;
        }
        let own = |k: Key| self.hit(k).and_then(|h| h.props.cursor);
        match self.widgets.drag {
            Some(Drag::Move(..)) => return c::MOVE,
            Some(Drag::Resize(..)) => return c::NWSE_RESIZE,
            Some(Drag::Slider(k) | Drag::Compare(k)) => return own(k).unwrap_or(c::EW_RESIZE),
            Some(Drag::Scroll(..) | Drag::PopupBar(..)) => return c::DEFAULT,
            Some(Drag::Reorder) => return c::MOVE,
            None => {}
        }
        let p = input.pointer;
        if self.popup_hit_at().is_some_and(|r| inside(r, p)) {
            return c::POINTER; // (an open dropdown's options)
        }
        let Some(w) = self.window_at(p) else { return self.map_cursor_at(p) };
        // (a window's frame; of the hosted pages, a debug page's title bar and close box alone)
        let hosted = self.hosted.is_some_and(|h| h.0 == w);
        if !hosted || self.has_title_bar(w) {
            let s = self.scale_of(w);
            let frame = self.window_frame(w).unwrap_or_default();
            let bar = self.title_bar(w).filter(|_| self.has_title_bar(w));
            if bar.is_some_and(|b| inside(Self::close_of(b), p)) || self.pop_box(w).is_some_and(|b| inside(b, p)) {
                return c::POINTER; // (its close box, its pop-out box)
            }
            if bar.is_some_and(|b| inside(b, p)) {
                return c::DEFAULT;
            }
            if self.has_grip(w) && inside([frame[2] - GRIP * s, frame[3] - GRIP * s, frame[2], frame[3]], p) {
                return c::NWSE_RESIZE;
            }
        }
        if self.scrollbar_at(w, p).is_some() {
            return c::DEFAULT;
        }
        if let Some(h) = self.top_hit(w, p, &|h| h.pointer_target() || h.props.cursor.is_some()) {
            if self.reorder_handle(&h) {
                return c::MOVE;
            }
            if let Some(own) = h.props.cursor {
                return own;
            }
            return match h.kind {
                _ if h.props.disabled => c::DEFAULT,
                Kind::TextInput => c::TEXT,
                Kind::Compare => c::EW_RESIZE,
                Kind::Canvas | Kind::Scroll => c::DEFAULT,
                _ => c::POINTER,
            };
        }
        // (a row's name: a click there presses a checkbox beside it, as its label)
        match self.labelled_at(w, p).and_then(|k| self.hit(k)) {
            Some(h) if h.kind == Kind::Pressable => h.props.cursor.unwrap_or(c::POINTER),
            _ => c::DEFAULT,
        }
    }

    /// The control whose help shows (the focused one, or with the pointer the one under it) told to the Boxes of its
    /// root, and of the root before, that asked (`onHelp`), when it changes.
    fn tell_help(&mut self) {
        let now = self
            .help_over
            .filter(|_| !self.ring)
            .or_else(|| self.window_focus.and(self.focus))
            .filter(|&k| !self.pause_body.is_some_and(|body| body.input_page.is_none() && self.in_pause_body(k)))
            .map(|k| (k, self.input_visit(k)));
        let mut new = std::mem::take(&mut self.help_new);
        let owed = std::mem::take(&mut self.help_owed);
        // (read where they are: nothing is copied on a frame where nothing changed)
        let (label, help) = now
            .and_then(|(k, _)| self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)))
            .map_or(("", ""), |n| (n.props.label.as_deref().unwrap_or(""), n.props.help.as_deref().unwrap_or("")));
        if now == self.helped && self.helped_texts.0 == label && self.helped_texts.1 == help {
            // (no change: only a Box that came to ask since, in the root of the control shown, is told it; one
            //  elsewhere has nothing to hear yet. One the full queue has no room for waits for the next frame)
            if let Some(((serial, id), visit)) = now
                && let Some(d) = self.mods.get(&serial)
            {
                let root = d.root_of(id);
                let events = &mut self.events;
                new.retain(|&(s, box_id)| {
                    let asks = s == serial
                        && d.nodes.get(&box_id).is_some_and(|n| n.props.want & want::HELP != 0)
                        && d.root_of(box_id) == root;
                    if !asks {
                        return false;
                    }
                    if events.len() >= crate::caps::EVENTS {
                        return true;
                    }
                    let payload = Payload::Help(label.to_owned(), help.to_owned());
                    events.push(Event { mod_serial: s, node: box_id, kind: Ev::Help, payload, pause_visit: visit });
                    false
                });
                self.help_new = new;
            }
            self.help_owed = tell_owed(&self.mods, &mut self.events, owed, now, (label, help), &[]);
            return;
        }
        // (another control, or the same one's label or help changed while the player stays at it: a SettingRow's
        //  follows the option chosen and its lock)
        let was = std::mem::replace(&mut self.helped, now);
        self.helped_texts = (label.to_owned(), help.to_owned());
        let mut told = Vec::new();
        let mut skipped = Vec::new();
        for (k, visit) in [was, now].into_iter().flatten() {
            let Some(d) = self.mods.get(&k.0) else { continue };
            let root = d.root_of(k.1);
            // (the root's: what shows now when it is the root now's control is in, else nothing)
            let shows = now.filter(|(w, _)| w.0 == k.0 && d.root_of(w.1) == root);
            let ((label, help), pause_visit) =
                if let Some((_, active)) = shows { ((label, help), active) } else { (("", ""), visit) };
            for (id, n) in &d.nodes {
                if n.props.want & want::HELP != 0 && d.root_of(*id) == root && !told.contains(&(k.0, *id)) {
                    told.push((k.0, *id));
                    if self.events.len() < crate::caps::EVENTS {
                        let payload = Payload::Help(label.to_owned(), help.to_owned());
                        self.events.push(Event { mod_serial: k.0, node: *id, kind: Ev::Help, payload, pause_visit });
                    } else {
                        // (no room: told what its root shows once there is, under the visit it would have had)
                        skipped.push(((k.0, *id), pause_visit));
                    }
                }
            }
        }
        let mut owed = tell_owed(&self.mods, &mut self.events, owed, now, (label, help), &told);
        owed.extend(skipped);
        self.help_owed = owed;
    }

    fn finish_output(&mut self, input: &Input) {
        self.tell_help();
        let mut f = 0;
        let pause = input.host.as_ref().filter(|h| h.pause_page.is_some()).and(self.hosted).map(|h| h.0);
        let window = self.window_at(input.pointer);
        let covered = self.pause_footer.covers(input.pointer) && !self.over_floating(window, input.pointer);
        let over_footer = covered && self.pause_footer.hit(input.pointer);
        let over = over_footer || window.is_some();
        if over && input.has(flag::POINTER_IN) {
            f |= out::POINTER_OVER;
        }
        if let Some(k) = self.window_focus {
            // The game routes its own controls to a hosted pause page. Holding input here would
            // prevent the game from receiving the tab turns and the button that closes the pause menu.
            let pause_routes_input = pause == Some(k) && self.editor.is_none() && self.widgets.listening.is_none();
            f |= if pause_routes_input || self.passes_input(k) { out::PASS_INPUT } else { out::FOCUS };
            // (the player plays on beside a popped-out window: a click in it takes the keys, never the controller)
            if self.popped_out(k) && !self.listens_pad() {
                f |= out::LEAVES_PAD;
            }
        }
        let mut ime = [0.0; 4];
        if let Some((k, e, _)) = &self.editor {
            f |= out::TEXT | out::ANIMATING;
            if let Some(h) = self.hit(*k) {
                let c = e.caret_rect();
                let s = self.scale_of(*k);
                ime = [h.rect[0] + c[0] * s, h.rect[1] + c[1] * s, h.rect[0] + c[2] * s, h.rect[1] + c[3] * s];
            }
        }
        if !self.ring {
            f |= out::POINTER;
        }
        if self.ring && input.has(flag::PAD) {
            f |= out::PAD;
        }
        if self.widgets.popup.is_some() {
            f |= out::DROPDOWN;
        }
        if self.widgets.listening.is_some() {
            f |= out::LISTENS;
            if self.listens_pad() {
                f |= out::LISTENS_PAD;
            }
        }
        #[allow(clippy::float_cmp)]
        if self.widgets.popup.is_some_and(|pp| pp.moving()) {
            f |= out::ANIMATING;
        }
        #[allow(clippy::float_cmp)]
        if self.widgets.drag.is_some()
            || self.reorder_moving()
            || self.bar_in != self.bar_to
            || self.widgets.banner.as_ref().is_some_and(paint::BannerTabs::moving)
            || !self.widgets.easing.is_empty()
            || !self.animating.is_empty()
            || !self.ghosts.is_empty()
            || !self.lifetimes.is_empty()
            || self.dense.is_some()
            || self.pop_sized.values().any(|e| e.tell_at.is_some())
        {
            f |= out::ANIMATING;
        }
        // (the focused control's name and help, for a host that shows them: the Insert menu's help box; while the pointer
        //  is the input, those of the row under it)
        let props_of = |k: Key| self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| Arc::clone(&n.props));
        let props = self.window_focus.and(self.focus).and_then(props_of);
        let helped = self.help_over.filter(|_| !self.ring).and_then(props_of).or_else(|| props.clone());
        let copy = self.copied.take().or_else(|| self.out.copy.take());
        f |= std::mem::take(&mut self.host_asks) | (self.out.flags & (out::BACK | out::CLOSE));
        let reuse = std::mem::take(&mut self.out.hits);
        let mut hits = self.window_hits(reuse, pause, f & out::FOCUS != 0);
        let pause_hits = self.pause_body.filter(|b| b.input_page.is_some() && !input.pause_stalled()).map(|body| {
            let first = hits.len();
            if let Some(frame) = pause.and_then(|k| self.window_frame(k)).or_else(|| self.blank_pause_frame()) {
                hits.push(frame);
            }
            hits.extend(self.pause_footer.hit_rects());
            crate::input::PauseHits { display: body.display, visit: body.input_page, first }
        });
        let pause_actions = self.pause_footer.take_presses();
        let pause_navigation = self.out.pause_navigation.take();
        let pause_cancelled = self.out.pause_cancelled.take();
        let (footer_page, footer_label) = self.pause_footer.focus().unzip();
        self.out = Output {
            pause_actions,
            // Report the picture just painted. A newly mounted window can cover a shortcut
            // before the next tick's controller routing sees its frame.
            pause_covered_actions: self.pause_footer.covered_actions(self.floating_covers()),
            pause_footer_extent: self.pause_body.and_then(|body| Some((body.display, self.pause_footer.extent()?))),
            pause_navigation,
            pause_cancelled,
            pause_footer_focus: footer_page,
            flags: f,
            ime_rect: ime,
            cursor: if over_footer && !self.ring {
                crate::input::cursor::POINTER
            } else if covered {
                crate::input::cursor::DEFAULT
            } else {
                self.cursor_at(input)
            },
            copy,
            label: helped.as_ref().and_then(|p| p.label.clone()),
            help: helped.as_ref().and_then(|p| p.help.clone()),
            focus: footer_label.map(Arc::from).or_else(|| props.as_ref().and_then(|p| focus_name(p))),
            hints: self.hints_in(),
            focused: footer_page.is_some() || self.window_focus.and(self.focus).is_some(),
            compacts: self.compacts,
            popouts: self.pop_asks(),
            theme_resets: self.theme_resets,
            hits,
            pause_hits,
            pause_capture: self
                .editor
                .as_ref()
                .map(|e| e.0)
                .or(self.widgets.listening)
                .and_then(|k| self.input_visit(k)),
            seen: input.serial,
            // (this tick's over those no output took yet)
            map_cursor: match (self.out.map_cursor.take(), self.map_feed.take()) {
                (Some(a), Some(b)) => Some(a.then(b)),
                (a, b) => b.or(a),
            },
        };
    }

    /// The windows popped out that are mounted, as the host is to show them: their size and title bar in virtual px of
    /// their own (the system window's pixels are these times its scale).
    fn pop_asks(&self) -> Vec<PopoutAsk> {
        let mut asks: Vec<PopoutAsk> = self
            .pop_want
            .keys()
            .filter_map(|k| {
                let r = self.roots.get(k).filter(|_| !self.widgets.closed.get(k).copied().unwrap_or(false))?;
                let d = self.mods.get(&k.0)?;
                // (its own density, not the system window's scale: what it is laid out at, over that scale)
                let own = self.pop_own(*k);
                let size = r.layout.size.map(|v| v * own);
                let node = d.nodes.get(&k.1);
                let title = node.and_then(|n| n.props.title.clone());
                Some(PopoutAsk {
                    key: u64::from(k.0) << 32 | u64::from(k.1),
                    title: Arc::from(match title {
                        Some(t) => format!("{}: {t}", d.name),
                        None => d.name.to_string(),
                    }),
                    size,
                    drag: [0.0, 0.0, (size[0] - 2.0 * TITLE_BAR * own).max(0.0), TITLE_BAR * own],
                    on_top: node.is_some_and(|n| n.props.pop_out_on_top),
                    size_gen: self.pop_sized.get(k).map_or(0, |e| e.size_gen),
                })
            })
            .collect();
        asks.sort_by_key(|a| a.key);
        asks
    }

    /// The nearest `hints` from the focused control up to its root, else the hosted page's root's; a `"grab"` one by
    /// the input's mode (the controller's Y, else its keys).
    fn hints_in(&self) -> Option<Arc<[crate::ops::Hint]>> {
        let hints = self.hints_given()?;
        if !self.pad || !hints.iter().any(|h| h.grab) {
            return Some(hints);
        }
        Some(
            hints
                .iter()
                .map(|h| {
                    let mut h = h.clone();
                    if h.grab {
                        (h.action, h.key_name) = (Action::Compact, None);
                    }
                    h
                })
                .collect(),
        )
    }

    fn hints_given(&self) -> Option<Arc<[crate::ops::Hint]>> {
        let from = self.window_focus.and(self.focus).or(self.hosted.map(|h| h.0))?;
        let doc = self.mods.get(&from.0)?;
        let mut id = from.1;
        for _ in 0..crate::caps::DEPTH {
            let n = doc.nodes.get(&id)?;
            if let Some(h) = &n.props.hints {
                return Some(Arc::clone(h));
            }
            if n.parent == 0 {
                break;
            }
            id = n.parent;
        }
        None
    }

    /// A root laid out in `avail` (virtual px; a filler, the hosted page), its place left as it is.
    fn relayout_in(&mut self, k: Key, surface: Option<Surface>, avail: [Option<f32>; 2]) {
        let at = self.roots.get(&k).map_or([0.0; 2], |r| r.at);
        self.relayout_avail(k, surface, &mut 0, avail);
        if let Some(r) = self.roots.get_mut(&k) {
            r.at = at;
        }
    }

    /// The Insert positions belong to its hosted page, the slots it contains and the engine's bar over it.
    fn glyphs_for_root(&self, k: Key, surface: Option<Surface>) -> u32 {
        if self.glyphs == self.gameplay_glyphs {
            return self.glyphs;
        }
        if self.hosted.is_some_and(|(page, _)| {
            k == page
                || surface == Some(Surface::ScreenOverHost)
                || (self.filler_of.contains_key(&k) && self.fills(page, k))
        }) {
            self.glyphs
        } else {
            self.gameplay_glyphs
        }
    }

    fn relayout(&mut self, k: Key, surface: Option<Surface>, cascade: &mut u32) {
        self.relayout_avail(k, surface, cascade, [None, None]);
    }

    // Suppress the automatic pointer ring in a field. Its controls can still use their own hover styles.
    fn visual_hover(doc: &ModDoc, hover: Option<Key>) -> Option<Key> {
        let key = hover.filter(|k| k.0 == doc.serial)?;
        let mut id = key.1;
        for _ in 0..crate::caps::DEPTH {
            let n = doc.nodes.get(&id)?;
            if n.props.focus_row {
                return None;
            }
            if n.parent == 0 {
                break;
            }
            id = n.parent;
        }
        Some(key)
    }

    fn relayout_avail(&mut self, k: Key, surface: Option<Surface>, cascade: &mut u32, avail: [Option<f32>; 2]) {
        let bar_tabs = self.bar_of(k).map(|b| b.0);
        let glyphs = self.glyphs_for_root(k, surface);
        let density = self.roots.get(&k).map_or(1.0, |r| r.density);
        // (a popped-out window the player resized: at its system window's size)
        let root_size = self.pop_size_of(k);
        let fills_screen = self.fills_screen(k);
        self.fonts.set_density(density);
        // (a window resized by its grip: that size while its mod's width and height are the ones it was resized
        //  against; its mod taking that size as its own (onResize's, written back) is the same size, now against
        //  those; any other size from its mod retires it, so going back to the old props does not bring it back)
        let geometry = self.geometry(k);
        let resized = match (surface, self.widgets.places.get_mut(&k), geometry) {
            (Some(Surface::Window { .. }), Some(pl), Some(props)) if pl.w > 0.0 => {
                if props[2..] == [Some(pl.w), Some(pl.h)] {
                    // (its place, then, holds as it did: the window is not re-centred)
                    pl.against[2..].copy_from_slice(&props[2..]);
                }
                if pl.size_holds(props) {
                    Some([pl.w, pl.h])
                } else {
                    (pl.w, pl.h) = (0.0, 0.0);
                    None
                }
            }
            _ => None,
        };
        let states = self.node_states(k.0);
        let Some(doc) = self.mods.get_mut(&k.0) else { return };
        let serial = doc.serial;
        let widgets = &self.widgets;
        let state = move |id: u32| states.of(id);
        let pending = |id: u32| widgets.pending.get(&(serial, id)).copied();
        let tab = |id: u32, p: &crate::ops::NodeProps| widgets.tab_of((serial, id), p);
        let sizes = &self.slot_size;
        let slot = |id: u32| sizes.get(&(serial, id)).copied();
        let anims = &self.anims;
        let sizing = |id: u32| anims.get(&(serial, id)).and_then(NodeAnim::sizing);
        // (the start-up screen's words are read before the menu can be opened for the way back: with a mod's theme it
        //  is drawn in the built-in one)
        let builtin = self.chosen >= BUILTIN_THEMES && &*doc.id == "engine:startup";
        let mut cx = LayoutCx {
            theme: &self.theme,
            builtin,
            fonts: &mut self.fonts,
            texts: &mut self.texts,
            scale: self.scale * density,
            state: &state,
            tab: &tab,
            slot: &slot,
            bar_tabs,
            sizing: &sizing,
            glyphs,
            tab_keys: &self.tab_keys,
            prompt_icons: self.prompt_icons.as_deref(),
            pending: &pending,
            resized,
            root_size,
            fills_screen,
        };
        let rt = &mut self.roots.entry(k).or_default().tree;
        let lay = layout::layout_root(doc, k.1, avail, &mut cx, rt);
        self.work.layouts += 1;
        let at = match surface {
            Some(Surface::Window { .. }) => {
                let p = doc.nodes.get(&k.1).map(|n| Arc::clone(&n.props));
                let size = lay.size.map(|v| v * density);
                let place = self.widgets.places.get(&k).copied();
                let mut at = [(self.screen[0] - size[0]) * 0.5, (self.screen[1] - size[1]) * 0.5];
                if let Some(p) = &p {
                    if let Some(d) = p.dock {
                        let rtl = lay.nodes.first().is_some_and(|n| n.inh.direction == Direction::Rtl);
                        at = match (d, rtl) {
                            (crate::ops::Dock::Top, _) => [at[0], 24.0],
                            (crate::ops::Dock::Bottom, _) => [at[0], self.screen[1] - size[1] - 24.0],
                            (crate::ops::Dock::Start, false) | (crate::ops::Dock::End, true) => [24.0, at[1]],
                            _ => [self.screen[0] - size[0] - 24.0, at[1]],
                        };
                    } else if p.x.is_some() || p.y.is_some() {
                        at = [p.x.unwrap_or(at[0]), p.y.unwrap_or(at[1])];
                    } else {
                        let slot = self.roots.get(&k).map_or_else(
                            || {
                                *cascade = (*cascade + 1) % 6;
                                *cascade
                            },
                            |_| 0,
                        );
                        #[allow(clippy::cast_precision_loss)]
                        let off = slot as f32 * 40.0;
                        at = [at[0] + off, at[1] + off];
                    }
                    if let Some(pl) = place
                        && pl.against == [p.x, p.y, p.width, p.height]
                    {
                        at = [pl.x, pl.y];
                    }
                }
                [
                    at[0].clamp(0.0, (self.screen[0] - 80.0).max(0.0)),
                    at[1].clamp(0.0, (self.screen[1] - TITLE_BAR).max(0.0)),
                ]
            }
            _ => self.roots.get(&k).map_or([0.0, 0.0], |r| r.at),
        };
        let chrome =
            self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| (n.props.no_title_bar, n.props.pop_out));
        let r = self.roots.entry(k).or_default();
        r.layout = lay;
        r.at = at;
        r.surface = surface;
        (r.titled, r.poppable) = chrome.map_or((true, false), |(no_bar, pop)| (!no_bar, !no_bar && pop));
        if self.retarget(k) {
            // (laid out at the size it eases from, not at the one it eases to)
            self.relayout_avail(k, surface, cascade, avail);
        }
    }

    /// Paints root `k` again ([`Self::paint_lists`]), and keeps the glyphs it found no atlas room for.
    fn repaint(&mut self, k: Key) {
        let mark = self.atlas.miss_mark();
        self.paint_lists(k);
        let short = self.atlas.misses_since(mark);
        if let Some(r) = self.roots.get_mut(&k) {
            r.short = short;
        }
    }

    fn paint_lists(&mut self, k: Key) {
        let bar = self.bar_of(k);
        let popout = match self.pop_box(k) {
            None => 0,
            Some(_) if self.pop_want.contains_key(&k) => 2,
            Some(_) => 1,
        };
        let Some(doc) = self.mods.get(&k.0) else { return };
        let Some(r) = self.roots.get(&k) else { return };
        let glyphs = self.glyphs_for_root(k, r.surface);
        let s = self.scale;
        self.fonts.set_density(r.density);
        // (lit in the root it is in)
        let here = self.focus.filter(|f| f.0 == k.0 && doc.root_of(f.1) == k.1);
        let focus = here.and_then(|_| self.lit_focus()).map(|f| (f.1, self.ring));
        // (its row: the nearest focusRow Box it is in, in the keys' and the pad's mode)
        // (its row: the nearest focusRow Box it is in; else, by default for every page and window, the nearest row-wise
        //  Box, at most three up, whose first child is a Text (a label beside its control: a settings row however it is
        //  built). In the keys' and the pad's mode alone)
        let focus_row = focus.filter(|f| f.1).and_then(|(f, _)| {
            let mut id = doc.nodes.get(&f)?.parent;
            let mut labelled = None;
            for depth in 0..crate::caps::DEPTH {
                let n = doc.nodes.get(&id)?;
                if n.props.focus_row {
                    return Some(id);
                }
                if labelled.is_none() && depth < 3 && n.kind == Kind::Box && Self::label_row(doc, &r.layout, id) {
                    labelled = Some(id);
                }
                if n.parent == 0 {
                    break;
                }
                id = n.parent;
            }
            labelled
        });
        if here.is_some() {
            self.lit_row = focus_row.map(|r| (k.0, r));
        }
        // (a row of more than one control (a binding's two keys): the row lit, the focused control's ring too; a focusEnter
        //  one's only once it is entered)
        let whole =
            |row: u32| doc.nodes.get(&row).is_some_and(|n| n.props.focus_enter) && self.entered != Some((k.0, row));
        let row_multi = focus_row.filter(|row| !whole(*row)).is_some_and(|row| {
            let mut n = 0;
            let mut at = vec![row];
            while let Some(id) = at.pop() {
                if let Some(x) = doc.nodes.get(&id) {
                    if x.kind.focusable() {
                        n += 1;
                    }
                    at.extend(x.children.iter().copied());
                }
                if n > 1 || at.len() > 256 {
                    break;
                }
            }
            n > 1
        });
        let caret_on = self.caret_on();
        let mut map_anchors = HashMap::new();
        let map = self.map_paint(k, &mut map_anchors);
        let popup_room = self.widgets.popup.map(|pp| self.popup_room(pp.key));
        let editor = match &mut self.editor {
            Some((ek, e, _)) if ek.0 == k.0 => Some((ek.1, e)),
            _ => None,
        };
        let title = match r.surface {
            Some(Surface::Window { .. }) => {
                let t = doc.nodes.get(&k.1).and_then(|n| n.props.title.clone());
                Some(match t {
                    Some(t) => format!("{}: {t}", doc.name),
                    None => doc.name.to_string(),
                })
            }
            _ => None,
        };
        let mut cx = PaintCx {
            theme: &self.theme,
            fonts: &mut self.fonts,
            atlas: &mut self.atlas,
            texts: &mut self.texts,
            canvases: &mut self.canvases,
            scale: s * r.density,
            origin: [r.at[0] * s, r.at[1] * s],
            widgets: &self.widgets,
            focus,
            focus_row,
            row_multi,
            inert: self.filler_of.get(&k).and_then(|s| self.slot_at.get(s)).is_some_and(|s| s.inert),
            banner: self.hosted_action.filter(|_| self.hosted.is_some_and(|h| h.0 == k)),
            editor,
            caret_on,
            glyphs,
            tab_keys: &self.tab_keys,
            prompt_icons: self.prompt_icons.as_deref(),
            title,
            popout,
            bar,
            looks: &self.anims,
            hover: Self::visual_hover(doc, self.hover).map(|h| (h.1, self.hover_tab)),
            pointer: !self.ring,
            pointer_at: self.pointer_at,
            field_hover: self.hover.filter(|h| h.0 == k.0).map(|h| (h.1, self.hover_part)),
            popup: self.widgets.popup.filter(|pp| pp.key.0 == k.0).map(|pp| paint::PopupPaint {
                id: pp.key.1,
                scroll: pp.scroll,
                room: popup_room.unwrap_or_default(),
                cursor: pp.cursor,
            }),
            map,
        };
        let mut painted = paint::paint_root(&r.layout, doc, &mut cx);
        if self.hosted.is_some_and(|h| h.0 == k) {
            self.widgets.banner = painted.banner.take();
        }
        self.work.paints += 1;
        let mut was_auto: Vec<u32> = Vec::new();
        if let Some(r) = self.roots.get_mut(&k) {
            was_auto = r.painted.hits.iter().filter(|h| asks_focus(h)).map(|h| h.id).collect();
            for (id, o) in &painted.tab_offs {
                self.widgets.tab_off.insert((k.0, *id), *o);
            }
            r.painted = painted;
            r.dirty = false;
            r.repaint = false;
            // (a slot it does not show now has no place, nor have its fillers: before the focus looks for a control)
            let (before, slots) = (self.slot_at.len(), &r.painted.slots);
            self.slot_at.retain(|s, _| {
                s.0 != k.0
                    || slots.iter().any(|x| x.0 == s.1)
                    || (doc.nodes.contains_key(&s.1) && doc.root_of(s.1) != k.1)
            });
            self.again |= self.slot_at.len() != before;
        }
        if self.hosted.is_some_and(|h| h.0 == k) {
            self.pause_coverage.get_mut().take();
        }
        // A passInput window leaves navigation with the page. A focused window keeps it, even
        // when its mod mounts or refreshes the page in the same tick.
        if (self.pause_body.is_some() && self.passes_input(k))
            || (self.hosted.is_some_and(|h| h.0 == k) && self.pause_window_focused())
        {
            self.want_focus.retain(|w| w.0 != k);
            return;
        }
        // Keep the focus request through the slide. A partially exposed page can show
        // a fallback button before its requested autoFocus control enters the viewport.
        if self.hosted.is_some_and(|h| h.0 == k) && self.pause_body.is_some_and(|body| body.input_page.is_none()) {
            return;
        }
        // Auto-focus and first focus must use the same clipping as explicit navigation.
        let visible = self.pause_clip(k).and_then(|clip| {
            let mut hits = self.roots.get(&k)?.painted.hits.clone();
            self.clip_pause_hits(&mut hits, clip, false, Some(k));
            Some(hits)
        });
        // (a tab the player switched to: its first control takes the focus once its panel shows, with the fillers of its
        //  slot in it: the player's row may be one of theirs)
        let waits = self.window_focus == Some(k) && self.fillers_come(k);
        let left_comes = waits && self.hidden_focus.iter().any(|f| self.comes_with(k, *f));
        if waits && self.tab_focus.is_some() {
            self.focus_waits = Some(k);
        } else if self.window_focus == Some(k) {
            self.focus_new_tab(k);
        }
        // (a root that stays open: the focused control gone (a page swapped for a question in the same hosted page),
        //  or an autoFocus control new in it while the focus is the root's (a link Back came to, a question's
        //  default): that autoFocus control takes the focus, as it would have as the window opened)
        let ours = match self.focus {
            // A pause page and its windows may share a mod. Only the focused root and its
            // eligible slot fillers below can accept automatic focus.
            Some(f) => f.0 == k.0 && (self.pause_body.is_none() || self.window_focus == Some(k)),
            None => self.window_focus == Some(k) || self.hosted.is_some_and(|h| h.0 == k),
        };
        let lost = match self.focus {
            Some(f) => ours && self.hit(f).is_none(),
            None => ours,
        };
        // (a filler of a slot of the focused window's own tree (the Mods tab in the menu's page): its controls join that
        //  window's focus, so an autoFocus control new in it takes the focus from the window's own controls too (a
        //  search's result that led there), never while a text is typed. Longshot's own fillers alone: another mod's
        //  could pull the player's focus to its button. Not a filler of a filler's slot (a mod's page
        //  inside the Mods tab), and only a new autoFocus: nothing else of the window's focus is its to give)
        let joins = !ours && self.editor.is_none() && self.fills_focused_window(k);
        if (ours || joins) && !self.want_focus.iter().any(|w| w.0 == k) {
            let auto = self.roots.get(&k).and_then(|r| {
                let hits = visible.as_deref().unwrap_or(&r.painted.hits);
                hits.iter()
                    .find(|h| asks_focus(h) && !was_auto.contains(&h.id))
                    .or_else(|| if lost { hits.iter().find(|h| asks_focus(h)) } else { None })
                    .map(|h| h.id)
            });
            // (none asks: a page come back to, the control it had; else its first control past a tab strip and its title
            //  and Back, the new page's first row after a tab switch)
            if let Some(id) = auto {
                if self.focus != Some((k.0, id)) {
                    self.set_focus(Some((k.0, id)));
                }
            } else if lost && left_comes && self.focus.is_some() {
                // (a question over the row it was on, gone)
                self.focus_waits = Some(k);
            } else if let Some(to) = if lost { self.remembered(k) } else { None } {
                self.set_focus_still(to);
            } else if lost && self.focus.is_some() {
                let first = self.roots.get(&k).and_then(|r| first_of(visible.as_deref().unwrap_or(&r.painted.hits)));
                if let Some((_, id)) = first {
                    self.set_focus(Some((k.0, id)));
                }
            }
        }
        // (a window that asked for the focus as it opened takes it now it has controls; painted with none yet, as the
        //  menu's "Loading…" is, it takes the window's focus and keeps its ask for the first control that shows, unless
        //  the focus went elsewhere meanwhile)
        if let Some(i) = self.want_focus.iter().position(|w| w.0 == k) {
            let took = self.want_focus[i].1;
            // (a tab bar's titles, taken while they were all it had, hold the ask until a control shows)
            let on_titles = self.focus.and_then(|f| self.hit(f)).is_some_and(|h| h.kind == Kind::Tabs);
            if took
                && (self.window_focus != Some(k)
                    || (!on_titles && self.focus.is_some_and(|f| f.0 == k.0 && self.hit(f).is_some())))
            {
                self.want_focus.remove(i);
                return;
            }
            let asked = self
                .roots
                .get(&k)
                .is_some_and(|r| visible.as_deref().unwrap_or(&r.painted.hits).iter().any(asks_focus));
            // Navigation can unlock before the incoming page finishes fading in.
            if !asked
                && visible.is_some()
                && self.hosted_alpha < 1.0
                && self.roots.get(&k).is_some_and(|r| r.painted.hits.iter().any(asks_focus))
            {
                return;
            }
            self.focus_window(k);
            if !asked && let Some(to) = self.remembered(k) {
                self.want_focus.remove(i);
                self.set_focus_still(to);
                return;
            }
            let first = self.roots.get(&k).and_then(|r| {
                let hits = visible.as_deref().unwrap_or(&r.painted.hits);
                hits.iter()
                    .find(|h| asks_focus(h))
                    .or_else(|| {
                        // (a List takes the focus as the D-pad's walk does: its rows are its own. A tab bar's titles only
                        //  when there is nothing else: Up from its panel's first control reaches them. A search over the
                        //  rows only when there is not that either: while the rows are not drawn yet, the titles hold
                        //  the ask)
                        let takes = |h: &&Hit| {
                            (h.kind.focusable() && !h.props.disabled && !h.props.banner) || h.kind == Kind::List
                        };
                        let mine = |h: &&Hit| takes(h) && h.kind != Kind::Tabs;
                        hits.iter()
                            .find(|h| mine(h) && !h.is_heading())
                            .or_else(|| hits.iter().find(|h| mine(h) && !h.is_search()))
                            .or_else(|| hits.iter().find(|h| takes(h) && h.kind == Kind::Tabs))
                            .or_else(|| hits.iter().find(takes))
                    })
                    .map(|h| (h.id, h.kind == Kind::Tabs))
            });
            match first {
                Some((id, titles)) => {
                    if titles {
                        self.want_focus[i].1 = true;
                    } else {
                        self.want_focus.remove(i);
                    }
                    self.set_focus(Some((k.0, id)));
                }
                None => self.want_focus[i].1 = true,
            }
        }
    }

    /// Window `k`, as laid out, keeps its bottom-right on the screen: its top-left moves in when it is drawn past it.
    fn keep_grip_on_screen(&mut self, k: Key) -> bool {
        let Some(r) = self.roots.get(&k) else { return false };
        let d = r.density;
        let at = r.at;
        let size = [r.layout.size[0] * d, r.layout.size[1] * d];
        let to = [0, 1].map(|i| at[i].min(self.screen[i] - size[i]).max(0.0));
        if (0..2).all(|i| (to[i] - at[i]).abs() < 0.01) {
            return false;
        }
        if let Some(pl) = self.widgets.places.get_mut(&k) {
            pl.x = to[0];
            pl.y = to[1];
        }
        if let Some(r) = self.roots.get_mut(&k) {
            r.at = to;
            r.dirty = true;
        }
        true
    }

    fn settle_resize(&mut self, order: &[Key], fillers: &[(Key, Key)], hosted: Option<Key>) {
        // (a window moved in here is painted again at once, so that this frame draws its grip on the screen)
        let mut moved = false;
        // (a window let go by its grip: onResize says its size as laid out, as its `width` and `height` props say it,
        //  kept as the player's so that the mod writing it back keeps this frame)
        if let Some((k, before, drawn)) = self.resize_settle.take()
            && let Some(r) = self.roots.get(&k)
            && let Some(extra) = self.grip_extra(k)
        {
            let size = [0, 1].map(|i| (r.layout.size[i] - extra[i]).clamp(WINDOW_SIZE[0], WINDOW_SIZE[1]));
            let same = (0..2).all(|i| (r.layout.size[i] - drawn[i]).abs() < 0.01);
            if same {
                // (drawn as it was taken: nothing resized, its place as it was, a content-sized window still so)
                match before {
                    Some(pl) => self.widgets.places.insert(k, pl),
                    None => self.widgets.places.remove(&k),
                };
                if let Some(r) = self.roots.get_mut(&k) {
                    r.dirty = true;
                }
            } else {
                // (none for a grip pressed and let go where it was: nothing resized)
                let now = self.widgets.places.get(&k).copied().filter(|pl| pl.w > 0.0);
                if let Some(mut pl) = now
                    && now != before
                {
                    (pl.w, pl.h) = (size[0], size[1]);
                    self.widgets.places.insert(k, pl);
                    self.post_if(k, want::RESIZE, Ev::Resize, Payload::Size(size[0], size[1]));
                }
                // (let go with the last sample the release: the style's limits applied here, its grip kept on the screen)
                moved |= self.keep_grip_on_screen(k);
            }
        }
        // (a window being resized, or let go, drawn past the screen's edge by its style's limits: its top-left moved in
        //  so that its grip stays on the screen)
        let resizing = match self.widgets.drag {
            Some(Drag::Resize(k, _)) => Some(k),
            _ => None,
        };
        if let Some(k) = resizing {
            moved |= self.keep_grip_on_screen(k);
        }
        if moved {
            self.place_and_paint(order, fillers, hosted);
        }
    }

    /// The layout and range events, from the final painted lists.
    fn events_after_paint(&mut self) {
        let mut posts = Vec::new();
        for (k, r) in &self.roots {
            for (id, size) in &r.painted.sizes {
                let key = (k.0, *id);
                if self.widgets.sizes.get(&key) != Some(size) {
                    posts.push((key, Ev::Layout, Payload::Size(size[0], size[1]), Some(*size), None));
                }
            }
            for (id, f, l) in &r.painted.ranges {
                let key = (k.0, *id);
                if self.widgets.range.get(&key) != Some(&(*f, *l)) {
                    posts.push((key, Ev::Range, Payload::Range(*f, *l), None, Some((*f, *l))));
                }
            }
        }
        for (key, kind, p, size, range) in posts {
            if let Some(sz) = size {
                self.widgets.sizes.insert(key, sz);
                self.post_if(key, want::LAYOUT, kind, p);
            } else if let Some(rg) = range {
                self.widgets.range.insert(key, rg);
                self.post_if(key, want::RANGE, kind, p);
            }
        }
    }

    // ---- input ----

    /// The hosted page's top Tabs (the first Tabs down its Boxes from its root) and the host's banner, when `k` is the
    /// hosted page and its host has a banner: those titles are drawn there.
    fn bar_of(&self, k: Key) -> Option<(u32, [f32; 4])> {
        let bar = self.hosted_bar.filter(|_| self.hosted.is_some_and(|h| h.0 == k))?;
        let d = self.mods.get(&k.0)?;
        let mut at = vec![(k.1, 0usize)];
        while let Some((id, depth)) = at.pop() {
            let Some(n) = d.nodes.get(&id) else { continue };
            match n.kind {
                Kind::Tabs => return Some((id, bar)),
                Kind::Box | Kind::Window if depth < crate::caps::DEPTH => {
                    at.extend(n.children.iter().rev().map(|c| (*c, depth + 1)));
                }
                _ => {}
            }
        }
        None
    }

    fn window_frame(&self, k: Key) -> Option<[f32; 4]> {
        self.pause_clip(k).or_else(|| Some(self.roots.get(&k)?.frame(self.scale)))
    }

    // An empty template has no mounted window. Give it a pointer target without making it focusable.
    fn blank_pause_frame(&self) -> Option<[f32; 4]> {
        let body = self.pause_body.filter(|b| self.hosted.is_none() && b.input_page.is_some())?;
        let [l, t, r, b] = crate::draw::intersect(body.inner(self.scale), body.viewport);
        (l < r && t < b).then_some([l, t, r, b])
    }

    fn over_pause_body(&self, window: Option<Key>, p: [f32; 2]) -> bool {
        self.hosted.is_some_and(|(k, _)| Some(k) == window)
            || self.blank_pause_frame().is_some_and(|frame| inside(frame, p))
    }

    /// Only the visible part of the template's body can draw or receive pointer input.
    fn pause_clip(&self, k: Key) -> Option<[f32; 4]> {
        let r = self.roots.get(&k)?;
        if !matches!(r.surface, Some(Surface::Pause { .. })) {
            return None;
        }
        let frame = r.frame(self.scale);
        Some(self.pause_body.map_or(frame, |body| crate::draw::intersect(frame, body.viewport)))
    }

    /// Where root `k` draws: its [`Self::pause_clip`], run up to the header's top and down to the menu's foot for a
    /// page mounted `underFrame` (its input stays in its clip).
    fn pause_paint_clip(&self, k: Key) -> Option<[f32; 4]> {
        let clip = self.pause_clip(k)?;
        let under = matches!(self.roots.get(&k).and_then(|r| r.surface), Some(Surface::Pause { under: true, .. }));
        Some(match self.pause_body.filter(|_| under) {
            Some(body) => [clip[0], body.paint[1].min(clip[1]), clip[2], body.paint[3].max(clip[3])],
            None => clip,
        })
    }

    /// Window `w`'s title bar, target px (left, top, right, bottom; its close box is its last square): across its
    /// frame's top. The hosted page's is the bar as it was drawn ([`Painted::title_bar`]): its frame is its host's rect,
    /// and a debug page's Window may be narrower than that rect, wider than it, or moved or scaled by its own style, its
    /// close box where the player sees it; none when no bar is drawn.
    fn title_bar(&self, w: Key) -> Option<[f32; 4]> {
        let r = self.roots.get(&w)?;
        if self.hosted.is_some_and(|h| h.0 == w) {
            return r.painted.title_bar;
        }
        let f = r.frame(self.scale);
        Some([f[0], f[1], f[2], f[1] + TITLE_BAR * self.scale_of(w)])
    }

    /// The close box of a title bar: its last square.
    fn close_of(bar: [f32; 4]) -> [f32; 4] {
        [bar[2] - (bar[3] - bar[1]), bar[1], bar[2], bar[3]]
    }

    fn window_at(&self, p: [f32; 2]) -> Option<Key> {
        // (the pointer in a popped-out window's system window: that window, in its pixels; a popped-out window is never
        //  under the game picture's pointer)
        if let Some(w) = self.pointer_in {
            return self.window_frame(w).is_some_and(|f| inside(f, p)).then_some(w);
        }
        let hosted = self.hosted.map(|h| h.0).filter(|&h| {
            self.window_frame(h).is_some_and(|f| inside(f, p))
                // (a debug page's title bar too, which a Window wider than its host's rect, or moved by its style,
                //  draws past it: its close box is clicked where it shows)
                || (self.has_title_bar(h) && self.title_bar(h).is_some_and(|b| inside(b, p)))
                || self.widgets.banner.as_ref().is_some_and(|b| inside(b.bounds, p))
                || self.hosted_action.is_some_and(|a| inside(a, p))
        });
        if self.pause_body.is_none() && self.hosted.is_some() && self.last.has(flag::HOSTED) {
            return hosted;
        }
        self.z
            .iter()
            .rev()
            .copied()
            .find(|k| {
                !self.widgets.closed.get(k).copied().unwrap_or(false)
                    && !self.popped_out(*k)
                    && self.window_frame(*k).is_some_and(|f| inside(f, p))
            })
            .or(hosted.filter(|_| self.pause_body.is_some_and(|body| body.input_page.is_some())))
    }

    /// Whether window `w` (or the hosted page) shows control `k`, for the pointer over its open list: a control of its
    /// own mod's, or of a filler of its slots (the Insert menu's Mods tab, another mod's root in the menu's slot),
    /// theirs included. The first is the old rule, by mod and not by root, kept: a mod's own second window over a list
    /// it opened in another mod's slot still loses the pointer to the list there, as before.
    fn shows(&self, w: Key, k: Key) -> bool {
        w.0 == k.0 || self.mods.get(&k.0).is_some_and(|d| self.fills(w, (k.0, d.root_of(k.1))))
    }

    /// Resolve a control to its own root or a slot of the host. One mod can have several roots.
    fn contains_control(&self, host: Key, k: Key) -> bool {
        let Some(doc) = self.mods.get(&k.0) else { return false };
        let root = (k.0, doc.root_of(k.1));
        root == host || self.fills(host, root)
    }

    /// What of slot `slot` shows, target px: its own view, cut by the view of each slot its root fills in turn, as deep
    /// as [`Core::fillers_in`] follows them (a mod's own page in the Mods tab: the Mods tab's slot in the menu's Scroll
    /// too, so the page is drawn and reached only inside the menu's card). `None` for a slot not painted.
    fn slot_view(&self, slot: Key) -> Option<[f32; 4]> {
        let view = self.slot_at.get(&slot)?.visible;
        let outer = self.root_key(slot).into_iter().flat_map(|r| self.out_of(r));
        Some(outer.filter_map(|(s, _)| self.slot_at.get(&s)).fold(view, |v, sa| crate::draw::intersect(v, sa.visible)))
    }

    /// The slot root `r` fills, the slot that one's root fills, and so on out, each with the root it is in, as deep as
    /// [`Core::fillers_in`] follows them.
    fn out_of(&self, r: Key) -> impl Iterator<Item = (Key, Key)> + '_ {
        let out = |r: Key| {
            let slot = *self.filler_of.get(&r)?;
            Some((slot, self.root_key(slot)?))
        };
        std::iter::successors(out(r), move |(_, root)| out(*root)).take(4)
    }

    /// Whether root `r` fills a slot of root `w`, or of a filler of its.
    fn fills(&self, w: Key, r: Key) -> bool {
        self.out_of(r).any(|(_, root)| root == w)
    }

    /// Whether root `r` fills no slot, or one that has a place now, as have all round it.
    fn placed(&self, r: Key) -> bool {
        self.out_of(r).all(|(slot, _)| self.slot_at.contains_key(&slot))
    }

    /// Whether a slot root `k` shows anew has fillers, not in it yet: they come in the next pass.
    fn fillers_come(&self, k: Key) -> bool {
        let slots = self.roots.get(&k).map_or(&[][..], |r| &r.painted.slots);
        let mut anew = slots.iter().map(|s| (k.0, s.0)).filter(|s| !self.slot_at.contains_key(s));
        anew.any(|s| self.filler_of.values().any(|f| *f == s))
    }

    /// Whether control `f` is in what fills a slot root `k` shows anew ([`Self::fillers_come`]).
    fn comes_with(&self, k: Key, f: Key) -> bool {
        let Some(slots) = self.roots.get(&k).map(|r| &r.painted.slots) else { return false };
        self.root_key(f).is_some_and(|r| {
            self.out_of(r)
                .any(|(s, root)| root == k && !self.slot_at.contains_key(&s) && slots.iter().any(|x| x.0 == s.1))
        })
    }

    /// Where a pause widget or slot filler is clipped, including its open dropdown, in target pixels.
    fn drawn_cut(&self, k: Key) -> Option<[f32; 4]> {
        let root = self.mods.get(&k.0).map(|d| (k.0, d.root_of(k.1)))?;
        self.pause_clip(root).or_else(|| self.filler_of.get(&root).and_then(|slot| self.slot_view(*slot)))
    }

    /// The open dropdown's box as the pointer meets it (target px): cut as it is drawn, so the part of a filler's list
    /// its slot hides takes no hover, wheel or click.
    fn popup_hit_at(&self) -> Option<[f32; 4]> {
        let (r, _) = self.popup_at()?;
        let k = self.widgets.popup?.key;
        Some(self.drawn_cut(k).map_or(r, |c| crate::draw::intersect(r, c)))
    }

    /// A dropdown can cover the page beyond the edge of its floating window.
    fn floating_popup_hit(&self) -> Option<[f32; 4]> {
        let k = self.widgets.popup?.key;
        let root = (k.0, self.mods.get(&k.0)?.root_of(k.1));
        if self.popped_out(root) || self.hosted.is_some_and(|h| h.0 == root) || self.in_pause_body(k) {
            return None;
        }
        self.popup_hit_at()
    }

    /// Whether root `k`, a system mod's, fills a slot of the focused window's own tree (the hosted page's, while no
    /// window has the focus), the focus being nowhere or on a control of that window's document.
    fn fills_focused_window(&self, k: Key) -> bool {
        let Some(slot) = self.filler_of.get(&k) else { return false };
        let Some(w) = self.window_focus.or_else(|| self.hosted.map(|h| h.0)) else { return false };
        slot.0 == w.0
            && self.mods.get(&k.0).is_some_and(|d| d.id.starts_with("system/"))
            && self.mods.get(&w.0).is_some_and(|d| d.root_of(slot.1) == w.1)
            && self.focus.is_none_or(|f| f.0 == w.0)
    }

    fn hit(&self, k: Key) -> Option<&Hit> {
        self.roots.iter().filter(|(rk, _)| rk.0 == k.0).find_map(|(_, r)| r.painted.hits.iter().find(|h| h.id == k.1))
    }

    /// Whether its mod has node `k`, shown or not.
    fn there(&self, k: Key) -> bool {
        self.mods.get(&k.0).is_some_and(|d| d.nodes.contains_key(&k.1))
    }

    /// Whether the root node `k` is in is shown.
    fn root_shown(&self, k: Key) -> bool {
        self.root_key(k).is_some_and(|r| self.roots.contains_key(&r))
    }

    /// The document node `k` is in: its root.
    fn root_key(&self, k: Key) -> Option<Key> {
        self.mods.get(&k.0).map(|d| (k.0, d.root_of(k.1)))
    }

    /// The Scrolls around the slots node `k`'s root fills (a slot filler's: the Mods tab's list in the menu's Scroll),
    /// innermost first; none for a root that fills no slot. Its own hits hold only its own document's Scrolls.
    fn slot_scrollers(&self, k: Key) -> Vec<Key> {
        let slots = self.root_key(k).into_iter().flat_map(|r| self.out_of(r));
        slots.filter_map(|(s, _)| self.slot_at.get(&s)).flat_map(|sa| sa.scrollers.iter().copied()).collect()
    }

    /// A window's (or the hosted page's) controls, and those of its slots' fillers after their slot's, in its Scrolls
    /// and cut to its view.
    fn hits_of(&self, w: Key) -> Vec<Hit> {
        self.control_hits(w, false)
    }

    fn control_hits(&self, w: Key, navigate: bool) -> Vec<Hit> {
        let mut out = self.roots.get(&w).map(|r| r.painted.hits.clone()).unwrap_or_default();
        let mut inside = Vec::new();
        self.fillers_in(w, 0, &mut inside);
        let single = inside.is_empty();
        for (f, slot) in inside {
            let (Some(r), Some(view)) = (self.roots.get(&f), self.slot_view(slot)) else {
                continue;
            };
            // (every Scroll round it: a filler's filler, a mod's page in the Mods tab, is in the menu's too)
            let around = self.slot_scrollers(f);
            // (one list for each of its own Scrolls, whatever is in it: no list made for each control)
            let mut joined: Vec<[Scrollers; 2]> = Vec::new();
            out.extend(r.painted.hits.iter().map(|h| {
                let scrollers = match joined.iter().rev().find(|j| Arc::ptr_eq(&j[0], &h.scrollers)) {
                    _ if around.is_empty() => Arc::clone(&h.scrollers),
                    Some(j) => Arc::clone(&j[1]),
                    None => {
                        let all: Scrollers = h.scrollers.iter().chain(&around).copied().collect();
                        joined.push([Arc::clone(&h.scrollers), Arc::clone(&all)]);
                        all
                    }
                };
                h.placed(view, scrollers)
            }));
        }
        if let Some(clip) = self.pause_clip(w) {
            self.clip_pause_hits(&mut out, clip, navigate, single.then_some(w));
        }
        out
    }

    fn top_hit(&self, w: Key, p: [f32; 2], pred: &dyn Fn(&Hit) -> bool) -> Option<Hit> {
        if self.pause_clip(w).is_some() {
            return self.hits_of(w).into_iter().rev().find(|h| inside(h.visible, p) && pred(h));
        }
        // (asked at every move of the pointer: those under it alone are copied, the last of hits_of's first)
        let mut fillers = Vec::new();
        self.fillers_in(w, 0, &mut fillers);
        for (f, slot) in fillers.into_iter().rev() {
            let (Some(r), Some(view)) = (self.roots.get(&f), self.slot_view(slot)) else { continue };
            if !inside(view, p) {
                continue;
            }
            let around = self.slot_scrollers(f);
            for h in r.painted.hits.iter().rev().filter(|h| inside(h.visible, p)) {
                let h = h.placed(view, h.scrollers.iter().chain(&around).copied().collect());
                if pred(&h) {
                    return Some(h);
                }
            }
        }
        self.roots.get(&w)?.painted.hits.iter().rev().find(|h| inside(h.visible, p) && pred(h)).cloned()
    }

    /// The control a click at `p` on its row's name means: the nearest enabled focusable control to the right of `p`
    /// on the same line (`p` within its height), within half the window's width (a Field's label and its control).
    fn labelled_at(&self, w: Key, p: [f32; 2]) -> Option<Key> {
        let hits = self.hits_of(w);
        self.labelled_in(hits.iter().filter(|h| !h.props.disabled), w, p)
    }

    fn labelled_in<'h>(&self, hits: impl Iterator<Item = &'h Hit>, w: Key, p: [f32; 2]) -> Option<Key> {
        // The space beside a banner dialog is room for it to grow. Only a direct hit may press its buttons.
        if self.banner_dialog && self.hosted.is_some_and(|h| h.0 == w) {
            return None;
        }
        // A mod page has no prescribed settings rows. Only its actual pointer targets
        // (including any labels wrapped in a Pressable) handle a click, on release.
        if self.pause_clip(w).is_some() {
            return None;
        }
        let frame = self.window_frame(w).unwrap_or_default();
        let reach = (frame[2] - frame[0]) * 0.5;
        hits.filter(|h| h.kind.focusable() && !h.props.banner)
            .filter(|h| p[1] >= h.visible[1] && p[1] < h.visible[3] && h.visible[0] > p[0])
            .filter(|h| h.visible[0] - p[0] <= reach)
            .min_by(|a, b| a.visible[0].total_cmp(&b.visible[0]))
            .map(|h| (h.serial, h.id))
    }

    /// The control whose help is shown while the pointer is the input: the one under it or the one it is in the row of
    /// (a disabled one too: why it is locked); in the gap beside the last one's row, and over an open dropdown, the last
    /// one still.
    fn help_at(&self, inp: &Input, over_window: Option<Key>) -> Option<Key> {
        if self.ring || !inp.has(flag::POINTER_IN) {
            return None;
        }
        if self.widgets.popup.is_some() {
            return self.help_over;
        }
        let w = over_window.filter(|w| self.hosted.is_some_and(|h| h.0 == *w) || self.window_focus == Some(*w))?;
        let p = inp.pointer;
        let hits = self.hits_of(w);
        let rows = || hits.iter().filter(|h| h.kind.focusable() && h.kind != Kind::Tabs && h.kind != Kind::Canvas);
        if let Some(h) = rows().rfind(|h| inside(h.visible, p)) {
            return Some((h.serial, h.id));
        }
        if let Some(k) = self.labelled_in(rows(), w, p) {
            return Some(k);
        }
        let last = self.help_over?;
        let h = rows().find(|h| (h.serial, h.id) == last)?;
        let gap = HELP_GAP * self.scale_of(last);
        (p[1] >= h.visible[1] - gap && p[1] < h.visible[3] + gap).then_some(last)
    }

    /// The `page` a control is in (the nearest up its tree).
    fn page_of(&self, k: Key) -> Option<PageKey> {
        let d = self.mods.get(&k.0)?;
        let mut id = k.1;
        for _ in 0..crate::caps::DEPTH {
            let n = d.nodes.get(&id)?;
            if let Some(p) = &n.props.page {
                return Some((k.0, Arc::clone(p)));
            }
            id = n.parent;
        }
        None
    }

    /// Whether control `k` is in its document's page `page`, or in one in that.
    fn in_page(&self, k: Key, page: &str) -> bool {
        let Some(d) = self.mods.get(&k.0) else { return false };
        std::iter::successors(d.nodes.get(&k.1), |n| d.nodes.get(&n.parent))
            .take(crate::caps::DEPTH)
            .any(|n| n.props.page.as_deref() == Some(page))
    }

    /// The control the focus left as the slot it is in was hidden, when it is one of `hits` again (the newest of them).
    fn left_at(&self, hits: &[Hit]) -> Option<Key> {
        let takes = |h: &Hit| h.takes_focus() && !h.props.disabled && (h.kind != Kind::List || h.props.count > 0);
        let there = |k: &&Key| hits.iter().any(|h| (h.serial, h.id) == **k && takes(h));
        self.hidden_focus.iter().rev().find(there).copied()
    }

    /// The control the focus left as the menu hid it, shown again; else the one focused last in one of the pages that root
    /// `w` and its slots' fillers show (innermost last), if it is there.
    fn remembered(&self, w: Key) -> Option<Key> {
        let mut roots = vec![(w, w)];
        self.fillers_in(w, 0, &mut roots);
        let hits = self.hits_of(w);
        if let Some(left) = self.left_at(&hits) {
            return Some(left);
        }
        roots.iter().rev().find_map(|(r, _)| {
            let pages = &self.roots.get(r)?.painted.pages;
            pages.iter().rev().find_map(|(p, _)| {
                let key = self.pages.get(&(r.0, Arc::clone(p)))?.focus.as_ref()?;
                let h = hits.iter().find(|h| {
                    h.serial == r.0
                        && h.props.focus_key.as_ref() == Some(key)
                        && h.kind.focusable()
                        && !h.props.disabled
                })?;
                Some((h.serial, h.id))
            })
        })
    }

    /// The Scrolls round the slots root `k` fills, innermost first; None while one of those slots is not shown.
    fn scrolls_round(&self, k: Key) -> Option<Vec<Key>> {
        let mut all = Vec::new();
        for (slot, _) in self.out_of(k) {
            all.extend(self.slot_at.get(&slot)?.scrollers.iter().copied());
        }
        Some(all)
    }

    /// The Scroll that scrolls a page of root `k` painted in `sc`: that one, else the innermost round the slot `k` fills.
    fn page_scroll(&self, k: Key, sc: Option<Key>) -> Option<Key> {
        sc.or_else(|| self.slot_at.get(self.filler_of.get(&k)?)?.scrollers.first().copied())
    }

    /// Whether slot filler `k` is in a Scroll again and its page not turned to yet ([`Self::turn_filler`]).
    fn turns_when_painted(&self, k: Key) -> bool {
        self.roots.get(&k).is_some_and(|r| r.pages.is_empty() && !r.painted.pages.is_empty())
            && self.scrolls_round(k).is_some_and(|around| !around.is_empty())
    }

    /// Slot filler `k`'s pages as painted, for the Scrolls round its slots (`around`): where they are is kept with its
    /// (outermost) page, and a turn to a page it was at before waits for [`Self::settle_pages`]. A page inside one that
    /// stays (a list by a name) is no turn.
    fn turn_filler(&mut self, k: Key, around: &[Key]) {
        let Some(r) = self.roots.get_mut(&k) else { return };
        if around.is_empty() {
            // (in no Scroll, or not shown: its page keeps where it was, and is turned to once it is in one)
            r.pages.clear();
            return;
        }
        let turned = !r.painted.pages.iter().any(|p| r.pages.contains(&p.0));
        if !r.painted.pages.iter().map(|p| &p.0).eq(&r.pages) {
            r.pages = r.painted.pages.iter().map(|p| Arc::clone(&p.0)).collect();
        }
        let Some(name) = r.pages.first().cloned() else { return };
        let page = (k, name);
        let now: Vec<f32> = around.iter().map(|sc| self.place_target(&page, *sc)).collect();
        let place = self.pages.entry((k.0, Arc::clone(&page.1))).or_default();
        if turned && !place.around.is_empty() {
            // (another number of Scrolls round it than then: they stay where they are)
            let to = if place.around.len() == around.len() { place.around.clone() } else { now };
            let to = around.iter().copied().zip(to).collect();
            self.turned.push(Turn { page, to, own: false });
        } else if !self.turned.iter().any(|t| !t.own && t.to.iter().any(|x| around.contains(&x.0))) {
            // (not while a page turned to waits for its place in one of them: until the frame is whole that one is at the
            //  page before's)
            place.around = now;
        }
    }

    /// Where Scroll `sc` is going, for the place of `page`, shown in it: while that page waits for its content, the place
    /// it waits for. (A page round it, or one shown there next, does not take that for its own.)
    fn place_target(&self, page: &RootPage, sc: Key) -> f32 {
        let held = self.held.as_ref().filter(|h| !self.moved_on(h));
        let back = held.and_then(|h| h.back.iter().find(|b| b.sc == sc && b.page == *page));
        back.map_or_else(|| self.scroll_target(sc), |b| b.to)
    }

    /// Whether a Scroll still waits for its page: that is shown, and in that Scroll. Another page there has its own place.
    fn awaits(&self, b: &Back) -> bool {
        let (k, page) = &b.page;
        let (Some(r), Some(around)) = (self.roots.get(k), self.scrolls_round(*k)) else { return false };
        let mut shown = r.painted.pages.iter().filter(|(p, _)| p == page);
        if b.own {
            shown.any(|(_, sc)| self.page_scroll(*k, *sc) == Some(b.sc))
        } else {
            shown.next().is_some() && around.contains(&b.sc)
        }
    }

    fn focus_key(&self, k: Key) -> Option<Arc<str>> {
        self.mods.get(&k.0)?.nodes.get(&k.1)?.props.focus_key.clone()
    }

    /// Whether the focus is in a slot filler's page, or in a filler inside its root; or nowhere else, on a control its mod
    /// took away or one of its root not shown now (the page before, kept): one of the page's takes it once it has one.
    fn focus_into(&self, (k, page): &RootPage) -> bool {
        self.focus.is_some_and(|f| match self.root_key(f) {
            _ if !self.there(f) => true,
            Some(r) if r == *k => self.hit(f).is_none() || self.in_page(f, page),
            Some(r) => self.fills(*k, r),
            None => false,
        })
    }

    /// Whether something else moved what is held: the focus left the page (a page's own Scroll: another control has it),
    /// the pointer holds a control or a scrollbar, or a Scroll is on its way elsewhere or there.
    fn moved_on(&self, h: &Held) -> bool {
        let same = |was: Key| {
            self.focus == Some(was)
                || self.focus.is_some_and(|f| f.0 == was.0 && h.focus_key.is_some() && self.focus_key(f) == h.focus_key)
        };
        let left = match &h.page {
            Some(page) => !self.focus_into(page),
            None => h.focus.is_some_and(|was| !same(was)),
        };
        left || self.press.is_some()
            || matches!(self.widgets.drag, Some(Drag::Scroll(..)))
            || h.back
                .iter()
                .filter(|b| self.awaits(b))
                .any(|b| self.widgets.easing.contains_key(&b.sc) || (self.scroll_now(b.sc) - b.at).abs() > 0.01)
    }

    /// The frame is whole: a filler that turned to a page it was at before, the focus gone back into it, has the Scrolls
    /// round its slot where they were then, as near as what is in them now lets them, and painted there in the same
    /// frame; content that still grows is followed there ([`Held`]). The focus elsewhere (a tab's title, a section's that
    /// opened round the page) moves nothing under it. The control with the focus shows, whatever changed meanwhile: with
    /// the keys and the pad, whose Confirm presses it, and one that asks for the focus always. (A page whose rows come in
    /// a later frame than it has no focus yet: it is not put back. The kit's `Pages` shows a page once it is whole.) A
    /// page's own Scroll waits for its content the same way. `came_back`: the focus is on a row shown again.
    fn settle_pages(&mut self, order: &[Key], fillers: &[(Key, Key)], hosted: Option<Key>, came_back: bool) {
        if self.turned.is_empty() && self.held.is_none() && !came_back {
            return;
        }
        let mut held = self.held.take();
        let mut ended: Vec<Back> = Vec::new();
        if let Some(h) = &mut held {
            (h.back, ended) = std::mem::take(&mut h.back).into_iter().partition(|b| self.awaits(b));
            for b in ended.iter().filter(|b| b.own) {
                // (come back to, that page is turned to again: its place is still the one it waited for)
                let id = (b.page.0.0, Arc::clone(&b.page.1));
                if self.page_in.get(&b.sc) == Some(&id) {
                    self.page_in.remove(&b.sc);
                }
            }
        }
        held = held.filter(|h| !h.back.is_empty());
        // (the row with the focus is kept in view while its page waits, and as the wait runs out)
        let mut row = came_back || held.as_ref().is_some_and(|h| h.page.is_some() && !self.moved_on(h));
        if let Some(h) = held.take_if(|h| self.clock - h.grown > HOLD || self.moved_on(h)) {
            ended.extend(h.back);
        }
        // (one whose wait ends stays where it got to, no further than its content goes)
        let mut moved: Vec<Key> =
            ended.iter().map(|b| b.sc).filter(|sc| !self.widgets.easing.contains_key(sc)).collect();
        let mut h = held.unwrap_or_default();
        // (the other fillers in the Scrolls of a page turned to kept no place meanwhile: painted again once the turns are
        //  done, for the ones they are at then)
        let turns = &self.turned;
        let shares = |around: &[Key]| turns.iter().any(|t| !t.own && t.to.iter().any(|(sc, _)| around.contains(sc)));
        let beside: Vec<Key> = (fillers.iter().map(|f| f.0))
            .filter(|f| !turns.iter().any(|t| t.page.0 == *f))
            .filter(|f| self.scrolls_round(*f).is_some_and(|around| shares(&around)))
            .collect();
        for t in std::mem::take(&mut self.turned) {
            if t.own || self.focus_into(&t.page) {
                h.back.retain(|b| !t.to.iter().any(|(sc, _)| *sc == b.sc));
                let back =
                    |&(sc, to): &(Key, f32)| Back { page: t.page.clone(), own: t.own, sc, to, at: to, most: 0.0 };
                h.back.extend(t.to.iter().map(back));
                h.grown = self.clock;
                if !t.own {
                    h.page = Some(t.page);
                    row = true;
                }
            }
        }
        for b in &mut h.back {
            let most = self.scroll_most(b.sc);
            if most > b.most + 0.5 {
                (b.most, h.grown) = (most, self.clock);
            }
            // (painted again below, where it moves)
            self.widgets.easing.insert(b.sc, crate::scroll::ScrollMotion::default().reveal(b.to));
            self.follow_note(b.sc, b.to);
            moved.push(b.sc);
        }
        if row
            && let Some(f) = self.focus
            && let Some(hit) = self.hit(f).filter(|h| self.ring || h.props.auto_focus)
        {
            let (top, tall, mut round) = (hit.rect[1], hit.rect[3] - hit.rect[1], hit.scrollers.to_vec());
            round.extend(self.slot_scrollers(f));
            let shown = self.shown_in(&round, top, tall);
            let views = round.iter().filter_map(|sc| self.scroll_box(*sc)).map(|v| v[3] - v[1]);
            if shown[1] - shown[0] < views.fold(tall, f32::min) - 0.5 {
                self.reveal(f);
                moved.extend(round);
            }
        }
        let mut again = !beside.is_empty();
        for f in beside {
            self.repaint_root_of(f);
        }
        for sc in moved {
            let to = self.scroll_rest(sc);
            self.widgets.easing.remove(&sc);
            if (self.scroll_now(sc) - to).abs() > f32::EPSILON {
                self.widgets.scroll.entry(sc).or_insert([0.0; 2])[1] = to;
                self.repaint_root_of(sc);
                again = true;
            }
        }
        h.back.retain(|b| b.to > self.scroll_most(b.sc) + 0.5);
        for b in &mut h.back {
            b.at = self.scroll_now(b.sc);
        }
        h.focus = self.focus.filter(|f| self.hit(*f).is_some());
        h.focus_key = h.focus.and_then(|f| self.focus_key(f));
        // (before the paint: it records the pages' places)
        self.held = (!h.back.is_empty()).then_some(h);
        if again {
            self.place_and_paint(order, fillers, hosted);
        }
    }

    /// Root `k`'s pages as painted: a Scroll that turned to another page goes to that one's offset (its top, the first
    /// time), and each page's offset is kept.
    fn turn_pages(&mut self, k: Key) {
        let around = self.scrolls_round(k);
        self.turn_filler(k, around.as_deref().unwrap_or_default());
        if around.is_none() {
            return; // (not shown: its pages keep their places)
        }
        let pages = self.roots.get(&k).map(|r| r.painted.pages.clone()).unwrap_or_default();
        if pages.is_empty() {
            return;
        }
        for (page, scroll) in pages {
            let Some(sc) = self.page_scroll(k, scroll) else { continue };
            let now = self.place_target(&(k, Arc::clone(&page)), sc);
            let id = (k.0, page);
            let place = self.pages.entry(id.clone()).or_default();
            if self.page_in.get(&sc) == Some(&id) {
                // (not while it is turned to: until the frame is whole its Scroll is as far as it goes)
                if !self.turned.iter().any(|t| t.page.0 == k && t.page.1 == id.1) {
                    place.scroll = now;
                }
                continue;
            }
            let to = place.scroll;
            if to > self.scroll_most(sc) + 0.5 {
                self.turned.push(Turn { page: (k, Arc::clone(&id.1)), to: vec![(sc, to)], own: true });
            }
            self.page_in.insert(sc, id);
            self.widgets.easing.remove(&sc);
            if (self.scroll_now(sc) - to).abs() > f32::EPSILON {
                self.widgets.scroll.entry(sc).or_insert([0.0; 2])[1] = to;
                self.repaint_root_of(sc);
                self.again = true;
            }
        }
    }

    pub(crate) fn set_focus(&mut self, to: Option<Key>) {
        self.move_to(to, true);
    }

    /// The focus moved to `to` and nothing scrolled for it: a page come back to is shown where it was.
    fn set_focus_still(&mut self, to: Key) {
        self.move_to(Some(to), false);
    }

    fn move_to(&mut self, to: Option<Key>, reveal: bool) {
        // (any focus move settles a tab's pending first control: it is never taken later, unasked)
        self.tab_focus = None;
        if self.focus == to {
            return;
        }
        let mut rows = std::mem::take(&mut self.hidden_focus);
        let hidden = |k: Key| self.root_key(k).filter(|r| !self.placed(*r));
        let left = self.focus.and_then(|k| Some((k, hidden(k)?)));
        rows.retain(|k| hidden(*k).is_some_and(|r| left.is_none_or(|l| l.1 != r)));
        rows.extend(left.map(|l| l.0));
        self.hidden_focus = rows;
        if let Some(was) = self.focus {
            self.post_if(was, want::BLUR, Ev::Blur, Payload::None);
            self.restyle_root_of(was);
        }
        self.focus = to;
        if self.entered.is_some() && to.and_then(|k| self.enter_row(k)) != self.entered {
            self.entered = None;
        }
        if let Some(now) = to {
            self.post_if(now, want::FOCUS, Ev::Focus, Payload::None);
            self.restyle_root_of(now);
            // (its page's place: the row it is come back to; a page's Back is no row of it)
            let key = self.mods.get(&now.0).and_then(|d| d.nodes.get(&now.1)).and_then(|n| n.props.focus_key.clone());
            if let Some(key) = key.filter(|k| &**k != "@back")
                && let Some(page) = self.page_of(now)
            {
                self.pages.entry(page).or_default().focus = Some(key);
            }
            if reveal {
                self.reveal(now);
            }
        }
    }

    /// A Scroll's or List's scrollbar (its thumb and track, target px) as painted, when it scrolls and the pointer
    /// is the input.
    fn scrollbar_of(&self, k: Key) -> Option<([f32; 4], [f32; 4])> {
        if self.ring {
            return None;
        }
        let h = self.hit(k)?;
        let (view, content) = self.scroll_extent(k)?;
        // (as it is painted: whole, though what is round it cuts it. scroll_at takes only what shows)
        let thumb = paint::scrollbar_thumb(h.inside, view[1], content[1], self.scroll_now(k), h.scale)?;
        Some((thumb, paint::scrollbar_track(h.inside, h.scale)))
    }

    /// Find a wheel or track target at the pointer. A partially covered pause
    /// viewport remains navigable, but only its exposed area takes the pointer.
    fn scroll_at<T>(&self, w: Key, p: [f32; 2], target: impl Fn(Key, bool) -> Option<T>) -> Option<T> {
        let hits = self.hits_of(w);
        let pause = self.pause_clip(w).is_some();
        hits.iter().rev().find_map(|h| {
            if !matches!(h.kind, Kind::Scroll | Kind::List) || !inside(h.visible, p) {
                return None;
            }
            let k = (h.serial, h.id);
            let value = target(k, pause)?;
            (!pause || !Self::sibling_covers_at(&hits, k, p)).then_some(value)
        })
    }

    /// The scrollbar under `p` in window `w`: its Scroll, thumb and track.
    fn scrollbar_at(&self, w: Key, p: [f32; 2]) -> Option<(Key, [f32; 4], [f32; 4])> {
        self.scroll_at(w, p, |k, _| {
            let (thumb, track) = self.scrollbar_of(k)?;
            inside(track, p).then_some((k, thumb, track))
        })
    }

    /// The offset that puts a scrollbar's thumb's top at `y` (target px).
    fn scroll_for_thumb(&self, k: Key, thumb: [f32; 4], track: [f32; 4], y: f32) -> f32 {
        let most = self.scroll_most(k).max(0.0);
        let travel = ((track[3] - track[1]) - (thumb[3] - thumb[1])).max(1.0);
        ((y - track[1]) / travel * most).clamp(0.0, most)
    }

    /// Whether Box `id` is a labelled row: laid out row-wise, its first child a Text.
    fn label_row(doc: &ModDoc, lay: &crate::layout::RootLayout, id: u32) -> bool {
        let Some(n) = doc.nodes.get(&id) else { return false };
        let first = n.children.first().and_then(|c| doc.nodes.get(c));
        if !first.is_some_and(|c| c.kind == Kind::Text) || n.children.len() < 2 {
            return false;
        }
        lay.index.get(&id).and_then(|i| lay.nodes.get(*i)).is_some_and(|l| {
            matches!(
                l.computed.layout.flex_direction,
                taffy::style::FlexDirection::Row | taffy::style::FlexDirection::RowReverse
            )
        })
    }

    /// The focused control eased into view in its Scrolls (the least scroll that shows it, from where each is going:
    /// a held D-pad's repeats go on from the last one's target, not from where the easing is now).
    fn reveal(&mut self, k: Key) {
        self.reveal_moved(k, 0.0);
    }

    /// Control `k` scrolled into view as it will be once moved `by` virtual px down from where it was painted.
    fn reveal_moved(&mut self, k: Key, by: f32) {
        let Some(h) = self.hit(k) else { return };
        let (rect, mut scrollers) = (h.rect, h.scrollers.to_vec());
        scrollers.extend(self.slot_scrollers(k));
        let s = self.scale_of(k);
        // (a row's room more each way, so the row past the focused one shows too: the next going down, the one before
        //  going up; at the ends the offset's clamp leaves it at the end)
        self.reveal_in(&scrollers, rect[1] + by * s, rect[3] - rect[1], crate::scroll::REVEAL_MARGIN * s);
    }

    /// The box Scroll or List `k` shows its content in, target px, wherever the Scrolls round it have it: whole, though
    /// they cut what shows of it now.
    fn scroll_box(&self, k: Key) -> Option<[f32; 4]> {
        self.hit(k).map(|h| if h.scrollers.is_empty() { h.visible } else { h.inside })
    }

    /// What is `tall` high from `top` on (target px) scrolled into view in each of `scrollers`, innermost
    /// first, each going on from where the ones before it leave it; `room` more shown each way where there is room.
    fn reveal_in(&mut self, scrollers: &[Key], mut top: f32, tall: f32, room: f32) {
        for &sk in scrollers {
            let Some(view) = self.scroll_box(sk) else { continue };
            let s = self.scale_of(sk);
            let (now, mut to) = (self.scroll_now(sk), self.scroll_rest(sk));
            let high = view[3] - view[1];
            let m = room.min((high - tall).max(0.0) * 0.5);
            let d = nav::reveal_delta(top - (to - now) * s - m, tall + 2.0 * m, view[1], high) / s;
            if d != 0.0 {
                to = (to + d).clamp(0.0, self.scroll_most(sk).max(0.0));
                self.ease_scroll(sk, to);
            }
            top -= (to - now) * s;
        }
    }

    /// What `scrollers`, innermost first, show of what is `tall` high from `top` on (target px) once each is where it is
    /// going: from and to, from its top.
    fn shown_in(&self, scrollers: &[Key], mut top: f32, tall: f32) -> [f32; 2] {
        let mut shown = [0.0, tall];
        for &sk in scrollers {
            let Some(view) = self.scroll_box(sk) else { continue };
            top -= (self.scroll_rest(sk) - self.scroll_now(sk)) * self.scale_of(sk);
            shown = [shown[0].max(view[1] - top), shown[1].min(view[3] - top)];
        }
        shown.map(|y| y.clamp(0.0, tall.max(0.0)))
    }

    /// Where a Scroll's or List's offset comes to rest: [`Self::scroll_target`], a glide past an end stopped there.
    fn scroll_rest(&self, k: Key) -> f32 {
        self.scroll_target(k).clamp(0.0, self.scroll_most(k).max(0.0))
    }

    /// A Scroll's or List's offset now (virtual px).
    fn scroll_now(&self, k: Key) -> f32 {
        self.widgets.scroll.get(&k).map_or(0.0, |o| o[1])
    }

    /// Where a Scroll's or List's offset is going: its spring's target or its glide's end, else where it is.
    fn scroll_target(&self, k: Key) -> f32 {
        let now = self.scroll_now(k);
        self.widgets.easing.get(&k).map_or(now, |e| e.rest(now))
    }

    fn scroll_extent(&self, k: Key) -> Option<([f32; 2], [f32; 2])> {
        let root = (k.0, self.mods.get(&k.0)?.root_of(k.1));
        self.roots.get(&root)?.painted.extents.iter().find(|e| e.0 == k.1).map(|e| (e.1, e.2))
    }

    /// The most a Scroll or List scrolls (its content past its view; unbounded before it was painted).
    fn scroll_most(&self, k: Key) -> f32 {
        self.scroll_extent(k).map_or(f32::INFINITY, |(view, content)| (content[1] - view[1]).max(0.0))
    }

    /// A Scroll's or List's offset sprung to `to` (virtual px), keeping the velocity it has: a new target while it moves
    /// goes on smoothly ([`crate::scroll`]).
    fn ease_scroll(&mut self, k: Key, to: f32) {
        let now = self.scroll_now(k);
        let m = self.widgets.easing.get(&k).copied().unwrap_or_default();
        if (to - now).abs() <= f32::EPSILON && m.vel == 0.0 {
            self.widgets.easing.remove(&k);
            return;
        }
        self.widgets.easing.insert(k, m.reveal(to));
        self.repaint_root_of(k);
        self.follow_note(k, to);
    }

    /// The wheel or a touchpad on a Scroll or List, `units` down: a notch flings it (its velocity decaying), a precise
    /// delta (a touchpad's, a fraction of a notch) moves it 1:1, its velocity kept for the glide after.
    fn scroll_by(&mut self, k: Key, units: f32) {
        let most = self.scroll_most(k);
        let most = if most.is_finite() { most } else { f32::MAX / 4.0 };
        let now = self.scroll_now(k);
        let m = self.widgets.easing.get(&k).copied().unwrap_or_default();
        let precise = units.fract().abs() > 1e-3;
        let m = if precise {
            let to = crate::scroll::follow(now, units, most);
            self.widgets.scroll.entry(k).or_insert([0.0; 2])[1] = to;
            // (its speed as the fingers move it: the glide after they lift)
            let dt = self.last_dt.max(1.0 / 240.0);
            crate::scroll::ScrollMotion {
                vel: 0.5 * m.vel + 0.5 * crate::scroll::PRECISE_GLIDE * (to - now) / dt,
                target: None,
                omega: 0.0,
            }
        } else {
            m.fling(units)
        };
        self.widgets.easing.insert(k, m);
        self.repaint_root_of(k);
        self.follow_note(k, m.rest(self.scroll_now(k)).clamp(0.0, most));
    }

    /// A follower (`follow: "end"`) scrolled back from its end stays there, until it is scrolled to its end again.
    fn follow_note(&mut self, k: Key, to: f32) {
        let most = self.scroll_most(k);
        if to < most - 0.5 {
            self.unfollowed.insert(k);
        } else {
            self.unfollowed.remove(&k);
        }
    }

    /// Window `w`'s close box pressed, or Back in it: a popped-out window back in the game's picture, where and as it
    /// was (its system window's frame has no close of its own: it is borderless); one in the picture closed.
    fn close_box(&mut self, w: Key) {
        if self.popped_out(w) {
            self.toggle_pop(w);
        } else {
            self.close_window(w);
        }
    }

    fn close_window(&mut self, w: Key) {
        // (the hosted page: its host closes it, as its "@close" control asks. A debug page stays as it is until its
        //  host lets it go, and its mod hears onClose then, once, as from its close box; a field typed into or a
        //  Keybind listening lets the keys go now, as a window's own close does)
        if self.hosted.is_some_and(|h| h.0 == w) {
            self.host_asks |= out::CLOSE;
            if self.mods.get(&w.0).and_then(|d| d.nodes.get(&w.1)).and_then(|n| n.mount) == Some(Surface::Debug) {
                self.editor = None;
                self.set_listening(None);
                self.serial += 1;
                return;
            }
        }
        self.cancel_resize(w);
        self.widgets.closed.insert(w, true);
        self.post(w.0, w.1, Ev::Close, Payload::None);
        if self.window_focus == Some(w) {
            self.window_focus = None;
        }
        self.editor = None;
        self.set_listening(None);
        self.serial += 1;
    }

    fn end_edit(&mut self, keep: bool) {
        if let Some((k, e, before)) = self.editor.take() {
            if !keep {
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(before.to_string()));
            }
            let _ = e;
            self.dirty_root_of(k);
        }
    }

    fn begin_edit(&mut self, k: Key) {
        let Some(n) = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)) else { return };
        if n.props.disabled {
            return;
        }
        let text: Arc<str> = n.props.text.clone().unwrap_or_else(|| Arc::from(""));
        let lay = self.roots.values().find_map(|r| r.layout.index.get(&k.1).and_then(|i| r.layout.nodes.get(*i)));
        let ts = lay.map_or_else(
            || crate::text::TextStyle { wrap: false, ..crate::text::TextStyle::default() },
            |l| layout::text_style(&l.inh, &n.props),
        );
        let multiline = n.props.multiline;
        let width = lay.map(|l| l.rect[2] - 24.0);
        let max = n.props.max_length.and_then(|m| usize::try_from(m).ok());
        let s = self.scale_of(k);
        self.fonts.set_density(s / self.scale.max(1e-3));
        let mut e = Editor::new(&mut self.fonts, &text, &crate::text::TextStyle { wrap: multiline, ..ts }, s);
        e.set_multiline(multiline);
        e.set_max_length(max);
        e.set_width(&mut self.fonts, if multiline { width } else { None });
        self.editor = Some((k, e, text));
        self.caret_t = 0.0;
        self.dirty_root_of(k);
    }

    /// A Canvas with `onPointer` told the pointer's moves over it, the left button let go over it, and its leaving
    /// (moved off it, onto a window or a control above it, or out of the picture).
    fn canvas_pointer(&mut self, inp: &Input, over_window: Option<Key>) {
        let p = inp.pointer;
        let now = over_window.filter(|_| inp.has(flag::POINTER_IN)).and_then(|w| {
            self.top_hit(w, p, &Hit::pointer_target)
                .filter(|h| h.kind == Kind::Canvas && h.props.want & want::POINTER != 0)
        });
        let key = now.as_ref().map(|h| (h.serial, h.id));
        let s = key.map_or(self.scale, |k| self.scale_of(k));
        if let Some(was) = self.canvas_over.filter(|w| Some(*w) != key) {
            let s = self.scale_of(was);
            let at = self.hit(was).map_or([0.0; 2], |h| [(p[0] - h.rect[0]) / s, (p[1] - h.rect[1]) / s]);
            self.post(was.0, was.1, Ev::Pointer, Payload::Pointer(at[0], at[1], "leave"));
        }
        if let Some(h) = &now
            && (p != self.last.pointer || self.canvas_over != key)
        {
            self.post(
                h.serial,
                h.id,
                Ev::Pointer,
                Payload::Pointer((p[0] - h.rect[0]) / s, (p[1] - h.rect[1]) / s, "move"),
            );
        }
        if let Some(h) = now.filter(|_| inp.released & button::LEFT != 0) {
            self.post(
                h.serial,
                h.id,
                Ev::Pointer,
                Payload::Pointer((p[0] - h.rect[0]) / s, (p[1] - h.rect[1]) / s, "up"),
            );
        }
        self.canvas_over = key;
    }

    fn pause_wheel(&mut self, input: &Input) {
        if input.wheel[1] != 0.0
            && !self.pause_window_focused()
            && self.widgets.popup.is_none()
            && self.widgets.drag.is_none()
            && self.widgets.listening.is_none()
            && self.editor.is_none()
            && let Some(visit) = self.pause_body.and_then(|body| body.input_page)
        {
            // pause_controls may have already handed Back to the game on this tick.
            self.out.pause_navigation.get_or_insert((visit, PauseNavigation::Turn(input.wheel[1] < 0.0)));
        }
    }

    fn footer_pointer_free(&self) -> bool {
        self.widgets.drag.is_none() && self.widgets.listening.is_none() && self.press.is_none()
    }

    fn begin_footer_click(&mut self) {
        self.reorder_cancel_keys();
        self.close_popup();
        self.end_edit(true);
        if self.window_focus != self.hosted.map(|h| h.0) {
            self.restore_pause_focus();
        }
    }

    /// Click a registered action in the test runner, where the native footer has no hit rectangles.
    #[cfg(feature = "reference")]
    pub fn click_pause_footer(&mut self, visit: u64, key: u64) {
        if self.pause_body.and_then(|body| body.input_page) != Some(visit) || !self.footer_pointer_free() {
            return;
        }
        self.pause_footer.blur();
        self.set_ring(false);
        self.begin_footer_click();
        self.pause_footer.shortcut(visit, key);
    }

    /// The player's input this tick: the pointer (hover, drags, presses, the wheel), then the keys and the controller
    /// for the window with the focus.
    fn input(&mut self, inp: &Input) {
        let p = inp.pointer;
        // pause_controls chose the recipient before the pointer could transfer focus.
        let pause_owner = self.pause_body.map(|_| self.window_focus);
        // (the pointer hides the focus ring, the keys and controller show it)
        //  A key in the same tick wins; a pointer moved less than a few px (a mouse on the desk jittering) is no switch.
        let back = self.theme_way_back(inp);
        let inp = back.as_ref().unwrap_or(inp);
        // (the pad's Y on a reorderable list's item grabs and drops it: no compact then)
        let compact = if self.reorder_takes_compact(inp) { None } else { self.toggle_compact(inp) };
        let inp = compact.as_ref().unwrap_or(inp);
        //  The tick a page is hosted, the pointer's place is no move (the host may move or show it as the menu opens).
        //  Nor is a place changed under a still mouse: the window moved or resized (the Fullscreen row, by the keys).
        // A controller can open the page before the host reports the cursor's initial position.
        let first_cursor = inp.has(flag::PAD)
            && (self.hosted.is_some() || self.window_focus.is_some())
            && !self.last.has(flag::POINTER_IN);
        if inp.pressed | inp.released != 0 {
            self.clicked_at = self.clock;
        }
        let opened = std::mem::take(&mut self.opened_now) && inp.pressed == 0;
        let moved = !std::mem::take(&mut self.hosted_now)
            && !opened
            && !first_cursor
            && !inp.has(flag::POINTER_STILL)
            && (inp.pointer[0] - self.last.pointer[0]).abs() + (inp.pointer[1] - self.last.pointer[1]).abs() > 3.0;
        let ring = if inp.nav != 0 || !inp.keys.is_empty() || opened {
            true
        } else if moved || inp.pressed != 0 || inp.wheel != [0.0; 2] {
            false
        } else {
            self.ring
        };
        self.set_ring(ring && self.pause_footer.focus().is_none());
        self.pointer_at = p;
        // (a Keybind that listened before this tick takes a mouse button pressed now as its key, and the click does
        //  nothing else; the click that started it is never its key: it began in an earlier tick's pointer. A pad
        //  Keybind takes no mouse button: the click stops it and is a click. With wheel (a mod's action's), a notch of
        //  the wheel is its key too, and scrolls nothing)
        if let Some(k) = self.widgets.listening
            // During playback any live clicks left by pause_controls belong to independent windows.
            && !(inp.pause_pointer_isolated() && self.in_pause_body(k))
            && inp.pressed != 0
            && self.listens_pad()
        {
            self.set_listening(None);
            self.dirty_root_of(k);
        } else if let Some(k) = self.widgets.listening
            // During playback any live clicks left by pause_controls belong to independent windows.
            && !(inp.pause_pointer_isolated() && self.in_pause_body(k))
            && let Some(name) = key_names::MOUSE
                .iter()
                .find(|(b, _)| inp.pressed & b != 0)
                .map(|(_, code)| *code)
                .or_else(|| {
                    let wheel = self.listening_node().is_some_and(|n| n.props.wheel && !n.props.pad);
                    (wheel && inp.wheel[1] != 0.0).then_some(if inp.wheel[1] > 0.0 {
                        key_names::WHEEL_UP
                    } else {
                        key_names::WHEEL_DOWN
                    })
                })
                .and_then(key_name)
        {
            self.set_listening(None);
            self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(name));
            self.dirty_root_of(k);
            return;
        }
        let window = self.window_at(p);
        let wp = inp.wheel_point();
        let wheel_window = if wp == p { window } else { self.window_at(wp) };
        let over_floating = self.over_floating(window, p);
        let wheel_floating = inp.wheel != [0.0; 2] && self.over_floating(wheel_window, wp);
        let over_footer = inp.has(flag::POINTER_IN) && !over_floating && self.pause_footer.hit(p);
        if inp.pressed & button::RIGHT != 0
            && inp.has(flag::POINTER_IN)
            && !over_floating
            && !self.pause_window_focused()
            && self.pointer_in.is_none()
            // Disabled actions still own their rectangle and receive the page's Back gesture.
            && (self.pause_footer.hit_rects().any(|r| inside(r, p)) || self.over_pause_body(window, p))
            && let Some(visit) = self.pause_body.and_then(|body| body.input_page)
        {
            self.out.pause_navigation.get_or_insert((visit, PauseNavigation::Back));
            return;
        }
        let click_footer = over_footer && inp.pressed & button::LEFT != 0;
        let wheel_footer = inp.wheel != [0.0; 2] && !wheel_floating && self.pause_footer.hit(wp);
        // A disabled prompt still masks any scrollable body content behind it.
        let wheel_window =
            wheel_window.filter(|_| inp.wheel == [0.0; 2] || wheel_floating || !self.pause_footer.covers(wp));
        // A live click or drag in a passInput window can overlap a recorded key.
        // Keep processing the pointer even if the footer consumes that key.
        let recorded_footer = inp.pause_playback()
            && !self.pause_window_focused()
            && !self.popup_has_focus()
            && self.pause_footer.navigate(inp.nav);
        let route_footer = !inp.pause_pointer_isolated()
            && (click_footer || (!self.pause_window_focused() && !self.popup_has_focus()))
            && self.footer_pointer_free()
            && (self.editor.is_none() || click_footer);
        if !route_footer || over_floating {
            self.pause_footer.cancel_pointer();
        }
        if route_footer && self.pause_footer.input(inp, over_footer) {
            if let Some(visit) = self.pause_footer.back_visit.take() {
                self.out.pause_navigation.get_or_insert((visit, PauseNavigation::Back));
            }
            self.set_ring(ring && self.pause_footer.focus().is_none());
            if click_footer {
                self.begin_footer_click();
            }
            return;
        }
        let (took_press, took_wheel, took_back) = self.popup_input(inp);
        // (the pointer: hover, drags, presses)
        let over_window = window.filter(|_| {
            over_floating || ((!inp.pause_pointer_isolated() || inp.pointer_in != 0) && !self.pause_footer.covers(p))
        });
        let over_popup = self.popup_hit_at().is_some_and(|r| inside(r, p))
            && self.widgets.popup.is_some_and(|pk| self.popup_exposed(pk.key, over_window, p));
        // (on the game's picture, under no window and with the Insert menu shut: a map root's control (a Pressable, a
        //  Canvas hearing the pointer), else the pause map's cursor)
        let on_picture = over_window.is_none()
            && !over_popup
            && !over_footer
            && inp.has(flag::POINTER_IN)
            && !inp.has(flag::MENU_OPEN)
            && inp.pointer_in == 0;
        let map_top = if on_picture { self.map_hit_at(p) } else { None };
        let top = over_window
            .filter(|_| !over_popup)
            .and_then(|w| self.top_hit(w, p, &|h| h.kind.focusable() && !h.props.disabled))
            .or_else(|| map_top.clone());
        let hover = top.as_ref().map(|h| (h.serial, h.id));
        let hover_tab = top.as_ref().filter(|h| h.kind == Kind::Tabs).and_then(|h| self.tab_at(h, p));
        let part = top.as_ref().and_then(|h| {
            if h.kind != Kind::Slider {
                return h.choice_part(p[0]);
            }
            if h.thumb.is_some_and(|r| inside(r, p)) {
                return Some(paint::FieldPart::Thumb);
            }
            h.span.filter(|[l, r]| (*l..=*r).contains(&p[0])).map(|_| paint::FieldPart::Track)
        });
        // A title sliding under the pointer changes only the banner's paint,
        // just like crossing between the parts of a slider.
        let banner_hover =
            hover_tab != self.hover_tab && self.widgets.banner.as_ref().is_some_and(|b| Some(b.key) == hover);
        if part != self.hover_part || banner_hover {
            self.hover_part = part;
            if let Some((serial, id)) = hover
                && let Some(doc) = self.mods.get(&serial)
                && let Some(root) = self.roots.get_mut(&(serial, doc.root_of(id)))
            {
                root.repaint = true;
            }
        }
        if hover_tab != self.hover_tab {
            self.hover_tab = hover_tab;
            if !banner_hover && let Some(k) = hover {
                self.restyle_root_of(k);
            }
        }
        if HOVER_FOCUSES
            && inp.pointer != self.last.pointer
            && hover != self.hover
            && let Some(h) = top.filter(|h| h.kind != Kind::Tabs)
            && self.window_focus == over_window
        {
            self.set_focus(Some((h.serial, h.id)));
        }
        self.hover = hover;
        // (the List's row under the pointer: its `hover` styles, as a Pressable's)
        let hover_row = over_window
            .filter(|_| !over_popup)
            .and_then(|w| self.top_hit(w, p, &Hit::pointer_target))
            .filter(|h| h.kind == Kind::List)
            .and_then(|h| self.list_row_at(&h, p).map(|row| ((h.serial, h.id), row)));
        if hover_row != self.hover_row {
            for (k, _) in [self.hover_row, hover_row].into_iter().flatten() {
                self.restyle_root_of(k);
            }
            self.hover_row = hover_row;
        }
        self.help_over = self.help_at(inp, over_window);
        self.canvas_pointer(inp, over_window.filter(|_| !over_popup));
        // (the wheel scrolls what it turned over: a move or a press since, in this present or one the thread took with it,
        //  does not carry it elsewhere; looked up before this present's press, which may raise another window over it)
        let took_wheel = took_wheel
            || (inp.wheel[1] != 0.0
                && !wheel_footer
                && wheel_window.is_some_and(|w| self.wheel_banner(w, wp, -inp.wheel[1])));
        let wheel_to = if inp.wheel[1] != 0.0 && !took_wheel && !wheel_footer {
            // A fitting view on a pause page leaves the wheel to its parent or the tab strip.
            wheel_window
                .and_then(|w| self.scroll_at(w, wp, |k, pause| (!pause || self.scroll_most(k) > 0.0).then_some(k)))
        } else {
            None
        };
        // (a resize follows the pointer only where it is in the game's picture: a release let go outside it (the host
        //  gives no place then) leaves the window at its last size)
        if self.pause_drag_blocked(p, over_floating) {
            self.reorder_cancel();
            self.end_drag();
            self.press = None;
        } else if (inp.has(flag::POINTER_IN) && inp.pointer_in == 0)
            || !matches!(self.widgets.drag, Some(Drag::Resize(..)))
        {
            self.drag_to(p);
        }
        // (the pause map under no window and no mod's control: the built-in map cursor's pointer, wheel and click)
        self.feed_map_cursor(inp, on_picture && map_top.is_none(), took_press, took_wheel || wheel_to.is_some());
        if inp.pressed & button::LEFT != 0 && !took_press {
            self.left_press(inp, over_window);
            if let Some(h) = map_top.as_ref() {
                self.map_press(p, h);
            }
        }
        if inp.released & button::LEFT != 0 {
            self.left_release(p, over_footer);
        }
        if let Some(k) = wheel_to {
            self.scroll_by(k, -inp.wheel[1]);
        } else if !took_wheel
            && !wheel_floating
            && (wheel_footer || (!self.pause_footer.covers(wp) && self.over_pause_body(wheel_window, wp)))
        {
            self.pause_wheel(inp);
        }
        if recorded_footer || pause_owner.is_some_and(|owner| owner != self.window_focus) {
            self.set_ring(ring && self.pause_footer.focus().is_none());
            return;
        }
        // (the keys and the controller: only for the window with the focus)
        let Some(w) = self.window_focus else {
            if !took_back && inp.nav & navb::DOWN != 0 {
                self.pause_footer.enter();
            }
            return;
        };
        if took_back
            || (self.pause_body.is_some_and(|body| body.input_page.is_none()) && self.hosted.is_some_and(|h| h.0 == w))
        {
            return;
        }
        if self.passes_input(w) {
            return;
        }
        if let Some(k) = self.widgets.listening {
            if self.listens_pad() {
                self.listen_pad(k, inp);
            } else {
                self.listen_key(k, inp);
            }
            return;
        }
        // (a text being typed takes the keys and the text)
        if let Some(k) = self.editor.as_ref().map(|e| e.0) {
            self.edit_keys(k, inp);
            return;
        }
        // (a click can start a Keybind or text editor in this batch, or move focus to another window)
        // (skip queued repeats on a fresh Confirm so it acts on the current row)
        let repeated = if !inp.repeat_keys.is_empty()
            && inp.nav & navb::CONFIRM == 0
            && inp.focus_in == (u64::from(w.0) << 32 | u64::from(w.1))
            && self.popped_out(w)
        {
            let hosted = self.hosted.map(|h| h.0);
            let fresh = self.menu_keys(inp, hosted);
            let mut next = fresh.unwrap_or_else(|| inp.clone());
            let fresh_nav = next.nav;
            for &vk in &inp.repeat_keys {
                let dir = match vk {
                    vk::UP => navb::UP,
                    vk::DOWN => navb::DOWN,
                    vk::LEFT => navb::LEFT,
                    vk::RIGHT => navb::RIGHT,
                    _ => self.menu_key_nav(vk, true, inp.places),
                };
                let opposite = match dir {
                    navb::UP => navb::DOWN,
                    navb::DOWN => navb::UP,
                    navb::LEFT => navb::RIGHT,
                    navb::RIGHT => navb::LEFT,
                    _ => 0,
                };
                // (a fresh tap takes precedence over a queued repeat in the opposite direction)
                if fresh_nav & opposite == 0 {
                    next.nav |= dir;
                    next.keys.push(vk);
                }
            }
            for pair in [navb::UP | navb::DOWN, navb::LEFT | navb::RIGHT] {
                if next.nav & pair == pair {
                    next.nav &= !pair;
                }
            }
            self.set_ring(true);
            Some(next)
        } else {
            None
        };
        let inp = repeated.as_ref().unwrap_or(inp);
        if !inp.repeat_keys.is_empty() && !took_press && self.popup_has_focus() && self.popup_nav(inp.nav) {
            return;
        }
        // (a reorderable list's item grabbed, or held: its keys are the hold's)
        if self.reorder_keys(inp) {
            return;
        }
        self.nav_input(w, inp);
    }

    /// The compact key or button on the hosted settings page (the Insert menu): its host is asked to toggle compact
    /// ([`Output::compacts`]), and it is no other input (the input without it is returned: the mode, the focus and an open dropdown stay as they are but the
    /// dropdown closes). Not while a text field is typed into or a Keybind listens.
    fn toggle_compact(&mut self, inp: &Input) -> Option<Input> {
        if inp.nav & navb::COMPACT == 0 {
            return None;
        }
        let menu = inp.host.as_ref().is_some_and(|h| h.surface == 1) && self.hosted.is_some();
        // (nor while the pointer holds something: a thumb would follow the page moving under it)
        let held = self.widgets.drag.is_some() || self.press.is_some();
        if menu && !held && self.editor.is_none() && self.widgets.listening.is_none() {
            self.compacts = self.compacts.wrapping_add(1);
            self.close_popup();
            self.serial += 1;
        }
        Some(Input { nav: inp.nav & !navb::COMPACT, ..inp.clone() })
    }

    /// The open dropdown's box and row height (target px), from its Choice as painted.
    fn popup_at(&self) -> Option<([f32; 4], f32)> {
        let pk = self.widgets.popup?;
        let h = self.hit(pk.key)?;
        let s = self.scale_of(pk.key);
        Some(crate::widgets::popup_place(h.rect, &h.props, self.popup_room(pk.key), s))
    }

    /// The room a dropdown of control `k` may take, target px (left, top, right, bottom): the screen; in the hosted page,
    /// the page's own (the Insert menu's card, full or compact, its bottom at the host's hint bar while it shows), so a
    /// list never runs under the bar or out of its card; in a filler of its slots (the Mods tab), the part of the card
    /// its slot shows, which its list is drawn cut to, so the list turns up or scrolls there rather than run out of it.
    fn popup_room(&self, k: Key) -> [f32; 4] {
        #[allow(clippy::cast_precision_loss)]
        let screen = [0.0, 0.0, self.size[0] as f32, self.size[1] as f32];
        let Some((hosted, [x, y, w, h])) = self.hosted else { return screen };
        let Some(root) = self.mods.get(&k.0).map(|d| (k.0, d.root_of(k.1))) else { return screen };
        if root != hosted && !self.fills(hosted, root) {
            return screen;
        }
        // The card is in screen units. Only the dropdown's rows and margins use its root's density.
        let s = self.scale;
        let card = [x * s, y * s, (x + w) * s, (y + h) * s];
        self.drawn_cut(k).map_or(card, |c| crate::draw::intersect(card, c))
    }

    // A passInput window can open a dropdown with the pointer while the page keeps the keys.
    fn popup_has_focus(&self) -> bool {
        let (Some(pk), Some(w)) = (self.widgets.popup, self.window_focus) else { return false };
        self.contains_control(w, pk.key)
    }

    // Resolve Back on the same tick and with the same focus as nav_input.
    // A row can stay mounted when another window takes focus or its control is clipped.
    fn pause_back_focus(&self) -> Option<u64> {
        let visit = self.pause_body?.input_page?;
        let page = self.hosted?.0;
        if self.window_focus != Some(page) || self.pause_footer.focus().is_some() {
            return None;
        }
        if self.widgets.popup.is_some_and(|p| self.in_pause_body(p.key)) {
            return Some(visit);
        }
        let row = self.entered?;
        let key = self.focus?;
        (self.enter_row(key) == Some(row)
            && self.hits_of(page).iter().any(|h| (h.serial, h.id) == key && !h.props.disabled))
        .then_some(visit)
    }

    // A window's list can hang beyond its frame over the page. A list in the page itself stays below
    // both the footer and floating windows. Hover, clicks and the wheel must agree on this ordering.
    fn popup_exposed(&self, key: Key, window: Option<Key>, point: [f32; 2]) -> bool {
        if self.in_pause_body(key) {
            !self.over_floating(window, point) && !self.pause_footer.covers(point)
        } else {
            window.is_none_or(|w| self.pause_body.and(self.hosted).is_some_and(|h| h.0 == w) || self.shows(w, key))
        }
    }

    /// The open dropdown takes the input it is for: a click on an option chooses it and closes it, a click elsewhere
    /// only closes it, the wheel over it scrolls it, the pointer over a row puts the cursor there; Up and Down move
    /// the cursor, Confirm (Enter, A) chooses its row and closes it, Back (Esc, B) closes it, Left and Right are eaten,
    /// the other keys and buttons close it and go on. Whether it took the press, the wheel and the keys.
    fn popup_input(&mut self, inp: &Input) -> (bool, bool, bool) {
        let Some(pk) = self.widgets.popup else { return (false, false, false) };
        if inp.pause_pointer_isolated() && self.in_pause_body(pk.key) {
            return (false, false, self.popup_has_focus() && self.popup_nav(inp.nav));
        }
        let Some((r, row)) = self.popup_at().filter(|_| self.hit(pk.key).is_some_and(|h| !h.props.disabled)) else {
            self.close_popup();
            return (false, false, false);
        };
        let p = inp.pointer;
        let s = self.scale_of(pk.key);
        let n = self.hit(pk.key).map_or(0, |h| h.props.options.len());
        // (its list is its own root's top: where another mod's window is over it, the window has the pointer; the
        //  window it is shown in, its slots' fillers' included, does not. A filler's list is drawn cut to its slot's
        //  view, and the pointer meets only what is drawn)
        let hit_at = |ui: &Self, point| {
            if ui.popup_exposed(pk.key, ui.window_at(point), point) { ui.popup_hit_at().unwrap_or(r) } else { [0.0; 4] }
        };
        let hit = hit_at(self, p);
        let row_at = |scroll: f32| popup_row_at(r, row, scroll, n, p).filter(|_| inside(hit, p));
        #[allow(clippy::cast_precision_loss)]
        let most = (n as f32 * POPUP_ROW - (r[3] - r[1]) / s).max(0.0);
        if p != self.last.pointer {
            self.repaint_root_of(pk.key);
            // (the pointer over a row: the cursor there)
            if let Some(i) = row_at(pk.scroll * s)
                && let Some(pp) = self.widgets.popup.as_mut()
            {
                pp.cursor = i;
            }
        }
        let mut took = (false, false, false);
        // (the wheel where it turned, as the pointer's own place is tested above)
        let wp = inp.wheel_point();
        let wheel_hit = if wp == p { hit } else { hit_at(self, wp) };
        if inp.wheel[1] != 0.0 && inside(wheel_hit, wp) {
            if let Some(pp) = self.widgets.popup.as_mut() {
                // (as every Scroll's: a notch glides, a touchpad's fine delta follows 1:1)
                let units = -inp.wheel[1];
                pp.most = most;
                if units.fract().abs() > 1e-3 {
                    pp.scroll = crate::scroll::follow(pp.scroll, units, most);
                    pp.motion = crate::scroll::ScrollMotion::default();
                } else {
                    pp.motion = pp.motion.fling(units);
                }
            }
            self.repaint_root_of(pk.key);
            took.1 = true;
        }
        // (its scrollbar, as a Scroll's: the thumb dragged 1:1, a press on the track bringing it there)
        if inp.pressed & button::LEFT != 0
            && !self.ring
            && let Some(pp) = self.widgets.popup
        {
            #[allow(clippy::cast_precision_loss)]
            let all = n as f32 * POPUP_ROW;
            let view = (r[3] - r[1]) / s;
            let track = paint::scrollbar_track(r, s);
            if let Some(thumb) = paint::scrollbar_thumb(r, view, all, pp.scroll, s)
                && inside(track, p)
                && inside(hit, p)
            {
                let travel = ((track[3] - track[1]) - (thumb[3] - thumb[1])).max(1.0);
                let from = if inside(thumb, p) {
                    pp.scroll
                } else {
                    ((p[1] - (thumb[3] - thumb[1]) * 0.5 - track[1]) / travel * most).clamp(0.0, most)
                };
                if let Some(q) = self.widgets.popup.as_mut() {
                    q.scroll = from;
                    q.most = most;
                    q.motion = crate::scroll::ScrollMotion::default();
                }
                self.widgets.drag = Some(Drag::PopupBar(p[1], from));
                self.repaint_root_of(pk.key);
                return (true, took.1, took.2);
            }
        }
        if inp.pressed & button::LEFT != 0 {
            if let Some(i) = row_at(self.widgets.popup.map_or(0.0, |pp| pp.scroll) * s) {
                #[allow(clippy::cast_precision_loss)]
                self.post_if(pk.key, want::CHANGE, Ev::Change, Payload::Number(i as f64));
            }
            self.close_popup();
            took.0 = true;
        }
        if inp.repeat_keys.is_empty() && (self.pause_body.is_none() || self.popup_has_focus()) {
            took.2 = self.popup_nav(inp.nav);
        }
        took
    }

    /// Navigation for the open dropdown, after its pointer input.
    fn popup_nav(&mut self, nav: u32) -> bool {
        let Some(pk) = self.widgets.popup.filter(|_| nav != 0) else { return false };
        if nav & navb::BACK != 0 {
            self.close_popup();
        } else if nav & navb::CONFIRM != 0 {
            if !self.popup_row_exposed() {
                return true;
            }
            #[allow(clippy::cast_precision_loss)]
            self.post_if(pk.key, want::CHANGE, Ev::Change, Payload::Number(pk.cursor as f64));
            self.close_popup();
        } else if nav & (navb::UP | navb::DOWN) != 0 {
            let Some((r, _)) = self.popup_at() else { return false };
            let s = self.scale_of(pk.key);
            let n = self.hit(pk.key).map_or(0, |h| h.props.options.len());
            let view = (r[3] - r[1]) / s;
            #[allow(clippy::cast_precision_loss)]
            let most = (n as f32 * POPUP_ROW - view).max(0.0);
            if let Some(pp) = self.widgets.popup.as_mut() {
                pp.cursor = if nav & navb::UP != 0 {
                    pp.cursor.saturating_sub(1)
                } else {
                    (pp.cursor + 1).min(n.saturating_sub(1))
                };
                // (the cursor kept in view: the list eases to it)
                #[allow(clippy::cast_precision_loss)]
                let top = pp.cursor as f32 * POPUP_ROW;
                let to = pp.motion.rest(pp.scroll).min(top).max(top + POPUP_ROW - view).clamp(0.0, most);
                pp.most = most;
                pp.motion = pp.motion.reveal(to);
            }
            self.repaint_root_of(pk.key);
        } else if nav & (navb::LEFT | navb::RIGHT) == 0 {
            self.close_popup();
            return false;
        }
        true
    }

    /// Choice `k` (`h`) opened as a dropdown, its cursor on its value, the list scrolled to show it in the middle.
    fn open_popup(&mut self, k: Key, h: &Hit) {
        let n = h.props.options.len();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cursor = (h.props.value.max(0.0) as usize).min(n.saturating_sub(1));
        #[allow(clippy::cast_precision_loss)]
        let scroll = {
            let shown = n.clamp(1, crate::widgets::POPUP_ROWS) as f32;
            ((cursor as f32 - (shown - 1.0) * 0.5).round() * POPUP_ROW)
                .clamp(0.0, (n as f32 - shown).max(0.0) * POPUP_ROW)
        };
        #[allow(clippy::cast_precision_loss)]
        let most = (n as f32 - n.clamp(1, crate::widgets::POPUP_ROWS) as f32).max(0.0) * POPUP_ROW;
        self.widgets.popup =
            Some(Popup { key: k, scroll, motion: crate::scroll::ScrollMotion::default(), most, cursor });
        self.dirty_root_of(k);
    }

    fn close_popup(&mut self) {
        if let Some(pk) = self.widgets.popup.take() {
            self.dirty_root_of(pk.key);
        }
    }

    /// The wheel on a hosted title chooses a tab like a click. Consume fractions
    /// and end stops too, so no part of the gesture scrolls the panel underneath.
    fn wheel_banner(&mut self, w: Key, p: [f32; 2], delta: f32) -> bool {
        if self.hosted.is_none_or(|h| h.0 != w) || self.widgets.banner.as_ref().is_none_or(|b| !inside(b.bounds, p)) {
            return false;
        }
        let Some(hit) = self.top_hit(w, p, &|h| h.kind.focusable() && !h.props.disabled) else {
            return false;
        };
        let k = (hit.serial, hit.id);
        let Some(banner) = self.widgets.banner.as_mut().filter(|b| b.key == k && b.hit(hit.visible, p).is_some())
        else {
            return false;
        };
        // A listening Keybind owns the next key or click. Keep it on screen.
        if self.widgets.popup.is_none()
            && self.widgets.listening.is_none()
            && let Some(next) = banner.wheel(delta)
        {
            self.end_edit(true);
            self.set_focus(Some(k));
            self.apply_tab(k, &hit, next, false);
        }
        true
    }

    /// The hosted strip uses the exact cells of the last paint, clipped to its title hit.
    fn tab_at(&mut self, h: &Hit, p: [f32; 2]) -> Option<usize> {
        if let Some(banner) = self.widgets.banner.as_ref().filter(|b| b.key == (h.serial, h.id)) {
            return banner.hit(h.visible, p);
        }
        let s = self.scale_of((h.serial, h.id));
        self.fonts.set_density(s / self.scale.max(1e-3));
        let strip = crate::layout::TAB_STRIP * s;
        if h.props.options.is_empty() || p[1] < h.rect[1] || p[1] >= h.rect[1] + strip {
            return None;
        }
        let rtl = self
            .roots
            .iter()
            .filter(|(k, _)| k.0 == h.serial)
            .find_map(|(_, r)| r.layout.index.get(&h.id).and_then(|i| r.layout.nodes.get(*i)))
            .is_some_and(|l| l.inh.direction == Direction::Rtl);
        let span = paint::tab_span(&h.props, [h.rect[0], h.rect[2]], s, self.glyphs);
        let sel = usize::try_from(self.widgets.tab_of((h.serial, h.id), &h.props)).unwrap_or(0);
        let prev = self.widgets.tab_off.get(&(h.serial, h.id)).copied().unwrap_or(0.0);
        let (cells, _) = paint::tab_cells(
            &mut self.fonts,
            &h.props.options,
            sel,
            span,
            s,
            if h.props.titles_end { 1.0 } else { 0.0 },
            rtl,
            prev,
            self.theme.text_scale(),
        );
        cells.iter().position(|c| p[0] >= c[0].max(span[0]) && p[0] < c[1].min(span[1]))
    }

    /// A drag goes on: a window moved, a Compare's or a Slider's value followed.
    fn drag_to(&mut self, p: [f32; 2]) {
        let s = self.scale;
        match self.widgets.drag {
            Some(Drag::Move(k, grab)) => {
                let pl = self.widgets.places.entry(k).or_default();
                pl.x = (p[0] - grab[0]) / s;
                pl.y = (p[1] - grab[1]) / s;
                if let Some(n) = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)) {
                    let props = [n.props.x, n.props.y, n.props.width, n.props.height];
                    // (a size the mod has since replaced is not brought back by the move)
                    if !pl.size_holds(props) {
                        (pl.w, pl.h) = (0.0, 0.0);
                    }
                    pl.against = props;
                }
                if let Some(r) = self.roots.get_mut(&k) {
                    r.at = [pl.x, pl.y];
                    r.dirty = true;
                }
            }
            Some(Drag::Resize(k, g)) => {
                let Some(r) = self.roots.get(&k) else { return };
                let (at, d) = (r.at, r.density);
                // (its bottom-right under the pointer, as it was taken; its frame, virtual px of the screen, at least
                //  as wide as its bar's boxes (its grip, with no bar) and as tall as its bar and its grip, at most the
                //  screen; its top-left moved in when that least does not fit where it is, so its grip stays on it)
                let Some(extra) = self.grip_extra(k) else { return };
                let bar = if r.titled { TITLE_BAR } else { 0.0 };
                let least = [if r.titled { 3.0 * TITLE_BAR } else { GRIP }, bar + GRIP].map(|v| v * d);
                let want = [0, 1].map(|i| (p[i] + g.grab[i]) / s - at[i]);
                // (nothing while the pointer asks the size it has: a click keeps a window sized by its contents, and
                //  one narrower than the least or past the screen's edge as it is)
                let now = self.widgets.places.get(&k).copied().filter(|pl| pl.size_holds(g.props));
                let was = now.map_or_else(|| [0, 1].map(|i| r.layout.size[i] - extra[i]), |pl| [pl.w, pl.h]);
                let same = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
                if same([0, 1].map(|i| want[i] / d - extra[i]), was) {
                    return;
                }
                let frame = [0, 1].map(|i| want[i].min(self.screen[i] - at[i]).max(least[i]));
                let x = [0, 1].map(|i| at[i].min(self.screen[i] - frame[i]).max(0.0));
                // (its width and height as its `width` and `height` props say them, its own virtual px: what the props
                //  take, so that onResize's size written back is this frame)
                let size = [0, 1].map(|i| (frame[i] / d - extra[i]).clamp(WINDOW_SIZE[0], WINDOW_SIZE[1]));
                self.widgets.places.insert(k, Place { x: x[0], y: x[1], w: size[0], h: size[1], against: g.props });
                if let Some(r) = self.roots.get_mut(&k) {
                    r.dirty = true;
                }
            }
            Some(Drag::Scroll(k, grab, from)) => {
                if let Some((thumb, track)) = self.scrollbar_of(k) {
                    let most = self.scroll_most(k);
                    let travel = ((track[3] - track[1]) - (thumb[3] - thumb[1])).max(1.0);
                    let to = (from + (p[1] - grab) / travel * most).clamp(0.0, most.max(0.0));
                    self.widgets.scroll.entry(k).or_insert([0.0; 2])[1] = to;
                    self.repaint_root_of(k);
                }
            }
            Some(Drag::PopupBar(grab, from)) => {
                if let (Some(pp), Some((r, _))) = (self.widgets.popup, self.popup_at()) {
                    let s = self.scale_of(pp.key);
                    let n = self.hit(pp.key).map_or(0, |h| h.props.options.len());
                    #[allow(clippy::cast_precision_loss)]
                    let all = n as f32 * POPUP_ROW;
                    let view = (r[3] - r[1]) / s;
                    let most = (all - view).max(0.0);
                    let track = paint::scrollbar_track(r, s);
                    if let Some(thumb) = paint::scrollbar_thumb(r, view, all, pp.scroll, s) {
                        let travel = ((track[3] - track[1]) - (thumb[3] - thumb[1])).max(1.0);
                        if let Some(q) = self.widgets.popup.as_mut() {
                            q.scroll = (from + (p[1] - grab) / travel * most).clamp(0.0, most);
                        }
                        self.repaint_root_of(pp.key);
                    }
                }
            }
            Some(Drag::Compare(k)) => {
                if let Some(h) = self.hit(k).cloned() {
                    let v = f64::from(((p[0] - h.rect[0]) / (h.rect[2] - h.rect[0]).max(1.0)).clamp(0.0, 1.0));
                    if (v - h.props.value).abs() > 1e-3 {
                        self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(v));
                    }
                }
            }
            Some(Drag::Reorder) => self.reorder_pointer(p),
            Some(Drag::Slider(k)) => {
                if let (Some(h), Some(n)) = (
                    self.hit(k).cloned(),
                    self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| Arc::clone(&n.props)),
                ) {
                    // (the thumb's centre under the pointer, less where on the thumb it was grabbed: the track's span
                    //  as the paint's, the value's text and the thumb's room left out; held while the pointer is off it)
                    let value = self.widgets.pending.get(&k).copied().unwrap_or(n.value);
                    let t = h
                        .span
                        .unwrap_or_else(|| paint::slider_track(h.rect, paint::slider_text(&n, value).is_some(), false));
                    let share = paint::slider_share(t, p[0] - self.slider_grab, false);
                    let v = slider_value(&n, n.value, 0, Some(share));
                    // (the thumb drawn at the drag's value at once, not a frame later when the mod has it)
                    let was = self.widgets.pending.insert(k, v);
                    if was != Some(v) {
                        self.dirty_root_of(k);
                    }
                    if !n.commit_on_release && (v - n.value).abs() > f64::EPSILON && was != Some(v) {
                        self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(v));
                    }
                }
            }
            _ => {}
        }
    }

    /// The left button pressed: a window raised and given the focus, then its close box, its title bar (a move), its
    /// grip (a resize) or the control under the pointer; outside every window, the input back to the game.
    fn left_press(&mut self, inp: &Input, over_window: Option<Key>) {
        let p = inp.pointer;
        // (a List's click that chose its row is this press's alone: none kept from a press whose release never came)
        self.list_chose = None;
        // (a click anywhere ends a hold of the keys')
        if !inp.pause_pointer_isolated() || self.reorder_held().is_none_or(|r| !self.in_pause_body(r.list)) {
            self.reorder_cancel_keys();
        }
        match over_window {
            Some(w) => {
                let s = self.scale_of(w);
                // (the hosted page is no window: raised among them, it stayed shown after the menu closed, unhosted,
                //  its picture left over the game)
                if !self.hosted.is_some_and(|h| h.0 == w) {
                    self.z.retain(|x| *x != w);
                    self.z.push(w);
                }
                let take_focus = self.pause_body.is_none() || !self.passes_input(w);
                let returning =
                    self.pause_body.is_some() && self.hosted.is_some_and(|h| h.0 == w) && self.window_focus != Some(w);
                if returning {
                    self.release_window_input();
                }
                if take_focus {
                    self.focus_window(w);
                }
                let frame = self.window_frame(w).unwrap_or_default();
                let bar = self.title_bar(w).unwrap_or_default();
                let close = Self::close_of(bar);
                let grip = [frame[2] - GRIP * s, frame[3] - GRIP * s, frame[2], frame[3]];
                let resizable = self.has_grip(w);
                // (the hosted page is laid out by its host: never moved by a bar or resized by a grip. The Insert
                //  menu's page has no title bar either, its host draws its frame, and a click at its top is its first
                //  row's; a debug page, a Window, has its bar and its close box, tested where they were drawn)
                let chrome = !self.hosted.is_some_and(|h| h.0 == w);
                // (a window with `titleBar={false}`: no close box or bar to drag, a click at its top is its contents')
                let titled = self.has_title_bar(w);
                if titled && !chrome && inside(close, p) {
                    // (a debug page's close box: its host closes it, as Esc asks; its mod hears onClose when its host
                    //  lets it go, once)
                    self.host_asks |= out::CLOSE;
                } else if titled && inside(close, p) {
                    self.close_box(w);
                } else if titled && self.pop_box(w).is_some_and(|b| inside(b, p)) {
                    self.toggle_pop(w);
                } else if titled
                    && chrome
                    && inside(bar, p)
                    && !self.popped_out(w) // (its system window is moved by its host: `PopoutAsk::drag`)
                    && !self.fills_screen(w)
                {
                    self.widgets.drag = Some(Drag::Move(w, [p[0] - frame[0], p[1] - frame[1]]));
                } else if chrome && resizable && inside(grip, p) {
                    if let Some(props) = self.geometry(w) {
                        let grab = [frame[2] - p[0], frame[3] - p[1]];
                        let before = self.widgets.places.get(&w).copied();
                        let drawn = self.roots.get(&w).map_or([0.0; 2], |r| r.layout.size);
                        self.widgets.drag = Some(Drag::Resize(w, Grip { grab, props, before, drawn }));
                    }
                } else if let Some((k, thumb, track)) = self.scrollbar_at(w, p) {
                    // (a scrollbar: its thumb dragged from where it was taken; a press on its track brings the
                    //  thumb's middle there first)
                    let (now, grab) = if inside(thumb, p) {
                        (self.scroll_now(k), p[1])
                    } else {
                        let to = self.scroll_for_thumb(k, thumb, track, p[1] - (thumb[3] - thumb[1]) * 0.5);
                        (to, p[1])
                    };
                    self.widgets.easing.remove(&k);
                    self.widgets.scroll.entry(k).or_insert([0.0; 2])[1] = now;
                    self.repaint_root_of(k);
                    self.widgets.drag = Some(Drag::Scroll(k, grab, now));
                } else if let Some(h) = self.top_hit(w, p, &Hit::pointer_target) {
                    let k = (h.serial, h.id);
                    if self.reorder_handle(&h) {
                        self.reorder_press(w, &h, p);
                    } else if h.kind == Kind::Canvas {
                        if h.props.want & want::POINTER != 0 {
                            let s = self.scale_of(k);
                            self.post(
                                k.0,
                                k.1,
                                Ev::Pointer,
                                Payload::Pointer((p[0] - h.rect[0]) / s, (p[1] - h.rect[1]) / s, "down"),
                            );
                        }
                    } else if self.hit_enabled(w, &h) {
                        self.press_control(inp, k, &h, take_focus);
                    }
                } else if let Some(k) = self.labelled_at(w, p) {
                    // (a click on a row's name, a Field's label: its control takes the focus, as an HTML label's; a
                    //  Pressable beside it (a checkbox) is pressed too, as a label for a checkbox does)
                    if take_focus {
                        self.set_focus(Some(k));
                    }
                    if self.hit(k).is_some_and(|h| h.kind == Kind::Pressable) {
                        self.post_if(k, want::PRESS, Ev::Press, Payload::None);
                    }
                }
                if returning {
                    // A direct click chooses its control without first focusing the previous one.
                    if self.focus.is_some_and(|key| self.in_pause_body(key)) {
                        self.pause_return_focus = None;
                    } else {
                        self.restore_pause_focus();
                    }
                }
            }
            None => {
                // (a click outside every window gives the input back to the game; the windows stay open)
                self.window_focus = None;
                self.end_edit(true);
            }
        }
    }

    /// A control pressed with the pointer (`h`, not disabled): it takes the press and the focus, and what its kind does.
    fn press_control(&mut self, inp: &Input, k: Key, h: &Hit, take_focus: bool) {
        let p = inp.pointer;
        let s = self.scale_of(k);
        self.press = Some(k);
        self.tab_focus = None;
        if self.editor.as_ref().is_some_and(|e| e.0 != k && !(inp.pause_pointer_isolated() && self.in_pause_body(e.0)))
        {
            self.end_edit(true);
        }
        // (a Section's title clicked leaves the focus where it was, so nothing lights: the keys go on from there; from
        //  the title when the focus is in the rows it shuts)
        if h.is_section_title() {
            if h.props.selected && self.focus.is_some_and(|f| self.in_section(h, f)) {
                self.set_focus_still(k);
            }
            return;
        }
        if take_focus {
            self.set_focus(Some(k));
        }
        match h.kind {
            Kind::Slider => {
                // (a press on the thumb keeps where on it it was grabbed; elsewhere the thumb jumps under the pointer)
                let t = h.span.unwrap_or_else(|| {
                    paint::slider_track(h.rect, paint::slider_text(&h.props, h.props.value).is_some(), false)
                });
                let span = if h.props.max > h.props.min { h.props.max - h.props.min } else { 1.0 };
                #[allow(clippy::cast_possible_truncation)]
                let share = ((h.props.value - h.props.min) / span).clamp(0.0, 1.0) as f32;
                let thumb = t[0] + (t[1] - t[0]) * share;
                let grab = inp.pointer[0] - thumb;
                self.slider_grab = if grab.abs() <= (h.rect[3] - h.rect[1]) * 0.22 { grab } else { 0.0 };
                self.widgets.drag = Some(Drag::Slider(k));
                self.drag_to(inp.pointer);
            }
            Kind::Compare => self.widgets.drag = Some(Drag::Compare(k)),
            Kind::List => {
                // (the row under the pointer selected; the selected row pressed when let go over the list, unless with
                //  `clickSelectsFirst` the button went down anywhere but on it: another row, or no row)
                let row = self.list_row_at(h, p);
                let selected = self.widgets.selected_of(k, &h.props);
                // (a click on a heading presses nothing)
                if h.props.click_selects_first || (row.is_none() && self.list_heading_at(h, p)) {
                    self.list_chose = Some((k, row.filter(|_| row == selected)));
                }
                if let Some(row) = row.filter(|&r| Some(r) != selected) {
                    self.select_list_row(k, row, h.props.selected_index);
                    self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(f64::from(row)));
                    self.dirty_root_of(k);
                }
            }
            Kind::TextInput if take_focus => {
                if self.editor.is_none() {
                    self.begin_edit(k);
                }
                let fonts = &mut self.fonts;
                if let Some((_, e, _)) = &mut self.editor {
                    e.click(fonts, (p[0] - h.rect[0]) / s - 12.0, (p[1] - h.rect[1]) / s, inp.has(flag::SHIFT));
                }
            }
            Kind::Keybind if take_focus => self.set_listening(Some(k)),
            Kind::Choice => {
                let step = match h.choice_part(p[0]) {
                    Some(paint::FieldPart::Left) => -1,
                    Some(paint::FieldPart::Right) => 1,
                    _ if inp.pause_pointer_isolated()
                        && self.widgets.popup.is_some_and(|p| self.in_pause_body(p.key)) =>
                    {
                        return;
                    }
                    _ => return self.open_popup(k, h),
                };
                self.post_if(
                    k,
                    want::CHANGE,
                    Ev::Change,
                    Payload::Number(choice_value(&h.props, if h.rtl { -step } else { step })),
                );
            }
            Kind::Tabs => {
                if let Some(t) = self.tab_at(h, p).and_then(|t| u32::try_from(t).ok()) {
                    // (a click switches the tab and leaves the focus where the click put it, on the bar, as a
                    //  browser's: no ring in the pointer's mode; the tab keys and Down hand it to the panel)
                    self.choose_tab(k, h, t, false);
                }
            }
            _ => {}
        }
    }

    /// Whether control `f` is in the rows under Section title `title`: past it, before the next title.
    fn in_section(&self, title: &Hit, f: Key) -> bool {
        let Some(hits) = self
            .roots
            .iter()
            .find(|(k, r)| k.0 == title.serial && r.painted.hits.iter().any(|h| h.id == title.id))
            .map(|(_, r)| &r.painted.hits)
        else {
            return false;
        };
        hits.iter()
            .skip_while(|h| h.id != title.id)
            .skip(1)
            .take_while(|h| !h.is_section_title())
            .any(|h| (h.serial, h.id) == f)
    }

    /// The left button let go: a press over its control, a drag's end.
    fn left_release(&mut self, p: [f32; 2], over_footer: bool) {
        let chose = self.list_chose.take();
        // A release over an overlapping action cancels a body click. Always finish active drags.
        if let Some(k) = self.press.take().filter(|_| !over_footer) {
            let still = if self.in_pause_body(k) {
                self.pause_release_exposed(k, p)
            } else {
                let root = self.mods.get(&k.0).map(|d| (k.0, d.root_of(k.1)));
                self.hit(k).is_some_and(|h| match root.and_then(|r| self.map_clip(r)) {
                    Some(clip) => crate::map::click_rect(clip, h.visible).is_some_and(|r| crate::map::in_rect(r, p)),
                    None => inside(h.visible, p),
                })
            };
            let kind = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| n.kind);
            if still && kind == Some(Kind::Pressable) {
                self.post_if(k, want::PRESS, Ev::Press, Payload::None);
            }
            // (a List's row: the one selected as it is let go; with `clickSelectsFirst`, only the selected row the
            //  button went down on, if the selection has not moved meanwhile)
            if still
                && kind == Some(Kind::List)
                && let Some(props) = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)).map(|n| Arc::clone(&n.props))
                && let Some(n) = self.widgets.selected_of(k, &props)
                && !props.headings.contains(&n)
                && chose.is_none_or(|(c, row)| c != k || row == Some(n))
            {
                self.post_if(k, want::PRESS, Ev::Press, Payload::Number(f64::from(n)));
            }
        }
        match self.widgets.drag.take() {
            Some(Drag::Reorder) => self.reorder_drop(),
            Some(Drag::Move(k, _)) => {
                if let Some(pl) = self.widgets.places.get(&k).copied() {
                    self.post_if(k, want::MOVE, Ev::Move, Payload::Point(pl.x, pl.y));
                }
            }
            Some(Drag::Resize(k, g)) => {
                // (onResize says the size it is laid out at, its style's limits applied, once this tick's last move
                //  is laid out: after the paint)
                self.resize_settle = Some((k, g.before, g.drawn));
                if let Some(r) = self.roots.get_mut(&k) {
                    r.dirty = true;
                }
            }
            Some(Drag::Slider(k)) => {
                if let Some(v) = self.widgets.pending.remove(&k) {
                    let n = self
                        .mods
                        .get(&k.0)
                        .and_then(|d| d.nodes.get(&k.1))
                        .map(|n| (n.props.commit_on_release, n.props.value));
                    if n.is_some_and(|(commit, now)| commit || (now - v).abs() > f64::EPSILON) {
                        self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(v));
                    }
                    self.dirty_root_of(k);
                }
            }
            _ => {}
        }
    }

    /// A Keybind waiting (`k`) takes the first key (the modifiers too: the renderer sends them while it listens,
    /// [`out::LISTENS`]); Back stops it, Delete clears it (its value `""`: no key).
    fn listen_key(&mut self, k: Key, inp: &Input) {
        if self.cancel_capture(k, inp) {
            self.set_listening(None);
            self.dirty_root_of(k);
            return;
        }
        let first =
            inp.keys.iter().copied().filter(|v| *v != vk::ESCAPE).find(|v| *v == vk::DELETE || key_name(*v).is_some());
        if let Some(name) = first.and_then(|v| if v == vk::DELETE { Some(String::new()) } else { key_name(v) }) {
            self.set_listening(None);
            self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(name));
            self.dirty_root_of(k);
        }
    }

    /// A pad Keybind waiting (`k`) takes a controller input or a chord of them ([`Input::pad`], the buttons themselves):
    /// every input pressed while it listens, named once all are let go (`binds::chord::name`, the game's faces by their
    /// letters); one held as it began (the A that started it) only once let go and pressed again. The controller's moves
    /// are no moves meanwhile (B, the D-pad and the shoulders are inputs to take), so it stops by itself after
    /// [`PAD_LISTEN_NS`] with no input down (the A that started it held counts as down); the keyboard's Esc stops it, Delete clears it (`""`), and no other key is
    /// a button. The game's window no longer in front ([`Input::pad_lost`]) stops it too, with no change: the inputs not
    /// seen held were not let go.
    fn listen_pad(&mut self, k: Key, inp: &Input) {
        let esc = inp.keys.contains(&vk::ESCAPE) || inp.pad_lost;
        if esc || inp.keys.contains(&vk::DELETE) {
            self.set_listening(None);
            if !esc {
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(String::new()));
            }
            self.dirty_root_of(k);
            return;
        }
        // (one input's Keybind, a game control's: its first input, by its place on the controller; an ocarina note's
        // takes the right stick's ways too, `ways`)
        let (one, ways) =
            self.listening_node().map_or((false, false), |n| (n.props.pad_one, n.props.pad_one && n.props.ways));
        let inputs = if ways { binds::chord::NOTE_INPUTS } else { binds::chord::INPUTS };
        let faces = if one { [0; 4] } else { inp.pad_faces.unwrap_or(binds::chord::NINTENDO_FACES) };
        // (each present merged since the last tick in its order, then this one's: the chord ends at the first that let
        // every input it took go)
        let mut quiet = true;
        for pad in inp.pad_trail.iter().chain([inp.pad]) {
            let pad = pad & inputs;
            let [was, held_before] = self.chord;
            let held_before = held_before & pad;
            let held = pad & !held_before;
            let mut got = was | held;
            // (one input's: the first pressed, the lowest when several come together; the others only wait to be let go)
            if one && got != 0 {
                got = if was != 0 { was } else { got.isolate_lowest_one() };
            }
            self.chord = [got, held_before];
            // (quiet: no input down at all, the one that started it too, which counts again once let go)
            quiet &= pad == 0;
            if got != 0 && held == 0 {
                self.set_listening(None);
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(binds::chord::name_of(got, faces, inputs)));
                self.dirty_root_of(k);
                return;
            }
        }
        // (nothing pressed since it began, and nothing held, the A that started it too: after a while, it stops with no
        // change)
        if !quiet || inp.now_ns == 0 {
            self.chord_quiet_since = None;
            return;
        }
        let since = *self.chord_quiet_since.get_or_insert(inp.now_ns);
        if inp.now_ns - since >= PAD_LISTEN_NS {
            self.set_listening(None);
            self.dirty_root_of(k);
        }
    }

    /// The Keybind listening's node, if one listens.
    fn listening_node(&self) -> Option<&Node> {
        self.widgets.listening.and_then(|k| self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)))
    }

    /// The Keybind listening is a pad's (`pad`): it takes the controller's buttons, not keys.
    fn listens_pad(&self) -> bool {
        self.listening_node().is_some_and(|n| n.props.pad)
    }

    /// A text being typed (`k`) takes the keys and the text.
    fn edit_keys(&mut self, k: Key, inp: &Input) {
        if self.cancel_capture(k, inp) {
            self.end_edit(false);
            return;
        }
        let mut changed = false;
        let mut submit = false;
        let fonts = &mut self.fonts;
        if let Some((_, e, _)) = &mut self.editor {
            for key in &inp.keys {
                // (Ctrl+C and Ctrl+X: the selection to the clipboard, the renderer's to write; X then deletes it)
                if inp.has(flag::CTRL) && (*key == vk::C || *key == vk::X) {
                    if let Some(t) = e.selected_text().filter(|t| !t.is_empty()) {
                        self.copied = Some(Arc::from(t));
                        if *key == vk::X && e.key(fonts, vk::DELETE, false, false) == EditOutcome::Changed {
                            changed = true;
                        }
                    }
                    continue;
                }
                match e.key(fonts, *key, inp.has(flag::SHIFT), inp.has(flag::CTRL)) {
                    EditOutcome::Changed => changed = true,
                    EditOutcome::Submit => submit = true,
                    _ => {}
                }
            }
            if !inp.text.is_empty() {
                e.insert(fonts, &inp.text);
                changed = true;
            }
            if inp.compose != self.last.compose {
                if inp.compose.is_empty() {
                    e.clear_compose(fonts);
                } else {
                    e.set_compose(fonts, &inp.compose, inp.compose_caret);
                }
            }
        }
        let text = self.editor.as_ref().map(|e| e.1.text().to_string()).unwrap_or_default();
        if changed {
            self.post_if(k, want::CHANGE, Ev::Change, Payload::Text(text.clone()));
            self.caret_t = 0.0;
        }
        if changed || inp.compose != self.last.compose || !inp.keys.is_empty() {
            self.dirty_root_of(k);
        }
        if submit {
            self.post_if(k, want::SUBMIT, Ev::Submit, Payload::Text(text));
            self.end_edit(true);
        }
    }

    /// The controller's and the keys' navigation in window `w`: Back, the control with the focus, Tabs, the focus moved.
    fn nav_input(&mut self, w: Key, inp: &Input) {
        let page_key = inp.keys.contains(&vk::PRIOR) || inp.keys.contains(&vk::NEXT);
        if inp.nav == 0 && !page_key {
            return;
        }
        let navigate =
            (page_key || nav_dir(inp.nav).is_some()) && inp.nav & (navb::BACK | navb::CONFIRM | navb::RESET) == 0;
        let hits = self.control_hits(w, navigate);
        let cur = self.focus.and_then(|f| hits.iter().find(|h| (h.serial, h.id) == f)).cloned();
        // (this window's focus in the row entered: one entered in another window leaves Back to this one)
        if inp.nav & navb::BACK != 0
            && self.entered.is_some()
            && cur.as_ref().and_then(|h| self.enter_row((h.serial, h.id))) == self.entered
        {
            self.enter(None);
            return;
        }
        if inp.nav & navb::BACK != 0 {
            if self.hosted.is_some_and(|h| h.0 == w) {
                // (the hosted page: its "@back" or "@no" control pressed, else the host goes back; one that hears a press
                //  in the document the focus is in first, then in each round it: a mod's sub-page in the Mods tab before
                //  the tab, from another mod's rows in it too)
                let own = cur.as_ref().and_then(|h| self.root_key((h.serial, h.id)));
                let find = |own: Option<Key>| {
                    ["@back", "@no"].iter().find_map(|fk| {
                        hits.iter().find(|h| {
                            let k = (h.serial, h.id);
                            h.props.focus_key.as_deref() == Some(*fk)
                                && self.hit_enabled(w, h)
                                && (own.is_none() || self.root_key(k) == own && self.props_want(k, want::PRESS))
                        })
                    })
                };
                let to = own
                    .and_then(|r| std::iter::once(r).chain(self.out_of(r).map(|o| o.1)).find_map(|r| find(Some(r))))
                    .or_else(|| find(None));
                match to {
                    Some(h) => {
                        let k = (h.serial, h.id);
                        self.post_if(k, want::PRESS, Ev::Press, Payload::None);
                    }
                    None => self.host_asks |= out::BACK,
                }
                return;
            }
            self.close_box(w);
            return;
        }
        if self.page_keys(&hits, cur.as_ref(), inp) {
            return;
        }
        if let Some(h) = &cur
            && (self.pause_clip(w).is_none() || (self.hit_enabled(w, h) && crate::draw::nonempty(h.visible)))
            && (self.nav_entered(w, &hits, h, inp) || self.nav_control(w, inp, h, &hits))
        {
            return;
        }
        if inp.nav & (navb::TAB_PREV | navb::TAB_NEXT) != 0
            // (in a window, the Tabs that shows the keys' caps before another; a page's are the menu's own)
            && let Some(t) = hits
                .iter()
                .filter(|_| self.hosted.map(|h| h.0) != Some(w))
                .find(|h| h.kind == Kind::Tabs && h.props.prompts)
                .or_else(|| hits.iter().find(|h| h.kind == Kind::Tabs))
        {
            let k = (t.serial, t.id);
            let tab_now = self.widgets.tab_of(k, &t.props);
            let n = u32::try_from(t.props.options.len()).unwrap_or(1).max(1);
            // (the banner's menu is the tab bar's last stop: R past the last tab lands on it, Q from it goes back to
            //  the tab bar, R from it to the first tab)
            let banner = hits.iter().find(|h| h.kind == Kind::Choice && h.props.banner).map(|h| (h.serial, h.id));
            let on_banner = banner.is_some() && cur.as_ref().is_some_and(|c| Some((c.serial, c.id)) == banner);
            if on_banner && inp.nav & navb::TAB_PREV != 0 {
                self.set_focus(Some(k));
                return;
            }
            // (the bar is a ring: R past the last tab, or Q before the first, lands on the banner's menu)
            if !on_banner
                && banner.is_some()
                && (inp.nav & navb::TAB_NEXT != 0 && tab_now + 1 >= n || inp.nav & navb::TAB_PREV != 0 && tab_now == 0)
            {
                self.set_focus(banner);
                return;
            }
            if on_banner && inp.nav & navb::TAB_NEXT != 0 {
                let t = t.clone();
                self.choose_tab(k, &t, 0, true);
                self.set_focus(Some(k));
                return;
            }
            let cur = tab_now;
            let next = if inp.nav & navb::TAB_PREV != 0 { (cur + n - 1) % n } else { (cur + 1) % n };
            let t = t.clone();
            self.choose_tab(k, &t, next, true);
            return;
        }
        // (Down on a tab bar: its panel's first control, wherever the layout puts it; a search over the rows passed, as
        //  a page's focus does not start on it: Up from the first row reaches it)
        if inp.nav & navb::DOWN != 0
            && let Some(t) = cur.as_ref().filter(|h| h.kind == Kind::Tabs)
            && let Some(to) = {
                let rows: Vec<Hit> = hits.iter().filter(|h| !h.is_search()).cloned().collect();
                Self::first_in_panel(&rows, (t.serial, t.id)).or_else(|| Self::first_in_panel(&hits, (t.serial, t.id)))
            }
        {
            self.tab_focus = None;
            self.set_focus(Some(to));
            return;
        }
        if let Some(dir) = nav_dir(inp.nav) {
            self.move_focus(&hits, cur.as_ref(), dir);
        }
    }

    /// Page Up and Page Down: the window's page scrolled by a section, the section's title to the top of its view (as far
    /// as it scrolls) and focused, the rows before the first title a section of their own; a page with no titles by a
    /// view, its first control shown focused. A list that other Scrolls have partly out of their view (a mod's own, in the
    /// menu's page) is brought into it first. True when one was pressed (not while a dropdown is open).
    fn page_keys(&mut self, hits: &[Hit], cur: Option<&Hit>, inp: &Input) -> bool {
        let down = inp.keys.contains(&vk::NEXT);
        if !down && !inp.keys.contains(&vk::PRIOR) || self.widgets.popup.is_some() {
            return false;
        }
        // (the outermost Scroll the focus is in, one of its own document's that scrolls, while some of it shows, before those
        //  round it: a mod's list in the Mods tab before the menu's; else the window's first)
        let sc = cur.and_then(|c| {
            let own = self.root_key((c.serial, c.id));
            let shows = |sk: Key| hits.iter().any(|h| (h.serial, h.id) == sk && crate::draw::nonempty(h.visible));
            let scrolls = |sk: &&Key| self.root_key(**sk) == own && self.scroll_most(**sk) > 0.5 && shows(**sk);
            c.scrollers.iter().rfind(scrolls).or(c.scrollers.last()).copied()
        });
        let sc = sc.or_else(|| {
            hits.iter().find(|h| h.kind == Kind::Scroll && h.visible[3] > h.visible[1]).map(|h| (h.serial, h.id))
        });
        let Some(sc) = sc else { return true };
        let Some(h) = hits.iter().find(|h| (h.serial, h.id) == sc) else { return true };
        // (its box, whole though the Scrolls round it cut what shows of it now)
        let outers = Arc::clone(&h.scrollers);
        let list = if outers.is_empty() { Some(h.visible) } else { self.hit(sc).map(|h| h.visible) };
        let Some(list) = list else { return true };
        let (s, tall) = (self.scale_of(sc), list[3] - list[1]);
        let (target, most) = (self.scroll_target(sc), self.scroll_most(sc).max(0.0));
        let ahead = (target - self.scroll_now(sc)) * s;
        // (not a row that a Scroll inside this one has out of its view: the focus would be on nothing seen)
        let boxes: Vec<&Hit> = hits.iter().filter(|h| matches!(h.kind, Kind::Scroll | Kind::List)).collect();
        let in_view = |h: &Hit| {
            let mid = (h.rect[1] + h.rect[3]) * 0.5;
            let mut inner = h.scrollers.iter().take_while(|sk| **sk != sc);
            inner.all(|sk| {
                let r = boxes.iter().find(|x| (x.serial, x.id) == *sk).map(|x| x.inside);
                r.is_none_or(|r| mid >= r[1] && mid <= r[3])
            })
        };
        let mut rows: Vec<&Hit> = hits
            .iter()
            .filter(|h| h.kind.focusable() && !h.props.disabled && !h.props.banner && h.scrollers.contains(&sc))
            .filter(|h| h.props.focus_key.as_deref() != Some("@back") && !h.is_search() && in_view(h))
            .collect();
        // (a slot's filler is listed after all of its slot's document, wherever the slot is in it)
        let above = |a: &&Hit, b: &&Hit| a.rect[1].total_cmp(&b.rect[1]);
        if !rows.is_sorted_by(|a, b| above(a, b).is_le()) {
            let doc = |h: &Hit| self.root_key((h.serial, h.id));
            let first = rows.first().and_then(|h| doc(h));
            if rows.iter().any(|h| doc(h) != first) {
                rows.sort_by(above);
            }
        }
        // (where a control is once the scroll under way is done, from the list's top)
        let top = |h: &Hit| h.rect[1] - ahead - list[1];
        if rows.is_empty() {
            return true;
        }
        // (what shows of the list; and how much of it can, once the Scrolls round it have it in view)
        let was = self.shown_in(&outers, list[1], tall);
        self.reveal_in(&outers, list[1], tall, 0.0);
        let [from, to] = self.shown_in(&outers, list[1], tall);
        let high = to - from;
        // (what comes to the top of the view, from the list's top as it is now, and the control focused there)
        let at = cur.and_then(|c| rows.iter().position(|h| (h.serial, h.id) == (c.serial, c.id)));
        let (line, to) = if rows.iter().any(|h| h.is_section_title()) {
            // (the sections' first controls: a title, and the page's first control when it is none)
            let starts: Vec<usize> =
                rows.iter().enumerate().filter(|(i, h)| *i == 0 || h.is_section_title()).map(|(i, _)| i).collect();
            let shown = |i: usize| {
                let h = rows[i];
                top(h) + h.rect[3] - h.rect[1] > was[0] && top(h) < was[1]
            };
            // (the section of the focus, else (it is elsewhere, or scrolled away) of the view's top)
            let here = match at.filter(|i| shown(*i)) {
                Some(i) => starts.iter().rposition(|x| *x <= i),
                None => starts.iter().rposition(|x| top(rows[*x]) <= was[0] + 1.0),
            };
            let next = match (here, down) {
                (Some(i), true) => i + 1,
                (Some(i), false) => i.saturating_sub(1),
                (None, _) => 0,
            };
            match starts.get(next) {
                Some(0) => (-target * s, Some(rows[0])),
                Some(i) => (top(rows[*i]), Some(rows[*i])),
                // (Page Down in the last section: its end, the page's last control, not back up to its title)
                None => ((most - target) * s + tall, rows.last().copied()),
            }
        } else {
            (if down { was[1] } else { was[0] - high }, None)
        };
        // (a list taller than the view round it: that part of it shown; what is left of the way, its own scroll's)
        let part = line.clamp(0.0, (tall - high).max(0.0));
        self.reveal_in(&outers, list[1] + part, high, 0.0);
        let offset = (target + (line - part) / s).clamp(0.0, most);
        // (with no titles, the first control whole in the view it scrolls to; at an end, the page's last or first)
        let to = to.or_else(|| {
            let moved = (offset - target) * s;
            if down && offset >= most && part >= tall - high - 0.5 {
                rows.last().copied()
            } else if !down && offset <= 0.0 && part <= 0.5 {
                rows.first().copied()
            } else {
                rows.iter().find(|h| top(h) - moved >= part - 0.5).copied()
            }
        });
        if let Some(to) = to {
            self.set_focus_still((to.serial, to.id));
        }
        self.ease_scroll(sc, offset);
        true
    }

    /// The `focusEnter` row a control is in (the nearest up its tree).
    fn enter_row(&self, k: Key) -> Option<Key> {
        let nodes = &self.mods.get(&k.0)?.nodes;
        let mut id = nodes.get(&k.1)?.parent;
        for _ in 0..crate::caps::DEPTH {
            let n = nodes.get(&id)?;
            if n.props.focus_enter {
                return Some((k.0, id));
            }
            id = n.parent;
        }
        None
    }

    /// The controls of a `focusEnter` row that take the focus, in reading order: line by line, when it wraps.
    fn entered_controls<'h>(&self, hits: &'h [Hit], row: Key) -> Vec<&'h Hit> {
        let mut left: Vec<&Hit> =
            hits.iter().filter(|h| h.takes_focus() && self.enter_row((h.serial, h.id)) == Some(row)).collect();
        let middle = |h: &Hit| (h.rect[1] + h.rect[3]) * 0.5;
        left.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
        let mut out = Vec::with_capacity(left.len());
        while let Some(first) = left.first() {
            // (a line: the controls whose middles are over the foot of its highest one)
            let foot = first.rect[3];
            let n = left.iter().take_while(|h| middle(h) < foot).count().max(1);
            let mut line: Vec<&Hit> = left.drain(..n).collect();
            line.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
            if line.first().is_some_and(|h| h.rtl) {
                line.reverse();
            }
            out.append(&mut line);
        }
        out
    }

    /// A `focusEnter` row entered, or left (`None`): the focus's highlight drawn again.
    fn enter(&mut self, row: Option<Key>) {
        if self.entered != row {
            self.entered = row;
            if let Some(f) = self.focus {
                self.dirty_root_of(f);
            }
        }
    }

    /// The navigation of a `focusEnter` row, the focus on its control `h`: Confirm enters it, and once entered the
    /// directions go between its controls (Left and Up to the one before, Right and Down to the one after) and not out
    /// of it, which Back does. A control that only the directions work keeps its own two: a Slider, a Compare and a Tabs
    /// Left and Right, a List Up and Down until its ends. Before, Left and Right change nothing, and Up and Down go past
    /// the row. True when it took it.
    fn nav_entered(&mut self, w: Key, hits: &[Hit], h: &Hit, inp: &Input) -> bool {
        let across = inp.nav & (navb::LEFT | navb::RIGHT) != 0;
        let along = inp.nav & (navb::UP | navb::DOWN) != 0;
        // (first: every tick comes here, and the row is looked for up the tree)
        if !across && !along && inp.nav & navb::CONFIRM == 0 {
            return false;
        }
        let k = (h.serial, h.id);
        let Some(row) = self.enter_row(k) else { return false };
        if self.entered != Some(row) {
            if inp.nav & navb::CONFIRM != 0 {
                self.enter(Some(row));
                return true;
            }
            // (Up and Down pass the row, whichever control stands for it: a List would step its items)
            if !across && let Some(dir) = nav_dir(inp.nav) {
                self.move_focus(hits, Some(h), dir);
            }
            return true;
        }
        if !across && !along {
            return false;
        }
        let own = match h.kind {
            Kind::Slider | Kind::Compare | Kind::Tabs => across,
            Kind::List => along,
            _ => false,
        };
        if own && self.nav_control(w, inp, h, hits) {
            return true;
        }
        let controls = self.entered_controls(hits, row);
        let at = controls.iter().position(|c| (c.serial, c.id) == k);
        let on = if across { (inp.nav & navb::RIGHT != 0) != h.rtl } else { inp.nav & navb::DOWN != 0 };
        let to = at.and_then(|i| if on { i.checked_add(1) } else { i.checked_sub(1) });
        if let Some(to) = to.and_then(|i| controls.get(i)).map(|c| (c.serial, c.id)) {
            self.set_focus(Some(to));
        }
        true
    }

    /// The navigation of the control with the focus (`h`): a value stepped, a confirm or a reset. True when it took it.
    fn nav_control(&mut self, w: Key, inp: &Input, h: &Hit, hits: &[Hit]) -> bool {
        let lr = |b: u32| -> i32 {
            let d = if b & navb::LEFT != 0 {
                -1
            } else if b & navb::RIGHT != 0 {
                1
            } else {
                0
            };
            if h.rtl { -d } else { d }
        };
        let k = (h.serial, h.id);
        let p = Arc::clone(&h.props);
        let horiz = lr(inp.nav);
        match h.kind {
            Kind::Slider if horiz != 0 => {
                let v = slider_value(&p, p.value, horiz, None);
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(v));
                return true;
            }
            Kind::Choice if horiz != 0 && p.banner => {
                // (the banner's menu: Left goes back to the tab bar it ends; Right wraps to its first tab)
                if let Some(t) = self.hits_of(w).into_iter().find(|x| x.kind == Kind::Tabs) {
                    if horiz > 0 {
                        self.choose_tab((t.serial, t.id), &t, 0, false);
                    }
                    self.set_focus(Some((t.serial, t.id)));
                }
                return true;
            }
            Kind::Choice if horiz != 0 => {
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(choice_value(&p, horiz)));
                return true;
            }
            Kind::Compare if horiz != 0 => {
                let v = (p.value + 0.05 * f64::from(horiz)).clamp(0.0, 1.0);
                self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(v));
                return true;
            }
            Kind::Tabs if horiz != 0 => {
                let t = self.widgets.tab_of(k, &p);
                let n = u32::try_from(p.options.len()).unwrap_or(1).max(1);
                // (Right past the last tab or Left before the first: the banner's menu, when the page has one; not from
                //  a focusEnter row, which Back alone leaves)
                if (horiz > 0 && t + 1 >= n || horiz < 0 && t == 0)
                    && self.enter_row(k).is_none()
                    && let Some(b) = self.hits_of(w).into_iter().find(|x| x.kind == Kind::Choice && x.props.banner)
                {
                    self.set_focus(Some((b.serial, b.id)));
                    return true;
                }
                let next = if horiz < 0 { (t + n - 1) % n } else { (t + 1) % n };
                self.choose_tab(k, h, next, false);
                return true;
            }
            Kind::List if h.scale > 0.0 && inp.nav & (navb::UP | navb::DOWN) != 0 => {
                let step = if inp.nav & navb::UP != 0 { -1 } else { 1 };
                let sel = self.widgets.selected_of(k, &p);
                if let Some(n) = nav::list_step_past(sel, p.count, step, &p.headings) {
                    self.select_list_row(k, n, p.selected_index);
                    self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(f64::from(n)));
                    // (the item reached scrolled into view, whether it is rendered yet or not)
                    let view = (h.inside[3] - h.inside[1]) / h.scale;
                    #[allow(clippy::cast_precision_loss)]
                    let mut top = n as f32 * p.item_size;
                    let mut high = p.item_size;
                    // (the headings right over it with it, while the view has room)
                    let mut over = n;
                    while over > 0 && p.headings.contains(&(over - 1)) && high + p.item_size <= view {
                        over -= 1;
                        top -= p.item_size;
                        high += p.item_size;
                    }
                    let off = self.scroll_target(k);
                    let to = off + nav::reveal_delta(top, high, off, view);
                    if to != off {
                        self.ease_scroll(k, to);
                    }
                    // (and in the Scrolls round the List, which may have some of it out of their view)
                    self.reveal_in(&h.scrollers, h.inside[1] + (top - to) * h.scale, high * h.scale, 0.0);
                    self.dirty_root_of(k);
                    return true;
                }
            }
            _ => {}
        }
        if inp.nav & navb::CONFIRM != 0 {
            match h.kind {
                Kind::Pressable => {
                    if self.pause_clip(w).is_some() {
                        if let Some((before, _)) = self.pause_confirm.replace((k, 0.12))
                            && before != k
                        {
                            self.dirty_root_of(before);
                        }
                        self.dirty_root_of(k);
                    }
                    self.post_if(k, want::PRESS, Ev::Press, Payload::None);
                    // (a hosted page's "@close" control: pressed, then the host closes, as Back closes it)
                    let fk = p.focus_key.as_deref().unwrap_or("");
                    if self.hosted.is_some_and(|h| h.0 == w) && (fk == "@close" || fk.starts_with("@close:")) {
                        self.host_asks |= out::CLOSE;
                    }
                }
                Kind::List => {
                    if let Some(n) = self.widgets.selected_of(k, &p)
                        && !p.headings.contains(&n)
                        && self.list_row_exposed(hits, h, n)
                    {
                        self.post_if(k, want::PRESS, Ev::Press, Payload::Number(f64::from(n)));
                    }
                }
                Kind::TextInput => self.begin_edit(k),
                Kind::Keybind => {
                    self.set_listening(Some(k));
                    self.dirty_root_of(k);
                }
                // (the keys' and the pad's Choice opens as the pointer's: a dropdown, its cursor on its value)
                Kind::Choice => self.open_popup(k, h),
                // (Confirm on a tab title: that tab chosen again, which takes a page with sub-pages back to its top)
                Kind::Tabs => {
                    let t = self.widgets.tab_of(k, &h.props);
                    self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(f64::from(t)));
                }
                _ => {}
            }
            return true;
        }
        if inp.nav & navb::RESET != 0 {
            self.post_if(k, want::RESET, Ev::Reset, Payload::None);
            return true;
        }
        false
    }

    /// The focus moved `dir` from `cur` among window's controls `hits` (and its Lists).
    fn move_focus(&mut self, hits: &[Hit], cur: Option<&Hit>, dir: Dir) {
        self.tab_focus = None;
        // (not the banner's menu: the tab bar's last stop, reached from it alone. Up and Down into a search over the
        //  rows reach its field, not the button beside it (its focus key's ":keys"): Right reaches that)
        let into_search = matches!(dir, Dir::Up | Dir::Down) && !cur.is_some_and(Hit::is_search);
        let side = |h: &Hit| h.is_search() && h.props.focus_key.as_deref().is_some_and(|k| k.ends_with(":keys"));
        let focusable: Vec<&Hit> =
            hits.iter().filter(|h| h.takes_focus() && !h.props.banner).filter(|h| !(into_search && side(h))).collect();
        let on_page = self.hosted.map(|h| h.0) == self.window_focus;
        if on_page && self.pause_body.is_some() && focusable.is_empty() && self.scroll_pause_text(hits, dir) {
            return;
        }
        let shows = |h: &Hit| h.visible[2] > h.visible[0] && h.visible[3] > h.visible[1];
        let items: Vec<Item> = focusable
            .iter()
            // (a control scrolled out of its Scroll's view is reached too, and the focus reveals it, so Down walks
            // a scrolling page to its end; not a List's rows, which the List walks itself)
            .map(|h| {
                let in_scroll = h
                    .scrollers
                    .first()
                    .is_some_and(|sc| hits.iter().any(|x| (x.serial, x.id) == *sc && x.kind == Kind::Scroll));
                // (a page's Back is its header's, across the page: Up from the first row reaches it wherever that row's
                //  control is)
                let mut rect = h.rect;
                if h.props.focus_key.as_deref() == Some("@back")
                    && let Some(view) =
                        h.scrollers.first().and_then(|sc| hits.iter().find(|x| (x.serial, x.id) == *sc)).map(|x| x.rect)
                {
                    (rect[0], rect[2]) = (view[0], view[2]);
                }
                Item { rect, shown: shows(h) || in_scroll }
            })
            .collect();
        // (the stops: a control, or a focusEnter row as one, its box its controls' together: gone to at its first, left
        //  from whichever has the focus)
        let mut stops: Vec<(Item, &Hit, Option<Key>)> = Vec::with_capacity(items.len());
        let mut at = None;
        for (h, item) in focusable.iter().zip(items) {
            let k = (h.serial, h.id);
            let row = self.enter_row(k);
            let i = match stops.iter().position(|s| row.is_some() && s.2 == row) {
                Some(i) => {
                    let (a, b) = (&mut stops[i].0, item.rect);
                    a.rect = [a.rect[0].min(b[0]), a.rect[1].min(b[1]), a.rect[2].max(b[2]), a.rect[3].max(b[3])];
                    a.shown |= item.shown;
                    i
                }
                None => {
                    stops.push((item, *h, row));
                    stops.len() - 1
                }
            };
            if cur.is_some_and(|c| (c.serial, c.id) == k) {
                at = Some(i);
            }
        }
        let items: Vec<Item> = stops.iter().map(|s| s.0).collect();
        // (a control that takes Left and Right itself, or a row not entered, which lets neither out: Up and Down reach what
        //  is beside it, when nothing else is that way)
        let keeps_sides = cur.is_some_and(|c| {
            matches!(c.kind, Kind::Slider | Kind::Choice | Kind::Compare | Kind::Tabs)
                || self.enter_row((c.serial, c.id)).is_some()
        });
        // (Left and Right in a tab's panel go to its own controls first: not to one over or under it that is nearer)
        let panel =
            cur.filter(|_| matches!(dir, Dir::Left | Dir::Right)).and_then(|c| self.tab_panel((c.serial, c.id)));
        let in_panel = panel.and_then(|panel| {
            let own: Vec<Item> = items
                .iter()
                .zip(&stops)
                .map(|(item, s)| Item {
                    shown: item.shown && self.tab_panel((s.1.serial, s.1.id)) == Some(panel),
                    ..*item
                })
                .collect();
            nav::nav_focus(&own, at, dir)
        });
        // (Up and Down leave a Scroll, the innermost first, once none of its controls is out of view that way: one past a
        //  long text is farther than the tab bar over the view, but comes before it)
        let still_in = |to: usize| {
            let c = cur.filter(|_| matches!(dir, Dir::Up | Dir::Down))?;
            let to = stops.get(to)?.1;
            let mut left = c.scrollers.iter().filter(|sc| !to.scrollers.contains(sc)).peekable();
            left.peek()?;
            // (the rows of a list the focus is not in are where the list is: those out of its view are laid over or under
            //  it, past the focus, though the list is beside it or on its other side)
            let lists: Vec<&Hit> = hits
                .iter()
                .filter(|h| matches!(h.kind, Kind::Scroll | Kind::List) && !c.scrollers.contains(&(h.serial, h.id)))
                .collect();
            // (half a pixel, as nav.rs has it: a list flush with the focus is past it however the edges round)
            let that_way = |l: &Hit| match dir {
                Dir::Up => l.rect[3] <= c.rect[1] + 0.5,
                _ => l.rect[1] >= c.rect[3] - 0.5,
            };
            let in_box = |l: &Hit, r: [f32; 4]| (l.rect[1]..=l.rect[3]).contains(&((r[1] + r[3]) * 0.5));
            let of_list = |sk: &Key, r: [f32; 4]| {
                lists.iter().find(|l| (l.serial, l.id) == *sk).is_none_or(|l| that_way(l) || in_box(l, r))
            };
            left.find_map(|sc| {
                let own: Vec<Item> = items
                    .iter()
                    .zip(&stops)
                    .map(|(item, s)| Item {
                        shown: item.shown
                            && s.1.scrollers.contains(sc)
                            && s.1.scrollers.iter().all(|sk| of_list(sk, item.rect)),
                        ..*item
                    })
                    .collect();
                // (one out of view that way keeps it in the Scroll, and it goes to the nearest there, one in view on the
                //  way too; from a control out of view itself, any of the Scroll's)
                let hidden = |s: &(Item, &Hit, Option<Key>)| !shows(c) || !shows(s.1);
                let past: Vec<Item> =
                    own.iter().zip(&stops).map(|(item, s)| Item { shown: item.shown && hidden(s), ..*item }).collect();
                nav::nav_focus(&past, at, dir).and_then(|_| nav::nav_focus(&own, at, dir))
            })
        };
        if let Some((_, h, row)) = in_panel
            .or_else(|| nav::nav_focus(&items, at, dir).map(|to| still_in(to).unwrap_or(to)))
            .or_else(|| keeps_sides.then(|| nav::nav_focus_beside(&items, at, dir)).flatten())
            .and_then(|i| stops.get(i))
        {
            let first = row.and_then(|r| self.entered_controls(hits, r).first().map(|h| (h.serial, h.id)));
            self.set_focus(first.or(Some((h.serial, h.id))));
        } else if dir == Dir::Down && on_page && self.pause_footer.enter() {
            self.set_ring(false);
        }
    }

    /// A tab chosen by the player; `to_panel`: its panel's first control takes the focus once it shows (the tab keys and
    /// shoulder buttons), else the focus stays on the tab bar (Left and Right on it, a click).
    fn choose_tab(&mut self, k: Key, h: &Hit, t: u32, to_panel: bool) {
        // A click or a navigation key supersedes any queued wheel turns.
        if let Some(banner) = self.widgets.banner.as_mut().filter(|b| b.key == k) {
            banner.clear_wheel();
        }
        self.apply_tab(k, h, t, to_panel);
    }

    fn apply_tab(&mut self, k: Key, h: &Hit, t: u32, to_panel: bool) {
        let n = u32::try_from(h.props.options.len()).unwrap_or(0);
        if t >= n {
            return;
        }
        if h.props.selected_index.is_none() {
            let previous = self.widgets.tab.insert(k, t);
            if self.in_pause_body(k) {
                self.pause_selections.push(pause_input::Selection::Tab {
                    key: k,
                    previous,
                    offset: self.widgets.tab_off.get(&k).copied(),
                });
            }
            self.dirty_root_of(k);
        }
        self.tab_focus = to_panel.then_some((k, t));
        self.post_if(k, want::CHANGE, Ev::Change, Payload::Number(f64::from(t)));
    }

    /// A tab the player switched to: once its panel shows a control, the first takes the focus (the first after the
    /// Tabs among the window's controls, a slot's fillers' too). True when it moved.
    fn focus_new_tab(&mut self, w: Key) -> bool {
        let Some((tk, t)) = self.tab_focus else { return false };
        if tk.0 != w.0 {
            return false;
        }
        let hits = self.hits_of(w);
        let Some(ti) = hits.iter().position(|h| (h.serial, h.id) == tk) else { return false };
        if self.widgets.tab_of(tk, &hits[ti].props) != t {
            return false; // (the mod has not shown it yet: its old panel still drawn)
        }
        // (its first row: a Section's title over it is reached by Up from it, and by Down from the bar)
        if let Some(to) = self.remembered(w) {
            self.set_focus_still(to);
            return true;
        }
        let rows: Vec<Hit> = hits.iter().filter(|h| !h.is_heading()).cloned().collect();
        let first = Self::first_in_panel(&rows, tk).or_else(|| Self::first_in_panel(&hits, tk));
        let Some(to) = first else { return false };
        self.set_focus(Some(to));
        true
    }

    /// The panel of its nearest Tabs that control `k` is in.
    fn tab_panel(&self, k: Key) -> Option<Key> {
        let nodes = &self.mods.get(&k.0)?.nodes;
        let mut id = k.1;
        for _ in 0..crate::caps::DEPTH {
            let parent = nodes.get(&id)?.parent;
            if nodes.get(&parent)?.kind == Kind::Tabs {
                return Some((k.0, id));
            }
            id = parent;
        }
        None
    }

    /// The first control of Tabs `tk`'s panel shown: the first after it among the window's controls `hits`.
    fn first_in_panel(hits: &[Hit], tk: Key) -> Option<Key> {
        let ti = hits.iter().position(|h| (h.serial, h.id) == tk)?;
        // (a hidden panel's controls are painted with no size: not those)
        hits[ti + 1..]
            .iter()
            .filter(|h| h.rect[2] > h.rect[0] && h.rect[3] > h.rect[1])
            // (a List with rows too: one control, though its kind is none of the focusable ones)
            .find(|h| {
                h.takes_focus()
                    && h.kind != Kind::Tabs
                    && !h.props.banner
                    && (h.kind != Kind::List || h.props.count > 0)
            })
            .map(|h| (h.serial, h.id))
    }

    /// Every mod's mounted trees as plain data, for `mod test` (`game.ui.tree()`): `[{mod, root, surface, node}]`,
    /// each node `{id, kind, text?, value?, props?, children}`: `value` a Keybind's or a TextInput's text, a Slider's,
    /// a Choice's or a Compare's number; `props` what a test finds a control by and reads, those given (focusKey,
    /// label, help, title, options, selected, disabled, autoFocus, focusEnter, name, of, unit, dock, passInput, a handle's part).
    #[must_use]
    pub fn tree(&self) -> serde_json::Value {
        fn node(d: &ModDoc, id: u32, depth: usize, laid: Option<&RootLayout>) -> serde_json::Value {
            let Some(n) = d.nodes.get(&id) else { return serde_json::Value::Null };
            let mut o = serde_json::Map::new();
            o.insert("id".into(), id.into());
            o.insert("kind".into(), n.kind.name().into());
            if n.kind == Kind::Text {
                o.insert("text".into(), (*n.text).into());
            }
            let p = &n.props;
            if let Some(t) = &p.text {
                o.insert("value".into(), (**t).into());
            } else if matches!(n.kind, Kind::Slider | Kind::Choice | Kind::Compare) {
                o.insert("value".into(), p.value.into());
            }
            // (not laid out, a tab's panel not shown; or by its own style, where no layout says)
            let gone = n.props.style.as_ref().is_some_and(|ids| d.styles.gone(ids));
            if gone || laid.is_some_and(|l| !l.index.contains_key(&id)) {
                o.insert("hidden".into(), true.into());
            }
            let mut props = serde_json::Map::new();
            let texts = [
                ("focusKey", &p.focus_key),
                ("label", &p.label),
                ("help", &p.help),
                ("page", &p.page),
                ("title", &p.title),
                ("name", &p.slot),
                ("of", &p.slot_of),
                ("unit", &p.unit),
            ];
            for (k, v) in texts {
                if let Some(v) = v {
                    props.insert(k.into(), (**v).into());
                }
            }
            if !p.options.is_empty() {
                props.insert("options".into(), p.options.iter().map(|t| serde_json::Value::from(&**t)).collect());
            }
            // (a Keybind that takes a controller's button or chord: "one" for one input, a game control's)
            if p.pad {
                props.insert("pad".into(), if p.pad_one { "one".into() } else { true.into() });
            }
            if let Some(i) = p.selected_index {
                props.insert("selected".into(), i.into());
            } else if p.selected {
                props.insert("selected".into(), true.into());
            }
            for (k, on) in [
                ("disabled", p.disabled),
                ("autoFocus", p.auto_focus),
                ("passInput", p.pass_input),
                ("banner", p.banner),
                ("focusEnter", p.focus_enter),
                ("ways", p.ways),
            ] {
                if on {
                    props.insert(k.into(), true.into());
                }
            }
            if let Some(dock) = p.dock {
                props.insert("dock".into(), dock.name().into());
            }
            if let Some(k) = p.scale {
                props.insert("displayScale".into(), k.into());
            }
            if p.part == Some(crate::ops::Part::Handle) {
                props.insert("part".into(), "handle".into());
            }
            if !props.is_empty() {
                o.insert("props".into(), props.into());
            }
            if depth < crate::caps::DEPTH {
                let kids: Vec<serde_json::Value> = n.children.iter().map(|c| node(d, *c, depth + 1, laid)).collect();
                o.insert("children".into(), kids.into());
            }
            o.into()
        }
        let mut out = Vec::new();
        for (s, d) in &self.mods {
            for r in &d.roots {
                let surface = match d.nodes.get(r).and_then(|n| n.mount) {
                    Some(Surface::Hud { .. }) => "hud",
                    Some(Surface::Window { .. }) => "window",
                    Some(Surface::Settings) => "settings",
                    Some(Surface::Debug) => "debug",
                    Some(Surface::Pause { .. }) => "pause",
                    Some(Surface::World) => "world",
                    Some(Surface::Slot { .. }) => "slot",
                    Some(Surface::Map { .. }) => "map",
                    Some(Surface::Screen | Surface::MenuCards | Surface::ScreenOverHost) => "screen",
                    None => continue,
                };
                let laid = self.roots.get(&(*s, *r)).map(|r| &r.layout).filter(|l| !l.nodes.is_empty());
                let closed =
                    self.widgets.closed.get(&(*s, *r)).copied().unwrap_or(false) || self.expired.contains(&(*s, *r));
                // (a HUD root alone: whether it goes with the game's HUD)
                let with_game = match d.nodes.get(r).and_then(|n| n.mount) {
                    Some(Surface::Hud { alone, .. }) => Some(!alone),
                    _ => None,
                };
                let mut root = serde_json::json!({ "mod": s, "modId": &*d.id, "root": r, "surface": surface,
                    "closed": closed, "node": node(d, *r, 1, laid) });
                if let Some(with) = with_game {
                    root["hideWithGame"] = with.into();
                }
                out.push(root);
            }
        }
        out.into()
    }

    /// The node a test names: by id, or the first Text whose text is `text` (or holds it), then the nearest control
    /// it is inside (for `press`).
    #[must_use]
    pub fn find(&self, text: &str) -> Option<Key> {
        for (s, d) in &self.mods {
            let mut ids: Vec<&u32> = d.nodes.keys().collect();
            ids.sort_unstable();
            for id in ids {
                let n = &d.nodes[id];
                if n.kind == Kind::Text && (&*n.text == text || n.text.contains(text)) {
                    let mut at = *id;
                    let mut steps = 0;
                    while let Some(x) = d.nodes.get(&at) {
                        if x.kind.focusable() || steps > crate::caps::DEPTH {
                            return Some((*s, at));
                        }
                        if x.parent == 0 {
                            break;
                        }
                        at = x.parent;
                        steps += 1;
                    }
                    return Some((*s, *id));
                }
            }
        }
        None
    }

    /// The player gives a control a value at once, as its own input would (for `mod test`, `game.ui.change`): a
    /// Slider's or a Choice's number, a Tabs' tab, a List's row, a TextInput's text, a Keybind's key; heard as its
    /// change at the mod's next frame. False when it is no such control, is disabled or hears no change.
    pub fn change(&mut self, k: Key, payload: Payload) -> bool {
        let Some(n) = self.mods.get(&k.0).and_then(|d| d.nodes.get(&k.1)) else { return false };
        let (kind, p) = (n.kind, Arc::clone(&n.props));
        if p.disabled || !self.props_want(k, want::CHANGE) {
            return false;
        }
        let index = match &payload {
            Payload::Number(v) if *v >= 0.0 && v.fract() == 0.0 => u32::try_from(*v as u64).ok(),
            _ => None,
        };
        match (kind, &payload) {
            (Kind::Tabs, _) => {
                let Some(t) = index.filter(|t| (*t as usize) < p.options.len()) else { return false };
                if p.selected_index.is_none() {
                    self.widgets.tab.insert(k, t);
                    self.dirty_root_of(k);
                }
            }
            (Kind::List, _) => {
                let Some(i) = index.filter(|i| *i < p.count) else { return false };
                self.widgets.list.insert(k, (i, p.selected_index));
                self.dirty_root_of(k);
            }
            (Kind::Slider | Kind::Choice | Kind::Compare, Payload::Number(_))
            | (Kind::TextInput | Kind::Keybind, Payload::Text(_)) => {}
            _ => return false,
        }
        self.post(k.0, k.1, Ev::Change, payload);
        true
    }

    /// The player acts on a control at once, as its own input would (for `mod test`: `game.ui.activate`, `submit`,
    /// `reset`): a Pressable pressed (its confirm), a TextInput's text submitted (its Enter), a control's default asked
    /// for (Delete); heard at the mod's next frame. False when it is disabled or hears no such event.
    pub fn act(&mut self, k: Key, kind: Ev, payload: Payload) -> bool {
        let w = match kind {
            Ev::Press => want::PRESS,
            Ev::Submit => want::SUBMIT,
            Ev::Reset => want::RESET,
            _ => return false,
        };
        if !self.node_enabled(k) || !self.props_want(k, w) {
            return false;
        }
        self.post(k.0, k.1, kind, payload);
        true
    }

    /// Where a node was drawn, target px (its middle), for a test's click.
    #[must_use]
    pub fn middle_of(&self, k: Key) -> Option<[f32; 2]> {
        if let Some(h) = self.hit(k) {
            return Some([(h.rect[0] + h.rect[2]) * 0.5, (h.rect[1] + h.rect[3]) * 0.5]);
        }
        let r = self.layout_of(k.0, k.1)?;
        Some([(r[0] + r[2] * 0.5) * self.scale, (r[1] + r[3] * 0.5) * self.scale])
    }

    /// The input of a present with nothing pressed, for the tests: the pointer at `p`.
    #[must_use]
    pub fn pointer_input(p: [f32; 2]) -> Input {
        Input { flags: flag::POINTER_IN, pointer: p, ..Input::default() }
    }

    /// A place a window was dragged to, as the player left it (the tests).
    #[must_use]
    pub fn place_of(&self, k: Key) -> Option<Place> {
        self.widgets.places.get(&k).copied()
    }

    /// Every window mounted, back to front, for `mod test` (`game.ui.windows()`): `{mod, root, title, open, focused,
    /// x, y, width, height}`, its frame in target px (its title bar included; 0 until it is first drawn). Closed by
    /// the player is `open: false`; closed by its mod, it is not mounted.
    #[must_use]
    pub fn windows(&self) -> serde_json::Value {
        let list: Vec<serde_json::Value> = self
            .z
            .iter()
            .filter_map(|k| {
                let n = self.mods.get(&k.0)?.nodes.get(&k.1)?;
                let f = self.window_frame(*k).unwrap_or_default();
                Some(serde_json::json!({
                    "mod": k.0, "root": k.1, "title": n.props.title.as_deref().unwrap_or(""),
                    "open": !self.widgets.closed.get(k).copied().unwrap_or(false),
                    "focused": self.window_focus == Some(*k),
                    "x": f[0], "y": f[1], "width": f[2] - f[0], "height": f[3] - f[1],
                }))
            })
            .collect();
        list.into()
    }

    /// Where the player presses on a window, target px: its title bar's middle, its close box's and its resize
    /// grip's (what `game.ui.close`, `move` and `resize` press; a window with no title bar has only its grip); none
    /// until it is drawn.
    #[must_use]
    pub fn window_handles(&self, k: Key) -> Option<[[f32; 2]; 3]> {
        let f = self.window_frame(k)?;
        let s = self.scale_of(k);
        // (its bar as a press tests it: the hosted page's as it was drawn; with none, where one would be)
        let b = self.title_bar(k).unwrap_or([f[0], f[1], f[2], f[1] + TITLE_BAR * s]);
        let side = b[3] - b[1];
        Some([
            [(b[0] + b[2] - side) * 0.5, (b[1] + b[3]) * 0.5],
            [b[2] - side * 0.5, (b[1] + b[3]) * 0.5],
            // (the middle of the grip's part on the frame: a window smaller than the grip has the whole of it)
            [(f[2] - GRIP * s).max(f[0]) * 0.5 + f[2] * 0.5, (f[3] - GRIP * s).max(f[1]) * 0.5 + f[3] * 0.5],
        ])
    }

    /// A window's close box as the player sees it, target px `[x0, y0, x1, y1]`: the square at its title bar's right
    /// end (the hosted page's bar as it was drawn); none until it is drawn.
    #[must_use]
    pub fn close_box_rect(&self, k: Key) -> Option<[f32; 4]> {
        let f = self.window_frame(k)?;
        let s = self.scale_of(k);
        let b = self.title_bar(k).unwrap_or([f[0], f[1], f[2], f[1] + TITLE_BAR * s]);
        Some([b[2] - (b[3] - b[1]), b[1], b[2], b[3]])
    }

    /// A point of the target that no open window (nor the hosted page) covers, for a test's click outside them all.
    #[must_use]
    pub fn outside_windows(&self) -> Option<[f32; 2]> {
        let (w, h) = (self.screen[0] * self.scale, self.screen[1] * self.scale);
        let hosted = self.hosted.and_then(|x| self.window_frame(x.0));
        (0..=16u8)
            .flat_map(|i| (0..=9u8).map(move |j| [w * f32::from(i) / 16.0, h * f32::from(j) / 9.0]))
            .map(|p| [p[0].clamp(1.0, (w - 1.0).max(1.0)), p[1].clamp(1.0, (h - 1.0).max(1.0))])
            .find(|p| self.window_at(*p).is_none() && hosted.is_none_or(|f| !inside(f, *p)))
    }

    /// The pause root of a direct test action, even when that page is inactive.
    #[must_use]
    pub fn pause_root_of(&self, k: Key) -> Option<Key> {
        let doc = self.mods.get(&k.0)?;
        let root = doc.root_of(k.1);
        matches!(doc.nodes.get(&root)?.mount, Some(Surface::Pause { .. })).then_some((k.0, root))
    }

    /// The page the renderer hosts now (its root), for the tests.
    #[must_use]
    pub fn hosted(&self) -> Option<Key> {
        self.hosted.map(|h| h.0)
    }

    /// A Canvas's draw list as its mod sent it, checked, for `mod test` (`game.ui.canvas()`): each command an object
    /// (`rect` x y w h fill stroke lineWidth radius, `line` x1 y1 x2 y2 color lineWidth, `circle` x y r fill stroke
    /// lineWidth, `path` points fill stroke lineWidth closed, `text` x y text color size align bold, `image` src x y w
    /// h tint fit, `clip` x y w h, `unclip`), its colours as [`Core::color`] gives one (null: none, or the ink). None:
    /// no Canvas of that key.
    #[must_use]
    pub fn canvas_of(&self, k: Key) -> Option<serde_json::Value> {
        use crate::canvas::{Cmd, Fit};
        use crate::text::TextAlign;
        use serde_json::json;
        let n = self.mods.get(&k.0)?.nodes.get(&k.1).filter(|n| n.kind == Kind::Canvas)?;
        let Some(list) = n.draw.as_deref() else { return Some(json!([])) };
        let c = |c: &Option<crate::style::Color>| c.map(|c| self.theme.color(c));
        let wh = |r: &[f32; 4]| (r[0], r[1], r[2] - r[0], r[3] - r[1]);
        let out: Vec<serde_json::Value> = list
            .cmds
            .iter()
            .map(|cmd| match cmd {
                Cmd::PixelRect { rect, color } => json!({ "op": "pixelRect", "rect": rect, "color": color }),
                Cmd::Rect { rect, fill, stroke, line, radius } => {
                    let (x, y, w, h) = wh(rect);
                    json!({ "op": "rect", "x": x, "y": y, "w": w, "h": h, "fill": c(fill), "stroke": c(stroke),
                        "lineWidth": line, "radius": radius })
                }
                Cmd::Line { a, b, color, line } => json!({ "op": "line", "x1": a[0], "y1": a[1], "x2": b[0],
                    "y2": b[1], "color": c(color), "lineWidth": line }),
                Cmd::Circle { c: at, r, fill, stroke, line } => json!({ "op": "circle", "x": at[0], "y": at[1],
                    "r": r, "fill": c(fill), "stroke": c(stroke), "lineWidth": line }),
                Cmd::Path { first, count, fill, fill_to, stroke, line, closed } => {
                    let pts = list.points.get(*first..first.saturating_add(*count)).unwrap_or_default();
                    json!({ "op": "path", "points": pts, "fill": c(fill), "fillTo": c(fill_to), "stroke": c(stroke),
                        "lineWidth": line, "closed": closed })
                }
                Cmd::Text { at, first, len, color, size, align, bold, shadow, font, step, ring, drop, tabular } => {
                    let text = list.text.get(*first..first.saturating_add(*len)).unwrap_or_default();
                    let align = match align {
                        TextAlign::Center => "center",
                        TextAlign::End => "end",
                        _ => "start",
                    };
                    let font = if *font == crate::text::TextFont::Game { "game" } else { "ui" };
                    json!({ "op": "text", "x": at[0], "y": at[1], "text": text, "color": c(color), "size": size,
                        "align": align, "bold": bold, "shadow": c(shadow), "font": font, "shadowWidth": step,
                        "shadowRing": ring, "tabular": tabular, "dropShadow": drop.as_ref().map(|(dc, y)| json!({ "color": c(&Some(*dc)), "y": y })) })
                }
                Cmd::Image { src, rect, tint, fit } => {
                    let fit = match fit {
                        Fit::Contain => "contain",
                        Fit::Cover => "cover",
                        Fit::Fill => "fill",
                        Fit::None => "none",
                    };
                    let (x, y, w, h) = wh(rect);
                    json!({ "op": "image", "src": list.images.get(*src), "x": x, "y": y, "w": w, "h": h,
                        "tint": c(tint), "fit": fit })
                }
                Cmd::Clip { rect } => {
                    let (x, y, w, h) = wh(rect);
                    json!({ "op": "clip", "x": x, "y": y, "w": w, "h": h })
                }
                Cmd::Unclip => json!({ "op": "unclip" }),
            })
            .collect();
        Some(out.into())
    }

    /// The image an Image node shows, for `mod test`: its src, and its pixels' size once the UI thread has them.
    #[must_use]
    pub fn image_of(&self, k: Key) -> Option<(Arc<str>, Option<[u32; 2]>)> {
        let d = self.mods.get(&k.0)?;
        let src = d.nodes.get(&k.1).filter(|n| n.kind == Kind::Image)?.props.src.clone()?;
        let size = d.images.get(&src).map(|i| [i.width, i.height]);
        Some((src, size))
    }
}

mod pause_input;
mod reorder;

#[cfg(test)]
mod tests;
