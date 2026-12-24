//! Input for the visible part of a registered page, underneath its prompts and floating windows.

use super::{Core, Dir, Drag, Hit, Key, Kind, inside};
use crate::draw::{intersect, nonempty, uncovered};
use crate::input::{Input, PauseNavigation, flag, nav, vk};

/// One painted page can be queried by focus, hover, help, clicks and the cursor in a single tick.
/// Only store the resolved geometry. A re-paint discards it, and covers can change without painting.
pub(super) struct Coverage {
    root: Key,
    clip: [f32; 4],
    covers: Vec<[f32; 4]>,
    visible: Vec<[f32; 4]>,
}

/// Focus before an in-flight tick. The visit and action keys prevent restoration
/// onto another page or a replacement button with the same label.
pub(crate) struct PauseFocus {
    visit: u64,
    body: Option<Key>,
    footer: Option<u64>,
    tab_focus: Option<(Key, u32)>,
}

// Keep only selections actually changed during this tick. Moving within a List or
// Tabs can change the next Confirm without changing the focused node at all.
pub(super) enum Selection {
    List {
        key: Key,
        previous: Option<(u32, Option<u32>)>,
        scroll: Option<[f32; 2]>,
        easing: Option<crate::scroll::ScrollMotion>,
    },
    Tab {
        key: Key,
        previous: Option<u32>,
        offset: Option<f32>,
    },
}

fn restore<T>(map: &mut std::collections::HashMap<Key, T>, key: Key, previous: Option<T>) {
    if let Some(value) = previous {
        map.insert(key, value);
    } else {
        map.remove(&key);
    }
}

impl Core {
    pub(super) fn select_list_row(&mut self, key: Key, row: u32, selected: Option<u32>) {
        let previous = self.widgets.list.insert(key, (row, selected));
        if self.in_pause_body(key) {
            self.pause_selections.push(Selection::List {
                key,
                previous,
                scroll: self.widgets.scroll.get(&key).copied(),
                easing: self.widgets.easing.get(&key).copied(),
            });
        }
    }

    pub(crate) fn pause_focus(&self) -> Option<PauseFocus> {
        let visit = self.pause_body?.input_page?;
        if self.pause_window_focused() {
            return None;
        }
        Some(PauseFocus { visit, body: self.focus, footer: self.pause_footer.focus_key(), tab_focus: self.tab_focus })
    }

    pub(crate) fn undo_pause_focus(&mut self, before: PauseFocus) {
        if self.pause_body.and_then(|body| body.input_page) != Some(before.visit) || self.pause_window_focused() {
            return;
        }
        self.pause_footer.restore_focus(before.footer);
        self.tab_focus = before.tab_focus;
        while let Some(selection) = self.pause_selections.pop() {
            match selection {
                Selection::List { key, previous, scroll, easing } => {
                    restore(&mut self.widgets.list, key, previous);
                    restore(&mut self.widgets.scroll, key, scroll);
                    restore(&mut self.widgets.easing, key, easing);
                    self.dirty_root_of(key);
                }
                Selection::Tab { key, previous, offset } => {
                    restore(&mut self.widgets.tab, key, previous);
                    restore(&mut self.widgets.tab_off, key, offset);
                    self.dirty_root_of(key);
                }
            }
        }
        if self.focus != before.body {
            // This tick's events were discarded. Don't send another Focus/Blur pair.
            if let Some(key) = self.focus.take() {
                self.dirty_root_of(key);
            }
            if let Some(key) = before.body.filter(|&k| self.in_pause_body(k) && self.node_enabled(k)) {
                self.focus = Some(key);
                self.dirty_root_of(key);
            }
        }
    }

    pub(super) fn cancel_capture(&mut self, key: Key, input: &Input) -> bool {
        // Only a live page capture may consume this recorded command. In
        // particular it must never become Back in another window or the game.
        if input.host.as_ref().is_some_and(|h| h.pause_playback && h.pause_cancel) && self.input_visit(key).is_some() {
            return true;
        }
        // Text input delivers Escape as an editing key, including in an earlier
        // present merged ahead of a click. It has no renderer navigation bit.
        let back = input.nav & nav::BACK != 0;
        if input.focus_in == 0
            && !input.pause_pointer_isolated()
            && (back || input.keys.contains(&vk::ESCAPE))
            && let Some(visit) = self.input_visit(key)
        {
            // A Back already in the controller sample replays through normal navigation.
            if input.host.as_ref().and_then(|h| h.pause_nav).is_some_and(|n| n & nav::BACK == 0) {
                self.out.pause_cancelled = Some(visit);
            }
            return true;
        }
        back
    }

