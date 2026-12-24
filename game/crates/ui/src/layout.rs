//! A root laid out by taffy 0.16: its nodes' resolved styles made taffy's (logical made physical by the node's
//! direction), the behaviour primitives' own sizes, a Text measured by parley, and the result as boxes in virtual px
//! from the root's top-left (scrolling is the painter's: [`crate::paint`]).
//!
//! A root is laid out again only when it changed (its mod's tree, a state that moves a style, the screen's size): an
//! idle tree costs nothing here.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use taffy::prelude::*;
use taffy::style::Overflow;
use taffy::tree::{LayoutInput, LayoutOutput};

use crate::doc::ModDoc;
use crate::ops::{Kind, NodeProps};
use crate::style::{self, Computed, Direction, Inherited, Theme};
use crate::text::{self, Fonts, TextLayout, TextStyle};

/// A window's title bar, virtual px (the old UI's `kTitleBar`).
pub const TITLE_BAR: f32 = 54.0;
/// A Tabs' strip of titles.
pub const TAB_STRIP: f32 = 52.0;
/// A window's width when it gives none.
pub const WINDOW_W: f32 = 720.0;
/// A window's padding when its style gives none.
pub const WINDOW_PAD: f32 = 24.0;

/// A Text's shaped layout, kept while its text, its style and the scale are the same.
#[derive(Debug)]
pub struct TextEntry {
    /// Its text.
    pub text: Arc<str>,
    /// Its style.
    pub style: TextStyle,
    /// The scale it was shaped at.
    pub scale: f32,
    /// The layout.
    pub layout: TextLayout,
}

/// The Texts' layouts by (mod serial, node id).
pub type TextCache = HashMap<(u32, u32), TextEntry>;

/// One node laid out.
#[derive(Debug, Clone)]
pub struct Laid {
    /// The mod's id of it.
    pub id: u32,
    /// Its kind.
    pub kind: Kind,
    /// Its parent's index in [`RootLayout::nodes`] (`usize::MAX`: the root).
    pub parent: usize,
    /// Its box: x, y, width, height, virtual px from the root's top-left, not scrolled.
    pub rect: [f32; 4],
    /// Its content's size (a Scroll's, a List's: what scrolls), at least its box inside its border.
    pub content: [f32; 2],
    /// Its border's widths as laid out: left, right, top, bottom, virtual px.
    pub border: [f32; 4],
    /// Its padding as laid out, likewise.
    pub padding: [f32; 4],
    /// Its style, resolved.
    pub computed: Rc<Computed>,
    /// What it inherited.
    pub inh: Inherited,
    /// Its state bits as laid out.
    pub state: u8,
    /// Its props.
    pub props: Arc<NodeProps>,
    /// Drawn in the built-in theme ([`Theme::builtin`]): a `builtinTheme` Box's, or inside one.
    pub builtin: bool,
    /// Its parent does not show it (a Tabs's other panels, a Compare's third child): it has no size, and nothing under it
    /// is laid out.
    pub hidden: bool,
}

/// A root laid out: its nodes, parents before children.
#[derive(Debug, Clone, Default)]
pub struct RootLayout {
    /// The nodes, in paint order.
    pub nodes: Vec<Laid>,
    /// Each node's index by id.
    pub index: HashMap<u32, usize>,
    /// The root's size.
    pub size: [f32; 2],
}

