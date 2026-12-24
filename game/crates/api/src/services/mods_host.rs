//! `longshot/mods-host`: the Mods tab's data and edits, for the system mod that draws the tab (`system/mods-tab`,
//! TypeScript), over the loader's tab ([`crate::loader::TabSnapshot`], its edits) through the host part
//! [`ModsTabHost`] that `longshot-game` gives. Data only: the mod draws everything. Its permission, `mods.host`, is a
//! system mod's alone.
//!
//! An edit is queued for the loader and its Promise settles at once (the engine hands it to the mod at the next
//! acquire phase); the loader makes it at that phase, and the next snapshot shows it. While the tab is read-only
//! (`state().channel` false: a Safe start, no loader) an edit rejects with `ModsHostError` `read_only`. `restartToApply`
//! is always posted. `profileChanged` and `stateChanged` fire at the acquire phase, to `mods.host`'s holders alone.
//!
//! (The modtool's Get mods adds `search`, `details`, `installed`, `install`, `update`, `remove`, `requestTrust` and the
//! `progress` and `done` events to this module later.)

use std::sync::Arc;

use game_sites::MainThread;
use serde_json::{Value as J, json};

use crate::bindings::{ModsHostApi, ModsHostProfileChanged, ModsHostStateChanged, Permission};
use crate::call::{CallCx, Promise};
use crate::error::{ApiError, ApiResult};
use crate::loader::{ACCEPT_ELSEWHERE, Edit, Page, PageStatus, TabRow, TabSnapshot};
use crate::manifest::SettingType;
use crate::perms::{PermissionRow, PromptKind};
use crate::script::ScriptHost;
use crate::services::host::{CheatLine, ModsTabHost};
use crate::services::shared::{ArgKind, HudPlace, REGION_NAMES};
use crate::settings::SettingRow;
use crate::value::{Json, ToValue, Value};

use super::Services;

/// Mods one `setMods` switches, at most.
pub const SET_MODS_MAX: usize = 256;
/// What the tab says when this start is a Safe start: it is read-only.
pub const SAFE_START_WHY: &str = "Started without mods (safe start)";
/// What it says before the loader is there.
pub const CLOSED_WHY: &str = "The Mods tab is not ready: the game has no list of mods yet.";

/// What the service remembers between frames: the snapshot and the channel last told.
#[derive(Default)]
pub(crate) struct ModsHostService {
    seen: Option<Arc<TabSnapshot>>,
    changed: u64,
    rebuild: Vec<String>,
    channel: Option<bool>,
    /// The last `tab()` answer and what it was made from: asked again with nothing changed, it is given again (the
    /// Mods tab reads it on every change of the list, and making it is the most a frame of the tab's script costs).
    tab: Option<TabMemo>,
}

/// A `tab()` answer and what it was made from.
pub(crate) struct TabMemo {
    snap: Arc<TabSnapshot>,
    builder: bool,
    safe_start: u8,
    cheats: Vec<CheatLine>,
    /// The tab without its pages' screen effects, and each mod's page's id (none: no page).
    base: J,
    pages: Vec<Option<String>>,
    effects: Vec<Vec<J>>,
    out: Json,
}

/// A page's status by its name.
#[must_use]
pub fn status_name(s: PageStatus) -> &'static str {
    match s {
        PageStatus::Off => "off",
        PageStatus::Starting => "starting",
        PageStatus::Running => "running",
        PageStatus::Waiting => "waiting",
        PageStatus::Stopped => "stopped",
        PageStatus::Failed => "failed",
        PageStatus::NotLoaded => "notLoaded",
        PageStatus::Cannot => "cannot",
        PageStatus::Files => "files",
    }
}

/// A setting's row as the mod reads it.
#[must_use]
pub fn setting_json(r: &SettingRow) -> J {
    let s = &r.spec;
    let value: J = serde_json::from_str(&r.value).unwrap_or(J::Null);
    let (ty, count, min, max, step, unit, max_length, secret) = match &s.kind {
        SettingType::Toggle => ("toggle", 0, None, None, None, None, None, false),
        SettingType::Choice { options } => ("choice", options.len(), None, None, None, None, None, false),
        SettingType::Slider { min, max, step, unit } => {
            ("slider", 0, Some(*min), Some(*max), Some(*step), unit.clone(), None, false)
        }
        SettingType::Number { min, max, step, unit } => {
            ("number", 0, *min, *max, Some(*step), unit.clone(), None, false)
        }
        SettingType::Text { max_length, secret } => ("text", 0, None, None, None, None, Some(*max_length), *secret),
        SettingType::Color => ("color", 0, None, None, None, None, None, false),
        SettingType::Keybind => ("keybind", 0, None, None, None, None, None, false),
        SettingType::Button => ("button", 0, None, None, None, None, None, false),
        SettingType::Binding { .. } => ("binding", 0, None, None, None, None, None, false),
    };
    // (a secret's value never leaves: the page shows it empty)
    let value = if secret { J::String(String::new()) } else { value };
    // (a choice's labels are never in it: `options()` reads them for the rows shown)
    let help = s.help.as_deref().map(|h| fit(h, game_ui::caps::HELP_BYTES));
    json!({
        "id": s.id, "label": fit(&s.label, game_ui::caps::LABEL_BYTES), "help": help, "type": ty, "options": [], "optionCount": count, "min": min,
        "max": max,
        "step": step, "unit": unit, "maxLength": max_length, "secret": secret, "value": value,
        "isDefault": r.is_default, "editable": r.editable, "hint": r.hint, "locked": r.locked,
        "presetChanged": r.preset_changed, "group": s.layout.group.as_deref().map(|g| fit(g, game_ui::caps::LABEL_BYTES)),
    })
}

/// The options of choice `setting` of the mod of row `id` in `snap` (`options()`), `None` for none: each as the tab's
/// Choice takes it ([`fit`]).
fn choice_options(snap: &TabSnapshot, id: &str, setting: &str) -> Option<Vec<String>> {
    let page = snap.rows.iter().find(|m| m.id == id)?.page.as_ref()?;
    let row = page_rows(page).find(|r| r.spec.id == setting)?;
    match &row.spec.kind {
        SettingType::Choice { options } => Some(options.iter().map(|o| fit(o, game_ui::caps::OPTION_BYTES)).collect()),
        _ => None,
    }
}

