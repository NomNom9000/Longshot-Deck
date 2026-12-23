//! A list the player puts in order: a Box with `onReorder`, its children the items, each with its drag handle (a Box
//! with `part: "handle"`) somewhere in it. The pointer takes an item by its handle and drags it; with the focus in an
//! item, Ctrl+Space or the controller's Y grabs it, Up and Down move it, Enter, Space or Y drop it and Back (Esc, B)
//! puts it back. The others make way as it moves (painted so: the layout is untouched). A drop at another place tells
//! the mod (`onReorder`, `{from, to}`), and the items stay shown in their new places until it gives its children in
//! that order, or for [`WAIT`] seconds when it does not (the move refused: they go back). A list with `reorderSplit`
//! is two, one above the other: an item takes places on its own side only.

use super::{Core, inside};
use crate::events::{Kind as Ev, Payload};
use crate::input::{Input, button, flag, nav as navb};
use crate::ops::{Kind, Part, want};
use crate::paint::Hit;
use crate::widgets::{Drag, Key, Reorder, ReorderPointer};

/// Space's virtual-key code (with Ctrl: grab).
const SPACE: u16 = 0x20;
/// How long a dropped item waits in its new place for the mod's new order, seconds.
const WAIT: f32 = 1.5;
/// How long an item put back takes to settle, seconds.
const SETTLE: f32 = 0.25;
/// The time constant of the items' slide, seconds.
const SLIDE: f32 = 0.045;
/// How far the pointer moves before a press on a handle is a drag, virtual px.
const SLOP: f32 = 4.0;
/// A drag this near its Scroll's top or bottom scrolls it, virtual px.
const EDGE: f32 = 56.0;
/// How fast it scrolls at the edge itself, virtual px a second.
const EDGE_SPEED: f32 = 900.0;

impl Reorder {
    /// Item `i`'s place among all the list's children (`items` leaves out those that do not show).
    fn place(&self, i: usize) -> usize {
        self.items.get(i).and_then(|item| self.children.iter().position(|c| c == item)).unwrap_or(i)
    }
}

/// The first and the last of `items` (children of `children`, in its order) that item `from` may take: all of them, or
/// those on its side of `split`, the index among the children of the second side's first.
fn bounds(split: Option<u32>, children: &[u32], items: &[u32], from: usize) -> [usize; 2] {
    let all = [0, items.len().saturating_sub(1)];
    let Some(split) = split else { return all };
    let first = children.iter().take(split as usize);
    // (the items of the first side that show: a hidden child counts towards the split and is no item)
    let cut = first.filter(|c| items.contains(c)).count();
    if from < cut { [0, cut - 1] } else { [cut, all[1]] }
}

/// Where each item shows while item `from` takes place `to`, as an offset down from its own place: `spans` each item's
/// top and height. The items between make way by the held one's height and the gap.
fn offsets(spans: &[[f32; 2]], from: usize, to: usize) -> Vec<f32> {
    let mut out = vec![0.0; spans.len()];
    let (Some(f), Some(t)) = (spans.get(from), spans.get(to)) else { return out };
    let gap = spans.windows(2).next().map_or(0.0, |w| w[1][0] - w[0][0] - w[0][1]);
    for (i, o) in out.iter_mut().enumerate() {
        if from < i && i <= to {
            *o = -(f[1] + gap);
        } else if to <= i && i < from {
            *o = f[1] + gap;
        }
    }
    out[from] = if to > from { t[0] + t[1] - f[0] - f[1] } else { t[0] - f[0] };
    out
}

/// The place item `from` dragged `by` down takes: past each item whose middle its leading edge has passed.
fn aimed(spans: &[[f32; 2]], from: usize, by: f32) -> usize {
    let Some(f) = spans.get(from) else { return from };
    let (top, bottom) = (f[0] + by, f[0] + f[1] + by);
    let middle = |s: &[f32; 2]| s[0] + s[1] * 0.5;
    let down = spans.iter().skip(from + 1).take_while(|s| bottom > middle(s)).count();
    if down > 0 {
        return from + down;
    }
    from - spans.iter().take(from).rev().take_while(|s| top < middle(s)).count()
}

