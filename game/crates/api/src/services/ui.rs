//! UI's main thread (game/DESIGN.md, "The mods' UI in Rust"): `longshot/ui`'s natives (group `Ui`), each
//! mod's [`game_ui::shadow::Shadow`] that checks its batches whole, its images through the image decoding
//! ([`images::ImageSet`]), and the hand-off to the UI thread through the host's [`UiSink`]: the batches kept as
//! [`Msg`]s, the events back to each mod's `onEvents` at its next frame. With no sink (a host with no UI thread) every
//! commit is `NotAvailableError` and nothing here runs a frame.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use game_sites::MainThread;
use game_ui::core::{Msg, WorldPlace};
use game_ui::events::{Event, Kind, Payload};
use game_ui::ops::{Surface, WorldAt};
use game_ui::shadow::{Grants, Shadow};
use game_ui::style::{Computed, Inherited, Resolver, Theme};

use crate::bindings::Permission;
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::script::ScriptHost;
use crate::value::{CallbackId, Value};

use super::Services;
use super::images::{self, Image, ImageSet, image_state};

/// UI's mods' serials have the top bit set: their events are told apart from the old channel's in the one queue.
pub const SERIAL_BIT: u32 = 0x8000_0000;

/// A mod's first flush may run this long (part of its start, not counted in its frame).
pub const FIRST_FLUSH_NS: i64 = 50_000_000;

/// Maximum empty startup flushes a system UI mod may defer before its [`FIRST_FLUSH_NS`] allowance is consumed.
const SYSTEM_EMPTY_FLUSH_LIMIT: u8 = 1;

/// An engine tree's id starts with this (`engine:<name>`): no mod, never in the mods' list, the profile or the trust
/// file.
pub const ENGINE_PREFIX: &str = "engine:";

/// Whether `id` names an engine tree, not a mod.
#[must_use]
pub fn is_engine(id: &ModId) -> bool {
    id.as_str().starts_with(ENGINE_PREFIX)
}

/// `longshot/ui`'s `screen()`: the picture UI last laid out, `[width, height]` in pixels, and its pixels a virtual px
/// (`game_ui::core::screen_for`); `None` before the first present.
#[must_use]
pub fn screen_now() -> Option<([u32; 2], f32)> {
    game_ui::core::picture().map(|[w, h]| ([w, h], game_ui::core::screen_for(w, h).0))
}

/// A map layer's PNG decoded ([`Services::ui_map_pixels`]): its mod, file, texture key, width, height and RGBA8 pixels.
pub(crate) type MapPixels = (ModId, Arc<str>, u64, u32, u32, Arc<[u8]>);

/// Where UI goes (`longshot-game::ui`: the UI thread; `mod test`: a [`game_ui::core::Core`] of its own).
pub trait UiSink: Send + Sync {
    /// A message for the UI thread.
    fn send(&self, m: Msg);
    /// The events the UI posted since the last call, and how many it has dropped in all.
    fn take_events(&self) -> (Vec<Event>, u64);
}

/// One mod's UI.
#[derive(Debug, Default)]
pub struct UiMod {
    /// Its serial (with [`SERIAL_BIT`]).
    pub serial: u32,
    /// Its tree as far as checking a batch needs.
    pub shadow: Shadow,
    /// Only mods that mounted a pause body can have its input waiting in the UI queue.
    mounted_pause: bool,
    /// The pause list that received a pickup and still needs its release.
    pause_grab: Option<u32>,
    /// Its styles, for `measure`.
    styles: Resolver,
    on_events: Option<CallbackId>,
    flush: Option<CallbackId>,
    flushed: bool,
    empty_flushes: u8,
    images: ImageSet,
    /// Its images' srcs and ids, and whether the UI thread has each one's pixels.
    srcs: HashMap<Arc<str>, (u32, bool)>,
    /// The PNGs its map layers name that the game side does not hold (`api::services::map`), kept as its tree's are.
    map_srcs: std::collections::BTreeSet<Arc<str>>,
    live_key: Option<LiveKey>,
    /// Its HUD roots' names and titles (their mounts' `id` and `title`), by root.
    hud: BTreeMap<u32, HudName>,
    /// The root its settings page was last mounted with, and how the Mods tab shows it.
    page: Option<(u32, SettingsPage)>,
    /// The ops of its batches kept so far (`inspect()`'s).
    ops: u64,
    /// An engine tree's events since they were last taken (it has no `onEvents`: [`Services::engine_ui_take_events`]).
    engine_events: Vec<Event>,
    /// The World places told the UI thread, by root.
    world_sent: HashMap<u32, Option<WorldPlace>>,
    /// The player's HUD places told the UI thread, by root.
    places_sent: HashMap<u32, (Option<u8>, bool)>,
    /// Its Window roots the player closed since they were mounted (still mounted, not drawn).
    closed: std::collections::BTreeSet<u32>,
}

impl UiMod {
    /// A Window of its own mounted and not closed by the player: open (a pointer capture of its takes the mouse).
    fn window_open(&self) -> bool {
        self.shadow.mounts().any(|(i, s)| matches!(s, Surface::Window { .. }) && !self.closed.contains(&i))
    }

    // Called after the visit check. A discarded pickup has no matching grip in the mod,
    // and a late UI release can arrive after the grant already cleared the grip.
    fn deliver_grab(&mut self, event: &Event) -> bool {
        if !self.mounted_pause || !matches!(self.shadow.surface(event.node), Some(Surface::Pause { .. })) {
            return true;
        }
        if matches!(event.payload, Payload::Number(-1.0)) {
            return self.pause_grab.take_if(|node| *node == event.node).is_some();
        }
        self.pause_grab = Some(event.node);
        true
    }
}

/// A HUD root's mount's `id` and `title`.
type HudName = (Option<Arc<str>>, Option<Arc<str>>);

/// A World root's place this frame changed enough to tell.
fn moved(a: Option<WorldPlace>, b: Option<WorldPlace>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            (a.fx - b.fx).abs() > 1e-5
                || (a.fy - b.fy).abs() > 1e-5
                || (a.alpha - b.alpha).abs() > 0.004
                || (a.depth - b.depth).abs() > 0.01
                || (a.metres_px - b.metres_px).abs() > 0.25
        }
        (None, None) => false,
        _ => true,
    }
}

/// How the Mods tab shows the settings page a mod has mounted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    /// Under the tab's own heading.
    Headed,
    /// As it is, its own Sections its headings (mounted with `title: ""`).
    Bare,
}

impl SettingsPage {
    /// As `longshot/mods-host` and `game.ui.settingsPage()` name it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Headed => "headed",
            Self::Bare => "bare",
        }
    }
}

