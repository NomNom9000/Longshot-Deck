//! The wire format (game/DESIGN.md, "The wire format"): a batch's ops read from JSON ([`parse`]), the kinds, the
//! surfaces, and a node's props typed and checked against its kind ([`NodeProps::apply`]). Nothing here keeps state:
//! [`crate::shadow`] applies a batch whole and turns it into [`Change`]s for the UI thread.

use std::sync::Arc;

use serde_json::{Map, Value};

use crate::canvas::CanvasList;
use crate::caps;
use crate::style::StyleDef;

/// The kinds of node (the behaviour primitives).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A box of children.
    Box,
    /// Text, by the `text` op.
    Text,
    /// A PNG of the mod's folder.
    Image,
    /// A built-in icon.
    Icon,
    /// Something the player presses: focusable, with states.
    Pressable,
    /// A virtualised list of items.
    List,
    /// A number along a track.
    Slider,
    /// One of some options.
    Choice,
    /// A key or a button the player binds.
    Keybind,
    /// Text the player types.
    TextInput,
    /// What scrolls.
    Scroll,
    /// Free drawing, by the `draw` op.
    Canvas,
    /// The player's own controller's glyph, or a key cap.
    ButtonPrompt,
    /// A window: dragged, docked, closed by the player.
    Window,
    /// Panels, one shown, with a strip of titles.
    Tabs,
    /// A World root: its children over a point of the world (the main thread places it each frame).
    World,
    /// Two children over each other, each shown on its side of a divider the player drags (`value`).
    Compare,
    /// A place other mods' roots (and the mod's own) fill, by its name: its own children first, then theirs.
    Slot,
    /// On a map root: its children over a spot of the map (a page's place, or a marker of a layer), moved there each
    /// frame by the main thread's placing ([`crate::map`]).
    MapAnchor,
    /// On a map root: its children docked beside the pause map, not cut to it.
    MapSide,
}

impl Kind {
    const ALL: [(&'static str, Kind); 20] = [
        ("Box", Kind::Box),
        ("Text", Kind::Text),
        ("Image", Kind::Image),
        ("Icon", Kind::Icon),
        ("Pressable", Kind::Pressable),
        ("List", Kind::List),
        ("Slider", Kind::Slider),
        ("Choice", Kind::Choice),
        ("Keybind", Kind::Keybind),
        ("TextInput", Kind::TextInput),
        ("Scroll", Kind::Scroll),
        ("Canvas", Kind::Canvas),
        ("ButtonPrompt", Kind::ButtonPrompt),
        ("Window", Kind::Window),
        ("Tabs", Kind::Tabs),
        ("World", Kind::World),
        ("Compare", Kind::Compare),
        ("Slot", Kind::Slot),
        ("MapAnchor", Kind::MapAnchor),
        ("MapSide", Kind::MapSide),
    ];

    /// By its name in a `create` op.
    #[must_use]
    pub fn by_name(s: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, k)| *k)
    }

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, k)| *k == self).map_or("", |(n, _)| n)
    }

    /// It holds children.
    #[must_use]
    pub fn has_children(self) -> bool {
        matches!(
            self,
            Kind::Box
                | Kind::Pressable
                | Kind::Choice
                | Kind::Slider
                | Kind::Keybind
                | Kind::List
                | Kind::Scroll
                | Kind::Window
                | Kind::Tabs
                | Kind::World
                | Kind::Compare
                | Kind::MapAnchor
                | Kind::MapSide
        )
    }

    /// The focus reaches it.
    #[must_use]
    pub fn focusable(self) -> bool {
        matches!(
            self,
            Kind::Pressable
                | Kind::Slider
                | Kind::Choice
                | Kind::Keybind
                | Kind::TextInput
                | Kind::Tabs
                | Kind::Compare
        )
    }
}

/// The events a node asked for (its `on*` props): `MKW_UI_WANT_*`.
pub mod want {
    /// `onPress`.
    pub const PRESS: u32 = 1;
    /// `onChange`.
    pub const CHANGE: u32 = 2;
    /// `onSubmit`.
    pub const SUBMIT: u32 = 4;
    /// `onFocus`.
    pub const FOCUS: u32 = 8;
    /// `onBlur`.
    pub const BLUR: u32 = 16;
    /// `onClose`.
    pub const CLOSE: u32 = 32;
    /// `onLayout`.
    pub const LAYOUT: u32 = 64;
    /// `onMove`.
    pub const MOVE: u32 = 128;
    /// `onResize`.
    pub const RESIZE: u32 = 256;
    /// `onPointer`.
    pub const POINTER: u32 = 512;
    /// `onReset`.
    pub const RESET: u32 = 1024;
    /// `onRange`.
    pub const RANGE: u32 = 2048;
    /// `onOpen` (a debug page's Window).
    pub const OPEN: u32 = 4096;
    /// `onHelp` (a Box: the help of its root's control).
    pub const HELP: u32 = 8192;
    /// `onReorder` (a Box: its children are the items of a list the player puts in order).
    pub const REORDER: u32 = 16384;
    /// `onGrab` (such a Box: which item is held).
    pub const GRAB: u32 = 32768;
}

/// Where a root is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Over the game, in a cell of the screen's 3 x 3 grid (0 top-left ... 8 bottom-right); hidden while the game hides
    /// its HUD unless `alone`.
    Hud {
        /// Its cell.
        region: u8,
        /// Shown while the game hides its own HUD.
        alone: bool,
        /// Its place across the cell: 0 start, 1 centre, 2 end (default: the cell's own, the region's column).
        anchor: Option<u8>,
        /// Virtual px from the screen's edges (default 32).
        margin: u16,
        /// Use regional placement and stacking. If false, the origin is the top left of the screen.
        stack: bool,
    },
    /// A World root (its root a `World`): over its point of the world, as the main thread places it.
    World,
    /// Into the slot of this hash ([`slot_hash`] of its owner's mod id and its name).
    Slot {
        /// The slot's.
        hash: u64,
    },
    /// A window; it takes the focus when it opens if `focus`.
    Window {
        /// It takes the focus when it opens.
        focus: bool,
    },
    /// The mod's page in the Mods tab.
    Settings,
    /// The mod's debug page, the whole screen.
    Debug,
    /// Content of this mod's registered pause page.
    Pause {
        /// Hash of the page's id, compared only within this mod.
        id: u64,
        /// It paints under the menu's frame (`underFrame`): up to the header's top and the menu's foot, where the
        /// game's frame and footer row draw over it, as the stock Map's parchment runs; its input stays in its body.
        under: bool,
    },
    /// The whole screen, over everything else: the engine's own screens alone (the start-up screen,
    /// `longshot-game` `screens`). No batch mounts it ("screen" is no surface a mod names): the engine sends its mount.
    Screen,
    /// The menu frame's page and help cards. A dialog under the banner draws its own card instead.
    MenuCards,
    /// The whole screen as `Screen`, but drawn by the host over the page it hosts (the Insert menu's prompts, which its
    /// page scrolls under): the engine's alone, as `Screen`.
    ScreenOverHost,
    /// Over the game's map screens while one of `maps` ([`crate::map::maps`]) is up: laid out over the whole screen,
    /// cut to the map, faded with it; its `MapAnchor`s over their spots, its `MapSide`s beside the pause map.
    Map {
        /// [`crate::map::maps`]: the pause map, the minimap, or both.
        maps: u8,
    },
}

impl Surface {
    /// The permission that shows it.
    #[must_use]
    pub fn permission(self) -> &'static str {
        match self {
            Surface::Hud { .. } | Surface::Slot { .. } | Surface::Map { .. } => "ui.hud",
            Surface::World => "gfx.world",
            Surface::Window { .. } => "ui.window",
            Surface::Settings | Surface::Debug => "ui.settings",
            Surface::Pause { .. } => "ui.pausemenu",
            Surface::Screen | Surface::MenuCards | Surface::ScreenOverHost => "engine",
        }
    }
}

/// The HUD's regions by name.
pub const REGIONS: [&str; 9] =
    ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

/// An Image's fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// All of it in the box.
    #[default]
    Contain,
    /// The box covered.
    Cover,
    /// Stretched.
    Fill,
    /// Its own size.
    None,
}

/// A Scroll's axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    /// Down.
    #[default]
    Block,
    /// Across.
    Inline,
    /// Both.
    Both,
}

/// A Window's dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dock {
    /// At the top edge, centred along it.
    Top,
    /// At the bottom.
    Bottom,
    /// At the inline start.
    Start,
    /// At the inline end.
    End,
}

impl Dock {
    /// Its name in the wire format.
    #[must_use]
    pub fn name(self) -> &'static str {
        DOCKS.iter().find(|(_, d)| *d == self).map_or("", |(n, _)| n)
    }
}

/// A ButtonPrompt's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    /// Confirm.
    #[default]
    Confirm,
    /// Back.
    Back,
    /// Up and down.
    UpDown,
    /// Left and right.
    LeftRight,
    /// The shoulders.
    Tabs,
    /// A key, by `keyName`.
    Key,
    /// The Insert menu's compact: Right Shift, the pad's Y.
    Compact,
}

impl Action {
    /// Its name in a batch and a test.
    #[must_use]
    pub fn name(self) -> &'static str {
        ACTIONS.iter().find(|(_, a)| *a == self).map_or("", |(n, _)| n)
    }
}