impl Core {
    /// The item control (or handle) `k` is in: its reorderable list and the list's child.
    fn reorder_item(&self, k: Key) -> Option<(Key, u32)> {
        let doc = self.mods.get(&k.0)?;
        let mut id = k.1;
        for _ in 0..crate::caps::DEPTH {
            let parent = doc.nodes.get(&id)?.parent;
            if parent == 0 {
                break;
            }
            if doc.nodes.get(&parent)?.props.want & want::REORDER != 0 {
                return Some(((k.0, parent), id));
            }
            id = parent;
        }
        None
    }

    /// The player moves the item `k` is in to place `to` among its list's children at once (`mod test`'s
    /// `game.ui.reorder`, drawn or not): whether it is an item of a list with `onReorder` and `to` one of its places.
    pub fn reorder_now(&mut self, k: Key, to: usize) -> bool {
        let Some((list, child)) = self.reorder_item(k) else { return false };
        let Some(node) = self.mods.get(&list.0).and_then(|d| d.nodes.get(&list.1)) else {
            return false;
        };
        let children = &node.children;
        let Some(from) = children.iter().position(|c| *c == child).filter(|_| to < children.len()) else {
            return false;
        };
        // (no item crosses the split)
        if node.props.reorder_split.is_some_and(|s| (from < s as usize) != (to < s as usize)) {
            return false;
        }
        if from != to {
            #[allow(clippy::cast_possible_truncation)]
            self.post_if(list, want::REORDER, Ev::Reorder, Payload::Places(from as u32, to as u32));
        }
        true
    }

    /// The list's items as laid out (the children that show), and each one's top and height, virtual px.
    fn reorder_spans(&self, list: Key) -> Option<(Vec<u32>, Vec<[f32; 2]>)> {
        let doc = self.mods.get(&list.0)?;
        let root = self.roots.get(&(list.0, doc.root_of(list.1)))?;
        Some(
            doc.nodes
                .get(&list.1)?
                .children
                .iter()
                .filter_map(|c| {
                    let n = root.layout.index.get(c).and_then(|i| root.layout.nodes.get(*i))?;
                    (n.computed.layout.display != taffy::style::Display::None).then_some((*c, [n.rect[1], n.rect[3]]))
                })
                .unzip(),
        )
    }

    /// A hold of the item control `k` is in; none while a drop still waits for its mod, or with one item alone.
    fn reorder_of(&self, k: Key) -> Option<Reorder> {
        if self.widgets.reorder.as_ref().is_some_and(|r| r.released.is_none() || r.from != r.to) {
            return None;
        }
        let (list, child) = self.reorder_item(k)?;
        let (items, _) = self.reorder_spans(list)?;
        let from = items.iter().position(|i| *i == child)?;
        if items.len() < 2 {
            return None;
        }
        let node = self.mods.get(&list.0)?.nodes.get(&list.1)?;
        let (children, split) = (node.children.clone(), node.props.reorder_split);
        let bounds = bounds(split, &children, &items, from);
        let shift = vec![0.0; items.len()];
        Some(Reorder {
            list,
            source: k,
            children,
            items,
            from,
            to: from,
            split,
            bounds,
            pointer: None,
            shift,
            released: None,
            easing: false,
        })
    }

    /// An item is held (by the pointer or the keys).
    pub(super) fn reorder_held(&self) -> Option<&Reorder> {
        self.widgets.reorder.as_ref().filter(|r| r.released.is_none())
    }

    /// The items still slide, or wait for their mod.
    pub(super) fn reorder_moving(&self) -> bool {
        self.widgets.reorder.as_ref().is_some_and(|r| r.easing || r.released.is_some())
    }