/// A batch's mounts made what the Shadow checks: a slot's owner and name made its hash; a HUD root's `id` and
/// `title` kept aside (`hud`), and the settings page's root and whether its `title` is empty (`page`). The ops' shapes
/// are the Shadow's to check: what is not a mount of these is left.
fn mounts_read(
    batch: &mut serde_json::Value,
    hud: &mut BTreeMap<u32, HudName>,
    page: &mut Option<(u32, SettingsPage)>,
) {
    use serde_json::Value as J;
    let Some(ops) = batch.as_array_mut() else { return };
    for op in ops {
        let Some(a) = op.as_array_mut() else { continue };
        if a.first().and_then(J::as_str) != Some("mount") || a.len() != 4 {
            continue;
        }
        let id = a[1].as_u64().and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
        match a[2].as_str() {
            Some("slot") => {
                let (owner, name) = match a[3].as_object() {
                    Some(o) => (o.get("mod").and_then(J::as_str), o.get("name").and_then(J::as_str)),
                    None => (None, None),
                };
                if let (Some(m), Some(n)) = (owner, name) {
                    let hash = format!("{:x}", game_ui::ops::slot_hash(m, n));
                    a[3] = serde_json::json!({ "hash": hash });
                } else {
                    a[3] = serde_json::json!({ "mod": null }); // (refused: a slot mount names its slot's mod and name)
                }
            }
            Some("hud") => {
                let text = |k: &str| {
                    a[3].get(k).and_then(J::as_str).filter(|t| !t.is_empty() && t.len() <= 64).map(Arc::<str>::from)
                };
                hud.insert(id, (text("id"), text("title")));
            }
            Some("settings") => {
                let untitled = a[3].get("title").and_then(J::as_str) == Some("");
                *page = Some((id, if untitled { SettingsPage::Bare } else { SettingsPage::Headed }));
            }
            _ => {}
        }
    }
}

/// UI's state on the main thread.
#[derive(Debug, Default)]
pub struct UiService {
    pub(crate) mods: BTreeMap<ModId, UiMod>,
    /// Retained trees with a delivered grab to clear when pause access returns.
    pause_resets: BTreeSet<u32>,
    next: u32,
    hud_hidden: bool,
    told_dropped: u64,
    measurer: Option<game_ui::text::Measurer>,
    /// The maps' placing the UI thread was last told (`ui_map`).
    pub(crate) map_sent: Arc<game_ui::map::MapFrame>,
    /// The map surface's state as last logged (`ui_map`): each map up or not, its page, floor and cursor, the roots
    /// and anchors.
    pub(crate) map_said: String,
}

impl UiService {
    pub(super) fn pause_granted(&mut self, id: &str) {
        if let Some(u) = self.mods.get(id).filter(|u| u.pause_grab.is_some()) {
            self.pause_resets.insert(u.serial);
        }
    }
}

fn payload(p: &Payload) -> Value {
    let rec = |a: &str, x: f32, b: &str, y: f32| {
        Value::Record(vec![(a.into(), Value::Number(f64::from(x))), (b.into(), Value::Number(f64::from(y)))])
    };
    match p {
        Payload::None => Value::Null,
        Payload::Number(n) => Value::Number(*n),
        Payload::Bool(b) => Value::Bool(*b),
        Payload::Text(t) => Value::String(t.clone()),
        Payload::Size(w, h) => rec("width", *w, "height", *h),
        Payload::Point(x, y) => rec("x", *x, "y", *y),
        Payload::Pointer(x, y, k) => Value::Record(vec![
            ("x".into(), Value::Number(f64::from(*x))),
            ("y".into(), Value::Number(f64::from(*y))),
            ("kind".into(), Value::String((*k).into())),
        ]),
        Payload::Help(l, h) => {
            Value::Record(vec![("label".into(), Value::String(l.clone())), ("help".into(), Value::String(h.clone()))])
        }
        Payload::Range(f, l) => {
            Value::Record(vec![("first".into(), Value::Int(i64::from(*f))), ("last".into(), Value::Int(i64::from(*l)))])
        }
        Payload::Places(f, t) => {
            Value::Record(vec![("from".into(), Value::Int(i64::from(*f))), ("to".into(), Value::Int(i64::from(*t)))])
        }
    }
}

/// The `closeOn` values a batch's `create` and `set` ops give.
fn close_ons(batch: &serde_json::Value) -> impl Iterator<Item = &str> {
    batch.as_array().into_iter().flatten().filter_map(|op| {
        let op = op.as_array()?;
        let props = match op.first()?.as_str()? {
            "create" => op.get(3)?,
            "set" => op.get(2)?,
            _ => return None,
        };
        props.get("closeOn")?.as_str()
    })
}

impl Services {
    fn ui_is_action(&self, cx: &mut CallCx<'_>, id: &ModId, setting: &str) -> bool {
        let Ok(m) = self.manifest_of(cx) else { return false };
        matches!(self.settings.borrow().keybind(&self.storage.borrow(), id.as_str(), &m, setting), Ok(Some(_)))
    }

    /// An action of `id`'s pressed while the player's input is taken: the UI thread closes `id`'s focused Window if
    /// its `closeOn` names it.
    pub(crate) fn ui_close_on(&self, id: &ModId, action: &str) {
        let serial = self.ui.borrow().mods.get(id).map(|u| u.serial);
        if let (Some(mod_serial), Some(sink)) = (serial, self.ui_sink()) {
            sink.send(Msg::CloseOn { mod_serial, action: Arc::from(action) });
        }
    }

    fn ui_sink(&self) -> Option<Arc<dyn UiSink>> {
        self.hosts().ui.clone()
    }

    fn ui_grants(&self, id: &ModId) -> Grants {
        Grants {
            hud: self.holds_p(id, Permission::UiHud),
            window: self.holds_p(id, Permission::UiWindow),
            settings: self.holds_p(id, Permission::UiSettings),
            world: self.holds_p(id, Permission::GfxWorld),
            pause: self.holds_p(id, Permission::UiPausemenu),
        }
    }

    pub(crate) fn ui_made(&self, main: &MainThread, id: &ModId) -> ApiResult<()> {
        if self.ui_sink().is_none() {
            return Err(ApiError::not_available("longshot/ui (this game build has no UI thread)"));
        }
        let made = {
            let mut g = self.ui.borrow_mut();
            if g.mods.contains_key(id) {
                false
            } else {
                g.next = g.next.wrapping_add(1) & !SERIAL_BIT;
                let serial = SERIAL_BIT | g.next.max(1);
                g.mods.insert(id.clone(), UiMod { serial, ..UiMod::default() });
                true
            }
        };
        if made && !is_engine(id) {
            let owner = id.clone();
            let key = self.live_add(main, id, "its UI".into(), move |s, _| s.ui_gone(&owner));
            if let Some(u) = self.ui.borrow_mut().mods.get_mut(id) {
                u.live_key = Some(key);
            }
        }
        Ok(())
    }

    /// A batch (JSON text) for mod `id`: `Ok(true)` kept and sent to the UI thread, `Ok(false)` refused (a fault, as
    /// the old channel's).
    pub fn ui_commit(&self, cx: &mut CallCx<'_>, text: &str, blob: &[u8]) -> ApiResult<bool> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        self.ui_made(main, &id)?;
        let grants = self.ui_grants(&id);
        match self.ui_commit_text(&id, grants, text, blob, &mut |a| self.ui_is_action(cx, &id, a)) {
            Ok(()) => Ok(true),
            Err(why) => {
                cx.host.fault("longshot/ui commit", &why);
                Ok(false)
            }
        }
    }