    fn cancel_pause_pointer(&mut self) {
        self.pause_footer.cancel_pointer();
        if let Some(key) = self.press.filter(|&k| self.in_pause_body(k)) {
            self.press = None;
            self.dirty_root_of(key);
        }
        if self.pause_drag_target().is_some() {
            if self.widgets.drag == Some(Drag::Reorder) {
                self.reorder_cancel();
            }
            self.end_drag();
        }
    }

    pub(super) fn release_page_captures(&mut self) {
        self.cancel_pause_pointer();
        if self.entered.is_some_and(|k| self.in_pause_body(k)) {
            self.enter(None);
        }
        if self.reorder_held().is_some_and(|r| self.in_pause_body(r.list)) {
            self.reorder_cancel();
        }
        if self.widgets.popup.is_some_and(|p| self.in_pause_body(p.key)) {
            self.close_popup();
        }
        if self.widgets.listening.is_some_and(|k| self.in_pause_body(k)) {
            self.set_listening(None);
        }
        if self.editor.as_ref().is_some_and(|e| self.in_pause_body(e.0)) {
            self.end_edit(true);
        }
    }

    /// Route the recorded controller separately from the player's windows. Do this after
    /// merging presents, before a physical click can arm a widget or a footer action.
    pub(super) fn pause_controls(&mut self, input: &Input, lost_footer_focus: bool) -> Option<Input> {
        let host = input.host.as_ref().filter(|h| h.pause_page.is_some())?;
        let page_keys = !self.pause_window_focused();
        // A passInput popout leaves controller focus on the page. Its OS keyboard
        // still belongs to that popout, including text merged before a click.
        let popout_keys = page_keys && input.focus_in != 0;
        let mut buttons =
            if page_keys { host.pause_nav.unwrap_or(if popout_keys { 0 } else { input.nav }) } else { input.nav };
        if page_keys && lost_footer_focus {
            buttons &= !nav::CONFIRM;
        }
        let starting = host.pause_playback && !self.last.pause_playback();
        if starting {
            self.release_page_captures();
        } else if host.pause_stalled && !self.last.pause_stalled() {
            self.cancel_pause_pointer();
        }
        // A live editor or listener holds the game pad. Its Back (including Escape)
        // reaches the renderer directly, without a corresponding game read.
        let captured = self.editor.is_some() || self.widgets.listening.is_some();
        if page_keys && captured && !input.pause_pointer_isolated() && input.focus_in == 0 {
            buttons |= input.nav & nav::BACK;
        }
        // Earlier reads may just have opened a dropdown or moved into the footer.
        // Resolve precedence here, before this tick's widgets consume the command.
        if page_keys && let Some(visit) = self.pause_body.and_then(|body| body.input_page) {
            if buttons & (nav::CONFIRM | nav::BACK) != 0 && self.pause_back_focus().is_none() {
                if buttons & nav::CONFIRM != 0
                    && self.pause_footer.focus().is_none()
                    && self.reorder_held().is_none_or(|r| r.pointer.is_some() || !self.in_pause_body(r.list))
                    && let Some(key) = host.pause_confirm
                {
                    self.pause_footer.shortcut(visit, key);
                    buttons &= !nav::CONFIRM;
                }
                if buttons & nav::BACK != 0
                    && host.pause_nav.is_some()
                    && !captured
                    && self.reorder_held().is_none_or(|r| !self.in_pause_body(r.list))
                {
                    self.out.pause_navigation = Some((visit, PauseNavigation::ControllerBack));
                    buttons &= !nav::BACK;
                }
            }
            for &key in &host.pause_shortcuts {
                self.pause_footer.shortcut(visit, key);
            }
        }
        if !input.pause_pointer_isolated() && !popout_keys {
            return (buttons != input.nav).then(|| Input { nav: buttons, ..input.clone() });
        }
        let mut routed = Input { nav: buttons, ..input.clone() };
        if page_keys {
            routed.keys.clear();
            routed.repeat_keys.clear();
            routed.text.clear();
            routed.compose.clear();
            routed.compose_caret = None;
            routed.early = crate::input::Typed::default();
        }
        if input.pause_pointer_isolated() && input.pointer_in == 0 {
            let floating = |p| self.over_floating(self.window_at(p), p);
            if !floating(input.wheel_point()) {
                routed.wheel = [0.0; 2];
                routed.wheel_at = None;
            }
            if !floating(input.pointer) {
                // A window can keep a drag or press after the pointer leaves it, including
                // a passInput window that never took keyboard focus. Finish that capture
                // at the real point without making the live pointer available to the page.
                routed.flags &= !flag::POINTER_IN;
                routed.pressed = 0;
                if self.press.is_none() && self.widgets.drag.is_none() {
                    routed.pointer = [-1.0; 2];
                    routed.buttons = 0;
                    routed.released = 0;
                }
            }
        }
        Some(routed)
    }