/// `text` in `max` bytes, the most the UI takes of a Choice's option, an input's label or its help (the mod's strings
/// may translate them to more), or the loader shows of an error: whole when it fits, else cut at a character (at a space
/// when one is in its second half) and ended with "…", as the tab cuts a label. Cut here, where a string's bytes are
/// known at once: counted in the tab's script, a choice's 1,024 options would cost it milliseconds at each read, and a
/// page's labels and help, as long as a translation makes them, could fill its heap before it cut them.
pub(crate) fn fit(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut at = max - '…'.len_utf8();
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let cut = &text[..at];
    let cut = cut.rfind(char::is_whitespace).filter(|&i| i > cut.len() / 2).map_or(cut, |i| &cut[..i]);
    format!("{}…", cut.trim_end())
}

/// A mod page's settings shown at once, at most (a part: `settings()`).
pub const SETTINGS_A_PART: usize = 48;
/// The bytes of choices' options one part holds at most (its first row whatever its own: a choice's 1,024 of 128
/// bytes are about 134 KiB), so the part's options read for it and its batch of the UI stay bounded.
pub const OPTION_BYTES_A_PART: usize = 256 * 1024;
/// The most settings `find()` gives.
pub const FOUND_MAX: usize = 64;
/// The most rows `find()` is told to skip.
pub const FIND_SKIP_MAX: usize = 65_536;

/// A page's settings in the order the page lists them: its own, then its debug page's key (with a page mounted).
fn page_rows(page: &Page) -> impl Iterator<Item = &SettingRow> {
    page.settings.iter().chain(page.debug_key_shown())
}

/// A row's options' bytes, as a part counts them (each with its quotes and comma).
fn option_bytes(r: &SettingRow) -> usize {
    match &r.spec.kind {
        SettingType::Choice { options } => options.iter().map(|o| o.len() + 3).sum(),
        _ => 0,
    }
}

/// Where each part of `rows` starts: a new part after SETTINGS_A_PART rows, or before a row that would take its
/// options' bytes past OPTION_BYTES_A_PART.
#[must_use]
pub fn part_starts(rows: &[&SettingRow]) -> Vec<usize> {
    let mut starts = vec![0];
    let (mut n, mut bytes) = (0, 0);
    for (i, r) in rows.iter().enumerate() {
        let w = option_bytes(r);
        if n > 0 && (n == SETTINGS_A_PART || bytes + w > OPTION_BYTES_A_PART) {
            starts.push(i);
            n = 0;
            bytes = 0;
        }
        n += 1;
        bytes += w;
    }
    starts
}

/// `settings()`'s answer: part `part` (held to the parts there are) of the page of the mod of row `id`, or the part
/// holding setting `setting` when it names one of them.
#[must_use]
pub fn settings_part_json(snap: &TabSnapshot, id: &str, part: i64, setting: &str) -> J {
    let page = snap.rows.iter().find(|m| m.id == id).and_then(|r| r.page.as_ref());
    let rows: Vec<&SettingRow> = page.map(|p| page_rows(p).collect()).unwrap_or_default();
    let starts = part_starts(&rows);
    // (the whole id first, a setting's id may hold colons; then without a controller box's `:pad`)
    let at_setting = (!setting.is_empty())
        .then(|| {
            rows.iter().position(|r| r.spec.id == setting).or_else(|| {
                let bare = setting.strip_suffix(":pad")?;
                rows.iter().position(|r| r.spec.id == bare)
            })
        })
        .flatten()
        .map(|i| starts.iter().rposition(|&s| s <= i).unwrap_or(0));
    let last = starts.len() - 1;
    let at = at_setting.unwrap_or_else(|| usize::try_from(part.max(0)).unwrap_or(0).min(last));
    let from = starts[at];
    let to = starts.get(at + 1).copied().unwrap_or(rows.len());
    json!({
        "settings": rows[from..to].iter().map(|r| setting_json(r)).collect::<Vec<_>>(),
        "part": at, "parts": starts.len(), "from": from, "count": rows.len(),
    })
}

/// A text as a search compares it, the UI kit's `searchItems`' folding exactly: lower case, hyphens dropped, then (for
/// a text not all ASCII) its NFD with the combining accents U+0300 to U+036F dropped and ł ø đ ß æ œ made plain.
#[must_use]
pub fn folded(text: &str) -> String {
    let low = text.to_lowercase().replace('-', "");
    if low.is_ascii() {
        return low;
    }
    use super::nfd_fold::{fold, mark_rank};
    // (each character decomposed; the table's own have their U+0300..U+036F off already, marks that never stop a
    // reordering, while the text's own stay until the marks are in order: U+034F, of class 0, stops one)
    let mut chars = Vec::with_capacity(low.len());
    for c in low.chars() {
        let n = u32::from(c);
        if (0xac00..=0xd7a3).contains(&n) {
            // (a Hangul syllable: its jamo, by Unicode's formula, as NFD makes them)
            let s = n - 0xac00;
            chars.extend([0x1100 + s / 588, 0x1161 + (s % 588) / 28].into_iter().filter_map(char::from_u32));
            if s % 28 != 0 {
                chars.extend(char::from_u32(0x11a7 + s % 28));
            }
        } else if let Some(f) = fold(n) {
            chars.extend(f.chars());
        } else {
            chars.push(c);
        }
    }
    // (NFD's canonical order: each run of combining marks sorted, stably, by its class, so marks typed in either
    // order fold alike, as the kit's `normalize("NFD")` makes them)
    let rank = |c: char| mark_rank(u32::from(c));
    let mut start = 0;
    while start < chars.len() {
        if rank(chars[start]) == 0 {
            start += 1;
            continue;
        }
        let end = chars[start..].iter().position(|&c| rank(c) == 0).map_or(chars.len(), |p| start + p);
        chars[start..end].sort_by_key(|&c| rank(c));
        start = end;
    }
    let out: String = chars.into_iter().filter(|&c| !(0x300..=0x36f).contains(&u32::from(c))).collect();
    out.chars().fold(String::with_capacity(out.len()), |mut o, c| {
        match c {
            'ł' => o.push('l'),
            'ø' => o.push('o'),
            'đ' => o.push('d'),
            'ß' => o.push_str("ss"),
            'æ' => o.push_str("ae"),
            'œ' => o.push_str("oe"),
            c => o.push(c),
        }
        o
    })
}