    /// A batch (JSON text) for an engine tree (`engine:<name>`, no mod: the Insert menu's fallback page), with the
    /// settings page's grant alone and no `closeOn`: `Err` why it was refused or there is no UI thread.
    pub fn engine_ui_commit(&self, main: &MainThread, id: &ModId, text: &str) -> Result<(), String> {
        if !is_engine(id) {
            return Err(format!("{id} is no engine tree's id ({}...)", ENGINE_PREFIX));
        }
        self.ui_made(main, id).map_err(|e| e.to_string())?;
        let grants = Grants { hud: false, window: false, settings: true, world: false, pause: false };
        self.ui_commit_text(id, grants, text, &[], &mut |_| false)
    }

    /// An engine tree's events since they were last taken (UI's, at the frame's start).
    pub fn engine_ui_take_events(&self, id: &ModId) -> Vec<Event> {
        self.ui.borrow_mut().mods.get_mut(id).map(|u| std::mem::take(&mut u.engine_events)).unwrap_or_default()
    }

    /// A batch checked whole for `id` (its UI made) and sent to the UI thread; `action` says whether a `closeOn`
    /// names one of its actions.
    pub(crate) fn ui_commit_text(
        &self,
        id: &ModId,
        grants: Grants,
        text: &str,
        blob: &[u8],
        action: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        if blob.len() > game_ui::caps::BATCH_BYTES * 4 || !blob.len().is_multiple_of(4) {
            return Err(format!("a batch's numbers are f32s, at most {} bytes", game_ui::caps::BATCH_BYTES * 4));
        }
        if text.len() > game_ui::caps::BATCH_BYTES {
            return Err(format!("a batch is at most {} bytes of JSON", game_ui::caps::BATCH_BYTES));
        }
        let rules = strict_json::Rules {
            depth: 64,
            members: Some(2 * game_ui::caps::OPS),
            max_bytes: Some(game_ui::caps::BATCH_BYTES),
            refuse_duplicate_keys: true,
            refuse_long_numbers: true,
            refuse_huge_numbers: true,
        };
        strict_json::check(text.as_bytes(), rules).map_err(|e| e.to_string())?;
        let mut batch =
            serde_json::from_str::<serde_json::Value>(text).map_err(|_| "the batch is not JSON".to_owned())?;
        // (a Window's closeOn names one of the mod's own keybind settings: its declared actions)
        if let Some(bad) = close_ons(&batch).find(|a| !action(a)) {
            return Err(format!("closeOn {bad:?} is not one of the mod's keybind settings (its actions)"));
        }
        if grants.pause {
            for page in batch.as_array().into_iter().flatten().filter_map(|op| {
                if op.get(0)?.as_str()? != "mount" || op.get(2)?.as_str()? != "pause" {
                    return None;
                }
                op.get(3)?.get("id")?.as_str()
            }) {
                if !game_core::menus::pause_pages::owns_page(id.as_str(), page) {
                    return Err(format!("pause page {page:?} must be registered by {id} before mounting"));
                }
            }
        }
        let (serial, changes, open) = {
            let mut g = self.ui.borrow_mut();
            let Some(u) = g.mods.get_mut(id) else { return Err("the mod has no UI".into()) };
            let (mut hud, mut page) = (u.hud.clone(), u.page);
            mounts_read(&mut batch, &mut hud, &mut page);
            let c = u.shadow.commit_with(&batch, blob, grants, &|s| images::ui_src_ok(s)).map_err(|e| e.to_string())?;
            u.ops = u.ops.saturating_add(batch.as_array().map_or(0, |a| a.len() as u64));
            for ch in &c {
                match ch {
                    game_ui::ops::Change::Style(sid, def) => u.styles.define(*sid, Arc::clone(def)),
                    game_ui::ops::Change::Unstyle(sid) => u.styles.undefine(*sid),
                    game_ui::ops::Change::Mount(_, Surface::Pause { .. }) => u.mounted_pause = true,
                    game_ui::ops::Change::Reset => u.styles.clear(),
                    // (a window mounted again is open again, as the UI thread shows it)
                    game_ui::ops::Change::Mount(i, _) => {
                        u.closed.remove(i);
                    }
                    _ => {}
                }
            }
            // (the HUD roots' names of those mounted on the HUD now; the windows the player closed that are still
            // mounted; whether one is open)
            let mut shown = std::collections::BTreeSet::new();
            let mut windows = Vec::new();
            for (i, s) in u.shadow.mounts() {
                match s {
                    Surface::Hud { .. } => {
                        shown.insert(i);
                    }
                    Surface::Window { .. } => windows.push(i),
                    _ => {}
                }
            }
            hud.retain(|i, _| shown.contains(i));
            u.hud = hud;
            u.page = page;
            u.pause_grab = u.pause_grab.filter(|&node| {
                matches!(u.shadow.surface(node), Some(Surface::Pause { .. }))
                    && u.shadow.props(node).is_some_and(|p| p.want & game_ui::ops::want::GRAB != 0)
            });
            u.world_sent.retain(|i, _| u.shadow.props(*i).is_some());
            u.places_sent.retain(|i, _| shown.contains(i));
            u.closed.retain(|i| windows.contains(i));
            let open = windows.iter().any(|i| !u.closed.contains(i));
            (u.serial, c, open)
        };
        self.set_window_open(id, open);
        self.ui_images_follow(id);
        let name: Arc<str> =
            self.manifests.borrow().get(id).map_or_else(|| Arc::from(id.as_str()), |m| Arc::from(m.name.as_str()));
        if let Some(sink) = self.ui_sink() {
            sink.send(Msg::Batch { mod_serial: serial, id: Arc::from(id.as_str()), name, changes });
        }
        Ok(())
    }

    /// The images a mod's tree names now: new ones made (decoded at the frame's end), the others let go and the UI
    /// thread told.
    fn ui_images_follow(&self, id: &ModId) {
        let mut gone = Vec::new();
        let serial;
        {
            let mut g = self.ui.borrow_mut();
            let Some(u) = g.mods.get_mut(id) else { return };
            serial = u.serial;
            let mut now = u.shadow.srcs();
            now.extend(u.map_srcs.iter().cloned());
            let mut used = std::collections::BTreeSet::new();
            for s in &now {
                if let Some((i, _)) = u.srcs.get(s) {
                    used.insert(*i);
                } else if let Ok(i) = u.images.get(s) {
                    used.insert(i);
                    u.srcs.insert(Arc::clone(s), (i, false));
                }
            }
            u.srcs.retain(|s, (_, sent)| {
                let keep = now.contains(s);
                if !keep && *sent {
                    gone.push(Arc::clone(s));
                }
                keep
            });
            u.images.retain(&used);
        }
        if let Some(sink) = self.ui_sink() {
            for src in gone {
                sink.send(Msg::ImageGone { mod_serial: serial, src });
            }
        }
    }