    /// Resolve slot content to the surface that hosts it. A mod can also have its own window.
    pub(super) fn in_pause_body(&self, k: Key) -> bool {
        let Some((page, _)) = self.hosted.filter(|_| self.pause_body.is_some()) else { return false };
        self.contains_control(page, k)
    }

    pub(super) fn over_floating(&self, window: Option<Key>, p: [f32; 2]) -> bool {
        self.pause_body.is_some()
            && (window.is_some_and(|k| self.z.contains(&k)) || self.floating_popup_hit().is_some_and(|r| inside(r, p)))
    }

    /// With no controls to focus, Up and Down read the page a wheel notch at a time.
    /// Leave some overlap in a short view. At the end, Down can enter the footer.
    pub(super) fn scroll_pause_text(&mut self, hits: &[Hit], dir: Dir) -> bool {
        let sign = match dir {
            Dir::Up => -1.0,
            Dir::Down => 1.0,
            _ => return false,
        };
        for h in hits.iter().filter(|h| h.kind == Kind::Scroll && nonempty(h.visible)) {
            let k = (h.serial, h.id);
            let most = self.scroll_most(k);
            let from = self.scroll_target(k).clamp(0.0, most);
            let step = crate::scroll::NOTCH_TRAVEL.min((h.visible[3] - h.visible[1]) * 0.8 / h.scale);
            let to = (from + sign * step).clamp(0.0, most);
            if to != from {
                self.ease_scroll(k, to);
                return true;
            }
        }
        false
    }

    pub(super) fn floating_covers(&self) -> impl Iterator<Item = [f32; 4]> + Clone {
        let windows = self
            .z
            .iter()
            .copied()
            .filter(|&w| !self.widgets.closed.get(&w).copied().unwrap_or(false) && !self.popped_out(w))
            .filter_map(|w| self.window_frame(w));
        windows.chain(self.floating_popup_hit())
    }

    fn covers(&self) -> impl Iterator<Item = [f32; 4]> {
        self.pause_footer.backgrounds().chain(self.floating_covers())
    }

    // Only later pointer targets cover a control. A Scroll or List owns its
    // contents, so its children do not cover its viewport, scrollbar or rows.
    fn sibling_covers(hits: &[Hit], k: Key) -> impl Iterator<Item = [f32; 4]> {
        hits.iter()
            .rev()
            .take_while(move |h| (h.serial, h.id) != k)
            .filter(move |h| h.pointer_target() && !h.scrollers.contains(&k))
            .map(|h| h.visible)
    }

    fn scroll_exposed(&self, hits: &[Hit], k: Key, rect: [f32; 4]) -> bool {
        uncovered(rect, self.covers().chain(Self::sibling_covers(hits, k)))
    }

    pub(super) fn sibling_covers_at(hits: &[Hit], k: Key, p: [f32; 2]) -> bool {
        Self::sibling_covers(hits, k).any(|rect| inside(rect, p))
    }