/// A hint a mod gives the host's controller bar (`hints`): an action, its label, and a key's name for `Key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// What the player presses (its glyph or key cap by the input's mode).
    pub action: Action,
    /// What it does.
    pub label: Arc<str>,
    /// For `Key`: the key's name ("F", "Space").
    pub key_name: Option<Arc<str>>,
    /// The `"grab"` action: the reorder key by the input's mode, Ctrl+Space (`Key`, as parsed) or with the controller
    /// its Y (`Compact`), which the UI makes it as it gives the hints out.
    pub grab: bool,
}

/// The keys that grab an item of a reorderable list, as a `"grab"` hint names them.
pub const GRAB_KEYS: &str = "Ctrl+Space";

/// The hints of a `hints` prop: at most 8 of `{ action, label, keyName? }`.
fn hints(v: &Value, what: &str) -> R<Arc<[Hint]>> {
    let Some(a) = v.as_array().filter(|a| a.len() <= 8) else {
        return Err(format!("{what} is an array of at most 8 {{ action, label }}"));
    };
    a.iter()
        .enumerate()
        .map(|(i, x)| {
            let at = format!("{what}[{i}]");
            let action = pick(x.get("action").unwrap_or(&Value::Null), &format!("{at}.action"), &ACTIONS)?;
            let grab = x.get("action").and_then(Value::as_str) == Some("grab");
            let label = text(x.get("label").unwrap_or(&Value::Null), &format!("{at}.label"), 64)?;
            let key_name = match x.get("keyName") {
                None | Some(Value::Null) => None,
                Some(k) => Some(text(k, &format!("{at}.keyName"), 32)?),
            };
            let key_name = if grab { Some(Arc::from(GRAB_KEYS)) } else { key_name };
            if action == Action::Key && key_name.is_none() {
                return Err(format!("{at}: a \"key\" hint names its key (keyName)"));
            }
            Ok(Hint { action, label, key_name, grab })
        })
        .collect()
}

/// What a node is of the Slider, Choice or reorderable list it is in (`part`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The track the pointer drags along.
    Track,
    /// A choice step button whose chevron points outwards in either layout direction.
    Step,
    /// The draggable knob on a slider.
    Thumb,
    /// The value's share of the track.
    Fill,
    /// The value text of a Slider or the centre target of a Choice.
    Value,
    /// An item's drag handle in a reorderable list (a Box with `onReorder`).
    Handle,
}

/// A node's props, typed; each `None` when not given.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NodeProps {
    /// Its styles, later ones over earlier ones.
    pub style: Option<Arc<[u32]>>,
    /// [`want`].
    pub want: u32,
    pub disabled: bool,
    /// A Pressable's `selected`.
    pub selected: bool,
    /// A List's or a Tabs' selected index.
    pub selected_index: Option<u32>,
    pub help: Option<Arc<str>>,
    /// An input's name: the host's help box's title (the Insert menu's), and what a screen reader would say.
    pub label: Option<Arc<str>>,
    pub focus_key: Option<Arc<str>>,
    pub auto_focus: bool,
    /// A Box's `focusRow`: it is the row of the control inside it, the focus's highlight drawn on it in the keys' and
    /// the pad's mode (a settings row: its label and its control), no hover highlight with the pointer.
    pub focus_row: bool,
    /// A Box's `focusEnter` (with `focusRow`): its controls are one stop of the focus (Up and Down go to the first and on
    /// to the next row). Confirm enters it: the directions go between them alone then (but those that change a
    /// Slider, a Compare, a Tabs or a List), Confirm is the control's, and Back leaves it.
    pub focus_enter: bool,
    /// A Box's `reorderSplit` (with `onReorder`): its children before this index and those from it on are ordered
    /// apart, no item crossing between the two.
    pub reorder_split: Option<u32>,
    /// A Slot's `epoch`: when it moves on, each root filling it hears `onOpen` (its host chose it again: back to its top).
    pub epoch: u32,
    /// A Choice's `banner`: drawn as its icon (`name`) in the host's banner, at its action's place, a menu of its
    /// options (its value -1: none chosen); reached from the hosted page's top Tabs like a last tab.
    /// On a hosted settings root Box, place the page under that action instead of in the usual card.
    pub banner: bool,
    /// `hints`: what the host's controller bar shows while the focus is in it (its nearest given wins).
    pub hints: Option<Arc<[Hint]>>,
    pub max_lines: Option<u32>,
    pub src: Option<Arc<str>>,
    /// The prop that gave `src` (`src`, `item`, `map` or `mapIcon`): a null takes `src` off only when it is that one's.
    pub src_from: Option<&'static str>,
    /// An Icon's `mapIconFrame`: the map icon whose drawn box its `mapIcon` is cut to as well (in its `src`).
    pub map_icon_frame: Option<Arc<str>>,
    /// An Icon's `grey`: its `mapIcon` shown in grey (in its `src`).
    pub map_icon_grey: bool,
    pub fit: Fit,
    pub icon: Option<u16>,
    /// An Image's or an Icon's pixels multiplied by this colour (none: as they are; an Icon's built-in shape: its ink).
    pub tint: Option<crate::style::Color>,
    /// A World's.
    pub world: WorldProps,
    /// A MapAnchor's and a MapSide's.
    pub map: MapProps,
    /// A Slot's name.
    pub slot: Option<Arc<str>>,
    /// A ModPage's: the mod whose settings page fills it (a Slot with `of`).
    pub slot_of: Option<Arc<str>>,
    pub count: u32,
    pub item_size: f32,
    pub first: u32,
    /// A Slider's value, a Choice's index.
    pub value: f64,
    /// A Keybind's or a TextInput's value.
    pub text: Option<Arc<str>>,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub commit_on_release: bool,
    /// A Choice's options, a Tabs' titles.
    pub options: Arc<[Arc<str>]>,
    /// A Keybind of the controller's (`pad`: true, or `"one"`).
    pub pad: bool,
    /// A pad Keybind of one input (`pad: "one"`): its first input pressed is its value, named by its place on the
    /// controller (`south`, `l`, never a face letter): a game control's input.
    pub pad_one: bool,
    /// A Keybind that takes the wheel's notches too (`WheelUp`, `WheelDown`): a mod's action's, which reads presses.
    pub wheel: bool,
    /// A one-input pad Keybind that takes the right stick's ways too (`ways`: `rsUp`, `rsDown`, `rsLeft`, `rsRight`): an
    /// ocarina note's, the only control that takes them.
    pub ways: bool,
    pub placeholder: Option<Arc<str>>,
    pub max_length: Option<u32>,
    pub multiline: bool,
    pub axis: Axis,
    pub follow_end: bool,
    /// A List's (`clickSelectsFirst`): a click whose button went down on a row not selected only selects it (no press).
    pub click_selects_first: bool,
    /// A Slider's unit, after its value.
    pub unit: Option<Arc<str>>,
    /// A Slider's value shown times this (`displayScale`), with as many decimals as it has (`0.1`: 40 shows as
    /// `4.0`); `None` as it is.
    pub scale: Option<f64>,
    /// A Window over the whole screen (no drag, no resize).
    pub fullscreen: bool,
    pub action: Action,
    pub key_name: Option<Arc<str>>,
    /// A ButtonPrompt's (`gameIcon`): the game's own icon of the button or key, no cap, where the game has one.
    pub game_icon: bool,
    pub title: Option<Arc<str>>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub resizable: bool,
    /// A Window's `titleBar={false}`: no title bar (no title, close box or pop-out box), so the player does not drag
    /// it; Back and its `closeOn` still close it.
    pub no_title_bar: bool,
    /// A Window's `popOut={true}`: its title bar has a pop-out box (left out, it stays in the game's picture).
    pub pop_out: bool,
    /// A List's `headings`: the rows that are titles of the others, which the selection passes over.
    pub headings: Arc<[u32]>,
    /// A Tabs' `titlesAt` "end": its titles at the strip's end, not its start (a title of the mod's beside them).
    pub titles_end: bool,
    /// A Tabs' `prompts`: the tab keys' caps either side of its titles (Q and R, or the controller's shoulders), as the
    /// Insert menu's header has them; Q and R then turn it in a window with the focus, as on the Insert menu's page.
    pub prompts: bool,
    /// A Window's `popOutOnTop`: popped out, its system window is asked to stay above ordinary windows, as its mod's
    /// author chose; else it is a window like any (the game's covers it when the game is in front).
    pub pop_out_on_top: bool,
    pub dock: Option<Dock>,
    pub pass_input: bool,
    /// A Window's or a HUD root Box's `density`: everything in it at this scale (none: 1).
    pub density: Option<f32>,
    /// A Box's `inert`: its controls take no focus and no pointer.
    pub inert: bool,
    /// A Box's `builtinTheme`: it and everything in it is drawn in the built-in theme ([`crate::style::Theme::builtin`]),
    /// whatever theme the player chose: a prompt or a warning no mod's theme can hide.
    pub builtin_theme: bool,
    /// A Box's or a Text's `part` of the Slider it is in (the kit's look over the engine's behaviour): its track, which
    /// the pointer's drag maps onto the range; its fill, which the engine makes the value's share of its parent wide;
    /// or its value, whose text the engine writes (the Slider's `options`' step, or its number and `unit`, as dragged).
    pub part: Option<Part>,
    /// Its `cursor` (`input::cursor`): the system cursor's shape over it, over the one its kind gives.
    pub cursor: Option<u32>,
    /// A Box's or a Scroll's `page`: the Scroll it is in (or is) keeps an offset for it by this name, and it the
    /// control focused last, while the game runs.
    pub page: Option<Arc<str>>,
    /// A Window's `closeOn`: one of its mod's declared actions, let through the window while it has the focus only to
    /// close it.
    pub close_on: Option<Arc<str>>,
    /// Their strings' bytes and 16 for each prop given (the cap).
    pub bytes: usize,
}