/// An id's words beside the id itself, so either finds it (the menu's search's `words`).
fn id_words(id: &str) -> String {
    let spaced: String = id.chars().map(|c| if matches!(c, '_' | '/' | ':' | '.' | '-') { ' ' } else { c }).collect();
    format!("{id} {spaced}")
}

/// `find()`'s answer: the settings of every mod's page whose label, id or help has every word of `query` (the UI
/// kit's searchItems' rule and order: label starting with it, label, label and id, then with help), but those `skip`
/// names (`<page>:<setting>`: a row of the menu's) and, unless `system`, Longshot's own mods'; the first `most` (at most
/// FOUND_MAX) and how many more of them, each with its rank in that order (0 to 3). Searched here, so the script never
/// holds every mod's settings; only the rows given are made into objects.
#[must_use]
pub fn find_json(
    snap: &TabSnapshot,
    query: &str,
    most: i64,
    skip: &std::collections::HashSet<String>,
    system: bool,
) -> J {
    let whole = folded(query).trim().to_owned();
    let words: Vec<&str> = whole.split_whitespace().collect();
    let most = usize::try_from(most.max(0)).unwrap_or(0).min(FOUND_MAX);
    let mut ranks: [Vec<(&TabRow, &Page, &SettingRow)>; 4] = Default::default();
    let mut matched = 0usize;
    if !words.is_empty() {
        let has = |t: &str| words.iter().all(|w| t.contains(w));
        for r in snap.rows.iter().filter(|r| system || !r.system) {
            let Some(p) = &r.page else { continue };
            for s in page_rows(p) {
                let spec = &s.spec;
                // (no input on the page: a button, a binding; Longshot's own mods' debug keys are not listed)
                let own_debug = r.system && p.debug_key_shown().is_some_and(|d| std::ptr::eq(d, s));
                if matches!(spec.kind, SettingType::Button | SettingType::Binding { .. })
                    || own_debug
                    || skip.contains(&format!("{}:{}", p.id, spec.id))
                {
                    continue;
                }
                let label = folded(&spec.label);
                let named = format!("{label} {}", folded(&id_words(&spec.id)));
                let all = format!("{named} {}", folded(spec.help.as_deref().unwrap_or("")));
                if !has(&all) {
                    continue;
                }
                matched += 1;
                let rank = if label.starts_with(&whole) {
                    0
                } else if has(&label) {
                    1
                } else if has(&named) {
                    2
                } else {
                    3
                };
                // (no rank keeps more than are given: the best `most` are among them)
                if ranks[rank].len() < most {
                    ranks[rank].push((r, p, s));
                }
            }
        }
    }
    let found: Vec<J> = ranks
        .iter()
        .enumerate()
        .flat_map(|(rank, list)| list.iter().map(move |f| (rank, f)))
        .take(most)
        .map(|(rank, (r, p, s))| {
            json!({ "id": r.id, "page": p.id, "setting": s.spec.id, "label": fit(&s.spec.label, game_ui::caps::LABEL_BYTES),
                "help": fit(s.spec.help.as_deref().unwrap_or(""), game_ui::caps::HELP_BYTES), "system": r.system,
                "keybind": matches!(s.spec.kind, SettingType::Keybind), "rank": rank })
        })
        .collect();
    let more = matched - found.len();
    json!({ "found": found, "more": more })
}

fn permission_json(p: &PermissionRow) -> J {
    json!({ "name": p.name, "told": p.told, "risk": p.risk, "optional": p.optional, "granted": p.granted,
        "switchable": p.switchable, "names": p.names })
}

/// A row of the list as the mod reads it.
#[must_use]
pub fn row_json(r: &TabRow) -> J {
    let page = r.page.as_ref().map(|p| {
        json!({
            "id": p.id, "name": p.name, "version": p.version, "author": p.author, "state": p.state,
            "status": status_name(p.status), "live": p.live, "canRestart": p.can_restart,
            // (its settings are read a part at a time, `settings()`: every mod's labels and help together would be
            // past the script's heap)
            "settings": [],
            "settingCount": p.settings.len() + usize::from(p.debug_key_shown().is_some()),
            "debugKey": p.debug_key_shown().map(setting_json), "debugPage": p.debug_page,
            "settingsPage": p.settings_page.map(crate::services::ui::SettingsPage::name),
            "permissions": p.permissions.iter().map(permission_json).collect::<Vec<_>>(),
            "changes": p.changes,
        })
    });
    json!({
        "id": r.id, "detail": r.detail, "note": r.note, "listNoted": r.list_noted, "folder": r.folder, "enabled": r.enabled, "live": r.live, "system": r.system,
        "loadsLast": r.loads_last, "required": r.required, "asks": r.asks, "warning": r.warning,
        "acceptElsewhere": r.warning.ends_with(ACCEPT_ELSEWHERE), "build": r.build, "held": r.held, "dependents": r.dependents,
        "modules": r.modules, "cheatsFolder": r.cheats_folder, "page": page,
    })
}

/// A HUD place by its name: `own`, a region's, `hidden`.
#[must_use]
pub fn place_name(p: HudPlace) -> &'static str {
    if p.hidden { "hidden" } else { p.region.and_then(|r| REGION_NAMES.get(usize::from(r)).copied()).unwrap_or("own") }
}

/// The place of a name [`place_name`] gives.
#[must_use]
pub fn place_of(name: &str) -> Option<HudPlace> {
    match name {
        "own" => Some(HudPlace { region: None, hidden: false }),
        "hidden" => Some(HudPlace { region: None, hidden: true }),
        r => REGION_NAMES
            .iter()
            .position(|n| *n == r)
            .and_then(|i| u8::try_from(i).ok())
            .map(|i| HudPlace { region: Some(i), hidden: false }),
    }
}

fn cheat_json(i: usize, c: &CheatLine) -> J {
    let kind = match c.kind {
        0 => "heading",
        1 => "data",
        2 => "master",
        _ => "unsupported",
    };
    json!({ "index": i, "name": c.name, "folder": c.folder, "note": c.note, "kind": kind, "on": c.on })
}

