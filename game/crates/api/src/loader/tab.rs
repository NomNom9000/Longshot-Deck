//! The Mods tab's view: one snapshot of every row, built on the main thread and published whole for the menu's
//! thread ([`TabHandle::snapshot`]), and the menu's edits queued back ([`TabHandle::edit`]), made at the next acquire
//! phase in the order they were sent. The renderer never reads the live rows, which the main thread rewrites.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{Loader, RowKind, State};
use crate::perms::{Grants, PermissionRow, PromptView};
use crate::services::Services;
use crate::services::shared::{HudPlace, SharedView};
use crate::services::ui::SettingsPage;
use crate::settings::SettingRow;

/// A row's status, as the mod's page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageStatus {
    /// Off.
    Off,
    /// Starts at a next frame.
    Starting,
    /// Running.
    Running,
    /// Waits for a grant.
    Waiting,
    /// Stopped for this session.
    Stopped,
    /// Its start failed.
    Failed,
    /// Not loaded (or broken).
    NotLoaded,
    /// Cannot start.
    Cannot,
    /// Loaded, its files alone.
    Files,
}

/// A manifest mod's page.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// Who made it (`""` none).
    pub author: String,
    /// What its state says.
    pub state: String,
    /// Its status.
    pub status: PageStatus,
    /// Its switch takes effect while the game runs.
    pub live: bool,
    /// Its page offers Start again.
    pub can_restart: bool,
    /// Its settings' rows (its declared ones, then the host's Sound volume), its own words (label, help, choices) in the
    /// menu's language ([`crate::services::i18n::ManifestWords`]).
    pub settings: Vec<SettingRow>,
    /// Its "Open debug page" key row, when it asks for `ui.settings`: the key works in play from the game's start (the
    /// page may mount later); the page shows the row only with a page mounted ([`Page::debug_key_shown`]).
    pub debug_key: Option<SettingRow>,
    /// It has a debug page mounted now: the page's Open debug page line shows.
    pub debug_page: bool,
    /// The settings page it has mounted now, as its page here shows it (`None`: none, or its permission taken back).
    pub settings_page: Option<SettingsPage>,
    /// Its permissions' rows (required, then optional).
    pub permissions: Vec<PermissionRow>,
    /// What its last stop undid of its writes to the game's state, while it is off or stopped (`""` none):
    /// [`changes_text`].
    pub changes: String,
}

impl Page {
    /// Its "Open debug page" key row as the page lists it: only while it has a debug page mounted, as the Open debug
    /// page line (a key for a page it has not got opens nothing).
    #[must_use]
    pub fn debug_key_shown(&self) -> Option<&SettingRow> {
        self.debug_key.as_ref().filter(|_| self.debug_page)
    }
}

/// The page's line for a stopped mod's writes (the undo journal's [`crate::journal::Counts`]): what its stop put back,
/// what it left as the game has it, what a save keeps, what waits for play; `""` when it has none of them.
#[must_use]
pub fn changes_text(c: &crate::journal::Counts) -> String {
    let n = |k: usize, one: &str, many: &str| {
        format!("{k}{} {}", if c.partial { "+" } else { "" }, if k == 1 { one } else { many })
    };
    let mut parts = Vec::new();
    if c.undone > 0 || (c.left == 0 && c.saved > 0) {
        parts.push(format!("{} undone", n(c.undone, "change", "changes")));
    }
    if c.left > 0 {
        parts.push(format!("{} left as the game has them now", n(c.left, "change", "changes")));
    }
    if c.saved > 0 {
        parts.push(format!("{} kept (already saved)", c.saved));
    }
    if c.unsaved > 0 {
        parts.push(format!("{} still to undo (items and Link's magic wait for play)", c.unsaved));
    }
    if parts.is_empty() { String::new() } else { format!("Turned off: {}.", parts.join(", ")) }
}

