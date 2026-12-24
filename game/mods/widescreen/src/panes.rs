//! The game's threads' side of the planner (`host/hos_wide_ui.c`'s `hos_wide_ui_placed`, `hos_wide_ui_size`,
//! `hos_wide_ui_built`): each pane noted as its transform is made, the plan's moves applied to it there, its drawn
//! size widened, and a list widened as its layout is built.
//!
//! A 2D layout pane's final transform is made only when the pane is marked for it; what the plan moves is its
//! translation, and its children follow, since theirs are made from it. The panes' memory is reached through
//! [`PaneMem`]: [`GameMem`] is the game's (over [`crate::wide`]), and the tests give their own.

use crate::layout::{CANVAS_HALF_Y, DIRTY_RECT, DIRTY_TRANSFORM};
use crate::wide::{Layout, Pane, guest_is};

use crate::hud::{HudTransform, IDENTITY};
use crate::names::{Class, Edge, LayoutKind, Names, Rule};
use crate::ui::{MapMode, PAGE_STRIDE, TYPE_CAPTURE, TYPE_HOST, TYPE_SCISSOR, Ui};

/// A pane's memory, as the planner reads and writes it.
pub trait PaneMem {
    /// The pane's layout (0: none).
    fn layout_of(&self, pane: u64) -> u64;
    /// Its flags word: its type at bits 22-25, its origin at bits 11-17.
    fn flags(&self, pane: u64) -> u32;
    /// Its translation across.
    fn x(&self, pane: u64) -> f32;
    /// Its translation up.
    fn y(&self, pane: u64) -> f32;
    /// Its own width.
    fn w(&self, pane: u64) -> f32;
    /// Its own height.
    fn h(&self, pane: u64) -> f32;
    /// Its transform's across scale.
    fn xx(&self, pane: u64) -> f32;
    /// Its transform's up scale.
    fn yy(&self, pane: u64) -> f32;
    /// Sets its translation across.
    fn set_x(&mut self, pane: u64, v: f32);
    /// Sets its translation up.
    fn set_y(&mut self, pane: u64, v: f32);
    /// Sets its own width.
    fn set_w(&mut self, pane: u64, v: f32);
    /// Multiplies its transform's first `n` floats by `k` (9: the whole 3x3; 3: its across axis).
    fn scale_transform(&mut self, pane: u64, n: u64, k: f32);
    /// Multiplies its transform's up axis by `k`.
    fn scale_up(&mut self, pane: u64, k: f32);
    /// Marks it for its rectangle to be made again.
    fn mark_rect(&mut self, pane: u64);
    /// Marks it for its transform to be made again.
    fn mark_transform(&mut self, pane: u64);
    /// Whether it is still one of `layout`'s panes (a layout let go leaves its panes' addresses to others).
    fn alive(&self, pane: u64, layout: u64) -> bool;
    /// Its class by its layout's name and its own, and its layout's name's guest string.
    fn classify(&self, pane: u64, layout: u64) -> (Class, u64);
    /// A layout's panes.
    fn layout_panes(&self, layout: u64) -> Vec<u64>;
}

/// The game's panes, over [`crate::wide`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GameMem;

/// A pane's names as guest strings.
struct GuestNames {
    layout: u64,
    pane: u64,
}

impl Names for GuestNames {
    fn layout_is(&self, name: &str) -> bool {
        guest_is(self.layout, name)
    }
    fn pane_is(&self, name: &str) -> bool {
        guest_is(self.pane, name)
    }
}

impl PaneMem for GameMem {
    fn layout_of(&self, pane: u64) -> u64 {
        Pane(pane).layout().map_or(0, |l| l.0)
    }
    fn flags(&self, pane: u64) -> u32 {
        Pane(pane).flags().unwrap_or(0)
    }
    fn x(&self, pane: u64) -> f32 {
        Pane(pane).x().unwrap_or(0.0)
    }
    fn y(&self, pane: u64) -> f32 {
        Pane(pane).y().unwrap_or(0.0)
    }
    fn w(&self, pane: u64) -> f32 {
        Pane(pane).w().unwrap_or(0.0)
    }
    fn h(&self, pane: u64) -> f32 {
        Pane(pane).h().unwrap_or(0.0)
    }
    fn xx(&self, pane: u64) -> f32 {
        Pane(pane).xx().unwrap_or(0.0)
    }
    fn yy(&self, pane: u64) -> f32 {
        Pane(pane).yy().unwrap_or(0.0)
    }
    fn set_x(&mut self, pane: u64, v: f32) {
        Pane(pane).set_x(v);
    }
    fn set_y(&mut self, pane: u64, v: f32) {
        Pane(pane).set_y(v);
    }
    fn set_w(&mut self, pane: u64, v: f32) {
        Pane(pane).set_w(v);
    }
    fn scale_transform(&mut self, pane: u64, n: u64, k: f32) {
        Pane(pane).scale_transform(n, k);
    }
    fn scale_up(&mut self, pane: u64, k: f32) {
        Pane(pane).scale_up(k);
    }
    fn mark_rect(&mut self, pane: u64) {
        Pane(pane).mark(DIRTY_RECT);
    }
    fn mark_transform(&mut self, pane: u64) {
        Pane(pane).mark(DIRTY_TRANSFORM);
    }
    fn alive(&self, pane: u64, layout: u64) -> bool {
        layout != 0 && Layout(layout).holds(Pane(pane))
    }
    fn classify(&self, pane: u64, layout: u64) -> (Class, u64) {
        if layout == 0 {
            return (Class::default(), 0);
        }
        let l = Layout(layout);
        let names = GuestNames { layout: l.name_ptr().unwrap_or(0), pane: l.pane_name_ptr(Pane(pane)).unwrap_or(0) };
        (Class::of(&names), names.layout)
    }
    fn layout_panes(&self, layout: u64) -> Vec<u64> {
        let l = Layout(layout);
        (0..l.count()).filter_map(|i| l.pane(i).map(|p| p.0)).collect()
    }
}

/// Placement specific to the screen being updated on this thread ([`crate::screen`]), and to where the pane is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Scope {
    /// The map that draws (Unscoped outside the map screen's update).
    pub map: MapMode,
    /// The minimap's transform (identity when not placed).
    pub minimap: HudTransform,
    /// Width fit for this pause screen's projection, which can outlive a change of HUD layout.
    pub pause_fit: Option<f32>,
    /// The pane is one of a capture's own: with no parent, but drawn into the capture's texture and not on the canvas.
    pub captured: bool,
}

impl Scope {
    /// Half the height visible to pause art when the menu fits inside a taller picture.
    pub(crate) fn pause_half_height(self) -> Option<f32> {
        let fit = self.pause_fit?;
        let ratio = crate::picture::ratio();
        (ratio > 0.0 && ratio < crate::layout::SIXTEEN_NINE).then_some(crate::layout::CANVAS_HALF_Y * fit)
    }
}

impl Ui {
    /// A list's width put back as the game made it (only on its layout's thread).
    fn restore_width(&mut self, mem: &mut impl PaneMem, i: usize, pane: u64) {
        let n = &mut self.nodes[i];
        if n.size_set == 0.0 {
            return;
        }
        if n.layout == mem.layout_of(pane) && mem.w(pane) == n.size_set {
            mem.set_w(pane, n.size_game);
            mem.mark_rect(pane);
        }
        n.size_set = 0.0;
    }