/// The whole tab as the mod reads it.
#[must_use]
pub fn tab_json(s: &TabSnapshot, builder: bool, safe_start: u8, sandbox: &str, cheats: &[CheatLine]) -> J {
    let keybinds: Vec<J> = s
        .shared
        .keybinds
        .iter()
        .map(|k| {
            json!({ "modId": k.mod_id, "action": k.action, "label": fit(&k.label, game_ui::caps::LABEL_BYTES),
                "key": k.key, "pad": k.pad, "setting": k.setting, "clashes": k.clashes })
        })
        .collect();
    let commands: Vec<J> = s
        .shared
        .commands
        .iter()
        .map(|c| {
            let args: Vec<J> = c
                .args
                .iter()
                .map(|a| {
                    let (kind, options, min, max, step) = match &a.kind {
                        ArgKind::Toggle => ("toggle", Vec::new(), None, None, None),
                        ArgKind::Choice(o) => ("choice", o.clone(), None, None, None),
                        ArgKind::Number { min, max, step } => {
                            ("number", Vec::new(), Some(*min), Some(*max), Some(*step))
                        }
                        ArgKind::Text => ("text", Vec::new(), None, None, None),
                    };
                    json!({ "name": a.name, "label": a.label, "kind": kind, "options": options, "min": min,
                        "max": max, "step": step, "default": a.default })
                })
                .collect();
            json!({ "modId": c.mod_id, "id": c.id, "label": c.label, "help": c.help, "args": args })
        })
        .collect();
    let hud: Vec<J> = s
        .shared
        .hud
        .iter()
        .map(|h| json!({ "modId": h.mod_id, "key": h.key, "label": h.label, "place": place_name(h.place) }))
        .collect();
    let mut places = vec!["own"];
    places.extend(REGION_NAMES);
    places.push("hidden");
    let prompt = s.prompt.as_ref().map(|p| {
        let kind = match p.kind {
            PromptKind::Enable => "enable",
            PromptKind::Start => "start",
            PromptKind::Update => "update",
            PromptKind::Request => "request",
        };
        let asked: Vec<J> = p
            .asked
            .iter()
            .map(|a| json!({ "name": a.name, "told": a.told, "risk": a.risk, "names": a.names }))
            .collect();
        json!({ "serial": p.serial, "kind": kind, "modId": p.mod_id, "modName": p.mod_name, "version": p.version,
            "asked": asked })
    });
    json!({
        "mods": s.rows.iter().map(row_json).collect::<Vec<_>>(),
        "changed": s.changed, "rebuild": s.rebuild, "listBad": s.list_bad, "unsaved": s.unsaved,
        "builder": builder, "safeStart": safe_start, "sandbox": sandbox,
        "reload": { "later": s.restart_later },
        "keybinds": keybinds, "commands": commands, "hud": hud, "hudPlaces": places,
        "cheats": cheats.iter().enumerate().map(|(i, c)| cheat_json(i, c)).collect::<Vec<_>>(),
        "prompt": prompt,
    })
}

/// A mod's screen effects as the renderer runs them (`host_sys::settings_link::effects`), each
/// `{ index, point, on, playerOn, state, gpuMs, why }`; none with no renderer.
#[must_use]
pub fn effects_of(mod_id: &str) -> Vec<J> {
    effects_in(&host_sys::settings_link::effects(mod_id))
}

/// The screen effects of every page (a mod's manifest id, `None` none), in order.
fn effects_all(pages: &[Option<String>]) -> Vec<Vec<J>> {
    pages.iter().map(|p| p.as_deref().map_or_else(Vec::new, effects_of)).collect()
}

/// The effects the renderer lists, as the tab's JSON.
fn effects_in(list: &[host_sys::settings_link::LsEffectStatus]) -> Vec<J> {
    list.iter()
        .enumerate()
        .map(|(i, e)| {
            let point = match e.point {
                0 => "beforeUpscale",
                1 => "afterUpscale",
                _ => "beforeHud",
            };
            let state = match e.state {
                1 => "running",
                2 => "stopped",
                3 => "unsupported",
                _ => "waiting",
            };
            json!({ "index": i, "point": point, "on": e.on != 0, "playerOn": e.player_on != 0, "state": state,
                "gpuMs": f64::from(e.gpu_us) / 1000.0, "why": e.why() })
        })
        .collect()
}

/// The ops an open channel takes.
pub const OPS: [&str; 7] = ["tab", "settings", "options", "find", "setMods", "edit", "restartToApply"];

/// Why the tab is read-only now (`None`: it is not): a Safe start, or no host.
fn read_only_why(host: Option<&Arc<dyn ModsTabHost>>) -> Option<&'static str> {
    match host {
        None => Some(CLOSED_WHY),
        Some(h) if h.safe_start() != 0 => Some(SAFE_START_WHY),
        Some(_) => None,
    }
}

/// A field of an edit's arguments.
fn field<'a>(a: &'a J, name: &str, op: &str) -> ApiResult<&'a J> {
    a.get(name).ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op} needs its {name}.")))
}

fn text_field(a: &J, name: &str, op: &str) -> ApiResult<String> {
    field(a, name, op)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op}'s {name} is a text.")))
}

fn bool_field(a: &J, name: &str, op: &str) -> ApiResult<bool> {
    field(a, name, op)?
        .as_bool()
        .ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op}'s {name} is true or false.")))
}

/// A command's arguments as an edit gives them: an object, or none (`null`, left out: each its default). A JSON
/// object's text is read as that object; text that is not one, or a value of another kind, is refused, never run
/// as if no argument was given.
fn command_args(v: Option<&J>) -> ApiResult<J> {
    let bad = |why: String| ApiError::mods_host("bad_edit", format!("The edit command's args {why}."));
    let v = match v {
        None | Some(J::Null) => return Ok(J::Null),
        Some(J::String(text)) => {
            serde_json::from_str(text).map_err(|e| bad(format!("are text that is not JSON ({e})")))?
        }
        Some(v) => v.clone(),
    };
    if v.is_object() || v.is_null() { Ok(v) } else { Err(bad("are an object of its arguments, or null".into())) }
}