    /// The PNGs a mod's map layers name that the game side does not hold (`api::services::map`), made the mod's UI
    /// images as its tree's are and kept while handed (none: those handed before let go); each one's texture key, the
    /// mod's UI serial and the image's id.
    pub(crate) fn ui_map_images(
        &self,
        main: &MainThread,
        id: &ModId,
        files: std::collections::BTreeSet<Arc<str>>,
    ) -> HashMap<String, u64> {
        let had = self.ui.borrow().mods.get(id).is_some_and(|u| !u.map_srcs.is_empty());
        if files.is_empty() && !had {
            return HashMap::new();
        }
        if self.ui_made(main, id).is_err() {
            return HashMap::new();
        }
        if let Some(u) = self.ui.borrow_mut().mods.get_mut(id) {
            u.map_srcs.clone_from(&files);
        }
        self.ui_images_follow(id);
        let g = self.ui.borrow();
        let Some(u) = g.mods.get(id) else { return HashMap::new() };
        files
            .iter()
            .filter_map(|f| u.srcs.get(f).map(|(i, _)| (f.to_string(), u64::from(u.serial) << 32 | u64::from(*i))))
            .collect()
    }

    /// The PNGs handed to the mods' UIs for their map layers ([`Self::ui_map_images`]) that are decoded, each one's
    /// texture key as it gives it.
    pub(crate) fn ui_map_pixels(&self) -> Vec<MapPixels> {
        let g = self.ui.borrow();
        let mut out = Vec::new();
        for (id, u) in g.mods.iter().filter(|(_, u)| !u.map_srcs.is_empty()) {
            for src in &u.map_srcs {
                let Some((i, _)) = u.srcs.get(src) else { continue };
                if let Some(Image { state: image_state::READY, w, h, rgba: Some(px), .. }) = u.images.view(*i) {
                    out.push((id.clone(), Arc::clone(src), u64::from(u.serial) << 32 | u64::from(*i), w, h, px));
                }
            }
        }
        out
    }

    /// (tests) Waits until no mod's image is with the decoding thread ([`ImageSet::settle`]).
    #[cfg(test)]
    pub(crate) fn ui_images_settle(&self) {
        for u in self.ui.borrow().mods.values() {
            u.images.settle();
        }
    }

    /// An image a mod's tree names, as the game has it now (`mod test`'s `game.ui.image`): `"ready"` (with its size and
    /// its bytes decoded), `"failed"` or `"loading"`; none when no node names it.
    #[must_use]
    pub fn ui_image_state(&self, id: &ModId, src: &str) -> Option<(&'static str, u32, u32, usize)> {
        let g = self.ui.borrow();
        let u = g.mods.get(id)?;
        let (iid, _) = u.srcs.get(src)?;
        let v = u.images.view(*iid)?;
        Some(match v.state {
            image_state::READY => ("ready", v.w, v.h, v.rgba.as_ref().map_or(0, |p| p.len())),
            image_state::FAILED => ("failed", 0, 0, 0),
            _ => ("loading", 0, 0, 0),
        })
    }

    /// The mod has mounted a debug page (the Mods tab's Open debug page).
    #[must_use]
    pub fn ui_has_debug(&self, id: &ModId) -> bool {
        self.ui.borrow().mods.get(id).is_some_and(|u| u.shadow.mounts().any(|(_, s)| s == game_ui::ops::Surface::Debug))
    }

    /// The settings page the mod has mounted, as the Mods tab shows it (`None`: it has none, or the player has taken
    /// its permission back, which leaves the page itself mounted).
    #[must_use]
    pub fn ui_settings_page(&self, id: &ModId) -> Option<SettingsPage> {
        let g = self.ui.borrow();
        let u = g.mods.get(id)?;
        // (read at every frame the tab shows, for every mod: its root looked up, not its tree gone through)
        let (_, page) = u.page.filter(|(root, _)| u.shadow.surface(*root) == Some(Surface::Settings))?;
        self.holds_p(id, crate::bindings::Permission::UiSettings).then_some(page)
    }

    /// `onEvents(fn)`.
    pub fn ui_on_events(&self, cx: &mut CallCx<'_>, f: Option<CallbackId>) -> ApiResult<()> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        self.ui_made(main, &id)?;
        let old = self.ui.borrow_mut().mods.get_mut(&id).and_then(|u| std::mem::replace(&mut u.on_events, f));
        if let Some(cb) = f {
            cx.host.keep(cb);
        }
        if let Some(old) = old.filter(|o| Some(*o) != f) {
            cx.host.release(old);
        }
        Ok(())
    }

    /// Whether the mod's UI asked for a flush not run yet (`mod test`'s `game.ui.pending`: its runtime asks again while a
    /// render slice left components to render).
    #[must_use]
    pub fn ui_flush_pending(&self, id: &ModId) -> bool {
        self.ui.borrow().mods.get(id).is_some_and(|u| u.flush.is_some())
    }

    /// `requestFlush(fn)`: `fn` once at the end of this frame's update round.
    pub fn ui_request_flush(&self, cx: &mut CallCx<'_>, f: CallbackId) -> ApiResult<()> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        self.ui_made(main, &id)?;
        let old = self.ui.borrow_mut().mods.get_mut(&id).and_then(|u| u.flush.replace(f));
        cx.host.keep(f);
        if let Some(old) = old.filter(|o| *o != f) {
            cx.host.release(old);
        }
        Ok(())
    }

    /// `measure(text, style, def)`: the text's size as UI lays it out, in virtual px, on one line unless its style
    /// wraps it at its `size`'s width. `def` (JSON) is the style's definition when no batch has sent it yet.
    pub fn ui_measure(
        &self,
        cx: &mut CallCx<'_>,
        text: &str,
        style: Option<u32>,
        def: Option<&str>,
    ) -> ApiResult<(f64, f64)> {
        let _ = cx.main()?;
        if text.len() > game_ui::caps::TEXT_BYTES {
            return Err(ApiError::argument(format!("a text is at most {} bytes", game_ui::caps::TEXT_BYTES)));
        }
        let id = cx.mod_id.clone();
        let theme = Theme::default();
        let mut g = self.ui.borrow_mut();
        let unsent = |s: u32| {
            let d = def.filter(|d| d.len() <= game_ui::caps::STYLE_BYTES)?;
            let v = serde_json::from_str::<serde_json::Value>(d).ok()?;
            let d = game_ui::style::parse_def(&v).ok()?;
            let mut r = Resolver::default();
            r.define(s, Arc::new(d));
            Some(r.resolve(&Arc::from([s]), 0, &theme))
        };
        let computed: Rc<Computed> = match (style, g.mods.get_mut(&id)) {
            (Some(s), Some(u)) if u.styles.has(s) => u.styles.resolve(&Arc::from([s]), 0, &theme),
            (Some(s), _) => unsent(s).unwrap_or_default(),
            _ => Rc::new(Computed::default()),
        };
        let inh = Inherited::root(&theme).child(&computed);
        let ts = game_ui::layout::text_style(&inh, &game_ui::ops::NodeProps::default());
        let width = match computed.layout.size.width.expand() {
            game_ui::taffy::style::ExpandedDimension::Length(w) => Some(w),
            _ => None,
        };
        let m = g.measurer.get_or_insert_with(game_ui::text::Measurer::new);
        // (in the menu's language, as the UI thread draws it: which font a Han letter takes)
        m.fonts().set_language(&crate::services::i18n::menu_lang());
        let (w, h) = m.measure(text, &ts, width);
        Ok((f64::from(w), f64::from(h)))
    }