/// One row of the Mods tab.
#[derive(Debug, Clone, PartialEq)]
pub struct TabRow {
    /// Its id (what an edit names).
    pub id: String,
    /// What it is.
    pub detail: String,
    /// What keeps it off or what it does.
    pub note: String,
    /// Its note includes the list's own (the profile's `profile.json` is not a list, or the last change is not
    /// saved): what the tab says of the whole list is said there already.
    pub list_noted: bool,
    /// The name of its folder under the mods folder (`""` for a mod built into the game).
    pub folder: String,
    /// Its switch.
    pub enabled: bool,
    /// Its switch takes effect while the game runs.
    pub live: bool,
    /// A system mod (first, never moved).
    pub system: bool,
    /// It asks to load last: below the mods that don't, and not moved past them.
    pub loads_last: bool,
    /// The player cannot switch it off.
    pub required: bool,
    /// Its code (its own hook sites) waits for the player's acceptance of [`TabRow::warning`] ([`Edit::Accept`]).
    pub asks: bool,
    /// What the player is told before accepting its code (`""` when it asks nothing).
    pub warning: String,
    /// It waits for a build: its own hook sites, or ExeFS patches of a mod that is on.
    pub build: bool,
    /// None of it loads, for a reason its note says (the build left it out whole, its code waits): what the list says
    /// of a mod with no page.
    pub held: bool,
    /// The running mods that need it, by name (the confirmation before it is turned off).
    pub dependents: Vec<String>,
    /// Its page, for a manifest mod.
    pub page: Option<Page>,
    /// What the build did with its code modules (`exefs/subsdk*`): each built in, waiting for a build or left out and
    /// why ([`super::modules_note`]), `""` for a mod without (its page's Code modules line).
    pub modules: String,
    /// The name of its folder when it brings cheats (what the cheats system mod names it by: its page lists them), `""`
    /// for a mod without.
    pub cheats_folder: String,
}

/// The Mods tab, whole.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TabSnapshot {
    /// Every row, in the list's order.
    pub rows: Vec<TabRow>,
    /// How many of the menu's edits were made (the menu's own count tells when its last one is in).
    pub edits: u64,
    /// The permission prompt waiting, the first.
    pub prompt: Option<PromptView>,
    /// 0 while the order and the switches are the start's, else a number for them (the restart question).
    pub changed: u64,
    /// The mods on whose code waits for a build ([`super::Loader::rebuild_needed`]): a restart to apply the changes
    /// goes through the builder.
    pub rebuild: Vec<String>,
    /// `profile.json` is not a list (no switch of it is read).
    pub list_bad: bool,
    /// The last change could not be written (it is kept for the next write).
    pub unsaved: bool,
    /// Longshot's own registries as the game resolves them: the Keybinds, Commands and HUD pages.
    pub shared: SharedView,
    /// A change to files the game had loaded may need a restart to show
    /// ([`crate::services::restart_note::RestartNote::due`]).
    pub restart_later: bool,
    /// This start is a Safe start (`HOS_NO_MODS`, or the tab's Safe start asked for it): no mods but the `always` ones.
    pub safe_start: bool,
    /// How many of the player's mods, on at this start, did not load or start: `None` until every mod of the start has
    /// had its start, then the same for the whole session. One whose content could not be added counts.
    /// A switch is not a failure, made while mods are still starting or later (one that failed and is switched off
    /// before the count is given is left out), and a mod added since the start is not counted.
    pub startup_failed: Option<u32>,
}

/// One edit from the menu, by its row's id (and a setting by its id, a permission by its name).
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// A row switched.
    Switch {
        /// The row.
        id: String,
        /// On.
        on: bool,
    },
    /// A row moved a place.
    Move {
        /// The row.
        id: String,
        /// Up (else down).
        up: bool,
    },
    /// A row moved to another's place, the rows between moved one toward where it was.
    MoveTo {
        /// The row.
        id: String,
        /// The row whose place it takes.
        to: String,
    },
    /// A setting's value set (`None`: its default again).
    Setting {
        /// The mod.
        id: String,
        /// The setting's id.
        key: String,
        /// Its value's JSON text.
        json: Option<String>,
    },
    /// An optional permission switched on the mod's page.
    Permission {
        /// The mod.
        id: String,
        /// The permission's name.
        name: String,
        /// Granted.
        on: bool,
    },
    /// The builder said `profile_changed`: the profile's list read again ([`super::Loader::profile_changed`]).
    ProfileChanged,
    /// Start again (a mod that failed or stopped).
    Restart {
        /// The mod.
        id: String,
    },
    /// The player accepted the warning about a mod's code (its own hook sites).
    Accept {
        /// The mod.
        id: String,
    },
    /// A command of the palette run (the Commands page).
    Command {
        /// The mod.
        id: String,
        /// The command's id.
        command: String,
        /// Its arguments, a JSON object (null: every one its default).
        args: serde_json::Value,
    },
    /// One of a mod's HUD roots moved or hidden (the HUD page).
    Hud {
        /// The mod.
        id: String,
        /// The root's key (`HudRoot::key`).
        key: String,
        /// Where the player put it.
        place: HudPlace,
    },
    /// The player's answer to the permission prompt numbered `serial` (ignored when it is not the one waiting).
    Answer {
        /// The prompt's number.
        serial: u32,
        /// Allowed.
        allow: bool,
    },
}