/// What a layout reads besides the tree.
pub struct LayoutCx<'a> {
    /// The theme.
    pub theme: &'a Theme,
    /// The whole root is drawn in the built-in theme ([`Theme::builtin`]), whatever `theme` is.
    pub builtin: bool,
    /// The fonts.
    pub fonts: &'a mut Fonts,
    /// The Texts' layouts.
    pub texts: &'a mut TextCache,
    /// Target px per virtual px.
    pub scale: f32,
    /// A node's state bits (hover, focus, press, selected; disabled comes from its props).
    pub state: &'a dyn Fn(u32) -> u8,
    /// The tab a Tabs shows.
    pub tab: &'a dyn Fn(u32, &NodeProps) -> u32,
    /// A Slot's fillers' size as last laid out (none yet: nothing).
    pub slot: &'a dyn Fn(u32) -> Option<[f32; 2]>,
    /// The Tabs whose titles its host draws in its banner (the hosted page's top Tabs): no strip of its own here.
    pub bar_tabs: Option<u32>,
    /// A node's size while a transition of it runs, virtual px (each axis: none, its style's).
    pub sizing: &'a dyn Fn(u32) -> Option<[Option<f32>; 2]>,
    /// The controller's glyphs the ButtonPrompts show (`paint::prompt_text`).
    pub glyphs: u32,
    /// The tab keys' names the keys' prompts show ("Q R" on a US keyboard).
    pub tab_keys: &'a str,
    /// The game's icons of the controls, for the `gameIcon` ButtonPrompts (`paint::game_icons`; none yet: their caps).
    pub prompt_icons: Option<&'a crate::input::PromptIcons>,
    /// A Slider's value while it is dragged and not yet the mod's (`commitOnRelease`, or a frame ahead of the mod).
    pub pending: &'a dyn Fn(u32) -> Option<f64>,
    /// The root window's size as the player left it by its grip (width, body's height), virtual px: over its own.
    pub resized: Option<[f32; 2]>,
    /// The root's own size, virtual px, whatever its props and style say (a popped-out window whose system window the
    /// player resized); none: its own. Its style's least and most sizes still hold.
    pub root_size: Option<[f32; 2]>,
    /// A `fullscreen` root window fills the screen; false while it is popped out: its own width and height then.
    pub fills_screen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Measure {
    Text(u32),
    Fixed(f32, f32),
}

/// A resolved style as taffy lays a node of `kind` out with it: its own `Style`, the direction it inherits, and the
/// primitives' own needs (what scrolls overflows, a window's padding when it gives none).
#[must_use]
pub fn taffy_style(c: &Computed, rtl: bool, kind: Kind) -> Style {
    let mut s = c.layout.clone();
    s.direction = if rtl { taffy::style::Direction::Rtl } else { taffy::style::Direction::Ltr };
    s.scrollbar_width = 0.0;
    match kind {
        Kind::Scroll | Kind::List => s.overflow = taffy::geometry::Point { x: Overflow::Scroll, y: Overflow::Scroll },
        Kind::Window if !c.padding_set => {
            s.padding = Rect {
                left: length(WINDOW_PAD),
                right: length(WINDOW_PAD),
                top: length(WINDOW_PAD),
                bottom: length(WINDOW_PAD),
            };
        }
        _ => {}
    }
    // (a window's body and a scroll's content run down unless the style says otherwise, as a page does)
    if matches!(kind, Kind::Window | Kind::Scroll) && !c.flex_direction_set {
        s.flex_direction = taffy::style::FlexDirection::Column;
    }
    s
}

/// A Text's style from what it inherited (parley's properties, as `text::layout` takes them).
#[must_use]
pub fn text_style(inh: &Inherited, props: &NodeProps) -> TextStyle {
    let rtl = inh.direction == Direction::Rtl;
    TextStyle {
        size: inh.font_size,
        weight: inh.font_weight,
        line_height: inh.line_height,
        align: match inh.align {
            parley::Alignment::Start => text::TextAlign::Start,
            parley::Alignment::End => text::TextAlign::End,
            parley::Alignment::Center => text::TextAlign::Center,
            parley::Alignment::Justify => text::TextAlign::Justify,
            parley::Alignment::Left => {
                if rtl {
                    text::TextAlign::End
                } else {
                    text::TextAlign::Start
                }
            }
            parley::Alignment::Right => {
                if rtl {
                    text::TextAlign::Start
                } else {
                    text::TextAlign::End
                }
            }
        },
        wrap: inh.wrap,
        rtl,
        max_lines: props.max_lines,
        italic: inh.italic,
        letter_spacing: inh.letter_spacing,
        word_spacing: inh.word_spacing,
        font: inh.font,
        tabular: inh.tabular,
    }
}

