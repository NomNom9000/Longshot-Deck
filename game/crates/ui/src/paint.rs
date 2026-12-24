//! A laid-out root to its draw list (the renderer's contract, [`crate::draw`]): each node's shadow, fill, border and
//! corners, its kind's own look (a Text's glyphs, a Slider's track, a window's title bar ...), clips for what
//! scrolls and what asks to be cut, opacity carried down, all in target pixels. Beside the list, what the input acts on
//! next: each control's place ([`Hit`]), a List's items that show, the sizes `onLayout` asked for.

use std::sync::Arc;

use std::collections::HashMap;

use crate::anim::{Look, NodeAnim, prop};
use crate::atlas::Atlas;
use crate::canvas::CanvasCache;
use crate::doc::ModDoc;
use crate::draw::{DrawList, Quad, Texture, Transform, quad};
use crate::input::PromptIcons;
use crate::layout::{Laid, RootLayout, TAB_STRIP, TITLE_BAR, TextCache};
use crate::ops::{Action, Fit, Kind, NodeProps, want};
use crate::scroll::ScrollMotion;
use crate::style::{Color, ColorToken, Direction, Theme};
use crate::text::{self, Editor, Fonts, TextAlign, TextStyle};
use crate::widgets::{Key, Widgets, list_range};
use parley::Alignment;

/// The Scrolls and Lists a node scrolls in, innermost first: one list for all that scroll in the same.
pub type Scrollers = Arc<[Key]>;

/// A control the input can reach, where it was drawn.
#[derive(Debug, Clone)]
pub struct Hit {
    /// Its mod's serial.
    pub serial: u32,
    /// Its mod's node id.
    pub id: u32,
    /// Its kind.
    pub kind: Kind,
    /// Its box, target px: left, top, right, bottom.
    pub rect: [f32; 4],
    /// Target pixels per virtual pixel, including this node's and its ancestors' transforms.
    pub scale: f32,
    /// Its box inside its border, target px: where a Scroll or a List shows its content.
    pub inside: [f32; 4],
    /// What of it shows (its Scrolls' views): empty when none.
    pub visible: [f32; 4],
    /// Its props.
    pub props: Arc<NodeProps>,
    /// The Scrolls and Lists it scrolls in, innermost first (a slot filler's: then those round its slot, and round the
    /// slot that one's filler is in).
    pub scrollers: Scrollers,
    /// Horizontal bounds in target pixels of a Slider's track or a Choice's central value.
    pub span: Option<[f32; 2]>,
    /// The direction used by keyboard and pointer stepping.
    pub rtl: bool,
    /// The slider thumb's painted bounds, including its overhang at the ends of the track.
    pub thumb: Option<[f32; 4]>,
}

/// The parts of a control with independent pointer feedback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldPart {
    /// The slider track.
    Track,
    /// The draggable knob.
    Thumb,
    /// Step back.
    Left,
    /// Open the list.
    Value,
    /// Step forward.
    Right,
}

impl Hit {
    /// This one, a slot filler's, as its slot shows it: cut to the slot's `view`, in `scrollers`.
    #[must_use]
    pub fn placed(&self, view: [f32; 4], scrollers: Scrollers) -> Self {
        let Self { serial, id, kind, rect, scale, inside, visible, ref props, scrollers: _, span, rtl, thumb } = *self;
        let (visible, props) = (crate::draw::intersect(visible, view), Arc::clone(props));
        Self { serial, id, kind, rect, scale, inside, visible, props, scrollers, span, rtl, thumb }
    }

    /// Use the painted boundaries for both hover and clicks.
    pub fn choice_part(&self, x: f32) -> Option<FieldPart> {
        if self.kind != Kind::Choice || self.props.banner {
            return None;
        }
        let [l, r] = self.span?;
        Some(if x < l {
            FieldPart::Left
        } else if x >= r {
            FieldPart::Right
        } else {
            FieldPart::Value
        })
    }

    /// Up, Down, Left and Right can give it the focus.
    #[must_use]
    pub fn takes_focus(&self) -> bool {
        self.kind.focusable() && !self.props.disabled || self.kind == Kind::List
    }

    /// Hit types which accept a pointer press, in paint order.
    pub(crate) fn pointer_target(&self) -> bool {
        self.kind.focusable()
            || matches!(self.kind, Kind::Canvas | Kind::List)
            || self.props.part == Some(crate::ops::Part::Handle)
    }

    /// A Section's title (the kit's: its `focusKey` starts "@section:"): a page's or a tab's focus starts at its first
    /// row, not at the title over it.
    #[must_use]
    pub fn is_section_title(&self) -> bool {
        is_section_title(&self.props)
    }

    /// Over a page's rows, not one of them: a Section's title, a page's Back ("@back"), a search over them (a focus
    /// key starting "@search": the kit's SearchField). A page's focus does not start on one.
    #[must_use]
    pub fn is_heading(&self) -> bool {
        self.is_section_title() || self.props.focus_key.as_deref() == Some("@back") || self.is_search()
    }

    /// A search over a page's rows (a focus key starting "@search").
    #[must_use]
    pub fn is_search(&self) -> bool {
        is_search(&self.props)
    }
}

fn is_search(p: &NodeProps) -> bool {
    p.focus_key.as_deref().is_some_and(|k| k.starts_with("@search"))
}

fn is_section_title(p: &NodeProps) -> bool {
    p.focus_key.as_deref().is_some_and(|k| k.starts_with("@section:"))
}

/// A Slot as painted: its id, its box and what of it shows (pixels), the Scrolls it is in, and whether it is inert.
pub type SlotPlace = (u32, [f32; 4], [f32; 4], Scrollers, bool);

/// What a root painted, besides its list.
#[derive(Debug, Default)]
pub struct Painted {
    /// The draw list.
    pub list: DrawList,
    /// Its controls, the Scrolls and Lists and Canvases too, in paint order (the last on top).
    pub hits: Vec<Hit>,
    /// Each List's items that show: (its id, first, last).
    pub ranges: Vec<(u32, u32, u32)>,
    /// Each node with `onLayout`: its id and size, virtual px.
    pub sizes: Vec<(u32, [f32; 2])>,
    /// Each Scroll's and List's view (its box inside its border) and content sizes, virtual px (to hold its offset to
    /// its ends).
    pub extents: Vec<(u32, [f32; 2], [f32; 2])>,
    /// Each Slot: its id, its box and what of it shows (pixels), and the Scrolls it is in.
    pub slots: Vec<SlotPlace>,
    /// Each `page` shown, and the Scroll it is in (or is; none: none of this root's).
    pub pages: Vec<(Arc<str>, Option<Key>)>,
    /// The top Tabs' titles drawn in the host's banner (`PaintCx::bar`; empty: none), a list of their own.
    pub bar: DrawList,
    /// Hosted title positions to keep for input until the next paint.
    pub banner: Option<BannerTabs>,
    /// Each Tabs' titles' scroll as painted (its id, virtual px), kept for the next paint ([`tab_cells`]).
    pub tab_offs: Vec<(u32, f32)>,
    /// Each `MapAnchor` and `MapSide` drawn: its id and its box where the map put it, target px (left, top, right,
    /// bottom).
    pub map_boxes: Vec<(u32, [f32; 4])>,
    /// The root Window's title bar as drawn, pixels (left, top, right, bottom), moved and scaled as the Window's own
    /// `translate` and `scale` draw it; its close box is its last square. `None`: no bar drawn (no Window, `titleBar`
    /// false, not displayed, or fully clear).
    pub title_bar: Option<[f32; 4]>,
}

/// What painting reads.
pub struct PaintCx<'a> {
    /// The theme.
    pub theme: &'a Theme,
    /// The fonts.
    pub fonts: &'a mut Fonts,
    /// The glyphs.
    pub atlas: &'a mut Atlas,
    /// The Texts' layouts.
    pub texts: &'a mut TextCache,
    /// Cached painted Canvas draw-list fragments.
    pub canvases: &'a mut CanvasCache,
    /// Target px per virtual px.
    pub scale: f32,
    /// Where the root's top-left is, target px.
    pub origin: [f32; 2],
    /// The behaviour state.
    pub widgets: &'a Widgets,
    /// The control with the focus (its id), and whether its ring shows (the controller's, the keys').
    pub focus: Option<(u32, bool)>,
    /// The focused control's row (its nearest `focusRow` Box), in the keys' and the pad's mode: the focus's highlight
    /// is drawn on it instead of on the control.
    pub focus_row: Option<u32>,
    /// That row holds more than one control: it is lit faintly, the focused control's ring drawn too.
    pub row_multi: bool,
    /// The TextInput being typed into, and its editor.
    pub editor: Option<(u32, &'a mut Editor)>,
    /// The caret shows this present.
    pub caret_on: bool,
    /// The controller's glyphs (`MkwUiInput.glyphs`).
    pub glyphs: u32,
    /// The tab keys' names the keys' prompts and a hosted page's banner show ("Q R" on a US keyboard).
    pub tab_keys: &'a str,
    /// The game's icons of the controls, for the `gameIcon` ButtonPrompts ([`game_icons`]; none yet: their caps).
    pub prompt_icons: Option<&'a PromptIcons>,
    /// The window's title (its mod's name with the window's), when the root is a window.
    pub title: Option<String>,
    /// The window's box left of its close box, while its host can pop windows out ([`crate::input::flag::POPOUTS`]):
    /// 0 none, 1 its pop-out box, 2 its pop-in box (it is popped out).
    pub popout: u8,
    /// The hosted page's top Tabs (its id) and the host's banner (target px): its titles are drawn there, into
    /// [`Painted::bar`], and its hit is the banner.
    pub bar: Option<(u32, [f32; 4])>,
    /// The root fills a Slot in an `inert` Box: its controls take no focus and no pointer.
    pub inert: bool,
    /// The host's banner action's place (target px): a `banner` Choice is drawn there, into [`Painted::bar`].
    pub banner: Option<[f32; 4]>,
    /// The nodes animating, by their keys: what each shows now.
    pub looks: &'a HashMap<Key, NodeAnim>,
    /// The control under the pointer (its id), and the tab title under it when it is a Tabs.
    pub hover: Option<(u32, Option<usize>)>,
    /// Whether the pointer was the last input.
    pub pointer: bool,
    /// Pointer in target pixels, for the banner whose cells can move under a still mouse.
    pub pointer_at: [f32; 2],
    /// The hovered field control and its active part, separate from hover outlines and styles.
    pub field_hover: Option<(u32, Option<FieldPart>)>,
    /// The Choice open as a dropdown in this root, its list drawn over everything: its id, its list's scroll (virtual
    /// px), the screen's size and the pointer (target px).
    pub popup: Option<PopupPaint>,
    /// A map root's map as placed this frame ([`crate::map`]); none for any other root (its `MapAnchor`s and
    /// `MapSide`s are then never drawn).
    pub map: Option<MapPaint<'a>>,
}

/// A map root's map as painting reads it: everything in target px.
#[derive(Debug, Clone, Copy)]
pub struct MapPaint<'a> {
    /// The map's visible area: what the root draws is cut to it.
    pub clip: [f32; 4],
    /// Each `MapAnchor` shown, by its id: its spot's point. One not here is hidden.
    pub anchors: &'a HashMap<u32, [f32; 2]>,
    /// The screen's size, for a `MapSide`'s room.
    pub screen: [f32; 2],
    /// The map is the pause map: its `MapSide`s show (none beside the minimap).
    pub sides: bool,
}

/// An open dropdown as painted: its Choice's id, its list's scroll (virtual px), the screen's size (target px) and its
/// cursor's row.
#[derive(Debug, Clone, Copy)]
pub struct PopupPaint {
    /// The Choice.
    pub id: u32,
    /// Its list's scroll, virtual px.
    pub scroll: f32,
    /// The room it may take, target px: left, top, right, bottom (`Core::popup_room`).
    pub room: [f32; 4],
    /// The cursor's row (the keys' and the pad's, or the one under the pointer).
    pub cursor: usize,
}

/// The launcher's sand: a Choice's chevrons, a dropdown's scrollbar.
fn sand(theme: &Theme) -> [f32; 4] {
    theme.color(Color::Token(ColorToken::Sand))
}

fn fade(c: [f32; 4], a: f32) -> [f32; 4] {
    [c[0] * a, c[1] * a, c[2] * a, c[3] * a]
}

/// The Insert menu's power button's red, sRGB: the same in every theme, so that the button stands out in each.
const POWER_RED: [u8; 3] = [0xe0, 0x40, 0x3a];