type R<T = ()> = Result<T, String>;

/// A whole number from `lo` to `hi`.
pub fn int(v: &Value, what: &str, lo: u32, hi: u32) -> R<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| format!("{what} is a whole number from {lo} to {hi}"))
}

/// A number from `lo` to `hi`.
pub fn number(v: &Value, what: &str, lo: f64, hi: f64) -> R<f64> {
    v.as_f64()
        .filter(|n| n.is_finite() && (lo..=hi).contains(n))
        .ok_or_else(|| format!("{what} is a number from {lo} to {hi}"))
}

/// The decimals a Slider's `displayScale` may have, at most: a setting's own 4, and 4 more for the Insert menu's whole
/// numbers of a setting of fractional steps (api's `settings_host::per_unit`).
pub const SCALE_DECIMALS: i32 = 8;

/// The decimals a Slider's `scale` writes its value with: as many as it has (`0.1` one, `10` none), at most
/// [`SCALE_DECIMALS`]; `None` for one with more.
#[must_use]
pub fn decimals(scale: f64) -> Option<usize> {
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let d = (0..=SCALE_DECIMALS).find(|&d| {
        let k = scale * 10f64.powi(d);
        k > 0.5 && (k - k.round()).abs() < 1e-9 * k
    })?;
    usize::try_from(d).ok()
}

fn boolean(v: &Value, what: &str) -> R<bool> {
    v.as_bool().ok_or_else(|| format!("{what} is true or false"))
}

/// Text of at most `max` bytes.
pub fn text(v: &Value, what: &str, max: usize) -> R<Arc<str>> {
    match v.as_str() {
        Some(s) if s.len() <= max => Ok(Arc::from(s)),
        Some(_) => Err(format!("{what} is at most {max} bytes")),
        None => Err(format!("{what} is text")),
    }
}

fn texts(v: &Value, what: &str, most: usize) -> R<Arc<[Arc<str>]>> {
    let Some(a) = v.as_array().filter(|a| a.len() <= most) else {
        return Err(format!("{what} is an array of at most {most} texts"));
    };
    a.iter().enumerate().map(|(i, x)| text(x, &format!("{what}[{i}]"), caps::OPTION_BYTES)).collect()
}

pub(crate) fn word<'a>(v: &'a Value, what: &str, words: &[&str]) -> R<&'a str> {
    v.as_str().filter(|s| words.contains(s)).ok_or_else(|| one_of(what, words.iter().copied()))
}

/// The value of one of `words` (a word and its value each), by its word.
pub(crate) fn pick<T: Copy>(v: &Value, what: &str, words: &[(&str, T)]) -> R<T> {
    let found = v.as_str().and_then(|s| words.iter().find(|(w, _)| *w == s));
    found.map(|(_, t)| *t).ok_or_else(|| one_of(what, words.iter().map(|(w, _)| *w)))
}

fn one_of<'a>(what: &str, words: impl Iterator<Item = &'a str>) -> String {
    format!("{what} is one of {}", words.map(|w| format!("\"{w}\"")).collect::<Vec<_>>().join(", "))
}

/// `read`'s value when `on` (a prop given, not null), else none.
fn given<T>(on: bool, read: impl FnOnce() -> R<T>) -> R<Option<T>> {
    if on { read().map(Some) } else { Ok(None) }
}

/// A style list: an id, or an array of them.
pub fn style_list(v: &Value) -> R<Arc<[u32]>> {
    let one = |x: &Value| int(x, "a style id", 1, MAX_ID);
    match v {
        Value::Array(a) if a.len() <= caps::STYLE_LIST => a.iter().map(one).collect(),
        Value::Array(_) => Err(format!("style is at most {} ids", caps::STYLE_LIST)),
        _ => Ok(Arc::from([one(v)?])),
    }
}

/// The largest id.
pub const MAX_ID: u32 = 0x7FFF_FFFF;

/// The least and the most a Window's `width` and `height` take, virtual px (a size the player resizes it to is kept
/// within them, so that the mod can write it back).
pub const WINDOW_SIZE: [f32; 2] = [1.0, 8192.0];

/// An Icon's `src` for the game's icon of an item: this, then the item's name (no path of a mod's file has a ':').
pub const ITEM_PREFIX: &str = "item:";

/// An Image's `src` for the game's map picture of an area (`<Image map>`): this, then the picture's name.
pub const MAP_PREFIX: &str = "map:";

/// An Icon's `src` for one of the game's map icons (`<Icon mapIcon>`): this, then the icon's name, then `/` and its
/// `mapIconFrame`'s when it has one, then [`MAP_ICON_GREY`] when it is `grey`.
pub const MAP_ICON_PREFIX: &str = "mapIcon:";

/// A Canvas image's `src` for one of the game's UI textures (its menus' frames, rules and cursors): this, then the
/// texture's name, one of `api`'s `UI_TEXTURES`.
pub const UI_TEXTURE_PREFIX: &str = "uiTexture:";

/// The end of a map icon's `src` shown in grey (`<Icon mapIcon grey>`).
pub const MAP_ICON_GREY: &str = "?grey";

/// A map icon's `src`: [`MAP_ICON_PREFIX`], `icon`, `/` and `frame` when given, [`MAP_ICON_GREY`] when `grey`.
fn map_icon_src(icon: &str, frame: Option<&str>, grey: bool) -> Arc<str> {
    let grey = if grey { MAP_ICON_GREY } else { "" };
    Arc::from(match frame {
        Some(f) => format!("{MAP_ICON_PREFIX}{icon}/{f}{grey}"),
        None => format!("{MAP_ICON_PREFIX}{icon}{grey}"),
    })
}

/// The map icon's name a `src` shows (none: not a map icon's).
fn map_icon_of(src: Option<&str>) -> Option<&str> {
    let s = src?.strip_prefix(MAP_ICON_PREFIX)?;
    let s = s.strip_suffix(MAP_ICON_GREY).unwrap_or(s);
    Some(s.split_once('/').map_or(s, |(i, _)| i))
}

/// A slot's hash: its owner's mod id and its name (FNV-1a over both, a 0 between), what a slot's filler and the slot
/// itself are matched by.
#[must_use]
pub fn slot_hash(owner: &str, name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in owner.bytes().chain([0]).chain(name.bytes()) {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Where a World root stands: a point of the world (metres), or an actor the main thread follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorldAt {
    /// A point.
    Point([f64; 3]),
    /// An actor, by its handle's id and generation.
    Actor {
        /// Its id.
        id: u32,
        /// Its generation.
        generation: u32,
    },
}

/// A World root's props.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldProps {
    /// Where.
    pub at: Option<WorldAt>,
    /// Metres from it.
    pub offset: [f32; 3],
    /// Shown within this many metres of the camera.
    pub max_distance: f32,
    /// Faded over its last metres (none: a fifth of `max_distance`).
    pub fade: Option<f32>,
    /// Behind the scene: [`occlude`].
    pub occlude: u8,
    /// Its height in the world, metres (0: its own size on the screen).
    pub metres: f32,
}

/// A MapAnchor's spot (`mapPage`, `mapXz` or `mapPos`, `mapFloor`; or `mapLayer` and `mapMarker`), its `mapOffset`;
/// a MapSide's `side` and `gap`. The main thread reads the spot each frame; the UI thread the rest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MapProps {
    /// The MapParam page its spot is on (`"Field"`, a dungeon's); none with `pos`: the page the point is on.
    pub page: Option<Arc<str>>,
    /// Its spot in the page's map space (`x`, `z`, metres on the game's map).
    pub xz: Option<[f32; 2]>,
    /// Its spot as a point of the world, metres: made the page's place by the main thread.
    pub pos: Option<[f32; 3]>,
    /// The floor it is on (none: every floor).
    pub floor: Option<i32>,
    /// A marker of one of its mod's own map layers it follows instead: the layer's name.
    pub layer: Option<Arc<str>>,
    /// That marker's id in the layer.
    pub marker: Option<Arc<str>>,
    /// Virtual px it is moved by from its spot (its box is centred on the spot).
    pub offset: [f32; 2],
    /// A MapSide's side of the map ([`crate::map::side`]).
    pub side: u8,
    /// A MapSide's room from the map's edge, virtual px (none: 24).
    pub gap: Option<f32>,
}

impl Default for WorldProps {
    fn default() -> Self {
        Self { at: None, offset: [0.0; 3], max_distance: 30.0, fade: None, occlude: occlude::HIDE, metres: 0.0 }
    }
}

/// A World root behind the scene (`MKW_UI_OCCLUDE_*`).
pub mod occlude {
    /// Drawn anyway.
    pub const NONE: u8 = 0;
    /// Hidden.
    pub const HIDE: u8 = 1;
    /// Dimmed to under a third.
    pub const FADE: u8 = 2;
    /// Drawn in the scene, each pixel tested against its depth.
    pub const DEPTH: u8 = 3;
}