/// A root's taffy tree, kept between layouts (bevy_ui's way): each layout walks the root's nodes and gives taffy only what
/// changed (a node's style, its measure, its children), so taffy's caches keep every clean subtree's sizes and a change
/// lays out only the path from it to the root.
pub struct RootTree {
    tree: TaffyTree<Measure>,
    ids: HashMap<u32, NodeId>,
    /// Styles given to taffy since it was made, and those it already had (the metrics).
    pub styles_set: u64,
}

impl Default for RootTree {
    fn default() -> Self {
        Self { tree: TaffyTree::new(), ids: HashMap::new(), styles_set: 0 }
    }
}

impl std::fmt::Debug for RootTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootTree").field("nodes", &self.ids.len()).field("styles_set", &self.styles_set).finish()
    }
}

/// What a parent asks of a child's place.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Placed {
    /// As its style says.
    Own,
    /// Not laid out (a Tabs' panel not shown).
    Hidden,
    /// A List's item: at `top`, `height` high, across the List whole.
    Item(f32, f32),
    /// A Compare's side: its one grid cell, the other side over it.
    Cell,
}

struct Build<'d, 'c, 'x, 'r> {
    doc: &'d mut ModDoc,
    cx: &'c mut LayoutCx<'x>,
    rt: &'r mut RootTree,
    seen: std::collections::HashSet<u32>,
    order: Vec<Item>,
    /// The taffy nodes given up for fresh ones this layout (see `lose_children`), removed once it is built.
    dropped: Vec<NodeId>,
    /// The root fills the width it is laid out in when its style gives it none (a slot's filler, the hosted page):
    /// taffy shrinks a flex root to its content, so a control with no content of its own would be 0 wide.
    fill_width: bool,
    /// The Slider the nodes being built are in: its value's share of its range, and its value's text.
    slider: Option<(f32, Option<Arc<str>>)>,
    /// The node being built is drawn in the built-in theme.
    builtin: bool,
}

struct Item {
    nid: NodeId,
    id: u32,
    kind: Kind,
    parent: usize,
    computed: Rc<Computed>,
    inh: Inherited,
    state: u8,
    props: Arc<NodeProps>,
    builtin: bool,
    hidden: bool,
    /// A List as tall as its rows whose border, in percent, is still to be added to its height.
    border_to_add: bool,
}

impl Build<'_, '_, '_, '_> {
    fn node(
        &mut self,
        id: u32,
        parent: usize,
        inh: &Inherited,
        up: u8,
        depth: usize,
        placed: Placed,
    ) -> Option<NodeId> {
        // (a `builtinTheme` Box: it and what is under it in the built-in theme, its text's colour and size that one's)
        let outer = self.builtin;
        let mut inh = *inh;
        if !outer && self.doc.nodes.get(&id).is_some_and(|n| n.props.builtin_theme) {
            self.builtin = true;
            let root = Inherited::root(Theme::builtin());
            inh.color = root.color;
            inh.font_size = root.font_size;
        }
        let out = self.node_in(id, parent, &inh, up, depth, placed);
        self.builtin = outer;
        out
    }