/// An edit of `op` with its arguments, checked against the snapshot: the loader's [`Edit`] (`None` for the tab's
/// own: a cheat's switch, which the caller makes).
fn edit_of(snap: &TabSnapshot, op: &str, a: &J) -> ApiResult<Option<Edit>> {
    let known = |id: &str| {
        if snap.rows.iter().any(|r| r.id == id) {
            Ok(id.to_owned())
        } else {
            Err(ApiError::mods_host("unknown_mod", format!("No mod \"{id}\" is in the list.")))
        }
    };
    Ok(Some(match op {
        "move" => Edit::Move { id: known(&text_field(a, "id", op)?)?, up: bool_field(a, "up", op)? },
        "moveTo" => Edit::MoveTo { id: known(&text_field(a, "id", op)?)?, to: known(&text_field(a, "to", op)?)? },
        "accept" => Edit::Accept { id: known(&text_field(a, "id", op)?)? },
        "restart" => Edit::Restart { id: known(&text_field(a, "id", op)?)? },
        "setting" => {
            let id = known(&text_field(a, "id", op)?)?;
            let key = text_field(a, "key", op)?;
            let v = field(a, "value", op)?;
            Edit::Setting { id, key, json: (!v.is_null()).then(|| v.to_string()) }
        }
        "permission" => Edit::Permission {
            id: known(&text_field(a, "id", op)?)?,
            name: text_field(a, "name", op)?,
            on: bool_field(a, "on", op)?,
        },
        "command" => {
            let id = text_field(a, "id", op)?;
            let command = text_field(a, "command", op)?;
            Edit::Command { id, command, args: command_args(a.get("args"))? }
        }
        "hud" => {
            let place = text_field(a, "place", op)?;
            let place = place_of(&place)
                .ok_or_else(|| ApiError::mods_host("bad_edit", format!("\"{place}\" is no HUD place.")))?;
            Edit::Hud { id: text_field(a, "id", op)?, key: text_field(a, "key", op)?, place }
        }
        "answer" => {
            let serial = field(a, "serial", op)?
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| ApiError::mods_host("bad_edit", "The prompt's serial is a whole number."))?;
            Edit::Answer { serial, allow: bool_field(a, "allow", op)? }
        }
        "cheat" | "effect" | "debug" => return Ok(None),
        other => {
            let shown: String = other.chars().take(40).collect();
            return Err(ApiError::mods_host("bad_edit", format!("\"{shown}\" is no edit of the Mods tab.")));
        }
    }))
}

impl Services {
    pub(super) fn mods_tab_host(&self) -> Option<Arc<dyn ModsTabHost>> {
        self.hosts.borrow().mods_tab.clone()
    }

    /// The host when the tab can be changed now, else the `read_only` (or `closed`) rejection.
    fn mods_tab_writable(&self) -> Result<Arc<dyn ModsTabHost>, ApiError> {
        let host = self.mods_tab_host();
        match (read_only_why(host.as_ref()), host) {
            (None, Some(h)) => Ok(h),
            (_, None) => Err(ApiError::mods_host("closed", CLOSED_WHY)),
            (Some(why), Some(_)) => Err(ApiError::mods_host("read_only", why)),
        }
    }

    /// Whether a holder of `mods.host` may show its tab.
    fn mods_tab_shown(&self) -> bool {
        self.held_by_any_p(Permission::ModsHost)
    }

    /// `tab()`'s answer: the memo's when nothing it was made from changed, else made again (and remembered).
    fn mods_tab_json(&self) -> ApiResult<Json> {
        let Some(h) = self.mods_tab_host() else {
            return Json::from_value(&tab_json(&TabSnapshot::default(), false, 0, "", &[]));
        };
        let snap = h.snapshot(host_sys::settings_link::menu_open());
        let (builder, safe_start, cheats) = (h.builder(), h.safe_start(), h.cheats());
        let mut sv = self.mods_host.borrow_mut();
        let memo = sv.tab.take().filter(|m| {
            (Arc::ptr_eq(&m.snap, &snap) || *m.snap == *snap)
                && m.builder == builder
                && m.safe_start == safe_start
                && m.cheats == cheats
        });
        let (base, pages) = match memo {
            Some(m) => {
                // (each page's screen effects: the renderer's, by the mod's manifest id; they change as it runs)
                let effects = effects_all(&m.pages);
                if effects == m.effects {
                    let out = m.out.clone();
                    sv.tab = Some(m);
                    return Ok(out);
                }
                (m.base, m.pages)
            }
            None => {
                let base = tab_json(&snap, builder, safe_start, &h.sandbox(), &cheats);
                let pages = base.get("mods").and_then(J::as_array).map_or_else(Vec::new, |mods| {
                    mods.iter()
                        .map(|m| m.get("page").and_then(|p| p.get("id")).and_then(J::as_str).map(str::to_owned))
                        .collect()
                });
                (base, pages)
            }
        };
        let effects = effects_all(&pages);
        let mut t = base.clone();
        if let Some(mods) = t.get_mut("mods").and_then(J::as_array_mut) {
            for (m, e) in mods.iter_mut().zip(&effects) {
                if let Some(page) = m.get_mut("page").and_then(J::as_object_mut) {
                    page.insert("effects".into(), J::Array(e.clone()));
                }
            }
        }
        // (kept as its tree, the large answer's path (`Json::tree`): every mod's settings and their options together
        // may be far past a value's VALUE_BYTES, and the script reads the tree as it is)
        let out = Json::tree(t)?;
        sv.tab = Some(TabMemo { snap, builder, safe_start, cheats, base, pages, effects, out: out.clone() });
        Ok(out)
    }