    // The list itself may still be visible when the selected row is offscreen.
    pub(super) fn list_row_exposed(&self, hits: &[Hit], h: &Hit, row: u32) -> bool {
        let k = (h.serial, h.id);
        if !self.in_pause_body(k) {
            return true;
        }
        #[allow(clippy::cast_precision_loss)]
        let top = h.inside[1] + (row as f32 * h.props.item_size - self.scroll_now(k)) * h.scale;
        let rect = intersect(h.visible, [h.rect[0], top, h.rect[2], top + h.props.item_size * h.scale]);
        self.scroll_exposed(hits, k, rect)
    }

    /// A List press belongs to its selected row, even if the pointer moves to another row.
    pub(super) fn pause_release_exposed(&self, k: Key, p: [f32; 2]) -> bool {
        let Some((page, _)) = self.hosted else { return false };
        if self.pause_footer.covers(p) || self.window_at(p) != Some(page) {
            return false;
        }
        let hits = self.hits_of(page);
        let Some(h) = hits.iter().rev().find(|h| h.pointer_target() && inside(h.visible, p)) else { return false };
        (h.serial, h.id) == k
            && self.hit_enabled(page, h)
            && (h.kind != Kind::List
                || self.widgets.selected_of(k, &h.props).is_some_and(|row| self.list_row_exposed(&hits, h, row)))
    }

    pub(super) fn popup_row_exposed(&self) -> bool {
        let Some(pk) = self.widgets.popup else { return false };
        if !self.in_pause_body(pk.key) {
            return true;
        }
        let Some(([left, y, right, _], height)) = self.popup_at() else { return false };
        #[allow(clippy::cast_precision_loss)]
        let top = y + pk.cursor as f32 * height - pk.scroll * self.scale_of(pk.key);
        self.popup_hit_at().is_some_and(|r| uncovered(intersect(r, [left, top, right, top + height]), self.covers()))
    }

    fn resolve_coverage(&self, hits: &mut [Hit], clip: [f32; 4], single: Option<Key>) {
        // A slot filler has its own paint and clip lifetime, so combined lists are recomputed.
        if let Some(prior) = self.pause_coverage.borrow().as_ref()
            && single == Some(prior.root)
            && clip == prior.clip
            && hits.len() == prior.visible.len()
            && self.covers().eq(prior.covers.iter().copied())
        {
            for (hit, &visible) in hits.iter_mut().zip(&prior.visible) {
                hit.visible = visible;
            }
            return;
        }
        for h in hits.iter_mut() {
            h.visible = intersect(h.visible, clip);
        }
        // Only exposed controls occlude earlier controls. Scrollers and lists own
        // their children, so keep their viewports available for scrolling.
        let mut covers: Vec<_> = self.covers().collect();
        let chrome = covers.len();
        for i in (0..hits.len()).rev() {
            let h = &hits[i];
            if !nonempty(h.visible) {
                continue;
            }
            let exposed = if matches!(h.kind, Kind::Scroll | Kind::List) {
                self.scroll_exposed(hits, (h.serial, h.id), h.visible)
            } else {
                uncovered(h.visible, covers.iter().copied())
            };
            if !exposed {
                hits[i].visible = [0.0; 4];
            } else if h.pointer_target() {
                covers.push(h.visible);
            }
        }
        if let Some(root) = single {
            *self.pause_coverage.borrow_mut() = Some(Coverage {
                root,
                clip,
                covers: covers[..chrome].to_vec(),
                visible: hits.iter().map(|h| h.visible).collect(),
            });
        }
    }

    /// Only directional navigation may consider a control outside a scroll view. It still
    /// has to scroll into view before Confirm, Reset, or a shortcut can operate it.
    pub(super) fn clip_pause_hits(&self, hits: &mut Vec<Hit>, clip: [f32; 4], navigate: bool, single: Option<Key>) {
        self.resolve_coverage(hits, clip, single);
        let scrolls: Vec<_> = if navigate {
            hits.iter()
                .filter(|h| h.kind == Kind::Scroll && nonempty(h.visible))
                .map(|h| ((h.serial, h.id), h.visible))
                .collect()
        } else {
            Vec::new()
        };
        hits.retain(|h| {
            nonempty(h.visible)
                || (!nonempty(h.visible)
                    && h.scrollers.first().is_some_and(|sc| {
                        scrolls.iter().any(|(key, view)| {
                            key == sc
                                && h.rect[0] < view[2]
                                && h.rect[2] > view[0]
                                && (h.rect[1] >= view[3] || h.rect[3] <= view[1])
                        })
                    }))
        });
    }

