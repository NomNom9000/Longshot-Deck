//! The fake game's Insert menu, for the tests of the system mods that draw it (`game/mods/menu`, `game/mods/mods-tab`):
//! the settings a test declares (a native mod's of their own, [`TEST_MOD`], in the settings service that
//! `longshot/settings-host` reads), and a Mods tab a test gives (the host part `ModsTabHost`, under
//! `longshot/mods-host`), with what the mod asked of each.

use std::sync::{Arc, Mutex, PoisonError};

use api::loader::{Edit, Page, PageStatus, TabRow, TabSnapshot};
use api::perms::PermissionRow;
use api::services::Services;
use api::services::host::{CheatLine, ModsTabHost};
use api::services::ui::SettingsPage;
use api::settings::SettingValue;
use game_sites::MainThread;
use serde_json::{Value as J, json};

/// The mod whose settings a test's declarations are.
pub const TEST_MOD: &str = "system/menu-test";

fn text(v: &J, k: &str) -> String {
    v.get(k).and_then(J::as_str).unwrap_or_default().to_owned()
}

/// A text a test gives: a string, or `{ key, vars }` (its key: the declarations' texts are literals).
fn said(v: &J, k: &str) -> String {
    match v.get(k) {
        Some(J::String(s)) => s.clone(),
        Some(J::Object(o)) => o.get("key").and_then(J::as_str).unwrap_or_default().to_owned(),
        _ => String::new(),
    }
}