    /// `modsHost.profileChanged` and `stateChanged` (the acquire phase, after the game's moments), when a mod holds
    /// `mods.host`: the snapshot moved on, its channel, the start's order or switches, the code waiting for a build.
    pub(crate) fn mods_host_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        if !self.held_by_any_p(Permission::ModsHost) {
            return;
        }
        let Some(host) = self.mods_tab_host() else { return };
        // (the tab is read while it is shown: the Insert menu open, a holder's root in the menu's slot for it not left
        // out of the drawing, as the old drawing read it while its tab was drawn. Else nothing is built a frame and nothing fires but a
        // channel's change: the Mods tab's data is built when it is first shown, not when the menu opens on another
        // tab, nor at every frame of a menu showing another)
        let open = host_sys::settings_link::menu_open() && self.mods_tab_shown();
        let channel_now = read_only_why(Some(&host)).is_none();
        if !open && self.mods_host.get_mut().channel == Some(channel_now) {
            return;
        }
        let snap = host.snapshot(open);
        let channel = channel_now;
        let st = self.mods_host.get_mut();
        // (moved: its content, not only a new snapshot: the loader builds one at every frame the tab is read, and a
        // stateChanged a frame had the tab read and drawn again at every frame, 2 ms of its script each)
        let moved =
            st.seen.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &snap) && **s != *snap) || st.channel != Some(channel);
        let code = snap.rebuild != st.rebuild;
        let profile = st.seen.is_some() && (snap.changed != st.changed || code);
        st.changed = snap.changed;
        st.rebuild.clone_from(&snap.rebuild);
        st.seen = Some(snap);
        st.channel = Some(channel);
        // (the tab's answer made here, outside the scripts' CPU budget, while the tab is shown or before its first
        // read: the Mods tab's script asks for it as it draws, and made there its first answer (every mod's rows,
        // settings and pages, into fresh memory) cost the script up to 5.6 ms of its 5 ms a frame at boot)
        if open || self.mods_host.get_mut().tab.is_none() {
            let _ = self.mods_tab_json();
        }
        if profile && let Some(n) = super::event_number("modsHost.profileChanged") {
            scripts.fire(main, self, n, &ModsHostProfileChanged { code_changed: code }.to_value(), None);
        }
        if moved && let Some(n) = super::event_number("modsHost.stateChanged") {
            scripts.fire(main, self, n, &ModsHostStateChanged { channel }.to_value(), None);
        }
    }
}