    /// An initial caption width in native canvas units, before the game lays out its tab text.
    pub(super) fn pause_caption_width(&self, label: &str) -> f32 {
        use game_ui::text::{Measurer, TextFont, TextStyle};
        let style = TextStyle { size: 60.0, font: TextFont::Game, wrap: false, ..TextStyle::default() };
        let mut ui = self.ui.borrow_mut();
        let measurer = ui.measurer.get_or_insert_with(Measurer::new);
        measurer.measure(label, &style, None).0
    }

    /// The nodes of a mod's UI that are live now, and the ops of its batches kept so far (`inspect()`'s).
    #[must_use]
    pub fn ui_numbers(&self, id: &ModId) -> (usize, u64) {
        self.ui.borrow().mods.get(id).map_or((0, 0), |u| (u.shadow.len(), u.ops))
    }

    /// Each stacked HUD root's key, title and region for the Mods tab's HUD layout.
    /// A missing `id` falls back to the root's position among this mod's stacked roots, starting at `#1`.
    pub(crate) fn ui_hud_roots(&self, id: &ModId) -> Vec<(String, Option<String>, u8)> {
        let g = self.ui.borrow();
        let Some(u) = g.mods.get(id) else { return Vec::new() };
        let mut roots: Vec<(u32, u8)> = u
            .shadow
            .mounts()
            .filter_map(|(i, s)| match s {
                Surface::Hud { region, stack: true, .. } => Some((i, region)),
                _ => None,
            })
            .collect();
        roots.sort_unstable();
        roots
            .iter()
            .enumerate()
            .map(|(n, (i, region))| {
                let (key, title) = u.hud.get(i).cloned().unwrap_or_default();
                let key = key.map_or_else(|| format!("#{}", n + 1), |k| k.to_string());
                (key, title.map(|t| t.to_string()), *region)
            })
            .collect()
    }