fn vec3(v: &Value, what: &str) -> R<[f64; 3]> {
    let o = v.as_object().ok_or_else(|| format!("{what} is {{ x, y, z }}, metres"))?;
    let mut out = [0.0; 3];
    for (i, k) in ["x", "y", "z"].iter().enumerate() {
        out[i] = o.get(*k).map_or(Err(format!("{what} is {{ x, y, z }}, metres")), |x| number(x, what, -1e7, 1e7))?;
    }
    Ok(out)
}

/// Two numbers from `lo` to `hi`: `[a, b]`.
fn pair(v: &Value, what: &str, lo: f64, hi: f64) -> R<[f32; 2]> {
    let bad = || format!("{what} is [x, y]: two numbers from {lo} to {hi}");
    let a = v.as_array().filter(|a| a.len() == 2).ok_or_else(bad)?;
    #[allow(clippy::cast_possible_truncation)]
    let n = |x: &Value| number(x, what, lo, hi).map(|n| n as f32).map_err(|_| bad());
    Ok([n(&a[0])?, n(&a[1])?])
}

/// A place in a map page's space: `[x, z]` or `{ x, z }`, metres on the game's map.
fn xz(v: &Value, what: &str) -> R<[f32; 2]> {
    if let Some(o) = v.as_object() {
        let bad = || format!("{what} is [x, z] or {{ x, z }}, metres on the map");
        #[allow(clippy::cast_possible_truncation)]
        let n = |k: &str| o.get(k).ok_or_else(bad).and_then(|x| number(x, what, -1e7, 1e7)).map(|n| n as f32);
        return Ok([n("x")?, n("z")?]);
    }
    pair(v, what, -1e7, 1e7)
}

/// The kinds that take the input props (`disabled`, `help`, `focusKey`, `autoFocus`, `onFocus`, `onBlur`, `onReset`).
const INPUTS: &[Kind] =
    &[Kind::Pressable, Kind::Slider, Kind::Choice, Kind::Keybind, Kind::TextInput, Kind::List, Kind::Compare];

// (the props that are one of some words: each word and its value, in the order a refusal names them)
const PARTS: [(&str, Part); 6] = [
    ("track", Part::Track),
    ("thumb", Part::Thumb),
    ("fill", Part::Fill),
    ("value", Part::Value),
    ("step", Part::Step),
    ("handle", Part::Handle),
];
const FITS: [(&str, Fit); 4] =
    [("contain", Fit::Contain), ("cover", Fit::Cover), ("fill", Fit::Fill), ("none", Fit::None)];
const OCCLUDES: [(&str, u8); 4] =
    [("hide", occlude::HIDE), ("fade", occlude::FADE), ("none", occlude::NONE), ("depth", occlude::DEPTH)];
const SIDES: [(&str, u8); 2] = [("right", crate::map::side::RIGHT), ("left", crate::map::side::LEFT)];
const AXES: [(&str, Axis); 3] = [("block", Axis::Block), ("inline", Axis::Inline), ("both", Axis::Both)];
const DOCKS: [(&str, Dock); 4] =
    [("top", Dock::Top), ("bottom", Dock::Bottom), ("start", Dock::Start), ("end", Dock::End)];
/// A ButtonPrompt's `action`s, then a hint's own `"grab"` (a `Key`).
const ACTIONS: [(&str, Action); 8] = [
    ("confirm", Action::Confirm),
    ("back", Action::Back),
    ("updown", Action::UpDown),
    ("leftright", Action::LeftRight),
    ("tabs", Action::Tabs),
    ("key", Action::Key),
    ("compact", Action::Compact),
    ("grab", Action::Key),
];

/// Each `on*` prop's [`want`] bit and the kinds that take it (`None`: every kind).
fn handler(k: &str) -> Option<(u32, Option<&'static [Kind]>)> {
    use Kind as K;
    Some(match k {
        "onLayout" => (want::LAYOUT, None),
        "onPress" => (want::PRESS, Some(&[K::Pressable, K::List])),
        "onChange" => {
            (want::CHANGE, Some(&[K::Slider, K::Choice, K::Keybind, K::TextInput, K::List, K::Tabs, K::Compare]))
        }
        "onSubmit" => (want::SUBMIT, Some(&[K::TextInput])),
        "onFocus" => (want::FOCUS, Some(INPUTS)),
        "onBlur" => (want::BLUR, Some(INPUTS)),
        "onReset" => (want::RESET, Some(INPUTS)),
        "onClose" => (want::CLOSE, Some(&[K::Window])),
        "onMove" => (want::MOVE, Some(&[K::Window])),
        "onResize" => (want::RESIZE, Some(&[K::Window])),
        "onPointer" => (want::POINTER, Some(&[K::Canvas])),
        "onRange" => (want::RANGE, Some(&[K::List])),
        // (a Window opened; a Box at a slot filler's root: the slot it fills chosen again (its `epoch` moved on))
        "onOpen" => (want::OPEN, Some(&[K::Window, K::Box])),
        // (a Box: the label and help of the control the player is at in its root, as the Insert menu's help card shows)
        "onHelp" => (want::HELP, Some(&[K::Box])),
        // (a Box: a list the player puts in order, its children the items; and which of them is held)
        "onReorder" => (want::REORDER, Some(&[K::Box])),
        "onGrab" => (want::GRAB, Some(&[K::Box])),
        _ => return None,
    })
}

impl NodeProps {
    /// `src` as the prop `from` gives it: `None` (`from` taken off) takes `src` off only when it is `from`'s, since the
    /// new prop of a switch (`src` to `map`, `item` to `mapIcon`, and back) may come before the old one's null.
    fn set_src(&mut self, from: &'static str, s: Option<Arc<str>>) {
        if s.is_some() || self.src_from == Some(from) {
            self.src_from = s.is_some().then_some(from);
            self.src = s;
        }
    }

    /// The map icon's name `src` shows when its `mapIcon` gave it.
    fn map_icon(&self) -> Option<&str> {
        if self.src_from == Some("mapIcon") { map_icon_of(self.src.as_deref()) } else { None }
    }