    /// A pane's transform just stored (`hos_wide_ui_placed`, the site `ui.panePlaced`): `parent` is the one it was
    /// made from (0: none). A layout's root pane is noted, and so is every pane of the HUD's trees, the loading
    /// fade's and the held layouts': its parent, and its place on the canvas as the game made it, without the moves.
    /// A menu's other panes are not (the plan never looks at them). If the plan moves the pane, its translation is
    /// moved here; a menu's root is made smaller on a narrower screen.
    #[allow(clippy::too_many_lines, reason = "one placing, step by step")]
    pub fn placed(&mut self, mem: &mut impl PaneMem, pane: u64, parent: u64, scope: Scope) {
        if let Some(i) = self.find(pane) {
            let n = &self.nodes[i];
            // (a list kept at the screen's width keeps the menus' width given at the change: the plan reaches it
            // only at the next present, after it has laid its items out as it opens)
            let kept = self.shape.menus && self.kept.iter().any(|k| k.pane == pane);
            if !kept && (!self.shape.menus || !n.in_menu || n.wide <= 1.0) {
                self.restore_width(mem, i, pane);
            }
        }
        if !self.shape.on {
            return; // (off: the transforms are the game's)
        }
        let (squeeze, squeeze_up) = (self.shape.whole_squeeze, self.shape.whole_squeeze_up);
        if (squeeze < 1.0 || squeeze_up < 1.0)
            && let Some(&(_, _, edge)) = self.squeezed.iter().find(|&&(p, l, _)| p == pane && mem.alive(p, l))
        {
            if squeeze < 1.0 {
                // (the system overlay's header or prompt bar, its layout drawn over the whole picture: at its own shape in
                // the middle 16:9, across axis and place across times the middle's share; its panes are made from it)
                mem.scale_transform(pane, 3, squeeze);
                mem.set_x(pane, mem.x(pane) * squeeze);
            }
            // (narrower, at its own shape at the picture's width: up axis times the middle's share of the height, and
            // its place up as far from the canvas's edge its rule holds it at, times that, #4078)
            if squeeze_up < 1.0 {
                let edge = match edge {
                    Edge::Top => CANVAS_HALF_Y,
                    Edge::Bottom => -CANVAS_HALF_Y,
                };
                mem.scale_up(pane, squeeze_up);
                mem.set_y(pane, edge + (mem.y(pane) - edge) * squeeze_up);
            }
        }
        let pn = self.find(parent).map(|p| self.nodes[p]);
        if parent != 0 && !pn.is_some_and(|p| p.layout != 0 && !p.dead && p.tree) {
            // (a menu's pane, or a HUD part in one: not noted. A pane noted before at its address no longer counts)
            if let Some(old) = self.find(pane).filter(|&o| self.nodes[o].layout != 0) {
                self.restore_width(mem, old, pane);
                self.drop_node(old);
            }
            return;
        }
        let Some(i) = self.take(pane) else { return };
        let (inherited, pushed) = pn.map_or((0.0, 0.0), |p| (p.moved, p.pushed));
        let (inherited_y, pushed_y) = pn.map_or((0.0, 0.0), |p| (p.movedy, p.pushedy));
        let flags = mem.flags(pane);
        let custom = self.shape.custom;
        let placed = match pn {
            Some(p) if custom && p.placed.scale > 0.0 => p.placed,
            _ => IDENTITY,
        };
        let stored_x = mem.x(pane);
        let stored_y = mem.y(pane);
        let inverse = if placed.scale == 1.0 { 1.0 } else { 1.0 / placed.scale };
        let x = (stored_x - placed.x) * inverse - inherited;
        let y = (stored_y - placed.y) * inverse - inherited_y;
        let w = mem.w(pane) * mem.xx(pane).abs() * inverse;
        let h = mem.h(pane) * mem.yy(pane).abs() * inverse;
        // (the origin: across 0 left, 1 centre, 2 right; up 0 top, 1 centre, 2 bottom)
        let origin = (flags >> 11) & 0x7f;
        let (ax, ay) = (origin % 3, origin / 3 % 3);
        let layout = mem.layout_of(pane);
        let layout_changed = self.nodes[i].layout != layout;
        if parent == 0 && layout_changed {
            // (a layout's root first seen: its squeezed panes noted, before the panes made from it are placed. A layout
            // built before the mod started, as after the mod is switched off and on, gets no ui.layoutBuilt)
            self.note_squeezed(mem, layout);
        }
        if layout_changed || self.nodes[i].reclassify {
            let (class, lname) = mem.classify(pane, layout);
            let n = &mut self.nodes[i];
            n.class = class;
            n.lname = lname;
            n.reclassify = false;
        }
        let menus = self.shape.menus;
        let whole = self.whole_layout(&self.nodes[i]);
        let shape = self.shape;
        let group_plan = self.group_plan;
        let n = &mut self.nodes[i];
        let mode = if n.class.map_layout && scope.map != MapMode::Unscoped {
            scope.map
        } else if let Some(p) = pn {
            p.map_mode
        } else if n.class.map_layout && !layout_changed {
            n.map_mode
        } else {
            MapMode::Unscoped
        };
        if mode != n.map_mode {
            // (the same pane can be drawn by the other map before the next present)
            self.restore_width(mem, i, pane);
            let n = &mut self.nodes[i];
            n.map_mode = mode;
            n.plan = 0.0;
            n.space = 0.0;
            n.plany = 0.0;
            n.wide = 1.0;
            n.tall = 1.0;
            n.in_menu = false;
            n.in_hud = false;
            n.as_menu = false;
        }
        let n = &mut self.nodes[i];
        // (a held layout's panes too, for its groups moved by name; Extended: a menu's root too, and so every pane
        // made from it)
        n.tree = (matches!(n.class.lkind, LayoutKind::Plain | LayoutKind::Page | LayoutKind::Canvas)
            && (parent != 0 || n.class.hud || n.class.fade || (custom && n.class.action_layout) || (menus && !whole)))
            || n.class.lkind == LayoutKind::Held;
        n.parent = parent;
        n.layout = layout;
        n.kind = (flags >> 22) & 0xf;
        n.ox = x;
        n.from = pn.map_or(f32::NAN, |p| p.ox);
        n.x0 = x - match ax {
            1 => w * 0.5,
            2 => w,
            _ => 0.0,
        };
        n.x1 = n.x0 + w;
        n.oy = y;
        n.y1 = y + match ay {
            1 => h * 0.5,
            2 => h,
            _ => 0.0,
        };
        n.y0 = n.y1 - h;
        // (made from a parent moved out: already moved with it)
        let registered_tab = n.class.rule == Rule::Spread && game_core::menus::pause_pages::tab_highlights_active();
        let side = if pushed != 0.0 || registered_tab {
            0.0
        } else if n.live_map_anchor() {
            shape.hud_ex
        } else {
            n.plan
        };
        let mut own = side + n.space;
        if n.class.rule == Rule::Strip && parent != 0 {
            // (a strip: the page it shows, or between, at the wider spacing)
            own += (x + inherited - mem.x(parent)) * (2.0 * shape.mex / PAGE_STRIDE);
        }
        n.moved = inherited + own;
        n.pushed = pushed + side;
        if own != 0.0 {
            mem.set_x(pane, stored_x + own * placed.scale);
        }
        if n.in_menu && n.wide > 1.0 && (n.kind == TYPE_HOST || n.kind == TYPE_SCISSOR) {
            // (a menu's list or scissor: its own width, which what is in it is cut off at)
            let now = mem.w(pane);
            if now != n.size_set {
                n.size_game = now;
            }
            n.size_set = n.size_game * n.wide;
            if now != n.size_set {
                mem.set_w(pane, n.size_set);
                mem.mark_rect(pane);
            }
        }
        // (the minimap at the screen's bottom, as across: from its first frame after the map page too, before a
        // present plans it)
        let up = if pushed_y != 0.0 {
            0.0
        } else if n.live_map_anchor() {
            -shape.hud_ey
        } else {
            n.plany
        };
        n.movedy = inherited_y + up;
        n.pushedy = pushed_y + up;
        if up != 0.0 {
            mem.set_y(pane, stored_y + up * placed.scale);
        }
        n.placed = placed;
        if custom && (n.class.custom_group.is_some() || n.class.minimap_group) {
            let adjust = n.class.custom_group.map_or(scope.minimap, |g| group_plan[g.index()]);
            if adjust.scale > 0.0 && !adjust.is_identity() {
                mem.scale_transform(pane, 9, adjust.scale);
                mem.set_x(pane, mem.x(pane) * adjust.scale + adjust.x);
                mem.set_y(pane, mem.y(pane) * adjust.scale + adjust.y);
                n.placed = adjust.after(placed);
            }
        }
        let map_page =
            n.class.map_layout && (n.map_mode == MapMode::Page || (n.map_mode == MapMode::Unscoped && n.as_menu));
        // (the dungeon's map on the map page: fitted again it was drawn r / (16:9) smaller than the markers the game
        // places over it, off their rooms on 16:10 and narrower, Longshot #2069)
        let fitted_inside = map_page && n.class.fitted_inside;
        let fit = scope.pause_fit.unwrap_or(shape.fit);
        if parent == 0
            && (!n.class.hud || map_page)
            && !scope.captured
            && !fitted_inside
            && !n.class.unfitted
            && !whole
            && n.class.lkind != LayoutKind::Held
            && fit != 1.0
        {
            // (a menu's root on a narrower screen: smaller to fit its width, about the canvas's middle; what is in it
            // is made from it. Not what a capture holds: it is drawn into the capture's texture at the game's size, and
            // the picture showing that, made from the root, is fitted. Fitted too, it was drawn smaller twice, a save
            // card's plate, hearts and Autosave tag inside its frame, #4078)
            mem.scale_transform(pane, 9, fit);
            mem.set_x(pane, mem.x(pane) * fit);
            mem.set_y(pane, mem.y(pane) * fit);
        }
        if n.wide != 1.0 && n.wide > 0.0 && n.kind == TYPE_CAPTURE {
            // (a capture is not drawn by the size's function: its across axis, wider or narrower)
            mem.scale_transform(pane, 3, n.wide);
        }
    }

    /// A pane's size as drawn (`hos_wide_ui_size`, the site `ui.paneSize`): the factors its width and height are
    /// drawn at (`None`: as the game draws it).
    #[must_use]
    pub fn size(&self, pane: u64) -> (Option<f32>, Option<f32>) {
        if !self.shape.on {
            return (None, None);
        }
        let Some(n) = self.find(pane).map(|i| &self.nodes[i]) else { return (None, None) };
        if n.dead || n.kind == TYPE_CAPTURE {
            return (None, None); // (a capture: widened as it is placed)
        }
        // (a list: widened as it is placed)
        let own_width = n.in_menu && n.wide > 1.0 && (n.kind == TYPE_HOST || n.kind == TYPE_SCISSOR);
        let shared_highlight =
            n.class.rule == Rule::PauseHighlight && game_core::menus::pause_pages::tab_highlights_active();
        let wide = (n.wide != 1.0 && n.wide > 0.0 && !own_width && !shared_highlight).then_some(n.wide);
        let tall = (n.tall != 1.0 && n.tall > 0.0).then_some(n.tall);
        (wide, tall)
    }

    /// A layout's panes just built (the site `ui.layoutBuilt`), or its root first placed ([`Ui::placed`]): its
    /// [`Rule::Squeeze`] panes noted (the system overlay's header and prompt bar), the ones of layouts let go forgotten.
    pub fn note_squeezed(&mut self, mem: &impl PaneMem, layout: u64) {
        self.squeezed.retain(|&(p, l, _)| l != layout && mem.alive(p, l));
        let panes = mem.layout_panes(layout);
        let Some(&root) = panes.first() else { return };
        if !mem.classify(root, layout).0.overlay {
            return;
        }
        for pane in panes {
            if let Rule::Squeeze(edge) = mem.classify(pane, layout).0.rule {
                self.squeezed.push((pane, layout, edge));
            }
        }
    }

    /// A layout's panes just built (`hos_wide_ui_built`, the site `ui.layoutBuilt`): a list kept at the screen's
    /// width is given the width of the shape now. It lays out its items by its width as it opens, before it is first
    /// placed: widened only then, its items stayed where the 16:9 width put them, one item off the selection, until the
    /// selection moved. With the menus not placed, a list set up wider for its slots ([`Ui::list_setup`]) is put back
    /// to the game's width, the slots past it cut off.
    pub fn built(&mut self, mem: &mut impl PaneMem, layout: u64) {
        if self.shape.menus {
            for pane in mem.layout_panes(layout) {
                if !self.widen_kept_list(mem, layout, pane) {
                    return;
                }
            }
            return;
        }
        let wx = self.shape.list_wx;
        for k in &self.kept {
            if k.layout == layout && mem.alive(k.pane, k.layout) && mem.w(k.pane) == k.game_w * wx {
                mem.set_w(k.pane, k.game_w);
            }
        }
    }

    /// A list's engine about to be set up (`hos_wide_ui_list_setup`, the site `ui.listSetup`; its layout and its own
    /// pane): a list kept at the screen's width is widened now, before the layout is built, to the widest shape's
    /// width ([`crate::ui::Shape::list_wx`]) whatever Ultrawide menus is. The engine counts its item slots here from its
    /// pane's width, once: counted at 16:9, the item quick select's carousel kept 10 slots, and the items past them on
    /// a wider screen got none and were not drawn (the right side cut off as the selection moved right), Extended
    /// chosen in the game too. Its build gives it the width of the shape now ([`Ui::built`]).
    pub fn list_setup(&mut self, mem: &mut impl PaneMem, layout: u64, pane: u64) {
        let wx = self.shape.list_wx;
        if wx <= 1.0
            || (mem.flags(pane) >> 22) & 0xf != TYPE_HOST
            || mem.classify(pane, layout).0.rule != Rule::KeepWide
        {
            return;
        }
        // (its width as the game made it: a node's, where ours is on it now)
        let game_w = self
            .find(pane)
            .map(|i| self.nodes[i])
            .filter(|n| n.size_set != 0.0 && mem.w(pane) == n.size_set)
            .map_or(mem.w(pane), |n| n.size_game);
        self.kept.retain(|k| k.pane != pane && mem.alive(k.pane, k.layout));
        self.kept.push(Kept { pane, layout, game_w });
        if self.shape.menus {
            self.widen_kept_list(mem, layout, pane);
        } else {
            mem.set_w(pane, game_w * wx);
        }
    }

    /// Pane `pane` of `layout`, a list kept at the screen's width, widened now (once: what an earlier call widened is
    /// put back first). `false` when no node is left for it.
    fn widen_kept_list(&mut self, mem: &mut impl PaneMem, layout: u64, pane: u64) -> bool {
        if (mem.flags(pane) >> 22) & 0xf != TYPE_HOST {
            return true;
        }
        let (class, lname) = mem.classify(pane, layout);
        if class.rule != Rule::KeepWide {
            return true;
        }
        let Some(i) = self.take(pane) else { return false };
        self.restore_width(mem, i, pane);
        let wide = self.shape.mwx;
        let n = &mut self.nodes[i];
        n.class = class;
        n.lname = lname;
        n.reclassify = false;
        n.layout = layout;
        n.kind = TYPE_HOST;
        n.wide = wide;
        n.size_game = mem.w(pane);
        n.size_set = n.size_game * wide;
        mem.set_w(pane, n.size_set);
        true
    }
}