fn int(v: &J, k: &str, otherwise: i32) -> i32 {
    v.get(k).and_then(J::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or(otherwise)
}

/// A test's declaration (`{ page, section?, after?, before?, order?, kind, key, label, help?, lo?, hi?, step?, default?,
/// choices?, verb?, confirm? }`) as a setting of `mod.toml`'s: a toggle, a choice of its choices (else one a value from
/// 0 to `hi`, 3 unless given), a slider, a button, a text, a keybind (`default` its key's name), a binding.
fn setting_of(d: &J) -> Result<J, String> {
    let key = text(d, "key");
    let kind = text(d, "kind");
    let mut x = json!({ "id": key, "label": said(d, "label"), "store": "run",
        "place": { "tab": text(d, "page"), "section": text(d, "section") } });
    if x["place"]["section"] == "" {
        x["place"].as_object_mut().map(|o| o.remove("section"));
    }
    // (where in it, as a system mod's place says: after or before a row, its order there)
    for k in ["after", "before"] {
        if let Some(v) = d.get(k).and_then(J::as_str) {
            x["place"][k] = json!(v);
        }
    }
    if let Some(v) = d.get("order").and_then(J::as_i64).filter(|&v| v != 0) {
        x["place"]["order"] = json!(v);
    }
    let help = said(d, "help");
    if !help.is_empty() {
        x["help"] = json!(help);
    }
    let group = said(d, "group");
    if !group.is_empty() {
        x["group"] = json!(group);
    }
    match kind.as_str() {
        "toggle" => {
            x["type"] = json!("toggle");
            x["default"] = json!(int(d, "default", 0) != 0);
        }
        "choice" => {
            let first = int(d, "lo", 0);
            let given: Vec<String> = d
                .get("choices")
                .and_then(J::as_array)
                .map(|c| c.iter().map(|v| said(&json!({ "t": v }), "t")).collect())
                .unwrap_or_default();
            let options = if given.is_empty() {
                (first..=int(d, "hi", first + 3).max(first)).map(|v| v.to_string()).collect()
            } else {
                given
            };
            x["type"] = json!("choice");
            if first != 0 {
                x["first"] = json!(first);
            }
            // (their hints, when the test gives one for each)
            let hints = d.get("choiceHints").and_then(J::as_array).filter(|h| h.len() == options.len());
            if let Some(h) = hints {
                x["hints"] = json!(h.iter().map(|v| said(&json!({ "t": v }), "t")).collect::<Vec<_>>());
            }
            x["options"] = json!(options);
            x["default"] = json!(int(d, "default", first) - first);
        }
        "slider" => {
            x["type"] = json!("slider");
            x["min"] = json!(int(d, "lo", 0));
            x["max"] = json!(int(d, "hi", 3));
            x["step"] = json!(int(d, "step", 1).max(1));
            // (a slider's default is one of its values: its lowest when the test names none)
            x["default"] = json!(int(d, "default", int(d, "lo", 0)));
            if let Some(u) = d.get("unit").and_then(J::as_str) {
                x["unit"] = json!(u);
            }
            if let Some(t) = d.get("defaultText").and_then(J::as_str) {
                x["defaultText"] = json!(t);
            }
        }
        "button" => x["type"] = json!("button"),
        "text" => x["type"] = json!("text"),
        "keybind" => {
            // (a key the engine reads, kept in the options file: the Compact menu key's)
            x["type"] = json!("keybind");
            x["store"] = json!("options");
            if let Some(k) = d.get("default").and_then(J::as_str) {
                x["default"] = json!(k);
            }
        }
        "binding" => {
            x["type"] = json!("binding");
            x["pad"] = json!(true);
            x["toggle"] = json!(true);
            x["store"] = json!("options");
        }
        other => {
            return Err(format!(
                "declare: {key}: no kind {other:?} (toggle, choice, slider, button, text, keybind, binding)"
            ));
        }
    }
    if d.get("hidden").and_then(J::as_bool) == Some(true) {
        x["hidden"] = json!(true);
        x.as_object_mut().map(|o| o.remove("place"));
    }
    for k in ["verb", "confirm", "picks"] {
        let t = said(d, k);
        if !t.is_empty() {
            x[k] = json!(t);
        }
    }
    if let Some(v) = d.get("headings") {
        x["headings"] = v.clone();
    }
    // (a list this PC's capabilities continue its choices with, and how it is written: as the area mods' own)
    for k in ["choicesFrom", "codec"] {
        if let Some(v) = d.get(k).and_then(J::as_str) {
            x[k] = json!(v);
        }
    }
    // (the row's sentences and views as data, as the area mods declare them: settings-declarations.md)
    for k in DATA_FIELDS {
        // UI declarations include an empty list when all choices are available.
        // The manifest represents that by omitting the field.
        if k == "notPickable" && d.get(k).and_then(J::as_array).is_some_and(Vec::is_empty) {
            continue;
        }
        if let Some(v) = d.get(k) {
            x[k] = v.clone();
        }
    }
    // (a codec is how a line of the options file is written: such a setting is kept there, as the area mods' are)
    if x.get("codec").is_some() {
        x["store"] = json!("options");
    }
    Ok(x)
}

/// The fields of a row's data (`hintWhen` and the like) a declaration carries as the area mods' do.
const DATA_FIELDS: [&str; 11] = [
    "hintWhen",
    "textWhen",
    "noteWhen",
    "lockedWhen",
    "hideWhen",
    "valueFrom",
    "restartWhen",
    "restartLabel",
    "notPickable",
    "shownOrder",
    "presets",
];

/// `game.menu.declare(decls)`: the test's settings from now on, each at its default (a native mod's, [`TEST_MOD`]); a
/// row an area mod beside the tested one declares takes its data (`hintWhen` and the like) unless the test gives some.
pub fn declare(services: &Services, root: &std::path::Path, a: &J) -> Result<J, String> {
    bump();
    let list = a.as_array().ok_or("declare(decls): a list of declarations")?;
    // (a row the area mods declare says what the game's does: its data (hintWhen, lockedWhen, hideWhen...) is theirs
    // unless the test gives its own)
    let system = system_settings(root, false).unwrap_or(J::Null);
    let data_of = |key: &str| system.as_array().and_then(|l| l.iter().find(|s| text(s, "key") == key)).cloned();
    let mut decls = Vec::with_capacity(list.len());
    for d in list {
        // (the menu's own: its tabs, pages, headings, links, lines and questions are its layout's, never settings)
        if matches!(text(d, "kind").as_str(), "tab" | "page" | "heading" | "link" | "line" | "question") {
            continue;
        }
        let mut d = d.clone();
        if DATA_FIELDS.iter().all(|k| d.get(k).is_none())
            && let Some(sys) = data_of(&text(&d, "key"))
        {
            for k in DATA_FIELDS {
                if let Some(v) = sys.get(k) {
                    d[k] = v.clone();
                }
            }
        }
        let spec = api::manifest::setting::read(&setting_of(&d)?, true).map_err(|e| format!("declare: {e}"))?;
        decls.push(api::settings::decl::decl_of(&spec));
    }
    let mut settings = services.settings.borrow_mut();
    settings.declare_native(TEST_MOD, api::manifest::Version::new(1, 0, 0), &decls);
    settings.publish_menu(&services.storage.borrow());
    Ok(J::Null)
}

/// `game.menu.systemSettings()`: every Insert menu row the system mods beside the tested one declare (the folders of
/// `game/mods`, read as the game reads its system mods), in the declarations' shape `declare` takes, each with its
/// mod's id, its place (`page`, `section`, `after`, `before`, `order`) and its conditions (`needs`, `shownIf`,
/// `choiceNeeds`): the rows the menu lays out in the game. `unplaced`: the settings with no place instead (a row of
/// their mod's own page alone), each `{ mod, key, kind }`. A hidden setting is in neither.
pub fn system_settings(root: &std::path::Path, unplaced: bool) -> Result<J, String> {
    let what = if unplaced { "menu.unplacedSettings" } else { "menu.systemSettings" };
    let mods = root.parent().ok_or_else(|| format!("{what}: the tested mod has no folder around it"))?;
    let mut dirs: Vec<_> = std::fs::read_dir(mods)
        .map_err(|e| format!("{}: {e}", mods.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut out = Vec::new();
    for dir in dirs {
        let Some(file) = api::manifest::file::read(&dir, usize::MAX).map_err(|e| e.to_string())? else { continue };
        let m: J = serde_json::from_slice(&file.json().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let id = text(&m, "id");
        if !id.starts_with("system/") {
            continue;
        }
        for s in m.get("settings").and_then(J::as_array).into_iter().flatten() {
            // (options given as tables, as the lists the game reads them as)
            let s = &api::manifest::setting::flat_options(s)?;
            // (a hidden setting is no row anywhere, placed or not: the game never hands it to the menu)
            if s.get("hidden").and_then(J::as_bool) == Some(true) {
                continue;
            }
            let Some(place) = s.get("place") else {
                if unplaced {
                    out.push(json!({ "mod": id, "key": text(s, "id"), "kind": text(s, "type") }));
                }
                continue;
            };
            if unplaced {
                continue;
            }
            let mut d = json!({ "mod": id, "key": text(s, "id"), "kind": text(s, "type"), "label": text(s, "label"),
                "page": text(place, "tab"), "section": text(place, "section"),
                "after": place.get("after").cloned().unwrap_or(J::Null),
                "before": place.get("before").cloned().unwrap_or(J::Null),
                "order": place.get("order").and_then(J::as_i64).unwrap_or(0) });
            for (from, to) in [
                ("help", "help"),
                ("options", "choices"),
                ("hints", "choiceHints"),
                ("needs", "needs"),
                ("shownIf", "shownIf"),
                ("choiceNeeds", "choiceNeeds"),
                ("choicesFrom", "choicesFrom"),
                ("verb", "verb"),
                ("confirm", "confirm"),
                ("picks", "picks"),
                ("headings", "headings"),
            ] {
                if let Some(v) = s.get(from) {
                    d[to] = v.clone();
                }
            }
            // (a slider with named values (`presets`) has the range they are values of)
            if s.get("presets").is_some() {
                for (from, to) in
                    [("min", "lo"), ("max", "hi"), ("step", "step"), ("default", "default"), ("unit", "unit")]
                {
                    if let Some(v) = s.get(from) {
                        d[to] = v.clone();
                    }
                }
            }
            for k in DATA_FIELDS {
                if let Some(v) = s.get(k) {
                    d[k] = v.clone();
                }
            }
            out.push(d);
        }
    }
    Ok(J::Array(out))
}

/// `game.menu.settingsTable()`: the lines of the settings page's table (`docs/user/graphics-and-controls.md`'s
/// "| Tab | Option | Choices | Default |", which the website publishes), each its cells, for the menu mod's test that
/// holds the table to the layout. The checkout's page, beside the tested mod's `game/mods`.
pub fn settings_table(root: &std::path::Path) -> Result<J, String> {
    const HEAD: &str = "| Tab | Option | Choices | Default |";
    let page = root
        .ancestors()
        .nth(3)
        .ok_or("menu.settingsTable: the tested mod is not in a checkout's game/mods")?
        .join("docs/user/graphics-and-controls.md");
    let text = std::fs::read_to_string(&page).map_err(|e| format!("{}: {e}", page.display()))?;
    let start = text.find(HEAD).ok_or_else(|| format!("{}: no settings table", page.display()))?;
    let lines = text[start..].lines().skip(2).take_while(|l| !l.trim().is_empty());
    let cells = |l: &str| -> J {
        let l = l.trim().trim_start_matches('|').trim_end_matches('|');
        J::Array(l.split('|').map(|c| J::String(c.trim().to_owned())).collect())
    };
    Ok(J::Array(lines.map(cells).collect()))
}

/// `game.menu.setRow(key, { value?, locked? })`: a declared setting's value (a toggle's 0 or 1, a choice's index) and
/// why its mod locks it (`""` not).
pub fn set_row(services: &Services, main: &MainThread, a: &J) -> Result<J, String> {
    bump();
    let key = text(a, "key");
    let s = a.get("state").ok_or("setRow(key, state)")?;
    let mut settings = services.settings.borrow_mut();
    if let Some(v) = s.get("value").and_then(J::as_i64) {
        let rows = settings.menu().rows();
        let binding = rows.iter().any(|r| {
            r.mod_id == TEST_MOD && r.key == key && matches!(r.kind, api::settings::SettingKind::Binding { .. })
        });
        let value = match settings.native_get(main, &services.storage.borrow(), TEST_MOD, &key) {
            Ok(SettingValue::Bool(_)) => SettingValue::Bool(v != 0),
            Ok(_) if binding => SettingValue::Bool(v != 0),
            Ok(_) => SettingValue::Int(v),
            Err(_) => return Err(format!("setRow({key:?}): no such declaration")),
        };
        settings.native_set(main, &mut services.storage.borrow_mut(), TEST_MOD, &key, &value).map_err(|e| e.message)?;
    }
    if let Some(why) = s.get("locked") {
        let why = said(&json!({ "t": why }), "t");
        settings.native_set_locked(TEST_MOD, &key, (!why.is_empty()).then_some(why.as_str())).map_err(|e| e.message)?;
    }
    settings.publish_menu(&services.storage.borrow());
    Ok(J::Null)
}

/// `game.menu.setRecordings({ files?, mode?, started?, held?, diverged?, frame?, end?, syncs?, largest?, path?, why?, last?,
/// playAnswer? })`: the host's input recordings (`host_sys::movies`).
pub fn set_recordings(a: &J) -> Result<J, String> {
    bump();
    use host_sys::movies::{Status, fake};
    let n = |k: &str| a.get(k).and_then(J::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    let b = |k: &str| a.get(k).and_then(J::as_bool).unwrap_or(false);
    fake::set_files(
        a.get("files")
            .and_then(J::as_array)
            .map(|l| l.iter().filter_map(J::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
    );
    #[allow(clippy::cast_possible_truncation, reason = "a test's metres, far within f32")]
    fake::set_status(Status {
        mode: int(a, "mode", 0),
        started: b("started"),
        held: b("held"),
        diverged: b("diverged"),
        frame: n("frame"),
        end: n("end"),
        syncs: n("syncs"),
        largest: a.get("largest").and_then(J::as_f64).unwrap_or(0.0) as f32,
        path: text(a, "path"),
        why: text(a, "why"),
        // (`last: { clean, diverged, frame, end, syncs }`: how the last playback ended, kept until the next play)
        last: a.get("last").and_then(J::as_object).map(|l| host_sys::movies::Ended {
            clean: l.get("clean").and_then(J::as_bool).unwrap_or(false),
            diverged: l.get("diverged").and_then(J::as_bool).unwrap_or(false),
            frame: l.get("frame").and_then(J::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
            end: l.get("end").and_then(J::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
            syncs: l.get("syncs").and_then(J::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
        }),
    });
    fake::set_play_answer(int(a, "playAnswer", 1));
    Ok(J::Null)
}

/// `game.menu.setBinding(key, { pad?: [code, code], keys?: [vk, vk], isDefault? })`: a control's inputs as the host
/// holds them (`host_sys::bindings`).
pub fn set_binding(a: &J) -> Result<J, String> {
    bump();
    use host_sys::bindings::{self as hb, Set, fake};
    let key = text(a, "key");
    let button = hb::button_of(&key).ok_or_else(|| format!("setBinding({key:?}): no control of that key"))?;
    let b = a.get("binding").ok_or("setBinding(key, binding)")?;
    for (set, field, none) in [(Set::Pad, "pad", -1), (Set::Key, "keys", 0)] {
        for slot in 0..2 {
            let code = b.get(field).and_then(|l| l.get(slot)).and_then(J::as_i64).and_then(|n| i32::try_from(n).ok());
            fake::bind(set, button, i32::try_from(slot).unwrap_or(0), code.unwrap_or(none));
        }
    }
    fake::set_default(button, b.get("isDefault").and_then(J::as_bool).unwrap_or(true));
    // (the bindings moved: their rows are built again)
    fake::moved();
    Ok(J::Null)
}

/// The settings a restart applies, as a test gave them (`game.menu.status({ restart })`).
static RESTART: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The fake settings' revision (`SettingsAtStart::revision`): moved on by every change a test makes here, so the
/// settings host's steps skip only what a real game's would.
static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn bump() {
    REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The Output resolution's live preview a test lets run (`game.menu.preview`): the game then starts at 1280x720, docked.
static PREVIEW: Mutex<bool> = Mutex::new(false);

/// `game.menu.preview({ take?, seconds?, keep? })`: what the renderer answers the Output resolution's preview (a request
/// taken, the seconds left: -1 waiting, positive shown, -2 ended, 0 refused; a keep taken), the game started at the
/// size it previews from.
pub fn preview(a: &J) -> Result<J, String> {
    bump();
    let b = |k: &str| a.get(k).and_then(J::as_bool).unwrap_or(true);
    host_sys::settings_link::fake_set_preview(b("take"), int(a, "seconds", -1), b("keep"));
    *PREVIEW.lock().unwrap_or_else(PoisonError::into_inner) = true;
    Ok(J::Null)
}

/// `game.menu.caps({ sizes?: [[w, h, pictureW?, pictureH?, "native" | "custom"?], ...], aspect?: "21:9",
/// shapes?: ["4:3", ...] })`: what this PC can run, as the renderer's capabilities say it: each output size, the
/// picture it makes, and whether it is the monitor's own or Custom (`[0, 0, 0, 0, "custom"]`: Custom with no size yet);
/// the monitor's shape, the Aspect ratio's value 1 (`""` not known), and the other shapes it offers, 2 on.
pub fn caps(a: &J) -> Result<J, String> {
    bump();
    let mut c = host_sys::settings_link::LsCapabilities::default();
    for (i, z) in a.get("sizes").and_then(J::as_array).into_iter().flatten().enumerate().take(c.sizes.len()) {
        let n = |k: usize| z.get(k).and_then(J::as_u64).and_then(|v| u16::try_from(v).ok()).unwrap_or(0);
        let flag = z.get(4).and_then(J::as_str).unwrap_or("");
        c.sizes[i] = host_sys::settings_link::LsSize {
            w: n(0),
            h: n(1),
            picture_w: n(2),
            picture_h: n(3),
            native: u8::from(flag == "native"),
            custom: u8::from(flag == "custom"),
            ..Default::default()
        };
        c.n_sizes = u16::try_from(i + 1).unwrap_or(u16::MAX);
    }
    if let Some(shape) = a.get("aspect").and_then(J::as_str) {
        let shapes = a.get("shapes").and_then(J::as_array).into_iter().flatten().filter_map(J::as_str);
        let mut n = 0;
        for (field, name) in c.aspects.iter_mut().zip(std::iter::once(shape).chain(shapes)) {
            let at = name.len().min(field.len() - 1);
            field[..at].copy_from_slice(&name.as_bytes()[..at]);
            n += 1;
        }
        (c.n_aspects, c.aspect_monitors) = (n, 1);
    }
    host_sys::settings_link::fake_set(Some(c), host_sys::settings_link::status());
    Ok(J::Null)
}

/// The fake game's settings at its start: none of its own, the restart's list the test's (`"mods"` the mods changed).
pub struct FakeAtStart;

impl api::services::host::SettingsAtStart for FakeAtStart {
    fn revision(&self) -> Option<u64> {
        Some(REVISION.load(std::sync::atomic::Ordering::Relaxed))
    }

    fn int_at_start(&self, _key: &str) -> Option<i64> {
        None
    }

    fn changed_since_start(&self, _keys: &[&str]) -> Vec<String> {
        RESTART.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|k| *k != "mods").cloned().collect()
    }

    fn mods_changed(&self) -> bool {
        RESTART.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|k| k == "mods")
    }

    fn output_sizes(&self) -> Option<((u32, u32), (u32, u32))> {
        let on = *PREVIEW.lock().unwrap_or_else(PoisonError::into_inner);
        on.then_some((api::services::menu_flow::PREVIEW_FROM, api::services::menu_flow::PREVIEW_FROM))
    }

    fn preview_held(&self) -> bool {
        !*PREVIEW.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `game.menu.status({ question?, previewSeconds?, restart?: [keys], micState?, micLevels?: [in, out], save?: { run, state, why } })`: what the
/// renderer does now (`settingsHost.status`), and the settings a restart applies, from now on; null: none (a renderer
/// that gives no status).
pub fn status(a: &J) -> Result<J, String> {
    bump();
    let save = a.get("save");
    game_core::save_now::set_for_tests(save.map(|s| {
        let run = s.get("run").and_then(J::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        (run, s.get("state").and_then(J::as_str).unwrap_or(""), s.get("why").and_then(J::as_str).unwrap_or(""))
    }));
    *RESTART.lock().unwrap_or_else(PoisonError::into_inner) = a
        .get("restart")
        .and_then(J::as_array)
        .map(|l| l.iter().filter_map(J::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    if a.is_null() {
        // (no status: the menu's language with it, unless the test gave one)
        let lang = LANG.lock().unwrap_or_else(PoisonError::into_inner).clone();
        host_sys::settings_link::fake_set(None, (!lang.is_empty()).then(|| with_lang(Default::default(), &lang)));
        return Ok(J::Null);
    }
    let levels = a.get("micLevels").and_then(J::as_array);
    let level =
        |i: usize| levels.and_then(|l| l.get(i)).and_then(J::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
    let question = match a.get("question").and_then(J::as_str).unwrap_or("") {
        "restart" => 1,
        "keep" => 2,
        _ => 0,
    };
    with_status(|st| {
        st.question = question;
        // (the player closed the menu with a restart waiting: the game's restart question)
        st.close_asked = u8::from(question == 1);
        st.preview_seconds = int(a, "previewSeconds", 0);
        st.mic_state = int(a, "micState", 0);
        st.mic_levels = [level(0), level(1)];
    });
    Ok(J::Null)
}

/// The menu's language the test gave (`game.menu.setLang`), "" none: kept in every status the test gives after.
static LANG: Mutex<String> = Mutex::new(String::new());

/// The status with the menu's language in it (its code cut to the field, NUL-ended).
fn with_lang(
    mut st: host_sys::settings_link::LsRendererStatus,
    lang: &str,
) -> host_sys::settings_link::LsRendererStatus {
    let n = lang.len().min(st.menu_lang.len() - 1);
    st.menu_lang = [0; 16];
    st.menu_lang[..n].copy_from_slice(&lang.as_bytes()[..n]);
    st
}

/// `game.menu.setLang(code)`: the menu's language, as the renderer's status gives it (`longshot/i18n` reads it there).
pub fn set_lang(a: &J) -> Result<J, String> {
    bump();
    let code = a.as_str().ok_or("setLang(code): a language code")?.to_owned();
    with_status(|st| *st = with_lang(st.clone(), &code));
    *LANG.lock().unwrap_or_else(PoisonError::into_inner) = code;
    Ok(J::Null)
}

/// The renderer's status a test gives, changed by `f` (its other fields kept: the upscaler, the menu's language).
pub fn with_status(f: impl FnOnce(&mut host_sys::settings_link::LsRendererStatus)) {
    bump();
    let mut st = host_sys::settings_link::status().unwrap_or_default();
    f(&mut st);
    host_sys::settings_link::fake_set(host_sys::settings_link::capabilities(), Some(st));
}

/// The renderer's question's answers the mod gave (`settingsHost.answer`), in order: `"answer 0"`, `"answer 1"`.
static ANSWERS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The pages the renderer was told the menu shows (`Action::Page`), in order.
static PAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The renderer's actions taken so far, each kept where it belongs: a press in `sets`, an answer in ANSWERS, a page told
/// in PAGES.
fn take_actions(sets: &mut Vec<String>) {
    let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
    for a in host_sys::settings_link::fake_take_actions() {
        if let Some(v) = a.strip_prefix("Answer(").and_then(|v| v.strip_suffix(')')) {
            answers.push(format!("answer {v}"));
        } else if let Some(k) = a.strip_prefix("Press(\"").and_then(|v| v.strip_suffix("\")")) {
            sets.push(format!("press {k}"));
        } else if let Some(k) = a.strip_prefix("Page(\"").and_then(|v| v.strip_suffix("\")")) {
            PAGES.lock().unwrap_or_else(PoisonError::into_inner).push(k.to_owned());
        } else if a == "Close" {
            sets.push("close".to_owned());
        } else if a.starts_with("Effect {") {
            // (the Mods tab's screen effect switch: `Effect { mod_id: "a/b", index: 0, on: false }`)
            let at = |k: &str| a.split(k).nth(1).and_then(|v| v.split([',', ' ', '"']).find(|w| !w.is_empty()));
            let (id, index) = (a.split('"').nth(1).unwrap_or(""), at("index: ").unwrap_or("?"));
            EFFECT_EDITS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(format!("effect {id} {index} {}", if a.contains("on: true") { "on" } else { "off" }));
        }
    }
}

/// The Mods tab's screen effect switches the renderer was told, not yet in the tab's edits.
static EFFECT_EDITS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Moves the effect switches the renderer was told into the tab's edits, so they stay in the order the mod asked them
/// among its other edits: called before each of those is added, and before `edits()` lists them.
fn drain_effect_edits() {
    take_actions(&mut SETS.lock().unwrap_or_else(PoisonError::into_inner));
    let fx = std::mem::take(&mut *EFFECT_EDITS.lock().unwrap_or_else(PoisonError::into_inner));
    with(|t| t.edits.extend(fx));
}

/// `game.menu.pagesTold`: the pages the renderer was told the menu shows, in order (it runs the microphone test while
/// Audio is).
#[must_use]
pub fn pages_told() -> J {
    take_actions(&mut SETS.lock().unwrap_or_else(PoisonError::into_inner));
    json!(*PAGES.lock().unwrap_or_else(PoisonError::into_inner))
}
/// What the mod asked of the host's recordings, in order.
static MOVIES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the mod changed of the test's settings, in order (`"set <key> <value>"`).
static SETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// How often the mod read the settings: `{ decls, rows, texts }` (a row each, a value each).
#[must_use]
pub fn reads() -> J {
    let [decls, rows, texts] = api::services::settings_host::reads();
    json!({ "decls": decls, "rows": rows, "texts": texts })
}

/// What the mod asked, in order: its changes of the test's settings (`"set <key> <value>"`, a toggle's 0 or 1, a
/// choice's index), the renderer's buttons it pressed (`"press <key>"`), its question's answers (`"answer <0|1>"`), and
/// what it asked of the host's recordings (`record 1`, `play <path> <sync>`, `stop`).
#[must_use]
pub fn asked(services: Option<&Services>) -> J {
    let mut sets = SETS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(s) = services {
        let settings = s.settings.borrow();
        let rows = settings.menu().rows();
        drop(settings);
        for key in s.settings.borrow_mut().take_native_changes(&api::ModId::new(TEST_MOD)) {
            let v = rows.iter().find(|r| r.mod_id == TEST_MOD && r.key == key).map(|r| match &r.value {
                SettingValue::Bool(b) => i64::from(*b).to_string(),
                SettingValue::Int(i) => i.to_string(),
                SettingValue::Number(n) => n.to_string(),
                SettingValue::Text(t) => t.clone(),
                _ => String::new(),
            });
            sets.push(format!("set {key} {}", v.unwrap_or_default()));
        }
    }
    take_actions(&mut sets);
    let answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
    // (the Output resolution's preview kept or put back)
    for op in host_sys::settings_link::fake_take_preview_ops() {
        match op {
            host_sys::settings_link::Preview::Keep => sets.push("preview keep".to_owned()),
            host_sys::settings_link::Preview::Revert => sets.push("preview revert".to_owned()),
            _ => {}
        }
    }
    let mut out: Vec<String> = sets.clone();
    out.extend(answers.iter().cloned());
    // (what the Play recording page asked of the host's recordings: `record 1`, `play <path> <sync>`, `stop`)
    let mut movies = MOVIES.lock().unwrap_or_else(PoisonError::into_inner);
    movies.extend(host_sys::movies::fake::take_asked());
    out.extend(movies.iter().cloned());
    json!(out)
}

// ---- the Mods tab ----

#[derive(Default)]
struct Tab {
    snap: Arc<TabSnapshot>,
    builder: bool,
    safe_start: u8,
    edits: Vec<String>,
    cheats: Vec<CheatLine>,
}

static TAB: Mutex<Option<Tab>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Tab) -> R) -> R {
    f(TAB.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(Tab::default))
}

/// A new game's tab: empty, and no answers given yet.
pub fn reset() {
    bump();
    game_core::save_now::set_for_tests(None);
    host_sys::settings_link::fake_set(None, None);
    let _ = host_sys::settings_link::fake_take_actions();
    host_sys::settings_link::fake_set_effects(Vec::new());
    // (the renderer's statistics as a new game's: none measured, no detail asked. The ask is forgotten only when a
    // test reads it (`game.frameStatsAsked`), so a game before this one would leave its mod's)
    host_sys::settings_link::fake_stats(None);
    host_sys::settings_link::fake_samples(Vec::new());
    host_sys::settings_link::fake_stats_forget();
    EFFECT_EDITS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    RESTART.lock().unwrap_or_else(PoisonError::into_inner).clear();
    LANG.lock().unwrap_or_else(PoisonError::into_inner).clear();
    ANSWERS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    PAGES.lock().unwrap_or_else(PoisonError::into_inner).clear();
    MOVIES.lock().unwrap_or_else(PoisonError::into_inner).clear();
    SETS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    *PREVIEW.lock().unwrap_or_else(PoisonError::into_inner) = false;
    let _ = host_sys::settings_link::fake_take_preview_ops();
    *TAB.lock().unwrap_or_else(PoisonError::into_inner) = None;
    // (the reads are counted on the thread: a test's count is its own game's, never the tests' before it)
    api::services::settings_host::reset_reads();
}

/// The fake game's Mods tab.
pub struct FakeModsTab;

impl ModsTabHost for FakeModsTab {
    fn snapshot(&self, _reading: bool) -> Arc<TabSnapshot> {
        with(|t| Arc::clone(&t.snap))
    }

    fn builder(&self) -> bool {
        with(|t| t.builder)
    }

    fn safe_start(&self) -> u8 {
        with(|t| t.safe_start)
    }

    fn edit(&self, e: Edit) {
        drain_effect_edits();
        let s = match e {
            Edit::Switch { id, on } => format!("switch {id} {}", if on { "on" } else { "off" }),
            Edit::Move { id, up } => format!("move {id} {}", if up { "up" } else { "down" }),
            Edit::MoveTo { id, to } => format!("move {id} to {to}"),
            Edit::Setting { id, key, json } => format!("setting {id} {key} {}", json.as_deref().unwrap_or("null")),
            Edit::Permission { id, name, on } => format!("permission {id} {name} {}", if on { "on" } else { "off" }),
            Edit::ProfileChanged => "profileChanged".to_owned(),
            Edit::Restart { id } => format!("restart {id}"),
            Edit::Accept { id } => format!("accept {id}"),
            Edit::Command { id, command, args } => format!("command {id} {command} {args}"),
            Edit::Hud { id, key, place } => {
                format!("hud {id} {key} {}", api::services::mods_host::place_name(place))
            }
            Edit::Answer { serial, allow } => format!("answer {serial} {}", if allow { "allow" } else { "deny" }),
        };
        with(|t| t.edits.push(s));
    }

    fn restart(&self) {
        drain_effect_edits();
        with(|t| t.edits.push("restartToApply".to_owned()));
    }

    fn cheats(&self) -> Vec<CheatLine> {
        with(|t| t.cheats.clone())
    }

    fn cheat_set(&self, index: usize, on: bool) {
        drain_effect_edits();
        with(|t| {
            t.edits.push(format!("cheat {index} {}", if on { "on" } else { "off" }));
            if let Some(c) = t.cheats.get_mut(index) {
                c.on = on;
            }
        });
    }
}

fn status_of(name: &str) -> PageStatus {
    match name {
        "off" => PageStatus::Off,
        "starting" => PageStatus::Starting,
        "waiting" => PageStatus::Waiting,
        "stopped" => PageStatus::Stopped,
        "failed" => PageStatus::Failed,
        "notLoaded" => PageStatus::NotLoaded,
        "cannot" => PageStatus::Cannot,
        "files" => PageStatus::Files,
        _ => PageStatus::Running,
    }
}

/// `game.modsTab.put(tab)`: the tab from now on. Each mod `{ id, name?, enabled?, system?, required?, live?, detail?,
/// note?, listNoted?, loadsLast?, folder? (the id's last part by default), warning?, asks?, build?, held?, dependents?, cheatsFolder?, page?: { state?, status?, version?, author?, canRestart?,
/// changes?, debugKey? (its Open debug page key, last of its settings while debugPage), debugPage? (it has a debug page
/// mounted), settingsPage? ("headed" or "bare": its own settings page, mounted) } }` (a mod with a page by default); and `changed`, `rebuild`, `listBad`, `builder`, `safeStart`, `reload: { later
/// }`, `cheats: [{ name, folder, note?, kind, on }]`, `keybinds: [{ modId, action, label, key?, pad?, setting?, clashes? }]`,
/// `commands: [{ modId, id, label, help? }]` (no arguments), `hud: [{ modId, key, label }]` (at its mod's own place),
/// `prompt: { modId, modName, version, asked: [<permission>] }` (a permission prompt waiting, as turning a mod on
/// asks) and `startupFailed` (what `startupFailed()` says; left out: null, the start still under way). A
/// page's `settings` are declarations as `game.menu.declare`'s (no `page`), each at its default, `editable` unless
/// false, its words as declared unless `translated: { label?, options? }` gives them as the mod's strings translate
/// them.
pub fn put(a: &J) -> Result<J, String> {
    bump();
    let b = |v: &J, k: &str| v.get(k).and_then(J::as_bool);
    let list = |v: &J, k: &str| -> Vec<String> {
        v.get(k)
            .and_then(J::as_array)
            .map(|l| l.iter().filter_map(J::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let mut rows = Vec::new();
    for m in a.get("mods").and_then(J::as_array).into_iter().flatten() {
        let id = text(m, "id");
        let enabled = b(m, "enabled").unwrap_or(true);
        let live = b(m, "live").unwrap_or(true);
        let page = match m.get("page") {
            Some(J::Null) => None,
            p => {
                let p = p.cloned().unwrap_or(J::Null);
                let name = m.get("name").and_then(J::as_str).unwrap_or(&id).to_owned();
                Some(Page {
                    id: id.clone(),
                    name,
                    version: p.get("version").and_then(J::as_str).unwrap_or("1.0.0").to_owned(),
                    author: text(&p, "author"),
                    state: text(&p, "state"),
                    status: status_of(&text(&p, "status")),
                    live,
                    can_restart: b(&p, "canRestart").unwrap_or(false),
                    settings: page_settings(&p)?,
                    // (its Open debug page key, the host's row, at its default)
                    debug_key: b(&p, "debugKey").unwrap_or(false).then(|| {
                        let [_, spec] = api::settings::service::host_rows();
                        api::settings::SettingRow {
                            value: spec.default.to_string(),
                            is_default: true,
                            editable: true,
                            hint: String::new(),
                            locked: String::new(),
                            preset_changed: false,
                            spec,
                        }
                    }),
                    debug_page: b(&p, "debugPage").unwrap_or(false),
                    settings_page: match p.get("settingsPage") {
                        None | Some(J::Null) => None,
                        Some(x) if x == "headed" => Some(SettingsPage::Headed),
                        Some(x) if x == "bare" => Some(SettingsPage::Bare),
                        Some(x) => return Err(format!("settingsPage is \"headed\", \"bare\" or null, not {x}")),
                    },
                    // (each { name, granted?, optional?, names? }: its words and risk the schema's)
                    permissions: p
                        .get("permissions")
                        .and_then(J::as_array)
                        .into_iter()
                        .flatten()
                        .map(|q| {
                            let name = text(q, "name");
                            let info = api::manifest::permission::info(&name);
                            let optional = b(q, "optional").unwrap_or(false);
                            PermissionRow {
                                optional,
                                told: info.as_ref().map_or("", |i| i.told),
                                risk: info.as_ref().map_or("high", api::perms::risk_name),
                                granted: b(q, "granted").unwrap_or(true),
                                switchable: optional,
                                names: list(q, "names"),
                                name,
                            }
                        })
                        .collect(),
                    changes: text(&p, "changes"),
                })
            }
        };
        rows.push(TabRow {
            id: id.clone(),
            detail: text(m, "detail"),
            note: text(m, "note"),
            list_noted: b(m, "listNoted").unwrap_or(false),
            folder: m
                .get("folder")
                .and_then(J::as_str)
                .map_or_else(|| id.rsplit('/').next().unwrap_or_default().to_owned(), str::to_owned),
            enabled,
            live,
            system: b(m, "system").unwrap_or(false),
            loads_last: b(m, "loadsLast").unwrap_or(false),
            required: b(m, "required").unwrap_or(false),
            asks: b(m, "asks").unwrap_or(false),
            warning: text(m, "warning"),
            build: b(m, "build").unwrap_or(false),
            held: b(m, "held").unwrap_or(false),
            dependents: list(m, "dependents"),
            page,
            modules: text(m, "modules"),
            cheats_folder: text(m, "cheatsFolder"),
        });
    }
    let reload = a.get("reload").cloned().unwrap_or(J::Null);
    let snap = TabSnapshot {
        rows,
        changed: a.get("changed").and_then(J::as_u64).unwrap_or(0),
        rebuild: list(a, "rebuild"),
        list_bad: b(a, "listBad").unwrap_or(false),
        restart_later: b(&reload, "later").unwrap_or(false),
        startup_failed: a.get("startupFailed").and_then(J::as_u64).and_then(|n| u32::try_from(n).ok()),
        shared: api::services::shared::SharedView {
            keybinds: a
                .get("keybinds")
                .and_then(J::as_array)
                .into_iter()
                .flatten()
                .map(|k| api::services::shared::KeyBinding {
                    mod_id: text(k, "modId"),
                    action: text(k, "action"),
                    label: text(k, "label"),
                    key: k.get("key").and_then(J::as_str).map(str::to_owned),
                    pad: k.get("pad").and_then(J::as_str).map(str::to_owned),
                    setting: b(k, "setting").unwrap_or(false),
                    // (the others it shares an input with, by their place in the list, as the game finds them)
                    clashes: k
                        .get("clashes")
                        .and_then(J::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|n| usize::try_from(n.as_u64()?).ok())
                        .collect(),
                })
                .collect(),
            commands: a
                .get("commands")
                .and_then(J::as_array)
                .into_iter()
                .flatten()
                .map(|c| api::services::shared::Command {
                    mod_id: text(c, "modId"),
                    id: text(c, "id"),
                    label: text(c, "label"),
                    help: text(c, "help"),
                    args: Vec::new(),
                })
                .collect(),
            hud: a
                .get("hud")
                .and_then(J::as_array)
                .into_iter()
                .flatten()
                .map(|h| api::services::shared::HudRoot {
                    mod_id: text(h, "modId"),
                    key: text(h, "key"),
                    label: text(h, "label"),
                    region: 0,
                    place: api::services::shared::HudPlace { region: None, hidden: false },
                })
                .collect(),
            ..Default::default()
        },
        prompt: a.get("prompt").filter(|p| p.is_object()).map(|p| api::perms::PromptView {
            serial: 1,
            kind: api::perms::PromptKind::Enable,
            mod_id: text(p, "modId"),
            mod_name: text(p, "modName"),
            version: text(p, "version"),
            asked: list(p, "asked")
                .into_iter()
                .map(|name| {
                    let info = api::manifest::permission::info(&name);
                    api::perms::Asked {
                        told: info.as_ref().map_or("", |i| i.told),
                        risk: info.as_ref().map_or("high", api::perms::risk_name),
                        names: Vec::new(),
                        name,
                    }
                })
                .collect(),
        }),
        ..TabSnapshot::default()
    };
    let cheats = a
        .get("cheats")
        .and_then(J::as_array)
        .into_iter()
        .flatten()
        .map(|c| CheatLine {
            name: text(c, "name"),
            folder: text(c, "folder"),
            note: text(c, "note"),
            kind: c.get("kind").and_then(J::as_u64).and_then(|k| u8::try_from(k).ok()).unwrap_or(1),
            on: b(c, "on").unwrap_or(false),
        })
        .collect();
    // (a page's `effects: [{ on?, playerOn? }]` (both on by default): the renderer's screen effects of that mod, as it runs them)
    let mut fx = Vec::new();
    for m in a.get("mods").and_then(J::as_array).into_iter().flatten() {
        for e in m.pointer("/page/effects").and_then(J::as_array).into_iter().flatten() {
            // (`on`: the mod's own switch; `playerOn`: the player's: independent, and it runs only with both)
            let on = u8::from(b(e, "on").unwrap_or(true));
            let player_on = u8::from(b(e, "playerOn").unwrap_or(true));
            let state = if on & player_on == 1 { 1 } else { 0 };
            let st = host_sys::settings_link::LsEffectStatus { on, player_on, state, ..Default::default() };
            fx.push((text(m, "id"), st));
        }
    }
    host_sys::settings_link::fake_set_effects(fx);
    with(|t| {
        t.snap = Arc::new(snap);
        t.builder = b(a, "builder").unwrap_or(false);
        t.safe_start = a.get("safeStart").and_then(J::as_u64).and_then(|n| u8::try_from(n).ok()).unwrap_or(0);
        t.cheats = cheats;
    });
    Ok(J::Null)
}

/// A test's page's `settings` as the tab's rows.
fn page_settings(page: &J) -> Result<Vec<api::settings::SettingRow>, String> {
    let mut out = Vec::new();
    for d in page.get("settings").and_then(J::as_array).into_iter().flatten() {
        let mut x = setting_of(d)?;
        x.as_object_mut().map(|o| o.remove("place"));
        let mut spec = api::manifest::setting::read(&x, true).map_err(|e| format!("modsTab.put: {e}"))?;
        // (`translated`: its label and options as the mod's strings give them in the menu's language, which nothing
        // caps as the manifest does)
        if let Some(t) = d.get("translated") {
            if let Some(l) = t.get("label").and_then(J::as_str) {
                spec.label = l.to_owned();
            }
            if let api::manifest::SettingType::Choice { options } = &mut spec.kind {
                let words = t.get("options").and_then(J::as_array).into_iter().flatten().filter_map(J::as_str);
                for (o, w) in options.iter_mut().zip(words) {
                    *o = w.to_owned();
                }
            }
        }
        // (`hint`, `locked`: what the row says beside its help, as the settings service gives them; a locked row is
        // not editable)
        let locked = said(d, "locked");
        out.push(api::settings::SettingRow {
            value: spec.default.to_string(),
            is_default: true,
            editable: d.get("editable").and_then(J::as_bool).unwrap_or(true) && locked.is_empty(),
            hint: said(d, "hint"),
            locked,
            preset_changed: d.get("presetChanged").and_then(J::as_bool).unwrap_or(false),
            spec,
        });
    }
    Ok(out)
}

/// What the mod asked of the tab, in order, since the last look.
#[must_use]
pub fn edits() -> J {
    drain_effect_edits();
    take_actions(&mut SETS.lock().unwrap_or_else(PoisonError::into_inner));
    let out = with(|t| std::mem::take(&mut t.edits));
    json!(out)
}

/// `game.frameStats(s)`: the renderer's frame statistics as longshot/stats reads them (null: none, no renderer). `s` as
/// `FrameStats` names its fields (`detail` a level's name, "fps" to "dev"; `parts` and `renderThread` lists in their
/// records' order; a column `{ ms, id?, parts?, renderThread?, marked? }`; `dev` the eleven counters' texts in
/// `DevStats`' order with `vramOver` beside them, `nr` DLSS 5's two while it runs; `slotAt` the newest column's slot's
/// start, ms on the present clock (left out: now less `scroll` of a slot); `samples` the raw frames `stats.history`
/// gives, each `{ at, ms, parts?, renderThread?, marked? }`, `at` ms on the present clock); what is left out is 0, "" or
/// none.
pub fn stats(a: &J) -> Result<J, String> {
    bump();
    use host_sys::settings_link::{self as link, LsFrameStats, put_text};
    if a.is_null() {
        link::fake_stats(None);
        link::fake_samples(Vec::new());
        return Ok(J::Null);
    }
    let f = |k: &str| a.get(k).and_then(J::as_f64).unwrap_or(0.0);
    let list = |v: Option<&J>, out: &mut [f64]| {
        for (o, x) in out.iter_mut().zip(v.and_then(J::as_array).into_iter().flatten()) {
            *o = x.as_f64().unwrap_or(0.0);
        }
    };
    const LEVELS: [&str; 5] = ["fps", "frameTime", "graph", "breakdown", "dev"];
    let detail = match a.get("detail").and_then(J::as_str) {
        None => 0,
        Some(d) => {
            LEVELS.iter().position(|l| *l == d).ok_or_else(|| format!("stats: detail {d:?} is none of {LEVELS:?}"))? + 1
        }
    };
    let mut s = LsFrameStats {
        detail: u32::try_from(detail).unwrap_or(0) | if a.get("render").is_some() { 16 } else { 0 },
        fps: f("fps"),
        game_fps: a.get("gameFps").and_then(J::as_f64).unwrap_or_else(|| f("fps")),
        framegen: u32::from(a.get("frameGeneration").and_then(J::as_bool).unwrap_or(false)),
        target_ms: f("targetMs"),
        frame_ms: f("frameMs"),
        low_fps: f("lowFps"),
        gpu_ms: f("gpuMs"),
        scroll: f("scroll"),
        vram_over: u32::from(a.get("vramOver").and_then(J::as_bool).unwrap_or(false)),
        render_thread: u32::from(a.get("renderThread").is_some_and(J::is_array)),
        ..LsFrameStats::default()
    };
    s.frames = u32::from(s.frame_ms > 0.0) * 30;
    #[allow(clippy::cast_possible_truncation)] // (a test's counts: small whole numbers)
    {
        s.shaders_built = f("shadersBuilt") as i32;
        s.draws_left_out = f("drawsLeftOut") as i32;
    }
    list(a.get("parts"), &mut s.part);
    list(a.get("renderThread"), &mut s.rt);
    for (c, j) in s.columns.iter_mut().zip(a.get("columns").and_then(J::as_array).into_iter().flatten()) {
        let mut p = [0.0; link::STATS_PARTS];
        let mut r = [0.0; link::STATS_RT_PARTS];
        list(j.get("parts"), &mut p);
        list(j.get("renderThread"), &mut r);
        #[allow(clippy::cast_possible_truncation)] // (a frame's ms and its parts, as the renderer keeps them: f32)
        {
            c.ms = j.get("ms").and_then(J::as_f64).unwrap_or(0.0) as f32;
            for (o, x) in c.part.iter_mut().zip(p) {
                *o = x as f32;
            }
            for (o, x) in c.rt.iter_mut().zip(r) {
                *o = x as f32;
            }
        }
        c.at_ns = j.get("id").and_then(J::as_i64).unwrap_or(0);
        c.marked = u32::from(j.get("marked").and_then(J::as_bool).unwrap_or(false));
    }
    for (line, t) in s.dev.iter_mut().zip(a.get("dev").and_then(J::as_array).into_iter().flatten()) {
        put_text(line, t.as_str().unwrap_or_default());
    }
    put_text(&mut s.framegen_by, &text(a, "frameGenerationBy"));
    // (the renderer's one value: MFG Unlocker, gpu/vk/mfg_unlocker_rules.h)
    s.framegen_with = u32::from(text(a, "frameGenerationWith") == "MFG Unlocker");
    put_text(&mut s.version, &text(a, "version"));
    put_text(&mut s.cpu, &text(a, "cpu"));
    put_text(&mut s.gpu, &text(a, "gpu"));
    put_text(&mut s.driver, &text(a, "driver"));
    for (line, t) in s.render.iter_mut().zip(a.get("render").and_then(J::as_array).into_iter().flatten()) {
        put_text(line, t.as_str().unwrap_or_default());
    }
    for (line, t) in s.nr.iter_mut().zip(a.get("nr").and_then(J::as_array).into_iter().flatten()) {
        put_text(line, t.as_str().unwrap_or_default());
    }
    // (the newest slot's start: given, else now less the scroll's share of a slot, as the renderer stamps it)
    #[allow(clippy::cast_possible_truncation)]
    {
        s.slot_ns = match a.get("slotAt").and_then(J::as_f64) {
            Some(ms) => (ms * 1e6) as i64,
            None => host_sys::time::now_ns() - (s.scroll * 62_500_000.0) as i64,
        };
    }
    let mut samples = Vec::new();
    for j in a.get("samples").and_then(J::as_array).into_iter().flatten() {
        let mut c = link::LsStatsColumn::default();
        let mut p = [0.0; link::STATS_PARTS];
        let mut r = [0.0; link::STATS_RT_PARTS];
        list(j.get("parts"), &mut p);
        list(j.get("renderThread"), &mut r);
        #[allow(clippy::cast_possible_truncation)]
        {
            c.at_ns = (j.get("at").and_then(J::as_f64).unwrap_or(0.0) * 1e6).round() as i64;
            c.ms = j.get("ms").and_then(J::as_f64).unwrap_or(0.0) as f32;
            for (o, x) in c.part.iter_mut().zip(p) {
                *o = x as f32;
            }
            for (o, x) in c.rt.iter_mut().zip(r) {
                *o = x as f32;
            }
        }
        c.marked = u32::from(j.get("marked").and_then(J::as_bool).unwrap_or(false));
        samples.push(c);
    }
    link::fake_samples(samples);
    link::fake_stats(Some(s));
    Ok(J::Null)
}

/// `game.frameStatsAsked`: the detail the mod's last `stats.frame` asked for (its name, null none), and whether it asked
/// for the render lines; reading it forgets it, so a test sees whether the mod still asks.
pub fn stats_asked() -> J {
    use host_sys::settings_link as link;
    const LEVELS: [&str; 5] = ["fps", "frameTime", "graph", "breakdown", "dev"];
    let asked = link::fake_stats_asked();
    link::fake_stats_forget();
    let level = usize::try_from(asked & 15).ok().and_then(|l| l.checked_sub(1)).and_then(|l| LEVELS.get(l));
    json!({ "detail": level, "render": asked & link::STATS_RENDER != 0 })
}