    /// The compact key of this input is the reorder's: an item is held, or it is the controller's Y with the focus in an
    /// item that can be taken.
    pub(super) fn reorder_takes_compact(&self, inp: &Input) -> bool {
        if inp.nav & navb::COMPACT == 0 || self.editor.is_some() || self.widgets.listening.is_some() {
            return false;
        }
        // (while a drop still waits for its mod no item can be taken, but Y on one is still not the compact key)
        let waiting = self.widgets.reorder.as_ref().is_some_and(|r| r.released.is_some() && r.from != r.to);
        self.reorder_held().is_some()
            || (inp.has(flag::PAD)
                && self.widgets.popup.is_none()
                && self.window_focus.is_some()
                && self
                    .focus
                    .is_some_and(|f| self.reorder_of(f).is_some() || waiting && self.reorder_item(f).is_some()))
    }

    /// The keys and the controller on a reorderable list: whether the hold took this input.
    pub(super) fn reorder_keys(&mut self, inp: &Input) -> bool {
        // The pause page already resolved Y and Ctrl+Space. The current prompt device
        // can have changed since that controller read, especially during playback.
        let pickup = (inp.nav & navb::COMPACT != 0 && inp.has(flag::PAD))
            || (inp.nav & navb::REORDER != 0
                && self.pause_footer.focus().is_none()
                && self.widgets.popup.is_none()
                && self.focus.is_some_and(|key| self.in_pause_body(key)));
        if let Some(pointer) = self.reorder_held().map(|r| r.pointer.is_some()) {
            if inp.nav & navb::BACK != 0 {
                self.reorder_cancel();
            } else if pointer {
                // (the pointer holds it: its release drops it)
            } else if inp.nav & (navb::UP | navb::DOWN) != 0 {
                self.reorder_step_by(inp.nav & navb::UP != 0);
            } else if inp.nav & navb::CONFIRM != 0 || pickup || inp.keys.contains(&SPACE) {
                self.reorder_drop();
            }
            return inp.nav != 0 || !inp.keys.is_empty();
        }
        if !(pickup || inp.has(flag::CTRL) && inp.keys.contains(&SPACE)) {
            return false;
        }
        let Some(key) = self.focus else { return false };
        // A new footer row or a floating window can cover the focused item without moving focus.
        if self.in_pause_body(key)
            && !self.hosted.is_some_and(|(page, _)| {
                self.hits_of(page).iter().any(|h| (h.serial, h.id) == key && self.hit_enabled(page, h))
            })
        {
            return false;
        }
        let Some(r) = self.reorder_of(key) else { return false };
        let (list, from) = (r.list, r.place(r.from));
        self.widgets.reorder = Some(r);
        self.reorder_tell(list, Some(from));
        true
    }

    /// A held item moved a place by the keys, kept in view.
    fn reorder_step_by(&mut self, up: bool) {
        let Some(r) = self.widgets.reorder.as_mut() else { return };
        let [lo, hi] = r.bounds;
        r.to = if up { r.to.saturating_sub(1).max(lo) } else { (r.to + 1).min(hi) };
        r.easing = true;
        let (list, from, to, now) = (r.list, r.from, r.to, r.shift.get(r.from).copied().unwrap_or(0.0));
        self.dirty_root_of(list);
        if let Some((_, spans)) = self.reorder_spans(list)
            && let Some(f) = self.focus
        {
            let by = offsets(&spans, from, to).get(from).copied().unwrap_or(0.0) - now;
            self.reveal_moved(f, by);
        }
    }

    /// Only the frontmost pointer target can act as a handle.
    pub(super) fn reorder_handle(&self, h: &Hit) -> bool {
        let key = (h.serial, h.id);
        h.props.part == Some(Part::Handle)
            && (!self.in_pause_body(key) || (!h.props.disabled && self.node_enabled(key)))
            && self.reorder_item(key).is_some()
    }