impl Ui {
    /// The mod stops: every pane still noted is put back as the game makes it (a list's width as it was, its
    /// transform made again by the game at its next calculate pass), so is every pane of a layout with squeezed panes,
    /// and nothing is noted any more. From the main thread, between the game's frames.
    pub fn release(&mut self, mem: &mut impl PaneMem) {
        for i in 0..self.nodes.len() {
            let n = self.nodes[i];
            if n.key == 0 || n.dead || !mem.alive(n.key, n.layout) {
                continue;
            }
            self.restore_width(mem, i, n.key);
            mem.mark_transform(n.key);
        }
        // (the layouts with squeezed panes: every pane of each made again, as the start's forced pass does. The header
        // and prompt bar are no noted panes, and the game did not remake them from their marked root)
        let mut squeezed: Vec<u64> =
            self.squeezed.iter().filter(|&&(p, l, _)| mem.alive(p, l)).map(|&(_, l, _)| l).collect();
        squeezed.sort_unstable();
        squeezed.dedup();
        for layout in squeezed {
            for pane in mem.layout_panes(layout) {
                mem.mark_transform(pane);
            }
        }
        *self = Ui::new();
    }

    /// The shape changed (a row changed while the game runs, [`crate::ui::TickOut::changed`]): every pane of every
    /// layout noted marked for its transform to be made again. The game makes a pane's transform again only when it is
    /// marked, and not a marked root's panes; the tick's forced presents reach only the layouts drawn in them, so a menu
    /// closed then kept the shape it was opened at (Extended chosen in the game left the pause menu and the item wheel
    /// in the middle 16:9 until the next start). Marked, each is made again the next time it is drawn, by the plan of
    /// the new shape. From the main thread, between the game's frames.
    pub fn remake_all(&mut self, mem: &mut impl PaneMem) {
        let mut layouts: Vec<u64> = self
            .nodes
            .iter()
            .filter(|n| n.key != 0 && !n.dead && n.layout != 0 && mem.alive(n.key, n.layout))
            .map(|n| n.layout)
            .collect();
        layouts.sort_unstable();
        layouts.dedup();
        for layout in layouts {
            for pane in mem.layout_panes(layout) {
                mem.mark_transform(pane);
            }
        }
        // (a list kept at the screen's width given the new shape's width now, closed or not: it lays its items out
        // around the selection from its width as it next opens, before the plan reaches it)
        self.kept.retain(|k| mem.alive(k.pane, k.layout));
        for k in self.kept.clone() {
            mem.set_w(k.pane, k.game_w);
            if let Some(i) = self.find(k.pane) {
                self.nodes[i].size_set = 0.0;
            }
            if self.shape.menus {
                self.widen_kept_list(mem, k.layout, k.pane);
            }
            mem.mark_rect(k.pane);
        }
    }
}

/// A list kept at the screen's width whose engine was set up at [`crate::ui::Shape::list_wx`] ([`Ui::list_setup`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kept {
    /// Its own pane.
    pub pane: u64,
    /// Its layout.
    pub layout: u64,
    /// Its width as the game made it.
    pub game_w: f32,
}

#[cfg(test)]
pub(crate) mod fake {
    //! Panes in a map, for the tests.

    use std::collections::HashMap;

    use super::PaneMem;
    use crate::names::{Class, TextNames};

    /// One fake pane.
    #[derive(Debug, Clone, Default)]
    pub struct FakePane {
        pub layout: u64,
        pub flags: u32,
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
        pub xx: f32,
        pub yy: f32,
        pub dirty: bool,
        pub layout_name: &'static str,
        pub name: &'static str,
    }

    /// Fake panes by address.
    #[derive(Debug, Default)]
    pub struct FakeMem {
        pub panes: HashMap<u64, FakePane>,
    }

    impl FakeMem {
        /// A drawn pane (type 1) of `layout` named `name`, its origin at its centre, at `x`, `y`, `w` x `h`.
        pub fn add(&mut self, pane: u64, layout: u64, names: (&'static str, &'static str), at: [f32; 4]) {
            let origin = 1 + 3; // (across centre, up centre)
            self.panes.insert(
                pane,
                FakePane {
                    layout,
                    flags: (1 << 22) | (origin << 11),
                    x: at[0],
                    y: at[1],
                    w: at[2],
                    h: at[3],
                    xx: 1.0,
                    yy: 1.0,
                    dirty: false,
                    layout_name: names.0,
                    name: names.1,
                },
            );
        }

        pub fn get(&self, pane: u64) -> &FakePane {
            &self.panes[&pane]
        }

        fn at(&mut self, pane: u64) -> &mut FakePane {
            self.panes.entry(pane).or_default()
        }
    }

