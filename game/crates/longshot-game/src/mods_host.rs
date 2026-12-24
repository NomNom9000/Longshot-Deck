//! The Mods tab's side of the game for `longshot/mods-host` (`api::services::mods_host`): the loader's snapshot and
//! edits, the menu's Restart, the cheats the folders bring (`sysmod_cheats::tab`). The system
//! mod `system/mods-tab` (`game/mods/mods-tab`, TypeScript) draws the tab with it. The renderer reads one thing of it
//! for play: the keys each mod binds ([`current_mod_keys`]).

use std::sync::{Arc, OnceLock};

use api::loader::{Edit, TabHandle, TabSnapshot};
use api::services::host::{CheatLine, ModsTabHost};

static TAB: OnceLock<TabHandle> = OnceLock::new();

/// The loader's tab, given once by `game_init` after the scan.
pub fn set_tab(tab: TabHandle) {
    let _ = TAB.set(tab);
}

/// The builder said `profile_changed`: the loader reads the profile again at the next acquire phase.
pub(crate) fn profile_changed() {
    queue(Edit::ProfileChanged);
}

/// The newest snapshot of the tab (none before `game_init`'s scan: an empty one).
pub(crate) fn latest(reading: bool) -> Arc<TabSnapshot> {
    static EMPTY: OnceLock<Arc<TabSnapshot>> = OnceLock::new();
    TAB.get().map_or_else(|| Arc::clone(EMPTY.get_or_init(Arc::default)), |t| t.snapshot(reading))
}

/// The Safe start as the tab says it: 0 none, 1 set for the game (`HOS_NO_MODS`), 2 the tab's, asked for this start.
#[must_use]
pub fn safe_start_of(snap: &TabSnapshot) -> u8 {
    match (snap.safe_start, crate::safe_start::taken()) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

/// An edit queued for the main thread's next acquire phase (none before `game_init`'s scan).
pub fn queue(e: Edit) {
    if let Some(t) = TAB.get() {
        t.edit(e);
    }
}

/// A keybind setting's key from its JSON value (`{"key":"F2","pad":null}`), as its virtual-key code's decimal text
/// (`key_names`, the one table: the renderer has none), `None` for none.
fn key_of(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let name = v.get("key")?.as_str().filter(|k| !k.is_empty())?;
    host_sys::input::key_vk(name).map(|vk| vk.to_string())
}

/// The keys each mod with a page binds, a line a mod: its UI id, its debug page's key's code (`""` none), then each
/// keybind setting's key's code, tab-separated. What the renderer needs in play: a debug page's key opens it, and a mod's keys close
/// its focused window.
#[must_use]
pub fn mod_keys(snap: &TabSnapshot) -> String {
    let mut out = String::new();
    for page in snap.rows.iter().filter_map(|r| r.page.as_ref()) {
        out.push_str(&page.id);
        out.push('\t');
        out.push_str(&page.debug_key.as_ref().and_then(|d| key_of(&d.value)).unwrap_or_default());
        for s in page.settings.iter().filter(|s| matches!(s.spec.kind, api::manifest::SettingType::Keybind)) {
            if let Some(k) = key_of(&s.value) {
                out.push('\t');
                out.push_str(&k);
            }
        }
        out.push('\n');
    }
    out
}

/// The serial of the permission prompt waiting for the player's answer (0 none: the menu opens for it once, on the Mods
/// tab, which draws it).
#[must_use]
pub fn prompt_serial() -> u32 {
    latest(false).prompt.as_ref().map_or(0, |p| p.serial)
}

/// [`mod_keys`] of the newest snapshot.
#[must_use]
pub fn current_mod_keys() -> String {
    mod_keys(&latest(false))
}

/// The game's Mods tab.
pub struct Game;

impl ModsTabHost for Game {
    fn snapshot(&self, reading: bool) -> Arc<TabSnapshot> {
        latest(reading)
    }

    fn builder(&self) -> bool {
        crate::builder_link::link().is_some_and(|l| !l.closed())
    }

    fn safe_start(&self) -> u8 {
        safe_start_of(&latest(false))
    }

    fn sandbox(&self) -> String {
        crate::host::sandbox_note()
    }

    fn edit(&self, e: Edit) {
        queue(e);
    }

    fn restart(&self) {
        // (the menu's Restart: everything saved, the window closed, the game started again; always posted)
        host_sys::log::info("menu: restart now, from the Mods tab");
        let _ = host_sys::settings_link::action(host_sys::settings_link::Action::Press("restart"));
    }

    fn cheats(&self) -> Vec<CheatLine> {
        sysmod_cheats::tab::rows()
            .into_iter()
            .map(|r| CheatLine { name: r.name, folder: r.mod_folder, note: r.note, kind: r.kind, on: r.on })
            .collect()
    }

    fn cheat_set(&self, index: usize, on: bool) {
        sysmod_cheats::tab::ask(index, on);
    }

    fn open_logs(&self) -> bool {
        if !self.builder() {
            return false;
        }
        // (the builder's open waits for its answer: never on a frame's thread)
        std::thread::Builder::new().name("open-logs".into()).spawn(|| crate::builder_link::open("logs")).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::loader::tab::{Page, PageStatus, TabRow};
    use api::manifest::{SettingScope, SettingSpec, SettingType};
    use api::settings::SettingRow;

    fn keybind(id: &str, value: &str) -> SettingRow {
        SettingRow {
            spec: SettingSpec {
                id: id.into(),
                label: id.into(),
                help: None,
                kind: SettingType::Keybind,
                scope: SettingScope::Profile,
                restart: false,
                default: serde_json::Value::Null,
                store: api::settings::Store::Profile,
                place: None,
                preset_exempt: false,
                shown_if: None,
                locked_by: None,
                preset_values: None,
                hints: Vec::new(),
                default_text: None,
                display_scale: None,
                legacy_id: None,
                renamed_from: Vec::new(),
                native: api::settings::NativeUse::default(),
                layout: api::manifest::setting::SettingLayout::default(),
            },
            value: value.into(),
            is_default: false,
            editable: true,
            hint: String::new(),
            locked: String::new(),
            preset_changed: false,
        }
    }

    #[test]
    fn each_mods_keys_are_a_line() {
        let page = Page {
            id: "a/hud".into(),
            name: "HUD".into(),
            version: "1.0.0".into(),
            author: String::new(),
            state: String::new(),
            status: PageStatus::Running,
            live: true,
            can_restart: false,
            settings: vec![keybind("open", r#"{"key":"F2","pad":null}"#), keybind("none", r#"{"key":null,"pad":"L"}"#)],
            debug_key: Some(keybind("$debugKey", r#"{"key":"F9","pad":null}"#)),
            debug_page: false,
            settings_page: None,
            changes: String::new(),
            permissions: Vec::new(),
        };
        let row = |id: &str, page: Option<Page>| TabRow {
            id: id.into(),
            detail: String::new(),
            note: String::new(),
            list_noted: false,
            loads_last: false,
            folder: String::new(),
            enabled: true,
            live: page.is_some(),
            system: false,
            required: false,
            asks: false,
            warning: String::new(),
            build: false,
            held: false,
            dependents: Vec::new(),
            page,
            cheats_folder: String::new(),
            modules: String::new(),
        };
        let snap =
            TabSnapshot { rows: vec![row("a/hud", Some(page)), row("local/fps", None)], ..TabSnapshot::default() };
        assert_eq!(mod_keys(&snap), "a/hud\t120\t113\n", "no page: no line; a keybind with no key: none; codes");
    }
}