    /// A handle consumes the press even if its item cannot be taken right now.
    pub(super) fn reorder_press(&mut self, w: Key, h: &Hit, p: [f32; 2]) {
        let k = (h.serial, h.id);
        let Some(mut r) = self.reorder_of(k) else { return };
        let scroll = h.scrollers.first().map(|s| (*s, self.scroll_now(*s)));
        r.pointer = Some(ReorderPointer { y: p[1], scroll, moved: false });
        let (list, from, place) = (r.list, r.from, r.place(r.from));
        let item = r.items.get(from).copied();
        // (the focus on the item's first control, nothing scrolled for it: the keys go on from there)
        let first = self.hits_of(w).into_iter().find(|x| {
            x.serial == list.0
                && x.kind.focusable()
                && !x.props.disabled
                && self.reorder_item((x.serial, x.id)).map(|i| (i.0, Some(i.1))) == Some((list, item))
        });
        self.end_edit(true);
        if let Some(x) = first {
            self.set_focus_still((x.serial, x.id));
        }
        self.press = None;
        self.widgets.reorder = Some(r);
        self.widgets.drag = Some(Drag::Reorder);
        self.reorder_tell(list, Some(place));
    }

    /// The pointer moved while it holds an item.
    pub(super) fn reorder_pointer(&mut self, p: [f32; 2]) {
        let Some(list) = self.reorder_held().map(|r| r.list) else { return };
        let slop = SLOP * self.scale_of(list);
        if let Some(pointer) = self.widgets.reorder.as_mut().and_then(|r| r.pointer.as_mut()) {
            pointer.moved |= (p[1] - pointer.y).abs() > slop;
        }
        self.reorder_aim();
    }

    /// The held item under the pointer, and the place it would take.
    fn reorder_aim(&mut self) {
        let Some(r) = self.reorder_held() else { return };
        let Some(pointer) = r.pointer.filter(|p| p.moved) else { return };
        let (list, from, [lo, hi]) = (r.list, r.from, r.bounds);
        let Some((_, spans)) = self.reorder_spans(list) else { return };
        let (Some(first), Some(own), Some(last)) = (spans.get(lo), spans.get(from), spans.get(hi)) else { return };
        let scrolled = pointer.scroll.map_or(0.0, |(sk, then)| self.scroll_now(sk) - then);
        let by = (self.pointer_at[1] - pointer.y) / self.scale_of(list) + scrolled;
        // (it stays within its list, on its side of the split)
        let by = by.max(first[0] - own[0]).min(last[0] + last[1] - own[0] - own[1]);
        let to = aimed(&spans, from, by);
        let Some(r) = self.widgets.reorder.as_mut() else { return };
        let changed = r.to != to || r.shift.get(from).is_some_and(|s| (s - by).abs() > 0.01);
        r.to = to;
        if let Some(s) = r.shift.get_mut(from) {
            *s = by;
        }
        if changed {
            r.easing = true;
            self.dirty_root_of(list);
        }
    }

    /// The held item let go where it would go now: its mod told when that is another place.
    pub(super) fn reorder_drop(&mut self) {
        let Some(r) = self.widgets.reorder.as_mut().filter(|r| r.released.is_none()) else { return };
        r.released = Some(if r.from == r.to { SETTLE } else { WAIT });
        r.pointer = None;
        r.easing = true;
        // (the mod is told places among all the list's children, hidden ones counted, as `game.ui.reorder` counts them)
        let (list, from, to) = (r.list, r.place(r.from), r.place(r.to));
        if self.widgets.drag == Some(Drag::Reorder) {
            self.widgets.drag = None;
        }
        if from != to {
            #[allow(clippy::cast_possible_truncation)]
            self.post_if(list, want::REORDER, Ev::Reorder, Payload::Places(from as u32, to as u32));
        }
        self.reorder_tell(list, None);
    }