    #[allow(clippy::too_many_lines)]
    fn node_in(
        &mut self,
        id: u32,
        parent: usize,
        inh: &Inherited,
        up: u8,
        depth: usize,
        placed: Placed,
    ) -> Option<NodeId> {
        let n = self.doc.nodes.get(&id)?.clone();
        let theme = if self.builtin { Theme::builtin() } else { self.cx.theme };
        let disabled = if n.props.disabled { style::state::DISABLED } else { 0 };
        let selected = if n.props.selected { style::state::SELECTED } else { 0 };
        // (a node inside a Pressable or a Choice is in its states too: its state blocks apply through it)
        let state = (self.cx.state)(id) | disabled | selected | up;
        let down =
            if matches!(n.kind, Kind::Pressable | Kind::Choice | Kind::Slider | Kind::Keybind) { state } else { up };
        let empty: Arc<[u32]> = Arc::from([]);
        let ids = n.props.style.clone().unwrap_or(empty);
        let computed = self.doc.styles.resolve(&ids, state, theme);
        let mine = inh.child(&computed);
        let rtl = mine.direction == Direction::Rtl;
        let mut s = taffy_style(&computed, rtl, n.kind);
        // (its size as its transition has it now)
        if computed.transition.is_some_and(|t| t.sizes())
            && let Some([w, h]) = (self.cx.sizing)(id)
        {
            if let Some(w) = w {
                s.size.width = Dimension::length(w);
            }
            if let Some(h) = h {
                s.size.height = Dimension::length(h);
            }
        }
        let at = self.order.len();
        let p = &n.props;
        let mut measure = None;
        match n.kind {
            Kind::Text => {
                let ts = text_style(&mine, p);
                // (a Slider's value part: the text the Slider gives its value, as dragged)
                let own = (p.part == Some(crate::ops::Part::Value))
                    .then(|| self.slider.as_ref().and_then(|s| s.1.clone()))
                    .flatten();
                let shown = own.as_ref().unwrap_or(&n.text);
                let key = (self.doc.serial, id);
                let scale = self.cx.scale;
                let fresh = self
                    .cx
                    .texts
                    .get(&key)
                    .is_none_or(|e| e.text != *shown || e.style != ts || (e.scale - scale).abs() > f32::EPSILON);
                if fresh {
                    let layout = text::layout(self.cx.fonts, shown, &ts, scale);
                    self.cx.texts.insert(key, TextEntry { text: Arc::clone(shown), style: ts, scale, layout });
                    if let Some(nid) = self.rt.ids.get(&id) {
                        let _ = self.rt.tree.mark_dirty(*nid); // (its measure's answer changed)
                    }
                }
                measure = Some(Measure::Text(id));
            }
            Kind::Image => {
                let (w, h) = p
                    .src
                    .as_ref()
                    .and_then(|s| self.doc.images.get(s))
                    .map_or((64.0, 64.0), |i| (u16_f32(i.width), u16_f32(i.height)));
                if s.aspect_ratio.is_none() && h > 0.0 {
                    s.aspect_ratio = Some(w / h);
                }
                measure = Some(Measure::Fixed(w, h));
            }
            Kind::Icon => measure = Some(Measure::Fixed(mine.font_size, mine.font_size)),
            Kind::TextInput => {
                // (as tall as a line of its text: its box is its style's (the kit's well, a row tall; three, multiline))
                measure = Some(Measure::Fixed(0.0, mine.font_size * 1.3));
            }
            Kind::ButtonPrompt => {
                // (as wide as the cap's text it shows now (the keys' or the pad's glyphs, a key's name), bold at its size
                //  as a filled cap draws it, and half an em of room; a glyph's cap at least an em, square with the
                //  style's padding and min size; the game's own icons as wide as they are with their ink as high as
                //  the prompt. 1.5 em high)
                let game = p.game_icon.then_some(self.cx.prompt_icons).flatten().and_then(|icons| {
                    let shown = crate::paint::game_icons(
                        p.action,
                        p.key_name.as_deref(),
                        self.cx.tab_keys,
                        self.cx.glyphs,
                        icons,
                    )?;
                    crate::paint::game_icon_row(&icons.font, shown)
                });
                let w = if let Some((_, width)) = game {
                    width * mine.font_size * 1.5
                } else if crate::paint::playstation_button(p.action, self.cx.glyphs).is_some() {
                    mine.font_size
                } else {
                    let t =
                        crate::paint::prompt_text(p.action, p.key_name.as_deref(), self.cx.tab_keys, self.cx.glyphs);
                    let ts = TextStyle { size: mine.font_size, weight: 700.0, wrap: false, ..TextStyle::default() };
                    let tw = text::layout(self.cx.fonts, t, &ts, 1.0).size().0;
                    (tw + 0.5 * mine.font_size).max(mine.font_size)
                };
                measure = Some(Measure::Fixed(w, mine.font_size * 1.5));
            }
            Kind::Canvas => measure = Some(Measure::Fixed(0.0, 0.0)),
            Kind::Slot => {
                // (as tall as its fillers are, as wide as its parent gives it: they are laid out in its width)
                if s.size.width.is_auto() {
                    s.size.width = Dimension::percent(1.0);
                }
                let [_, h] = (self.cx.slot)(id).unwrap_or([0.0; 2]);
                measure = Some(Measure::Fixed(0.0, h));
            }
            Kind::Window if p.fullscreen && (parent != usize::MAX || self.cx.fills_screen) => {
                // (no bar: the style's own top padding as it is, a percentage too)
                if !p.no_title_bar {
                    s.padding.top = top_plus(&s, TITLE_BAR);
                }
                s.size.width = Dimension::percent(1.0);
                s.size.height = Dimension::percent(1.0);
            }
            Kind::Compare => {
                // (its two children over each other, each its whole box)
                if s.size.width.is_auto() {
                    s.size.width = Dimension::percent(1.0);
                }
                s.display = taffy::style::Display::Grid;
            }
            Kind::Window => {
                if !p.no_title_bar {
                    s.padding.top = top_plus(&s, TITLE_BAR);
                }
                if s.size.width.is_auto() {
                    s.size.width = Dimension::length(p.width.unwrap_or(WINDOW_W));
                }
                if s.size.height.is_auto()
                    && let Some(h) = p.height
                {
                    s.size.height = Dimension::length(h + title_bar(p));
                }
                if parent == usize::MAX
                    && let Some([w, h]) = self.cx.resized
                {
                    s.size.width = Dimension::length(w);
                    s.size.height = Dimension::length(h + title_bar(p));
                }
            }
            Kind::MapAnchor | Kind::MapSide => {
                // (out of the flow, at its root's top-left as wide and tall as its children: painting moves it to its
                //  spot, or beside the map, each frame with no layout: crate::map. A map root that is one is sized so
                //  too, not over the whole screen as a root is: taffy lays an absolute root out as wide as its content)
                s.position = Position::Absolute;
                s.inset = Rect { top: length(0.0), left: length(0.0), right: auto(), bottom: auto() };
            }
            Kind::Tabs if self.cx.bar_tabs != Some(id) => s.padding.top = top_plus(&s, TAB_STRIP),
            Kind::List if s.size.height.is_auto() => {
                // (its border round its rows, not over the last of them; a percentage's px are known once laid out)
                let border = if s.box_sizing == taffy::style::BoxSizing::BorderBox {
                    px_of(s.border.top) + px_of(s.border.bottom)
                } else {
                    0.0
                };
                s.size.height = Dimension::length(rows_high(p) + border);
            }
            _ => {}
        }
        if parent == usize::MAX
            && self.fill_width
            && s.size.width.is_auto()
            && !matches!(n.kind, Kind::MapAnchor | Kind::MapSide)
        {
            s.size.width = Dimension::percent(1.0);
        }
        if parent == usize::MAX
            && let Some([w, h]) = self.cx.root_size
        {
            s.size.width = Dimension::length(w);
            s.size.height = Dimension::length(h);
        }
        match placed {
            Placed::Own => {}
            Placed::Hidden => s.display = Display::None,
            Placed::Cell => {
                let one = taffy::geometry::Line {
                    start: taffy::style::GridPlacement::from_line_index(1),
                    end: taffy::style::GridPlacement::Auto,
                };
                s.grid_row = one.clone();
                s.grid_column = one;
            }
            Placed::Item(top, h) => {
                s.position = Position::Absolute;
                s.inset = Rect { top: length(top), left: length(0.0), right: length(0.0), bottom: auto() };
                s.size.height = Dimension::length(h);
            }
        }
        // (an auto-height List's border in percent is known only once laid out: not where its height is given it, as an
        //  outer List's row or a sized root)
        let given_height = matches!(placed, Placed::Item(..)) || (parent == usize::MAX && self.cx.root_size.is_some());
        let border_to_add = n.kind == Kind::List
            && computed.layout.size.height.is_auto()
            && !given_height
            && s.box_sizing == taffy::style::BoxSizing::BorderBox
            && (in_percent(s.border.top) || in_percent(s.border.bottom));
        // (a Slider's fill part: its value's share of its parent wide)
        if p.part == Some(crate::ops::Part::Fill)
            && let Some((share, _)) = &self.slider
        {
            s.size.width = Dimension::percent(*share);
        }
        self.seen.insert(id);
        let me = if let Some(&nid) = self.rt.ids.get(&id) {
            if self.rt.tree.style(nid).ok() != Some(&s) {
                self.rt.styles_set += 1;
                let _ = self.rt.tree.set_style(nid, s);
            }
            if self.rt.tree.get_node_context(nid).copied() != measure {
                let _ = self.rt.tree.set_node_context(nid, measure);
            }
            nid
        } else {
            self.rt.styles_set += 1;
            let nid = match measure {
                Some(m) => self.rt.tree.new_leaf_with_context(s, m).ok()?,
                None => self.rt.tree.new_leaf(s).ok()?,
            };
            self.rt.ids.insert(id, nid);
            nid
        };
        self.order.push(Item {
            nid: me,
            id,
            kind: n.kind,
            parent,
            computed: Rc::clone(&computed),
            inh: mine,
            state,
            props: Arc::clone(&n.props),
            builtin: self.builtin,
            hidden: placed == Placed::Hidden,
            border_to_add,
        });
        // (what is not shown costs nothing: no node under it is resolved, shaped or laid out)
        let hidden = placed == Placed::Hidden || computed.layout.display == Display::None;
        let outer = self.slider.clone();
        if n.kind == Kind::Slider {
            let value = (self.cx.pending)(id).unwrap_or(p.value);
            let span = if p.max > p.min { p.max - p.min } else { 1.0 };
            #[allow(clippy::cast_possible_truncation)]
            let share = ((value - p.min) / span).clamp(0.0, 1.0) as f32;
            self.slider = Some((share, crate::paint::slider_text(p, value).map(Arc::from)));
        }
        if n.kind.has_children() && depth < crate::caps::DEPTH && !hidden {
            let shown = if n.kind == Kind::Tabs { Some((self.cx.tab)(id, p)) } else { None };
            let mut kids = Vec::with_capacity(n.children.len());
            for (k, c) in n.children.iter().enumerate() {
                let place = if let Some(t) = shown {
                    if usize::try_from(t).ok() == Some(k) { Placed::Own } else { Placed::Hidden }
                } else if n.kind == Kind::List {
                    // (item `first + k` at its place along the list, across it whole)
                    #[allow(clippy::cast_precision_loss)]
                    let top = (p.first as f32 + k as f32) * p.item_size;
                    Placed::Item(top, p.item_size)
                } else if n.kind == Kind::Compare {
                    if k < 2 { Placed::Cell } else { Placed::Hidden }
                } else {
                    Placed::Own
                };
                let Some(cn) = self.node(*c, at, &mine, down, depth + 1, place) else { continue };
                kids.push(cn);
            }
            self.slider = outer;
            let was = self.rt.tree.children(me).unwrap_or_default();
            if was != kids {
                let me = self.lose_children(id, at, me, &was, &kids);
                let _ = self.rt.tree.set_children(me, &kids);
                return Some(me);
            }
        } else if self.rt.tree.child_count(me) > 0 {
            let was = self.rt.tree.children(me).unwrap_or_default();
            let me = self.lose_children(id, at, me, &was, &[]);
            let _ = self.rt.tree.set_children(me, &[]);
            return Some(me);
        }
        Some(me)
    }