/// Edits of the Mods tab waiting for the main thread, at most.
pub const EDITS_QUEUED: usize = 256;

#[derive(Default)]
struct Shared {
    latest: Mutex<Arc<TabSnapshot>>,
    edits: Mutex<Vec<Edit>>,
    /// Whether an edit was dropped (said once).
    edits_dropped: AtomicBool,
    reading: AtomicBool,
}

/// The Mods tab's side of the loader, shared with the menu's thread.
#[derive(Clone, Default)]
pub struct TabHandle {
    shared: Arc<Shared>,
}

impl TabHandle {
    /// The newest snapshot. Any thread. `reading`: the tab is open (its rows are built again each frame while it is,
    /// for a script mod's state).
    #[must_use]
    pub fn snapshot(&self, reading: bool) -> Arc<TabSnapshot> {
        if reading {
            self.shared.reading.store(true, Ordering::Relaxed);
        }
        Arc::clone(&self.shared.latest.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// An edit queued for the main thread. Any thread. At most [`EDITS_QUEUED`] wait: past them an edit is dropped
    /// (the main thread takes them every frame; a menu that sends more is stuck, and the log says so once).
    pub fn edit(&self, e: Edit) {
        let mut q = self.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if q.len() >= EDITS_QUEUED {
            drop(q);
            if !self.shared.edits_dropped.swap(true, Ordering::Relaxed) {
                host_sys::log::warn(&format!(
                    "mods: more than {EDITS_QUEUED} Mods tab edits wait: the newest are dropped"
                ));
            }
            return;
        }
        q.push(e);
    }

    pub(crate) fn take_edits(&self) -> Vec<Edit> {
        std::mem::take(&mut *self.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    pub(crate) fn wants_refresh(&self) -> bool {
        self.shared.reading.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn publish(&self, s: TabSnapshot) {
        *self.shared.latest.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(s);
    }
}

/// A row as `longshot/mods` (`mods.control`, the control bridge) sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlRow {
    /// Its id.
    pub id: String,
    /// The folder its code is read from.
    pub root: std::path::PathBuf,
    /// The resolver chose a version of it.
    pub chosen: bool,
    /// It is a folder (dev mode reloads it).
    pub folder: bool,
    /// A system mod.
    pub system: bool,
    /// Its switch takes effect at once.
    pub live: bool,
    /// Running.
    pub running: bool,
    /// Stopped or failed.
    pub stopped: bool,
    /// Waits for a grant.
    pub waiting: bool,
    /// Off, not loaded, broken or cannot start.
    pub off: bool,
    /// Its live switch.
    pub switch_on: bool,
    /// What it was granted at its start.
    pub granted: Grants,
}

/// A page's rows with the mod's own words in the menu's language: each declared setting's label, help, group and
/// choices looked up in its strings (`words`); the host's rows (an id starting `$`: Sound volume, Open debug page) as they are,
/// worded by the Mods tab in its own strings.
fn worded(mut rows: Vec<SettingRow>, words: &crate::services::i18n::ManifestWords) -> Vec<SettingRow> {
    for r in rows.iter_mut().filter(|r| !r.spec.id.starts_with('$')) {
        let s = &mut r.spec;
        s.label = words.of(&s.label);
        s.help = s.help.as_deref().map(|h| words.of(h));
        s.layout.group = s.layout.group.as_deref().map(|g| words.of(g));
        if let crate::manifest::SettingType::Choice { options } = &mut s.kind {
            for o in options.iter_mut() {
                *o = words.of(o);
            }
        }
    }
    rows
}

/// Row `i` as the tab shows it; a page's settings and permissions only once the services are made (`None`: the scan's
/// snapshot, before the first frame).
pub(super) fn row_of(l: &Loader, i: usize, services: Option<&Services>) -> TabRow {
    let r = &l.rows[i];
    let (detail, note) = l.texts(i, services);
    let page = l.found_of(i).filter(|_| r.is_manifest()).map(|(m, _package)| {
        let on = if r.live { r.switch_on } else { r.enabled };
        let state = if !note.is_empty() {
            note.clone()
        } else if on {
            if r.live { l.on_soon(r).to_owned() } else { "On: applies at the next start.".to_owned() }
        } else {
            "Off.".to_owned()
        };
        let status = match r.state {
            State::Pending => PageStatus::Starting,
            // (its content was not added: the list says so, as the notice at the start sends the player there)
            State::Running | State::Content if !r.content_note.is_empty() => PageStatus::NotLoaded,
            State::Running => PageStatus::Running,
            State::Waits => PageStatus::Waiting,
            State::Stopped => PageStatus::Stopped,
            State::Failed => PageStatus::Failed,
            State::NotLoaded | State::Broken | State::Held => PageStatus::NotLoaded,
            State::Cannot => PageStatus::Cannot,
            State::Content => PageStatus::Files,
            State::Off if on && r.live => PageStatus::Starting,
            State::Off => PageStatus::Off,
        };
        let running = r.state == State::Running;
        let stopped = matches!(status, PageStatus::Off | PageStatus::Stopped | PageStatus::Failed);
        let mounted = services.filter(|_| running).map(|s| (s, crate::call::ModId::new(r.id.as_str())));
        let debug_page = mounted.as_ref().is_some_and(|(s, id)| s.ui_has_debug(id));
        let settings_page = mounted.as_ref().and_then(|(s, id)| s.ui_settings_page(id));
        Page {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.to_string(),
            author: m.author.clone().unwrap_or_default(),
            state,
            status,
            live: r.live,
            can_restart: r.chosen.is_some() && matches!(r.state, State::Stopped | State::Failed),
            settings: services.map_or_else(Vec::new, |s| {
                let rows =
                    s.settings.borrow().rows(&r.id, m, running, s.storage.borrow().save_open(), &s.storage.borrow());
                let folder = r.root.as_deref().unwrap_or(&r.path);
                worded(rows, &s.manifest_words(&crate::call::ModId::new(r.id.as_str()), Some(folder)))
            }),
            debug_key: services.and_then(|s| s.settings.borrow().debug_key_row(&r.id, m, &s.storage.borrow())),
            debug_page,
            settings_page,
            permissions: services.map_or_else(Vec::new, |s| {
                s.perms.borrow().rows(&r.id, m, r.system || matches!(r.kind, RowKind::NativeSystem(_)))
            }),
            changes: services
                .filter(|_| stopped)
                .map(|s| changes_text(&s.journal.borrow().count(&crate::call::ModId::new(r.id.as_str()))))
                .unwrap_or_default(),
        }
    });
    let warning = if r.asks {
        let name = l.found_of(i).map_or_else(|| r.id.clone(), |(m, _)| m.name.clone());
        let files: Vec<String> = l.code_files(i).into_iter().map(|(n, _)| n).collect();
        let parts = super::code_parts(&files, !r.modules.is_empty());
        if l.accepts_here() {
            format!(
                "{name} brings code of its own ({parts}): it changes the game's code, with full access to the running \
                 game. Accept it only for a mod whose source you trust. Its code goes into the game when the game is \
                 built again (Restart to apply); you are asked again whenever it changes."
            )
        } else {
            format!(
                "{name} brings code of its own ({parts}): it changes the game's code, with full access to the running \
                 game. {}",
                super::ACCEPT_ELSEWHERE
            )
        }
    } else {
        String::new()
    };
    let exefs_waits = r.enabled && !r.asks && r.exefs.as_ref().is_some_and(|e| e.waiting > 0);
    TabRow {
        id: r.id.clone(),
        detail,
        note,
        list_noted: !l.list_note().is_empty(),
        folder: if matches!(r.kind, RowKind::NativeSystem(_)) {
            String::new()
        } else {
            r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        },
        enabled: r.enabled,
        live: r.live,
        system: r.system,
        loads_last: r.loads_last,
        required: r.required,
        asks: r.asks,
        warning,
        build: r.waits_build || exefs_waits,
        held: r.held.is_some(),
        dependents: l.dependents(&r.id),
        page,
        modules: super::modules_note(&r.modules, r.enabled).trim_end().to_owned(),
        cheats_folder: match r.kind {
            RowKind::Files { cheats: true, .. } => {
                r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
            _ => String::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::changes_text;
    use crate::journal::Counts;

    #[test]
    fn a_stopped_mods_line_says_what_its_stop_undid() {
        assert_eq!(changes_text(&Counts::default()), "", "nothing written: no line");
        let c = Counts { undone: 12, saved: 3, ..Counts::default() };
        assert_eq!(changes_text(&c), "Turned off: 12 changes undone, 3 kept (already saved).");
        let c = Counts { undone: 1, left: 2, unsaved: 1, partial: true, ..Counts::default() };
        assert_eq!(
            changes_text(&c),
            "Turned off: 1+ change undone, 2+ changes left as the game has them now, 1 still to undo (items and Link's magic wait for play)."
        );
    }
}