    /// Each mod's World roots placed for this frame (their point, or their actor's, through the frame's view), and
    /// its HUD roots' places the player chose: what changed told the UI thread.
    #[allow(clippy::cast_possible_truncation)]
    fn ui_world_and_places(&self, main: &MainThread, sink: &Arc<dyn UiSink>) {
        let ids: Vec<ModId> = self.ui.borrow().mods.keys().cloned().collect();
        for id in &ids {
            // (a mod with no HUD or world root has nothing placed: its layout not even read)
            let placed = self.ui.borrow().mods.get(id).is_some_and(|u| {
                u.shadow.mounts().any(|(_, s)| matches!(s, Surface::Hud { .. }) || s == Surface::World)
            });
            if !placed {
                continue;
            }
            let follows = self.holds_p(id, Permission::ActorsRead);
            let places = self.hud_layout(id);
            let keys: BTreeMap<u32, String> = {
                let mut n = 0;
                let g = self.ui.borrow();
                let Some(u) = g.mods.get(id) else { continue };
                let mut roots: Vec<u32> = u
                    .shadow
                    .mounts()
                    .filter(|(_, s)| matches!(s, Surface::Hud { stack: true, .. }))
                    .map(|(i, _)| i)
                    .collect();
                roots.sort_unstable();
                roots
                    .into_iter()
                    .map(|i| {
                        n += 1;
                        let key =
                            u.hud.get(&i).and_then(|h| h.0.clone()).map_or_else(|| format!("#{n}"), |k| k.to_string());
                        (i, key)
                    })
                    .collect()
            };
            let worlds: Vec<(u32, game_ui::ops::WorldProps)> = {
                let g = self.ui.borrow();
                let Some(u) = g.mods.get(id) else { continue };
                u.shadow
                    .mounts()
                    .filter(|(_, s)| *s == Surface::World)
                    .filter_map(|(i, _)| u.shadow.props(i).map(|p| (i, p.world)))
                    .collect()
            };
            let mut out = Vec::new();
            for (root, w) in worlds {
                let at = match w.at {
                    Some(WorldAt::Point(p)) => Some(p),
                    Some(WorldAt::Actor { id: a, generation }) if follows => {
                        game_core::actors::find(main, game_core::actors::Handle { id: a, generation })
                            .and_then(|a| a.pos)
                            .map(|p| [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
                    }
                    _ => None,
                };
                let far = f64::from(w.max_distance);
                let fade = f64::from(w.fade.unwrap_or(w.max_distance * 0.2));
                let place = at.and_then(|p| {
                    let o = w.offset;
                    let point = [p[0] + f64::from(o[0]), p[1] + f64::from(o[1]), p[2] + f64::from(o[2])];
                    let pr = self.project(point)?;
                    let on = pr.in_front && (-0.1..=1.1).contains(&pr.fx) && (-0.1..=1.2).contains(&pr.fy);
                    if !on || pr.distance > far {
                        return None;
                    }
                    let alpha = if fade > 0.0 { ((far - pr.distance) / fade).min(1.0) as f32 } else { 1.0 };
                    (alpha > 0.004).then(|| WorldPlace {
                        fx: pr.fx as f32,
                        fy: pr.fy as f32,
                        depth: pr.depth as f32,
                        alpha,
                        metres_px: if w.metres > 0.0 { (f64::from(w.metres) * pr.px_per_metre) as f32 } else { 0.0 },
                        point: point.map(|x| x as f32),
                    })
                });
                out.push((root, place));
            }
            let mut g = self.ui.borrow_mut();
            let Some(u) = g.mods.get_mut(id) else { continue };
            for (root, place) in out {
                let was = u.world_sent.get(&root).copied().flatten();
                if !u.world_sent.contains_key(&root) || moved(was, place) {
                    u.world_sent.insert(root, place);
                    sink.send(Msg::World { mod_serial: u.serial, id: root, place });
                }
            }
            for (root, key) in keys {
                let p = places.get(&key).copied().unwrap_or_default();
                let now = (p.region, p.hidden);
                if u.places_sent.get(&root).copied().unwrap_or((None, false)) != now {
                    u.places_sent.insert(root, now);
                    sink.send(Msg::HudPlace { mod_serial: u.serial, id: root, region: now.0, hidden: now.1 });
                }
            }
        }
    }

    /// A mod's UI given back (its stop): the UI thread told.
    pub fn ui_gone(&self, id: &ModId) {
        let gone = self.ui.borrow_mut().mods.remove(id);
        self.set_window_open(id, false);
        if let (Some(u), Some(sink)) = (gone, self.ui_sink()) {
            sink.send(Msg::Gone(u.serial));
        }
    }

    // Test runners can mount their own UI. Flush and deliver their events after the mods'
    // without adding the runner to the load order used by other services.
    fn ui_order(&self) -> Rc<Vec<ModId>> {
        let mut order = Rc::clone(&self.load_order.borrow());
        if let Some(runner) = self.perms.borrow().runner_id() {
            Rc::make_mut(&mut order).push(ModId::new(runner));
        }
        order
    }

    /// Before the `frame` event: each mod's events of the last frame to its `onEvents`, in load order.
    pub fn ui_frame_begin(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let Some(sink) = self.ui_sink() else { return };
        let (taken, dropped) = sink.take_events();
        let mut shut = Vec::new();
        {
            let mut g = self.ui.borrow_mut();
            if dropped != g.told_dropped {
                host_sys::log::warn(&format!(
                    "script runtime: UI dropped {} events (more than {} waiting)",
                    dropped.wrapping_sub(g.told_dropped),
                    game_ui::caps::EVENTS
                ));
                g.told_dropped = dropped;
                // (a dropped event may have been a Close: which window it was is not known, so every window counts
                // as closed until its mod mounts it again; a capture off for a shown window is the lesser harm than
                // the game's mouse look held by a window that is gone)
                for (id, u) in &mut g.mods {
                    let windows: Vec<u32> = u
                        .shadow
                        .mounts()
                        .filter(|(_, s)| matches!(s, Surface::Window { .. }))
                        .map(|(i, _)| i)
                        .collect();
                    let was = u.window_open();
                    u.closed.extend(windows);
                    if was {
                        shut.push((id.clone(), false));
                    }
                }
            }
        }
        for (id, open) in shut.drain(..) {
            self.set_window_open(&id, open);
        }
        let resets = std::mem::take(&mut self.ui.get_mut().pause_resets);
        if taken.is_empty() && resets.is_empty() {
            return;
        }
        // (a window the player closed, or whose lifetime ran out, stays mounted, not drawn: closed until its mod mounts
        // it again)
        let closes =
            |k: game_ui::events::Kind| matches!(k, game_ui::events::Kind::Close | game_ui::events::Kind::Expire);
        for e in taken.iter().filter(|e| closes(e.kind)) {
            let mut g = self.ui.borrow_mut();
            let Some((id, u)) = g.mods.iter_mut().find(|(_, u)| u.serial == e.mod_serial) else { continue };
            if u.shadow.mounts().any(|(i, s)| i == e.node && matches!(s, Surface::Window { .. }))
                && u.closed.insert(e.node)
            {
                shut.push((id.clone(), u.window_open()));
            }
        }
        for (id, open) in shut {
            self.set_window_open(&id, open);
        }
        {
            // (an engine tree's events kept for it to take: it has no onEvents)
            let mut g = self.ui.borrow_mut();
            for (id, u) in &mut g.mods {
                if is_engine(id) {
                    u.engine_events.extend(taken.iter().filter(|e| e.mod_serial == u.serial).cloned());
                    let over = u.engine_events.len().saturating_sub(game_ui::caps::EVENTS);
                    u.engine_events.drain(..over);
                }
            }
        }
        let order = self.ui_order();
        for id in order.iter() {
            let reset;
            let (cb, events) = {
                let g = self.ui.borrow();
                let Some(u) = g.mods.get(id) else { continue };
                let Some(cb) = u.on_events else { continue };
                // A grant restored in the same frame cannot revive the previous body's input.
                // Keep the mod's other surfaces live, including an independently focused Window.
                let perms = self.perms.borrow();
                let pause = Permission::UiPausemenu;
                let changed = u.mounted_pause && perms.changes_to(pause).any(|(owner, _)| owner == id.as_str());
                let granted = u.mounted_pause && perms.delivers(id.as_str(), pause);
                let skip_body = u.mounted_pause && (!granted || changed);
                // A restarted runner can already have input from a fresh visit. Clear the old grip first.
                reset = u.pause_grab.filter(|_| granted && resets.contains(&u.serial)).map(|node| Event {
                    pause_visit: None,
                    mod_serial: u.serial,
                    node,
                    kind: Kind::Grab,
                    payload: Payload::Number(-1.0),
                });
                let queued = taken.iter().filter(|e| e.mod_serial == u.serial).filter(|e| {
                    !skip_body
                        || e.kind.for_retained_tree()
                        || !matches!(u.shadow.surface(e.node), Some(Surface::Pause { .. }))
                });
                let events: Vec<_> = reset.iter().chain(queued).collect();
                (cb, events)
            };
            // A change handler can end the visit before the same input's submit. Dispatch each
            // visit-bound event separately, preserving order and batching the other events as usual.
            for batch in events.chunk_by(|a, b| a.pause_visit.is_none() && b.pause_visit.is_none()) {
                if let Some(visit) = batch[0].pause_visit
                    && Some(visit) != game_core::menus::pause_pages::active_visit()
                {
                    continue;
                }
                let list: Vec<_> = batch
                    .iter()
                    .filter(|e| {
                        e.kind != Kind::Grab || self.ui.get_mut().mods.get_mut(id).is_some_and(|u| u.deliver_grab(e))
                    })
                    .map(|e| {
                        Value::List(vec![
                            Value::Int(i64::from(e.node)),
                            Value::String(e.kind.name().into()),
                            payload(&e.payload),
                        ])
                    })
                    .collect();
                if !list.is_empty() {
                    scripts.call_kept(main, self, id, cb, &[Value::List(list)], "longshot/ui events");
                }
            }
        }
    }

    /// After the together step: each mod's `requestFlush` function once, in load order.
    pub fn ui_update_end(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let order = self.ui_order();
        for id in order.iter() {
            let can_defer = self.is_system(id);
            let (cb, first) = {
                let mut g = self.ui.borrow_mut();
                let Some(u) = g.mods.get_mut(id) else { continue };
                let Some(cb) = u.flush.take() else { continue };
                let first = !u.flushed;
                if first && !can_defer {
                    u.flushed = true;
                }
                (cb, first)
            };
            if first {
                let c0 = host_sys::time::thread_user_ns();
                scripts.call_kept_long(main, self, id, cb, &[], "longshot/ui flush", FIRST_FLUSH_NS);
                let spent = host_sys::time::thread_user_ns() - c0;
                if can_defer && let Some(u) = self.ui.borrow_mut().mods.get_mut(id) {
                    let committed = !u.shadow.is_empty();
                    if committed || spent > 5_000_000 || u.empty_flushes >= SYSTEM_EMPTY_FLUSH_LIMIT {
                        u.flushed = true;
                    } else {
                        u.empty_flushes += 1;
                    }
                }
            } else {
                scripts.call_kept(main, self, id, cb, &[], "longshot/ui flush");
            }
            scripts.release_callback(id, cb);
        }
    }

    /// At the frame's end: the images decoded since handed to the UI thread, and the game's HUD followed.
    pub fn ui_frame_end(&mut self, main: &MainThread) {
        let Some(sink) = self.ui_sink() else { return };
        // (the maps whether or not a mod has UI: the pause map's cursor takes the pointer by them)
        self.ui_map_frame(&sink);
        if self.ui.borrow().mods.is_empty() {
            return;
        }
        self.ui_world_and_places(main, &sink);
        let disk = Arc::clone(&self.disk);
        let icons = self.hosts().icons.clone();
        let ids: Vec<ModId> = self.ui.borrow().mods.keys().cloned().collect();
        for id in &ids {
            // (a mod whose images are all decoded and sent: nothing to do, its folder not even looked up)
            let idle = self
                .ui
                .borrow()
                .mods
                .get(id)
                .is_none_or(|u| !u.images.busy() && u.srcs.values().all(|(_, sent)| *sent));
            if idle {
                continue;
            }
            let root = self.mod_root(id);
            let from = images::Sources { root: root.as_ref(), disk: &disk, icons: icons.as_ref() };
            let mut ready = Vec::new();
            {
                let mut g = self.ui.borrow_mut();
                let Some(u) = g.mods.get_mut(id) else { continue };
                u.images.frame(id.as_str(), &from);
                for (src, (iid, sent)) in &mut u.srcs {
                    if *sent {
                        continue;
                    }
                    if let Some(v) = u.images.view(*iid)
                        && v.state == image_state::READY
                        && let Some(rgba) = v.rgba
                    {
                        *sent = true;
                        ready.push(Msg::Image {
                            mod_serial: u.serial,
                            src: Arc::clone(src),
                            id: *iid,
                            width: v.w,
                            height: v.h,
                            rgba,
                        });
                    }
                }
            }
            for m in ready {
                sink.send(m);
            }
        }
        let hidden = !self.hud_shown();
        let changed = {
            let mut g = self.ui.borrow_mut();
            let c = g.hud_hidden != hidden;
            g.hud_hidden = hidden;
            c
        };
        if changed {
            sink.send(Msg::HudHidden(hidden));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemDisk;
    use crate::script::ScriptHost;
    use crate::value::CallbackId;

    struct RecordingScripts {
        calls: Vec<Option<i64>>,
    }

    impl ScriptHost for RecordingScripts {
        fn start(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &crate::script::ScriptMod,
        ) -> Result<(), crate::script::StartError> {
            Ok(())
        }
        fn frame_begin(&mut self, _: &MainThread, _: u64) {}
        fn fire(&mut self, _: &MainThread, _: &mut Services, _: u16, _: &Value, _: Option<&ModId>) {}
        fn settle(&mut self, _: &MainThread, _: &mut Services) {}
        fn frame_end(&mut self, _: &MainThread) {}
        fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
        fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
            Vec::new()
        }
        fn call_kept(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &ModId,
            _: CallbackId,
            _: &[Value],
            _: &str,
        ) -> Option<Value> {
            self.calls.push(None);
            Some(Value::Null)
        }
        fn call_kept_long(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &ModId,
            _: CallbackId,
            _: &[Value],
            _: &str,
            budget_ns: i64,
        ) -> Option<Value> {
            self.calls.push(Some(budget_ns));
            Some(Value::Null)
        }
        fn release_callback(&mut self, _: &ModId, _: CallbackId) {}
    }

    #[test]
    fn empty_first_flush_defers_once_for_system_mod_and_consumes_on_consecutive_empty() {
        let mut services = Services::for_tests(Arc::new(MemDisk::default()));
        let main = MainThread::for_tests();
        let id = ModId::new("system/menu");
        services.running.borrow_mut().insert(id.clone(), true);
        services.ui.borrow_mut().mods.insert(id.clone(), UiMod::default());
        *services.load_order.borrow_mut() = Rc::new(vec![id.clone()]);
        let mut scripts = RecordingScripts { calls: Vec::new() };

        // Frame 1: empty startup flush -> uses FIRST_FLUSH_NS and defers once.
        services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(1));
        services.ui_update_end(&main, &mut scripts);

        // Frame 2: second consecutive empty flush -> uses FIRST_FLUSH_NS, then consumes the startup allowance.
        services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(2));
        services.ui_update_end(&main, &mut scripts);

        // Frame 3: returns to normal accounting.
        services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(3));
        services.ui_update_end(&main, &mut scripts);

        assert_eq!(scripts.calls, vec![Some(FIRST_FLUSH_NS), Some(FIRST_FLUSH_NS), None]);
    }