    /// `me` (node `id`, `order[at]`) about to have `kids` for `was`: a fresh taffy node in its place when it loses one.
    /// taffy keeps the out-of-flow boxes a node lays out (a List's rows, anything absolute) in a list of its own that
    /// only the node's own layout pass rewrites: a node left with no children (laid out as a leaf) or hidden keeps it,
    /// and rounding the layout then reads a child already removed from the tree ("invalid SlotMap key used"). Its
    /// parent loses it in turn, so the path up to the root is fresh too; the subtrees below keep their caches.
    fn lose_children(&mut self, id: u32, at: usize, me: NodeId, was: &[NodeId], kids: &[NodeId]) -> NodeId {
        if was.iter().all(|c| kids.contains(c)) {
            return me;
        }
        let style = self.rt.tree.style(me).cloned().unwrap_or_default();
        let fresh = match self.rt.tree.get_node_context(me).copied() {
            Some(m) => self.rt.tree.new_leaf_with_context(style, m),
            None => self.rt.tree.new_leaf(style),
        };
        let Ok(fresh) = fresh else { return me };
        self.rt.ids.insert(id, fresh);
        if let Some(it) = self.order.get_mut(at) {
            it.nid = fresh;
        }
        self.dropped.push(me);
        fresh
    }
}

/// A node's top padding with `v` more above it: a window's title bar, a Tabs' strip.
/// A Window's title bar's height, virtual px: 0 for one with `titleBar={false}`.
#[must_use]
pub fn title_bar(p: &NodeProps) -> f32 {
    if p.no_title_bar { 0.0 } else { TITLE_BAR }
}