    pub(super) fn drag_target(&self) -> Option<(Key, bool)> {
        match self.widgets.drag {
            Some(Drag::Move(k, _) | Drag::Resize(k, _)) => Some((k, false)),
            Some(Drag::Compare(k) | Drag::Slider(k) | Drag::Scroll(k, ..)) => Some((k, true)),
            // Popups and dragged rows are painted above the page's ordinary controls.
            Some(Drag::PopupBar(..)) => self.widgets.popup.map(|pk| (pk.key, false)),
            Some(Drag::Reorder) => self.widgets.reorder.as_ref().map(|r| (r.list, false)),
            None => None,
        }
    }

    fn pause_drag_target(&self) -> Option<(Key, bool)> {
        self.drag_target().filter(|&(k, _)| self.in_pause_body(k))
    }

    pub(super) fn pause_drag_blocked(&self, p: [f32; 2], floating: bool) -> bool {
        let Some((page, _)) = self.hosted.filter(|_| self.pause_body.is_some()) else { return false };
        let Some((k, check_siblings)) = self.pause_drag_target() else { return false };
        floating
            || self.pause_footer.covers(p)
            || self.pause_clip(page).is_none_or(|r| !inside(r, p))
            || (check_siblings && Self::sibling_covers_at(&self.hits_of(page), k, p))
    }

    /// Captures outlive a pointer event, so a change in clipping or stacking must revoke
    /// them before either queued or current input is delivered.
    pub(super) fn check_pause_captures(&mut self, previous: Option<Key>) {
        let page = self.pause_body.and(self.hosted).map(|h| h.0);
        if page.is_none() && previous.is_none() {
            return;
        }
        let drag = match self.widgets.drag {
            Some(Drag::Compare(k) | Drag::Slider(k) | Drag::Scroll(k, ..)) => Some(k),
            _ => None,
        };
        let popup = self.widgets.popup.map(|p| p.key);
        let editor = self.editor.as_ref().map(|e| e.0);
        let reorder = self.reorder_held().map(|r| r.source);
        let keys = [self.press, drag, popup, editor, self.widgets.listening, reorder];
        if !keys.iter().any(Option::is_some) {
            return;
        }
        let hits = page.map(|page| self.hits_of(page)).unwrap_or_default();
        // A removed control no longer has a parent in the document. Its last
        // painted page still identifies its captures, even after an unmount.
        let before = previous.and_then(|key| self.roots.get(&key));
        let hidden = |k| {
            let matches = |h: &Hit| (h.serial, h.id) == k;
            if self.in_pause_body(k) {
                !self.node_enabled(k) || !hits.iter().any(|h| matches(h) && !h.props.disabled)
            } else {
                before.is_some_and(|r| r.painted.hits.iter().any(matches))
            }
        };
        let [press, drag, popup, edit, listen, reorder] = keys.map(|k| k.is_some_and(hidden));
        if reorder {
            self.reorder_cancel();
        }
        if press {
            self.press = None;
        }
        if press || drag || (popup && matches!(self.widgets.drag, Some(Drag::PopupBar(..)))) {
            self.end_drag();
        }
        if popup {
            self.close_popup();
        }
        if edit {
            self.end_edit(true);
        }
        if listen {
            self.set_listening(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_coverage_keeps_a_gap_between_adjacent_controls_clickable() {
        let target = [0.0, 0.0, 50.0, 50.0];
        let left = [0.0, 0.0, 25.0, 50.0];
        let top = [20.0, 0.0, 50.0, 25.0];
        let bottom = [25.0, 25.0, 50.0, 50.0];
        assert!(!uncovered(target, [left, top, bottom].into_iter()));
        assert!(uncovered(target, [left, top, [26.0, 25.0, 50.0, 50.0]].into_iter()));
    }
}