    #[test]
    fn the_mods_tab_is_told_of_a_settings_page_and_of_one_with_an_empty_title() {
        let services = Services::for_tests(Arc::new(MemDisk::default()));
        let id = ModId::new("me/page");
        services.ui.borrow_mut().mods.insert(id.clone(), UiMod::default());
        services.perms.borrow_mut().started(id.as_str(), crate::perms::Grants::from_names(["ui.settings"]));
        let grants = Grants { hud: true, window: false, settings: true, world: false, pause: false };
        let commit = |b: &str| services.ui_commit_text(&id, grants, b, &[], &mut |_| false);
        assert_eq!(services.ui_settings_page(&id), None, "none mounted");
        assert_eq!(services.ui_settings_page(&ModId::new("me/none")), None, "no UI at all");
        commit(r#"[["create",1,"Box",null],["create",2,"Box",null],["mount",2,"hud",{"title":""}]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), None, "a HUD root is no page");
        commit(r#"[["mount",1,"settings",null]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), Some(SettingsPage::Headed));
        commit(r#"[["unmount",1]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), None, "gone with its root");
        commit(r#"[["mount",1,"settings",null]]"#).unwrap();
        let bad = r#"[["unmount",1],["mount",1,"settings",{"title":""}],["mount",9,"settings",null]]"#;
        commit(bad).unwrap_err();
        assert_eq!(services.ui_settings_page(&id), Some(SettingsPage::Headed), "a refused batch changes nothing");
        commit(r#"[["unmount",1],["mount",1,"settings",{"title":""}]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), Some(SettingsPage::Bare));
        commit(r#"[["create",3,"Box",null]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), Some(SettingsPage::Bare), "a later batch leaves it as it is");
        commit(r#"[["unmount",1],["mount",1,"settings",null]]"#).unwrap();
        assert_eq!(services.ui_settings_page(&id), Some(SettingsPage::Headed));
    }

    #[test]
    fn ordinary_ui_mod_keeps_one_shot_startup_allowance() {
        let mut services = Services::for_tests(Arc::new(MemDisk::default()));
        let main = MainThread::for_tests();
        let id = ModId::new("me/hud");
        services.running.borrow_mut().insert(id.clone(), false);
        services.ui.borrow_mut().mods.insert(id.clone(), UiMod::default());
        *services.load_order.borrow_mut() = Rc::new(vec![id.clone()]);
        let mut scripts = RecordingScripts { calls: Vec::new() };

        // Frame 1: empty flush still consumes the one-shot startup allowance for non-system mods.
        services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(1));
        services.ui_update_end(&main, &mut scripts);

        // Frame 2: normal accounting.
        services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(2));
        services.ui_update_end(&main, &mut scripts);

        assert_eq!(scripts.calls, vec![Some(FIRST_FLUSH_NS), None]);
    }

    #[test]
    fn a_mods_window_is_open_from_its_mount_until_it_is_closed() {
        // (a pointer capture takes the mouse while its mod has a window open: the input service is told)
        struct Sink(std::sync::Mutex<Vec<Event>>, std::sync::atomic::AtomicU64);
        impl UiSink for Sink {
            fn send(&self, _: Msg) {}
            fn take_events(&self) -> (Vec<Event>, u64) {
                (std::mem::take(&mut *self.0.lock().unwrap()), self.1.load(std::sync::atomic::Ordering::Relaxed))
            }
        }
        let mut services = Services::for_tests(Arc::new(MemDisk::default()));
        let sink = Arc::new(Sink(std::sync::Mutex::default(), std::sync::atomic::AtomicU64::new(0)));
        services.set_hosts(super::super::host::Hosts { ui: Some(sink.clone()), ..Default::default() });
        let main = MainThread::for_tests();
        let id = ModId::new("a/map");
        let serial = SERIAL_BIT | 1;
        services.ui.borrow_mut().mods.insert(id.clone(), UiMod { serial, ..UiMod::default() });
        *services.load_order.borrow_mut() = Rc::new(vec![id.clone()]);
        let grants = Grants { hud: false, window: true, settings: false, world: false, pause: false };
        let commit = |s: &Services, batch: &str| s.ui_commit_text(&id, grants, batch, &[], &mut |_| true).unwrap();
        let open = |s: &Services| s.input.borrow().windows.contains(&id);
        assert!(!open(&services));
        commit(&services, r#"[["create", 1, "Window", {}], ["mount", 1, "window", {}]]"#);
        assert!(open(&services), "mounted: open");
        let close = Event {
            mod_serial: serial,
            node: 1,
            pause_visit: None,
            kind: game_ui::events::Kind::Close,
            payload: Payload::None,
        };
        sink.0.lock().unwrap().push(close.clone());
        services.ui_frame_begin(&main, &mut RecordingScripts { calls: Vec::new() });
        assert!(!open(&services), "closed by the player");
        commit(&services, r#"[["unmount", 1], ["mount", 1, "window", {}]]"#);
        assert!(open(&services), "mounted again");
        sink.0.lock().unwrap().push(Event { kind: game_ui::events::Kind::Expire, ..close });
        services.ui_frame_begin(&main, &mut RecordingScripts { calls: Vec::new() });
        assert!(!open(&services), "its lifetime over");
        commit(&services, r#"[["mount", 1, "window", {}]]"#);
        commit(&services, r#"[["unmount", 1]]"#);
        assert!(!open(&services), "closed by its mod");
        commit(&services, r#"[["mount", 1, "window", {}]]"#);
        assert!(open(&services));
        sink.1.store(1, std::sync::atomic::Ordering::Relaxed); // (an event dropped: it may have been a Close)
        services.ui_frame_begin(&main, &mut RecordingScripts { calls: Vec::new() });
        assert!(!open(&services), "an event dropped: the window counts closed, not held open");
        commit(&services, r#"[["unmount", 1], ["mount", 1, "window", {}]]"#);
        assert!(open(&services), "mounted again");
        services.ui_gone(&id);
        assert!(!open(&services), "its UI gone with its mod");
    }

    #[test]
    fn mounted_leaf_node_counts_as_real_ui_and_consumes_startup_allowance() {
        struct LeafOnFlush {
            commit_on: CallbackId,
            calls: Vec<Option<i64>>,
        }
        impl ScriptHost for LeafOnFlush {
            fn start(
                &mut self,
                _: &MainThread,
                _: &mut Services,
                _: &crate::script::ScriptMod,
            ) -> Result<(), crate::script::StartError> {
                Ok(())
            }
            fn frame_begin(&mut self, _: &MainThread, _: u64) {}
            fn fire(&mut self, _: &MainThread, _: &mut Services, _: u16, _: &Value, _: Option<&ModId>) {}
            fn settle(&mut self, _: &MainThread, _: &mut Services) {}
            fn frame_end(&mut self, _: &MainThread) {}
            fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
            fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
                Vec::new()
            }
            fn call_kept(
                &mut self,
                _: &MainThread,
                _: &mut Services,
                _: &ModId,
                _: CallbackId,
                _: &[Value],
                _: &str,
            ) -> Option<Value> {
                self.calls.push(None);
                Some(Value::Null)
            }
            fn call_kept_long(
                &mut self,
                _: &MainThread,
                services: &mut Services,
                id: &ModId,
                cb: CallbackId,
                _: &[Value],
                _: &str,
                budget_ns: i64,
            ) -> Option<Value> {
                self.calls.push(Some(budget_ns));
                if cb == self.commit_on {
                    // Commit a single mounted leaf node (len == 1, mounts == 1).
                    let batch = serde_json::json!([
                        ["create", 1, "Text", {}],
                        ["text", 1, "leaf"],
                        ["mount", 1, "settings", {}]
                    ]);
                    let grants = Grants { hud: false, window: false, settings: true, world: false, pause: false };
                    let mut g = services.ui.borrow_mut();
                    let u = g.mods.get_mut(id).unwrap();
                    u.shadow.commit(&batch, grants, &|_| Ok(())).expect("leaf mount commits");
                    assert_eq!(u.shadow.len(), 1);
                    assert_eq!(u.shadow.mounts().count(), 1);
                }
                Some(Value::Null)
            }
            fn release_callback(&mut self, _: &ModId, _: CallbackId) {}
        }

        // Case 1: mounted leaf on the very first flush (empty_flushes == 0 < SYSTEM_EMPTY_FLUSH_LIMIT)
        // must immediately consume FIRST_FLUSH_NS so Frame 2 uses normal accounting.
        {
            let mut services = Services::for_tests(Arc::new(MemDisk::default()));
            let main = MainThread::for_tests();
            let id = ModId::new("system/menu");
            services.running.borrow_mut().insert(id.clone(), true);
            services.ui.borrow_mut().mods.insert(id.clone(), UiMod::default());
            *services.load_order.borrow_mut() = Rc::new(vec![id.clone()]);
            let mut scripts = LeafOnFlush { commit_on: CallbackId(1), calls: Vec::new() };

            services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(1));
            services.ui_update_end(&main, &mut scripts);

            services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(2));
            services.ui_update_end(&main, &mut scripts);

            assert_eq!(scripts.calls, vec![Some(FIRST_FLUSH_NS), None]);
        }

        // Case 2: empty startup flush -> leaf mount -> ordinary update.
        {
            let mut services = Services::for_tests(Arc::new(MemDisk::default()));
            let main = MainThread::for_tests();
            let id = ModId::new("system/menu");
            services.running.borrow_mut().insert(id.clone(), true);
            services.ui.borrow_mut().mods.insert(id.clone(), UiMod::default());
            *services.load_order.borrow_mut() = Rc::new(vec![id.clone()]);
            let mut scripts = LeafOnFlush { commit_on: CallbackId(2), calls: Vec::new() };

            // Frame 1: empty flush -> deferred once.
            services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(1));
            services.ui_update_end(&main, &mut scripts);

            // Frame 2: commits a single mounted leaf node -> consumes FIRST_FLUSH_NS.
            services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(2));
            services.ui_update_end(&main, &mut scripts);

            // Frame 3: ordinary update -> normal accounting.
            services.ui.borrow_mut().mods.get_mut(&id).unwrap().flush = Some(CallbackId(3));
            services.ui_update_end(&main, &mut scripts);

            assert_eq!(scripts.calls, vec![Some(FIRST_FLUSH_NS), Some(FIRST_FLUSH_NS), None]);
        }
    }
}