    /// `obj`'s props over these, for a node of `kind`: a prop set to null is taken off. `src` checks an Image's path
    /// (the caller's rule: a path of the mod's folder).
    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation)]
    pub fn apply(&mut self, kind: Kind, obj: &Map<String, Value>, src: &dyn Fn(&str) -> R) -> R {
        use Kind as K;
        // (what the pointer finds: the inputs, Tabs, Canvas, Scroll; the rest take no pointer)
        const POINTED: &[Kind] = &[
            K::Pressable,
            K::Slider,
            K::Choice,
            K::Keybind,
            K::TextInput,
            K::List,
            K::Compare,
            K::Tabs,
            K::Canvas,
            K::Scroll,
        ];
        for (k, v) in obj {
            let k = k.as_str();
            let off = v.is_null();
            let not_taken = || format!("a {} takes no \"{k}\"", kind.name());
            if let Some((bit, kinds)) = handler(k) {
                if kinds.is_some_and(|kinds| !kinds.contains(&kind)) {
                    return Err(not_taken());
                }
                if off || v == &Value::Bool(false) {
                    self.want &= !bit;
                } else {
                    boolean(v, k)?;
                    self.want |= bit;
                }
                continue;
            }
            // (each prop below: the kinds that take it, then its value read and checked when given, not null)
            let on = |kinds: &[Kind]| -> R<bool> { if kinds.contains(&kind) { Ok(!off) } else { Err(not_taken()) } };
            let flag = |kinds: &[Kind]| -> R<bool> { Ok(on(kinds)? && boolean(v, k)?) };
            let text_of = |kinds: &[Kind], max: usize| -> R<Option<Arc<str>>> { given(on(kinds)?, || text(v, k, max)) };
            let int_of =
                |kinds: &[Kind], lo: u32, hi: u32| -> R<Option<u32>> { given(on(kinds)?, || int(v, k, lo, hi)) };
            let number_of =
                |kinds: &[Kind], lo: f64, hi: f64| -> R<Option<f64>> { given(on(kinds)?, || number(v, k, lo, hi)) };
            let f32_of = |kinds: &[Kind], lo: f64, hi: f64| -> R<Option<f32>> {
                Ok(number_of(kinds, lo, hi)?.map(|n| n as f32))
            };
            let check = |s: Arc<str>| -> R<Arc<str>> { src(&s).map(|()| s).map_err(|e| format!("{k}: {e}")) };
            // (a path of the mod's folder, or the game's picture of a name after its prefix)
            let source = |kinds: &[Kind], prefix: &str, max: usize| -> R<Option<Arc<str>>> {
                let s = text_of(kinds, max)?;
                s.map(|s| check(if prefix.is_empty() { s } else { Arc::from(format!("{prefix}{s}")) })).transpose()
            };
            match k {
                "style" => self.style = given(!off, || style_list(v))?,
                "disabled" => self.disabled = flag(INPUTS)?,
                "help" => self.help = text_of(INPUTS, caps::HELP_BYTES)?,
                "label" => self.label = text_of(INPUTS, caps::LABEL_BYTES)?,
                "focusKey" => self.focus_key = text_of(INPUTS, 128)?,
                "autoFocus" => self.auto_focus = flag(INPUTS)?,
                "hints" => self.hints = given(!off, || hints(v, k))?,
                "banner" => self.banner = flag(&[K::Choice, K::Box])?,
                "density" => self.density = f32_of(&[K::Window, K::Box], 0.5, 1.5)?,
                "page" => self.page = text_of(&[K::Box, K::Scroll], 128)?,
                "cursor" => self.cursor = given(on(POINTED)?, || pick(v, k, &crate::input::cursor::NAMES))?,
                "part" => self.part = given(on(&[K::Box, K::Text])?, || pick(v, k, &PARTS))?,
                "inert" => self.inert = flag(&[K::Box])?,
                "builtinTheme" => self.builtin_theme = flag(&[K::Box])?,
                // (a Pressable that is its own row: no edge under the pointer)
                "focusRow" => self.focus_row = flag(&[K::Box, K::Pressable])?,
                "focusEnter" => self.focus_enter = flag(&[K::Box])?,
                "selected" if kind == K::Pressable => self.selected = flag(&[K::Pressable])?,
                "selected" => self.selected_index = int_of(&[K::List, K::Tabs, K::Scroll], 0, caps::LIST_ITEMS)?,
                "maxLines" => self.max_lines = int_of(&[K::Text], 1, 1000)?,
                "src" => self.set_src("src", source(&[K::Image], "", 256)?),
                "fit" => self.fit = given(on(&[K::Image])?, || pick(v, k, &FITS))?.unwrap_or_default(),
                "at" => {
                    self.world.at = if !on(&[K::World])? {
                        None
                    } else if let Some(a) = v.get("actor") {
                        let id = a.get("id").map_or(Err("at's actor is { id, generation }".to_string()), |x| {
                            int(x, "at's actor's id", 1, MAX_ID)
                        })?;
                        let generation =
                            a.get("generation").map_or(Err("at's actor is { id, generation }".to_string()), |x| {
                                int(x, "at's actor's generation", 0, u32::MAX)
                            })?;
                        Some(WorldAt::Actor { id, generation })
                    } else {
                        Some(WorldAt::Point(vec3(v, "at")?))
                    };
                }
                "offset" => {
                    self.world.offset =
                        given(on(&[K::World])?, || vec3(v, k))?.map_or([0.0; 3], |o| o.map(|x| x as f32))
                }
                "maxDistance" => self.world.max_distance = f32_of(&[K::World], 0.0, 1000.0)?.unwrap_or(30.0),
                "fade" => self.world.fade = f32_of(&[K::World], 0.0, 1000.0)?,
                "occlude" => {
                    on(&[K::World])?;
                    self.world.occlude = match v {
                        Value::Null | Value::Bool(true) => occlude::HIDE,
                        Value::Bool(false) => occlude::NONE,
                        _ => pick(v, k, &OCCLUDES)?,
                    };
                }
                "metres" => self.world.metres = f32_of(&[K::World], 0.05, 100.0)?.unwrap_or(0.0),
                "mapPage" => self.map.page = text_of(&[K::MapAnchor], 64)?,
                "mapXz" => self.map.xz = given(on(&[K::MapAnchor])?, || xz(v, k))?,
                "mapPos" => self.map.pos = given(on(&[K::MapAnchor])?, || vec3(v, k))?.map(|p| p.map(|x| x as f32)),
                "mapFloor" => {
                    let f = number_of(&[K::MapAnchor], -64.0, 64.0)?;
                    if f.is_some_and(|f| f.fract() != 0.0) {
                        return Err(format!("{k} is a whole number from -64 to 64"));
                    }
                    self.map.floor = f.map(|f| f as i32);
                }
                "mapLayer" => self.map.layer = text_of(&[K::MapAnchor], 64)?,
                "mapMarker" => self.map.marker = text_of(&[K::MapAnchor], 128)?,
                "mapOffset" => {
                    self.map.offset = given(on(&[K::MapAnchor])?, || pair(v, k, -4096.0, 4096.0))?.unwrap_or_default();
                }
                "side" => {
                    self.map.side = given(on(&[K::MapSide])?, || pick(v, k, &SIDES))?.unwrap_or(crate::map::side::RIGHT)
                }
                "gap" => self.map.gap = f32_of(&[K::MapSide], 0.0, 512.0)?,
                "name" if kind == K::Slot => self.slot = text_of(&[K::Slot], 64)?,
                "reorderSplit" => self.reorder_split = int_of(&[K::Box], 0, u32::MAX)?,
                "epoch" => self.epoch = int_of(&[K::Slot], 0, u32::MAX)?.unwrap_or(0),
                // (a mod's id: two parts of 64 bytes and the slash between them)
                "of" => self.slot_of = text_of(&[K::Slot], 129)?,
                // (the game's own icon of an item, an image the main thread reads: its src is "item:" and the name)
                "item" => self.set_src("item", source(&[K::Icon], ITEM_PREFIX, 63)?),
                // (the game's map picture of an area, read as an item's icon is: its src is "map:" and the name)
                "map" => self.set_src("map", source(&[K::Image], MAP_PREFIX, 63)?),
                "mapIcon" => {
                    // (one of the game's map icons, read as an item's icon is: its src is "mapIcon:" and the name,
                    // then "/" and its mapIconFrame's when it has one)
                    let icon = text_of(&[K::Icon], 63)?;
                    let s = icon.map(|i| check(map_icon_src(&i, self.map_icon_frame.as_deref(), self.map_icon_grey)));
                    self.set_src("mapIcon", s.transpose()?);
                }
                "mapIconFrame" => {
                    // (kept, and put in the src of the mapIcon given before or after it, in this batch or a later one)
                    let frame = text_of(&[K::Icon], 63)?;
                    if let Some(icon) = self.map_icon() {
                        self.src = Some(check(map_icon_src(icon, frame.as_deref(), self.map_icon_grey))?);
                    }
                    self.map_icon_frame = frame;
                }
                "grey" => {
                    // (kept as mapIconFrame is: the mapIcon's src then ends "?grey", an image of its own)
                    let grey = flag(&[K::Icon])?;
                    if let Some(icon) = self.map_icon() {
                        self.src = Some(check(map_icon_src(icon, self.map_icon_frame.as_deref(), grey))?);
                    }
                    self.map_icon_grey = grey;
                }
                "tint" => {
                    self.tint = given(on(&[K::Image, K::Icon])?, || {
                        crate::style::parse_color(
                            v.as_str().ok_or("tint is a colour: \"#rrggbb\", \"#rrggbbaa\" or a token")?,
                        )
                    })?;
                }
                "name" => {
                    self.icon = given(on(&[K::Icon, K::Choice])?, || {
                        let n = v.as_str().unwrap_or("");
                        let i = crate::icons::icon(n).ok_or_else(|| format!("\"{n}\" is no built-in icon"))?;
                        Ok(u16::try_from(i).unwrap_or(0))
                    })?;
                }
                "count" => self.count = int_of(&[K::List], 0, caps::LIST_ITEMS)?.unwrap_or(0),
                "itemSize" => self.item_size = f32_of(&[K::List], 1.0, 4096.0)?.unwrap_or(0.0),
                "first" => self.first = int_of(&[K::List], 0, caps::LIST_ITEMS)?.unwrap_or(0),
                "value" => match kind {
                    K::Slider => self.value = if off { 0.0 } else { number(v, k, -1e12, 1e12)? },
                    K::Compare => self.value = if off { 0.5 } else { number(v, k, 0.0, 1.0)? },
                    K::Choice => {
                        // (-1: none chosen, a banner menu's)
                        self.value = if off {
                            0.0
                        } else if v.as_i64() == Some(-1) {
                            -1.0
                        } else {
                            f64::from(int(v, k, 0, 63)?)
                        };
                    }
                    K::Keybind => self.text = text_of(&[K::Keybind], 64)?,
                    K::TextInput => self.text = text_of(&[K::TextInput], caps::TEXT_BYTES)?,
                    _ => return Err(not_taken()),
                },
                "min" => self.min = number_of(&[K::Slider], -1e12, 1e12)?.unwrap_or(0.0),
                "max" => self.max = number_of(&[K::Slider], -1e12, 1e12)?.unwrap_or(0.0),
                "step" => self.step = number_of(&[K::Slider], -1e12, 1e12)?.unwrap_or(0.0).max(0.0),
                "commitOnRelease" => self.commit_on_release = flag(&[K::Slider])?,
                "options" => {
                    self.options =
                        given(on(&[K::Choice, K::Slider])?, || texts(v, k, caps::OPTIONS))?.unwrap_or_default()
                }
                "titles" => self.options = given(on(&[K::Tabs])?, || texts(v, k, caps::TITLES))?.unwrap_or_default(),
                "pad" => {
                    let on = on(&[K::Keybind])?;
                    self.pad_one = on && v.as_str() == Some("one");
                    self.pad =
                        self.pad_one || (on && boolean(v, k).map_err(|_| format!("{k} is true, false or \"one\""))?);
                }
                "wheel" => self.wheel = flag(&[K::Keybind])?,
                "ways" => self.ways = flag(&[K::Keybind])?,
                "placeholder" => self.placeholder = text_of(&[K::TextInput], 1024)?,
                "maxLength" => self.max_length = int_of(&[K::TextInput], 1, caps::TEXT_BYTES as u32)?,
                "multiline" => self.multiline = flag(&[K::TextInput])?,
                "axis" => self.axis = given(on(&[K::Scroll])?, || pick(v, k, &AXES))?.unwrap_or_default(),
                "unit" => self.unit = text_of(&[K::Slider], 32)?,
                "displayScale" => {
                    let n = number_of(&[K::Slider], 1e-8, 1e6)?;
                    if n.is_some_and(|n| decimals(n).is_none()) {
                        return Err(format!("{k}: a number with at most {SCALE_DECIMALS} decimals"));
                    }
                    self.scale = n;
                }
                "fullscreen" => self.fullscreen = flag(&[K::Window])?,
                "follow" => self.follow_end = on(&[K::Scroll, K::List])? && word(v, k, &["none", "end"])? == "end",
                "clickSelectsFirst" => self.click_selects_first = flag(&[K::List])?,
                "action" => {
                    self.action = given(on(&[K::ButtonPrompt])?, || pick(v, k, &ACTIONS[..7]))?.unwrap_or_default()
                }
                "keyName" => self.key_name = text_of(&[K::ButtonPrompt], 32)?,
                "gameIcon" => self.game_icon = flag(&[K::ButtonPrompt])?,
                "title" => self.title = text_of(&[K::Window], 256)?,
                "x" => self.x = f32_of(&[K::Window], 0.0, 8192.0)?,
                "y" => self.y = f32_of(&[K::Window], 0.0, 8192.0)?,
                "width" => self.width = f32_of(&[K::Window], WINDOW_SIZE[0].into(), WINDOW_SIZE[1].into())?,
                "height" => self.height = f32_of(&[K::Window], WINDOW_SIZE[0].into(), WINDOW_SIZE[1].into())?,
                "resizable" => self.resizable = flag(&[K::Window])?,
                "passInput" => self.pass_input = flag(&[K::Window])?,
                "popOutOnTop" => self.pop_out_on_top = flag(&[K::Window])?,
                // (on unless given false: a window has its title bar by default)
                "titleBar" => self.no_title_bar = on(&[K::Window])? && !boolean(v, k)?,
                // (off unless given true: a window pops out only when its mod opts in)
                "headings" => {
                    self.headings = given(on(&[K::List])?, || {
                        v.as_array()
                            .filter(|a| a.len() <= caps::HEADINGS)
                            .and_then(|a| {
                                a.iter()
                                    .map(|x| x.as_u64().and_then(|n| u32::try_from(n).ok()))
                                    .collect::<Option<Arc<[u32]>>>()
                            })
                            .ok_or_else(|| format!("a list of at most {} rows' indices", caps::HEADINGS))
                    })?
                    .unwrap_or_default();
                }
                "titlesAt" => {
                    self.titles_end =
                        given(on(&[K::Tabs])?, || pick(v, k, &[("start", false), ("end", true)]))?.unwrap_or(false);
                }
                "prompts" => self.prompts = flag(&[K::Tabs])?,
                "popOut" => self.pop_out = flag(&[K::Window])?,
                "closeOn" => self.close_on = text_of(&[K::Window], 64)?,
                "dock" => self.dock = given(on(&[K::Window])?, || pick(v, k, &DOCKS))?,
                _ => return Err(not_taken()),
            }
        }
        if kind == Kind::Slider && self.max < self.min {
            return Err("a Slider's max is at least its min".into());
        }
        self.bytes = self.weigh(kind);
        if self.bytes > caps::PROPS_BYTES {
            return Err(format!("its props are more than {} bytes", caps::PROPS_BYTES));
        }
        Ok(())
    }

    /// Its props' bytes as [`caps::PROPS_BYTES`] counts them: a Tabs' titles among them, a Choice's or a Slider's
    /// options not (theirs is [`caps::OPTIONS`], each at most [`caps::OPTION_BYTES`]).
    fn weigh(&self, kind: Kind) -> usize {
        let s = |o: &Option<Arc<str>>| o.as_ref().map_or(0, |s| s.len() + 16);
        s(&self.help)
            + s(&self.focus_key)
            + s(&self.page)
            + s(&self.src)
            + s(&self.text)
            + s(&self.placeholder)
            + s(&self.key_name)
            + s(&self.title)
            + s(&self.close_on)
            + if kind == Kind::Tabs { self.options.iter().map(|o| o.len() + 16).sum::<usize>() } else { 0 }
            + 4 * self.headings.len()
            + self.style.as_ref().map_or(0, |l| 16 + 4 * l.len())
            + 16 * 8
    }
}