/// [`POWER_RED`] as the draw list takes it (linear, premultiplied, opaque).
fn power_red() -> [f32; 4] {
    crate::style::rgba8(POWER_RED[0], POWER_RED[1], POWER_RED[2], 255)
}

/// A `banner` Choice's word (its label: the power menu's "Exit"), virtual px, bold, before its icon.
const BANNER_WORD: f32 = 20.0;

/// An opaque colour `t` of the way to white (0: itself, 1: white).
fn mix_white(c: [f32; 4], t: f32) -> [f32; 4] {
    [c[0] + (1.0 - c[0]) * t, c[1] + (1.0 - c[1]) * t, c[2] + (1.0 - c[2]) * t, c[3]]
}

struct P<'a, 'b> {
    cx: &'b mut PaintCx<'a>,
    doc: &'b ModDoc,
    lay: &'b RootLayout,
    kids: Vec<Vec<usize>>,
    out: Painted,
    /// How many `inert` Boxes it is inside: their controls are drawn, and take no focus and no pointer.
    inert: u32,
    /// The open dropdown met while painting, drawn after everything else: its paint, its Choice's box and props.
    popups: Vec<(PopupPaint, [f32; 4], Arc<NodeProps>)>,
    /// A map root's clip, the map's (0: not a map root).
    map_clip: u32,
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> [f32; 4] {
    [x0, y0, x1, y1]
}

impl P<'_, '_> {
    /// Nothing shows in clip `clip` (a shut Section's rows).
    fn cut_away(&self, clip: u32) -> bool {
        clip != 0
            && self.out.list.clips.get(clip as usize).is_some_and(|c| c.rect[2] <= c.rect[0] || c.rect[3] <= c.rect[1])
    }

    /// `r` (target px), grown by `grow` above and below, lies wholly above or below clip `clip`'s rect.
    fn above_or_below_clip(&self, clip: u32, r: [f32; 4], grow: f32) -> bool {
        clip != 0
            && self
                .out
                .list
                .clips
                .get(clip as usize)
                .is_some_and(|c| r[3] + grow <= c.rect[1] || r[1] - grow >= c.rect[3])
    }

    /// A rounded rect: its fill, and its border (`border.0` the widths, left, top, right, bottom) inside its edge.
    fn shape(&mut self, r: [f32; 4], fill: [f32; 4], radii: [f32; 4], border: ([f32; 4], [f32; 4]), clip: u32) {
        if fill[3] <= 0.0 && (border.0.iter().all(|w| *w <= 0.0) || border.1[3] <= 0.0) || self.cut_away(clip) {
            return;
        }
        self.out.list.quad(
            Quad {
                rect: r,
                color: fill,
                border_color: border.1,
                border: border.0,
                radii,
                kind: quad::SHAPE,
                clip,
                ..Quad::default()
            },
            Texture::None,
        );
    }