    impl PaneMem for FakeMem {
        fn layout_of(&self, pane: u64) -> u64 {
            self.panes.get(&pane).map_or(0, |p| p.layout)
        }
        fn flags(&self, pane: u64) -> u32 {
            self.panes.get(&pane).map_or(0, |p| p.flags)
        }
        fn x(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.x)
        }
        fn y(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.y)
        }
        fn w(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.w)
        }
        fn h(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.h)
        }
        fn xx(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.xx)
        }
        fn yy(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.yy)
        }
        fn set_x(&mut self, pane: u64, v: f32) {
            self.at(pane).x = v;
        }
        fn set_y(&mut self, pane: u64, v: f32) {
            self.at(pane).y = v;
        }
        fn set_w(&mut self, pane: u64, v: f32) {
            self.at(pane).w = v;
        }
        fn scale_transform(&mut self, pane: u64, n: u64, k: f32) {
            let p = self.at(pane);
            p.xx *= k;
            if n >= 9 {
                p.yy *= k;
            }
        }
        fn scale_up(&mut self, pane: u64, k: f32) {
            self.at(pane).yy *= k;
        }
        fn mark_rect(&mut self, pane: u64) {
            self.at(pane).dirty = true;
        }
        fn mark_transform(&mut self, pane: u64) {
            self.at(pane).dirty = true;
        }
        fn alive(&self, pane: u64, layout: u64) -> bool {
            layout != 0 && self.layout_of(pane) == layout
        }
        fn classify(&self, pane: u64, _layout: u64) -> (Class, u64) {
            let p = self.panes.get(&pane).cloned().unwrap_or_default();
            let names = TextNames { layout: Some(p.layout_name), pane: Some(p.name) };
            (Class::of(&names), p.layout)
        }
        fn layout_panes(&self, layout: u64) -> Vec<u64> {
            let mut v: Vec<u64> = self.panes.iter().filter(|(_, p)| p.layout == layout).map(|(k, _)| *k).collect();
            v.sort_unstable();
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeMem;
    use super::*;
    use crate::hud::DEFAULT_PLACEMENT;
    use crate::layout::{CANVAS_HALF, CANVAS_HALF_Y};
    use crate::picture::HudArea;
    use crate::ui::{TYPE_NULL, TYPE_PART, TickIn};

    const HUD: u64 = 0x1000;
    const ROOT: u64 = 0x1_0000;
    const HEARTS: u64 = 0x1_00b0;
    const MAP: u64 = 0x1_0160;
    const MIDDLE: u64 = 0x1_0210;

    fn tick(ui: &mut Ui, mem: &FakeMem, ratio: f32, hud_layout: i64) {
        let inp = TickIn {
            ratio,
            hud_layout,
            menus_extended: false,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        ui.tick(&inp, mem);
    }

    /// The HUD's layout: its root across the canvas, the hearts at the top left, the minimap at the bottom right, a
    /// pane in the middle.
    fn hud() -> FakeMem {
        let mut m = FakeMem::default();
        m.add(ROOT, HUD, ("PlayerStatus_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        m.add(HEARTS, HUD, ("PlayerStatus_00", "Pa_HeartGauge_00"), [-1700.0, 950.0, 300.0, 100.0]);
        m.add(MAP, HUD, ("PlayerStatus_00", "N_Map_00"), [1600.0, -800.0, 400.0, 400.0]);
        m.add(MIDDLE, HUD, ("PlayerStatus_00", "N_Middle_00"), [0.0, 0.0, 200.0, 100.0]);
        m
    }

    /// One frame of the game placing the HUD's panes, root first.
    fn place(ui: &mut Ui, mem: &mut FakeMem, own: &[(u64, f32, f32)]) {
        for &(p, x, y) in own {
            mem.set_x(p, x);
            mem.set_y(p, y);
        }
        ui.placed(mem, ROOT, 0, Scope::default());
        for p in [HEARTS, MAP, MIDDLE] {
            ui.placed(mem, p, ROOT, Scope::default());
        }
    }

    #[test]
    fn at_16_9_nothing_is_noted_or_moved() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 0.0, 0);
        place(&mut ui, &mut mem, &[]);
        assert!(!ui.shape().on);
        assert!(ui.node(ROOT).is_none());
        assert_eq!(mem.get(HEARTS).x, -1700.0);
    }

    #[test]
    fn on_an_ultrawide_screen_the_corners_move_out_and_the_middle_stays() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert!(ui.shape().on && ui.shape().ex > 0.0);
        let ex = ui.shape().ex;
        place(&mut ui, &mut mem, &[]);
        assert!(ui.node(HEARTS).is_some_and(|n| n.class.rule == Rule::Left));
        // (the next present plans from what was placed; the frame after applies it)
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(HEARTS).x, -1700.0 - ex, "the hearts out to the left by name");
        assert_eq!(mem.get(MAP).x, 1600.0 + ex, "the minimap out to the right edge");
        assert_eq!(mem.get(MIDDLE).x, 0.0, "the middle stays");
        assert!(ui.force > 0, "the change has every pane remake its transform");
    }

    #[test]
    fn middle_16_9_moves_nothing() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 1);
        // (the plan runs all the same, the loading fade still spans the wider picture)
        let shape = ui.shape();
        assert!(shape.on && shape.fill_x > 1.0, "wider, Middle 16:9: the loading fade spans the picture");
        assert_eq!((shape.ex, shape.ey), (0.0, 0.0), "wider, Middle 16:9: the HUD in the middle");
        place(&mut ui, &mut mem, &[]);
        tick(&mut ui, &mem, 21.0 / 9.0, 1);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(HEARTS).x, -1700.0);
        assert_eq!(mem.get(MAP).x, 1600.0);
    }

    #[test]
    fn a_narrower_screen_moves_in_and_up_and_down() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let (ex, ey) = (ui.shape().ex, ui.shape().ey);
        assert!(ey > 0.0);
        place(&mut ui, &mut mem, &[]);
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(MAP).x, 1600.0 + ex);
        assert_eq!(mem.get(MAP).y, -800.0 - ey, "the minimap down to the screen's bottom");
        assert_eq!(mem.get(HEARTS).y, 950.0 + ey, "the hearts up to its top");
    }

    /// A present with a HUD area: `ratio` the picture's, the HUD layout Screen's edges, Ultrawide menus Centred.
    fn tick_in(ui: &mut Ui, mem: &FakeMem, ratio: f32, hud_area: HudArea) -> crate::ui::TickOut {
        let inp = TickIn {
            ratio,
            hud_layout: 0,
            menus_extended: false,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area,
        };
        ui.tick(&inp, mem)
    }

    #[test]
    fn in_a_headsets_hud_area_the_corners_stop_at_its_edges() {
        // (an eye's picture, 0.9: the hearts and the minimap move out to its edges, where the lenses blur; with a HUD
        // area of 60% x 50% they stop at the area's, drawn as before: the projection is the picture's)
        let corners = |hud_area: HudArea| {
            let mut ui = Ui::new();
            let mut mem = hud();
            tick_in(&mut ui, &mem, 0.9, hud_area);
            place(&mut ui, &mut mem, &[]);
            let out = tick_in(&mut ui, &mem, 0.9, hud_area);
            place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
            let (ex, ey) = (ui.shape().hud_ex, ui.shape().hud_ey);
            assert_eq!((mem.get(HEARTS).x, mem.get(HEARTS).y), (-1700.0 - ex, 950.0 + ey), "the hearts by ex and ey");
            assert_eq!((mem.get(MAP).x, mem.get(MAP).y), (1600.0 + ex, -800.0 - ey), "the minimap by ex and ey");
            assert_eq!(mem.get(MIDDLE).x, 0.0, "the middle stays");
            // (where each one's outer corner lands on the picture: -1 to 1 its edges)
            let on = |x: f32, y: f32| (x / CANVAS_HALF * out.qx, y / CANVAS_HALF_Y * out.qy);
            let ([hx0, _, _, hy1], [_, mx1, my0, _]) = (bounds(&mem, HEARTS), bounds(&mem, MAP));
            ((out.qx, out.qy), on(hx0, hy1), on(mx1, my0))
        };
        let area = HudArea::new(0.6, 0.5);
        let (scales, hearts, map) = corners(area);
        let (whole_scales, whole_hearts, whole_map) = corners(HudArea::WHOLE);
        assert_eq!(scales, whole_scales, "the projection is the picture's");
        for (what, (x, y)) in [("hearts", hearts), ("minimap", map)] {
            assert!(x.abs() <= area.w && y.abs() <= area.h, "{what}'s outer corner inside the area: {x} x {y}");
        }
        assert!(whole_hearts.0 < -area.w && whole_hearts.1 > area.h, "the whole eye: {whole_hearts:?}");
        assert!(whole_map.0 > area.w && whole_map.1 < -area.h, "the whole eye: {whole_map:?}");
    }

    #[test]
    fn a_hud_area_on_a_16_9_picture_moves_the_corners_in_and_nothing_else() {
        let mem = hud();
        // (90% x 90%, as a TV's safe area: the sides 192 and the top and bottom 108 canvas units in, the projection and
        // the screens kept whole the game's)
        let mut ui = Ui::new();
        let out = tick_in(&mut ui, &mem, 0.0, HudArea::new(0.9, 0.9));
        assert_eq!((out.qx, out.qy, out.keep_mask), (0.0, 0.0, 0x1f));
        let shape = ui.shape();
        assert!(shape.on && (shape.hud_ex - -192.0).abs() < 1e-3 && (shape.hud_ey - -108.0).abs() < 1e-3, "{shape:?}");
        assert_eq!((shape.ex, shape.ey, shape.wx), (0.0, 0.0, 1.0 - 192.0 / CANVAS_HALF), "the picture's moves: none");
        assert!(out.line.is_some_and(|l| l.contains("canvas units in a HUD area of 90% x 90%; the menus at 100%")));
        // (the whole picture: the game's, as before)
        let mut ui = Ui::new();
        let out = tick_in(&mut ui, &mem, 0.0, HudArea::WHOLE);
        assert_eq!((out.qx, out.qy, out.keep_mask), (0.0, 0.0, 0x1f));
        assert!(!ui.shape().on);
        assert_eq!(
            out.line.as_deref(),
            Some(
                "wide ui: picture 0.0000: the HUD at 100% of its 16:9 size, its sides moved 0 and its top and bottom 0 \
                 canvas units; the menus at 100%"
            )
        );
    }

    /// The HUD placed over `presents` presents in an area, `extra` panes of its layout placed with it; the presents'
    /// last shape.
    fn in_area(
        mem: &mut FakeMem,
        ratio: f32,
        area: HudArea,
        hud_layout: i64,
        placements: [i32; 3],
        extra: &[u64],
    ) -> Ui {
        let mut ui = Ui::new();
        let rest = at_rest(mem, extra);
        presents(&mut ui, mem, &rest, &area_in(ratio, area, hud_layout, placements));
        ui
    }

    /// A present's input: `ratio` the picture's, in `area`, the HUD layout and custom placements given.
    fn area_in(ratio: f32, area: HudArea, hud_layout: i64, placements: [i32; 3]) -> TickIn {
        TickIn {
            ratio,
            hud_layout,
            menus_extended: false,
            keep_mask: 0,
            keep_forced: false,
            placements,
            hud_area: area,
        }
    }

    /// The HUD's panes and `extra` ones, each where the game places it.
    fn at_rest(mem: &FakeMem, extra: &[u64]) -> Vec<(u64, f32, f32)> {
        [HEARTS, MAP, MIDDLE].iter().chain(extra).map(|&p| (p, mem.get(p).x, mem.get(p).y)).collect()
    }

    /// Three presents on a living planner, the game placing the panes `rest` names after each: those of a layout let
    /// go (0) are gone. Whether any of them changed the shape.
    fn presents(ui: &mut Ui, mem: &mut FakeMem, rest: &[(u64, f32, f32)], inp: &TickIn) -> bool {
        let mut changed = false;
        for _ in 0..3 {
            changed |= ui.tick(inp, mem).changed;
            // (each frame the game places its panes again, at their own size)
            for &(p, x, y) in rest {
                if mem.get(p).layout == 0 {
                    continue;
                }
                mem.set_x(p, x);
                mem.set_y(p, y);
                let q = mem.panes.get_mut(&p).unwrap();
                (q.xx, q.yy) = (1.0, 1.0);
            }
            ui.placed(mem, ROOT, 0, Scope::default());
            for &(p, ..) in rest {
                let layout = mem.get(p).layout;
                if layout != 0 {
                    ui.placed(mem, p, if layout == HUD { ROOT } else { layout }, Scope::default());
                }
            }
        }
        changed
    }

    /// A pane's bounds across and up, its origin at its centre.
    fn bounds(mem: &FakeMem, p: u64) -> [f32; 4] {
        let q = mem.get(p);
        [q.x - q.w * 0.5, q.x + q.w * 0.5, q.y - q.h * 0.5, q.y + q.h * 0.5]
    }

    #[test]
    fn an_area_smaller_than_a_pane_is_held_to_what_holds_it() {
        // (16:9 in an area of 20% x 20%: a pane 1000 wide at the right edge, and the minimap 720 units in from the
        // bottom, are more than its 384 x 216 units hold. The area is held to what holds them at their size: 1000 / 2
        // across, the minimap's 720 / 2 up; every pane inside it)
        const WIDE: u64 = 0x1_0300;
        let mut mem = hud();
        mem.add(WIDE, HUD, ("PlayerStatus_00", "N_Wide_00"), [1420.0, 0.0, 1000.0, 200.0]);
        let ui = in_area(&mut mem, 0.0, HudArea::new(0.2, 0.2), 0, [DEFAULT_PLACEMENT; 3], &[WIDE]);
        let shape = ui.shape();
        assert_eq!((shape.hud_ex, shape.hud_ey), (500.0 - CANVAS_HALF, 360.0 - CANVAS_HALF_Y), "{shape:?}");
        for p in [HEARTS, MAP, WIDE] {
            let [x0, x1, y0, y1] = bounds(&mem, p);
            assert!(x0 >= -500.0 && x1 <= 500.0 && y0 >= -360.0 && y1 <= 360.0, "{p:x}: {x0} {x1} {y0} {y1}");
        }
        assert_eq!(bounds(&mem, WIDE)[1], 500.0, "the pane at the area's edge, its size kept");
        // (an area that holds them is as asked)
        let mut mem = hud();
        mem.add(WIDE, HUD, ("PlayerStatus_00", "N_Wide_00"), [1420.0, 0.0, 1000.0, 200.0]);
        let ui = in_area(&mut mem, 0.0, HudArea::new(0.5, 0.5), 0, [DEFAULT_PLACEMENT; 3], &[WIDE]);
        assert_eq!((ui.shape().hud_ex, ui.shape().hud_ey), (-960.0, -540.0));
    }

    #[test]
    fn the_custom_placement_keeps_a_group_inside_the_hud_area() {
        // (16:9, an area 85% wide: the hearts moved 15% left stop at the area's left edge, past which the whole
        // picture would let them go)
        let hearts_left = |area: HudArea| {
            let mut mem = hud();
            let placements = [crate::hud::pack_placement(-15, 0, 100), DEFAULT_PLACEMENT, DEFAULT_PLACEMENT];
            in_area(&mut mem, 0.0, area, crate::settings::HUD_LAYOUT_CUSTOM, placements, &[]);
            bounds(&mem, HEARTS)[0]
        };
        let edge = 0.85 * CANVAS_HALF;
        let left = hearts_left(HudArea::new(0.85, 1.0));
        assert!(left >= -edge && left < -1562.0 + 1.0, "moved left, inside the area: {left}");
        assert!(hearts_left(HudArea::WHOLE) < -edge, "the whole picture lets them past");
    }

    #[test]
    fn the_hud_area_follows_its_setting_and_the_panes_there_now() {
        // (16:9 on a living planner: in 20% x 20% a pane 1000 wide at the right edge holds the area at 500 units each
        // way; at 50% the area is as asked; back at 20% held again. The pane let go: the area shrinks back to 20% across
        // (384 units), the minimap's frame still holding it at 360 up)
        const WIDE: u64 = 0x1_0300;
        let mut mem = hud();
        mem.add(WIDE, HUD, ("PlayerStatus_00", "N_Wide_00"), [1420.0, 0.0, 1000.0, 200.0]);
        let rest = at_rest(&mem, &[WIDE]);
        let mut ui = Ui::new();
        let moves = |ui: &Ui| (ui.shape().hud_ex + CANVAS_HALF, ui.shape().hud_ey + CANVAS_HALF_Y);
        let none = [DEFAULT_PLACEMENT; 3];
        let (small, half) = (HudArea::new(0.2, 0.2), HudArea::new(0.5, 0.5));
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, small, 0, none));
        assert_eq!(moves(&ui), (500.0, 360.0), "held by the wide pane and the minimap");
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, half, 0, none));
        assert_eq!(moves(&ui), (960.0, 540.0), "50%: as asked");
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, small, 0, none));
        assert_eq!(moves(&ui), (500.0, 360.0), "20% again");
        mem.panes.get_mut(&WIDE).unwrap().layout = 0;
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, small, 0, none));
        assert_eq!(moves(&ui), (384.0, 360.0), "the wide pane gone: no longer held by it");
    }

    #[test]
    fn a_placed_group_holds_the_area_at_its_size_until_it_goes() {
        // (16:9 in 20% x 20%, Custom: the hearts and a magic gauge 900 wide at 125% hold the area at 1187 units across
        // (950 x 1.25 / 0.99), 600 each way. The group gone, its size no longer counts: back to 384)
        const MAGIC: u64 = 0x1_0310;
        let mut mem = hud();
        mem.add(MAGIC, HUD, ("PlayerStatus_00", "Pa_MpGauge_00"), [-1350.0, 850.0, 900.0, 60.0]);
        let rest = at_rest(&mem, &[MAGIC]);
        let mut ui = Ui::new();
        let custom = crate::settings::HUD_LAYOUT_CUSTOM;
        let enlarged = [crate::hud::pack_placement(0, 0, 125), DEFAULT_PLACEMENT, DEFAULT_PLACEMENT];
        let inp = area_in(0.0, HudArea::new(0.2, 0.2), custom, enlarged);
        presents(&mut ui, &mut mem, &rest, &inp);
        let held = 950.0 * 1.25 / crate::hud::PLACE_MARGIN * 0.5;
        assert!((ui.viewport.0 - held).abs() < 1e-3, "held by the group: {:?}", ui.viewport);
        // (the gauge animated by a third of a unit: the group's size, and so the HUD's shape, kept)
        let nudged: Vec<_> = rest.iter().map(|&(p, x, y)| (p, if p == MAGIC { x + 0.3 } else { x }, y)).collect();
        assert!(!presents(&mut ui, &mut mem, &nudged, &inp), "a sub-unit move makes nothing again");
        assert!(!presents(&mut ui, &mut mem, &rest, &inp), "... nor back");
        for p in [HEARTS, MAGIC] {
            mem.panes.get_mut(&p).unwrap().layout = 0;
        }
        presents(&mut ui, &mut mem, &rest, &inp);
        assert_eq!(ui.viewport.0, 384.0, "the group gone: the area as asked across");
        assert_eq!(ui.shape().hud_ex + CANVAS_HALF, 384.0, "... for the HUD's own panes too");
    }

    #[test]
    fn a_minimap_placed_smaller_holds_the_area_at_its_size() {
        // (16:9 in 20% x 20%, Custom: the minimap at 75% holds the area up at 680 x 0.75 / 0.99 / 2 = 258 units, not
        // its frame's own 360. Placed back to its own size and place, its frame holds it at 360 again)
        let mut mem = hud();
        let rest = at_rest(&mem, &[]);
        let mut ui = Ui::new();
        let custom = crate::settings::HUD_LAYOUT_CUSTOM;
        let smaller = [DEFAULT_PLACEMENT, DEFAULT_PLACEMENT, crate::hud::pack_placement(0, 0, 75)];
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, HudArea::new(0.2, 0.2), custom, smaller));
        let held = 680.0 * 0.75 / crate::hud::PLACE_MARGIN * 0.5;
        assert!((ui.viewport.1 - held).abs() < 1e-3, "{:?}", ui.viewport);
        assert!((ui.shape().hud_ey + CANVAS_HALF_Y - held).abs() < 1e-3);
        presents(&mut ui, &mut mem, &rest, &area_in(0.0, HudArea::new(0.2, 0.2), custom, [DEFAULT_PLACEMENT; 3]));
        assert_eq!(ui.shape().hud_ey + CANVAS_HALF_Y, 360.0, "the minimap's own frame");
    }

    #[test]
    fn the_title_cards_frame_is_the_pictures_whatever_the_hud_area() {
        // (16:9 in an area 80% wide: the HUD's spanning panes are drawn 80% wide, the area title card's frame across the
        // whole picture, as its strips are cut)
        const TITLE: u64 = 0x5000;
        const TITLE_ROOT: u64 = 0x5_0000;
        const FRAME: u64 = 0x5_0010;
        let mut mem = hud();
        mem.add(TITLE_ROOT, TITLE, ("Location_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(FRAME, TITLE, ("Location_00", "P_DecoFrameLT_00"), [0.0, 300.0, 3840.0, 200.0]);
        let mut ui = Ui::new();
        let inp = area_in(0.0, HudArea::new(0.8, 1.0), 0, [DEFAULT_PLACEMENT; 3]);
        for _ in 0..3 {
            ui.tick(&inp, &mem);
            ui.placed(&mut mem, TITLE_ROOT, 0, Scope::default());
            ui.placed(&mut mem, FRAME, TITLE_ROOT, Scope::default());
        }
        assert!((ui.shape().wx - 0.8).abs() < 1e-6, "the HUD's spanning panes: {}", ui.shape().wx);
        assert_eq!(ui.node(FRAME).map(|n| n.wide), Some(1.0), "the title card's frame: the picture's");
    }

    #[test]
    fn the_custom_placement_keeps_an_enlarged_group_inside_the_hud_area() {
        // (16:9 in an area of 20% x 20%, held to what holds the HUD's panes at their size: the minimap at 125%, and the
        // hearts and magic at 125% with a magic gauge 900 wide, are bigger than that. The area is held to what holds
        // them at their placement's size: each inside it, at the size asked for)
        const MAGIC: u64 = 0x1_0310;
        let mut mem = hud();
        mem.add(MAGIC, HUD, ("PlayerStatus_00", "Pa_MpGauge_00"), [-1350.0, 850.0, 900.0, 60.0]);
        let enlarged = crate::hud::pack_placement(0, 0, 125);
        let placements = [enlarged, DEFAULT_PLACEMENT, crate::hud::pack_placement(15, 15, 125)];
        let ui =
            in_area(&mut mem, 0.0, HudArea::new(0.2, 0.2), crate::settings::HUD_LAYOUT_CUSTOM, placements, &[MAGIC]);
        let (edge_x, edge_y) = ui.viewport;
        let t = ui.minimap_transform();
        assert_eq!(t.scale, 1.25, "the minimap's size kept");
        let [x0, x1, y0, y1] = crate::screen::MINIMAP_FRAME;
        let (ex, ey) = (ui.shape().hud_ex, ui.shape().hud_ey);
        let at = |v: f32, by: f32| (v + by) * t.scale;
        let (left, right) = (at(x0, ex) + t.x, at(x1, ex) + t.x);
        let (bottom, top) = (at(y0, -ey) + t.y, at(y1, -ey) + t.y);
        assert!(left >= -edge_x && right <= edge_x, "the minimap across: {left} to {right}, the area {edge_x}");
        assert!(bottom >= -edge_y && top <= edge_y, "the minimap up: {bottom} to {top}, the area {edge_y}");
        // (the hearts and magic: the group drawn at 125%, inside the same edges, as the HUD's own panes are)
        for p in [HEARTS, MAGIC] {
            let q = mem.get(p);
            assert!((q.xx - 1.25).abs() < 1e-6, "{p:x} at 125%");
            let (half_w, half_h) = (q.w * q.xx * 0.5, q.h * q.yy * 0.5);
            let (x0, x1, y0, y1) = (q.x - half_w, q.x + half_w, q.y - half_h, q.y + half_h);
            assert!(x0 >= -edge_x && x1 <= edge_x && y0 >= -edge_y && y1 <= edge_y, "{p:x}: {x0} {x1} {y0} {y1}");
        }
        assert!((CANVAS_HALF + ui.shape().hud_ex - edge_x).abs() < 1e-3, "the HUD's panes move to the same edges");
    }

    #[test]
    fn a_hud_area_leaves_held_layouts_and_the_loading_fade_at_the_pictures_sides() {
        // (a dialog's choices, held at the canvas's right edge, and the loading fade's icon at its bottom right: with
        // an area they are where the picture puts them, at 16:9 and on an eye's 0.9)
        const DIALOG: u64 = 0x2000;
        const CHOICES: u64 = 0x2_0010;
        const FADE: u64 = 0x3000;
        const ICON: u64 = 0x3_0010;
        let placed = |ratio: f32, area: HudArea| {
            let mut mem = hud();
            mem.add(DIALOG, DIALOG, ("MessageDialog_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
            mem.add(CHOICES, DIALOG, ("MessageDialog_00", "N_BtnNum_00"), [1500.0, -200.0, 400.0, 300.0]);
            mem.add(FADE, FADE, ("LoadingFade_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
            mem.add(ICON, FADE, ("LoadingFade_00", "N_Icon_00"), [1700.0, -950.0, 120.0, 120.0]);
            let mut ui = Ui::new();
            let inp = TickIn {
                ratio,
                hud_layout: 0,
                menus_extended: false,
                keep_mask: 0,
                keep_forced: false,
                placements: [DEFAULT_PLACEMENT; 3],
                hud_area: area,
            };
            for _ in 0..3 {
                ui.tick(&inp, &mem);
                for (p, x, y) in [(CHOICES, 1500.0, -200.0), (ICON, 1700.0, -950.0)] {
                    mem.set_x(p, x);
                    mem.set_y(p, y);
                }
                for (root, child) in [(DIALOG, CHOICES), (FADE, ICON)] {
                    ui.placed(&mut mem, root, 0, Scope::default());
                    ui.placed(&mut mem, child, root, Scope::default());
                }
            }
            ((mem.get(CHOICES).x, mem.get(CHOICES).y), (mem.get(ICON).x, mem.get(ICON).y))
        };
        let area = HudArea::new(0.85, 0.85);
        assert_eq!(placed(0.0, area), ((1500.0, -200.0), (1700.0, -950.0)), "16:9: where the game has them");
        let eye = placed(0.9, HudArea::WHOLE);
        assert_ne!(eye.1, (1700.0, -950.0), "an eye's picture moves the fade's icon");
        assert_eq!(placed(0.9, area), eye, "... with an area too");
    }

    #[test]
    fn a_pane_of_a_menu_is_not_noted_and_a_layout_let_go_frees_its_panes() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        place(&mut ui, &mut mem, &[]);
        assert!(ui.node(MAP).is_some());
        // (the layout let its panes go: they are no longer its)
        mem.panes.get_mut(&MAP).unwrap().layout = 0;
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert!(ui.node(MAP).is_some_and(|n| n.dead));
        // (a new pane takes the dead one's slot)
        mem.add(0x9_0000, 0x2000, ("PlayerStatus_00", "N_New_00"), [0.0; 4]);
        ui.placed(&mut mem, 0x9_0000, 0, Scope::default());
        assert!(ui.node(MAP).is_none(), "its slot went to the new pane");
        assert!(ui.node(0x9_0000).is_some());
        // (a menu's pane: its parent is not noted)
        ui.placed(&mut mem, 0x7_0000, 0x6_0000, Scope::default());
        assert!(ui.node(0x7_0000).is_none());
    }

    #[test]
    fn a_system_overlay_kept_whole_has_its_header_and_prompts_at_their_own_shape_in_the_middle() {
        const OVERLAY: u64 = 0x4000;
        const FOOTER: u64 = 0x6_0000;
        const BACKGROUND: u64 = 0x6_00b0;
        let mut mem = FakeMem::default();
        mem.add(0x5_ff00, OVERLAY, ("SystemOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(FOOTER, OVERLAY, ("SystemOverlay_00", "N_Footer_00"), [0.0, 0.0, 3840.0, 200.0]);
        mem.add(BACKGROUND, OVERLAY, ("SystemOverlay_00", "P_UpSh_00"), [0.0, 0.0, 3840.0, 200.0]);
        let mut ui = Ui::new();
        ui.note_squeezed(&mem, OVERLAY);
        let mut at = |ratio: f32, keep_mask: u32, menus_extended: bool| {
            let inp = TickIn {
                ratio,
                hud_layout: 0,
                menus_extended,
                keep_mask,
                keep_forced: false,
                placements: [DEFAULT_PLACEMENT; 3],
                hud_area: HudArea::WHOLE,
            };
            ui.tick(&inp, &mem);
            for pane in [FOOTER, BACKGROUND] {
                let p = mem.panes.get_mut(&pane).unwrap();
                (p.x, p.xx, p.yy) = (960.0, 1.0, 1.0);
                ui.placed(&mut mem, pane, 0x5_ff00, Scope::default());
            }
            let (f, b) = (mem.get(FOOTER), mem.get(BACKGROUND));
            assert_eq!((b.x, b.xx), (960.0, 1.0), "the overlay's background stays over the whole picture");
            assert_eq!(f.yy, 1.0);
            (f.x, f.xx)
        };
        // 21:9, the menus centred: the overlay kept whole (the item wheel's background), its prompts in the middle 16:9
        let k = (16.0 / 9.0) / (21.0 / 9.0);
        assert_eq!(at(21.0 / 9.0, 0x15, false), (960.0 * k, k));
        // Full width asks for the stretch, and 16:9 has none
        assert_eq!(at(21.0 / 9.0, 0x1f, false), (960.0, 1.0));
        assert_eq!(at(0.0, 0x15, false), (960.0, 1.0));
    }

    #[test]
    fn a_system_overlay_built_before_the_mod_started_has_its_prompts_squeezed_from_its_root_s_first_placing() {
        // (the mod switched off and on again while SystemOverlay_00 stays built: no ui.layoutBuilt for it, but the
        // start's forced pass places its root, then the panes made from it)
        const OVERLAY: u64 = 0x4000;
        const ROOT: u64 = 0x5_ff00;
        const FOOTER: u64 = 0x6_0000;
        const BACKGROUND: u64 = 0x6_00b0;
        let mut mem = FakeMem::default();
        mem.add(ROOT, OVERLAY, ("SystemOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(FOOTER, OVERLAY, ("SystemOverlay_00", "N_Footer_00"), [0.0, 0.0, 3840.0, 200.0]);
        mem.add(BACKGROUND, OVERLAY, ("SystemOverlay_00", "P_UpSh_00"), [0.0, 0.0, 3840.0, 200.0]);
        let mut ui = Ui::new();
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: false,
            keep_mask: 0x15,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        ui.tick(&inp, &mem);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        for pane in [FOOTER, BACKGROUND] {
            let p = mem.panes.get_mut(&pane).unwrap();
            (p.x, p.xx, p.yy) = (960.0, 1.0, 1.0);
            ui.placed(&mut mem, pane, ROOT, Scope::default());
        }
        let k = (16.0 / 9.0) / (21.0 / 9.0);
        let (f, b) = (mem.get(FOOTER), mem.get(BACKGROUND));
        assert_eq!((f.x, f.xx, f.yy), (960.0 * k, k, 1.0), "the prompts at their own shape in the middle 16:9");
        assert_eq!((b.x, b.xx), (960.0, 1.0), "the overlay's background stays over the whole picture");
        // (placed again, its root seen before: noted once, squeezed once)
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        assert_eq!(ui.squeezed.len(), 1);
    }

    #[test]
    fn the_mod_stopped_has_the_squeezed_overlay_s_panes_remade_at_the_game_s_shape() {
        // (the header and prompt bar are no noted panes: marking the noted root alone left them squeezed in game)
        const OVERLAY: u64 = 0x4000;
        const OTHER: u64 = 0x8000;
        const ROOT: u64 = 0x5_ff00;
        const FOOTER: u64 = 0x6_0000;
        const PROMPT: u64 = 0x6_0060;
        const ELSEWHERE: u64 = 0x9_0000;
        let mut mem = FakeMem::default();
        mem.add(ROOT, OVERLAY, ("SystemOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(FOOTER, OVERLAY, ("SystemOverlay_00", "N_Footer_00"), [0.0, 0.0, 3840.0, 200.0]);
        mem.add(PROMPT, OVERLAY, ("SystemOverlay_00", "Pa_Guide_00"), [0.0, 0.0, 200.0, 60.0]);
        mem.add(ELSEWHERE, OTHER, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        let mut ui = Ui::new();
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: false,
            keep_mask: 0x15,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        ui.tick(&inp, &mem);
        ui.note_squeezed(&mem, OVERLAY);
        ui.placed(&mut mem, FOOTER, ROOT, Scope::default());
        assert!(mem.get(FOOTER).xx < 1.0, "squeezed while the mod runs");
        for p in mem.panes.values_mut() {
            p.dirty = false;
        }
        ui.release(&mut mem);
        for pane in [ROOT, FOOTER, PROMPT] {
            assert!(mem.get(pane).dirty, "{pane:#x}: its transform made again by the game");
        }
        assert!(!mem.get(ELSEWHERE).dirty, "another layout's pane, not noted: left alone");
        assert!(ui.squeezed.is_empty());
    }

    #[test]
    fn a_shape_changed_in_the_game_has_every_pane_of_the_layouts_noted_made_again_a_closed_menu_s_too() {
        // (Ultrawide menus at Extended chosen in the game: the pause menu, closed through the forced presents, was
        // opened again at the middle 16:9 it had. Its panes are no noted panes, only its root, and the game makes no
        // pane again from a marked root)
        const HUD: u64 = 0x2000;
        const MENU: u64 = 0x3000;
        const GONE: u64 = 0x5000;
        const HUD_ROOT: u64 = 0x1_0000;
        const MENU_ROOT: u64 = 0x3_0000;
        const MENU_PANE: u64 = 0x3_0100;
        const GONE_ROOT: u64 = 0x5_0000;
        let mut mem = FakeMem::default();
        mem.add(HUD_ROOT, HUD, ("PlayerStatus_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(MENU_ROOT, MENU, ("PaItemMenu_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(MENU_PANE, MENU, ("PaItemMenu_00", "N_ItemAll_00"), [-1200.0, 0.0, 800.0, 1200.0]);
        mem.add(GONE_ROOT, GONE, ("PaCollectMenu_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        let mut ui = Ui::new();
        let inp = |menus_extended: bool| TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended,
            keep_mask: 0x15,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        assert!(ui.tick(&inp(false), &mem).changed, "the first shape");
        for root in [HUD_ROOT, MENU_ROOT, GONE_ROOT] {
            ui.placed(&mut mem, root, 0, Scope::default());
        }
        ui.placed(&mut mem, MENU_PANE, MENU_ROOT, Scope::default());
        assert!(ui.node(MENU_PANE).is_none(), "a menu's pane is not noted");
        // (a layout the game let go: its root's address is no longer its)
        mem.panes.get_mut(&GONE_ROOT).unwrap().layout = 0;
        assert!(!ui.tick(&inp(false), &mem).changed, "the same shape: nothing to make again");
        for p in mem.panes.values_mut() {
            p.dirty = false;
        }
        assert!(ui.tick(&inp(true), &mem).changed, "Extended chosen");
        ui.remake_all(&mut mem);
        for pane in [HUD_ROOT, MENU_ROOT, MENU_PANE] {
            assert!(mem.get(pane).dirty, "{pane:#x}: its transform made again when it is next drawn");
        }
        assert!(!mem.get(GONE_ROOT).dirty, "a layout let go: left alone");
    }

    #[test]
    fn a_menus_root_is_drawn_smaller_on_a_narrower_screen() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(0x5_0000, 0x3000, ("PauseMenu_00", "RootPane"), [100.0, 0.0, 3840.0, 2160.0]);
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let fit = ui.shape().fit;
        assert!(fit < 1.0);
        ui.placed(&mut mem, 0x5_0000, 0, Scope::default());
        assert_eq!(mem.get(0x5_0000).xx, fit);
        assert_eq!(mem.get(0x5_0000).x, 100.0 * fit);
    }

    #[test]
    fn the_game_over_screens_root_is_not_fitted_on_a_narrower_screen() {
        // (its text and fire are capture panes, taken at the game's place and drawn back at the fitted one: fitted,
        // each capture stage drew them smaller again, the fire off the text, Longshot #4078)
        for ratio in [16.0 / 10.0, 4.0 / 3.0] {
            let mut ui = Ui::new();
            let mut mem = FakeMem::default();
            mem.add(0x5_0000, 0x3000, ("PauseMenu_00", "RootPane"), [100.0, 0.0, 3840.0, 2160.0]);
            mem.add(0x6_0000, 0x3000, ("GameOver_00", "RootPane"), [100.0, 0.0, 3840.0, 2160.0]);
            tick(&mut ui, &mem, ratio, 0);
            let fit = ui.shape().fit;
            assert!(fit < 1.0);
            ui.placed(&mut mem, 0x5_0000, 0, Scope::default());
            ui.placed(&mut mem, 0x6_0000, 0, Scope::default());
            assert_eq!(mem.get(0x5_0000).xx, fit, "another menu's root still fitted");
            assert_eq!(mem.get(0x6_0000).xx, 1.0, "the Game Over's root at the game's size");
            assert_eq!(mem.get(0x6_0000).x, 100.0, "and at the game's place");
        }
    }

    #[test]
    fn the_map_pages_dungeon_map_is_not_fitted_a_second_time() {
        // (a root of its own, drawn in the page's root, whose fit it takes there: Longshot #2069)
        for ratio in [16.0 / 10.0, 4.0 / 3.0] {
            let mut ui = Ui::new();
            let mut mem = FakeMem::default();
            mem.add(ROOT, HUD, ("MapMenu_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
            mem.add(MAP, HUD, ("MapMenu_00", "N_DungeonMap_00"), [100.0, 0.0, 60.0, 80.0]);
            tick(&mut ui, &mem, ratio, 0);
            let fit = ui.shape().fit;
            assert!(fit < 1.0);
            let page = Scope { map: MapMode::Page, ..Scope::default() };
            ui.placed(&mut mem, ROOT, 0, page);
            ui.placed(&mut mem, MAP, 0, page);
            assert_eq!(mem.get(ROOT).xx, fit, "the map page fitted with the menus");
            assert_eq!(mem.get(MAP).xx, 1.0, "its dungeon's map by the page's root alone");
            assert_eq!(mem.get(MAP).x, 100.0);
        }
    }

    #[test]
    fn below_16_9_a_system_overlay_kept_whole_has_its_header_and_prompts_at_their_own_shape_at_the_screens_edges() {
        // (the Load screen's header and Back prompt bar: their layout drawn over the whole picture, stretched up and
        // down on a narrower one, #4078. At their own shape at the picture's width instead, held at the edge each is at)
        const OVERLAY: u64 = 0x4000;
        const ROOT: u64 = 0x5_ff00;
        const HEADER: u64 = 0x6_0000;
        const FOOTER: u64 = 0x6_0060;
        const BACKGROUND: u64 = 0x6_00b0;
        const GAME: f32 = 16.0 / 9.0;
        let mut mem = FakeMem::default();
        mem.add(ROOT, OVERLAY, ("SystemOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(HEADER, OVERLAY, ("SystemOverlay_00", "N_Header_00"), [0.0, 0.0, 3840.0, 240.0]);
        mem.add(FOOTER, OVERLAY, ("SystemOverlay_00", "N_Footer_00"), [0.0, 0.0, 3840.0, 200.0]);
        mem.add(BACKGROUND, OVERLAY, ("SystemOverlay_00", "P_UpSh_00"), [0.0, 0.0, 3840.0, 200.0]);
        let mut ui = Ui::new();
        ui.note_squeezed(&mem, OVERLAY);
        // (the header's top and the prompt bar's bottom at the canvas's edges, as the game puts them)
        let rest =
            [(HEADER, 960.0, CANVAS_HALF_Y - 120.0), (FOOTER, 960.0, -CANVAS_HALF_Y + 100.0), (BACKGROUND, 0.0, 0.0)];
        let at = |ui: &mut Ui, mem: &mut FakeMem, ratio: f32, keep_mask: u32, hud_layout: i64| {
            let inp = TickIn {
                ratio,
                hud_layout,
                menus_extended: false,
                keep_mask,
                keep_forced: false,
                placements: [DEFAULT_PLACEMENT; 3],
                hud_area: HudArea::WHOLE,
            };
            ui.tick(&inp, mem);
            for (pane, x, y) in rest {
                let p = mem.panes.get_mut(&pane).unwrap();
                (p.x, p.y, p.xx, p.yy) = (x, y, 1.0, 1.0);
                ui.placed(mem, pane, ROOT, Scope::default());
            }
            let b = mem.get(BACKGROUND);
            assert_eq!((b.x, b.y, b.xx, b.yy), (0.0, 0.0, 1.0, 1.0), "the overlay's background stays over the picture");
            (mem.get(HEADER).clone(), mem.get(FOOTER).clone())
        };
        // (the HUD at the screen's edges, and at Middle 16:9: the overlay is no HUD, kept at its shape either way)
        for (ratio, hud_layout) in
            [16.0 / 10.0, 4.0 / 3.0].into_iter().flat_map(|r| [(r, 0), (r, crate::settings::HUD_LAYOUT_MIDDLE)])
        {
            // (the menus centred, and Full width: on a narrower picture the menus fit its width either way)
            for keep_mask in [0x15, 0x1d] {
                let (h, f) = at(&mut ui, &mut mem, ratio, keep_mask, hud_layout);
                for (p, name) in [(&h, "header"), (&f, "prompt bar")] {
                    // (the overlay's canvas over the whole picture: a unit across is ratio / (16:9) of one up)
                    let (across, up) = (p.xx * ratio / GAME, p.yy);
                    assert!(
                        (across - up).abs() < 1e-5,
                        "{ratio}, {keep_mask:#x}, HUD {hud_layout}: the {name} at its own shape: {across} x {up}"
                    );
                    assert_eq!(
                        (p.x, p.xx),
                        (960.0, 1.0),
                        "{ratio}, HUD {hud_layout}: the {name} across as the game draws it"
                    );
                }
                let top = h.y + 0.5 * h.h * h.yy;
                let bottom = f.y - 0.5 * f.h * f.yy;
                assert!((top - CANVAS_HALF_Y).abs() < 1e-3, "{ratio}: the header's top at the screen's: {top}");
                assert!(
                    (bottom + CANVAS_HALF_Y).abs() < 1e-3,
                    "{ratio}: the prompt bar's bottom at the screen's: {bottom}"
                );
                // (a footer at y = 0: its rule anchors it to the bottom, not its place's sign to the top)
                let p = mem.panes.get_mut(&FOOTER).unwrap();
                (p.x, p.y, p.xx, p.yy) = (960.0, 0.0, 1.0, 1.0);
                ui.placed(&mut mem, FOOTER, ROOT, Scope::default());
                let f0 = mem.get(FOOTER);
                let up = ratio / GAME;
                assert_eq!(f0.yy, up, "{ratio}: a footer at y=0 at its own shape up");
                assert!(
                    (f0.y - (-CANVAS_HALF_Y + CANVAS_HALF_Y * up)).abs() < 1e-3,
                    "{ratio}: a footer at y=0 anchored to the bottom: {}",
                    f0.y
                );
            }
        }
        // 16:9 has nothing to keep; wider, the middle 16:9's (the test above)
        let (h, f) = at(&mut ui, &mut mem, 0.0, 0x15, 0);
        assert_eq!((h.y, h.xx, h.yy), (CANVAS_HALF_Y - 120.0, 1.0, 1.0));
        assert_eq!((f.y, f.xx, f.yy), (-CANVAS_HALF_Y + 100.0, 1.0, 1.0));
        let (h, _) = at(&mut ui, &mut mem, 21.0 / 9.0, 0x15, 0);
        assert_eq!((h.y, h.yy), (CANVAS_HALF_Y - 120.0, 1.0), "wider, up and down as the game draws it");
    }

    #[test]
    fn the_size_is_drawn_wider_only_for_a_widened_pane() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("Location_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(HEARTS, HUD, ("Location_00", "P_DecoFrameLT_00"), [0.0, 0.0, 3840.0, 100.0]);
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        ui.placed(&mut mem, HEARTS, ROOT, Scope::default());
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert_eq!(ui.size(HEARTS), (None, None), "a wider screen: the title frame's strips reach its sides instead");
        assert!(ui.shape().title_ex > 0.0);
        assert_eq!(ui.size(0xdead), (None, None));
        // (a narrower screen: the frame drawn the screen's width, and its strips' line shorter by the HUD's move)
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        ui.placed(&mut mem, HEARTS, ROOT, Scope::default());
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let (wx, ex) = (ui.shape().wx, ui.shape().ex);
        assert!(wx < 1.0 && ex < 0.0);
        assert_eq!(ui.size(HEARTS), (Some(wx), None), "a frame corner drawn the screen's width");
        assert_eq!(ui.shape().title_ex, ex);
    }

    #[test]
    fn the_title_frame_reaches_the_pictures_side_unless_middle() {
        let mut ui = Ui::new();
        let mem = FakeMem::default();
        tick(&mut ui, &mem, 32.0 / 9.0, 0);
        assert_eq!(ui.shape().title_ex, 1920.0, "the whole extra half width, past the HUD's reach");
        tick(&mut ui, &mem, 16.0 / 9.0, 0);
        assert_eq!(ui.shape().title_ex, 0.0, "16:9: the game's frame");
        tick(&mut ui, &mem, 21.0 / 9.0, crate::settings::HUD_LAYOUT_MIDDLE);
        assert_eq!(ui.shape().title_ex, 0.0, "Middle 16:9: the game's frame");
    }

    #[test]
    fn a_release_puts_the_lists_back_and_forgets_everything() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        mem.panes.get_mut(&ROOT).unwrap().flags = TYPE_HOST << 22;
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: true,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        ui.tick(&inp, &mem);
        ui.built(&mut mem, HUD);
        let mwx = ui.shape().mwx;
        assert!(mwx > 1.0);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "the carousel widened as it is built");
        mem.panes.get_mut(&ROOT).unwrap().dirty = false;
        ui.release(&mut mem);
        assert_eq!(mem.get(ROOT).w, 1000.0, "put back");
        assert!(mem.get(ROOT).dirty);
        assert!(ui.node(ROOT).is_none());
        assert!(!ui.shape().on);
    }

    #[test]
    fn a_list_is_widened_before_its_engine_counts_its_slots_and_once() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        mem.panes.get_mut(&ROOT).unwrap().flags = TYPE_HOST << 22;
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: true,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        };
        ui.tick(&inp, &mem);
        ui.list_setup(&mut mem, HUD, ROOT);
        let mwx = ui.shape().mwx;
        assert!(mwx > 1.0);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "widened as its engine is set up");
        ui.built(&mut mem, HUD);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "built after: widened once, not twice");
    }

    /// The item wheel's carousel, 1000 wide, alone in its layout.
    fn carousel() -> FakeMem {
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        mem.panes.get_mut(&ROOT).unwrap().flags = TYPE_HOST << 22;
        mem
    }

    /// A present at 21:9, with Ultrawide menus Extended or not.
    fn wheel_in(menus_extended: bool) -> TickIn {
        TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended,
            keep_mask: if menus_extended { 0x5 } else { 0x15 },
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
            hud_area: HudArea::WHOLE,
        }
    }

    /// [`wheel_in`]'s present: whether the shape changed.
    fn wheel_tick(ui: &mut Ui, mem: &FakeMem, menus_extended: bool) -> bool {
        ui.tick(&wheel_in(menus_extended), mem).changed
    }

    #[test]
    fn a_carousel_set_up_with_the_menus_centred_counts_the_slots_of_extended_and_is_drawn_at_its_own_width() {
        let mut ui = Ui::new();
        let mut mem = carousel();
        wheel_tick(&mut ui, &mem, false);
        ui.list_setup(&mut mem, HUD, ROOT);
        let wide = (21.0 / 9.0) / (16.0 / 9.0);
        assert_eq!(mem.get(ROOT).w, 1000.0 * wide, "its engine counts the item slots of the widest shape");
        ui.built(&mut mem, HUD);
        assert_eq!(mem.get(ROOT).w, 1000.0, "built: drawn at its own width, the slots past it cut off");
    }

    #[test]
    fn extended_chosen_with_the_item_wheel_closed_gives_its_carousel_the_wider_width_before_it_opens() {
        let mut ui = Ui::new();
        let mut mem = carousel();
        wheel_tick(&mut ui, &mem, false);
        ui.list_setup(&mut mem, HUD, ROOT);
        ui.built(&mut mem, HUD);
        assert!(wheel_tick(&mut ui, &mem, true), "Extended chosen");
        ui.remake_all(&mut mem);
        let mwx = ui.shape().mwx;
        assert!(mwx > 1.0);
        // (the wheel lays its items out around the selection from its width as it opens, before it is placed)
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "at once, closed");
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "placed as it opens, before the plan reaches it: kept");
        wheel_tick(&mut ui, &mem, true);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "planned: still the menus' width, not widened twice");
        assert!(wheel_tick(&mut ui, &mem, false), "Centred again");
        ui.remake_all(&mut mem);
        assert_eq!(mem.get(ROOT).w, 1000.0, "its own width again, closed");
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        assert_eq!(mem.get(ROOT).w, 1000.0);
    }

    #[test]
    fn the_pane_sites_skip_the_planner_only_with_nothing_moved_and_nothing_to_put_back() {
        let mut ui = Ui::new();
        let mut mem = carousel();
        assert!(!ui.panes_planned(), "nothing planned yet");
        wheel_tick(&mut ui, &mem, true);
        assert!(ui.panes_planned(), "the plan runs at 21:9");
        ui.list_setup(&mut mem, HUD, ROOT);
        assert!(mem.get(ROOT).w > 1000.0, "a list widened");
        let at_16_9 = TickIn { ratio: 0.0, ..wheel_in(true) };
        assert!(ui.tick(&at_16_9, &mem).changed);
        assert!(!ui.shape().on, "16:9: nothing moved");
        assert!(ui.panes_planned(), "its width still to be put back");
        ui.remake_all(&mut mem);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        assert_eq!(mem.get(ROOT).w, 1000.0, "put back");
        assert!(!ui.panes_planned());
    }

    #[test]
    fn both_pause_guide_windows_follow_back_even_when_the_footer_spans_the_canvas() {
        const OVERLAY: u64 = 0x4000;
        const PROMPT: u64 = 0x2_0000;
        const WINDOWS: [u64; 2] = [0x2_00b0, 0x2_0160];
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, OVERLAY, ("MenuOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(PROMPT, OVERLAY, ("MenuOverlay_00", "Pa_Guide_00"), [1780.0, -1018.0, 200.0, 120.0]);
        for (pane, name) in WINDOWS.into_iter().zip(["W_GuideBg_00", "W_GuideBg_01"]) {
            mem.add(pane, OVERLAY, ("MenuOverlay_00", name), [2110.0, -1099.0, 4700.0, 160.0]);
            mem.panes.get_mut(&pane).unwrap().flags = (1 << 22) | (8 << 11); // bottom right
        }
        for extended in [false, true, false] {
            for _ in 0..3 {
                wheel_tick(&mut ui, &mem, extended);
                ui.placed(&mut mem, ROOT, 0, Scope::default());
                mem.set_x(PROMPT, 1780.0);
                ui.placed(&mut mem, PROMPT, ROOT, Scope::default());
                for pane in WINDOWS {
                    mem.set_x(pane, 2110.0);
                    ui.placed(&mut mem, pane, ROOT, Scope::default());
                }
            }
            assert_eq!(mem.x(PROMPT), 1780.0 + ui.shape().mex);
            for pane in WINDOWS {
                assert_eq!(mem.x(pane) - mem.x(PROMPT), 330.0);
                assert_eq!(mem.w(pane), 4700.0);
            }
        }
    }

    #[test]
    fn extended_spreads_the_menus_tabs_and_signs_about_the_middle_and_draws_each_highlight_as_much_wider() {
        // (MenuOverlay_00, the pause menu's header: its first tab at -690 with its highlight in the tab's own layout,
        // its second at 0 for the panel's middle tab, and the L sign at -990, as a run's panes showed them)
        const OVERLAY: u64 = 0x4000;
        const TAB_LAYOUT: u64 = 0x8000;
        const ROOT: u64 = 0x5_ff00;
        const TAB: u64 = 0x6_0000;
        const MIDDLE_TAB: u64 = 0x6_00b0;
        const SIGN: u64 = 0x6_0160;
        const HIGHLIGHT: u64 = 0x9_0000;
        let mut mem = FakeMem::default();
        mem.add(ROOT, OVERLAY, ("MenuOverlay_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(TAB, OVERLAY, ("MenuOverlay_00", "Pa_Category_00"), [-690.0, 1000.0, 0.0, 0.0]);
        mem.add(MIDDLE_TAB, OVERLAY, ("MenuOverlay_00", "Pa_Category_01"), [0.0, 1000.0, 0.0, 0.0]);
        mem.add(SIGN, OVERLAY, ("MenuOverlay_00", "T_BtnL_00"), [-990.0, 1000.0, 58.0, 36.0]);
        mem.add(HIGHLIGHT, TAB_LAYOUT, ("PaMenuCategory_00", "P_PlusMenuBg_00"), [-690.0, 1000.0, 540.0, 260.0]);
        let present = |ui: &mut Ui, mem: &FakeMem, menus_extended: bool| {
            let inp = TickIn {
                ratio: 21.0 / 9.0,
                hud_layout: 0,
                menus_extended,
                keep_mask: if menus_extended { 0x5 } else { 0x15 },
                keep_forced: false,
                placements: [DEFAULT_PLACEMENT; 3],
                hud_area: HudArea::WHOLE,
            };
            ui.tick(&inp, mem);
        };
        // (a frame of the game's: each pane placed from its parent's place as drawn, the highlight at its tab's)
        let frame = |ui: &mut Ui, mem: &mut FakeMem| {
            for (p, x) in [(TAB, -690.0), (MIDDLE_TAB, 0.0), (SIGN, -990.0)] {
                mem.set_x(p, x);
            }
            ui.placed(mem, ROOT, 0, Scope::default());
            for p in [TAB, MIDDLE_TAB, SIGN] {
                ui.placed(mem, p, ROOT, Scope::default());
            }
            let tab_x = mem.get(TAB).x;
            mem.set_x(HIGHLIGHT, tab_x);
            ui.placed(mem, HIGHLIGHT, TAB, Scope::default());
        };
        let mut ui = Ui::new();
        for _ in 0..2 {
            present(&mut ui, &mem, false);
            frame(&mut ui, &mut mem);
        }
        assert_eq!((mem.get(TAB).x, mem.get(SIGN).x), (-690.0, -990.0), "Centred: the tab bar as the game draws it");
        assert_eq!(ui.size(HIGHLIGHT).0, None);
        for _ in 0..2 {
            present(&mut ui, &mem, true);
            frame(&mut ui, &mut mem);
        }
        let k = ui.shape().mwx;
        assert_eq!(k, (21.0 / 9.0) / (16.0 / 9.0));
        assert_eq!(mem.get(TAB).x, -690.0 * k, "Extended: the tab at its place times the menus' width factor");
        assert_eq!(mem.get(SIGN).x, -990.0 * k, "... the L sign too");
        assert_eq!(mem.get(MIDDLE_TAB).x, 0.0, "... the middle tab stays");
        assert_eq!(mem.get(HIGHLIGHT).x, -690.0 * k, "the highlight with its tab, not moved again");
        assert_eq!(ui.size(HIGHLIGHT).0, Some(k), "... drawn as much wider");
        for _ in 0..2 {
            present(&mut ui, &mem, false);
            frame(&mut ui, &mut mem);
        }
        assert_eq!((mem.get(TAB).x, mem.get(SIGN).x), (-690.0, -990.0), "Centred again: as the game draws it");
        assert_eq!(ui.size(HIGHLIGHT).0, None);
    }

    #[test]
    fn on_a_narrower_screen_the_minimap_s_icons_move_down_with_its_map_whatever_they_show() {
        // (Longshot #3817: at 4:3 the map picture was moved down to the screen's bottom and its icons were not, 135
        // canvas units above it, as their extents up and down fell. The panes the mod knows by name (N_InOut_00,
        // N_MapIcon_00, Pa_MapIcon_00...) with made-up ones between, at made-up places: the map near the bottom, the
        // icons in the part Pa_MapIcon_00)
        const MAP_LAYOUT: u64 = 0x2000;
        const ICON_LAYOUT: u64 = 0x3000;
        const X: f32 = 1500.0;
        let map = |name| ("MapMenu_00", name);
        let icon = |name| ("Icons", name);
        // (pane, parent, layout, names, its type, place up, height)
        type Row = (u64, u64, u64, (&'static str, &'static str), u32, f32, f32);
        let tree: [Row; 15] = [
            (0x10, 0, MAP_LAYOUT, map("RootPane"), TYPE_NULL, 0.0, 0.0),
            (0x20, 0x10, MAP_LAYOUT, map("N_InOut_00"), TYPE_NULL, 0.0, 100.0),
            (0x30, 0x20, MAP_LAYOUT, map("N_Outer_00"), TYPE_NULL, 0.0, 100.0),
            (0x40, 0x30, MAP_LAYOUT, map("N_MenuIn_00"), TYPE_NULL, 0.0, 100.0),
            (0x50, 0x40, MAP_LAYOUT, map("N_InChallenge_00"), TYPE_NULL, 0.0, 100.0),
            (0x60, 0x50, MAP_LAYOUT, map("N_MapGroup_00"), TYPE_NULL, 0.0, 100.0),
            // (the map's group centred 700 down, past SIDE_Y: moved down by the plan; the picture taller than SIZE_CAP,
            // so only its origin counts)
            (0x70, 0x60, MAP_LAYOUT, map("N_Field_01"), TYPE_NULL, -700.0, 100.0),
            (0x80, 0x70, MAP_LAYOUT, map("P_Map_00"), 1, -700.0, 1000.0),
            (0x90, 0x50, MAP_LAYOUT, map("N_IconGroup_00"), TYPE_NULL, 0.0, 100.0),
            (0xa0, 0x90, MAP_LAYOUT, map("N_MapIcon_00"), TYPE_NULL, -700.0, 100.0),
            (0xb0, 0xa0, MAP_LAYOUT, map("S_IconClip_00"), TYPE_SCISSOR, -700.0, 4000.0),
            (0xc0, 0xb0, MAP_LAYOUT, map("Pa_MapIcon_00"), TYPE_PART, -700.0, 800.0),
            (0xd0, 0xc0, ICON_LAYOUT, icon("P_IconA_00"), 1, -800.0, 80.0),
            (0xe0, 0xc0, ICON_LAYOUT, icon("P_IconB_00"), 1, -400.0, 80.0),
            // (an icon the map page placed, hidden on the minimap since)
            (0xf0, 0xc0, ICON_LAYOUT, icon("P_IconC_00"), 1, -400.0, 80.0),
        ];
        const PICTURE: u64 = 0x80;
        const ANCHOR: u64 = 0x20;
        const STALE_ICON: u64 = 0xf0;
        const ICONS: [u64; 3] = [0xd0, 0xe0, STALE_ICON];
        // (the icons' extents -840..-360: centred 600 down, short of SIDE_Y's 620, so the plan looked into them; then
        // with the map page's icon at 480 up, across the middle)
        for stale_icon_y in [-400.0, 480.0] {
            let mut mem = FakeMem::default();
            for &(pane, _, layout, names, kind, y, h) in &tree {
                mem.add(pane, layout, names, [X, y, 100.0, h]);
                mem.panes.get_mut(&pane).unwrap().flags = (kind << 22) | (4 << 11);
            }
            // (one frame of the game making the transforms, root first: each pane's place on the canvas made from its
            // parent's, with what the mod wrote; how far each pane is from where the game would draw it)
            let frame = |ui: &mut Ui, mem: &mut FakeMem, mode: MapMode| {
                let (mut across, mut down) = (std::collections::HashMap::new(), std::collections::HashMap::new());
                for &(pane, parent, _, _, _, y, _) in &tree {
                    let y = if pane == STALE_ICON { stale_icon_y } else { y };
                    let x_from_parent = across.get(&parent).copied().unwrap_or(0.0);
                    let from_parent = down.get(&parent).copied().unwrap_or(0.0);
                    mem.set_x(pane, X + x_from_parent);
                    mem.set_y(pane, y + from_parent);
                    ui.placed(mem, pane, parent, Scope { map: mode, minimap: IDENTITY, ..Scope::default() });
                    across.insert(pane, mem.get(pane).x - X);
                    down.insert(pane, mem.get(pane).y - y);
                }
                down
            };
            let mut ui = Ui::new();
            let mut down = Default::default();
            for _ in 0..3 {
                tick(&mut ui, &mem, 4.0 / 3.0, 0);
                down = frame(&mut ui, &mut mem, MapMode::Minimap);
            }
            let ey = ui.shape().ey;
            assert!(ey > 0.0);
            assert_eq!(down[&PICTURE], -ey, "the map picture down to the screen's bottom");
            for icon in ICONS {
                assert_eq!(down[&icon], down[&PICTURE], "icon {icon:#x} drawn on the map (an icon at {stale_icon_y})");
            }
            // (the map page, then the minimap's first frame after it, before a present plans it: the reporter saw the
            // whole minimap up for that frame)
            for _ in 0..2 {
                tick(&mut ui, &mem, 4.0 / 3.0, 0);
                frame(&mut ui, &mut mem, MapMode::Page);
            }
            // (the page's own fit scales it about its root: what is checked is that the minimap's move down is not in
            // it)
            let anchor = ui.node(ANCHOR).unwrap();
            assert_eq!((anchor.movedy, anchor.pushedy), (0.0, 0.0), "the map page: no minimap move down");
            down = frame(&mut ui, &mut mem, MapMode::Minimap);
            for pane in std::iter::once(PICTURE).chain(ICONS) {
                assert_eq!(down[&pane], -ey, "{pane:#x} down on the minimap's first frame after the map page");
            }
        }
    }
}