/// One op of a batch, its JSON borrowed.
#[derive(Debug, Clone, PartialEq)]
pub enum Op<'a> {
    /// `["style", sid, def]`.
    Style(u32, &'a Value),
    /// `["unstyle", sid]`: a style no node names any more, let go.
    Unstyle(u32),
    /// `["create", id, kind, props]`.
    Create(u32, Kind, Option<&'a Map<String, Value>>),
    /// `["set", id, props]`.
    Set(u32, &'a Map<String, Value>),
    /// `["text", id, string]`.
    Text(u32, &'a str),
    /// `["insert", parent, id, before]` (0: last).
    Insert {
        /// The parent.
        parent: u32,
        /// The node.
        id: u32,
        /// Its sibling after, 0 none.
        before: u32,
    },
    /// `["remove", id]`.
    Remove(u32),
    /// `["reset"]`.
    Reset,
    /// `["mount", id, surface, opts]`.
    Mount(u32, Surface),
    /// `["unmount", id]`.
    Unmount(u32),
    /// `["draw", id, commands]`, or `["draw", id, commands, at]`: its bulk commands' numbers from index `at` of the
    /// batch's (`Shadow::commit_with`'s blob).
    Draw(u32, &'a Value, usize),
    /// `["lifetime", id, seconds]`: a mounted root goes after them (`mount(..., { for })`).
    Lifetime(u32, f32),
}

impl Op<'_> {
    /// Its name, for a refusal's message.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Op::Style(..) => "style",
            Op::Unstyle(_) => "unstyle",
            Op::Create(..) => "create",
            Op::Set(..) => "set",
            Op::Text(..) => "text",
            Op::Insert { .. } => "insert",
            Op::Remove(_) => "remove",
            Op::Reset => "reset",
            Op::Mount(..) => "mount",
            Op::Unmount(_) => "unmount",
            Op::Draw(..) => "draw",
            Op::Lifetime(..) => "lifetime",
        }
    }
}

/// Why a batch was refused: the op (from 0) and what.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("op {at} ({op}): {why}")]
pub struct Refused {
    /// Its index in the batch.
    pub at: usize,
    /// Its name.
    pub op: &'static str,
    /// Why.
    pub why: String,
}

fn id(v: Option<&Value>, what: &str) -> R<u32> {
    v.ok_or_else(|| format!("it has no {what}")).and_then(|v| int(v, what, 1, MAX_ID))
}

fn surface(name: &Value, opts: Option<&Value>) -> R<Surface> {
    let o = match opts {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => Some(o),
        Some(_) => return Err("its options are an object or null".into()),
    };
    let allowed: &[&str] = match name.as_str() {
        Some("hud") => &["region", "hideWithGame", "id", "title", "anchor", "margin", "stack"],
        Some("window") => &["focus"],
        // (its title is the Mods tab's to read)
        Some("settings") => &["title"],
        Some("debug" | "world") => &[],
        Some("slot") => &["hash"],
        Some("map") => &["map"],
        Some("pause") => &["id", "underFrame"],
        _ => {
            return Err(
                "its surface is \"hud\", \"window\", \"settings\", \"debug\", \"pause\", \"world\", \"slot\" or \"map\"".into(),
            );
        }
    };
    if let Some(o) = o {
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(format!("a {} mount takes no \"{k}\"", name.as_str().unwrap_or("")));
            }
        }
    }
    let get = |k: &str| o.and_then(|o| o.get(k));
    Ok(match name.as_str() {
        Some("hud") => Surface::Hud {
            region: match get("region") {
                None => 0,
                Some(r) => {
                    let w = word(r, "region", &REGIONS)?;
                    u8::try_from(REGIONS.iter().position(|x| *x == w).unwrap_or(0)).unwrap_or(0)
                }
            },
            alone: get("hideWithGame").map(|v| boolean(v, "hideWithGame")).transpose()? == Some(false),
            anchor: match get("anchor") {
                None | Some(Value::Null) => None,
                Some(a) => Some(pick(a, "anchor", &[("start", 0), ("center", 1), ("end", 2)])?),
            },
            stack: get("stack").map(|v| boolean(v, "stack")).transpose()?.unwrap_or(true),
            margin: match get("margin") {
                None | Some(Value::Null) => 32,
                Some(m) => u16::try_from(int(m, "margin", 0, 512)?).unwrap_or(32),
            },
        },
        Some("world") => Surface::World,
        Some("map") => Surface::Map {
            maps: match get("map") {
                None | Some(Value::Null) => crate::map::maps::PAUSE,
                Some(m) => {
                    use crate::map::maps;
                    pick(m, "map", &[("pause", maps::PAUSE), ("minimap", maps::MINIMAP), ("both", maps::BOTH)])?
                }
            },
        },
        Some("slot") => Surface::Slot {
            // (the main thread's: the slot's owner and name made one number before the batch is checked)
            hash: get("hash")
                .and_then(Value::as_str)
                .and_then(|h| u64::from_str_radix(h, 16).ok())
                .ok_or("a slot mount's hash is the main thread's")?,
        },
        Some("window") => {
            Surface::Window { focus: get("focus").map(|v| boolean(v, "focus")).transpose()?.unwrap_or(false) }
        }
        Some("pause") => {
            let id = get("id")
                .and_then(Value::as_str)
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 48
                        && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
                })
                .ok_or("a pause mount needs a registered page id")?;
            let under = get("underFrame").map(|v| boolean(v, "underFrame")).transpose()?.unwrap_or(false);
            Surface::Pause { id: slot_hash("", id), under }
        }
        Some("settings") => Surface::Settings,
        _ => Surface::Debug,
    })
}