impl ModsHostApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        let host = self.mods_tab_host();
        let why = read_only_why(host.as_ref());
        let ops: &[&str] = match (&host, why) {
            (None, _) => &[],
            (Some(_), Some(_)) => &["tab", "settings", "options", "find", "restartToApply"],
            (Some(_), None) => &OPS,
        };
        Json::from_value(&json!({ "channel": why.is_none(), "why": why, "ops": ops }))
    }

    fn tab(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        self.mods_tab_json()
    }

    fn settings(&self, _cx: &mut CallCx<'_>, id: &str, part: i64, setting: &str) -> ApiResult<Json> {
        let snap = self.mods_tab_host().map(|h| h.snapshot(host_sys::settings_link::menu_open()));
        Json::tree(snap.map_or_else(
            || settings_part_json(&TabSnapshot::default(), id, part, setting),
            |s| settings_part_json(&s, id, part, setting),
        ))
    }

    fn find(&self, _cx: &mut CallCx<'_>, query: &str, most: i64, skip: &Json, system: bool) -> ApiResult<Json> {
        let skip: std::collections::HashSet<String> = match skip.to_value()? {
            J::Array(a) if a.len() <= FIND_SKIP_MAX => {
                a.into_iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
            }
            J::Null => std::collections::HashSet::new(),
            _ => {
                return Err(ApiError::argument(format!(
                    "skip: a list of \"<page>:<setting>\", at most {FIND_SKIP_MAX}"
                )));
            }
        };
        let Some(snap) = self.mods_tab_host().map(|h| h.snapshot(host_sys::settings_link::menu_open())) else {
            return Json::tree(find_json(&TabSnapshot::default(), query, most, &skip, system));
        };
        Json::tree(find_json(&snap, query, most, &skip, system))
    }

    fn options(&self, _cx: &mut CallCx<'_>, id: &str, setting: &str) -> ApiResult<Json> {
        let options = self
            .mods_tab_host()
            .map(|h| h.snapshot(host_sys::settings_link::menu_open()))
            .and_then(|snap| choice_options(&snap, id, setting))
            .unwrap_or_default();
        Json::tree(J::Array(options.into_iter().map(J::String).collect()))
    }

    fn startup_failed(&self, _cx: &mut CallCx<'_>) -> ApiResult<Option<i64>> {
        // (the count alone: tab() writes every mod's page, which a long list takes past what a value holds)
        Ok(self.mods_tab_host().and_then(|h| h.snapshot(false).startup_failed).map(i64::from))
    }

    fn set_mods(&self, _cx: &mut CallCx<'_>, mods: &Json, promise: Promise) -> ApiResult<()> {
        let list = match mods.to_value()? {
            J::Array(a) if a.len() <= SET_MODS_MAX => a,
            _ => return Err(ApiError::argument(format!("mods: a list of {{ id, on }}, at most {SET_MODS_MAX}"))),
        };
        let host = match self.mods_tab_writable() {
            Ok(h) => h,
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        };
        let snap = host.snapshot(false);
        let mut edits = Vec::with_capacity(list.len());
        for m in &list {
            let id = text_field(m, "id", "setMods");
            let on = bool_field(m, "on", "setMods");
            let (id, on) = match (id, on) {
                (Ok(id), Ok(on)) => (id, on),
                (Err(e), _) | (_, Err(e)) => return Err(ApiError::argument(e.message)),
            };
            let Some(r) = snap.rows.iter().find(|r| r.id == id) else {
                promise.reject(ApiError::mods_host("unknown_mod", format!("No mod \"{id}\" is in the list.")));
                return Ok(());
            };
            if !on && r.required {
                promise.reject(ApiError::mods_host("refused", format!("{id} cannot be turned off.")));
                return Ok(());
            }
            edits.push(Edit::Switch { id, on });
        }
        for e in edits {
            host.edit(e);
        }
        promise.resolve(Value::Bool(true));
        Ok(())
    }

    fn edit(&self, _cx: &mut CallCx<'_>, op: &str, args: &Json, promise: Promise) -> ApiResult<()> {
        let a = args.to_value()?;
        let host = match self.mods_tab_writable() {
            Ok(h) => h,
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        };
        let snap = host.snapshot(false);
        match edit_of(&snap, op, &a) {
            Ok(Some(e)) => host.edit(e),
            Ok(None) if op == "effect" => {
                // (a mod's screen effect's player switch: the renderer's, by its index among the mod's)
                let id = text_field(&a, "id", op);
                let index = field(&a, "index", op).ok().and_then(J::as_u64).and_then(|i| i32::try_from(i).ok());
                let on = bool_field(&a, "on", op);
                let set = match (id, index, on) {
                    (Ok(id), Some(index), Ok(on)) => Some(
                        host_sys::settings_link::action(host_sys::settings_link::Action::Effect {
                            mod_id: id.as_str(),
                            index,
                            on,
                        }) == 1,
                    ),
                    _ => None,
                };
                if set != Some(true) {
                    promise.reject(ApiError::mods_host("bad_edit", "The edit effect names a mod's effect and on."));
                    return Ok(());
                }
            }
            Ok(None) if op == "debug" => {
                // (the Mods tab's Open debug page: the renderer closes the menu and hosts the page in play)
                let opened = text_field(&a, "id", op)
                    .ok()
                    .filter(|id| self.ui_has_debug(&crate::call::ModId::new(id.as_str())))
                    .is_some_and(|id| {
                        host_sys::settings_link::action(host_sys::settings_link::Action::Debug(id.as_str())) == 1
                    });
                if !opened {
                    promise.reject(ApiError::mods_host("refused", "No debug page of that mod can be opened now."));
                    return Ok(());
                }
            }
            Ok(None) => {
                let index = field(&a, "index", op).ok().and_then(J::as_u64).and_then(|i| usize::try_from(i).ok());
                let on = bool_field(&a, "on", op);
                match (index, on) {
                    (Some(i), Ok(on)) if host.cheats().get(i).is_some_and(|c| c.kind == 1) => host.cheat_set(i, on),
                    _ => {
                        promise.reject(ApiError::mods_host("bad_edit", "The edit cheat names a data cheat and on."));
                        return Ok(());
                    }
                }
            }
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        }
        promise.resolve(Value::Bool(true));
        Ok(())
    }

    fn restart_to_apply(&self, _cx: &mut CallCx<'_>, promise: Promise) -> ApiResult<()> {
        // (always posted: a Safe start's tab restarts too, to have the mods again)
        match self.mods_tab_host() {
            Some(h) => {
                h.restart();
                promise.resolve(Value::Bool(true));
            }
            None => promise.reject(ApiError::mods_host("closed", CLOSED_WHY)),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pages_effects_are_read_each_by_its_mod() {
        use host_sys::settings_link::{LsEffectStatus, fake_set_effects};
        host_sys::fake::reset();
        let fx = |point: u8, on: u8, state: u8, gpu_us: u32, why: &str| {
            let mut e = LsEffectStatus { point, on, player_on: 1, state, gpu_us, ..LsEffectStatus::default() };
            e.why[..why.len()].copy_from_slice(why.as_bytes());
            e
        };
        fake_set_effects(vec![
            ("a".into(), fx(0, 1, 1, 1500, "")),
            ("b".into(), fx(2, 0, 3, 0, "no compute")),
            ("b".into(), fx(1, 1, 2, 0, "faulted")),
        ]);
        let pages = [Some("a".to_owned()), None, Some("missing".to_owned()), Some("b".to_owned())];
        let got = effects_all(&pages);
        assert_eq!(got.len(), 4, "one list a page, in order");
        assert_eq!(
            got[0],
            vec![json!({ "index": 0, "point": "beforeUpscale", "on": true, "playerOn": true,
            "state": "running", "gpuMs": 1.5, "why": "" })]
        );
        assert!(got[1].is_empty() && got[2].is_empty(), "no page, and a mod the renderer has no effect of");
        assert_eq!(got[3].len(), 2);
        assert_eq!(got[3][0]["state"], "unsupported");
        assert_eq!(got[3][1]["why"], "faulted");
        assert!(effects_all(&[None, None]).iter().all(Vec::is_empty), "no read with no page");
        fake_set_effects(Vec::new());
    }

    fn row(v: serde_json::Value) -> SettingRow {
        let spec = crate::manifest::setting::read(&v, true).expect("a setting");
        SettingRow {
            spec,
            value: "null".into(),
            is_default: true,
            editable: true,
            hint: String::new(),
            preset_changed: false,
            locked: String::new(),
        }
    }

    #[test]
    fn a_pages_settings_are_cut_into_parts_by_rows_and_options_bytes() {
        let toggles: Vec<SettingRow> =
            (0..100).map(|i| row(json!({"id": format!("s{i}"), "type": "toggle", "label": "S"}))).collect();
        let refs: Vec<&SettingRow> = toggles.iter().collect();
        assert_eq!(part_starts(&refs), [0, SETTINGS_A_PART, 2 * SETTINGS_A_PART]);
        assert_eq!(part_starts(&[]), [0], "one part, empty");
        let big = |id: &str| {
            let options: Vec<String> = (0..1024).map(|i| format!("{i:0>128}")).collect();
            row(json!({"id": id, "type": "choice", "label": "C", "options": options}))
        };
        let (a, b, c) = (big("a"), big("b"), big("c"));
        assert_eq!(part_starts(&[&a, &b, &c]), [0, 1, 2], "a choice of 1,024 options of 128 bytes is a part");
    }

    /// #4300 F1: a setting's label and help as its mod's strings translate them, past what the UI takes, are answered
    /// cut, so a page's translations never reach the tab's script whole (48 rows of them could fill its heap).
    #[test]
    fn a_settings_translated_label_and_help_are_answered_cut() {
        let mut r = row(json!({"id": "t", "type": "toggle", "label": "T"}));
        (r.spec.label, r.spec.help) = ("é".repeat(1 << 20), Some("word ".repeat(1 << 20)));
        let j = setting_json(&r);
        let (label, help) = (j["label"].as_str().unwrap_or(""), j["help"].as_str().unwrap_or(""));
        assert!(label.len() <= game_ui::caps::LABEL_BYTES && label.ends_with('…'), "the label: {} bytes", label.len());
        assert!(help.len() <= game_ui::caps::HELP_BYTES && help.ends_with("word…"), "the help: {} bytes", help.len());
        // (a keybind setting's, as the tab's bindings give it)
        let mut snap = TabSnapshot::default();
        snap.shared.keybinds.push(crate::services::shared::KeyBinding {
            mod_id: "local/keys".into(),
            action: "go".into(),
            label: "é".repeat(1 << 20),
            key: Some("F6".into()),
            pad: None,
            setting: true,
            clashes: Vec::new(),
        });
        let j = tab_json(&snap, false, 0, "", &[]);
        let label = j["keybinds"][0]["label"].as_str().unwrap_or("");
        assert!(
            label.len() <= game_ui::caps::LABEL_BYTES && label.ends_with('…'),
            "the keybind: {} bytes",
            label.len()
        );
    }

    #[test]
    fn a_search_folds_as_the_kit_does() {
        assert_eq!(folded("Anti-Aliasing Élan Łódź ß"), "antialiasing elan lodz ss");
        assert_eq!(folded("e\u{301}"), "e", "a combining accent off");
        // (the kit's NFD, beyond Latin: what `"Chế độ".toLowerCase().normalize("NFD")` less U+0300..U+036F gives)
        assert_eq!(folded("Chế độ"), "che do", "Vietnamese: the kit finds `che do` in it");
        assert_eq!(folded(&folded("CHE DO")), folded("che do"));
        assert_eq!(
            folded("Tiếng Việt: Đường phố Hà Nội"),
            "tieng viet: duong pho ha noi",
            "Vietnamese, two marks a letter"
        );
        assert_eq!(folded("Ê\u{301}"), "e", "a decomposed capital with its accent");
        assert_eq!(folded("\u{105c9}"), "\u{105d2}", "a Unicode 16 letter, as the game's QuickJS-ng decomposes it");
        assert_eq!(
            folded("\u{16d68}"),
            "\u{16d67}\u{16d67}",
            "a Unicode 17 letter, as the game's QuickJS-ng decomposes it"
        );
        // (marks in either order fold alike: NFD sorts a run of marks by class, as the kit's normalize does)
        assert_eq!(folded("a\u{323}\u{302}"), "a", "ậ, its marks one way");
        assert_eq!(folded("a\u{302}\u{323}"), "a", "ậ, its marks the other way");
        assert_eq!(folded("\u{5d0}\u{591}\u{5b0}"), "\u{5d0}\u{5b0}\u{591}", "kept marks, class 220 typed first");
        assert_eq!(folded("\u{5d0}\u{5b0}\u{591}"), "\u{5d0}\u{5b0}\u{591}", "kept marks, class 10 typed first");
        assert_eq!(folded("ậ\u{591}\u{5b0}"), "a\u{5b0}\u{591}", "kept marks after a decomposed letter");
        assert_eq!(
            folded("\u{5d0}\u{591}\u{34f}\u{5b0}"),
            "\u{5d0}\u{591}\u{5b0}",
            "U+034F stops the reordering, then goes"
        );
        assert_eq!(folded("Άλφα ΏΡΑ"), "αλφα ωρα", "Greek");
        assert_eq!(folded("Ёлка й"), "елка и", "Cyrillic");
        assert_eq!(folded("한"), "\u{1112}\u{1161}\u{11ab}", "a Hangul syllable as its jamo");
        assert_eq!(folded("ﬁ"), "ﬁ", "a compatibility ligature kept (NFD, not NFKD)");
    }

    #[test]
    fn a_hud_place_round_trips_by_its_name() {
        for name in ["own", "hidden", "top-left", "bottom-right"] {
            assert_eq!(place_name(place_of(name).expect("a place")), name);
        }
        assert!(place_of("middle").is_none());
    }

    #[test]
    fn an_edit_is_checked_against_the_list() {
        let snap = TabSnapshot {
            rows: vec![TabRow {
                id: "local/a".into(),
                detail: String::new(),
                note: String::new(),
                list_noted: false,
                folder: "a".into(),
                enabled: true,
                live: true,
                system: false,
                loads_last: false,
                required: false,
                asks: false,
                warning: String::new(),
                build: false,
                held: false,
                dependents: Vec::new(),
                page: None,
                modules: String::new(),
                cheats_folder: String::new(),
            }],
            ..TabSnapshot::default()
        };
        let e = edit_of(&snap, "move", &json!({ "id": "local/a", "up": true })).expect("ok");
        assert_eq!(e, Some(Edit::Move { id: "local/a".into(), up: true }));
        let e = edit_of(&snap, "moveTo", &json!({ "id": "local/a", "to": "local/a" })).expect("ok");
        assert_eq!(e, Some(Edit::MoveTo { id: "local/a".into(), to: "local/a".into() }));
        let e = edit_of(&snap, "moveTo", &json!({ "id": "local/a", "to": "local/b" })).expect_err("unknown");
        assert_eq!(e.fields[0].as_deref(), Some("unknown_mod"));
        let e = edit_of(&snap, "accept", &json!({ "id": "local/b" })).expect_err("unknown");
        assert_eq!(e.fields[0].as_deref(), Some("unknown_mod"));
        let e = edit_of(&snap, "fly", &json!({})).expect_err("no such op");
        assert_eq!(e.fields[0].as_deref(), Some("bad_edit"));
        let command = |args: J| edit_of(&snap, "command", &json!({ "id": "local/a", "command": "c", "args": args }));
        let ran = |args: J| Some(Edit::Command { id: "local/a".into(), command: "c".into(), args });
        assert_eq!(command(json!({ "n": 2 })).expect("ok"), ran(json!({ "n": 2 })), "an object as it is");
        assert_eq!(command(json!("{\"n\":2}")).expect("ok"), ran(json!({ "n": 2 })), "an object's text read");
        assert_eq!(command(J::Null).expect("ok"), ran(J::Null), "null: each its default");
        for bad in [json!("{n:2"), json!("[1]"), json!(3), json!([1])] {
            let e = command(bad.clone()).expect_err("refused");
            assert!(e.to_string().contains("args"), "{bad}: {e}");
        }
        let e = edit_of(&snap, "setting", &json!({ "id": "local/a", "key": "k", "value": null })).expect("ok");
        assert_eq!(e, Some(Edit::Setting { id: "local/a".into(), key: "k".into(), json: None }));
        assert!(edit_of(&snap, "reloadMap", &json!({})).is_err(), "no edit any more");
    }

    #[test]
    fn a_safe_start_is_read_only_and_says_so() {
        assert_eq!(read_only_why(None), Some(CLOSED_WHY));
    }
}