    /// The held item put back.
    pub(super) fn reorder_cancel(&mut self) {
        if let Some(r) = self.widgets.reorder.as_mut().filter(|r| r.released.is_none()) {
            r.to = r.from;
        }
        self.reorder_drop();
    }

    /// A hold of the keys' ended (the pointer pressed somewhere).
    pub(super) fn reorder_cancel_keys(&mut self) {
        if self.reorder_held().is_some_and(|r| r.pointer.is_none()) {
            self.reorder_cancel();
        }
    }

    /// The mod told which item is held now (none: -1).
    fn reorder_tell(&mut self, list: Key, held: Option<usize>) {
        #[allow(clippy::cast_precision_loss)]
        let n = held.map_or(-1.0, |i| i as f64);
        self.post_if(list, want::GRAB, Ev::Grab, Payload::Number(n));
        self.dirty_root_of(list);
    }

    /// The hold forgotten, its items at their own places.
    fn reorder_end(&mut self) {
        let Some(r) = self.widgets.reorder.take() else { return };
        if self.widgets.drag == Some(Drag::Reorder) {
            self.widgets.drag = None;
        }
        if r.released.is_none() {
            self.reorder_tell(r.list, None);
        }
        self.dirty_root_of(r.list);
    }

    /// A present of a hold: ended when its list changed, went or is not shown (`order`: the roots shown); the Scroll
    /// followed at its edges; the items slid towards their places.
    pub(super) fn reorder_step(&mut self, input: &Input, order: &[Key]) {
        let Some(r) = &self.widgets.reorder else { return };
        let (list, held, split) = (r.list, r.released.is_none(), r.split);
        let doc = self.mods.get(&list.0);
        let node = doc.and_then(|d| d.nodes.get(&list.1));
        let shown = doc.is_some_and(|d| order.contains(&(list.0, d.root_of(list.1))));
        let changed = |n: &crate::ops::NodeProps| held && (n.want & want::REORDER == 0 || n.reorder_split != split);
        if !shown || node.is_none_or(|n| n.children != r.children || changed(&n.props)) {
            self.reorder_end();
            return;
        }
        // (a hold of the keys' lasts while the focus stays in its item)
        if held && r.pointer.is_none() {
            let item = r.items.get(r.from).copied();
            if self.focus.and_then(|f| self.reorder_item(f)).map(|i| (i.0, Some(i.1))) != Some((list, item)) {
                self.reorder_cancel();
            }
        }
        // (the button no longer down with no release heard: put back)
        if self.reorder_held().is_some_and(|r| r.pointer.is_some())
            && input.buttons & button::LEFT == 0
            && input.released & button::LEFT == 0
        {
            self.reorder_cancel();
        }
        let dt = input.dt.max(0.0);
        if let Some(left) = self.widgets.reorder.as_mut().and_then(|r| r.released.as_mut()) {
            *left -= dt;
            if *left <= 0.0 {
                self.reorder_end();
                return;
            }
        }
        self.reorder_autoscroll(dt);
        self.reorder_aim();
        let Some((_, spans)) = self.reorder_spans(list) else { return };
        let Some(r) = self.widgets.reorder.as_mut() else { return };
        if spans.len() != r.shift.len() {
            self.reorder_end();
            return;
        }
        let k = 1.0 - (-dt / SLIDE).exp();
        let under_pointer = r.pointer.filter(|p| p.moved).map(|_| r.from);
        let (mut moved, mut easing) = (false, false);
        for (i, (now, to)) in r.shift.iter_mut().zip(offsets(&spans, r.from, r.to)).enumerate() {
            if Some(i) == under_pointer || (*now - to).abs() <= f32::EPSILON {
                continue;
            }
            *now = if (to - *now).abs() < 0.5 { to } else { *now + (to - *now) * k };
            moved = true;
            easing |= (*now - to).abs() > f32::EPSILON;
        }
        r.easing = easing;
        if moved {
            self.dirty_root_of(list);
        }
    }