fn one(a: &[Value]) -> R<Op<'_>> {
    let name = a.first().and_then(Value::as_str).ok_or("an op is an array, its name first")?;
    let want = |n: usize| -> R { if a.len() == n { Ok(()) } else { Err(format!("a {name} op has {n} parts")) } };
    Ok(match name {
        "style" => {
            want(3)?;
            if !a[2].is_object() {
                return Err("a style's definition is an object".into());
            }
            Op::Style(id(a.get(1), "style id")?, &a[2])
        }
        "unstyle" => {
            want(2)?;
            Op::Unstyle(id(a.get(1), "style id")?)
        }
        "create" => {
            want(4)?;
            let kind = a[2]
                .as_str()
                .and_then(Kind::by_name)
                .ok_or_else(|| format!("{} is no kind (Box, Text, Pressable, List ...)", a[2]))?;
            let props = match &a[3] {
                Value::Null => None,
                Value::Object(o) => Some(o),
                _ => return Err("its props are an object or null".into()),
            };
            Op::Create(id(a.get(1), "id")?, kind, props)
        }
        "set" => {
            want(3)?;
            let Value::Object(o) = &a[2] else { return Err("its props are an object".into()) };
            Op::Set(id(a.get(1), "id")?, o)
        }
        "text" => {
            want(3)?;
            let t = a[2].as_str().ok_or("its text is a string")?;
            if t.len() > caps::TEXT_BYTES {
                return Err(format!("a text is at most {} bytes", caps::TEXT_BYTES));
            }
            Op::Text(id(a.get(1), "id")?, t)
        }
        "insert" => {
            want(4)?;
            let before = int(&a[3], "before", 0, MAX_ID)?;
            Op::Insert { parent: id(a.get(1), "parent")?, id: id(a.get(2), "id")?, before }
        }
        "remove" => {
            want(2)?;
            Op::Remove(id(a.get(1), "id")?)
        }
        "reset" => {
            want(1)?;
            Op::Reset
        }
        "mount" => {
            want(4)?;
            Op::Mount(id(a.get(1), "id")?, surface(&a[2], a.get(3))?)
        }
        "unmount" => {
            want(2)?;
            Op::Unmount(id(a.get(1), "id")?)
        }
        "lifetime" => {
            want(3)?;
            #[allow(clippy::cast_possible_truncation)]
            let secs = number(&a[2], "its seconds", 0.0, 86_400.0)? as f32;
            Op::Lifetime(id(a.get(1), "id")?, secs)
        }
        "draw" => {
            if a.len() != 3 && a.len() != 4 {
                return Err("a draw op has 3 or 4 parts".into());
            }
            if !a[2].is_array() {
                return Err("its commands are an array".into());
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let at = match a.get(3) {
                None => 0,
                Some(v) => {
                    v.as_u64().filter(|n| *n <= u64::from(u32::MAX)).ok_or("its numbers' index is a whole number")?
                        as usize
                }
            };
            Op::Draw(id(a.get(1), "id")?, &a[2], at)
        }
        _ => return Err(format!("\"{name}\" is no op")),
    })
}

/// A batch's ops read (not yet checked against the tree): the first that is not well formed refuses it.
pub fn parse(batch: &Value) -> Result<Vec<Op<'_>>, Refused> {
    let Some(list) = batch.as_array() else {
        return Err(Refused { at: 0, op: "batch", why: "a batch is an array of ops".into() });
    };
    if list.len() > caps::OPS {
        return Err(Refused { at: 0, op: "batch", why: format!("a batch has at most {} ops", caps::OPS) });
    }
    let mut out = Vec::with_capacity(list.len());
    for (at, v) in list.iter().enumerate() {
        let Some(a) = v.as_array() else {
            return Err(Refused { at, op: "?", why: "an op is an array, its name first".into() });
        };
        let op_name = a.first().and_then(Value::as_str).unwrap_or("?");
        let named: &'static str = OP_NAMES.iter().find(|n| **n == op_name).copied().unwrap_or("?");
        out.push(one(a).map_err(|why| Refused { at, op: named, why })?);
    }
    Ok(out)
}

const OP_NAMES: [&str; 11] =
    ["style", "unstyle", "create", "set", "text", "insert", "remove", "reset", "mount", "unmount", "draw"];

/// What the UI thread is told of a batch kept: the same, typed and whole.
#[derive(Debug, Clone)]
pub enum Change {
    /// A style defined.
    Style(u32, Arc<StyleDef>),
    /// A style let go (no node names it).
    Unstyle(u32),
    /// A node made.
    Create(u32, Kind, Arc<NodeProps>),
    /// A node's props, whole.
    Props(u32, Arc<NodeProps>),
    /// A Text's text.
    Text(u32, Arc<str>),
    /// A node put in its place.
    Insert {
        /// Its parent.
        parent: u32,
        /// It.
        id: u32,
        /// Its sibling after (0 none).
        before: u32,
    },
    /// A node and its subtree gone.
    Remove(u32),
    /// Everything of the mod's gone.
    Reset,
    /// A root mounted.
    Mount(u32, Surface),
    /// A root unmounted.
    Unmount(u32),
    /// A Canvas's commands.
    Draw(u32, Arc<CanvasList>),
    /// A root mounted goes after these seconds, playing its exit.
    Lifetime(u32, f32),
}