    #[allow(clippy::too_many_arguments)] // (a label's text, box, font, colour and clip: the widgets' one way to draw a line)
    fn label(&mut self, s: &str, r: [f32; 4], size: f32, weight: f32, color: [f32; 4], align: TextAlign, clip: u32) {
        self.label_in(s, r, size, weight, color, align, clip, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn label_in(
        &mut self,
        s: &str,
        r: [f32; 4],
        size: f32,
        weight: f32,
        color: [f32; 4],
        align: TextAlign,
        clip: u32,
        strip: Option<[f32; 2]>,
    ) {
        if s.is_empty() || color[3] <= 0.0 || self.cut_away(clip) {
            return;
        }
        let st = TextStyle {
            size,
            weight,
            line_height: 1.2,
            align,
            wrap: false,
            max_lines: Some(1),
            ..TextStyle::default()
        };
        let scale = self.cx.scale;
        let mut l = text::layout(self.cx.fonts, s, &st, scale);
        let w = (r[2] - r[0]) / scale;
        l.break_lines(Some(w.max(0.0)));
        let (_, h) = l.size();
        let y = r[1] + ((r[3] - r[1]) - h * scale) * 0.5;
        let mut paint =
            |out: &mut DrawList| text::paint(&l, [r[0], y.round()], r[2] - r[0], color, clip, self.cx.atlas, out);
        if let Some([left, right]) = strip.filter(|[left, right]| r[0] < *left || r[2] > *right) {
            let mut glyphs = DrawList::default();
            paint(&mut glyphs);
            paint_edge_caption(&glyphs, left, right, &mut self.out.list);
        } else {
            paint(&mut self.out.list);
        }
    }

    /// A built-in icon by its name in `r` (target px; its shorter side, centred).
    fn icon(&mut self, name: &str, r: [f32; 4], color: [f32; 4], clip: u32) {
        if let Some(i) = crate::icons::icon(name) {
            crate::icons::paint(i, r, color, clip, &mut self.out.list);
        }
    }

    /// A `banner` Choice: its icon in the host's banner at `a`'s right end, its label as a word before it (the
    /// place's room for it, `menu_layout::Screen::action`), lit as a tab's title is (the focus's ring with the keys and
    /// the pad, a faint fill under the pointer or while its menu is open), its hit the word and the icon; its menu
    /// hangs under it. The power button stands out: red ([`POWER_RED`]) in every theme, on a faint red fill with a red
    /// edge round its word and icon, a soft red glow around them, each stronger while it is lit.
    fn banner_menu(&mut self, id: u32, a: [f32; 4], props: &Arc<NodeProps>) {
        let s = self.cx.scale;
        let theme = self.cx.theme;
        let col = |t: ColorToken| theme.color(Color::Token(t));
        std::mem::swap(&mut self.out.list, &mut self.out.bar);
        let open = self.cx.popup.is_some_and(|pp| pp.id == id);
        let focused = self.cx.focus.is_some_and(|(f, ring)| f == id && ring);
        let hovered = self.cx.pointer && self.cx.hover.is_some_and(|(h, _)| h == id);
        let lit = focused || hovered || open;
        let g = 2.0 * s;
        // (the icon's square at the place's right end; the word before it, as wide as it is, within the place)
        let side = a[3] - a[1];
        let icon_left = a[2] - side;
        let word = props.label.as_deref().filter(|w| !w.is_empty() && icon_left - a[0] > 1.0);
        let word_size = BANNER_WORD * theme.text_scale();
        let pad = 14.0 * s;
        let word_w = word.map_or(0.0, |w| {
            let st =
                TextStyle { size: word_size, weight: 700.0, wrap: false, max_lines: Some(1), ..TextStyle::default() };
            let mut l = text::layout(self.cx.fonts, w, &st, s);
            l.break_lines(None);
            l.size().0 * s
        });
        let left = if word.is_some() { (icon_left + 4.0 * s - word_w - pad).max(a[0]) } else { icon_left };
        let cell = rect(left + g, a[1] + g, a[2] - g, a[3] - g);
        let rr = [theme.size(crate::style::SizeToken::Radius) * s; 4];
        let power = props.icon.is_some() && props.icon.map(usize::from) == crate::icons::icon("power");
        let red = power_red();
        if power {
            // (its glow: the dropdown's analytic shadow, red, round the button with no offset; `blur` is its sigma, the
            //  glow reaching 3 sigma past the button)
            let (glow, blur, spread) = if lit { (0.42, 6.5, 1.0) } else { (0.26, 5.0, 0.5) };
            let r = rect(cell[0] - spread * s, cell[1] - spread * s, cell[2] + spread * s, cell[3] + spread * s);
            self.out.list.quad(
                Quad {
                    rect: r,
                    color: fade(red, glow),
                    radii: rr,
                    blur: blur * s,
                    kind: quad::SHADOW,
                    clip: 0,
                    ..Quad::default()
                },
                Texture::None,
            );
            let (fill, edge) = if lit { (0.3, 0.8) } else { (0.21, 0.55) };
            self.shape(cell, fade(red, fill), rr, ([1.5f32.max(s); 4], fade(red, edge)), 0);
        } else if open || hovered {
            self.shape(cell, col(ColorToken::Hover), rr, ([0.0; 4], [0.0; 4]), 0);
        }
        if focused {
            self.shape(cell, [0.0; 4], rr, ([2.0 * s; 4], col(ColorToken::Focus)), 0);
        }
        let k = 22.0 * s;
        let (cx, cy) = ((icon_left + a[2]) * 0.5, (a[1] + a[3]) * 0.5);
        // (the power icon: the red, lifted toward white while lit; another banner icon the theme's muted ink, bright lit)
        let ink = match (power, lit) {
            (true, false) => mix_white(red, 0.12),
            (true, true) => mix_white(red, 0.35),
            (false, true) => col(ColorToken::InkBright),
            (false, false) => col(ColorToken::Muted),
        };
        if let Some(i) = props.icon {
            crate::icons::paint(
                usize::from(i),
                rect(cx - k * 0.5, cy - k * 0.5, cx + k * 0.5, cy + k * 0.5),
                ink,
                0,
                &mut self.out.list,
            );
        }
        // (the word: the power button's lighter than its icon, to read on the red; another banner word the icon's ink)
        if let Some(w) = word {
            let word_ink = match (power, lit) {
                (true, false) => mix_white(red, 0.5),
                (true, true) => mix_white(red, 0.75),
                _ => ink,
            };
            self.label(
                w,
                rect(left + pad, a[1], icon_left + 4.0 * s, a[3]),
                word_size,
                700.0,
                word_ink,
                TextAlign::Start,
                0,
            );
        }
        std::mem::swap(&mut self.out.list, &mut self.out.bar);
        let hit = rect(left, a[1], a[2], a[3]);
        self.out.hits.push(Hit {
            serial: self.doc.serial,
            id,
            kind: Kind::Choice,
            rect: hit,
            scale: s,
            inside: hit,
            visible: hit,
            props: Arc::clone(props),
            scrollers: Arc::default(),
            span: None,
            thumb: None,
            rtl: false,
        });
        if let Some(pp) = self.cx.popup.filter(|pp| pp.id == id) {
            self.popups.push((pp, a, Arc::clone(props)));
        }
    }

    /// The open dropdown over everything (unclipped), the launcher's: its options in a raised list under its Choice
    /// (`at`, target px), the one chosen filled with the focus's colour and checked, the cursor's lit with the shared
    /// highlight (strong for the keys and the pad, faint under the pointer), scrolled when long, its scrollbar then.
    fn popup(&mut self, pp: PopupPaint, at: [f32; 4], props: &NodeProps) {
        // (its Choice's theme: the built-in one in a `builtinTheme` Box)
        let builtin = self.lay.index.get(&pp.id).and_then(|i| self.lay.nodes.get(*i)).is_some_and(|n| n.builtin);
        let theme = if builtin { Theme::builtin() } else { self.cx.theme };
        let s = self.cx.scale;
        let col = |t: ColorToken| theme.color(Color::Token(t));
        let n = props.options.len();
        let (r, row) = crate::widgets::popup_place(at, props, pp.room, s);
        let radius = theme.size(crate::style::SizeToken::Radius) * s;
        // (its shadow under it, analytic and dithered: no banding; then the list, a fine edge on it)
        self.out.list.quad(
            Quad {
                rect: rect(r[0], r[1] + 4.0 * s, r[2], r[3] + 4.0 * s),
                color: col(ColorToken::Shade),
                radii: [radius; 4],
                blur: 9.0 * s,
                kind: quad::SHADOW,
                clip: 0,
                ..Quad::default()
            },
            Texture::None,
        );
        self.shape(r, col(ColorToken::SurfaceRaised), [radius; 4], ([1.0f32.max(s); 4], col(ColorToken::Border)), 0);
        let cut = self.out.list.clip(0, r, [radius; 4]);
        let scroll = pp.scroll * s;
        #[allow(clippy::cast_possible_truncation)]
        let at_value = usize::try_from(props.value as i64).ok();
        let none = ([0.0; 4], [0.0; 4]);
        let edge = fade(col(ColorToken::Focus), if self.cx.pointer { 0.45 } else { 1.0 });
        let pad = 14.0 * s;
        for (i, o) in props.options.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let y = r[1] + i as f32 * row - scroll;
            if y + row < r[1] || y > r[3] {
                continue;
            }
            let cell = rect(r[0], y, r[2], y + row);
            let chosen = at_value == Some(i);
            // (a line between two rows, none beside the chosen one)
            if i > 0 && !chosen && at_value != Some(i - 1) {
                self.shape(
                    rect(cell[0], y - 0.5 * s, cell[2], y + 0.5 * s),
                    col(ColorToken::Border),
                    [0.0; 4],
                    none,
                    cut,
                );
            }
            // (its fill and highlight follow its place in the list: the popup's corners where it meets them, square
            //  elsewhere)
            let corners = corners_in(cell, r, radius);
            if chosen {
                self.shape(cell, col(ColorToken::Focus), corners, none, cut);
            } else if pp.cursor == i {
                self.shape(cell, crate::style::rgba8(59, 44, 32, 255), corners, none, cut);
            }
            if pp.cursor == i {
                self.shape(cell, [0.0; 4], corners, ([2.0 * s; 4], edge), cut);
            }
            let mark = row * 0.4;
            let text = rect(cell[0] + pad, cell[1], cell[2] - pad - mark - pad * 0.5, cell[3]);
            let ink = col(if chosen { ColorToken::AccentInk } else { ColorToken::Ink });
            let o = o.to_string();
            self.label(
                &o,
                text,
                24.0 * theme.text_scale(),
                if chosen { 700.0 } else { 400.0 },
                ink,
                TextAlign::Start,
                cut,
            );
            if chosen {
                let m = rect(cell[2] - pad - mark, cell[1], cell[2] - pad, cell[3]);
                self.icon("check", m, col(ColorToken::AccentInk), cut);
            }
        }
        // (its scrollbar, every Scroll's (scrollbar_thumb): with the pointer, dragged as theirs are)
        #[allow(clippy::cast_precision_loss)]
        let all = n as f32 * row / s;
        if self.cx.pointer
            && let Some(t) = scrollbar_thumb(r, (r[3] - r[1]) / s, all, pp.scroll, s)
        {
            self.shape(t, fade(sand(theme), 0.5), [(t[2] - t[0]) * 0.5; 4], none, cut);
        }
    }

    /// How far down the reorder under way shows node `id`, virtual px, when it is one of its items.
    fn held_shift(&self, id: u32) -> Option<f32> {
        let r = self.cx.widgets.reorder.as_ref().filter(|r| r.list.0 == self.doc.serial)?;
        r.items.iter().position(|i| *i == id).and_then(|i| r.shift.get(i).copied())
    }

    /// A `MapAnchor` or a `MapSide` where the map places it this frame: the room it is cut to (target px), and how far
    /// it moves from where it was laid out (virtual px); none when it is hidden (an anchor whose spot is not on the map
    /// shown, a side beside the minimap, either outside a map root).
    fn map_place(&self, n: &Laid, shift: [f32; 2]) -> Option<([f32; 4], [f32; 2])> {
        let m = self.cx.map.as_ref()?;
        let (s, o, v) = (self.cx.scale, self.cx.origin, n.rect);
        let laid = {
            let x0 = o[0] + (v[0] - shift[0]) * s;
            let y0 = o[1] + (v[1] - shift[1]) * s;
            [x0, y0, x0 + v[2] * s, y0 + v[3] * s]
        };
        let mp = &n.props.map;
        let (room, by) = match n.kind {
            Kind::MapAnchor => {
                let at = m.anchors.get(&n.id)?;
                (m.clip, crate::map::anchor_shift(*at, laid, [mp.offset[0] * s, mp.offset[1] * s]))
            }
            Kind::MapSide if m.sides => {
                let gap = mp.gap.unwrap_or(24.0) * s;
                let room = crate::map::side_room(m.clip, m.screen, gap);
                (room, crate::map::side_shift(room, laid, mp.side))
            }
            _ => return None,
        };
        let s = s.max(1e-6);
        Some((room, [by[0] / s, by[1] / s]))
    }

    fn transform(&self, n: &Laid, shift: [f32; 2], look: Option<Look>) -> Option<Transform> {
        let vis = &n.computed.visual;
        let (mut tr, sc) = look.map_or((vis.translate, vis.scale), |l| (l.translate(), l.scale()));
        // (an item of a reorderable list held or making way: moved down by the hold's offset, its hits with it)
        tr[1] += self.held_shift(n.id).unwrap_or(0.0);
        // (a map's anchor on its spot, a side beside the map: moved there, its hits with it)
        if matches!(n.kind, Kind::MapAnchor | Kind::MapSide)
            && let Some((_, by)) = self.map_place(n, shift)
        {
            tr[0] += by[0];
            tr[1] += by[1];
        }
        if tr == [0.0, 0.0] && (sc - 1.0).abs() < 1e-6 {
            return None;
        }
        let (s, o, v) = (self.cx.scale, self.cx.origin, n.rect);
        let about = [o[0] + (v[0] - shift[0] + v[2] * 0.5) * s, o[1] + (v[1] - shift[1] + v[3] * 0.5) * s];
        Some(Transform { about, scale: sc, translate: [tr[0] * s, tr[1] * s], alpha: 1.0 })
    }

    // A part writes into its owner's existing hit. Only transforms on the owner and above move that hit later.
    fn slider_bounds(&self, mut i: usize, mut shift: [f32; 2], mut bounds: [f32; 4]) -> Option<(u32, [f32; 4])> {
        while let Some(node) = self.lay.nodes.get(i) {
            if node.kind == Kind::Slider {
                return Some((node.id, bounds));
            }
            let look = self.cx.looks.get(&(self.doc.serial, node.id)).map(|a| a.out);
            if let Some(t) = self.transform(node, shift, look) {
                bounds = t.rect(bounds);
            }
            i = node.parent;
            // A scroller moves its children, but its own scale centre stays in the parent viewport.
            if let Some(parent) = self.lay.nodes.get(i)
                && matches!(parent.kind, Kind::Scroll | Kind::List)
                && let Some(off) = self.cx.widgets.scroll.get(&(self.doc.serial, parent.id))
            {
                shift[0] -= off[0];
                shift[1] -= off[1];
            }
        }
        None
    }

    /// A node and its children, moved and scaled as its `translate` and `scale` say (an animation's now, if it
    /// animates).
    fn node(&mut self, i: usize, shift: [f32; 2], alpha: f32, clip: u32, scrollers: &Scrollers) {
        let Some(n) = self.lay.nodes.get(i) else { return };
        // (a map's anchor or side: hidden off the map, else cut to the map (an anchor) or to the room beside it (a side,
        //  whatever it is inside), not to its parent's clip)
        let clip = if matches!(n.kind, Kind::MapAnchor | Kind::MapSide) {
            let Some((room, _)) = self.map_place(n, shift) else { return };
            if n.kind == Kind::MapAnchor { self.map_clip } else { self.out.list.clip(0, room, [0.0; 4]) }
        } else {
            clip
        };
        let look = self.cx.looks.get(&(self.doc.serial, n.id)).map(|a| a.out);
        let t = self.transform(n, shift, look);
        if matches!(n.kind, Kind::MapAnchor | Kind::MapSide) {
            let (s, o, v) = (self.cx.scale, self.cx.origin, n.rect);
            let (x0, y0) = (o[0] + (v[0] - shift[0]) * s, o[1] + (v[1] - shift[1]) * s);
            let laid = [x0, y0, x0 + v[2] * s, y0 + v[3] * s];
            self.out.map_boxes.push((n.id, t.as_ref().map_or(laid, |t| t.rect(laid))));
        }
        let Some(t) = t else {
            self.body(i, shift, alpha, clip, scrollers, look);
            return;
        };
        self.out.list.seal();
        let (marks, hits, slots) = (self.out.list.marks(), self.out.hits.len(), self.out.slots.len());
        // (drawn unclipped, then moved, then cut to the clip it is in: its own clips cut after the move, not before)
        self.body(i, shift, alpha, 0, scrollers, look);
        self.out.list.transform_since_in(marks, &t, clip);
        for h in self.out.hits.iter_mut().skip(hits) {
            h.rect = t.rect(h.rect);
            h.inside = t.rect(h.inside);
            h.scale *= t.scale;
            if let Some([left, right]) = h.span {
                let moved = t.rect([left, 0.0, right, 0.0]);
                h.span = Some([moved[0], moved[2]]);
            }
            h.thumb = h.thumb.map(|r| t.rect(r));
            h.visible = t.rect(h.visible);
            if let Some(c) = self.out.list.clips.get(clip as usize)
                && clip != 0
            {
                h.visible = crate::draw::intersect(h.visible, c.rect);
            }
        }
        // (the root Window's title bar, where a click on it is tested: moved with it)
        if i == 0 {
            self.out.title_bar = self.out.title_bar.map(|b| t.rect(b));
        }
        // (its slots' visible parts moved too, and cut to the clip it is in, as its hits')
        let cut = self.out.list.clips.get(clip as usize).filter(|_| clip != 0).map(|c| c.rect);
        for sl in self.out.slots.iter_mut().skip(slots) {
            sl.2 = t.rect(sl.2);
            if let Some(c) = cut {
                sl.2 = crate::draw::intersect(sl.2, c);
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn body(&mut self, i: usize, shift: [f32; 2], alpha: f32, clip: u32, scrollers: &Scrollers, look: Option<Look>) {
        let Some(n) = self.lay.nodes.get(i).cloned() else { return };
        let Laid { id, kind, rect: v, content, computed: c, inh, props, border, padding, builtin, hidden, .. } = n;
        let value = |p: usize, own: [f32; 4]| look.map_or(own, |l| l.0[p]);
        if c.layout.display == taffy::style::Display::None {
            return;
        }
        let s = self.cx.scale;
        let o = self.cx.origin;
        let x0 = o[0] + (v[0] - shift[0]) * s;
        let y0 = o[1] + (v[1] - shift[1]) * s;
        let r = rect(x0, y0, x0 + v[2] * s, y0 + v[3] * s);
        if kind == Kind::Choice
            && props.banner
            && let Some(a) = self.cx.banner
        {
            self.banner_menu(id, a, &props);
            return;
        }
        let a = alpha * look.map_or(c.visual.opacity, |l| l.opacity());
        if a <= 0.0 {
            return;
        }
        let rtl = inh.direction == Direction::Rtl;
        let radii = c.visual.radius.map(|x| x * s);
        let theme = if builtin { Theme::builtin() } else { self.cx.theme };
        let key: Key = (self.doc.serial, id);
        // (a Slot that is a panel its Tabs does not show has no place, so no size to tell)
        if props.want & want::LAYOUT != 0 && !(hidden && kind == Kind::Slot) {
            self.out.sizes.push((id, [v[2], v[3]]));
        }
        // Use the actual track and thumb geometry, including while the thumb is being dragged.
        let slider_part = match props.part {
            Some(crate::ops::Part::Track) => Some(FieldPart::Track),
            Some(crate::ops::Part::Thumb) => Some(FieldPart::Thumb),
            _ => None,
        };
        if let Some(part) = slider_part
            && let Some((owner, bounds)) = self.slider_bounds(i, shift, r)
            && let Some(h) = self.out.hits.iter_mut().rev().find(|h| h.id == owner)
        {
            let pad = if part == FieldPart::Track {
                h.span = Some([bounds[0], bounds[2]]);
                11.0 * s
            } else {
                h.thumb = Some(bounds);
                7.0 * s
            };
            if self.cx.pointer && !h.props.disabled && self.cx.field_hover == Some((h.id, Some(part))) {
                let halo = rect(r[0] - pad, r[1] - pad, r[2] + pad, r[3] + pad);
                let radius = (halo[3] - halo[1]) * 0.5;
                let fill = fade(theme.color(Color::Token(ColorToken::Hover)), a);
                self.shape(halo, fill, [radius; 4], ([0.0; 4], [0.0; 4]), clip);
            }
        }
        if let Some(p) = props.page.as_ref().filter(|_| !hidden) {
            let scroll = if kind == Kind::Scroll { Some(key) } else { scrollers.first().copied() };
            self.out.pages.push((Arc::clone(p), scroll));
        }
        // (its shadow, then its fill and border)
        if let Some((sh, col)) = c.visual.shadow {
            let dx = sh.x * s;
            let sp = sh.spread * s;
            self.out.list.quad(
                Quad {
                    rect: rect(r[0] + dx - sp, r[1] + sh.y * s - sp, r[2] + dx + sp, r[3] + sh.y * s + sp),
                    // (cut out under the box, as CSS's is: a partly clear card shows the game through it, not its shadow)
                    uv: r,
                    color: fade(col, a),
                    radii,
                    blur: sh.blur * 0.5 * s,
                    kind: quad::SHADOW,
                    clip,
                    ..Quad::default()
                },
                Texture::None,
            );
        }
        // (its border's widths, taffy's left, right, top, bottom, as the quad's left, top, right, bottom)
        let bw = [border[0] * s, border[2] * s, border[1] * s, border[3] * s];
        let (fill, edge) =
            (value(prop::BACKGROUND, c.visual.background), value(prop::BORDER_COLOR, c.visual.border_color));
        if let Some((g, centre)) = c.visual.gradient {
            // (its fill is the gradient's outer colour: one quad, then the border alone)
            let reach = (g.radius * s).max(1.0);
            self.out.list.quad(
                Quad {
                    rect: r,
                    uv: [r[0] + (r[2] - r[0]) * g.x, r[1] + (r[3] - r[1]) * g.y, reach, reach],
                    color: fade(fill, a),
                    border_color: fade(centre, a),
                    radii,
                    kind: quad::GRADIENT,
                    clip,
                    ..Quad::default()
                },
                Texture::None,
            );
            self.shape(r, [0.0; 4], radii, (bw, fade(edge, a)), clip);
        } else {
            self.shape(r, fade(fill, a), radii, (bw, fade(edge, a)), clip);
        }
        let ink = fade(value(prop::COLOR, inh.color), a);
        let accent = fade(c.visual.accent, a);
        let inside = rect(r[0] + bw[0], r[1] + bw[1], r[2] - bw[2], r[3] - bw[3]);
        // (the focus shows as `:focus-visible` does: in the keys' and the pad's mode, never after a click (a pointer's
        //  focus is its hover's look); a TextInput's always, as it is typed into)
        //  In the keys' and the pad's mode the focus's target is its row when it has one (`focusRow`): the row lit whole,
        //  label and control; a field suppresses the pointer highlight)
        let row_lit = self.cx.focus_row == Some(id) && self.cx.focus.is_some_and(|(_, ring)| ring);
        let focused = self.cx.focus.is_some_and(|(f, ring)| {
            f == id && (ring && (self.cx.focus_row.is_none() || self.cx.row_multi) || kind == Kind::TextInput && !ring)
        }) || row_lit;
        // (a Section's title, and a control that is its own row (`focusRow` on it: a checkbox's whole row), show the
        //  pointer by their fill alone: their outline is the keys' and the pad's)
        let hovered = self.cx.pointer
            && self.cx.hover.is_some_and(|(h, _)| h == id)
            && !props.disabled
            && !is_section_title(&props)
            && !is_search(&props)
            && kind != Kind::Slider
            && !matches!(self.cx.field_hover, Some((h, Some(_))) if h == id)
            && !props.focus_row;
        // (one highlight for the focus and the pointer, on the control's own box: the focus's colour, strong with the
        //  focus, faint under the pointer; the focus wins where they meet)
        let highlight = fade(theme.color(Color::Token(ColorToken::Focus)), a * if focused { 1.0 } else { 0.45 });
        let col = |t: ColorToken| fade(theme.color(Color::Token(t)), a);
        // (a reorderable list's drag handle is a hit too: the pointer takes it)
        let handle = props.part == Some(crate::ops::Part::Handle);
        if self.inert == 0 && (kind.focusable() || matches!(kind, Kind::Scroll | Kind::List | Kind::Canvas) || handle) {
            let mut visible = r;
            // A clipping container can hide a hit even when it isn't a scroller.
            if clip != 0
                && let Some(c) = self.out.list.clips.get(clip as usize)
            {
                visible = crate::draw::intersect(visible, c.rect);
            }
            for sid in scrollers.iter() {
                if let Some(h) = self.out.hits.iter().find(|h| (h.serial, h.id) == *sid) {
                    visible = crate::draw::intersect(visible, h.visible);
                }
            }
            self.out.hits.push(Hit {
                serial: self.doc.serial,
                id,
                kind,
                rect: r,
                scale: s,
                inside,
                visible,
                props: Arc::clone(&props),
                scrollers: Arc::clone(scrollers),
                span: None,
                thumb: None,
                rtl,
            });
        }
        // (the hosted page's top Tabs: their titles in the banner's room, the group's span their hit)
        let bar_cells = self.cx.bar.filter(|b| kind == Kind::Tabs && b.0 == id).map(|b| {
            let sel = usize::try_from(self.cx.widgets.tab_of(key, &props)).unwrap_or(0);
            let scale = self.cx.theme.text_scale();
            let mut widths = tab_text_widths(self.cx.fonts, &props.options, s, scale);
            let room = bar_room(b.1, s, &widths);
            pad_tabs(&mut widths, room, s);
            let order = self.doc.nodes.get(&id).map(|node| node.children.clone()).unwrap_or_default();
            let mut banner = BannerTabs {
                key,
                bounds: b.1,
                room,
                selected: sel,
                order,
                rtl,
                sizes: [s, scale],
                ..BannerTabs::default()
            };
            banner.fit(widths, self.cx.widgets.banner.as_ref());
            let cells = banner.cells.clone();
            self.out.banner = Some(banner);
            let x0 = cells.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min).max(room[0]);
            let x1 = cells.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max).min(room[1]);
            (cells, rect(x0, b.1[1], x1.max(x0), b.1[3]))
        });
        let bar = bar_cells.as_ref().map(|c| c.1);
        if let (Some(b), Some(h)) = (bar, self.out.hits.last_mut().filter(|h| h.id == id)) {
            (h.rect, h.visible) = (b, b);
        } else if kind == Kind::Tabs
            && let Some(h) = self.out.hits.last_mut().filter(|h| h.id == id)
        {
            // (a Tabs is its strip of titles, not its panel: the focus and the pointer stop on the titles alone)
            let strip = rect(inside[0], inside[1], inside[2], (inside[1] + TAB_STRIP * s).min(inside[3]));
            h.visible = crate::draw::intersect(h.visible, strip);
            h.rect = strip;
        }
        match kind {
            Kind::Text => {
                let entry = self.cx.texts.get(&(self.doc.serial, id));
                let padx = padding[0] * s;
                let pady = padding[2] * s;
                // (its lines, from where they are drawn as tall as they are laid out (past its box when it is too short
                //  for them), wholly above or below its clip's view, an em of a glyph's overhang allowed: not a glyph
                //  of it looked up. Across, a line that does not wrap may run past its box: not culled that way)
                let top = (inside[1] + pady).round();
                let lines = [r[0], top, r[2], top + entry.map_or(0.0, |e| e.layout.size().1) * s];
                let away = self.cut_away(clip) || self.above_or_below_clip(clip, lines, inh.font_size * s);
                if let Some(e) = entry.filter(|_| !away) {
                    text::paint(
                        &e.layout,
                        [inside[0] + padx, top],
                        inside[2] - inside[0] - (padding[0] + padding[1]) * s,
                        ink,
                        clip,
                        self.cx.atlas,
                        &mut self.out.list,
                    );
                }
            }
            Kind::Image | Kind::Icon if kind == Kind::Image || props.src.is_some() => {
                // (an Icon of an item: the game's picture of it, in the icon's square)
                let img = props.src.as_ref().and_then(|src| self.doc.images.get(src));
                let fit = if kind == Kind::Icon { Fit::Contain } else { props.fit };
                let tint = props.tint.map_or([a, a, a, a], |t| fade(theme.color(t), a));
                match img {
                    Some(im) if im.width > 0 && im.height > 0 => {
                        #[allow(clippy::cast_precision_loss)]
                        let (iw, ih) = (im.width as f32, im.height as f32);
                        let (bw, bh) = (r[2] - r[0], r[3] - r[1]);
                        let (dw, dh) = match fit {
                            Fit::Fill => (bw, bh),
                            Fit::None => (iw * s, ih * s),
                            Fit::Contain | Fit::Cover => {
                                let k =
                                    if fit == Fit::Contain { (bw / iw).min(bh / ih) } else { (bw / iw).max(bh / ih) };
                                (iw * k, ih * k)
                            }
                        };
                        let dx = r[0] + (bw - dw) * 0.5;
                        let dy = r[1] + (bh - dh) * 0.5;
                        let cut = self.out.list.clip(clip, r, radii);
                        self.out.list.quad(
                            Quad {
                                rect: rect(dx, dy, dx + dw, dy + dh),
                                uv: [0.0, 0.0, 1.0, 1.0],
                                color: tint,
                                radii,
                                kind: quad::IMAGE,
                                clip: cut,
                                ..Quad::default()
                            },
                            Texture::Image(im.id),
                        );
                    }
                    // (its place while it loads, or when it cannot be read; an item's icon an empty place)
                    _ if kind == Kind::Icon => {}
                    _ => self.shape(r, col(ColorToken::SurfaceSunken), radii, ([0.0; 4], [0.0; 4]), clip),
                }
            }
            // (a panel its Tabs does not show: no place, as in a Box that is not shown)
            Kind::Slot if hidden => {}
            Kind::Slot => {
                let mut visible = r;
                for sk in scrollers.iter() {
                    if let Some(h) = self.out.hits.iter().find(|h| (h.serial, h.id) == *sk) {
                        visible = crate::draw::intersect(visible, h.visible);
                    }
                }
                if let Some(c) = self.out.list.clips.get(clip as usize)
                    && clip != 0
                {
                    visible = crate::draw::intersect(visible, c.rect);
                }
                self.out.slots.push((id, r, visible, Arc::clone(scrollers), self.inert > 0));
            }
            Kind::Icon => {
                if let Some(ix) = props.icon {
                    let ink = props.tint.map_or(ink, |t| fade(theme.color(t), a));
                    let first = self.out.list.vertices.len();
                    let mut icon = usize::from(ix);
                    // RTL reverses the Choice's arrow cells. Keep both chevrons pointing outwards.
                    if rtl && self.lay.nodes.get(n.parent).is_some_and(|p| p.props.part == Some(crate::ops::Part::Step))
                    {
                        icon = match crate::icons::NAMES.get(icon) {
                            Some(&"chevron-left") => crate::icons::icon("chevron-right").unwrap_or(icon),
                            Some(&"chevron-right") => crate::icons::icon("chevron-left").unwrap_or(icon),
                            _ => icon,
                        };
                    }
                    crate::icons::paint(icon, r, ink, clip, &mut self.out.list);
                    let turn = look.map_or(c.visual.rotate, |l| l.rotate());
                    if turn != 0.0 {
                        let (sin, cos) = turn.to_radians().sin_cos();
                        let (mx, my) = ((r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5);
                        for v in self.out.list.vertices.iter_mut().skip(first) {
                            let (x, y) = (v.pos[0] - mx, v.pos[1] - my);
                            v.pos = [mx + x * cos - y * sin, my + x * sin + y * cos];
                        }
                    }
                }
            }
            Kind::Choice => {
                // (its look is its children's (the kit's Choice): the engine adds its dropdown, over everything)
                if let Some(pp) = self.cx.popup.filter(|pp| pp.id == id) {
                    self.popups.push((pp, r, Arc::clone(&props)));
                }
            }
            Kind::TextInput => {
                // (its well is its style's (the kit's TextInput); the engine draws its text, its caret and its selection)
                let cut = self.out.list.clip(clip, inside, radii);
                let pad = 12.0 * s;
                let tr = rect(inside[0] + pad, inside[1], inside[2] - pad, inside[3]);
                let editing = matches!(&self.cx.editor, Some((e, _)) if *e == id);
                if editing {
                    let caret = if self.cx.caret_on { Some(accent) } else { None };
                    let sel = fade(theme.color(Color::Token(ColorToken::Selected)), 0.45 * a);
                    let top = tr[1] + ((tr[3] - tr[1]) - inh.font_size * 1.3 * s).max(0.0) * 0.5;
                    if let Some((_, ed)) = self.cx.editor.as_mut() {
                        ed.paint(
                            [tr[0], top.round()],
                            tr[2] - tr[0],
                            ink,
                            caret,
                            sel,
                            cut,
                            self.cx.atlas,
                            &mut self.out.list,
                        );
                    }
                } else {
                    let value = props.text.as_deref().unwrap_or("");
                    let (t, c2) = if value.is_empty() {
                        (props.placeholder.as_deref().unwrap_or(""), col(ColorToken::Muted))
                    } else {
                        (value, ink)
                    };
                    let t = t.to_string();
                    // (editing, the caret's line starts at the start; at rest, centred as a Choice's value, unless its
                    //  own style's textAlign says otherwise)
                    let align = match c.text.align {
                        Some(Alignment::Start | Alignment::Left) => TextAlign::Start,
                        Some(Alignment::End | Alignment::Right) => TextAlign::End,
                        _ => TextAlign::Center,
                    };
                    self.label(&t, tr, inh.font_size, inh.font_weight, c2, align, cut);
                }
            }
            Kind::ButtonPrompt => {
                let game = props.game_icon.then_some(self.cx.prompt_icons).flatten().and_then(|icons| {
                    let shown =
                        game_icons(props.action, props.key_name.as_deref(), self.cx.tab_keys, self.cx.glyphs, icons)?;
                    Some((&icons.font, game_icon_row(&icons.font, shown)?))
                });
                // (its style's cap when it gives a fill (drawn above with its box), its text in its ink at its size; else a
                //  light cap of its own: a sunken fill and a fine edge; none under the game's own icons)
                let size = if fill[3] > 0.0 || game.is_some() {
                    inh.font_size
                } else {
                    let cap = col(ColorToken::SurfaceSunken);
                    let edge = col(ColorToken::Border);
                    self.shape(r, cap, [(r[3] - r[1]) * 0.25; 4], ([1.0f32.max(s); 4], edge), clip);
                    inh.font_size * 0.8
                };
                if let Some((font, ((first, second), width))) = game {
                    // (their ink as tall as the prompt, or less where its width is too narrow for them)
                    let h = (r[3] - r[1]).min((r[2] - r[0]) / width);
                    let left = (r[0] + r[2] - width * h) * 0.5;
                    let middle = (r[1] + r[3]) * 0.5;
                    for icon in std::iter::once(first).chain(second) {
                        let pen = [left + icon.x * h, middle + icon.baseline * h];
                        // (the atlas keeps no glyph over GLYPH_MAX a side: a larger icon is drawn from a smaller one,
                        //  its quad scaled up about the pen before the list culls it by its clip)
                        let fit = (GAME_ICON_RASTER / (h * icon.wide.max(1.0))).min(1.0);
                        let size = icon.em * h * fit;
                        let drawn = text::glyph_quad_of(self.cx.atlas, font, &[], false, size, icon.id, pen, ink, clip);
                        if let Some((mut q, page)) = drawn {
                            let [x0, y0, x1, y1] = q.rect;
                            let grow = |v: f32, p: f32| p + (v - p) / fit;
                            q.rect = [grow(x0, pen[0]), grow(y0, pen[1]), grow(x1, pen[0]), grow(y1, pen[1])];
                            self.out.list.quad(q, page);
                        }
                    }
                } else if let Some(button) = playstation_button(props.action, self.cx.glyphs) {
                    let side = (size * 1.3 * s).min(r[2] - r[0]).min(r[3] - r[1]);
                    let x = (r[0] + r[2] - side) * 0.5;
                    let y = (r[1] + r[3] - side) * 0.5;
                    crate::icons::paint_playstation(
                        button,
                        rect(x, y, x + side, y + side),
                        ink,
                        clip,
                        &mut self.out.list,
                    );
                } else {
                    let text = prompt_text(props.action, props.key_name.as_deref(), self.cx.tab_keys, self.cx.glyphs);
                    self.label(text, r, size, 700.0, ink, TextAlign::Center, clip);
                }
            }
            Kind::Canvas => {
                if let Some(d) = self.doc.nodes.get(&id).and_then(|n| n.draw.clone()) {
                    let cut = self.out.list.clip(clip, r, radii);
                    let images = &self.doc.images;
                    let image = |src: &str| images.get(src).map(|i| (i.id, i.width, i.height));
                    self.cx.canvases.paint(
                        &d,
                        [r[0], r[1]],
                        s,
                        cut,
                        ink,
                        theme,
                        self.cx.fonts,
                        self.cx.atlas,
                        &image,
                        &mut self.out.list,
                    );
                }
            }
            // (a window with `titleBar={false}` has none: its contents from its top)
            Kind::Window if props.no_title_bar => {}
            Kind::Window => {
                let bar = rect(r[0], r[1], r[2], r[1] + TITLE_BAR * s);
                if i == 0 {
                    self.out.title_bar = Some(bar);
                }
                let top_radii = [radii[0], radii[1], 0.0, 0.0];
                self.shape(bar, col(ColorToken::SurfaceRaised), top_radii, ([0.0; 4], [0.0; 4]), clip);
                let pad = 18.0 * s;
                let title =
                    self.cx.title.clone().or_else(|| props.title.as_deref().map(str::to_string)).unwrap_or_default();
                let side = bar[3] - bar[1];
                // (the pop-out box is the root window's: a Window inside it has none)
                let popout = if i == 0 { self.cx.popout } else { 0 };
                let boxes = if popout == 0 { 1.0 } else { 2.0 };
                let tb = rect(bar[0] + pad, bar[1], bar[2] - side * boxes - pad, bar[3]);
                self.label(
                    &title,
                    tb,
                    27.0 * theme.text_scale(),
                    700.0,
                    col(ColorToken::InkBright),
                    TextAlign::Start,
                    clip,
                );
                // (its close box, and left of it its pop-out box or pop-in box: two icons of one size and weight, each a
                //  third of the bar high, in the middle of its square)
                let m = side / 3.0;
                let close = rect(bar[2] - side + m, bar[1] + m, bar[2] - m, bar[3] - m);
                crate::icons::paint(crate::icons::CLOSE, close, col(ColorToken::Muted), clip, &mut self.out.list);
                if popout != 0 {
                    let icon = if popout == 2 { crate::icons::POP_IN } else { crate::icons::POP_OUT };
                    let r = rect(bar[2] - side * 2.0 + m, bar[1] + m, bar[2] - side - m, bar[3] - m);
                    crate::icons::paint(icon, r, col(ColorToken::Muted), clip, &mut self.out.list);
                }
            }
            Kind::Tabs => {
                let tab = self.cx.widgets.tab_of(key, &props);
                // (the hosted page's top Tabs: its titles across the host's banner, in a list of their own, unclipped)
                let (inside, strip, clip) = match bar {
                    Some(b) => (b, b[3] - b[1], 0),
                    None => (inside, TAB_STRIP * s, clip),
                };
                if let Some(b) = bar {
                    std::mem::swap(&mut self.out.list, &mut self.out.bar);
                    // (the tab keys' caps either side, as the menu's own banner shows them)
                    let (caps, _) = tab_keys(self.cx.glyphs, self.cx.tab_keys);
                    // (a one-letter cap square, a longer one wider)
                    let ch = 32.0 * s;
                    let (cw, room) = (if caps[0].chars().count() == 1 { ch } else { 44.0 * s }, 16.0 * s);
                    let my = (b[1] + b[3]) * 0.5;
                    for (i, cap) in caps.into_iter().enumerate().filter(|_| b[2] > b[0]) {
                        let x = if i == 0 { b[0] - room - cw } else { b[2] + room };
                        let r = rect(x, my - ch * 0.5, x + cw, my + ch * 0.5);
                        self.shape(
                            r,
                            col(ColorToken::SurfaceSunken),
                            [6.0 * s; 4],
                            ([1.0f32.max(s); 4], col(ColorToken::Border)),
                            0,
                        );
                        self.label(cap, r, 18.0, 700.0, ink, TextAlign::Center, 0);
                    }
                }
                let sel = usize::try_from(tab).unwrap_or(0);
                let cells = match bar_cells {
                    Some((c, _)) => c,
                    None => {
                        let prev = self.cx.widgets.tab_off.get(&key).copied().unwrap_or(0.0);
                        let span = tab_span(&props, [inside[0], inside[2]], s, self.cx.glyphs);
                        let (cells, off) = tab_cells(
                            self.cx.fonts,
                            &props.options,
                            sel,
                            span,
                            s,
                            if props.titles_end { 1.0 } else { 0.0 },
                            rtl,
                            prev,
                            theme.text_scale(),
                        );
                        self.out.tab_offs.push((id, off));
                        cells
                    }
                };
                // (a window's Tabs with `prompts`: the tab keys' caps either side of its titles, as the banner's)
                let span = if bar.is_none() {
                    tab_span(&props, [inside[0], inside[2]], s, self.cx.glyphs)
                } else {
                    [inside[0], inside[2]]
                };
                if bar.is_none() && props.prompts && !cells.is_empty() {
                    let x0 = cells.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min).max(span[0]);
                    let x1 = cells.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max).min(span[1]);
                    let (caps, _) = tab_keys(self.cx.glyphs, self.cx.tab_keys);
                    let h = TAB_CAP_H * s;
                    let w = tab_cap_width(self.cx.glyphs) * s;
                    let my = inside[1] + strip * 0.5;
                    for (i, cap) in caps.into_iter().enumerate() {
                        let x = if i == 0 { x0 - TAB_CAP_GAP * s - w } else { x1 + TAB_CAP_GAP * s };
                        let r = rect(x, my - h * 0.5, x + w, my + h * 0.5);
                        self.shape(
                            r,
                            col(ColorToken::SurfaceSunken),
                            [6.0 * s; 4],
                            ([1.0f32.max(s); 4], col(ColorToken::Border)),
                            clip,
                        );
                        self.label(cap, r, 16.0, 700.0, ink, TextAlign::Center, clip);
                    }
                }
                // (cut to their strip: a group wider than it scrolls, the selected title in view)
                let clip = self.out.list.clip(clip, rect(span[0], inside[1], span[1], inside[1] + strip), [0.0; 4]);
                let rr = [theme.size(crate::style::SizeToken::RadiusTab) * s; 4];
                // A wheel turn can move the titles under a still pointer during this paint.
                let hovered =
                    self.cx.hover.filter(|(h, _)| *h == id).and_then(|(_, tab)| match (&self.out.banner, bar) {
                        (Some(banner), Some(bounds)) => banner.hit(bounds, self.cx.pointer_at),
                        _ => tab,
                    });
                for (k, t) in props.options.iter().enumerate() {
                    let Some(c) = cells.get(k) else { continue };
                    if bar.is_some() && (c[1] <= inside[0] || c[0] >= inside[2]) {
                        continue;
                    }
                    let cell = tab_button(theme, *c, [inside[1], inside[1] + strip], s);
                    let on = usize::try_from(tab).ok() == Some(k);
                    let lit = hovered == Some(k);
                    // (the launcher's tabs: buttons, the selected one filled, the one under the pointer sunken; the
                    //  Tabs with the focus: the focus's edge round the selected title's, not its panel. A panel's Tabs
                    //  give each a fill, so each reads as a button: the selected one the lighter, raised one, the others
                    //  the surface's; the banner's stay bare but the selected one)
                    let panel = bar.is_none();
                    let own = props.prompts || props.titles_end;
                    let fill = if on && panel && own {
                        col(ColorToken::Active) // (a page's own tabs: the fill of what is chosen on it)
                    } else if on && panel {
                        col(ColorToken::SurfaceRaised)
                    } else if on {
                        col(ColorToken::Tab)
                    } else if lit {
                        col(ColorToken::TabHover)
                    } else if panel {
                        col(ColorToken::Surface)
                    } else {
                        [0.0; 4]
                    };
                    let ring = if on && focused { 4.0 * s } else { 0.0 };
                    self.shape(cell, fill, rr, ([ring; 4], col(ColorToken::Focus)), clip);
                    if on && panel && own {
                        // (its mark, as the launcher's tabs': a line under the title)
                        let line = rect(cell[0] + 8.0 * s, cell[3] - 3.0 * s, cell[2] - 8.0 * s, cell[3]);
                        self.shape(line, col(ColorToken::Selected), [1.5 * s; 4], ([0.0; 4], [0.0; 4]), clip);
                    }
                    let tc = col(if on { ColorToken::Ink } else { ColorToken::Sand });
                    self.label_in(
                        t,
                        cell,
                        TAB_TEXT * theme.text_scale(),
                        if on { 700.0 } else { 400.0 },
                        tc,
                        TextAlign::Center,
                        clip,
                        bar.map(|b| [b[0], b[2]]),
                    );
                }
                if bar.is_some() {
                    std::mem::swap(&mut self.out.list, &mut self.out.bar);
                }
            }
            _ => {}
        }
        // (the highlight on any control's own box (a Tabs' is its title's), over its fill, under its children)
        if (focused || hovered) && kind.focusable() && kind != Kind::Tabs {
            self.shape(r, [0.0; 4], radii, ([2.0 * s; 4], highlight), clip);
        }
        if row_lit {
            // (the row the focus is in: a faint fill and the focus's edge round it all)
            let rr = if radii.iter().all(|x| *x <= 0.0) {
                [theme.size(crate::style::SizeToken::Radius) * s; 4]
            } else {
                radii
            };
            self.shape(r, col(ColorToken::Hover), rr, ([2.0 * s; 4], highlight), clip);
        }
        // (its children: cut to it when it scrolls or asks, moved by its scroll)
        let scrolls = matches!(kind, Kind::Scroll | Kind::List);
        let mut cut = clip;
        let mut shift2 = shift;
        let within: Scrollers;
        let mut inner = scrollers;
        if scrolls || c.clips() || kind == Kind::Window {
            cut = self.out.list.clip(clip, inside, crate::draw::inner_radii(radii, bw));
        }
        if scrolls {
            let off = self.cx.widgets.scroll.get(&key).copied().unwrap_or([0.0; 2]);
            shift2 = [shift[0] + off[0], shift[1] + off[1]];
            within = std::iter::once(key).chain(scrollers.iter().copied()).collect();
            inner = &within;
            if let Some(h) = self.out.hits.iter_mut().rev().find(|h| h.id == id) {
                h.visible = crate::draw::intersect(h.visible, inside);
            }
            let view = [v[2] - border[0] - border[1], v[3] - border[2] - border[3]].map(|x| x.max(0.0));
            self.out.extents.push((id, view, content));
            if kind == Kind::List {
                let (f, l) = list_range(&props, off[1], view[1], 4);
                self.out.ranges.push((id, f, l));
            }
        }
        let kids = self.kids.get(i).cloned().unwrap_or_default();
        // Only the clickable region gets a fill. It is painted before the children, without moving them.
        let choice = if kind == Kind::Choice {
            kids.iter().filter_map(|&k| self.lay.nodes.get(k)).find_map(|child| {
                if child.props.part != Some(crate::ops::Part::Value) || child.rect[2] <= 0.0 {
                    return None;
                }
                let x = x0 + (child.rect[0] - v[0]) * s;
                let bounds = [x, 0.0, x + child.rect[2] * s, 0.0];
                let look = self.cx.looks.get(&(self.doc.serial, child.id)).map(|a| a.out);
                let painted = self.transform(child, shift2, look).map_or(bounds, |t| t.rect(bounds));
                Some([painted[0].clamp(r[0], r[2]), painted[2].clamp(r[0], r[2])])
            })
        } else {
            None
        };
        if choice.is_some()
            && let Some(h) = self.out.hits.last_mut().filter(|h| h.id == id)
        {
            h.span = choice;
        }
        if self.cx.pointer
            && !props.disabled
            && let Some((_, part)) = self.cx.field_hover.filter(|(h, _)| *h == id)
        {
            let target = match (choice, part) {
                (Some([l, _]), Some(FieldPart::Left)) => Some(rect(r[0], r[1], l, r[3])),
                (Some([l, end]), Some(FieldPart::Value)) => Some(rect(l, r[1], end, r[3])),
                (Some([_, end]), Some(FieldPart::Right)) => Some(rect(end, r[1], r[2], r[3])),
                _ if props.focus_row => Some(r),
                _ => None,
            };
            if let Some(target) = target {
                let radius = theme.size(crate::style::SizeToken::Radius) * s;
                self.shape(target, col(ColorToken::Hover), [radius; 4], ([0.0; 4], [0.0; 4]), clip);
            }
        }
        if kind == Kind::Compare {
            // (before on the divider's start side, after on the other: each cut to its side; the divider over both)
            #[allow(clippy::cast_possible_truncation)]
            let at = inside[0] + (inside[2] - inside[0]) * (props.value.clamp(0.0, 1.0) as f32);
            let sides = [rect(inside[0], inside[1], at, inside[3]), rect(at, inside[1], inside[2], inside[3])];
            for (n, k) in kids.into_iter().take(2).enumerate() {
                let side = self.out.list.clip(cut, sides[n], [0.0; 4]);
                self.node(k, shift2, a, side, inner);
            }
            let w = 2.0 * s;
            self.shape(
                rect(at - w * 0.5, inside[1], at + w * 0.5, inside[3]),
                accent,
                [0.0; 4],
                ([0.0; 4], [0.0; 4]),
                cut,
            );
            let k = 10.0 * s;
            let my = (inside[1] + inside[3]) * 0.5;
            self.shape(rect(at - k, my - k, at + k, my + k), accent, [k; 4], ([0.0; 4], [0.0; 4]), cut);
            return;
        }
        self.inert += u32::from(props.inert);
        // (the item held in a reorderable list over its siblings: painted last)
        let mut kids = kids;
        if let Some(r) = self.cx.widgets.reorder.as_ref().filter(|r| r.list == key)
            && let Some(held) = r.items.get(r.from)
            && let Some(at) = kids.iter().position(|k| self.lay.nodes.get(*k).is_some_and(|n| n.id == *held))
        {
            let k = kids.remove(at);
            kids.push(k);
        }
        for k in kids {
            self.node(k, shift2, a, cut, inner);
        }
        self.inert -= u32::from(props.inert);
        // (a Scroll's or List's scrollbar, the launcher's: thin, sand at half, at its end; with the pointer only (the
        //  keys and the pad scroll by the focus), dragged 1:1 (Core's Drag::Scroll))
        if scrolls && self.cx.pointer {
            let off = self.cx.widgets.scroll.get(&key).map_or(0.0, |o| o[1]);
            if let Some(&(_, view, content)) = self.out.extents.iter().rev().find(|e| e.0 == id)
                && let Some(t) = scrollbar_thumb(inside, view[1], content[1], off, s)
            {
                self.shape(t, fade(sand(theme), 0.5 * a), [(t[2] - t[0]) * 0.5; 4], ([0.0; 4], [0.0; 4]), cut);
            }
        }
    }
}

/// A scrollbar's thumb (target px) in a Scroll's box `inside`, its view and content heights and its offset (virtual
/// px); none when it does not scroll. Its track is the box's end, 12 px wide; its thumb as tall as the view's share.
#[must_use]
pub fn scrollbar_thumb(inside: [f32; 4], view: f32, content: f32, off: f32, s: f32) -> Option<[f32; 4]> {
    if content <= view + 0.5 || view <= 0.0 {
        return None;
    }
    let track = scrollbar_track(inside, s);
    let th = track[3] - track[1];
    let h = (th * view / content).max(24.0 * s).min(th);
    let y = track[1] + (th - h) * (off / (content - view)).clamp(0.0, 1.0);
    let w = 6.0 * s;
    let x = track[2] - 3.0 * s - w;
    Some([x, y, x + w, y + h])
}

/// A scrollbar's track (target px): the box's end, 12 px wide, inset 8 px top and bottom (the thumb never touches
/// the scroll's edges; its travel and a drag's mapping are this track's).
#[must_use]
pub fn scrollbar_track(inside: [f32; 4], s: f32) -> [f32; 4] {
    [inside[2] - 12.0 * s, inside[1] + 8.0 * s, inside[2], inside[3] - 8.0 * s]
}

/// A Slider's track, left and right (target px), in its box `r`: inset by the thumb's room at each end, its value's
/// text (`text`) taking the end's 30%. The thumb's centre is at `left + (right - left) * share`: a drag maps the
/// pointer by the same span, so the thumb stays under it ([`slider_share`]).
#[must_use]
pub fn slider_track(r: [f32; 4], text: bool, rtl: bool) -> [f32; 2] {
    let pad = (r[3] - r[1]) * 0.4;
    let room = if text { (r[2] - r[0]) * 0.3 } else { 0.0 };
    if rtl { [r[0] + pad + room, r[2] - pad] } else { [r[0] + pad, r[2] - pad - room] }
}

/// The share of a Slider's range whose thumb's centre is at `x` (its track `t`), 0 to 1.
#[must_use]
pub fn slider_share(t: [f32; 2], x: f32, rtl: bool) -> f64 {
    let share = f64::from(((x - t[0]) / (t[1] - t[0]).max(1.0)).clamp(0.0, 1.0));
    if rtl { 1.0 - share } else { share }
}

/// A Slider's value as it shows it: its `options`' text of the step it is at, else the number (times its `scale`, with
/// the scale's decimals) with its `unit`; none with neither.
#[must_use]
pub fn slider_text(p: &NodeProps, value: f64) -> Option<String> {
    if !p.options.is_empty() {
        let step = if p.step > 0.0 { p.step } else { 1.0 };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = (((value - p.min) / step).round().max(0.0)) as usize;
        return p.options.get(i.min(p.options.len() - 1)).map(|t| t.to_string());
    }
    let unit = p.unit.as_deref()?;
    let n = match p.scale.and_then(|k| crate::ops::decimals(k).map(|d| (k, d))) {
        Some((k, d)) => format!("{:.d$}", value * k),
        None if (value - value.round()).abs() < 1e-9 => format!("{value:.0}"),
        None => format!("{value:.2}"),
    };
    Some(if unit.is_empty() { n } else { format!("{n} {unit}") })
}

/// Where an action's face button is, as its `HOS_PAD_*` (south, east, west or north): the position the glyphs select,
/// else the family's own (the Switch's A east, B south and Y west; the others' A south, B east and Y north). None for
/// an action of no face button.
fn face_position(a: Action, glyphs: u32) -> Option<usize> {
    let switch = glyphs & 0xff == 3;
    let (shift, default) = match a {
        Action::Confirm => (8, usize::from(switch)),
        Action::Back => (12, usize::from(!switch)),
        Action::Compact => (16, if switch { 2 } else { 3 }),
        _ => return None,
    };
    let chosen = ((glyphs >> shift) & 0xf).wrapping_sub(1) as usize;
    Some(if chosen < 4 { chosen } else { default })
}

/// A face symbol uses the same selected position as the displayed prompt. Its shape comes from the built-in icons.
pub(crate) fn playstation_button(a: Action, glyphs: u32) -> Option<crate::icons::PlayStationButton> {
    use crate::icons::PlayStationButton::{Circle, Cross, Square, Triangle};
    if glyphs & 0xff != 2 {
        return None;
    }
    Some(match face_position(a, glyphs)? {
        0 => Cross,
        1 => Circle,
        2 => Square,
        _ => Triangle,
    })
}

/// Both the tab header's pair of caps and the combined Tabs hint. `tabs`: the tab keys' names on the Keyboard
/// layout's keyboard ("Q R" on a US one).
fn tab_keys(glyphs: u32, tabs: &str) -> ([&str; 2], &str) {
    match glyphs & 0xff {
        0 => (tabs.split_once(' ').map_or(["Q", "R"], |(p, n)| [p, n]), tabs),
        2 => (["L1", "R1"], "L1 R1"),
        _ => (["LB", "RB"], "LB RB"),
    }
}

/// The label for a ButtonPrompt's action and controller family. PlayStation face symbols are painted as icons.
/// `tabs`: the tab keys' names on the Keyboard layout's keyboard ("Q R" on a US one).
#[must_use]
pub fn prompt_text<'a>(a: Action, key: Option<&'a str>, tabs: &'a str, glyphs: u32) -> &'a str {
    use crate::icons::PlayStationButton::{Circle, Cross, Square, Triangle};
    if let Some(button) = playstation_button(a, glyphs) {
        return match button {
            Cross => "\u{2715}",
            Circle => "\u{25CB}",
            Square => "\u{25A1}",
            Triangle => "\u{25B3}",
        };
    }
    let family = glyphs & 0xff;
    if family != 0
        && let Some(p) = face_position(a, glyphs)
    {
        return if family == 3 { ["B", "A", "Y", "X"] } else { ["A", "B", "X", "Y"] }[p];
    }
    match a {
        Action::Confirm => key.unwrap_or("Enter"),
        Action::Back => key.unwrap_or("Esc"),
        Action::UpDown => "\u{2195}",
        Action::LeftRight => "\u{2194}",
        Action::Tabs => tab_keys(glyphs, tabs).1,
        Action::Compact => key.unwrap_or("Right Shift"),
        Action::Key => key.unwrap_or("?"),
    }
}

/// The shoulders' pad inputs (`HOS_PAD_*`): the tabs' pair of the game's icons.
const PAD_SHOULDERS: [usize; 2] = [9, 10];

/// The room between a pair of the game's icons, a part of the prompt's height.
const GAME_ICON_GAP: f32 = 0.15;

/// The largest ink side a game's icon is rasterised at, pixels: under the atlas's [`crate::atlas::GLYPH_MAX`] with
/// room for the antialiased edge.
#[allow(clippy::cast_precision_loss, reason = "a small whole number")]
const GAME_ICON_RASTER: f32 = (crate::atlas::GLYPH_MAX - 4) as f32;

/// The game's own icons a `gameIcon` ButtonPrompt shows for the controls the glyphs say are in use, as [`prompt_text`]
/// names them: one, or two for a pair (the tab keys or the shoulders, the arrow keys of two ways). None where the game
/// has no icon for one of them. `tabs`: as [`prompt_text`]'s.
pub(crate) fn game_icons(
    a: Action,
    key: Option<&str>,
    tabs: &str,
    glyphs: u32,
    icons: &PromptIcons,
) -> Option<(char, Option<char>)> {
    use crate::input::vk;
    let pad = |input: usize| icons.pad.get(input).copied().flatten();
    let code = |vk: u16| icons.keys.get(usize::from(vk)).copied().flatten();
    let named = |name: &str| key_names::vk(name).and_then(code);
    let pair = |[first, second]: [Option<char>; 2]| Some((first?, Some(second?)));
    if a == Action::Key {
        return Some((named(key?)?, None));
    }
    if glyphs & 0xff != 0 {
        return match a {
            Action::Tabs => pair(PAD_SHOULDERS.map(pad)),
            Action::UpDown => Some((icons.dpad[0]?, None)),
            Action::LeftRight => Some((icons.dpad[1]?, None)),
            _ => Some((pad(face_position(a, glyphs)?)?, None)),
        };
    }
    let one = |default: Option<char>| Some((key.map_or(default, named)?, None));
    match a {
        Action::Confirm => one(code(vk::RETURN)),
        Action::Back => one(code(vk::ESCAPE)),
        Action::Compact => one(named("RShift")),
        Action::Tabs => pair(tab_keys(glyphs, tabs).0.map(named)),
        Action::UpDown => pair([vk::UP, vk::DOWN].map(code)),
        Action::LeftRight => pair([vk::LEFT, vk::RIGHT].map(code)),
        Action::Key => None,
    }
}

/// One of the game's icons laid out in a prompt one unit tall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedIcon {
    /// Its glyph in the game's font.
    pub id: u32,
    /// Its size (the font's em): its ink as tall as the prompt.
    pub em: f32,
    /// Its pen's place from the left of the icons.
    pub x: f32,
    /// Its baseline below the prompt's middle: its ink centred.
    pub baseline: f32,
    /// Its ink's width over its height.
    pub wide: f32,
}

/// `icons` in the game's font laid out in a prompt one unit tall, side by side [`GAME_ICON_GAP`] apart, and how wide
/// they are together. None where the font has no ink for one of them.
pub(crate) fn game_icon_row(
    font: &parley::FontData,
    icons: (char, Option<char>),
) -> Option<((PlacedIcon, Option<PlacedIcon>), f32)> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    let f = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
    let (charmap, metrics) = (f.charmap(), f.glyph_metrics(Size::unscaled(), LocationRef::default()));
    let units = f32::from(f.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
    let mut x = 0.0;
    let mut place = |c: char| {
        let id = charmap.map(c)?;
        let ink = metrics.bounds(id)?;
        let tall = ink.y_max - ink.y_min;
        if tall <= 0.0 {
            return None;
        }
        let icon = PlacedIcon {
            id: id.to_u32(),
            em: units / tall,
            x,
            baseline: (ink.y_min + ink.y_max) * 0.5 / tall,
            wide: (ink.x_max - ink.x_min) / tall,
        };
        x += metrics.advance_width(id)? / tall + GAME_ICON_GAP;
        Some(icon)
    };
    let first = place(icons.0)?;
    let second = match icons.1 {
        Some(c) => Some(place(c)?),
        None => None,
    };
    Some(((first, second), x - GAME_ICON_GAP))
}

/// Fade only the visible ink of a cut title, from its inner end to the prompt.
/// MASK and IMAGE interpolate opacity from the two X positions in `border`.
/// Only a glyph straddling a two-sided fade's peak needs a second quad.
fn paint_edge_caption(glyphs: &DrawList, left: f32, right: f32, out: &mut DrawList) {
    let ink_left = glyphs.quads.iter().map(|q| q.rect[0]).fold(f32::INFINITY, f32::min);
    let ink_right = glyphs.quads.iter().map(|q| q.rect[2]).fold(f32::NEG_INFINITY, f32::max);
    let lo = ink_left.max(left);
    let hi = ink_right.min(right);
    if hi <= lo {
        return;
    }
    let cut_left = ink_left < left;
    let cut_right = ink_right > right;
    let opaque = match (cut_left, cut_right) {
        (true, true) => f32::midpoint(lo, hi),
        (true, false) => hi,
        _ => lo,
    };
    for batch in &glyphs.batches {
        let page = Texture::Page(batch.texture & !crate::draw::PAGE_BIT);
        let start = batch.first as usize;
        for q in &glyphs.quads[start..start + batch.count as usize] {
            if !cut_left && !cut_right {
                out.quad(*q, page);
                continue;
            }
            let [x0, _, x1, _] = q.rect;
            let mut draw = |clear: f32| {
                let left = x0.max(opaque.min(clear));
                let right = x1.min(opaque.max(clear));
                if left >= right {
                    return;
                }
                let u = |x: f32| q.uv[0] + (x - x0) / (x1 - x0) * (q.uv[2] - q.uv[0]);
                let mut glyph = *q;
                glyph.rect[0] = left;
                glyph.rect[2] = right;
                glyph.uv[0] = u(left);
                glyph.uv[2] = u(right);
                glyph.border = [opaque, 0.0, clear, 0.0];
                out.quad(glyph, page);
            };
            if cut_left {
                draw(lo);
            }
            if cut_right {
                draw(hi);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn button_prompts_take_the_navigating_face_positions() {
    let nintendo_positions = (2 << 8) | (1 << 12);
    let pc_positions = (1 << 8) | (2 << 12);
    assert_eq!(prompt_text(Action::Confirm, None, "Q R", 2 | nintendo_positions), "\u{25CB}");
    assert_eq!(prompt_text(Action::Back, None, "Q R", 2 | nintendo_positions), "\u{2715}");
    assert_eq!(prompt_text(Action::Confirm, None, "Q R", 2 | pc_positions), "\u{2715}");
    assert_eq!(prompt_text(Action::Back, None, "Q R", 2 | pc_positions), "\u{25CB}");
    assert_eq!(prompt_text(Action::Confirm, None, "Q R", 3 | pc_positions), "B");
    assert_eq!(prompt_text(Action::Back, None, "Q R", 3 | pc_positions), "A");
    assert_eq!(prompt_text(Action::Confirm, None, "Q R", 0), "Enter");
    assert_eq!(prompt_text(Action::Back, None, "Q R", 0), "Esc");
    assert_eq!(prompt_text(Action::Compact, None, "Q R", 2 | (3 << 16)), "\u{25A1}");
}

/// A tab title's text size and the room either side of it (virtual px), at most and at least.
const TAB_TEXT: f32 = 24.0;
/// (14 of the launcher's px and half the gap)
const TAB_PAD: f32 = 21.5;
/// The room between two tabs, virtual px.
const TAB_GAP: f32 = 5.0;
const TAB_PAD_MIN: f32 = 8.0;

/// A tab's button (target px) in its cell `c` (its left and right) of the strip `y` (its top and bottom): the theme's
/// `$tab` high, or less where the strip is low (always lower than the strip), in its middle; half the gap between
/// two tabs kept clear at each side.
#[must_use]
pub fn tab_button(theme: &Theme, c: [f32; 2], y: [f32; 2], s: f32) -> [f32; 4] {
    let tall = (theme.size(crate::style::SizeToken::Tab) * s).min((y[1] - y[0]) * 0.8);
    let top = (y[0] + y[1] - tall) * 0.5;
    let g = TAB_GAP * 0.5 * s;
    rect(c[0] + g, top.round(), c[1] - g, (top + tall).round())
}

/// Reserve both keycaps, then keep the prompts as close together as for
/// the eight standard F1 titles. Measure them in the current language and
/// density so appending more pages never makes the strip wider.
fn bar_room(b: [f32; 4], s: f32, texts: &[f32]) -> [f32; 2] {
    const STANDARD_TITLES: usize = 8;
    let prompt = crate::menu_layout::TAB_PROMPT * s;
    let left = b[0] + prompt;
    let right = (b[2] - prompt).max(left);
    if texts.len() <= STANDARD_TITLES {
        return [left, right];
    }
    let natural = texts.iter().take(STANDARD_TITLES).map(|w| w + 2.0 * TAB_PAD * s).sum::<f32>();
    let inset = ((right - left - natural) * 0.5).max(0.0);
    [left + inset, right - inset]
}

/// The hosted strip's painted cells and input state. Only the selected tab
/// positions the strip, even while the menu processes wheel requests.
#[derive(Debug, Default)]
pub struct BannerTabs {
    /// Hosted Tabs widget.
    pub key: Key,
    /// Last painted host slot, including prompts. A resize can change the next slot before input.
    pub(crate) bounds: [f32; 4],
    room: [f32; 2],
    selected: usize,
    order: Vec<u32>,
    rtl: bool,
    sizes: [f32; 2],
    remainder: f32,
    // Wheel choices the controlled page has yet to show, oldest first.
    requested: Vec<usize>,
    // Logical pixels from the first title. Only the final cell positions are mirrored for RTL.
    offset: f32,
    most: f32,
    motion: ScrollMotion,
    /// Unclipped target pixels in panel order.
    pub cells: Vec<[f32; 2]>,
}

impl BannerTabs {
    fn fit(&mut self, mut widths: Vec<f32>, previous: Option<&Self>) {
        let room = self.room[1] - self.room[0];
        for width in &mut widths {
            *width = width.min(room);
        }
        let total = widths.iter().sum::<f32>();
        self.most = (total - room).max(0.0);
        if self.most > 0.0 {
            let at = self.selected.min(widths.len() - 1);
            let centre = widths[..at].iter().sum::<f32>() + widths[at] * 0.5;
            self.offset = (centre - room * 0.5).clamp(0.0, self.most);
        }
        if let Some(old) =
            previous.filter(|b| b.key == self.key && b.order == self.order && b.cells.len() == widths.len())
        {
            // The page can acknowledge one choice while the next is already
            // queued, or skip straight to the latest. An unrelated choice wins.
            let pending = if old.selected == self.selected {
                Some(old.requested.as_slice())
            } else {
                old.requested.iter().position(|&i| i == self.selected).map(|i| &old.requested[i + 1..])
            };
            if let Some(pending) = pending {
                self.requested.extend_from_slice(pending);
                self.remainder = old.remainder;
            }
            // Slide only within an unchanged strip. A new menu, resize or refit
            // gets its final position immediately, in step with the rest of the pane.
            if old.room == self.room
                && old.sizes == self.sizes
                && old.rtl == self.rtl
                && (self.most - old.most).abs() < 0.01
                && (old.selected != self.selected || old.moving())
                && (self.offset - old.offset).abs() > f32::EPSILON
            {
                let target = self.offset;
                self.offset = old.offset;
                self.motion = old.motion.reveal(target);
                // Carry speed into the next notch, but never coast past a nearer
                // target or continue the wrong way after a reversal.
                let limit = (target - self.offset) * self.motion.omega;
                self.motion.vel = self.motion.vel.clamp(limit.min(0.0), limit.max(0.0));
            }
        }
        let start = ((room - total) * 0.5).max(0.0) - self.offset;
        self.cells = place_tabs(&widths, self.room, self.rtl, start);
    }

    /// Whether the hosted strip needs another frame.
    #[must_use]
    pub(crate) fn moving(&self) -> bool {
        self.motion.target.is_some()
    }

    /// Advance once per present, even when the page paints more than once.
    /// Input still uses the last visible cells until the next paint.
    pub(crate) fn step(&mut self, dt: f32) -> bool {
        if !self.moving() || dt <= 0.0 {
            return false;
        }
        let (offset, done) = self.motion.step(self.offset, dt, self.most);
        self.offset = offset;
        if done {
            self.motion = ScrollMotion::default();
        }
        true
    }

    /// The visible title at a pointer position, excluding both prompts.
    pub fn hit(&self, bounds: [f32; 4], [x, y]: [f32; 2]) -> Option<usize> {
        if !(bounds[0]..bounds[2]).contains(&x) || !(bounds[1]..bounds[3]).contains(&y) {
            return None;
        }
        self.cells.iter().position(|c| (c[0]..c[1]).contains(&x))
    }

    pub(crate) fn clear_wheel(&mut self) {
        self.requested.clear();
        self.remainder = 0.0;
    }

    /// One tab per notch, including adjacent tabs that share the same scroll offset.
    /// A controlled page can take another tick to show the tab it was asked for.
    pub fn wheel(&mut self, delta: f32) -> Option<u32> {
        let last = self.cells.len().checked_sub(1)?;
        if !delta.is_finite() || delta == 0.0 {
            return None;
        }
        if self.remainder.signum() != delta.signum() {
            self.remainder = 0.0;
        }
        self.remainder += delta;
        let from = self.requested.last().copied().unwrap_or(self.selected).min(last);
        let mut next = from;
        while self.remainder.abs() >= 1.0 - 1e-3 {
            let step = if delta > 0.0 { next.saturating_add(1).min(last) } else { next.saturating_sub(1) };
            if step == next {
                self.remainder = 0.0;
                break;
            }
            next = step;
            self.remainder -= delta.signum();
        }
        if next == from {
            return None;
        }
        // A reversal can visit the same tab twice before either reply arrives.
        // Keep both in order, bounded like the events sent to the page.
        if self.requested.len() == crate::caps::EVENTS {
            self.requested.remove(0);
        }
        self.requested.push(next);
        u32::try_from(next).ok()
    }
}

fn tab_text_widths(fonts: &mut Fonts, titles: &[Arc<str>], s: f32, scale: f32) -> Vec<f32> {
    let st = TextStyle {
        size: TAB_TEXT * scale,
        weight: 700.0,
        line_height: 1.2,
        wrap: false,
        max_lines: Some(1),
        ..TextStyle::default()
    };
    titles
        .iter()
        .map(|t| {
            let mut l = text::layout(fonts, t, &st, s);
            l.break_lines(None);
            l.size().0 * s
        })
        .collect()
}

/// A window's Tabs' caps of the tab keys (`prompts`): how high, how wide one of two letters is, and the gap to the titles.
const TAB_CAP_H: f32 = 28.0;
const TAB_CAP_W: f32 = 40.0;
const TAB_CAP_GAP: f32 = 10.0;

/// How wide one of the caps is: a key's letter in a square, two letters (LB, ZR) in a wider one.
fn tab_cap_width(glyphs: u32) -> f32 {
    if glyphs & 0xff == 0 { TAB_CAP_H } else { TAB_CAP_W }
}

/// Where a Tabs' titles go along its strip `span` (target px): all of it, less the caps' room either side with `prompts`.
#[must_use]
pub fn tab_span(props: &NodeProps, span: [f32; 2], s: f32, glyphs: u32) -> [f32; 2] {
    let side = if props.prompts { (tab_cap_width(glyphs) + TAB_CAP_GAP) * s } else { 0.0 };
    [span[0] + side, (span[1] - side).max(span[0] + side)]
}

fn pad_tabs(texts: &mut [f32], span: [f32; 2], s: f32) {
    let room = (span[1] - span[0]).max(0.0);
    let text: f32 = texts.iter().sum();
    #[allow(clippy::cast_precision_loss)]
    let gaps = 2.0 * texts.len().max(1) as f32 * s;
    let pad = ((room - text) / gaps).clamp(TAB_PAD_MIN, TAB_PAD);
    for w in texts {
        *w += 2.0 * pad * s;
    }
}

fn place_tabs(widths: &[f32], span: [f32; 2], rtl: bool, start: f32) -> Vec<[f32; 2]> {
    let mut x = start;
    widths
        .iter()
        .map(|w| {
            let c = [x, x + w];
            x += w;
            if rtl { [span[1] - c[1], span[1] - c[0]] } else { [span[0] + c[0], span[0] + c[1]] }
        })
        .collect()
}

/// Each tab title's cell along `span` (target px, x0..x1), and the group's scroll (virtual px): its text's width (bold,
/// as it shows selected, so a cell keeps its width) and even room either side, less room (down to [`TAB_PAD_MIN`])
/// when they would pass the strip. The group at `at` of the room it leaves when it fits (0 its start, 0.5 its middle, 1 its end); when it
/// still passes the strip, scrolled by `prev` (the last paint's) while the `selected` title shows whole there, else as
/// little more as shows it whole: no title moves as the tab changes, unless it must. Right to left: from the end.
#[allow(clippy::too_many_arguments)] // (the titles, their strip and its place: one call for the paint and the pointer)
pub fn tab_cells(
    fonts: &mut Fonts,
    titles: &[Arc<str>],
    selected: usize,
    span: [f32; 2],
    s: f32,
    at: f32,
    rtl: bool,
    prev: f32,
    scale: f32,
) -> (Vec<[f32; 2]>, f32) {
    let mut widths = tab_text_widths(fonts, titles, s, scale);
    pad_tabs(&mut widths, span, s);
    let room = (span[1] - span[0]).max(0.0);
    let total: f32 = widths.iter().sum();
    let mut off = 0.0;
    let start = if total <= room + 0.01 {
        ((room - total) * at).max(0.0)
    } else {
        let before: f32 = widths.iter().take(selected).sum();
        let end = before + widths.get(selected).copied().unwrap_or(0.0);
        let o = (prev * s).clamp(0.0, total - room);
        let o = o.min(before).max(end - room);
        off = o / s.max(f32::EPSILON);
        -o
    };
    let cells = place_tabs(&widths, span, rtl, start);
    (cells, off)
}

/// `lay` (a root of `doc`) painted.
pub fn paint_root(lay: &RootLayout, doc: &ModDoc, cx: &mut PaintCx<'_>) -> Painted {
    let mut kids = vec![Vec::new(); lay.nodes.len()];
    for (i, n) in lay.nodes.iter().enumerate() {
        if let Some(k) = kids.get_mut(n.parent) {
            k.push(i);
        }
    }
    let inert = u32::from(cx.inert);
    let mut p = P {
        cx,
        doc,
        lay,
        kids,
        out: Painted { list: DrawList::new(), bar: DrawList::new(), ..Painted::default() },
        inert,
        popups: Vec::new(),
        map_clip: 0,
    };
    // (a map root: everything it draws cut to the map, its sides apart)
    if let Some(m) = p.cx.map {
        p.map_clip = p.out.list.clip(0, m.clip, [0.0; 4]);
    }
    if !lay.nodes.is_empty() {
        let clip = p.map_clip;
        p.node(0, [0.0; 2], 1.0, clip, &Arc::default());
    }
    for (pp, at, props) in std::mem::take(&mut p.popups) {
        p.popup(pp, at, &props);
    }
    p.out
}

/// The corners (top-left, top-right, bottom-right, bottom-left) of a row `cell` in a rounded box `outer` of corner
/// `radius`: the box's where the row meets its top or its bottom edge, square elsewhere (a list's first row, its last,
/// both for one row alone).
#[must_use]
pub fn corners_in(cell: [f32; 4], outer: [f32; 4], radius: f32) -> [f32; 4] {
    let top = if (cell[1] - outer[1]).abs() < 0.5 { radius } else { 0.0 };
    let bottom = if (cell[3] - outer[3]).abs() < 0.5 { radius } else { 0.0 };
    [top, top, bottom, bottom]
}

#[cfg(test)]
mod corner_tests {
    #[test]
    fn a_rows_corners_follow_its_place_in_the_list() {
        let outer = [0.0, 0.0, 100.0, 90.0];
        assert_eq!(super::corners_in([0.0, 0.0, 100.0, 30.0], outer, 10.0), [10.0, 10.0, 0.0, 0.0], "first");
        assert_eq!(super::corners_in([0.0, 30.0, 100.0, 60.0], outer, 10.0), [0.0; 4], "middle");
        assert_eq!(super::corners_in([0.0, 60.0, 100.0, 90.0], outer, 10.0), [0.0, 0.0, 10.0, 10.0], "last");
        assert_eq!(super::corners_in(outer, outer, 10.0), [10.0; 4], "one alone");
    }
}

#[test]
fn banner_centres_the_selected_panel_across_label_changes_and_resizes() {
    let fit = |widths: &[f32], room, rtl, selected, old: Option<&BannerTabs>| {
        let mut b = BannerTabs {
            key: (1, 2),
            room: [0.0, room],
            selected,
            order: vec![3, 4, 5, 6, 7],
            rtl,
            sizes: [1.0, 1.0],
            ..BannerTabs::default()
        };
        b.fit(widths.to_vec(), old);
        b
    };
    for rtl in [false, true] {
        let widths = [30.0; 5];
        let mut exact = fit(&widths, 150.0, rtl, 0, None);
        assert_eq!(exact.wheel(1.0), Some(1));
        assert_eq!(exact.wheel(1.0), Some(2), "another notch before the page responds");
        let mut start = fit(&widths, 100.0, rtl, 0, None);
        assert_eq!(start.wheel(1.0), Some(1));
        let near = fit(&widths, 100.0, rtl, 1, Some(&start));
        assert_eq!(near.cells, start.cells, "the second tab fits at the same offset");
        assert!(!near.moving());
        let mut slide = fit(&widths, 100.0, rtl, 2, Some(&near));
        assert_eq!(slide.cells, near.cells);
        assert!(slide.step(1.0));
        let middle = fit(&widths, 100.0, rtl, 2, Some(&slide));
        assert!(!middle.moving());
        assert_eq!(middle.cells[2], [35.0, 65.0]);
        let mut slide = fit(&widths, 100.0, rtl, 4, Some(&middle));
        slide.step(1.0);
        let end = fit(&widths, 100.0, rtl, 4, Some(&slide));
        assert_eq!(end.cells[4], if rtl { [0.0, 30.0] } else { [70.0, 100.0] });
        let renamed = fit(&[40.0, 30.0, 200.0, 35.0, 30.0], 100.0, rtl, 2, Some(&end));
        assert_eq!(renamed.cells[2], [0.0, 100.0]);
        let resized = fit(&widths, 90.0, rtl, 0, Some(&renamed));
        assert_eq!(resized.cells[0], if rtl { [60.0, 90.0] } else { [0.0, 30.0] });
        let mut slide = fit(&widths, 90.0, rtl, 2, Some(&resized));
        slide.step(1.0);
        let chosen = fit(&widths, 90.0, rtl, 2, Some(&slide));
        assert_eq!(chosen.cells[2], [30.0, 60.0]);
    }
}

#[test]
fn banner_slide_retargets_from_the_painted_position_and_stops_on_resize() {
    for rtl in [false, true] {
        let fit = |selected, width, previous: Option<&BannerTabs>| {
            let mut b = BannerTabs { selected, room: [0.0, width], rtl, ..BannerTabs::default() };
            b.fit(vec![100.0; 7], previous);
            b
        };
        let start = fit(0, 300.0, None);
        let mut slide = fit(4, 300.0, Some(&start));
        assert!(slide.step(1.0 / 30.0));
        let mut onward = fit(6, 300.0, Some(&slide));
        let x = onward.offset;
        assert!(x > 0.0 && x < 300.0);
        assert!(onward.motion.vel > 0.0);
        let mut reverse = fit(0, 300.0, Some(&onward));
        assert_eq!(reverse.cells, onward.cells, "no jump on reversal");
        reverse.step(1.0 / 60.0);
        let mut reverse = fit(0, 300.0, Some(&reverse));
        assert!(reverse.offset < x && reverse.offset > 0.0);
        let resized = fit(0, 250.0, Some(&reverse));
        assert!(!resized.moving());
        assert_eq!(resized.cells, fit(0, 250.0, None).cells);
        reverse.step(1.0);
        assert_eq!(fit(0, 300.0, Some(&reverse)).cells, start.cells);
        onward.step(1.0);
        assert_eq!(fit(6, 300.0, Some(&onward)).cells, fit(6, 300.0, None).cells);
    }
}

#[test]
fn an_edge_caption_preserves_whole_letters_and_fades_across_a_partial_glyph() {
    let mut glyphs = DrawList::new();
    let glyph = Quad {
        rect: [4.0, 0.0, 12.0, 10.0],
        uv: [0.25, 0.0, 0.75, 1.0],
        color: [0.5, 0.25, 0.0, 0.5],
        kind: quad::MASK,
        clip: 1,
        ..Quad::default()
    };
    glyphs.quad(glyph, Texture::Page(3));
    let render = |left, right| {
        let mut out = DrawList::new();
        paint_edge_caption(&glyphs, left, right, &mut out);
        out
    };
    assert_eq!(render(4.0, 12.0), glyphs, "the ink fits even if the padding does not");
    assert!(render(0.0, 4.0).is_empty());
    assert!(render(12.0, 20.0).is_empty());
    for (left, right, opaque, clear) in [(8.0, 20.0, 12.0, 8.0), (0.0, 8.0, 4.0, 8.0)] {
        let faded = render(left, right);
        assert_eq!(faded.textures, glyphs.textures);
        assert_eq!(faded.batches.len(), 1);
        assert_eq!(faded.quads.len(), 1, "one quad per glyph for a one-sided fade");
        let q = faded.quads[0];
        assert_eq!(q.color, glyph.color);
        assert_eq!(q.clip, glyph.clip);
        assert_eq!(q.border, [opaque, 0.0, clear, 0.0]);
    }
    let both = render(6.0, 10.0);
    assert_eq!(both.quads.len(), 2, "split only where the fade turns");
    let (a, b) = (both.quads[0], both.quads[1]);
    assert_eq!(a.border, [8.0, 0.0, 6.0, 0.0]);
    assert_eq!(b.border, [8.0, 0.0, 10.0, 0.0]);
    assert_eq!((a.rect[2], b.rect[0]), (8.0, 8.0));
    assert_eq!((a.uv[2], b.uv[0]), (0.5, 0.5));
}