    /// A drag near the top or the bottom of its Scroll's view scrolls it.
    fn reorder_autoscroll(&mut self, dt: f32) {
        let Some(pointer) = self.reorder_held().and_then(|r| r.pointer.filter(|p| p.moved)) else { return };
        let Some((sk, _)) = pointer.scroll else { return };
        let Some(w) = self.window_focus else { return };
        let Some(view) =
            self.hits_of(w).iter().find(|h| (h.serial, h.id) == sk && h.kind == Kind::Scroll).map(|h| h.visible)
        else {
            return;
        };
        let p = self.pointer_at;
        if !inside([view[0], f32::MIN, view[2], f32::MAX], p) {
            return;
        }
        let edge = EDGE * self.scale_of(sk);
        let near = if p[1] < view[1] + edge {
            -((view[1] + edge - p[1]) / edge).min(1.0)
        } else if p[1] > view[3] - edge {
            ((p[1] - view[3] + edge) / edge).min(1.0)
        } else {
            return;
        };
        let now = self.scroll_now(sk);
        let most = self.scroll_most(sk);
        let to = (now + near * EDGE_SPEED * dt).clamp(0.0, if most.is_finite() { most.max(0.0) } else { 0.0 });
        if (to - now).abs() > f32::EPSILON {
            self.widgets.easing.remove(&sk);
            self.widgets.scroll.entry(sk).or_insert([0.0; 2])[1] = to;
            self.dirty_root_of(sk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{aimed, bounds, offsets};

    /// Rows 40 tall with 4 between.
    const SPANS: [[f32; 2]; 4] = [[0.0, 40.0], [44.0, 40.0], [88.0, 40.0], [132.0, 40.0]];

    #[test]
    fn the_items_between_make_way_by_the_held_ones_height_and_the_gap() {
        assert_eq!(offsets(&SPANS, 0, 2), [88.0, -44.0, -44.0, 0.0]);
        assert_eq!(offsets(&SPANS, 3, 1), [0.0, 44.0, 44.0, -88.0]);
        assert_eq!(offsets(&SPANS, 2, 2), [0.0; 4]);
        // (a taller held row: the others move by its height, it by theirs)
        let tall = [[0.0, 100.0], [104.0, 40.0], [148.0, 40.0]];
        assert_eq!(offsets(&tall, 0, 2), [88.0, -104.0, -104.0]);
    }

    #[test]
    fn a_drag_takes_a_place_as_its_edge_passes_a_middle() {
        assert_eq!(aimed(&SPANS, 1, 0.0), 1);
        assert_eq!(aimed(&SPANS, 1, 23.0), 1, "its bottom short of the next one's middle");
        assert_eq!(aimed(&SPANS, 1, 25.0), 2);
        assert_eq!(aimed(&SPANS, 1, -25.0), 0);
        assert_eq!(aimed(&SPANS, 0, 500.0), 3, "past the end: the last");
        assert_eq!(aimed(&SPANS, 3, -500.0), 0);
    }

    #[test]
    fn an_item_takes_places_on_its_side_of_the_split_only() {
        let (children, items) = ([1, 2, 3, 4], [1, 2, 3, 4]);
        assert_eq!(bounds(None, &children, &items, 3), [0, 3]);
        assert_eq!(bounds(Some(3), &children, &items, 0), [0, 2]);
        assert_eq!(bounds(Some(3), &children, &items, 3), [3, 3]);
        // (a split at either end is one list)
        assert_eq!(bounds(Some(0), &children, &items, 2), [0, 3]);
        assert_eq!(bounds(Some(9), &children, &items, 2), [0, 3]);
        // (child 2 hidden: it counts towards the split, and is no item)
        assert_eq!(bounds(Some(2), &children, &[1, 3, 4], 0), [0, 0]);
        assert_eq!(bounds(Some(2), &children, &[1, 3, 4], 2), [1, 2]);
    }
}