fn top_plus(s: &Style, v: f32) -> LengthPercentage {
    LengthPercentage::length(px_of(s.padding.top) + v)
}

/// A List's height inside its border when its style gives none: its rows', 480 at most.
#[allow(clippy::cast_precision_loss)]
fn rows_high(p: &NodeProps) -> f32 {
    (p.count as f32 * p.item_size).min(480.0)
}

/// A length's virtual px (a percentage's: 0).
fn px_of(l: LengthPercentage) -> f32 {
    match l.expand() {
        taffy::style::ExpandedLengthPercentage::Length(px) => px,
        _ => 0.0,
    }
}

fn in_percent(l: LengthPercentage) -> bool {
    matches!(l.expand(), taffy::style::ExpandedLengthPercentage::Percent(_))
}

#[allow(clippy::cast_precision_loss)]
fn u16_f32(v: u32) -> f32 {
    v as f32
}

/// The root `root` of `doc` laid out with `avail` of room (virtual px; `None`: as large as it wants).
pub fn layout_root(
    doc: &mut ModDoc,
    root: u32,
    avail: [Option<f32>; 2],
    cx: &mut LayoutCx<'_>,
    rt: &mut RootTree,
) -> RootLayout {
    let inh = Inherited::root(if cx.builtin { Theme::builtin() } else { cx.theme });
    let serial = doc.serial;
    let builtin = cx.builtin;
    let mut b = Build {
        doc,
        cx,
        rt,
        seen: std::collections::HashSet::new(),
        order: Vec::new(),
        dropped: Vec::new(),
        fill_width: avail[0].is_some(),
        slider: None,
        builtin,
    };
    let Some(top) = b.node(root, usize::MAX, &inh, 0, 1, Placed::Own) else {
        return RootLayout::default();
    };
    let room = |a: Option<f32>| a.map_or(AvailableSpace::MaxContent, AvailableSpace::Definite);
    let space = Size { width: room(avail[0]), height: room(avail[1]) };
    let Build { order, cx, rt, seen, dropped, .. } = b;
    // (what is no longer in the root let go of, and the nodes given up for fresh ones)
    let tree = &mut rt.tree;
    for nid in dropped {
        let _ = tree.remove(nid);
    }
    rt.ids.retain(|id, nid| {
        let keep = seen.contains(id);
        if !keep {
            let _ = tree.remove(*nid);
        }
        keep
    });
    let texts = &mut *cx.texts;
    let mut measure = |input: LayoutInput, _: NodeId, ctx: Option<&mut Measure>, style: &Style| -> LayoutOutput {
        let m = ctx.copied();
        taffy::compute_leaf_layout(
            input,
            style,
            |_, _| 0.0,
            |known, avail| match m {
                Some(Measure::Fixed(w, h)) => {
                    Size { width: known.width.unwrap_or(w), height: known.height.unwrap_or(h) }
                }
                Some(Measure::Text(id)) => {
                    let Some(e) = texts.get_mut(&(serial, id)) else { return Size::ZERO };
                    let max = known.width.or(match avail.width {
                        AvailableSpace::Definite(w) => Some(w),
                        // (its words whole: a word is broken only in a box narrower than it, not to measure)
                        AvailableSpace::MinContent => Some(e.layout.min_content_width()),
                        AvailableSpace::MaxContent => None,
                    });
                    e.layout.break_lines(max);
                    let (w, h) = e.layout.size();
                    Size { width: known.width.unwrap_or(w), height: known.height.unwrap_or(h) }
                }
                None => Size::ZERO,
            },
        )
    };
    if tree.compute_layout_with_measure(top, space, &mut measure).is_err() {
        return RootLayout::default();
    }
    // (a List with no height of its own and a border in percent, of its parent's width: given its border's px too)
    let mut again = false;
    for it in order.iter().filter(|it| it.border_to_add) {
        let Ok(s) = tree.style(it.nid) else { continue };
        let edges = tree.unrounded_layout(it.nid).border;
        let mut s = s.clone();
        s.size.height = Dimension::length(rows_high(&it.props) + edges.top + edges.bottom);
        again |= tree.set_style(it.nid, s).is_ok();
    }
    if again && tree.compute_layout_with_measure(top, space, &mut measure).is_err() {
        return RootLayout::default();
    }
    let mut out = RootLayout { nodes: Vec::with_capacity(order.len()), index: HashMap::new(), size: [0.0; 2] };
    for it in order {
        let l = tree.layout(it.nid).cloned().unwrap_or_default();
        // (a Text's lines are as its last measure broke them, which is not always at the width it got: taffy can ask
        //  its min-content width last and answer the final size from its cache. Broken at its own width, the one before
        //  rounding, which can be a hair under the text's)
        if it.kind == Kind::Text
            && let Some(e) = texts.get_mut(&(serial, it.id))
        {
            let u = tree.unrounded_layout(it.nid);
            let across = u.size.width - u.padding.left - u.padding.right - u.border.left - u.border.right;
            e.layout.break_lines(Some(across.max(0.0)));
        }
        let (px, py) = if it.parent == usize::MAX {
            (0.0, 0.0)
        } else {
            out.nodes.get(it.parent).map_or((0.0, 0.0), |p| (p.rect[0], p.rect[1]))
        };
        // (from inside its border, as taffy measures it: what fits there as laid out does not scroll by the pixel that
        //  rounding a fraction of one can add)
        let content = {
            let u = tree.unrounded_layout(it.nid);
            let (all, exact) = (l.scrollable_overflow_rect.rect(), u.scrollable_overflow_rect.rect());
            #[allow(clippy::cast_precision_loss)]
            let rows = (it.kind == Kind::List).then(|| it.props.count as f32 * it.props.item_size);
            let least = |all: f32, exact: f32, room: f32, exact_room: f32| {
                if exact <= exact_room + 0.01 { room } else { all.max(room) }
            };
            let across = |l: &taffy::Layout| l.size.width - l.border.left - l.border.right;
            let down = |l: &taffy::Layout| l.size.height - l.border.top - l.border.bottom;
            [
                least(all.right, exact.right, across(&l), across(u)),
                least(rows.unwrap_or(all.bottom), rows.unwrap_or(exact.bottom), down(&l), down(u)),
            ]
        };
        out.index.insert(it.id, out.nodes.len());
        out.nodes.push(Laid {
            id: it.id,
            kind: it.kind,
            parent: it.parent,
            rect: [px + l.location.x, py + l.location.y, l.size.width, l.size.height],
            content,
            border: [l.border.left, l.border.right, l.border.top, l.border.bottom],
            padding: [l.padding.left, l.padding.right, l.padding.top, l.padding.bottom],
            computed: it.computed,
            builtin: it.builtin,
            hidden: it.hidden,
            inh: it.inh,
            state: it.state,
            props: it.props,
        });
    }
    if let Some(r) = out.nodes.first() {
        out.size = [r.rect[2], r.rect[3]];
    }
    out
}