impl Change {
    /// As the mod's batch said it, for `mod test`'s record of a batch: its op's name and its node (or style), and a
    /// Text's text (`["text", id, text]`).
    #[must_use]
    pub fn summary(&self) -> serde_json::Value {
        let (op, id) = match self {
            Self::Style(id, _) => ("style", *id),
            Self::Unstyle(id) => ("unstyle", *id),
            Self::Create(id, ..) => ("create", *id),
            Self::Props(id, _) => ("set", *id),
            Self::Text(id, t) => return serde_json::json!(["text", id, &**t]),
            Self::Insert { id, .. } => ("insert", *id),
            Self::Remove(id) => ("remove", *id),
            Self::Reset => return serde_json::json!(["reset"]),
            Self::Mount(id, _) => ("mount", *id),
            Self::Unmount(id) => ("unmount", *id),
            Self::Draw(id, _) => ("draw", *id),
            Self::Lifetime(id, _) => ("lifetime", *id),
        };
        serde_json::json!([op, id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_src(_: &str) -> R {
        Ok(())
    }

    #[test]
    fn a_batch_reads_each_op_and_names_the_first_wrong_one() {
        let b = json!([["style", 1, {"padding": 8}], ["create", 2, "Box", {"style": 1}], ["insert", 3, 2, 0],
            ["mount", 2, "hud", {"region": "top-right"}]]);
        let ops = parse(&b).unwrap();
        assert_eq!(ops.len(), 4);
        assert_eq!(
            ops[3],
            Op::Mount(2, Surface::Hud { region: 2, alone: false, anchor: None, margin: 32, stack: true })
        );
        let input = json!([["mount", 2, "hud", {"stack": false}]]);
        let fixed = parse(&input).unwrap();
        assert!(matches!(fixed[0], Op::Mount(2, Surface::Hud { stack: false, .. })));
        let bad = json!([["create", 1, "Box", null], ["create", 2, "Div", null]]);
        let e = parse(&bad).unwrap_err();
        assert_eq!((e.at, e.op), (1, "create"));
        assert!(e.why.contains("no kind"));
        assert!(parse(&json!([["mount", 1, "window", {"region": "top"}]])).is_err());
        assert!(parse(&json!([["text", 1]])).is_err());
    }

    #[test]
    fn a_choice_takes_a_manifests_every_option_and_tabs_keep_their_cap() {
        let long = |n: usize| (0..n).map(|i| format!("{i:0>128}")).collect::<Vec<_>>();
        let mut c = NodeProps::default();
        c.apply(Kind::Choice, json!({"options": long(caps::OPTIONS)}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(c.options.len(), caps::OPTIONS, "options of the most bytes, apart from the props' cap");
        let e = c.apply(Kind::Choice, json!({"options": long(caps::OPTIONS + 1)}).as_object().unwrap(), &no_src);
        assert!(e.unwrap_err().contains(&format!("at most {} texts", caps::OPTIONS)));
        let mut t = NodeProps::default();
        let titles = (0..=caps::TITLES).map(|i| i.to_string()).collect::<Vec<_>>();
        assert!(t.apply(Kind::Tabs, json!({"titles": titles}).as_object().unwrap(), &no_src).is_err());
        assert!(
            t.apply(Kind::Tabs, json!({"titles": long(caps::TITLES)}).as_object().unwrap(), &no_src).is_err(),
            "a Tabs' titles count among its props' bytes"
        );
    }

    #[test]
    fn a_mod_page_slot_takes_a_mod_id_of_its_most_bytes() {
        let id = format!("{}/{}", "a".repeat(64), "b".repeat(64));
        let mut p = NodeProps::default();
        p.apply(Kind::Slot, json!({"of": id}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.slot_of.as_deref(), Some(id.as_str()));
        let longer = json!({"of": format!("{id}c")});
        assert!(NodeProps::default().apply(Kind::Slot, longer.as_object().unwrap(), &no_src).is_err());
    }

    #[test]
    fn props_are_checked_against_the_kind() {
        let mut p = NodeProps::default();
        let o = json!({"onPress": true, "disabled": true, "style": [1, 2]});
        p.apply(Kind::Pressable, o.as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.want, want::PRESS);
        assert!(p.disabled);
        assert_eq!(p.style.as_deref(), Some(&[1, 2][..]));
        let mut q = NodeProps::default();
        let e = q.apply(Kind::Text, json!({"onPress": true}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("a Text takes no \"onPress\""));
        p.apply(Kind::Pressable, json!({"onPress": null, "disabled": null}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.want, 0);
        assert!(!p.disabled);
        let mut s = NodeProps::default();
        assert!(s.apply(Kind::Slider, json!({"min": 5, "max": 1}).as_object().unwrap(), &no_src).is_err());
    }

    #[test]
    fn an_images_map_and_an_icons_map_icon_are_srcs_checked_whole_with_their_prefix() {
        let seen = std::cell::RefCell::new(Vec::new());
        let check = |s: &str| -> R {
            seen.borrow_mut().push(s.to_owned());
            if s.contains(' ') { Err("not a name".into()) } else { Ok(()) }
        };
        let mut p = NodeProps::default();
        p.apply(Kind::Image, json!({"map": "Meadow_Child_00"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(p.src.as_deref(), Some("map:Meadow_Child_00"));
        assert_eq!(seen.borrow().as_slice(), ["map:Meadow_Child_00"], "the src is checked whole, its prefix with it");
        let e = p.apply(Kind::Image, json!({"map": "a b"}).as_object().unwrap(), &check).unwrap_err();
        assert!(e.starts_with("map: not a name"), "{e}");
        assert!(p.apply(Kind::Image, json!({"map": "x".repeat(64)}).as_object().unwrap(), &check).is_err());
        p.apply(Kind::Image, json!({"map": null}).as_object().unwrap(), &check).unwrap();
        assert_eq!(p.src, None);
        let e = NodeProps::default().apply(Kind::Icon, json!({"map": "M"}).as_object().unwrap(), &check).unwrap_err();
        assert!(e.contains("takes no \"map\""), "{e}");
        // (a map icon: an Icon's, with its own prefix)
        let mut i = NodeProps::default();
        i.apply(Kind::Icon, json!({"mapIcon": "MapIconChest_00"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(i.src.as_deref(), Some("mapIcon:MapIconChest_00"));
        assert!(
            i.apply(Kind::Icon, json!({"mapIcon": "a b"}).as_object().unwrap(), &check)
                .unwrap_err()
                .starts_with("mapIcon: ")
        );
        let e =
            NodeProps::default().apply(Kind::Image, json!({"mapIcon": "M"}).as_object().unwrap(), &check).unwrap_err();
        assert!(e.contains("takes no \"mapIcon\""), "{e}");
        // (its frame: in the src after a "/", whichever of the two comes first, and in a later batch alone)
        let both = |props: [(&str, &str); 2]| {
            let mut p = NodeProps::default();
            for (k, v) in props {
                let one: serde_json::Map<String, serde_json::Value> = [(k.to_owned(), json!(v))].into_iter().collect();
                p.apply(Kind::Icon, &one, &check).unwrap();
            }
            p
        };
        let mut f = both([("mapIconFrame", "MapIconChest_00"), ("mapIcon", "MapIconChest_01")]);
        assert_eq!(f.src.as_deref(), Some("mapIcon:MapIconChest_01/MapIconChest_00"));
        let g = both([("mapIcon", "MapIconChest_01"), ("mapIconFrame", "MapIconChest_00")]);
        assert_eq!(g.src, f.src);
        f.apply(Kind::Icon, json!({"mapIcon": "MapIconChest_00"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(f.src.as_deref(), Some("mapIcon:MapIconChest_00/MapIconChest_00"), "a new icon keeps its frame");
        f.apply(Kind::Icon, json!({"mapIconFrame": null}).as_object().unwrap(), &check).unwrap();
        assert_eq!(f.src.as_deref(), Some("mapIcon:MapIconChest_00"));
        let e = f.apply(Kind::Icon, json!({"mapIconFrame": "a b"}).as_object().unwrap(), &check).unwrap_err();
        assert!(e.starts_with("mapIconFrame: not a name"), "{e}");
        assert_eq!(
            (f.src.as_deref(), f.map_icon_frame.as_deref()),
            (Some("mapIcon:MapIconChest_00"), None),
            "refused whole"
        );
        // (grey: "?grey" at the src's end, given before or after the icon and its frame, kept by a new icon)
        let mut g = NodeProps::default();
        g.apply(Kind::Icon, json!({"grey": true}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src, None, "no icon yet");
        g.apply(Kind::Icon, json!({"mapIcon": "MapIconChest_01"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src.as_deref(), Some("mapIcon:MapIconChest_01?grey"));
        g.apply(Kind::Icon, json!({"mapIconFrame": "MapIconChest_00"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src.as_deref(), Some("mapIcon:MapIconChest_01/MapIconChest_00?grey"));
        g.apply(Kind::Icon, json!({"mapIcon": "MapIconChest_00"}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src.as_deref(), Some("mapIcon:MapIconChest_00/MapIconChest_00?grey"));
        g.apply(Kind::Icon, json!({"grey": false}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src.as_deref(), Some("mapIcon:MapIconChest_00/MapIconChest_00"));
        g.apply(Kind::Icon, json!({"grey": true}).as_object().unwrap(), &check).unwrap();
        g.apply(Kind::Icon, json!({"grey": null}).as_object().unwrap(), &check).unwrap();
        assert_eq!(g.src.as_deref(), Some("mapIcon:MapIconChest_00/MapIconChest_00"), "off when taken away");
        assert!(g.apply(Kind::Icon, json!({"grey": "yes"}).as_object().unwrap(), &check).is_err());
        let e =
            NodeProps::default().apply(Kind::Image, json!({"grey": true}).as_object().unwrap(), &check).unwrap_err();
        assert!(e.contains("takes no \"grey\""), "{e}");
    }

    #[test]
    fn switching_a_mounted_source_prop_keeps_the_new_src_whatever_the_order_of_the_old_ones_null() {
        let ok = |_: &str| -> R { Ok(()) };
        let up =
            |p: &mut NodeProps, kind: Kind, o: serde_json::Value| p.apply(kind, o.as_object().unwrap(), &ok).unwrap();
        // (one update holds the new prop and a null for the old, in either order: a Map's keys are in no order a test
        // can lean on; a src may itself start as a map's does, which says nothing of the prop that gave it)
        for (kind, from, to) in [
            (Kind::Image, ("src", "a.png"), ("map", "Meadow")),
            (Kind::Image, ("map", "Meadow"), ("src", "a.png")),
            (Kind::Image, ("src", "map:Meadow"), ("map", "Other")),
            (Kind::Image, ("map", "Meadow"), ("src", "map:Other")),
            (Kind::Icon, ("item", "Sword"), ("mapIcon", "MapIconChest_00")),
            (Kind::Icon, ("mapIcon", "MapIconChest_00"), ("item", "Sword")),
        ] {
            for new_first in [false, true] {
                let mut p = NodeProps::default();
                up(&mut p, kind, json!({ from.0: from.1 }));
                let before = p.src.clone();
                if new_first {
                    up(&mut p, kind, json!({ to.0: to.1 }));
                    up(&mut p, kind, json!({ from.0: null }));
                } else {
                    up(&mut p, kind, json!({ from.0: null }));
                    up(&mut p, kind, json!({ to.0: to.1 }));
                }
                let mut want = NodeProps::default();
                up(&mut want, kind, json!({ to.0: to.1 }));
                assert_eq!(p.src, want.src, "{} to {}, the new one first: {new_first}", from.0, to.0);
                assert_ne!(p.src, before);
                up(&mut p, kind, json!({ to.0: null }));
                assert_eq!(p.src, None, "{} taken off", to.0);
            }
        }
    }

    #[test]
    fn pop_out_on_top_is_a_window_s_boolean_off_unless_given_true() {
        let mut p = NodeProps::default();
        assert!(!p.pop_out_on_top, "off by default: a popped-out window is one like any");
        p.apply(Kind::Window, json!({"popOutOnTop": true}).as_object().unwrap(), &no_src).unwrap();
        assert!(p.pop_out_on_top);
        p.apply(Kind::Window, json!({"popOutOnTop": null}).as_object().unwrap(), &no_src).unwrap();
        assert!(!p.pop_out_on_top, "taken away: off again");
        assert!(p.apply(Kind::Window, json!({"popOutOnTop": "yes"}).as_object().unwrap(), &no_src).is_err());
        let e = NodeProps::default()
            .apply(Kind::Box, json!({"popOutOnTop": true}).as_object().unwrap(), &no_src)
            .unwrap_err();
        assert!(e.contains("popOutOnTop"), "{e}");
    }

    #[test]
    fn a_cursor_is_one_of_its_names_on_what_the_pointer_finds() {
        use crate::input::cursor;
        let mut p = NodeProps::default();
        p.apply(Kind::Canvas, json!({"cursor": "crosshair"}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.cursor, Some(cursor::CROSSHAIR));
        p.apply(Kind::Canvas, json!({"cursor": null}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.cursor, None, "taken off: its kind's again");
        let e = p.apply(Kind::Canvas, json!({"cursor": "hand"}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("\"pointer\""), "{e}");
        let e = p.apply(Kind::Box, json!({"cursor": "pointer"}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("a Box takes no \"cursor\""), "{e}");
    }
}
