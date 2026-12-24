//! `longshot/settings-host`: the game's settings for the system mod that draws the Insert menu (`system/menu`,
//! TypeScript), which lays them out itself (its tabs, pages and headings its own, each row by its place): the
//! declarations, each row's state and its values' texts, the player's changes made by key, and the renderer's status
//! (its questions, the microphone test's levels). Data only: the mod draws everything. Its permission,
//! `settings.host`, is a system mod's alone (`docs/dev/reference/settings-declarations.md`).
//!
//! #2434: every declaration, row state, text and change is the settings service's (every setting with a place:
//! Longshot's own area mods' and any mod's). What only this PC knows comes from the renderer's capabilities
//! (`host_sys::settings_link`): the lists a choice goes on with (`choicesFrom`), a row a capability hides (`needs`), the
//! settings locked here and why, an upscaler's reason. The renderer's buttons are pressed through its typed action; the
//! Play recording page is the host's recordings (`super::recordings`), the Controls grid the game's bindings.
//!
//! Every text the mod reads is in the menu's language, looked up in the mod's own strings (its i18n, `text_for`). A
//! change settles its Promise at once; the engine hands it to the mod at the next acquire phase. The engine pushes:
//! `changed` (the generation, the menu's state, the status, worded) when one of them moved on for that mod, and
//! `rowsChanged` with the rows it watches (read with `rows`) whose state really changed, each built again only when its
//! setting or something it reads moved on (`settings_push`): the mod never polls.

use std::collections::BTreeMap;
use std::sync::Arc;

use game_sites::MainThread;
use host_sys::bindings as hb;
use host_sys::bindings::slot as bind;
use host_sys::settings_link as link;

use super::menu_flow::{Effect, Target};
use serde_json::{Value as J, json};

use crate::settings::{AREA_MODS, MenuRow, SettingKind, SettingValue};
use host_sys::settings_link::LsCapabilities;

use crate::bindings::{Permission, SettingsHostApi, SettingsHostChanged, SettingsHostRowsChanged};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult};
use crate::script::ScriptHost;
use crate::value::{Json, ToValue, Value};

use super::Services;

/// The renderer's option that says the Insert menu is open (`MkwVkRenderer.option` 1).
pub const MENU_OPEN: i32 = 1;
/// Keys or values one call takes, at most.
pub const KEYS_MAX: usize = 4096;
/// A text row's text, at most.
pub const TEXT_MAX: usize = 4096;

/// What the service remembers between frames: what each mod watches and was told, the Play recording page's state and
/// the menu's questions.
#[derive(Debug, Default)]
pub(crate) struct SettingsHostService {
    /// The rows each mod watches and their states as last sent (`rowsChanged`).
    push: super::settings_push::Push,
    /// The generation, the menu's state and the status (raw) as each mod was last told (`changed`).
    told: BTreeMap<ModId, J>,
    /// The menu's binds made (`bind`): a fact the bindings' rows read.
    binds: u8,
    /// The steps made: [`super::settings_push::Fact::Live`]'s value.
    steps: u64,
    /// The page last told to the renderer ([`tell_page`]).
    page_told: Option<String>,
    /// The Play recording page's (the host's input recordings).
    recordings: super::recordings::Recordings,
    /// The menu's questions, the game's own: the Output resolution's preview and the restart asked at the close.
    flow: super::menu_flow::MenuFlow,
    /// The restart settings changed since the start as last worked out (`restart_pending`), with what they were worked
    /// out from: the settings' revision and the rows' list. Worked out again only when either moved on.
    changed_memo: Option<((u64, SameRows), Vec<String>)>,
    /// `restart_pending`'s answer kept for its frame, the settings' revision and the menu's questions: a step asks it
    /// three or four times.
    pending_kept: Option<(PendingKey, Vec<String>)>,
    /// `prompt_face`'s answer kept for its frame.
    face_kept: Option<(u64, i32)>,
    /// `switch2_pro`'s answer kept for its frame.
    switch2_pro_kept: Option<(u64, bool)>,
    /// `hidden_hash`'s answer, with what it was worked out from: the settings' revision and the rows' list.
    hidden_kept: Option<((u64, SameRows), i64)>,
    /// `decls()` answers cached for the current `generation` (cleared whenever `generation` moves on), keyed by
    /// `(mod_id, keys, pages)`. Since `Json::tree` wraps an `Arc<serde_json::Value>`, cache hits are an `Arc::clone`.
    decls_gen: u64,
    decls_cache: BTreeMap<(ModId, Vec<String>, Vec<String>), Json>,
    /// Capabilities used for each mod's last declared device choices.
    device_choices: BTreeMap<(ModId, String), Arc<LsCapabilities>>,
}

impl SettingsHostService {
    pub(crate) fn gone(&mut self, id: &ModId) {
        self.decls_cache.retain(|(owner, _, _), _| owner != id);
        self.device_choices.retain(|(owner, _), _| owner != id);
    }
}

/// What `restart_pending`'s kept answer was worked out at: the frame, the settings' revision, the menu's questions.
type PendingKey = (u64, Option<u64>, super::menu_flow::MenuFlow);

/// The rows' list as one value: equal to another only when it is the same list (its `Arc` held, so the address is
/// never another list's after this one is freed).
#[derive(Debug, Clone)]
struct SameRows(Arc<Vec<MenuRow>>);

impl PartialEq for SameRows {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The settings service's rows the menu shows: each with a place in the Insert menu (a mod's page of the Mods tab is
/// the Mods tab's).
fn placed(r: &MenuRow) -> bool {
    r.section.tab != "mods"
}

/// The settings service's rows looked up by key: each key's first placed row, the keys of a text row, and the placed
/// rows that take a restart, in order. Made once for each list of rows (the list is swapped whole when a row changes),
/// so a read of a page's rows looks each one up instead of scanning every mod's rows for each key.
struct RowIndex {
    rows: Arc<Vec<MenuRow>>,
    placed: std::collections::HashMap<String, usize>,
    text: std::collections::HashSet<String>,
    restart: Vec<String>,
    /// The placed rows with a `restartWhen`, by their place in `rows`.
    restart_when: Vec<usize>,
}

impl RowIndex {
    fn of(rows: &Arc<Vec<MenuRow>>) -> std::rc::Rc<Self> {
        thread_local! {
            static KEPT: std::cell::RefCell<Option<std::rc::Rc<RowIndex>>> = const { std::cell::RefCell::new(None) };
        }
        KEPT.with(|kept| {
            if let Some(i) = kept.borrow().as_ref().filter(|i| Arc::ptr_eq(&i.rows, rows)) {
                return std::rc::Rc::clone(i);
            }
            let mut placed_at = std::collections::HashMap::new();
            for (i, r) in rows.iter().enumerate().filter(|(_, r)| placed(r)) {
                placed_at.entry(r.key.clone()).or_insert(i);
            }
            let i = std::rc::Rc::new(Self {
                rows: Arc::clone(rows),
                placed: placed_at,
                text: rows
                    .iter()
                    .filter(|r| matches!(kind_name_of(&r.kind), "text" | "keybind"))
                    .map(|r| r.key.clone())
                    .collect(),
                restart: rows.iter().filter(|r| r.restart && placed(r)).map(|r| r.key.clone()).collect(),
                restart_when: (0..rows.len())
                    .filter(|&i| placed(&rows[i]) && rows[i].native.restart_when.is_some())
                    .collect(),
            });
            *kept.borrow_mut() = Some(std::rc::Rc::clone(&i));
            i
        })
    }

    /// `key`'s placed row.
    fn placed(&self, key: &str) -> Option<&MenuRow> {
        self.placed.get(key).and_then(|&i| self.rows.get(i))
    }
}

/// The declarations' generation: the settings service's declarations' (a mod that started or stopped), moved on by the
/// renderer's capabilities' (a list that grew, a card chosen), by the ReShade presets', by the menu's language (the
/// menu's texts made again in it), and by missing devices and their saved names, so the mod reads them again when any
/// changes.
fn generation_of(rows: &[MenuRow]) -> u64 {
    use std::hash::{Hash, Hasher};
    // (the rows' list is swapped whole when one changes: its hash kept by its address and length, worked out again only
    // for a new one, not each frame)
    static KEPT: std::sync::Mutex<(usize, usize, u64)> = std::sync::Mutex::new((0, 0, 0));
    let at = (rows.as_ptr() as usize, rows.len());
    let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if (kept.0, kept.1) != at || kept.2 == 0 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // (each field a declaration gives the menu: a mod declared again with other choices, range, unit, scale,
        // default, place or help moves it on, so the menu's kept pages are laid out again)
        for r in rows.iter().filter(|r| placed(r)) {
            (&r.mod_id, &r.key, &r.label, &r.help, format!("{:?}", r.kind), r.restart, r.preset_exempt).hash(&mut h);
            format!("{:?} {:?}", r.format, r.default).hash(&mut h);
            let s = &r.section;
            (&s.tab, &s.heading, s.order, &s.after, &s.before, format!("{:?}", r.native)).hash(&mut h);
        }
        *kept = (at.0, at.1, h.finish() | 1);
    }
    let h = kept.2;
    drop(kept);
    let caps = caps_hashes().0;
    // (none said, or no status yet: 0, so a status that comes or goes with no language moves nothing)
    let status = link::status();
    let lang = status.as_ref().map(|s| s.menu_lang()).filter(|l| !l.is_empty()).map_or(0, |l| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        l.hash(&mut h);
        h.finish()
    });
    // (hashed together, then cut to a whole number JavaScript holds exactly, below 2^53: the cut alone would drop a
    // change in the high bits, which the renderer's generation uses too)
    let mut all = std::collections::hash_map::DefaultHasher::new();
    // (the themes too, whose names are the Menu theme's choices; and the ReShade presets installed, the preset row's)
    (caps, h, lang, crate::themes::generation(), crate::reshade::generation()).hash(&mut all);
    for (bit, name) in [
        (link::ROW_OUTPUT_MISSING, "audio_output_device_name"),
        (link::ROW_MONITOR_MISSING, "fullscreen_monitor_name"),
        (link::ROW_MIC_MISSING, "microphone_device"),
    ] {
        let missing = status.as_ref().is_some_and(|s| s.row_bits & bit != 0);
        missing.hash(&mut all);
        if missing {
            crate::settings::service::options_line(name).unwrap_or_default().trim_end().hash(&mut all);
        }
    }
    all.finish() & ((1 << 53) - 1) | 1
}

/// The renderer's capabilities' two hashes, each plus 1 (0: none yet): their lists' (what the declarations' choices are
/// made of: the generation's) and their state's (the locks and the upscalers' reasons: [`Fact::CapsState`], row
/// state), of [`caps`]'s sample.
///
/// [`Fact::CapsState`]: super::settings_push::Fact::CapsState
fn caps_hashes() -> (u64, i64) {
    let kept = caps_sample();
    (kept.lists, kept.state)
}

/// The renderer's capabilities as [`caps_hashes`] took them: what every row and declaration is built from, so a row's
/// state and the fact that sends it again ([`Fact::CapsState`]) come from one answer. A row read live between two
/// samples could show a lock (or an upscaler's reason, a ceiling, a choice) that came and went inside one window: both
/// samples the same, the fact never moved and the row kept it (#3277). `None` with no renderer.
///
/// [`Fact::CapsState`]: super::settings_push::Fact::CapsState
fn caps() -> Option<Arc<LsCapabilities>> {
    caps_sample().caps
}

/// The renderer's answer and its two hashes, as [`caps_sample`] keeps them.
#[derive(Clone, Default)]
struct CapsKept {
    /// When it was asked (the host's clock).
    at: i64,
    lists: u64,
    state: i64,
    caps: Option<Arc<LsCapabilities>>,
}

/// The renderer's capabilities, asked at most every [`CAPS_EVERY_NS`]: `fill_capabilities` probes the upscalers and
/// hashes every list each call, and this ran at every frame on the main thread (0.18 % of its samples, Hyrule Field)
/// for a value that moves when a card, a monitor or a list changes. A change is seen within a quarter of a second;
/// none yet is asked again at once (the fake renderer of the tests at every call).
fn caps_sample() -> CapsKept {
    static KEPT: std::sync::Mutex<CapsKept> = std::sync::Mutex::new(CapsKept { at: 0, lists: 0, state: 0, caps: None });
    let now = host_sys::time::now_ns();
    let sample = |kept: &mut CapsKept, window: bool| {
        if !window || kept.lists == 0 || now.saturating_sub(kept.at) >= CAPS_EVERY_NS {
            let caps = link::capabilities().map(Arc::new);
            let (lists, state) = caps.as_deref().map_or((0, 0), caps_hashes_of);
            *kept = CapsKept { at: now, lists, state, caps };
        }
        kept.clone()
    };
    #[cfg(test)]
    if CAPS_WINDOW_HERE.with(std::cell::Cell::get) {
        return CAPS_KEPT_HERE.with(|k| sample(&mut k.borrow_mut(), true));
    }
    sample(&mut KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner), !host_sys::FAKE)
}

#[cfg(test)]
thread_local! {
    /// (tests) [`caps_sample`] keeps the renderer's answer for [`CAPS_EVERY_NS`] on this thread, by this thread's fake
    /// clock, as the game does, where the fake renderer is otherwise asked at every call.
    static CAPS_WINDOW_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CAPS_KEPT_HERE: std::cell::RefCell<CapsKept> = std::cell::RefCell::default();
}

/// [`caps_hashes`] of capabilities `c`. The lists' hash takes in what the renderer's own `generation` does
/// (gpu/vk/settings/caps.cpp `fill_capabilities`) but its locks and its upscalers' reasons: those move with the Upscaler
/// (Render resolution is fixed by DLAA, the FSR 4 model by FSR 4, ...), and moving the generation on with them had the
/// menu read and lay out every tab again over the next frames, each past the 5 ms its frame listener may, until it
/// was stopped (its rows gone, the Sharpness slider with them, for 5 s).
///
/// What a declaration is made of stays in, locks or no locks: the lists a choice row fills from, the capabilities a
/// choice needs to be offered, and the two numbers a slider's values stop at ([`CHOICE_TOPS`]: the display's refresh,
/// and the most frames this PC's frame engine makes). A declaration keeps its `hi`, so the ceiling has to move the
/// generation or the row keeps the stop of the engine it left: the Frame generation multiplier of a PC that switched
/// from NVIDIA DLSS Frame Generation (2x on an RTX 40) to Built-in (no stop) would stay at 2x forever.
///
/// [`CHOICE_TOPS`]: crate::settings::decl::CHOICE_TOPS
fn caps_hashes_of(c: &LsCapabilities) -> (u64, i64) {
    use std::hash::{Hash, Hasher};
    let mut lists = std::collections::hash_map::DefaultHasher::new();
    (c.n_sizes, c.n_monitors, c.n_gpus, c.n_menu_langs, c.n_game_langs, c.refresh_mhz, c.fg_maker_most, c.has)
        .hash(&mut lists);
    (c.n_reshade_files, c.n_outputs, c.n_mics, c.n_aspects, c.n_nfc_tags).hash(&mut lists);
    for size in &c.sizes {
        (size.w, size.h, size.picture_w, size.picture_h, size.native, size.reduced, size.custom).hash(&mut lists);
    }
    (&c.monitors, &c.gpus, &c.menu_langs, &c.game_langs).hash(&mut lists);
    (&c.output_ids, &c.monitor_ids, &c.gpu_ids).hash(&mut lists);
    (&c.reshade_files, &c.outputs, &c.mics, &c.aspects, c.aspect_monitors, &c.nfc_tags).hash(&mut lists);
    let mut state = std::collections::hash_map::DefaultHasher::new();
    (c.locked(), c.upscaler_why()).hash(&mut state);
    (lists.finish().wrapping_add(1).max(1), i64::from_ne_bytes(state.finish().to_ne_bytes()) | 1)
}

/// How long [`caps_sample`] keeps the renderer's answer.
const CAPS_EVERY_NS: i64 = 250_000_000;

/// A service row's kind as `SettingsHostDecl.kind` says it.
fn kind_name_of(k: &SettingKind) -> &'static str {
    match k {
        SettingKind::Toggle => "toggle",
        SettingKind::Choice { .. } => "choice",
        SettingKind::Slider { .. } | SettingKind::Number { .. } => "slider",
        SettingKind::Text { .. } | SettingKind::Color => "text",
        SettingKind::Keybind => "keybind",
        SettingKind::Button => "button",
        SettingKind::Binding { .. } => "binding",
    }
}

thread_local! {
    /// How often the menu read the settings on this thread, `[decls, rows, texts]` (a row each, a value each): the
    /// menu's cost tests'.
    static READS: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

/// [`READS`] now.
#[must_use]
pub fn reads() -> [u64; 3] {
    READS.with(std::cell::Cell::get)
}

/// [`READS`] back to none: a new game of the fake game's (each test counts its own reads).
pub fn reset_reads() {
    READS.with(|r| r.set([0; 3]));
}

fn read_count(which: usize, n: usize) {
    READS.with(|r| {
        let mut v = r.get();
        if let Some(x) = v.get_mut(which) {
            *x = x.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        }
        r.set(v);
    });
}

/// Dynamic resolution's key: a view of the Render resolution and the Upscaler, set through the options file.
const DYNAMIC_RESOLUTION: &str = "dynamic_resolution";

/// A literal text (`{ key, vars }` with no values): its own key, translated by the menu mod.
#[must_use]
pub fn text_json(text: &str) -> J {
    json!({ "key": text, "vars": [] })
}

/// A name that is no text to translate (a monitor's, a device's): shown as it is.
fn name_json(name: &str) -> J {
    json!({ "key": "%s", "vars": [name] })
}

/// An output size's choice: Custom for the player's own (Custom output size says which), else the picture it makes
/// (the Aspect ratio's widening) and its shape: `Native` the monitor's own size, the game's own 2560x1440 `Game's`
/// alone.
fn size_json(z: &host_sys::settings_link::LsSize) -> J {
    if z.custom != 0 {
        return text_json("Custom");
    }
    let (w, h) = if z.picture_w != 0 { (z.picture_w, z.picture_h) } else { (z.w, z.h) };
    let shape = super::output::shape((u32::from(w), u32::from(h)));
    if z.native != 0 {
        json!({ "key": "%ux%u (%s, Native)", "vars": [w, h, shape] })
    } else if (w, h) == (2560, 1440) {
        json!({ "key": "%ux%u (Game's)", "vars": [w, h] })
    } else {
        json!({ "key": "%ux%u (%s)", "vars": [w, h, shape] })
    }
}

/// The Output resolution's own text, as its closed row shows it (`value` the row's, `ultrawide` the Aspect ratio's): the
/// list's ([`size_json`]: the picture and its shape) less `Native` (a narrow row cuts it); for a 16:9 size the host widens with the Aspect
/// ratio at the monitor's shape (a file that follows the monitor it starts on), the picture drawn, 2584x1080 (21:9)
/// for 1920x1080 on a 21:9 monitor, a Custom 1600x904 2160x904. `None` for any other Custom (its field says the size)
/// or a value past the sizes.
fn output_closed_text(r: &MenuRow, value: i64, ultrawide: i64, caps: &LsCapabilities) -> Option<J> {
    let SettingKind::Choice { choices, .. } = &r.kind else { return None };
    let own = i64::try_from(choices.len()).ok()?;
    let z = caps.sizes().get(usize::try_from(value.checked_sub(r.native.first)?.checked_sub(own)?).ok()?).copied()?;
    if z.w == 0 {
        return None;
    }
    // (the list's text less "Native"; a 16:9 size the host widens, the picture it draws, a Custom one's too (its field
    //  keeps the size typed); any other Custom the list's "Custom")
    let size = (u32::from(z.w), u32::from(z.h));
    let widened = if ultrawide != 0 { super::devices::widened_picture(size) } else { None };
    if z.custom != 0 && widened.is_none() {
        return None;
    }
    Some(match widened {
        Some((w, h)) => json!({ "key": "%ux%u (%s)", "vars": [w, h, super::output::shape((w, h))] }),
        None if z.native != 0 => {
            let (w, h) = if z.picture_w != 0 { (z.picture_w, z.picture_h) } else { (z.w, z.h) };
            json!({ "key": "%ux%u (%s)", "vars": [w, h, super::output::shape((u32::from(w), u32::from(h)))] })
        }
        None => size_json(&z),
    })
}

/// The choices a row's own go on with (`choicesFrom`), from this PC's capabilities; none for a list they do not carry.
fn list_choices(list: &str, caps: Option<&LsCapabilities>) -> Vec<J> {
    // (the mods' themes after the setting's own three, each by its own name: never translated)
    if list == "menuThemes" {
        return crate::themes::added_names().iter().map(|n| name_json(n)).collect();
    }
    let Some(c) = caps else { return Vec::new() };
    match list {
        "outputSizes" => c.sizes().iter().map(size_json).collect(),
        "monitors" => c.monitors().iter().map(|n| name_json(n)).collect(),
        "gpus" => c.gpus().iter().enumerate().map(|(i, n)| gpu_choice(i, n)).collect(),
        "audioOutputs" => c.outputs().iter().map(|n| name_json(n)).collect(),
        "microphones" => c.mics().iter().map(|n| name_json(n)).collect(),
        "reshadeFiles" => c.reshade_files().iter().map(|n| name_json(n)).collect(),
        // (every mod's presets, the game's own list: Longshot's own names are translated, another mod's are not)
        "reshadePresets" => {
            let installed = crate::reshade::installed();
            installed
                .presets
                .iter()
                .map(|p| {
                    let own = installed.packs.get(p.pack).is_some_and(|k| k.mod_id == crate::reshade::SYSTEM_MOD);
                    if own { text_json(&p.name) } else { name_json(&p.name) }
                })
                .collect()
        }
        // (the Aspect ratio's shapes past its own two, 2 on, each by its name: the monitor's shape, its value 1, is the
        // row's own choice, named by [`monitor_shape_choice`])
        "aspects" => c.aspects().into_iter().filter(|(_, own)| !own).map(|(shape, _)| name_json(&shape)).collect(),
        // (each language by its own name: never translated)
        "menuLanguages" => c.menu_langs().iter().map(|n| name_json(n)).collect(),
        // (the game's, then those the mods on add: the codec's values past the game's 16, api::game_languages; only
        // after all 16, or the mods' would take the game's places)
        "gameLanguages" => {
            let game = c.game_langs();
            let added = if game.len() == crate::game_languages::STOCK.len() {
                crate::game_languages::added()
            } else {
                Vec::new()
            };
            game.iter().map(|n| name_json(n)).chain(added.iter().map(|a| name_json(&a.lang.name))).collect()
        }
        "nfcTags" => c.nfc_tags().iter().map(|n| name_json(n)).collect(),
        _ => Vec::new(),
    }
}

/// The monitor's shape as the Aspect ratio names its value 1, `"21:9 (monitor's)"`.
fn monitor_choice(shape: &str) -> J {
    json!({ "key": "%s (monitor's)", "vars": [shape] })
}

/// The Aspect ratio's Monitor's shape by the shape of the monitor (the capabilities' `aspects`), `None` not known.
fn monitor_shape_choice(c: &LsCapabilities) -> Option<J> {
    c.aspects().into_iter().find(|(shape, own)| *own && !shape.is_empty()).map(|(shape, _)| monitor_choice(&shape))
}

/// The choices `list` (a row's `choicesFrom`) goes on with now, each as its English text (`"%ux%u"` with its numbers):
/// the control bridge's rows (longshot-game's menu.rs), which name a choice by its text.
#[must_use]
pub fn list_choice_texts(list: &str) -> Vec<String> {
    // (asked live: the bridge makes its lists again by the renderer's own generation, longshot-game's menu.rs
    // caps_generation, so a list a sample had not seen yet would be kept until the next change)
    let caps = link::capabilities();
    let mut out: Vec<String> = list_choices(list, caps.as_ref()).iter().map(plain_text).collect();
    // (the Output resolution's empty Custom, the list's last: no size to set, so past the bridge's range)
    if list == "outputSizes" && caps.as_ref().and_then(|c| c.sizes().last()).is_some_and(|z| z.custom != 0 && z.w == 0)
    {
        out.pop();
    }
    out
}

/// A text value (`{"key", "vars"}`) with its `%s`, `%u` and `%d` filled in from its vars, in order; `%%` a `%`.
fn plain_text(t: &J) -> String {
    let key = t.get("key").and_then(J::as_str).unwrap_or("");
    let mut vars = t.get("vars").and_then(J::as_array).into_iter().flatten();
    let mut out = String::with_capacity(key.len() + 8);
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('s' | 'u' | 'd') => {
                    chars.next();
                    match vars.next() {
                        Some(J::String(s)) => out.push_str(s),
                        Some(v) => out.push_str(&v.to_string()),
                        None => {}
                    }
                    continue;
                }
                Some('%') => {
                    chars.next();
                    out.push('%');
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

/// Whether a row's choices are this PC's: a list's (`choicesFrom`), or an own choice named by the PC (Display Hz,
/// the monitor's shape), so [`choices_of_in`] and the capabilities build them.
fn this_pcs_choices(r: &MenuRow) -> bool {
    r.native.choices_from.is_some() || matches!(r.key.as_str(), "frame_generation_target" | "ultrawide")
}

/// A row's choices, its own then its list's, then the chosen device while it is not connected (its last entry).
fn choices_of(r: &MenuRow, caps: Option<&LsCapabilities>) -> Vec<J> {
    let status = r.native.choices_from.as_ref().and_then(|_| link::status());
    choices_of_in(r, caps, status.as_ref())
}

/// [`choices_of`] from a status already read.
fn choices_of_in(r: &MenuRow, caps: Option<&LsCapabilities>, status: Option<&link::LsRendererStatus>) -> Vec<J> {
    let SettingKind::Choice { choices, .. } = &r.kind else { return Vec::new() };
    let mut out: Vec<J> = choices.iter().map(|c| text_json(c)).collect();
    if r.key == "frame_generation_target"
        && let Some(label) = caps.and_then(|c| crate::settings::facts::display_hz_choice(c.refresh_mhz))
        && let Some(first) = out.first_mut()
    {
        *first = label;
    }
    // (the Aspect ratio's Monitor's shape by the monitor's shape where it is known: "21:9 (monitor's)")
    if r.key == "ultrawide"
        && let Some(label) = caps.and_then(monitor_shape_choice)
        && let Some(own) = out.get_mut(1)
    {
        *own = label;
    }
    if let Some(list) = &r.native.choices_from {
        out.extend(list_choices(list, caps));
        if let Some(missing) = status.and_then(|s| missing_choice(list, s)) {
            out.push(missing);
        }
    }
    out
}

/// The chosen device of `list` while it is not connected (the renderer's status says so), by the name the options file
/// keeps, as the old rows named it; `None` while it is.
fn missing_choice(list: &str, s: &link::LsRendererStatus) -> Option<J> {
    let (bit, name, fallback) = match list {
        "audioOutputs" => (link::ROW_OUTPUT_MISSING, "audio_output_device_name", Some("Selected output")),
        "monitors" => (link::ROW_MONITOR_MISSING, "fullscreen_monitor_name", Some("Selected monitor")),
        "microphones" => (link::ROW_MIC_MISSING, "microphone_device", None),
        _ => return None,
    };
    (s.row_bits & bit != 0)
        .then(|| not_connected(crate::settings::service::options_line(name).unwrap_or_default().trim_end(), fallback))
}

/// A chosen device that is not connected, as its row's last entry: its saved name (else `fallback`, "Selected
/// output"), then " (not connected)".
fn not_connected(name: &str, fallback: Option<&str>) -> J {
    let name = match (name.is_empty(), fallback) {
        (true, Some(f)) => text_json(f),
        _ => json!({ "key": "%s", "vars": [name] }),
    };
    json!({ "key": "%s%s", "vars": [name, text_json(" (not connected)")] })
}

/// A GPU of the list by its index and name (`"0: NVIDIA GeForce RTX 3090"`), `Device N` when it has none.
fn gpu_choice(i: usize, name: &str) -> J {
    if name.is_empty() {
        json!({ "key": "%d: Device %d", "vars": [i, i] })
    } else {
        json!({ "key": "%d: %s", "vars": [i, name] })
    }
}

/// A row's whole number as the options file and the menu hold it.
fn int_of_value(v: &SettingValue) -> i64 {
    match v {
        SettingValue::Bool(b) => i64::from(*b),
        SettingValue::Int(i) => *i,
        #[allow(clippy::cast_possible_truncation, reason = "a row's number, far within i64")]
        SettingValue::Number(n) => n.round() as i64,
        _ => 0,
    }
}

/// The decimals of a number row's bounds and step that [`per_unit`] makes whole, at most.
const PER_UNIT_DECIMALS: i32 = 4;

/// The menu's whole numbers in one of a number row's: 10 to the fewest decimals (at most 4) that write its bounds and
/// its step as whole numbers of the menu's, whatever its `displayScale` (which the menu is given over this, with up to 4
/// decimals more than a mod's own may have: ui's `SCALE_DECIMALS`), so a slider of 0.5 steps is set as one of whole numbers
/// is (in tenths, 0 to 10 by 5); 1 for every other row, and for a number no such scale holds. The game's list of rows
/// for the C (the control bridge's, the bug report's) has the same.
#[must_use]
pub fn per_unit(r: &MenuRow) -> f64 {
    let SettingKind::Number { lo, hi, step } = r.kind else { return 1.0 };
    (0..=PER_UNIT_DECIMALS)
        .map(|d| 10f64.powi(d))
        .find(|u| {
            let whole = |v: f64| (v * u - (v * u).round()).abs() < 1e-6 && (v * u).abs() <= f64::from(i32::MAX);
            whole(lo) && whole(hi) && whole(step)
        })
        .unwrap_or(1.0)
}

/// A row's value as the menu's whole number: a number's in its [`per_unit`]s, any other's as the options file holds it.
#[must_use]
pub fn menu_int(r: &MenuRow, v: &SettingValue) -> i64 {
    match v {
        #[allow(clippy::cast_possible_truncation, reason = "a row's number, far within i64")]
        SettingValue::Number(n) => (n * per_unit(r)).round() as i64,
        _ => int_of_value(v),
    }
}

/// A number row's value for the menu's whole number `v`: the nearest double to its decimal (3 tenths is `0.3`, never
/// `0.30000000000000004`: a quotient of two exact numbers is rounded once).
#[allow(clippy::cast_precision_loss, reason = "a whole number the menu set, far within f64's")]
#[must_use]
pub fn menu_number(r: &MenuRow, v: i64) -> f64 {
    v as f64 / per_unit(r)
}

/// A row's `displayScale` for the menu's whole numbers: a number's own scale over its [`per_unit`].
fn menu_scale(r: &MenuRow) -> Option<f64> {
    let u = per_unit(r);
    if u == 1.0 { r.format.scale } else { Some(r.format.scale.unwrap_or(1.0) / u) }
}

/// A service row's whole-number range, step and default as the options file holds them (a choice's `first` plus its
/// index; a number's in its [`per_unit`]s): `(lo, hi, step, default)`. A choice's `n` is how many choices it has (its
/// list's too).
fn numbers_of(r: &MenuRow, n: usize) -> (i64, i64, i64, i64) {
    let first = r.native.first;
    let int = int_of_value;
    match &r.kind {
        SettingKind::Toggle => (0, 1, 1, int(&r.default)),
        SettingKind::Choice { .. } => {
            let n = i64::try_from(n).unwrap_or(i64::MAX).saturating_sub(1).max(0);
            (first, first.saturating_add(n), 1, first.saturating_add(int(&r.default)))
        }
        SettingKind::Slider { lo, hi, step } => (*lo, *hi, (*step).max(1), int(&r.default)),
        #[allow(clippy::cast_possible_truncation, reason = "a row's number, far within i64")]
        SettingKind::Number { lo, hi, step } => {
            let u = per_unit(r);
            let at = |v: f64| (v * u).round() as i64;
            (at(*lo), at(*hi), at(*step).max(1), menu_int(r, &r.default))
        }
        // (a binding's gamepad inputs: none, then each of the host's)
        SettingKind::Binding { .. } => (-1, i64::from(hb::PAD_N) - 1, 1, 1),
        _ => (0, 0, 1, 0),
    }
}

/// A slider's presets as the menu reads them (`"presets"`): each its label's, its value (the menu's whole number) and
/// its hint's text, as `text` gives a text.
fn presets_json(r: &MenuRow, text: impl Fn(&str) -> J) -> J {
    #[allow(clippy::cast_precision_loss, reason = "a preset's whole number, far within f64's")]
    let at = |v: i64| menu_int(r, &SettingValue::Number(v as f64));
    J::Array(
        r.native
            .presets
            .iter()
            .map(|p| json!({ "label": text(&p.label), "value": at(p.value), "hint": text(&p.hint) }))
            .collect(),
    )
}

/// A settings service's row as the mod reads its declaration, each text still a `{ key, vars }` to translate (`caps`:
/// the lists its choices go on with): the tests'.
#[cfg(test)]
fn service_decl_json(r: &MenuRow, caps: Option<&LsCapabilities>) -> J {
    let status = r.native.choices_from.as_ref().and_then(|_| link::status());
    service_decl_said(r, caps, status.as_ref(), &|t: &str| text_json(t), &J::clone)
}

/// The top a row's values stop at on this PC (`"choiceTop"`), `None` for none.
fn top_of(r: &MenuRow) -> Option<i64> {
    r.native.choice_top.as_ref()?;
    top_in(r, caps().as_deref())
}

/// [`top_of`] from capabilities read already (the declarations' read: one capabilities read for all its rows).
fn top_in(r: &MenuRow, caps: Option<&LsCapabilities>) -> Option<i64> {
    let name = r.native.choice_top.as_deref()?;
    let (most, refresh_mhz) = caps.map_or((0, 0), |c| (i64::from(c.fg_maker_most), c.refresh_mhz));
    crate::settings::decl::choice_top(name, most, refresh_mhz)
}

/// A row's values in the order the menu lists them (`"shownOrder"`): its declaration's, or the Output resolution's
/// ([`output_sizes_order`]).
fn shown_order(r: &MenuRow, caps: Option<&LsCapabilities>) -> Vec<i64> {
    output_sizes_order(r, caps).map_or_else(
        || r.native.shown_order.iter().map(|i| i.saturating_add(r.native.first)).collect(),
        |(order, _)| order,
    )
}

/// The Output resolution's values (a row whose choices go on with `outputSizes`) in the order its list shows them, and
/// the one no set takes: Custom first, then the most pixels first (the wider first at as many), the game's own (the
/// row's own choice, 2048x1152) among them by its size; of the sizes that make one picture, the one whose own size it is
/// first (else the smallest): the menu lists each picture once by its text, every size still settable. An empty Custom
/// (no size yet) is no value to set: the menu offers it to type one. `None` for another row or no capabilities.
fn output_sizes_order(r: &MenuRow, caps: Option<&LsCapabilities>) -> Option<(Vec<i64>, Vec<i64>)> {
    if r.native.choices_from.as_deref() != Some("outputSizes") {
        return None;
    }
    let c = caps?;
    let SettingKind::Choice { choices, .. } = &r.kind else { return None };
    let own = i64::try_from(choices.len()).ok()?;
    let px = |(w, h): Size| u64::from(w) * u64::from(h);
    let mut entries: Vec<SizeEntry> = (0..own)
        .map(|i| SizeEntry {
            value: r.native.first + i,
            picture: super::output::GAME,
            size: super::output::GAME,
            custom: false,
        })
        .collect();
    for (i, z) in c.sizes().iter().enumerate() {
        let size = (u32::from(z.w), u32::from(z.h));
        entries.push(SizeEntry {
            value: r.native.first + own + i64::try_from(i).ok()?,
            picture: if z.picture_w != 0 { (u32::from(z.picture_w), u32::from(z.picture_h)) } else { size },
            size,
            custom: z.custom != 0,
        });
    }
    entries.sort_by(|a, b| {
        b.custom
            .cmp(&a.custom)
            .then(px(b.picture).cmp(&px(a.picture)))
            .then(b.picture.0.cmp(&a.picture.0))
            .then((a.size != a.picture).cmp(&(b.size != b.picture)))
            .then(px(a.size).cmp(&px(b.size)))
            .then(a.value.cmp(&b.value))
    });
    let empty = entries.iter().filter(|e| e.custom && e.size.0 == 0).map(|e| e.value).collect();
    Some((entries.iter().map(|e| e.value).collect(), empty))
}

/// A width and a height, pixels.
type Size = (u32, u32);

/// An Output resolution entry as [`output_sizes_order`] ranks it: its value, the picture it makes, its own size, and
/// whether it is Custom.
struct SizeEntry {
    value: i64,
    picture: Size,
    size: Size,
    custom: bool,
}

/// A row's values shown only, never picked: its declaration's (`"notPickable"`), then each choice whose capability
/// (`"choiceNeeds"`) this PC or build has not (an upscaler the GPU, the driver or the build cannot run), so the menu lists
/// such a choice only while it is the value (a saved one: shown by its name, its hint saying why it does not run), and
/// the Output resolution's empty Custom ([`output_sizes_order`]). With no capabilities yet, every choice is offered.
/// The values and the saved settings keep their numbers.
fn not_pickable(r: &MenuRow, caps: Option<&LsCapabilities>) -> Vec<i64> {
    let mut out = r.native.not_pickable.clone();
    if let Some((_, left_out)) = output_sizes_order(r, caps) {
        let more: Vec<i64> = left_out.into_iter().filter(|v| !out.contains(v)).collect();
        out.extend(more);
    }
    if let Some(c) = caps {
        for (i, need) in r.native.choice_needs.iter().enumerate() {
            let v = i64::try_from(i).unwrap_or(i64::MAX).saturating_add(r.native.first);
            if !need.is_empty() && !c.has(need) && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// Whether a row takes `v` from a set: not one of its values shown only ([`not_pickable`]), nor past its top.
fn pickable(r: &MenuRow, v: i64) -> bool {
    !not_pickable(r, caps().as_deref()).contains(&v) && top_of(r).is_none_or(|t| v <= t)
}

/// A settings service's row as the mod reads its declaration, each text as `say_lit` gives a plain key and `say_j` a
/// `{ key, vars }` object (the mod's words: no `{ key, vars }` maps made only to be replaced in `Services::said`).
fn service_decl_said(
    r: &MenuRow,
    caps: Option<&LsCapabilities>,
    status: Option<&link::LsRendererStatus>,
    say_lit: &impl Fn(&str) -> J,
    say_j: &impl Fn(&J) -> J,
) -> J {
    let choices: Vec<J> = match &r.kind {
        SettingKind::Choice { choices, .. } if !this_pcs_choices(r) => choices.iter().map(|c| say_lit(c)).collect(),
        SettingKind::Choice { .. } => choices_of_in(r, caps, status).iter().map(say_j).collect(),
        _ => Vec::new(),
    };
    let (lo, hi, step, default) = numbers_of(r, choices.len());
    let hi = top_in(r, caps).map_or(hi, |t| hi.min(t).max(lo));
    let unit = match &r.kind {
        // (a row whose values' texts are the game's own words: none, so the menu asks for them, `texts`)
        SettingKind::Slider { .. } if !r.native.text_when.is_empty() => None,
        SettingKind::Slider { .. } | SettingKind::Number { .. } => Some(r.format.unit.to_string()),
        _ => None,
    };
    let none = || J::String(String::new());
    let verb = r.native.verb.as_deref().map_or_else(none, say_lit);
    let confirm = r.native.confirm.as_deref().map_or_else(none, say_lit);
    let hints = matches!(&r.kind, SettingKind::Choice { hints, .. } if !hints.is_empty()) || r.restart;
    let choice_hints: Vec<J> = match &r.kind {
        SettingKind::Choice { hints, .. } => hints.iter().map(|h| say_lit(h)).collect(),
        _ => Vec::new(),
    };
    // (built field by field, each value moved in: `json!` would serialise each of them again, most of the call)
    let headings: Vec<J> = r
        .native
        .headings
        .iter()
        .map(|(label, first)| {
            obj([("label", say_lit(label)), ("first", J::from(first.saturating_add(r.native.first)))])
        })
        .collect();
    let shown_order: Vec<J> = shown_order(r, caps).into_iter().map(J::from).collect();
    let flags = obj([
        ("restart", J::Bool(r.restart)),
        ("presetExempt", J::Bool(r.preset_exempt)),
        ("stopsAtEnds", J::Bool(r.native.stops_at_ends)),
        ("wraps", J::Bool(r.native.wraps)),
        ("commitOnRelease", J::Bool(r.native.commit_on_release)),
        ("hints", J::Bool(hints)),
        ("game", J::Bool(!AREA_MODS.contains(&r.mod_id.as_str()))),
    ]);
    obj([
        ("key", J::String(r.key.to_string())),
        ("page", J::String(r.section.tab.to_string())),
        ("section", serde_json::to_value(&r.section.heading).unwrap_or(J::Null)),
        ("kind", serde_json::to_value(kind_name_of(&r.kind)).unwrap_or(J::Null)),
        ("label", say_lit(&r.label)),
        ("help", say_lit(&r.help)),
        ("lo", J::from(lo)),
        ("hi", J::from(hi)),
        ("step", J::from(step)),
        ("default", J::from(default)),
        ("choices", J::Array(choices)),
        ("choiceHints", J::Array(choice_hints)),
        ("opens", J::String(String::new())),
        ("verb", verb),
        ("confirm", confirm),
        ("unit", unit.map_or(J::Null, J::String)),
        ("picks", J::String(r.native.picks.as_deref().unwrap_or("").to_owned())),
        ("headings", J::Array(headings)),
        ("displayScale", serde_json::to_value(menu_scale(r)).unwrap_or(J::Null)),
        ("mod", serde_json::to_value(&r.mod_id).unwrap_or(J::Null)),
        ("after", serde_json::to_value(&r.section.after).unwrap_or(J::Null)),
        ("before", serde_json::to_value(&r.section.before).unwrap_or(J::Null)),
        ("order", serde_json::to_value(r.section.order).unwrap_or(J::Null)),
        ("notPickable", serde_json::to_value(not_pickable(r, caps)).unwrap_or(J::Null)),
        ("shownOrder", J::Array(shown_order)),
        ("presets", presets_json(r, say_lit)),
        ("flags", flags),
    ])
}

/// A hasher fed as text is written to it ([`std::fmt::Write`]), with no `String` made.
struct HashWrite<'a, H: std::hash::Hasher>(&'a mut H);

impl<H: std::hash::Hasher> std::fmt::Write for HashWrite<'_, H> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// An object of `fields`, each value moved in.
fn obj<const N: usize>(fields: [(&str, J); N]) -> J {
    J::Object(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The declarations `decls` answers: the settings service's placed rows, then the Play recording page's, each whose key
/// is one of `keys` or whose page is one of `pages`, in that order, every field already worded for `id`.
fn read_decls_said(
    rows: &[MenuRow],
    keys: &[String],
    pages: &[String],
    caps: Option<&LsCapabilities>,
    say_lit: impl Fn(&str) -> String,
    say_j: impl Fn(&J) -> String,
    said_rec: impl Fn(J) -> J,
) -> Vec<J> {
    let wanted = |key: &str, page: &str| keys.iter().any(|k| k == key) || pages.iter().any(|p| p == page);
    let status = link::status();
    let mut list: Vec<J> = rows
        .iter()
        .filter(|r| placed(r) && wanted(&r.key, &r.section.tab))
        .map(|r| {
            service_decl_said(r, caps, status.as_ref(), &|t: &str| J::String(say_lit(t)), &|t: &J| J::String(say_j(t)))
        })
        .collect();
    if pages.iter().any(|p| p == "recordings") || keys.iter().any(|k| super::recordings::owns(k)) {
        list.extend(
            super::recordings::decls()
                .into_iter()
                .filter(|d| wanted(d["key"].as_str().unwrap_or(""), d["page"].as_str().unwrap_or("")))
                .map(said_rec),
        );
    }
    list
}

/// A list argument of strings, at most [`KEYS_MAX`].
fn strings_of(v: &Json, what: &str) -> ApiResult<Vec<String>> {
    list_of(v, what)?
        .into_iter()
        .map(|k| match k {
            J::String(s) => Ok(s),
            _ => Err(ApiError::argument(format!("{what}: each a string"))),
        })
        .collect()
}

/// A change of a row its mod locked, refused: why, as its row says.
fn locked(r: &MenuRow) -> ApiError {
    ApiError::settings_host("locked", r.locked.clone())
}

/// A list argument of strings or numbers, at most [`KEYS_MAX`].
fn list_of(v: &Json, what: &str) -> ApiResult<Vec<J>> {
    match v.to_value()? {
        J::Array(a) if a.len() <= KEYS_MAX => Ok(a),
        J::Array(a) => Err(ApiError::argument(format!("{what}: {} of them, at most {KEYS_MAX}", a.len()))),
        _ => Err(ApiError::argument(format!("{what}: a list"))),
    }
}

/// A value from a number the mod gave (a whole number in `i32`).
fn int_of(v: &J) -> Option<i32> {
    v.as_i64().and_then(|n| i32::try_from(n).ok())
}

/// A renderer's answer to a set as the Promise settles.
fn settle_set(r: i32, key: &str, promise: Promise) {
    match r {
        1 => promise.resolve(Value::Bool(true)),
        0 => promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\"."))),
        -1 => promise.reject(ApiError::settings_host("fixed", "This setting is fixed on this PC.")),
        -3 => promise.reject(ApiError::settings_host("taken", "Another control uses that input: ask first.")),
        _ => promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value.")),
    }
}

/// An input of a binding's slot as the renderer's code: a gamepad's by its code, a key by its name, the toggle 0 or 1;
/// `Ok(None)` clears the slot.
fn input_code(slot: i64, input: &Json) -> ApiResult<(u16, Option<u16>)> {
    let slot = u16::try_from(slot)
        .ok()
        .filter(|s| *s <= bind::TOGGLE)
        .ok_or_else(|| ApiError::argument(format!("slot {slot}: 0 to {}", bind::TOGGLE)))?;
    let code = match input.to_value()? {
        J::Null => None,
        J::String(name) if bind::KEY.contains(&slot) => {
            let vk = host_sys::input::key_vk(&name)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| ApiError::argument(format!("{name:?} is no key's name (a Keybind's: \"F6\", \"A\")")))?;
            // (the game reads its controls' keys held: the wheel's notches are only pressed, a mod's action's alone)
            if key_names::press_only(vk) {
                return Err(ApiError::argument(format!("{name:?}: a control's key is held, and the wheel never is")));
            }
            Some(vk)
        }
        // (a gamepad's input by its place's name, as a one-input pad Keybind writes it: "south", "l", "gl"; an ocarina
        // note's a way of the right stick too, "rsUp", which the binding then takes only for a note, binds::pad_takes)
        J::String(name) if bind::PAD.contains(&slot) => Some(
            binds::chord::parse_of(&name, [0; 4], binds::chord::NOTE_INPUTS)
                .map(|c| c.all)
                .filter(|m| m.count_ones() == 1)
                .map(u32::trailing_zeros)
                .filter(|c| i32::try_from(*c).is_ok_and(|c| c < hb::PAD_N || hb::RS_WAYS.contains(&c)))
                .and_then(|c| u16::try_from(c).ok())
                .ok_or_else(|| {
                    ApiError::argument(format!(
                        "{name:?} is no gamepad input a control takes (\"south\", \"l\"; a note's \"rsUp\")"
                    ))
                })?,
        ),
        J::Bool(on) if slot == bind::TOGGLE => Some(u16::from(on)),
        J::Number(n) if !bind::KEY.contains(&slot) => Some(
            n.as_u64()
                .and_then(|c| u16::try_from(c).ok())
                .filter(|c| *c != 0xFFFF)
                .ok_or_else(|| ApiError::argument(format!("input {n}: a whole number, 0 to 65534")))?,
        ),
        _ => {
            return Err(ApiError::argument(
                "input: a gamepad's code or input's name (slots 0 and 1), a key's name (2 and 3), 0 or 1 (4), or null",
            ));
        }
    };
    Ok((slot, code))
}

/// A key's name as a text: its own (`"F7"`), `Key %d` for one with none, `None` for no key.
fn key_text(vk: i32) -> J {
    if vk <= 0 {
        return json!({ "key": "None", "vars": [] });
    }
    hb::key_name(vk).map_or_else(|| json!({ "key": "Key %d", "vars": [vk] }), |n| json!({ "key": n, "vars": [] }))
}

/// A binding's state as the mod reads it, from the host's inputs (`host_sys::bindings`) and its setting's row (its
/// Toggle's value and default; none: off, Sprint's on), with the gamepad's inputs named for the prompt face and paddles
/// named for the controller used last.
fn binding_json(r: Option<&MenuRow>, button: i32, face: i32, switch2_pro: bool) -> J {
    let (pad, toggle) = (hb::has_pad(button), hb::has_toggle(button));
    let lit = |t: &str| json!({ "key": t, "vars": [] });
    let pads =
        pad.then(|| [0, 1].map(|slot| lit(hb::pad_name(hb::binding(hb::Set::Pad, button, slot), face, switch2_pro))));
    let keys = [0, 1].map(|slot| key_text(hb::binding(hb::Set::Key, button, slot)));
    let on = r.map_or(button == hb::SPRINT, |r| r.value == SettingValue::Bool(true));
    let default = r.map_or(button == hb::SPRINT, |r| r.default == SettingValue::Bool(true));
    // (None first, its code null: a gamepad slot can be left unbound, and one that is shows None, not the first button;
    // an ocarina note's the right stick's ways last)
    let inputs: Vec<J> = if pad {
        std::iter::once(json!({ "code": null, "name": lit("None") }))
            .chain(
                (0..hb::PAD_N)
                    .chain(hb::RS_WAYS)
                    .filter(|&c| hb::pad_takes(button, c))
                    .map(|c| json!({ "code": c, "name": lit(hb::pad_name(c, face, switch2_pro)) })),
            )
            .collect()
    } else {
        Vec::new()
    };
    json!({ "pad": pads, "keys": keys, "toggle": toggle.then(|| lit(if on { "On" } else { "Off" })),
        "isDefault": hb::is_default(button) && (!toggle || on == default), "inputs": inputs })
}

/// A binding's row's text: its inputs' names (its gamepad's two, then its keys), tab-separated, each a text key of
/// its own (the menu mod looks each up), so the row's state moves on when the host's inputs do and its line is drawn
/// again. Last, with a gamepad's, the names its choices give the first button and the first paddle: a controller that
/// names them otherwise changes the choices of a row bound to neither too.
fn binding_text(button: i32, face: i32, switch2_pro: bool) -> String {
    let pads = hb::has_pad(button)
        .then(|| [0, 1].map(|slot| hb::pad_name(hb::binding(hb::Set::Pad, button, slot), face, switch2_pro)));
    let keys = [0, 1].map(|slot| match hb::binding(hb::Set::Key, button, slot) {
        vk if vk <= 0 => "None".to_owned(),
        vk => hb::key_name(vk).unwrap_or_else(|| format!("Key {vk}")),
    });
    let offered = hb::has_pad(button).then(|| [0, hb::PADDLE].map(|code| hb::pad_name(code, face, switch2_pro)));
    let pads = pads.into_iter().flatten().map(str::to_owned);
    pads.chain(keys).chain(offered.into_iter().flatten().map(str::to_owned)).collect::<Vec<_>>().join("\t")
}

/// A binding's question before `code` goes to its slot (`"F7 is used by Jump."`: the input, then the controls that use
/// it, each its name: [`hb::LABELS`]), `""` when no other control uses it.
fn binding_question(button: i32, slot: u16, code: Option<u16>, face: i32, switch2_pro: bool) -> J {
    let none = json!({ "key": "", "vars": [] });
    let Some(code) = code.map(i32::from) else { return none };
    let set = if bind::PAD.contains(&slot) {
        hb::Set::Pad
    } else if bind::KEY.contains(&slot) {
        hb::Set::Key
    } else {
        return none;
    };
    let conflicts = hb::conflicts(set, button, i32::from(slot & 1), code);
    let mut names: Option<J> = None;
    for b in (0..64).filter(|b| conflicts >> b & 1 != 0) {
        let Some(name) = usize::try_from(b).ok().and_then(|i| hb::LABELS.get(i)) else { continue };
        let one = json!({ "key": name, "vars": [] });
        names = Some(match names {
            None => json!({ "key": "%s", "vars": [one] }),
            Some(before) => json!({ "key": "%s, %s", "vars": [before, one] }),
        });
    }
    let Some(names) = names else { return none };
    let input = match set {
        hb::Set::Pad => json!({ "key": hb::pad_name(code, face, switch2_pro), "vars": [] }),
        hb::Set::Key => key_text(code),
    };
    json!({ "key": "%s is used by %s.", "vars": [input, names] })
}

/// A settings service's row's state as the mod reads it: its value as the options file holds it (a choice's `first`
/// plus its index), shown as its `shownIf` and its capability (`needs`) say, its value's text, a choice's hint (and
/// "Takes effect after a restart" when `pending` says so), and why it is locked: its mod's reason, else this PC's.
#[cfg(test)]
fn service_state_json(r: &MenuRow, caps: Option<&LsCapabilities>, pending: bool) -> J {
    let status = r.native.choices_from.as_ref().and_then(|_| link::status());
    service_state_json_in(r, caps, status.as_ref(), pending)
}

/// [`service_state_json`] from a status already read.
fn service_state_json_in(
    r: &MenuRow,
    caps: Option<&LsCapabilities>,
    status: Option<&link::LsRendererStatus>,
    pending: bool,
) -> J {
    let index = menu_int(r, &r.value);
    let choice = matches!(r.kind, SettingKind::Choice { .. });
    let value = if choice { index.saturating_add(r.native.first) } else { index };
    let mut hint = match &r.kind {
        SettingKind::Choice { hints, .. } => {
            text_json(usize::try_from(index).ok().and_then(|i| hints.get(i)).copied().unwrap_or(""))
        }
        _ => text_json(""),
    };
    // (an upscaler's choice this PC does not run: why, as the renderer says it)
    if let (Some(c), Some(need)) = (caps, usize::try_from(index).ok().and_then(|i| r.native.choice_needs.get(i))) {
        let vendor = match need.as_str() {
            "dlss" => Some(0),
            "fsr3" | "fsr4" => Some(1),
            "xess" => Some(2),
            _ => None,
        };
        if !need.is_empty()
            && !c.has(need)
            && let Some(why) = vendor.map(|v| c.upscaler_why()[v].clone()).filter(|w| !w.is_empty())
        {
            hint = text_json(&why);
        }
    }
    if pending {
        hint = if hint["key"] == "" {
            text_json("Takes effect after a restart")
        } else {
            json!({ "key": "%s\n\n%s", "vars": [hint, text_json("Takes effect after a restart")] })
        };
    }
    let text = if let SettingKind::Choice { choices, .. } = &r.kind {
        usize::try_from(index)
            .ok()
            .and_then(|i| {
                if !this_pcs_choices(r) {
                    choices.get(i).map(|c| text_json(c))
                } else {
                    choices_of_in(r, caps, status).get(i).cloned()
                }
            })
            .unwrap_or_else(|| text_json(&r.text))
    } else if let SettingValue::Keybind { key, .. } = &r.value {
        // (a keybind's key's name as its Keybind takes it, `""` none)
        text_json(key.as_deref().unwrap_or(""))
    } else {
        text_json(&r.text)
    };
    let shown = r.shown && r.native.needs.as_deref().is_none_or(|n| caps.is_some_and(|c| c.has(n)));
    let locked = if r.locked.is_empty() {
        caps.and_then(|c| c.locked().into_iter().find(|(k, _)| *k == r.key)).map_or(String::new(), |(_, why)| why)
    } else {
        r.locked.clone()
    };
    let mut row = json!({ "value": value, "shown": shown, "fixed": false, "text": text, "hint": hint,
        "locked": text_json(&locked) });
    // (a preset's row, its option's values changed since: "<option> (changed)")
    if r.preset_changed
        && let J::Object(o) = &mut row
    {
        o.insert("presetChanged".to_owned(), J::Bool(true));
    }
    // (a keybind's controller button or chord, binds::chord's names, `""` none)
    if let SettingValue::Keybind { pad, .. } = &r.value
        && let J::Object(o) = &mut row
    {
        o.insert("pad".to_owned(), J::String(pad.clone().unwrap_or_default()));
    }
    row
}

/// A settings service's row's value for the renderer's number `v` (a choice's `first` plus its index), `None` for one
/// it does not take.
fn service_value(r: &MenuRow, v: i64) -> Option<SettingValue> {
    Some(match &r.kind {
        SettingKind::Toggle | SettingKind::Binding { .. } => SettingValue::Bool(v != 0),
        SettingKind::Choice { .. } => {
            let i = v.checked_sub(r.native.first)?;
            let n = choices_of(r, caps().as_deref()).len();
            (0..i64::try_from(n).ok()?).contains(&i).then_some(SettingValue::Int(i))?
        }
        SettingKind::Slider { .. } => SettingValue::Int(v),
        SettingKind::Number { .. } => SettingValue::Number(menu_number(r, v)),
        SettingKind::Button => SettingValue::None,
        // (a keybind's key is put by its name, `put_text`; a set puts its default back, its Delete)
        SettingKind::Keybind => r.default.clone(),
        _ => return None,
    })
}

/// The text of a settings service's row's value `v` (as the options file holds it), as its row shows it before its
/// `textWhen`.
#[cfg(test)]
fn service_text(r: &MenuRow, v: i64, caps: Option<&LsCapabilities>) -> J {
    let choices = matches!(r.kind, SettingKind::Choice { .. }).then(|| choices_of(r, caps));
    service_text_with_choices(r, v, choices.as_deref())
}

/// [`service_text`] with a `Choice` row's choices pre-built once across a `texts()` call.
fn service_text_with_choices(r: &MenuRow, v: i64, choices: Option<&[J]>) -> J {
    match &r.kind {
        SettingKind::Toggle | SettingKind::Binding { .. } => text_json(if v != 0 { "On" } else { "Off" }),
        SettingKind::Choice { .. } => usize::try_from(v.saturating_sub(r.native.first))
            .ok()
            .and_then(|i| choices.and_then(|c| c.get(i)).cloned())
            .unwrap_or_else(|| text_json("")),
        SettingKind::Slider { .. } | SettingKind::Number { .. } => {
            text_json(&r.format.value_text(menu_number(r, v), menu_int(r, &r.default) == v))
        }
        _ => text_json(""),
    }
}

/// An output size's `WxH` for `output_res`'s value `v` (the game's own: none).
fn size_of_value(r: &MenuRow, v: i64) -> Option<(u32, u32)> {
    let own = match &r.kind {
        SettingKind::Choice { choices, .. } => i64::try_from(choices.len()).ok()?,
        _ => return None,
    };
    let i = usize::try_from(v.checked_sub(r.native.first)?.checked_sub(own)?).ok()?;
    let caps = caps()?;
    // (an empty Custom: no size)
    let z = caps.sizes().get(i).filter(|z| z.w != 0)?;
    Some((u32::from(z.w), u32::from(z.h)))
}

/// The renderer's status as the mod reads it (`status`): its question waiting, the Output resolution preview's seconds
/// left, the microphone test, the upscaler running, whether the menu is open.
#[must_use]
pub fn status_json(s: Option<&host_sys::settings_link::LsRendererStatus>) -> J {
    let question = match s.map_or(0, |s| s.question) {
        1 => "restart",
        2 => "keep",
        _ => "",
    };
    json!({
        "question": question,
        "previewSeconds": s.map_or(0, |s| s.preview_seconds.max(0)),
        "mic": {
            "state": s.map_or(0, |s| s.mic_state),
            "levels": s.map_or([0, 0], |s| [s.mic_levels[0].clamp(0, 1000), s.mic_levels[1].clamp(0, 1000)]),
        },
        "upscaler": s.and_then(|s| upscaler_id(s.upscaler)),
        "runningUpscaler": s.and_then(|s| (s.running_upscaler > 0).then(|| s.running_upscaler - 1)),
        "menuOpen": host_sys::settings_link::menu_open(),
        // (the Command palette keybind's presses that opened the menu: at a new one it shows the palette)
        "palette": super::menu_input::palette_opened(),
    })
}

/// The vendor's upscaler running, by the status's number (`HOS_UPSCALER_*`: 1 DLSS, 2 FSR, 3 XeSS), as
/// `SettingsHostUpscaler` names it.
fn upscaler_id(n: u8) -> Option<&'static str> {
    match n {
        1 => Some("dlss"),
        2 => Some("fsr"),
        3 => Some("xess"),
        _ => None,
    }
}

impl Services {
    /// The settings service's rows now.
    fn menu_rows(&self) -> Arc<Vec<MenuRow>> {
        self.settings.borrow().menu().rows()
    }

    /// The controller the gamepad's inputs are named on: the Button prompts setting's, Auto the host's face.
    fn prompt_face(&self) -> i32 {
        let frame = self.frame_no.get();
        if let Some((f, face)) = self.settings_host.borrow().face_kept
            && f == frame
        {
            return face;
        }
        let face = self.prompt_face_now();
        self.settings_host.borrow_mut().face_kept = Some((frame, face));
        face
    }

    /// Whether the controller used last is a Switch 2 Pro Controller, one answer a frame: the controllers are polled on
    /// a thread of their own, and a step's fact and the rows it builds must name the same one.
    fn switch2_pro(&self) -> bool {
        let frame = self.frame_no.get();
        if let Some((f, yes)) = self.settings_host.borrow().switch2_pro_kept
            && f == frame
        {
            return yes;
        }
        let yes = hb::switch2_pro_used();
        self.settings_host.borrow_mut().switch2_pro_kept = Some((frame, yes));
        yes
    }

    /// [`Self::prompt_face`] worked out.
    fn prompt_face_now(&self) -> i32 {
        // (Button prompts applies at the next start: the face this run shows is the start's choice)
        let at_start = self.hosts().at_start.as_ref().and_then(|a| a.int_at_start("button_prompts"));
        let prompts = at_start.unwrap_or_else(|| {
            self.service_row("button_prompts").map_or(0, |r| match r.value {
                SettingValue::Int(i) => i,
                _ => 0,
            })
        });
        hb::prompt_face(prompts)
    }

    /// The settings a restart applies (`status().restart`): the keys of the placed native settings that take a restart
    /// and hold another value than at the start, in the menu's order, then `"mods"` when the mods changed.
    fn restart_pending(&self) -> Vec<String> {
        let key = (
            self.frame_no.get(),
            self.hosts().at_start.as_ref().and_then(|a| a.revision()),
            self.settings_host.borrow().flow.clone(),
        );
        if let Some((k, v)) = self.settings_host.borrow().pending_kept.as_ref()
            && *k == key
        {
            return v.clone();
        }
        let out = self.restart_pending_now();
        self.settings_host.borrow_mut().pending_kept = Some((key, out.clone()));
        out
    }

    /// [`Self::restart_pending`] worked out.
    fn restart_pending_now(&self) -> Vec<String> {
        let Some(at) = self.hosts().at_start.clone() else { return Vec::new() };
        // (every placed setting that takes a restart, a mod's too (Skip title screen), as the renderer's question asked
        // for each of its rows that did)
        let rows = self.menu_rows();
        // (the options file's lines are compared only when a setting or the rows changed: not each frame)
        let key = at.revision().map(|r| (r, SameRows(Arc::clone(&rows))));
        let memo = key.as_ref().and_then(|k| {
            self.settings_host.borrow().changed_memo.as_ref().filter(|(was, _)| *was == *k).map(|(_, v)| v.clone())
        });
        let mut out = memo.unwrap_or_else(|| {
            let index = RowIndex::of(&rows);
            let keys: Vec<&str> = index.restart.iter().map(String::as_str).collect();
            let changed = at.changed_since_start(&keys);
            // (kept only when no change came in while it was worked out: another thread's setting, published after
            // the revision was read, would be in the next revision, not in this answer)
            if let Some(k) = key.clone()
                && at.revision() == Some(k.0)
            {
                self.settings_host.borrow_mut().changed_memo = Some((k, changed.clone()));
            }
            changed
        });
        // (a kept preview's size runs now: not one a restart applies)
        if let Some((started, now)) = at.output_sizes()
            && self.settings_host.borrow().flow.running(started) == now
        {
            out.retain(|k| k != "output_res");
        }
        // (the rows whose restart the renderer says (`restartWhen`), #2748: Frame generation where the replay's queue's
        // priority follows it, Frame generation by where NVIDIA Streamline would start or stop, before Vulkan)
        let index = RowIndex::of(&rows);
        let status = link::status();
        let caps = caps();
        let gyro = host_sys::input::gyro_status();
        for r in index.restart_when.iter().filter_map(|&i| index.rows.get(i)) {
            let value = int_of_value(&r.value) + r.native.first;
            let holds = r.native.restart_when.as_ref().is_some_and(|e| {
                self.with_facts_in(&rows, &index, value, J::Null, false, status.as_ref(), caps.as_deref(), gyro, |n| {
                    e.eval(n).truth()
                })
            });
            if holds && !out.contains(&r.key) {
                out.push(r.key.clone());
            }
        }
        if at.mods_changed() {
            out.push("mods".to_owned());
        }
        out
    }

    /// A change of the Output resolution to `text`'s size, asked as the live preview when it takes one: true when the
    /// renderer took it (nothing set until the player keeps it).
    fn preview_asked(&self, target: Target, text: &str) -> bool {
        let Some(size) = super::menu_flow::size_of(text) else { return false };
        let Some(at) = self.hosts().at_start.clone() else { return false };
        let Some((started, _)) = at.output_sizes() else { return false };
        let mut sv = self.settings_host.borrow_mut();
        if !sv.flow.wants_preview(size, started, at.preview_held(), false) {
            return false;
        }
        if link::preview(link::Preview::Request(size.0, size.1)) != 1 {
            return false;
        }
        sv.flow.start(target, size);
        true
    }

    /// What a question's answer or the preview's end does.
    fn menu_effect(&self, e: Effect) {
        let set = |t: &Target| match t {
            Target::Row(v) => self.set_service("output_res", i64::from(*v)),
            Target::Field(text) => self.put_service("custom_output_size", text),
        };
        match e {
            Effect::Revert => {
                let _ = link::preview(link::Preview::Revert);
            }
            Effect::Keep(t, size) => {
                if link::preview(link::Preview::Keep) == 1 && set(&t) {
                    self.settings_host.borrow_mut().flow.kept(size);
                } else {
                    host_sys::log::info("menu: the output resolution's preview could not be kept; the size before it");
                    let _ = link::preview(link::Preview::Revert);
                }
            }
            Effect::Fallback(t) => {
                // (refused before it showed: the change waits for a restart, as any other size)
                let _ = link::preview(link::Preview::Revert);
                let _ = set(&t);
            }
            Effect::Restart => {
                host_sys::log::info(&format!("menu: restart now, to apply {}", self.restart_pending().join(", ")));
                let at = self.hosts().at_start.clone();
                restart_now(&|| at.as_ref().map_or((), |a| a.save_now()), &|a| {
                    let _ = link::action(a);
                });
            }
            Effect::Later => {
                self.settings_host.borrow_mut().flow.held = false;
                let _ = link::action(link::Action::HoldClose(false));
                let _ = link::action(link::Action::Close);
            }
        }
    }

    /// A frame of the menu's questions: the preview polled, the menu's close held while closing it asks to restart.
    fn menu_flow_step(&self) {
        let previewing = self.settings_host.borrow().flow.previewing();
        if previewing {
            let seconds = link::preview(link::Preview::Seconds);
            let effect = self.settings_host.borrow_mut().flow.poll(seconds, link::menu_open());
            if let Some(e) = effect {
                self.menu_effect(e);
            }
        }
        let pending = self.restart_pending();
        if let Some(at) = self.hosts().at_start.clone() {
            let count = at.auto_count();
            self.settings_host.borrow_mut().flow.auto_set(count, &pending, link::menu_open());
        }
        let want = self.settings_host.borrow().flow.should_ask(&pending);
        let mut sv = self.settings_host.borrow_mut();
        if want != sv.flow.held && link::action(link::Action::HoldClose(want)) == 1 {
            sv.flow.held = want;
        }
    }

    /// Dynamic resolution's run value kept as the options file shows it (the Render resolution's `shownIf` reads it):
    /// set when it is not, after the Render resolution or the Upscaler changed.
    fn dynamic_resolution_follow(&self) {
        let Some(on) = self.hosts().at_start.as_ref().and_then(|a| a.dynamic_resolution()) else { return };
        let Some(row) = self.service_row(DYNAMIC_RESOLUTION) else { return };
        if row.value != SettingValue::Bool(on) {
            self.settings.borrow().menu().set(&row.mod_id, &row.key, SettingValue::Bool(on));
        }
    }

    /// The facts of a row at `value` ([`crate::settings::facts`]) handed to `f`: `hint` its own line, `missing` its
    /// chosen device not connected.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments, reason = "each fact's source, as the caller has it")]
    fn with_facts<R>(
        &self,
        value: i64,
        hint: J,
        missing: bool,
        status: Option<&link::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
        f: impl FnOnce(&mut crate::settings::facts::Ctx<'_>) -> R,
    ) -> R {
        let rows = self.menu_rows();
        let index = RowIndex::of(&rows);
        self.with_facts_in(&rows, &index, value, hint, missing, status, caps, host_sys::input::gyro_status(), f)
    }

    /// [`Self::with_facts`] reusing `rows`, `index` and `gyro` already read for the call.
    #[allow(clippy::too_many_arguments, reason = "each fact's source, as the caller has it")]
    fn with_facts_in<R>(
        &self,
        rows: &[MenuRow],
        index: &RowIndex,
        value: i64,
        hint: J,
        missing: bool,
        status: Option<&link::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
        gyro: i32,
        f: impl FnOnce(&mut crate::settings::facts::Ctx<'_>) -> R,
    ) -> R {
        // (a hidden setting read only when a rule asks for it: reading them all for each row was most of a page's
        //  `rows`, 0.4 ms of 0.56 for Graphics' 64 rows)
        let setting = |k: &str| {
            index
                .placed(k)
                .map(|r| int_of_value(&r.value) + r.native.first)
                .or_else(|| self.settings.borrow().hidden_fact(&self.storage.borrow(), k).map(|v| int_of_value(&v)))
        };
        let setting_text = |k: &str| {
            rows.iter().find(|r| r.key == k).and_then(|r| match &r.value {
                SettingValue::Text(t) => Some(t.clone()),
                _ => None,
            })
        };
        let at = self.hosts().at_start.clone();
        let mut ctx = crate::settings::facts::Ctx {
            value,
            status,
            caps,
            fog_area_loaded: at.as_ref().is_some_and(|a| a.fog_area_loaded()),
            dynamic_resolution: at.as_ref().and_then(|a| a.dynamic_resolution()),
            gyro,
            missing,
            hint,
            setting: &setting,
            setting_text: &setting_text,
        };
        f(&mut ctx)
    }

    /// What the game makes of a row's state beyond its setting's: a binding's inputs, a device row's missing device,
    /// and its declaration's data (`valueFrom`, `textWhen`, `hintWhen`, `lockedWhen`, `hideWhen`) over the facts now.
    #[allow(clippy::too_many_arguments, reason = "each fact's source, as the caller has it")]
    fn rules_state(
        &self,
        rows: &[MenuRow],
        index: &RowIndex,
        r: &MenuRow,
        j: &mut J,
        status: Option<&link::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
        gyro: i32,
    ) {
        use crate::settings::when::{Names, Rule, Val};
        if matches!(r.kind, SettingKind::Binding { .. })
            && let Some(button) = hb::button_of(&r.key)
        {
            j["text"] = text_json(&binding_text(button, self.prompt_face(), self.switch2_pro()));
            return;
        }
        let missing = self.missing_now(r, j, status, caps);
        let n = &r.native;
        if n.hint_when.is_empty()
            && n.text_when.is_empty()
            && n.note_when.is_empty()
            && n.locked_when.is_empty()
            && n.hide_when.is_none()
            && n.value_from.is_none()
        {
            return;
        }
        let value = int_of(&j["value"]).map_or(0, i64::from);
        self.with_facts_in(rows, index, value, j["hint"].clone(), missing, status, caps, gyro, |ctx| {
            // The row already carries its run-only value. Auto still applies to the other grass sliders.
            let forced_turf = crate::settings::sim_turf::ROWS.contains(&r.key.as_str())
                && r.locked == crate::settings::options::SET_BY_RUN;
            if !forced_turf && let Some(v) = n.value_from.as_deref().and_then(|f| ctx.get(f)) {
                let v = match v {
                    Val::Int(i) => i,
                    Val::Str(_) => 0,
                };
                j["value"] = json!(v);
                ctx.value = v;
            }
            if let Some(t) = Rule::first(&n.text_when, &*ctx) {
                j["text"] = t;
            }
            if let Some(h) = Rule::first(&n.hint_when, &*ctx) {
                j["hint"] = h;
            }
            if let Some(l) = Rule::first(&n.locked_when, &*ctx) {
                j["locked"] = l;
            }
            if n.hide_when.as_ref().is_some_and(|e| e.eval(&*ctx).truth()) {
                j["shown"] = json!(false);
            }
            if !n.note_when.is_empty() {
                // (each value's note: its rules with `value` that value)
                let now = ctx.value;
                let count = i64::try_from(choices_of_in(r, caps, status).len()).unwrap_or(0);
                let notes: Vec<J> = (n.first..n.first.saturating_add(count))
                    .map(|v| {
                        ctx.value = v;
                        Rule::first(&n.note_when, &*ctx).unwrap_or_else(|| text_json(""))
                    })
                    .collect();
                ctx.value = now;
                j["notes"] = J::Array(notes);
            }
        });
    }

    /// A device row on its chosen device while that is not connected (its last entry, [`missing_choice`]): its value
    /// and text the entry's; true when it is.
    fn missing_now(
        &self,
        r: &MenuRow,
        j: &mut J,
        status: Option<&link::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
    ) -> bool {
        let Some(list) = r.native.choices_from.as_deref() else { return false };
        let Some(entry) = status.and_then(|s| missing_choice(list, s)) else { return false };
        let n = choices_of(r, caps).len();
        j["value"] = json!(i64::try_from(n).unwrap_or(1).saturating_sub(1).saturating_add(r.native.first));
        j["text"] = entry;
        true
    }

    /// Whether `key` is a binding (the Controls grid's).
    fn is_binding(&self, key: &str) -> bool {
        self.service_row(key).is_some_and(|r| matches!(r.kind, SettingKind::Binding { .. }))
    }

    /// The settings service's row of `key` set to `v` (as the options file holds it): true when it takes it.
    fn set_service(&self, key: &str, v: i64) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        let Some(value) = service_value(&row, v) else { return false };
        self.settings.borrow().menu().set(&row.mod_id, &row.key, value);
        true
    }

    fn set_device_service(&self, row: &MenuRow, v: i64, sampled: Option<Arc<LsCapabilities>>) -> bool {
        let SettingKind::Choice { .. } = &row.kind else { return false };
        let Some(i) = v.checked_sub(row.native.first) else { return false };
        let n = choices_of_in(row, sampled.as_deref(), None).len();
        if !(0..i64::try_from(n).unwrap_or(0)).contains(&i) {
            return false;
        }
        self.settings.borrow().menu().set_sampled(&row.mod_id, &row.key, Some(SettingValue::Int(i)), sampled);
        true
    }

    /// The settings service's text row of `key` set to `text`, or its keybind row to the key `text` names (`""`: none):
    /// true when it is one and takes it.
    fn put_service(&self, key: &str, text: &str) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        let value = match (&row.kind, &row.value) {
            (SettingKind::Text { .. }, _) => SettingValue::Text(text.to_owned()),
            // (the engine's own keys are read held: never the wheel, which only a mod's action can take)
            (SettingKind::Keybind, SettingValue::Keybind { pad, .. }) if key_names::is_held_name(text) => {
                SettingValue::Keybind { key: (!text.is_empty()).then(|| text.to_owned()), pad: pad.clone() }
            }
            _ => return false,
        };
        self.settings.borrow().menu().set(&row.mod_id, &row.key, value);
        true
    }

    /// The settings service's keybind row of `key` given the controller's button or chord `pad` names (`""`: none):
    /// true when it is one and takes it.
    fn put_service_pad(&self, key: &str, pad: &str) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        let SettingValue::Keybind { key: k, .. } = &row.value else { return false };
        self.put_service_keybind(key, k.as_deref().unwrap_or(""), pad)
    }

    /// The settings service's keybind row of `key` given its key's name and its button or chord, both at once (`""`:
    /// none): true when it is one and takes them. (Two edits of one row in a frame each read the row as it was: the
    /// second's would put the first's field back.)
    fn put_service_keybind(&self, key: &str, name: &str, pad: &str) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        // (the engine's own keys are read held: never the wheel, as put_service)
        if !matches!((&row.kind, &row.value), (SettingKind::Keybind, SettingValue::Keybind { .. }))
            || !key_names::is_held_name(name)
        {
            return false;
        }
        let pad = if pad.is_empty() {
            None
        } else if let Some(names) = binds::chord::normal(pad) {
            Some(names.join("+"))
        } else {
            return false;
        };
        let key = (!name.is_empty()).then(|| name.to_owned());
        self.settings.borrow().menu().set(&row.mod_id, &row.key, SettingValue::Keybind { key, pad });
        true
    }

    /// The settings service's placed row of `key`.
    fn service_row(&self, key: &str) -> Option<MenuRow> {
        RowIndex::of(&self.menu_rows()).placed(key).cloned()
    }

    /// The facts the rows read now ([`super::settings_push::Fact`]): plain copies of the renderer's status and the
    /// start's values.
    fn row_facts(&self) -> super::settings_push::Facts {
        use super::settings_push::{FACTS, Fact, status_facts};
        let mut f = [0; FACTS];
        status_facts(link::status().as_ref(), &mut f);
        let at = self.hosts().at_start.clone();
        let sv = self.settings_host.borrow();
        f[Fact::Bindings as usize] |= i64::from(sv.binds) << 8;
        // (the Play recording rows: read live only while the menu shows them)
        f[Fact::Live as usize] = if link::menu_open() { i64::try_from(sv.steps).unwrap_or(0) } else { 0 };
        drop(sv);
        f[Fact::FogAreaLoaded as usize] = i64::from(at.as_ref().is_some_and(|a| a.fog_area_loaded()));
        f[Fact::DynamicResolution as usize] = at.and_then(|a| a.dynamic_resolution()).map_or(-1, i64::from);
        f[Fact::PromptFace as usize] = i64::from(self.prompt_face());
        f[Fact::Switch2Pro as usize] = i64::from(self.switch2_pro());
        f[Fact::Gyro as usize] = i64::from(host_sys::input::gyro_status());
        f[Fact::CapsState as usize] = caps_hashes().1;
        f[Fact::HiddenSettings as usize] = self.hidden_hash();
        f
    }

    /// The hidden settings' values hashed ([`super::settings_push::Fact::HiddenSettings`]), kept while what they are
    /// read from holds: their declarations, the mods switched off, and the values kept for the run and in a pack, which
    /// change through the settings service alone (each change publishes the rows' list again); the options file's
    /// lines, which another thread may set too (the settings' revision); the switches, read once at the start. Worked
    /// out each time with no revision (the fake game).
    fn hidden_hash(&self) -> i64 {
        let revision = || self.hosts().at_start.as_ref().and_then(|a| a.revision());
        let from = revision().map(|r| (r, SameRows(self.menu_rows())));
        if let Some(from) = &from
            && let Some((was, hash)) = &self.settings_host.borrow().hidden_kept
            && was == from
        {
            return *hash;
        }
        use std::hash::{Hash, Hasher};
        let mut hidden = std::collections::hash_map::DefaultHasher::new();
        for (key, value) in self.settings.borrow().hidden_facts(&self.storage.borrow()) {
            key.hash(&mut hidden);
            // (each value written straight into the hash, with no String made)
            let _ = std::fmt::Write::write_fmt(&mut HashWrite(&mut hidden), format_args!("{value:?}"));
        }
        let hash = i64::from_ne_bytes(hidden.finish().to_ne_bytes());
        // (kept only when no line was set while it was worked out: one set meanwhile is in the next revision)
        if let Some(from) = from.filter(|f| revision() == Some(f.0)) {
            self.settings_host.borrow_mut().hidden_kept = Some((from, hash));
        }
        hash
    }

    /// `settingsHost.changed` to each mod holding `settings.host` that was told another generation, menu state or
    /// status than the game's now, and `rowsChanged` with the rows it watches (read with `rows`) whose state really
    /// changed: only rows whose setting, a setting they read or a fact they read moved on are built again
    /// (`settings_push`). The acquire phase, after the game's moments; nothing is read while no mod holds
    /// `settings.host`.
    pub(crate) fn settings_host_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        if !self.held_by_any_p(Permission::SettingsHost) {
            return;
        }
        let holders: Vec<ModId> = {
            let perms = self.perms.borrow();
            self.running
                .borrow()
                .keys()
                .filter(|id| perms.holds_p(id.as_str(), Permission::SettingsHost))
                .cloned()
                .collect()
        };
        self.menu_flow_step();
        self.dynamic_resolution_follow();
        let rows = self.menu_rows();
        let generation = generation_of(&rows);
        let menu_open = host_sys::settings_link::menu_open();
        let status = self.status_raw();
        let told = json!({ "generation": generation, "menuOpen": menu_open, "status": status });
        let mut tell = Vec::new();
        {
            let mut sv = self.settings_host.borrow_mut();
            sv.steps = sv.steps.wrapping_add(1);
            // (the menu closed: the page shown is told again at its next open, as the renderer's own page goes with it)
            if !menu_open {
                sv.page_told = None;
            }
            sv.told.retain(|id, _| holders.contains(id));
            for id in &holders {
                if sv.told.get(id) != Some(&told) {
                    sv.told.insert(id.clone(), told.clone());
                    tell.push(id.clone());
                }
            }
        }
        let facts = self.row_facts();
        let pending = self.restart_pending();
        let index = RowIndex::of(&rows);
        // (taken out while the rows are built: a recording row's state is the service's too)
        let mut push = std::mem::take(&mut self.settings_host.borrow_mut().push);
        let pushed = push.step(generation, &holders, &rows, facts, &pending, |keys| self.rows_raw(&rows, &index, keys));
        self.settings_host.borrow_mut().push = push;
        let generation = i64::try_from(generation).unwrap_or(i64::MAX);
        for id in tell {
            if let Some(n) = super::event_number("settingsHost.changed") {
                let status = Json::from_value(&self.status_said(&id, status.clone())).unwrap_or_else(|_| Json::null());
                let payload = SettingsHostChanged { generation, menu_open, status };
                scripts.fire(main, self, n, &payload.to_value(), Some(&id));
            }
        }
        if pushed.is_empty() {
            return;
        }
        for (id, list) in pushed {
            let Some(n) = super::event_number("settingsHost.rowsChanged") else { break };
            let said: serde_json::Map<String, J> =
                list.into_iter().map(|(k, j)| (k.clone(), self.said_row(&id, index.text.contains(&k), j))).collect();
            let rows = Json::from_value(&J::Object(said)).unwrap_or_else(|_| Json::null());
            scripts.fire(main, self, n, &SettingsHostRowsChanged { rows }.to_value(), Some(&id));
        }
    }

    /// The status (as [`Self::status_raw`] gives it) in mod `id`'s words: a restart's settings by their labels.
    fn status_said(&self, id: &ModId, mut j: J) -> J {
        let label = |k: &str| match self.service_row(k) {
            _ if k == "mods" => self.text_for(id, "the mods", None),
            // (its `restartLabel` when it has one: Frame generation by's is NVIDIA Streamline's, which Frame generation
            // and the Upscaler change too)
            Some(r) => self.text_for(id, r.native.restart_label.as_deref().unwrap_or(&r.label), None),
            None => k.to_owned(),
        };
        let restart: Vec<String> =
            j["restart"].as_array().map_or_else(Vec::new, |ks| ks.iter().filter_map(J::as_str).map(label).collect());
        j["restart"] = json!(restart);
        j
    }

    /// The renderer's status as `status` gives it, before its words are looked up: `restart` the keys.
    fn status_raw(&self) -> J {
        let st = host_sys::settings_link::status();
        let mut j = status_json(st.as_ref());
        // (the questions are the game's: the preview's countdown, the restart once the player closed the menu)
        let pending = self.restart_pending();
        let close_asked = st.as_ref().is_some_and(|s| s.close_asked != 0);
        let (question, seconds) = self.settings_host.borrow().flow.question(close_asked, &pending);
        j["question"] = json!(question);
        j["previewSeconds"] = json!(seconds);
        j["restart"] = json!(if question == "restart" { pending } else { Vec::new() });
        // (a mod's permission prompt waits: the menu shows the Mods tab, which draws it, whatever tab was chosen; the
        //  menu opens for it once, menu_input.rs PromptOpens)
        j["prompt"] = json!(self.perms.borrow().menu().waiting() != 0);
        // (the power menu's Save: which request, how it went, and why when it failed)
        let (run, state, why) = game_core::save_now::status();
        j["save"] = json!({ "run": run, "state": state, "why": why });
        j
    }

    /// The rows of `keys` now, before their words are looked up (null for a key with none).
    fn rows_raw<K: AsRef<str>>(&self, rows: &[MenuRow], index: &RowIndex, keys: &[K]) -> Vec<J> {
        let caps = caps();
        let status = link::status();
        let pending = self.restart_pending();
        let gyro = host_sys::input::gyro_status();
        keys.iter()
            .map(|k| {
                let k = k.as_ref();
                if super::recordings::owns(k) {
                    return self.settings_host.borrow_mut().recordings.state(k).unwrap_or(J::Null);
                }
                let Some(r) = index.placed(k) else { return J::Null };
                let mut j = service_state_json_in(r, caps.as_deref(), status.as_ref(), pending.iter().any(|p| p == k));
                self.rules_state(rows, index, r, &mut j, status.as_ref(), caps.as_deref(), gyro);
                // (the Output resolution's closed row: the picture drawn, short)
                if k == "output_res"
                    && let Some(c) = caps.as_deref()
                {
                    let value = j["value"].as_i64().unwrap_or(0);
                    let ultrawide = index.placed("ultrawide").map_or(0, |u| int_of_value(&u.value));
                    if let Some(t) = output_closed_text(r, value, ultrawide, c) {
                        j["text"] = t;
                    }
                }
                j
            })
            .collect()
    }

    /// A text of the game's (`{ key, vars }`) in mod `id`'s words (key `""`: nothing).
    fn say(&self, id: &ModId, t: &J) -> String {
        let key = t.get("key").and_then(J::as_str).unwrap_or("");
        let vars = t.get("vars").filter(|v| v.as_array().is_some_and(|a| !a.is_empty()));
        self.text_for(id, key, vars)
    }

    /// Each text of `j` named in `fields` in mod `id`'s words (a list's each).
    fn said(&self, id: &ModId, mut j: J, fields: &[&str]) -> J {
        for f in fields {
            let Some(v) = j.get_mut(*f) else { continue };
            let said = match &*v {
                // (a slider's presets: each one's label and hint, its value as it is)
                J::Array(list) if *f == "presets" => J::Array(
                    list.iter()
                        .map(|p| {
                            let mut p = p.clone();
                            for k in ["label", "hint"] {
                                p[k] = J::String(self.say(id, &p[k]));
                            }
                            p
                        })
                        .collect(),
                ),
                J::Array(list) => J::Array(list.iter().map(|t| J::String(self.say(id, t))).collect()),
                J::Null => J::Null,
                t => J::String(self.say(id, t)),
            };
            *v = said;
        }
        j
    }

    /// A row's state in mod `id`'s words: a text row's text the player's as typed, a binding's each input's name.
    fn said_row(&self, id: &ModId, typed: bool, mut j: J) -> J {
        if j.is_null() {
            return j;
        }
        let key = j["text"]["key"].as_str().unwrap_or("").to_owned();
        let text = if typed {
            key
        } else if key.contains('\t') {
            key.split('\t').map(|p| self.text_for(id, p, None)).collect::<Vec<_>>().join("\t")
        } else {
            self.say(id, &j["text"])
        };
        j["text"] = J::String(text);
        self.said(id, j, &["hint", "locked", "notes"])
    }
}

impl SettingsHostApi for Services {
    fn open(&self, _cx: &mut CallCx<'_>) -> ApiResult<()> {
        let _ = link::action(link::Action::Open);
        Ok(())
    }

    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        let why: Option<&str> = None;
        let ops: &[&str] = {
            &[
                "decls",
                "rows",
                "texts",
                "set",
                "press",
                "putText",
                "binding",
                "bindQuestion",
                "bind",
                "status",
                "answer",
                "open",
            ]
        };
        Json::from_value(&json!({
            "channel": why.is_none(), "why": why, "ops": ops, "generation": generation_of(&self.menu_rows()),
            "menuOpen": host_sys::settings_link::menu_open(),
            "upscaler": link::status().and_then(|s| upscaler_id(s.upscaler)),
        }))
    }

    fn decls(&self, cx: &mut CallCx<'_>, keys: &Json, pages: &Json) -> ApiResult<Json> {
        let keys = strings_of(keys, "keys")?;
        let pages = strings_of(pages, "pages")?;
        let rows = self.menu_rows();
        read_count(0, 1);
        let generation = generation_of(&rows);
        // Keep only small menu requests, with a fixed entry limit: scripts can supply arbitrary strings and lists.
        let cacheable = cx.mod_id.as_str() == "system/menu"
            && keys.iter().chain(&pages).map(String::len).sum::<usize>() <= 4096
            && keys.len() + pages.len() <= 128;
        let cache_key = (cx.mod_id.clone(), keys.clone(), pages.clone());
        {
            let sv = self.settings_host.borrow();
            if cacheable
                && sv.decls_gen == generation
                && let Some(cached) = sv.decls_cache.get(&cache_key)
            {
                return Ok(cached.clone());
            }
        }
        // (a page's first read a generation: its rows worded and the renderer's capabilities asked afresh, past a
        //  callback's budget on a slow PC (6 ms reported); the menu's, once a page a generation, counted in none, as a
        //  shader's compile is: the menu stopped after 3 of them on its first open)
        let (c0, w0) = (host_sys::time::thread_user_ns(), host_sys::time::now_ns());
        let sampled = caps();
        let decls = read_decls_said(
            &rows,
            &keys,
            &pages,
            sampled.as_deref(),
            |s| self.text_for(cx.mod_id, s, None),
            |j| self.say(cx.mod_id, j),
            |d| self.said(cx.mod_id, d, &["label", "help", "verb", "confirm", "choices", "choiceHints", "presets"]),
        );
        // (built as it is: `json!` would copy each declaration again, a third of the call)
        let out = Json::tree(J::Object(serde_json::Map::from_iter([
            ("generation".to_owned(), J::from(generation)),
            ("decls".to_owned(), J::Array(decls)),
        ])))?;
        let mut sv = self.settings_host.borrow_mut();
        for r in rows
            .iter()
            .filter(|r| placed(r) && (keys.contains(&r.key) || pages.iter().any(|page| page == r.section.tab.as_ref())))
        {
            if matches!(r.native.choices_from.as_deref(), Some("audioOutputs" | "monitors" | "microphones" | "gpus")) {
                let key = (cx.mod_id.clone(), r.key.clone());
                if let Some(c) = &sampled {
                    sv.device_choices.insert(key, Arc::clone(c));
                } else {
                    sv.device_choices.remove(&key);
                }
            }
        }
        if sv.decls_gen != generation {
            sv.decls_cache.clear();
            sv.decls_gen = generation;
        }
        if cacheable {
            if sv.decls_cache.len() >= 16 {
                sv.decls_cache.clear();
            }
            sv.decls_cache.insert(cache_key, out.clone());
        }
        drop(sv);
        if cacheable {
            cx.host.uncounted(host_sys::time::thread_user_ns() - c0, host_sys::time::now_ns() - w0);
            cx.host.uncounted_result();
        }
        Ok(out)
    }

    fn rows(&self, cx: &mut CallCx<'_>, keys: &Json) -> ApiResult<Json> {
        let keys = list_of(keys, "keys")?;
        let keys = keys
            .iter()
            .map(|k| k.as_str().ok_or_else(|| ApiError::argument("keys: each a row's key, a string")))
            .collect::<ApiResult<Vec<&str>>>()?;
        read_count(1, keys.len());
        let rows = self.menu_rows();
        tell_page(&mut self.settings_host.borrow_mut().page_told, &rows, &keys, &|a| {
            let _ = link::action(a);
        });
        let index = RowIndex::of(&rows);
        let now = self.rows_raw(&rows, &index, &keys);
        // (what it read is watched: `rowsChanged` when one of them really changes)
        self.settings_host.borrow_mut().push.watch(cx.mod_id, generation_of(&rows), &keys, &now);
        let typed = |k: &str| index.text.contains(k);
        let out = keys.iter().zip(now).map(|(k, j)| self.said_row(cx.mod_id, typed(k), j)).collect();
        Json::from_value(&J::Array(out))
    }

    fn texts(&self, cx: &mut CallCx<'_>, key: &str, values: &Json) -> ApiResult<Json> {
        let values = list_of(values, "values")?;
        read_count(2, values.len());
        let vals = values
            .iter()
            .map(|v| int_of(v).ok_or_else(|| ApiError::argument("values: each a whole number")))
            .collect::<ApiResult<Vec<i32>>>()?;
        let rows = self.menu_rows();
        let index = RowIndex::of(&rows);
        let Some(r) = index.placed(key) else {
            let empty = self.say(cx.mod_id, &text_json(""));
            return Json::from_value(&J::Array(vec![J::String(empty); vals.len()]));
        };
        let has_rules = !r.native.text_when.is_empty();
        let is_choice = matches!(r.kind, SettingKind::Choice { .. });
        let needs_caps = has_rules || (is_choice && this_pcs_choices(r));
        let caps = needs_caps.then(caps).flatten();
        let status = (has_rules || (is_choice && r.native.choices_from.is_some())).then(link::status).flatten();
        let choices = is_choice.then(|| choices_of_in(r, caps.as_deref(), status.as_ref()));
        let mut out = Vec::with_capacity(vals.len());
        if has_rules {
            let gyro = host_sys::input::gyro_status();
            self.with_facts_in(&rows, &index, 0, J::Null, false, status.as_ref(), caps.as_deref(), gyro, |ctx| {
                for v in vals {
                    ctx.value = i64::from(v);
                    let t = crate::settings::when::Rule::first(&r.native.text_when, &*ctx)
                        .unwrap_or_else(|| service_text_with_choices(r, i64::from(v), choices.as_deref()));
                    out.push(J::String(self.say(cx.mod_id, &t)));
                }
            });
        } else {
            for v in vals {
                let t = service_text_with_choices(r, i64::from(v), choices.as_deref());
                out.push(J::String(self.say(cx.mod_id, &t)));
            }
        }
        Json::from_value(&J::Array(out))
    }

    fn set(&self, cx: &mut CallCx<'_>, key: &str, value: i64, promise: Promise) -> ApiResult<()> {
        let Ok(v) = i32::try_from(value) else {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        };
        // (a binding's slot is bind's, never a set's: its bits would name a slot. Only a binding's: another row's
        // value may be negative, as the Frame rate cap's -1)
        if !set_takes(self.is_binding(key), v) {
            return Err(ApiError::argument(format!("value {value}: a binding's inputs are bound with bind()")));
        }
        // (a value shown only, or past the row's top here: no step of it reaches it)
        if self.service_row(key).is_some_and(|r| !pickable(&r, i64::from(v))) {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        }
        // (a game row its mod locked takes no change, also through the renderer's mirror of it)
        if let Some(row) = self.service_row(key).filter(|r| !r.locked.is_empty()) {
            promise.reject(locked(&row));
            return Ok(());
        }
        if key == "output_res"
            && let Some((w, h)) = self.service_row(key).and_then(|r| size_of_value(&r, i64::from(v)))
            && self.preview_asked(Target::Row(v), &format!("{w}x{h}"))
        {
            promise.resolve(Value::Bool(true));
            return Ok(());
        }
        if key == DYNAMIC_RESOLUTION
            && let Some(at) = self.hosts().at_start.clone()
            && at.set_dynamic_resolution(v != 0)
        {
            // (a change of a scaling row of the preset's: the Quality preset is Custom from now on)
            let _ = self.set_service("quality_preset", 0);
            self.dynamic_resolution_follow();
            promise.resolve(Value::Bool(true));
        } else if self.service_row(key).is_some_and(|r| {
            if matches!(r.native.choices_from.as_deref(), Some("audioOutputs" | "monitors" | "microphones" | "gpus")) {
                let sampled =
                    self.settings_host.borrow().device_choices.get(&(cx.mod_id.clone(), key.to_owned())).cloned();
                self.set_device_service(&r, i64::from(v), sampled)
            } else {
                self.set_service(key, i64::from(v))
            }
        }) {
            promise.resolve(Value::Bool(true));
        } else if self.service_row(key).is_some() {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
        }
        Ok(())
    }

    fn reset(&self, _cx: &mut CallCx<'_>, key: &str, promise: Promise) -> ApiResult<()> {
        match self.service_row(key) {
            Some(row) if !row.locked.is_empty() => promise.reject(locked(&row)),
            Some(row) if !crate::settings::pack::shared(&row.mod_id) && row.kind != SettingKind::Button => {
                self.settings.borrow().menu().reset(&row.mod_id, &row.key);
                promise.resolve(Value::Bool(true));
            }
            _ => promise.reject(ApiError::settings_host("unknown_row", format!("No player mod setting named {key}."))),
        }
        Ok(())
    }

    fn press(&self, _cx: &mut CallCx<'_>, key: &str, promise: Promise) -> ApiResult<()> {
        let lock = self.service_row(key).filter(|r| !r.locked.is_empty());
        if let Some(row) = lock {
            promise.reject(locked(&row));
        } else if super::recordings::owns(key) {
            let drift = self.service_row("drift_correction").map_or(1, |r| match r.value {
                SettingValue::Int(i) => i,
                _ => 1,
            });
            self.settings_host.borrow_mut().recordings.press(key, super::recordings::sync_of(drift));
            promise.resolve(Value::Bool(true));
        } else if key == "bindings_reset" && self.hosts().at_start.as_ref().is_some_and(|a| a.reset_controls()) {
            // (the Controls page's Reset to defaults: the game owns the bindings)
            self.binds_moved();
            self.refresh_menu_settings();
            promise.resolve(Value::Bool(true));
        } else if self.hosts().at_start.as_ref().is_some_and(|a| a.reset_view_distance(key) || a.reset_fog_layer(key)) {
            self.refresh_menu_settings();
            promise.resolve(Value::Bool(true));
        } else if let Some((row, button)) = self
            .service_row(key)
            .filter(|r| matches!(r.kind, SettingKind::Binding { .. }))
            .and_then(|r| Some((r, hb::button_of(key)?)))
        {
            // (a binding's Reset: the host's, not the renderer's (its RENDERER_ACTION has none: unknown_row): its inputs, and
            // its Toggle (its own setting), back to their defaults)
            hb::reset(button);
            self.settings.borrow().menu().set(&row.mod_id, &row.key, row.default.clone());
            self.binds_moved();
            promise.resolve(Value::Bool(true));
        } else if key == "tap_tag"
            && let Some(row) = self.service_row("nfc_tag")
        {
            // (Tap tag in order with the row's edits: a queued edit, a queued reset as the row's default, else the committed
            // value, never the frame's copy)
            let value = match self.settings.borrow().menu().pending(&row.mod_id, &row.key) {
                Some(Some(v)) => v,
                Some(None) => row.default.clone(),
                None => row.value.clone(),
            };
            if let SettingValue::Int(n) = value
                && let Ok(n) = i32::try_from(n)
            {
                super::devices::tap_tag_at(n);
            }
            promise.resolve(Value::Bool(true));
        } else if link::action(link::Action::Press(key)) == 1 {
            // (the renderer's buttons: its RENDERER_ACTION table)
            promise.resolve(Value::Bool(true));
        } else if let Some(row) = self.service_row(key).filter(|r| r.kind == SettingKind::Button) {
            // (a button that closes the menu: closed before the mod hears the press, so what it opens shows over the game)
            if row.native.closes_menu {
                let _ = link::action(link::Action::Close);
            }
            self.settings.borrow().menu().set(&row.mod_id, &row.key, SettingValue::None);
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no press of \"{key}\".")));
        }
        Ok(())
    }

    fn put_text(&self, _cx: &mut CallCx<'_>, key: &str, text: &str, promise: Promise) -> ApiResult<()> {
        if text.len() > TEXT_MAX {
            return Err(ApiError::argument(format!("text: {} bytes, at most {TEXT_MAX}", text.len())));
        }
        if key == "custom_output_size"
            && let Err(why) = crate::settings::output_text_line(text)
        {
            // (a size the field does not take: why, as its line said it)
            promise.reject(ApiError::settings_host("off_step", why));
        } else if (key == "custom_output_size" && self.preview_asked(Target::Field(text.to_owned()), text))
            || self.put_service(key, text)
        {
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no text of \"{key}\".")));
        }
        Ok(())
    }

    fn put_pad(&self, _cx: &mut CallCx<'_>, key: &str, pad: &str, promise: Promise) -> ApiResult<()> {
        if pad.len() > TEXT_MAX {
            return Err(ApiError::argument(format!("pad: {} bytes, at most {TEXT_MAX}", pad.len())));
        }
        if self.put_service_pad(key, pad) {
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no button of \"{key}\".")));
        }
        Ok(())
    }

    fn put_keybind(
        &self,
        _cx: &mut CallCx<'_>,
        key: &str,
        key_name: &str,
        pad: &str,
        promise: Promise,
    ) -> ApiResult<()> {
        for (what, text) in [("keyName", key_name), ("pad", pad)] {
            if text.len() > TEXT_MAX {
                return Err(ApiError::argument(format!("{what}: {} bytes, at most {TEXT_MAX}", text.len())));
            }
        }
        if self.put_service_keybind(key, key_name, pad) {
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no keybind of \"{key}\".")));
        }
        Ok(())
    }

    fn status(&self, cx: &mut CallCx<'_>) -> ApiResult<Json> {
        Json::from_value(&self.status_said(cx.mod_id, self.status_raw()))
    }

    fn answer(&self, _cx: &mut CallCx<'_>, yes: bool, promise: Promise) -> ApiResult<()> {
        let pending = self.restart_pending();
        let close_asked = host_sys::settings_link::status().is_some_and(|s| s.close_asked != 0);
        let effect = self.settings_host.borrow_mut().flow.answer(yes, close_asked, &pending);
        let taken = effect.is_some();
        if let Some(e) = effect {
            self.menu_effect(e);
        }
        promise.resolve(Value::Bool(taken));
        Ok(())
    }

    fn binding(&self, cx: &mut CallCx<'_>, key: &str) -> ApiResult<Json> {
        let Some(button) = hb::button_of(key) else { return Ok(Json::null()) };
        let mut b = binding_json(self.service_row(key).as_ref(), button, self.prompt_face(), self.switch2_pro());
        b = self.said(cx.mod_id, b, &["pad", "keys", "toggle"]);
        if let Some(inputs) = b["inputs"].as_array_mut() {
            for i in inputs {
                i["name"] = J::String(self.say(cx.mod_id, &i["name"]));
            }
        }
        Json::from_value(&b)
    }

    fn bind_question(&self, cx: &mut CallCx<'_>, key: &str, slot: i64, input: &Json) -> ApiResult<String> {
        let (slot, code) = input_code(slot, input)?;
        let Some(button) = hb::button_of(key) else { return Ok(String::new()) };
        Ok(self.say(cx.mod_id, &binding_question(button, slot, code, self.prompt_face(), self.switch2_pro())))
    }

    fn bind(
        &self,
        _cx: &mut CallCx<'_>,
        key: &str,
        slot: i64,
        input: &Json,
        swap: bool,
        promise: Promise,
    ) -> ApiResult<()> {
        let (slot, code) = input_code(slot, input)?;
        if slot == bind::TOGGLE {
            // (a control's Toggle is its bind_* setting)
            if self.set_service(key, i64::from(code.unwrap_or(0) != 0)) {
                promise.resolve(Value::Bool(true));
            } else {
                promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
            }
            return Ok(());
        }
        let Some(button) = hb::button_of(key) else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
            return Ok(());
        };
        let (set, at) = if bind::PAD.contains(&slot) { (hb::Set::Pad, slot) } else { (hb::Set::Key, slot - 2) };
        if set == hb::Set::Pad && (!hb::has_pad(button) || code.is_some_and(|c| !hb::pad_takes(button, i32::from(c)))) {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        }
        match hb::bind(set, button, i32::from(at), code.map(i32::from), swap) {
            hb::Bound::Done => {
                self.binds_moved();
                promise.resolve(Value::Bool(true));
            }
            hb::Bound::Taken => settle_set(-3, key, promise),
            hb::Bound::Refused => settle_set(-2, key, promise),
        }
        Ok(())
    }
}

impl Services {
    /// The controls' bindings changed (a bind, a swap, a Reset): every binding's row is built again.
    fn binds_moved(&self) {
        let mut sv = self.settings_host.borrow_mut();
        sv.binds = sv.binds.wrapping_add(1);
    }
}

/// Whether a `set` of `v` is one (a binding's input is `bind`'s alone, its slot bits never a set's value).
fn set_takes(binding: bool, v: i32) -> bool {
    !(binding && v & (bind::ASK | bind::SWAP) != 0)
}

/// The page the menu shows told to the renderer (`Action::Page`) when it moved: the page of the first placed row among
/// the keys `rows` read (the menu reads a page's rows as it shows it; a key of no row, the Play recording page's, says
/// nothing). A read of no key says no settings page is shown (the Mods tab's), once: `Page("")`. The microphone test
/// runs while it is Audio (`devices.rs`, which takes the action).
fn tell_page(told: &mut Option<String>, rows: &[MenuRow], keys: &[&str], act: &dyn Fn(link::Action<'_>)) {
    if keys.is_empty() {
        if told.take().is_some() {
            act(link::Action::Page(""));
        }
        return;
    }
    let page = keys.iter().find_map(|k| rows.iter().find(|r| r.key == *k && placed(r) && !r.section.tab.is_empty()));
    let Some(page) = page.map(|r| r.section.tab.as_ref()) else { return };
    if told.as_deref() != Some(page) {
        act(link::Action::Page(page));
        *told = Some(page.to_owned());
    }
}

/// Restart now, in the old order: nothing lost. The options file written and the pipeline cache saved whole, then the
/// renderer's Restart pressed (the window closes, the game starts again).
fn restart_now(save_options: &dyn Fn(), act: &dyn Fn(link::Action<'_>)) {
    save_options();
    act(link::Action::SaveCache);
    act(link::Action::Press("restart"));
}

/// Tests using the stand-in renderer's process-wide capabilities and status take turns.
#[cfg(test)]
pub(crate) static FAKE_RENDERER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    #[test]
    fn device_selection_keeps_the_displayed_device_when_the_list_changes() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use crate::settings::options::{MemOptions, OptionsFile};
        use host_sys::settings_link::fake_set;

        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        CAPS_WINDOW_HERE.with(|w| w.set(true));
        CAPS_KEPT_HERE.with(|k| *k.borrow_mut() = Default::default());
        let main = MainThread::for_tests();
        let path = format!("{}/../../mods/audio/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("audio mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let options = Arc::new(MemOptions::default());
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        *services.settings.borrow_mut() =
            crate::settings::service::Settings::new(options.clone(), Box::new(|_, _| None));
        services.settings.borrow_mut().declare_native("system/audio", Version::new(1, 0, 0), &decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);

        let mut before = LsCapabilities { n_outputs: 2, ..LsCapabilities::default() };
        before.outputs[0][0] = b'A';
        before.outputs[1][0] = b'B';
        before.output_ids[0][0] = b'a';
        before.output_ids[1][0] = b'b';
        fake_set(Some(before), None);
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let menu = ModId::new("system/menu");
        let mut host = NoHost;
        let mut cx = CallCx::on_main(&main, &menu, &mut host);
        let keys = Json::from_value(&json!(["output_device"])).expect("keys");
        let pages = Json::from_value(&json!([])).expect("pages");
        let shown =
            SettingsHostApi::decls(&services, &mut cx, &keys, &pages).expect("decls").to_value().expect("value");
        assert_eq!(shown["decls"][0]["choices"][1], json!("A"));

        let mut after = LsCapabilities { n_outputs: 1, ..LsCapabilities::default() };
        after.outputs[0][0] = b'B';
        after.output_ids[0][0] = b'b';
        fake_set(Some(after), None);
        let settlements = Arc::new(crate::call::Settlements::default());
        SettingsHostApi::set(&services, &mut cx, "output_device", 1, settlements.promise(1)).expect("set");
        // The renderer can change again before the queued edit is applied.
        host_sys::fake::advance(CAPS_EVERY_NS);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        assert_eq!(options.line("audio_output_device_id").as_deref(), Some("a"));
        assert_eq!(options.line("audio_output_device_name").as_deref(), Some("A"));
        CAPS_WINDOW_HERE.with(|w| w.set(false));
        fake_set(None, None);
    }

    /// A keybind row's Clear is one edit of its key and its chord: two in a frame (its key, then its chord) each kept
    /// the other's field as the row had it, and the chord's put the key back.
    #[test]
    fn a_keybinds_clear_takes_its_key_and_its_chord_at_once() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use crate::settings::options::{MemOptions, OptionsFile};

        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let path = format!("{}/../../mods/interface/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("interface mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let options = Arc::new(MemOptions::with(&[("menu_shortcut", "Insert+l+r")]));
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        *services.settings.borrow_mut() =
            crate::settings::service::Settings::new(options.clone(), Box::new(|_, _| None));
        services.settings.borrow_mut().declare_native("system/interface", Version::new(1, 0, 0), &decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let row = |key: &str| services.service_row(key).map(|r| r.value);
        assert_eq!(
            row("menu_shortcut"),
            Some(SettingValue::Keybind { key: Some("Insert".into()), pad: Some("l+r".into()) })
        );
        assert!(services.put_service_keybind("menu_shortcut", "", ""), "Clear");
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        assert_eq!(row("menu_shortcut"), Some(SettingValue::Keybind { key: None, pad: None }));
        assert_eq!(options.line("menu_shortcut").as_deref().unwrap_or(""), "", "neither, as the file has it");
        // (one field at a time keeps the other)
        assert!(services.put_service_pad("menu_shortcut", "home"));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        assert!(services.put_service("menu_shortcut", "F6"));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        assert_eq!(options.line("menu_shortcut").as_deref(), Some("F6+home"));
        assert!(!services.put_service_keybind("menu_shortcut", "Nope", ""), "no key by that name");
        assert!(!services.put_service_keybind("menu_shortcut", "", "q"), "no button by that name");
        // (the engine's keys are read held: the wheel's notches are a mod's action's alone, by every write)
        assert!(!services.put_service_keybind("menu_shortcut", "WheelUp", ""), "putKeybind: no wheel");
        assert!(!services.put_service("menu_shortcut", "WheelDown"), "putText: no wheel");
        assert_eq!(options.line("menu_shortcut").as_deref(), Some("F6+home"), "as it was");
    }

    #[test]
    fn a_lock_that_comes_with_the_upscaler_moves_no_declarations() {
        use host_sys::settings_link::{LsCapabilities, fake_set};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // (the renderer's generation is a hash that takes its locks and its upscalers' reasons in (gpu/vk/vk_menu.cpp
        // `menu_capabilities`), so choosing DLAA moved it, and a moved generation had the Insert menu read and lay out a
        // page again over the frames that followed, each past the 5 ms of CPU its frame listener may, until three of them
        // stopped the menu and its rows were gone (#3230, #3232, #3185, #3229). Choosing DLAA changes no list the
        // declarations are made of, so the generation holds and the page stays read.)
        let with = |generation| {
            fake_set(Some(LsCapabilities { n_sizes: 2, generation, ..LsCapabilities::default() }), None);
            generation_of(&[])
        };
        let free = with(0x1234_5678_9abc_def0);
        assert_eq!(with(0xabcd_ef12_3456_7890), free, "the locks moved with the Upscaler: the declarations kept");
        fake_set(None, None);
    }

    #[test]
    fn tap_tag_holds_the_tag_set_just_before_it() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use crate::settings::options::MemOptions;
        use host_sys::settings_link::fake_set;

        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        CAPS_WINDOW_HERE.with(|w| w.set(true));
        CAPS_KEPT_HERE.with(|k| *k.borrow_mut() = Default::default());
        let main = MainThread::for_tests();
        let path = format!("{}/../../mods/gameplay/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("gameplay mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        *services.settings.borrow_mut() =
            crate::settings::service::Settings::new(Arc::new(MemOptions::default()), Box::new(|_, _| None));
        services.settings.borrow_mut().declare_native("system/gameplay", Version::new(1, 0, 0), &decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        host_sys::devices::fake::with(|f| f.nfc_tags = vec!["a.bin".into(), "b.bin".into()]);
        super::super::devices::list_nfc_for_tests();
        let mut caps = LsCapabilities { n_nfc_tags: 2, ..LsCapabilities::default() };
        caps.nfc_tags[0][0] = b'a';
        caps.nfc_tags[1][0] = b'b';
        fake_set(Some(caps), None);
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let menu = ModId::new("system/menu");
        let mut host = NoHost;
        let mut cx = CallCx::on_main(&main, &menu, &mut host);
        let settlements = Arc::new(crate::call::Settlements::default());
        let asked = || host_sys::devices::fake::with(|f| std::mem::take(&mut f.asked));
        asked();
        // (set A then press, no frame between: the queued edit's tag)
        SettingsHostApi::set(&services, &mut cx, "nfc_tag", 1, settlements.promise(1)).expect("set");
        SettingsHostApi::press(&services, &mut cx, "tap_tag", settlements.promise(2)).expect("press");
        assert_eq!(asked(), ["tap 0"], "set, then press: the tag just set");
        // (the edit committed, a second one queued: the newest again)
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        SettingsHostApi::set(&services, &mut cx, "nfc_tag", 2, settlements.promise(3)).expect("set");
        SettingsHostApi::press(&services, &mut cx, "tap_tag", settlements.promise(4)).expect("press");
        assert_eq!(asked(), ["tap 1"]);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        SettingsHostApi::press(&services, &mut cx, "tap_tag", settlements.promise(5)).expect("press");
        assert_eq!(asked(), ["tap 1"], "committed: the held value");
        CAPS_WINDOW_HERE.with(|w| w.set(false));
        fake_set(None, None);
    }

    #[test]
    fn restart_now_saves_before_it_restarts() {
        use std::cell::RefCell;
        let log = RefCell::new(Vec::new());
        restart_now(&|| log.borrow_mut().push("options".to_owned()), &|a| log.borrow_mut().push(format!("{a:?}")));
        assert_eq!(*log.borrow(), ["options", "SaveCache", "Press(\"restart\")"], "the saves first, then the restart");
    }

    #[test]
    fn the_rows_read_tell_the_renderer_the_page_shown() {
        use std::cell::RefCell;
        let row = |key: &str, tab: &str| MenuRow {
            mod_id: "system/audio".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind: SettingKind::Button,
            section: crate::settings::Section {
                tab: tab.to_owned().into(),
                heading: "".into(),
                order: 0,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::None,
            text: String::new(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::None,
            shown: true,
            locked: String::new(),
            preset_changed: false,
            native: crate::settings::NativeUse::default(),
        };
        let rows = [row("test_microphone", "audio"), row("vsync", "graphics"), row("fov", "mods")];
        let log = RefCell::new(Vec::new());
        let act = |a: link::Action<'_>| log.borrow_mut().push(format!("{a:?}"));
        let mut told = None;
        tell_page(&mut told, &rows, &["@question", "test_microphone"], &act);
        tell_page(&mut told, &rows, &["test_microphone"], &act);
        tell_page(&mut told, &rows, &["fov", "recording_1"], &act);
        tell_page(&mut told, &rows, &["vsync"], &act);
        tell_page(&mut told, &rows, &["test_microphone"], &act);
        tell_page(&mut told, &rows, &[], &act);
        tell_page(&mut told, &rows, &[], &act);
        tell_page(&mut told, &rows, &["test_microphone"], &act);
        assert_eq!(
            *log.borrow(),
            ["Page(\"audio\")", "Page(\"graphics\")", "Page(\"audio\")", "Page(\"\")", "Page(\"audio\")"],
            "Audio told once (the mic test runs there: devices.rs), nothing for keys of no placed row, then Graphics; \
             a read of no key tells no page once (the Mods tab: the mic test stops), and Audio again after it"
        );
    }

    #[test]
    fn a_negative_value_is_a_rows_and_a_slots_bits_only_a_bindings() {
        assert!(set_takes(false, -1), "the Frame rate cap's Uncapped, -1: a choice's value, not a binding's slot");
        assert!(set_takes(false, 6));
        assert!(!set_takes(true, -1), "a binding's set with the slot bits is bind's");
        assert!(!set_takes(true, bind::ASK | 3));
        assert!(set_takes(true, 3));
    }

    use super::*;

    /// A mod's permission prompt waiting is in the status (`prompt`): the menu shows the Mods tab, which draws it, while
    /// it waits. Without it the menu opened for a prompt on whatever tab was chosen, with nothing to answer, and opened
    /// again at once when closed: stuck open.
    #[test]
    fn a_waiting_permission_prompt_is_in_the_status() {
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        assert_eq!(s.status_raw()["prompt"], json!(false), "none waits");
        let m = crate::manifest::parse(
            br#"{"id":"a/b","name":"B","version":"1.0.0","api":"0.3","runtime":"js","entry":"m.js","permissions":["ui.hud"]}"#,
            crate::manifest::Reader::Player,
        )
        .unwrap();
        {
            let mut p = s.perms.borrow_mut();
            p.set_prompts_drawn(true);
            p.prompt_start(&m, vec![crate::manifest::ManifestPermission::parse("ui.hud").unwrap()], false);
        }
        assert_eq!(s.status_raw()["prompt"], json!(true), "one waits");
        let serial = s.perms.borrow().menu().waiting();
        s.perms.borrow().answer(serial, true);
        assert_eq!(s.status_raw()["prompt"], json!(false), "answered");
    }

    /// The texts a mod reads are its words: each looked up (a key its strings lack is itself, filled), a binding's
    /// inputs each, a text row's the player's as typed.
    #[test]
    fn the_texts_read_are_the_mods_words() {
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        let id = ModId::new("system/menu");
        let row =
            |text: J| json!({ "value": 0, "text": text, "hint": text_json(""), "locked": text_json("Locked here") });
        let r = s.said_row(&id, false, row(json!({ "key": "%ux%u", "vars": [1920, 1080] })));
        assert_eq!(r["text"], "1920x1080");
        assert_eq!(r["hint"], "");
        assert_eq!(r["locked"], "Locked here");
        assert_eq!(s.said_row(&id, false, row(text_json("A\tF7")))["text"], "A\tF7");
        assert_eq!(s.said_row(&id, true, row(text_json("%d typed")))["text"], "%d typed");
        assert_eq!(s.said_row(&id, false, J::Null), J::Null);
        let d = s.said(
            &id,
            json!({ "label": text_json("VSync"), "choices": [text_json("Off"), name_json("HDMI-1")],
            "verb": text_json("") }),
            &["label", "choices", "verb"],
        );
        assert_eq!(d, json!({ "label": "VSync", "choices": ["Off", "HDMI-1"], "verb": "" }));
    }

    /// A pushed row is worded for each mod that watches it in its own strings (`rowsChanged` as `rows` gives it).
    #[test]
    fn two_mods_each_get_their_own_words() {
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        let (menu, other) = (ModId::new("system/menu"), ModId::new("system/overlay"));
        s.word_for_tests(&menu, "Off", "Aus");
        let row = json!({ "value": 0, "text": text_json("Off"), "hint": text_json(""), "locked": text_json("") });
        assert_eq!(s.said_row(&menu, false, row.clone())["text"], "Aus");
        assert_eq!(s.said_row(&other, false, row)["text"], "Off");
    }

    #[test]
    fn a_binding_input_is_its_slots_code() {
        let j = |t: &str| Json::parse(t).expect("json");
        assert_eq!(input_code(0, &j("5")).expect("pad"), (0, Some(5)));
        assert_eq!(input_code(2, &j("null")).expect("clear"), (2, None));
        assert_eq!(input_code(4, &j("true")).expect("toggle"), (4, Some(1)));
        assert!(input_code(2, &j("5")).is_err(), "a key by its name");
        assert!(input_code(0, &j("\"F7\"")).is_err(), "a pad's input by its code");
        assert!(input_code(5, &j("1")).is_err(), "no slot 5");
        assert!(input_code(0, &j("65535")).is_err(), "the clear code is null's");
        // (a control's key is read held: the wheel's notches, only pressed, are a mod's action's alone)
        assert_eq!(input_code(2, &j("\"MouseMiddle\"")).expect("a mouse button"), (2, Some(0x04)));
        assert!(input_code(2, &j("\"WheelUp\"")).is_err(), "the wheel is no control's key");
        assert!(input_code(3, &j("\"WheelDown\"")).is_err(), "the wheel is no control's key");
    }

    /// A choice of the graphics area's, as the settings service gives its row.
    fn choice(key: &str, own: &[&'static str], list: Option<&str>, value: i64) -> MenuRow {
        MenuRow {
            mod_id: "system/graphics".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind: SettingKind::Choice { choices: own.to_vec().into(), hints: Vec::new().into() },
            section: crate::settings::Section {
                tab: "graphics".into(),
                heading: "".into(),
                order: 0,
                after: None,
                before: None,
            },
            restart: true,
            preset_exempt: true,
            value: SettingValue::Int(value),
            text: String::new(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::Int(0),
            shown: true,
            locked: String::new(),
            preset_changed: false,
            native: crate::settings::NativeUse { choices_from: list.map(str::to_owned), ..Default::default() },
        }
    }

    #[test]
    fn a_row_declared_again_with_another_format_or_default_moves_the_generation_on() {
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let first = choice("upscale_sharpness", &["Off", "On"], None, 0);
        let (mut unit, mut scale, mut default) = (first.clone(), first.clone(), first.clone());
        unit.format = crate::settings::Format::PERCENT;
        scale.format.scale = Some(0.1);
        default.default = SettingValue::Int(1);
        // (each list kept alive to the end: the generation is kept by the list's address, as the service swaps it)
        let lists: Vec<Vec<MenuRow>> = [first, unit, scale, default].into_iter().map(|r| vec![r]).collect();
        let g: Vec<u64> = lists.iter().map(|l| generation_of(l)).collect();
        assert_ne!(g[1], g[0], "another unit: the page laid out again");
        assert_ne!(g[2], g[0], "another display scale");
        assert_ne!(g[3], g[0], "another default");
    }

    #[test]
    fn a_choices_list_and_its_texts_are_this_pcs() {
        let mut caps = LsCapabilities { n_sizes: 2, n_locked: 1, ..LsCapabilities::default() };
        caps.sizes[0] = host_sys::settings_link::LsSize {
            w: 2560,
            h: 1440,
            picture_w: 3440,
            picture_h: 1440,
            ..Default::default()
        };
        caps.sizes[1] = host_sys::settings_link::LsSize { w: 3840, h: 2160, native: 1, ..Default::default() };
        caps.locked[0].key[..10].copy_from_slice(b"output_res");
        caps.locked[0].why[..4].copy_from_slice(b"Busy");
        let r = choice("output_res", &["2048x1152 (16:9)"], Some("outputSizes"), 2);
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!((d["lo"].clone(), d["hi"].clone()), (json!(0), json!(2)), "its own, then the PC's two");
        assert_eq!(
            d["choices"][1],
            json!({ "key": "%ux%u (%s)", "vars": [3440, 1440, "21:9"] }),
            "the picture it makes"
        );
        assert_eq!(d["choices"][2], json!({ "key": "%ux%u (%s, Native)", "vars": [3840, 2160, "16:9"] }));
        assert_eq!(d["shownOrder"], json!([2, 1, 0]), "the most pixels first, the game's own among them");
        assert_eq!(d["notPickable"], json!([]));
        let st = service_state_json(&r, Some(&caps), true);
        assert_eq!(st["text"], d["choices"][2]);
        assert_eq!(st["locked"], text_json("Busy"), "locked here, as the renderer says why");
        assert_eq!(st["hint"], text_json("Takes effect after a restart"));
        assert_eq!(service_value(&r, 3), None, "past the list");
        let none = service_decl_json(&r, None);
        assert_eq!(none["hi"], 0, "no capabilities yet: its own choice alone");
    }

    /// The Aspect ratio offers the two pictures the host draws, `ultrawide=0` the game's 16:9 and `ultrawide=1` the
    /// monitor's shape, the latter by the monitor's shape where it is known, then the other shapes of the Output
    /// resolution's sizes, each a move of the Output resolution to a size of it. Since #2822 its shapes included 16:9 and
    /// the monitor's own again ("16:9", "32:9" on a 21:9 monitor), each saved as a number past 1 that the host reads as
    /// the monitor's shape, moving nothing: a "16:9" drew 21:9.
    #[test]
    fn the_aspect_ratio_offers_the_games_16_9_the_monitors_shape_then_the_others() {
        use crate::services::output::{Output, Screens, Start};
        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), crate::manifest::Reader::System)
            .expect("graphics");
        let spec = man.settings.iter().find(|s| s.id == "ultrawide").expect("the Aspect ratio");
        let crate::manifest::SettingType::Choice { options } = &spec.kind else { panic!("a choice") };
        let own: Vec<&'static str> = options.iter().map(|o| &*Box::leak(o.clone().into_boxed_str())).collect();
        let texts = |screen: Option<(u32, u32)>| {
            let start = Start { ultrawide: true, size: (2560, 1440), ..Start::default() };
            let o = Output::new(start, Screens { modes: Vec::new(), window: screen, main: screen });
            let mut caps = LsCapabilities::default();
            o.capabilities(&mut caps);
            let r = choice("ultrawide", &own, spec.native.choices_from.as_deref(), 1);
            let d = service_decl_json(&r, Some(&caps));
            d["choices"].as_array().expect("choices").iter().map(plain_text).collect::<Vec<_>>()
        };
        assert_eq!(texts(Some((3440, 1440))), ["Game's 16:9", "21:9 (monitor's)", "32:9"], "16:9 and 21:9 once");
        assert_eq!(texts(Some((1920, 1080))), ["Game's 16:9", "16:9 (monitor's)", "21:9", "32:9"]);
        assert_eq!(texts(Some((1600, 1200))), ["Game's 16:9", "4:3 (monitor's)", "21:9", "32:9"]);
        assert_eq!(texts(None), ["Game's 16:9", "Monitor's shape", "21:9", "32:9"], "the monitor's shape not known");
    }

    /// Under the Handheld profile (as the run started) the Aspect ratio offers the game's 16:9 and the monitor's shape
    /// alone, as v4.1.0 did: its other shapes are Output resolutions of them, and the Handheld profile draws its own
    /// size whatever the Output resolution.
    #[test]
    fn under_the_handheld_profile_the_aspect_ratio_offers_the_games_16_9_and_the_monitors_shape() {
        use crate::services::output::{Output, Screens, Start};
        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), crate::manifest::Reader::System)
            .expect("graphics");
        let spec = man.settings.iter().find(|s| s.id == "ultrawide").expect("the Aspect ratio");
        let crate::manifest::SettingType::Choice { options } = &spec.kind else { panic!("a choice") };
        let own: Vec<&'static str> = options.iter().map(|o| &*Box::leak(o.clone().into_boxed_str())).collect();
        let decl = |screen: Option<(u32, u32)>| {
            let start = Start { handheld: true, ultrawide: true, size: (2560, 1440), ..Start::default() };
            let o = Output::new(start, Screens { modes: Vec::new(), window: screen, main: screen });
            let mut caps = LsCapabilities::default();
            o.capabilities(&mut caps);
            let r = choice("ultrawide", &own, spec.native.choices_from.as_deref(), 1);
            service_decl_json(&r, Some(&caps))
        };
        let texts = |d: &J| d["choices"].as_array().expect("choices").iter().map(plain_text).collect::<Vec<_>>();
        let wide = decl(Some((3440, 1440)));
        assert_eq!(texts(&wide), ["Game's 16:9", "21:9 (monitor's)"]);
        assert_eq!(wide["hi"], 1, "its two values");
        assert_eq!(texts(&decl(Some((1920, 1080)))), ["Game's 16:9", "16:9 (monitor's)"]);
        assert_eq!(texts(&decl(Some((1280, 800)))), ["Game's 16:9", "16:10 (monitor's)"]);
        assert_eq!(texts(&decl(None)), ["Game's 16:9", "Monitor's shape"], "the monitor's shape not known");
    }

    /// The Output resolution's list: Custom first, then the most pixels first, of the sizes that make one picture the
    /// one whose own size it is first; each size still settable (the menu lists a picture once by its text); an empty
    /// Custom no value to set (the menu asks for a size), never a size to save.
    #[test]
    fn the_output_list_is_custom_then_each_picture_once_largest_first() {
        use host_sys::settings_link::LsSize;
        let mut caps = LsCapabilities { n_sizes: 4, ..LsCapabilities::default() };
        let wide = |w, h| LsSize { w, h, picture_w: 5120, picture_h: 2160, ..Default::default() };
        caps.sizes[0] = wide(3840, 2160);
        caps.sizes[1] = wide(5120, 2880);
        caps.sizes[2] = LsSize { native: 1, ..wide(5120, 2160) };
        caps.sizes[3] = LsSize { custom: 1, ..Default::default() };
        let r = choice("output_res", &["2048x1152 (16:9)"], Some("outputSizes"), 3);
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!(d["shownOrder"], json!([4, 3, 1, 2, 0]), "Custom, 5120x2160's three, the game's own");
        assert_eq!(d["notPickable"], json!([4]), "the empty Custom alone");
        assert_eq!(d["choices"][3], json!({ "key": "%ux%u (%s, Native)", "vars": [5120, 2160, "21:9"] }));
        assert_eq!(d["choices"][4], text_json("Custom"));
        assert!(pickable_in(&r, &caps, 1) && pickable_in(&r, &caps, 3), "each size settable, 5120x2160's too");
        assert!(!pickable_in(&r, &caps, 4), "not an empty Custom");
        // (a Custom of the player's own: listed first, picked)
        caps.sizes[3] = LsSize { w: 3000, h: 1248, picture_w: 3000, picture_h: 1248, custom: 1, ..Default::default() };
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!(d["shownOrder"][0], json!(4));
        assert_eq!(d["notPickable"], json!([]));
        assert_eq!(d["choices"][4], text_json("Custom"));
    }

    /// The Output resolution's closed row: the list's picture and its shape, "Native" left to the list (a narrow row cut
    /// it to "1920x1080 (16:9, Nat..."); the game's 2560x1440 as the list names it; Custom's field says its size; a
    /// 16:9 size with the monitor's shape the picture the host draws on a 21:9 monitor.
    #[test]
    fn the_closed_output_row_is_its_size_and_shape_native_in_the_list() {
        use host_sys::settings_link::LsSize;
        let mut caps = LsCapabilities { n_sizes: 3, ..LsCapabilities::default() };
        let own = |w, h| LsSize { w, h, picture_w: w, picture_h: h, ..Default::default() };
        caps.sizes[0] = LsSize { native: 1, ..own(1920, 1080) };
        caps.sizes[1] = own(2560, 1440);
        caps.sizes[2] = LsSize { custom: 1, ..Default::default() };
        let r = choice("output_res", &["2048x1152 (16:9)"], Some("outputSizes"), 1);
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!(d["choices"][1], json!({ "key": "%ux%u (%s, Native)", "vars": [1920, 1080, "16:9"] }), "the list's");
        let closed = |v: i64| output_closed_text(&r, v, 0, &caps);
        assert_eq!(closed(1), Some(json!({ "key": "%ux%u (%s)", "vars": [1920, 1080, "16:9"] })), "the closed row's");
        assert_eq!(closed(2), Some(json!({ "key": "%ux%u (Game's)", "vars": [2560, 1440] })));
        assert_eq!(closed(3), None, "Custom: its field");
        assert_eq!(closed(0), None, "the game's own: its own choice's text");
        assert_eq!(closed(9), None, "past the sizes");
        // (the Aspect ratio at the monitor's shape with no run's Output known: the size as it is)
        assert_eq!(output_closed_text(&r, 1, 1, &caps), closed(1));
        // (a native 2560x1440, and a size whose picture is another past the budget: the list's picture and shape)
        caps.sizes[0] = LsSize { native: 1, ..own(2560, 1440) };
        caps.sizes[1] = LsSize { picture_w: 6256, picture_h: 1760, ..own(7680, 2160) };
        let closed = |v: i64| output_closed_text(&r, v, 0, &caps);
        assert_eq!(closed(1), Some(json!({ "key": "%ux%u (%s)", "vars": [2560, 1440, "16:9"] })));
        assert_eq!(closed(2), Some(json!({ "key": "%ux%u (%s)", "vars": [6256, 1760, "32:9"] })));
        // (the run's Output known, a 3440x1440 monitor: 1920x1080 with the monitor's shape is the picture drawn)
        caps.sizes[0] = LsSize { native: 1, ..own(1920, 1080) };
        let closed_at = |ultrawide: i64| output_closed_text(&r, 1, ultrawide, &caps);
        let screen = Some((3440, 1440));
        let start = crate::services::output::Start { ultrawide: true, size: (1920, 1080), ..Default::default() };
        let screens =
            crate::services::output::Screens { modes: vec![(1920, 1080), (3440, 1440)], window: screen, main: screen };
        crate::services::devices::set_output_for_tests(Some(crate::services::output::Output::new(start, screens)));
        assert_eq!(closed_at(1), Some(json!({ "key": "%ux%u (%s)", "vars": [2584, 1080, "21:9"] })), "widened");
        assert_eq!(closed_at(0), Some(json!({ "key": "%ux%u (%s)", "vars": [1920, 1080, "16:9"] })), "the game's 16:9");
        // (a saved Custom 16:9 size with the monitor's shape: the picture drawn; its field keeps 1600x904)
        caps.sizes[2] = LsSize { custom: 1, ..own(1600, 904) };
        let custom_at = |ultrawide: i64| output_closed_text(&r, 3, ultrawide, &caps);
        assert_eq!(custom_at(1), Some(json!({ "key": "%ux%u (%s)", "vars": [2160, 904, "21:9"] })), "Custom, widened");
        assert_eq!(custom_at(0), None, "Custom at the game's 16:9: the list's Custom");
        // (a headset following a 1296x1440 display: 2560x1440 with the monitor's shape the eye's 1296x1440, with the
        //  game's 16:9 picked while running the size itself, the picture the next start draws (BeanBot F19))
        let eye = Some((1296, 1440));
        let start =
            crate::services::output::Start { headset: true, ultrawide: true, size: (2560, 1440), ..Default::default() };
        let screens = crate::services::output::Screens { modes: vec![(2560, 1440)], window: eye, main: eye };
        let o = crate::services::output::Output::new(start, screens);
        let mut caps = LsCapabilities::default();
        o.capabilities(&mut caps);
        let at = caps.sizes().iter().position(|z| (z.w, z.h) == (2560, 1440)).expect("2560x1440 listed");
        crate::services::devices::set_output_for_tests(Some(o));
        let value = 1 + i64::try_from(at).unwrap();
        let eye_at = |ultrawide: i64| output_closed_text(&r, value, ultrawide, &caps);
        assert_eq!(eye_at(1), Some(json!({ "key": "%ux%u (%s)", "vars": [1296, 1440, "9:10"] })), "the eye");
        assert_eq!(eye_at(0), Some(json!({ "key": "%ux%u (Game's)", "vars": [2560, 1440] })), "the game's 16:9");
        crate::services::devices::set_output_for_tests(None);
    }

    /// [`pickable`] with these capabilities.
    fn pickable_in(r: &MenuRow, caps: &LsCapabilities, v: i64) -> bool {
        !not_pickable(r, Some(caps)).contains(&v)
    }

    #[test]
    fn the_menus_language_moves_the_generation_on() {
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        use host_sys::settings_link::{LsRendererStatus, fake_set};
        let lang = |code: &str| {
            let mut st = LsRendererStatus::default();
            st.menu_lang[..code.len()].copy_from_slice(code.as_bytes());
            fake_set(None, Some(st));
        };
        lang("en");
        let en = generation_of(&[]);
        assert_eq!(generation_of(&[]), en, "the same while nothing changed");
        lang("fr");
        let fr = generation_of(&[]);
        assert_ne!(fr, en, "another language: the menu's texts made again");
        assert!(fr < 1 << 53, "a number JavaScript holds exactly");
        lang("en");
        assert_eq!(generation_of(&[]), en, "back to English");
        fake_set(None, None);
    }

    #[test]
    fn every_capability_list_moves_the_generation_on() {
        use host_sys::settings_link::{LsCapabilities, fake_set};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // (what the declarations' choices are made of, as the renderer's own generation takes them in,
        // gpu/vk/settings/caps.cpp fill_capabilities: each change has the menu read its declarations again)
        let with = |caps: LsCapabilities| {
            fake_set(Some(caps), None);
            generation_of(&[])
        };
        let base = with(LsCapabilities::default());
        let mut changed: Vec<(&str, LsCapabilities)> = Vec::new();
        let c = LsCapabilities { n_sizes: 3, ..Default::default() };
        changed.push(("an output size", c));
        let c = LsCapabilities { n_monitors: 2, ..Default::default() };
        changed.push(("a monitor", c));
        let c = LsCapabilities { n_gpus: 2, ..Default::default() };
        changed.push(("a GPU", c));
        let mut c = LsCapabilities::default();
        c.sizes[0].w = 1920;
        changed.push(("an output size's contents", c));
        let mut c = LsCapabilities::default();
        c.monitors[0][0] = b'a';
        changed.push(("a monitor's contents", c));
        let mut c = LsCapabilities::default();
        c.gpus[0][0] = b'a';
        changed.push(("a GPU's contents", c));
        let mut c = LsCapabilities::default();
        c.menu_langs[0][0] = b'a';
        changed.push(("a menu language", c));
        let mut c = LsCapabilities::default();
        c.game_langs[0][0] = b'a';
        changed.push(("a game language", c));
        for (what, set_count) in [
            ("menu languages", (|c: &mut LsCapabilities| c.n_menu_langs = 1) as fn(&mut LsCapabilities)),
            ("game languages", |c: &mut LsCapabilities| c.n_game_langs = 1),
            ("ReShade presets", |c: &mut LsCapabilities| c.n_reshade_files = 1),
            ("audio outputs", |c: &mut LsCapabilities| c.n_outputs = 1),
            ("microphones", |c: &mut LsCapabilities| c.n_mics = 1),
            ("aspects", |c: &mut LsCapabilities| c.n_aspects = 1),
            ("NFC tags", |c: &mut LsCapabilities| c.n_nfc_tags = 1),
            ("the frame generation ceiling", |c: &mut LsCapabilities| c.fg_maker_most = 1),
        ] {
            let mut c = LsCapabilities::default();
            set_count(&mut c);
            changed.push((what, c));
        }
        let c = LsCapabilities { has: 1, ..Default::default() };
        changed.push(("a capability", c));
        let c = LsCapabilities { refresh_mhz: 120_000, ..Default::default() };
        changed.push(("the refresh rate", c));
        let mut c = LsCapabilities::default();
        c.reshade_files[0][0] = b'a';
        changed.push(("a ReShade preset", c));
        let mut c = LsCapabilities::default();
        c.outputs[0][0] = b'a';
        changed.push(("an audio output", c));
        let mut c = LsCapabilities::default();
        c.mics[0][0] = b'a';
        changed.push(("a microphone", c));
        let mut c = LsCapabilities::default();
        c.nfc_tags[0][0] = b'a';
        changed.push(("an NFC tag", c));
        for (what, caps) in changed {
            let g = with(caps);
            assert_ne!(g, base, "{what}: the declarations read again");
            assert!(g < 1 << 53, "a number JavaScript holds exactly");
        }
        fake_set(None, None);
    }

    #[test]
    fn a_lock_or_an_upscalers_reason_moves_the_rows_not_the_generation() {
        use host_sys::settings_link::{LsCapabilities, fake_set};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // (the Upscaler changed to DLAA: the renderer locks Render resolution, and says why; nothing the declarations
        // are made of changed, so the menu must not read and lay out every tab again, past its 5 ms a frame)
        let free = LsCapabilities { n_sizes: 2, ..LsCapabilities::default() };
        let mut locked = free.clone();
        locked.n_locked = 1;
        locked.locked[0].key[..10].copy_from_slice(b"resolution");
        locked.locked[0].why[..4].copy_from_slice(b"DLAA");
        let mut why = free.clone();
        why.upscaler_why[1][..5].copy_from_slice(b"No FP");
        fake_set(Some(free.clone()), None);
        let (g, state) = (generation_of(&[]), caps_hashes().1);
        for (what, caps) in [("a lock", locked), ("an upscaler's reason", why)] {
            fake_set(Some(caps), None);
            assert_eq!(generation_of(&[]), g, "{what}: the same generation, the declarations kept");
            assert_ne!(caps_hashes().1, state, "{what}: the rows' state moved, so they are pushed again");
        }
        fake_set(Some(free), None);
        assert_eq!(caps_hashes().1, state, "back as it was");
        fake_set(None, None);
    }

    #[test]
    fn the_ceiling_the_frame_engine_reports_moves_the_declarations_on() {
        use host_sys::settings_link::{LsCapabilities, fake_set};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // (Frame gen. multiplier stops at the most frames this PC's engine makes: 2x on an RTX 40 at NVIDIA DLSS
        // Frame Generation, 6x on an RTX 50, and nothing stops it at Built-in (#1486). The declaration keeps that
        // stop, and the locks that come and go with the engine no longer move the generation (#3223), so the
        // ceiling itself has to: a PC that leaves DLSS FG would keep its slider capped at 2x for good.)
        let mut r = choice("frame_generation_multiplier", &[], None, 2);
        r.kind = SettingKind::Slider { lo: 2, hi: 8, step: 1 };
        r.default = SettingValue::Int(2);
        r.native.choice_top = Some("fgMakerMost".into());
        let mut gens = Vec::new();
        for (most, want) in [(1u8, 2), (5, 6), (0, 8)] {
            let caps = LsCapabilities { fg_maker_most: most, ..LsCapabilities::default() };
            fake_set(Some(caps.clone()), None);
            assert_eq!(service_decl_json(&r, Some(&caps))["hi"], json!(want), "{want}x at fg_maker_most {most}");
            gens.push(generation_of(&[]));
        }
        assert_ne!(gens[0], gens[1], "a higher ceiling: the declarations read again, the slider stops at 6x");
        assert_ne!(gens[1], gens[2], "and as it goes away, they read again for the full 8x");
        fake_set(None, None);
    }

    #[test]
    fn a_custom_output_size_is_checked_as_its_field_did() {
        use crate::settings::output_text_line as line;
        assert_eq!(line(""), Ok("0x0".to_owned()), "emptied: the game's own");
        assert_eq!(line(" 3443x1441 "), Ok("3440x1440".to_owned()), "each rounded down to a multiple of 8");
        assert!(line("3440").is_err(), "no height");
        assert!(line("600x400").is_err(), "too small");
        assert!(line("1000x1000").is_err(), "squarer than 5:4");
        assert!(line("5760x1080").is_ok() && line("5768x1080").is_err(), "48:9 at most");
    }

    #[test]
    fn a_choice_this_pc_cannot_run_is_listed_only_while_it_is_the_value() {
        let mut r = choice("dlss", &["Game's own", "NVIDIA DLSS", "AMD FSR 4", "AMD FSR 3.1"], None, 0);
        r.native.choice_needs = vec![String::new(), "dlss".into(), "fsr4".into(), "fsr3".into()];
        r.native.shown_order = vec![0, 3, 2, 1];
        let at = |c: &str| host_sys::settings_link::CAP_NAMES.iter().position(|n| *n == c).unwrap();
        let caps = LsCapabilities { has: 1 << at("fsr3"), ..LsCapabilities::default() };
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!(d["notPickable"], json!([1, 2]), "DLSS and FSR 4 do not run here: not offered");
        assert_eq!(d["choices"].as_array().map(Vec::len), Some(4), "the values keep their numbers");
        assert_eq!(d["shownOrder"], json!([0, 3, 2, 1]), "its list's order, by value");
        assert_eq!(service_decl_json(&r, None)["notPickable"], json!([]), "no capabilities yet: every one offered");
        // (a saved DLSS on a PC without it: still the value, shown by its name)
        r.value = SettingValue::Int(1);
        assert_eq!(service_state_json(&r, Some(&caps), false)["text"], text_json("NVIDIA DLSS"));
    }

    #[test]
    fn frame_generation_target_filters_stops_and_labels_display_hz() {
        let mut r = choice("frame_generation_target", &["Display Hz", "60", "72", "90", "120"], None, 4);
        r.native.choice_top = Some("displayHzTarget".into());

        // Unknown refresh: all stops remain visible and Display Hz has no (N) suffix.
        let d0 = service_decl_json(&r, Some(&LsCapabilities::default()));
        assert_eq!((d0["lo"].clone(), d0["hi"].clone()), (json!(0), json!(4)));
        assert_eq!(d0["choices"][0], text_json("Display Hz"));

        // 60 Hz display: stops above 60 are hidden (hi == 1), Display Hz shows "(60)",
        // and a saved INI value of 4 (120 FPS) is preserved without mutation.
        let caps60 = LsCapabilities { refresh_mhz: 60_000, ..LsCapabilities::default() };
        let d60 = service_decl_json(&r, Some(&caps60));
        assert_eq!((d60["lo"].clone(), d60["hi"].clone()), (json!(0), json!(1)));
        assert_eq!(d60["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 60] }));
        assert_eq!(service_state_json(&r, Some(&caps60), false)["value"], json!(4));

        // 90 Hz and 119.98 Hz (~120 Hz) displays expose stops up to 90 and 120 respectively.
        let caps90 = LsCapabilities { refresh_mhz: 90_000, ..LsCapabilities::default() };
        let d90 = service_decl_json(&r, Some(&caps90));
        assert_eq!(d90["hi"], json!(3));
        assert_eq!(d90["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 90] }));

        let caps120 = LsCapabilities { refresh_mhz: 119_980, ..LsCapabilities::default() };
        let d120 = service_decl_json(&r, Some(&caps120));
        assert_eq!(d120["hi"], json!(4));
        assert_eq!(d120["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 120] }));
    }

    #[test]
    fn frame_rate_cap_first_offset_feeds_framegen_hints() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use crate::settings::when::Names;

        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("graphics mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        services.settings.borrow_mut().declare_native("system/graphics", Version::new(1, 0, 0), &decls);
        // Switch frame_generation to Auto (choice index 1); leave frame_rate_cap at its mod.toml default (choice index 2 = "60 (the console's)", first = -2 -> INI 0).
        services.settings.borrow().menu().set("system/graphics", "frame_generation", SettingValue::Int(1));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);

        let caps120 = LsCapabilities { refresh_mhz: 120_000, ..LsCapabilities::default() };
        let status = link::LsRendererStatus::default();
        let (cap_val, hint) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.uxHint"))
        });
        assert_eq!(
            cap_val,
            Some(crate::settings::when::Val::Int(0)),
            "default choice index 2 + first (-2) = INI 0 (60 FPS)"
        );
        assert_eq!(
            hint,
            Some(json!({
                "key": "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                "vars": [60, 120, 2, 2, 60]
            }))
        );

        // Choice index 0 ("45", first = -2 -> INI -2) resolves to 45 FPS and triggers the uneven-pacing warning.
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap", SettingValue::Int(0));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let (cap_45, warn) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.uxHint"))
        });
        assert_eq!(cap_45, Some(crate::settings::when::Val::Int(-2)));
        assert_eq!(
            warn,
            Some(json!({
                "key": "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                "vars": [45, 120, 120, "30, 40, 60"]
            }))
        );

        // Choice index 9 ("Custom", first = -2 -> INI 7) reads frame_rate_cap_custom (40 FPS -> 40 -> 120 FPS 3x).
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap", SettingValue::Int(9));
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap_custom", SettingValue::Int(40));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let (cap_custom, hint_40) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.capHint"))
        });
        assert_eq!(cap_custom, Some(crate::settings::when::Val::Int(7)));
        assert_eq!(
            hint_40,
            Some(json!({
                "key": "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                "vars": [40, 120, 3, 3, 40]
            }))
        );
    }

    #[test]
    fn a_row_a_capability_hides_is_not_shown() {
        let mut r = choice("nvidia_reflex", &["Off", "On"], None, 0);
        r.native.needs = Some("reflex".into());
        assert_eq!(service_state_json(&r, None, false)["shown"], false);
        let caps = LsCapabilities { has: 1 << 9, ..LsCapabilities::default() };
        assert_eq!(service_state_json(&r, Some(&caps), false)["shown"], true, "Reflex here");
    }

    #[test]
    fn a_game_rows_scale_and_lock_reach_the_menu() {
        let r = MenuRow {
            mod_id: "system/grass".into(),
            key: "sim_turf_fade_start".into(),
            label: "Fade start".into(),
            help: String::new(),
            kind: SettingKind::Slider { lo: 0, hi: 649, step: 1 },
            section: crate::settings::Section {
                tab: "sim_turf_settings".into(),
                heading: "".into(),
                order: 20,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::Int(64),
            text: "6.4m".into(),
            format: crate::settings::Format { unit: "m".into(), default_text: None, scale: Some(0.1) },
            default: SettingValue::Int(0),
            shown: true,
            locked: "Visit an area with simulated turf to tune it.".into(),
            preset_changed: false,
            native: crate::settings::NativeUse::default(),
        };
        let d = service_decl_json(&r, None);
        assert_eq!(d["displayScale"], json!(0.1));
        assert_eq!(d["unit"], "m");
        let s = service_state_json(&r, None, false);
        assert_eq!(s["locked"], json!({ "key": "Visit an area with simulated turf to tune it.", "vars": [] }));
        assert_eq!(s["value"], 64, "the value unscaled");
        assert_eq!(service_text(&r, 125, None), text_json("12.5m"), "a value's text scaled");
        let plain = MenuRow { format: crate::settings::Format::PLAIN, locked: String::new(), ..r };
        assert_eq!(service_decl_json(&plain, None)["displayScale"], J::Null);
        assert_eq!(service_state_json(&plain, None, false)["locked"], json!({ "key": "", "vars": [] }));
    }

    #[test]
    fn a_bindings_inputs_and_question_are_the_hosts() {
        use host_sys::bindings::fake;
        host_sys::fake::reset();
        let a = hb::button_of("bind_a").expect("a control");
        let b = hb::button_of("bind_b").expect("a control");
        fake::bind(hb::Set::Pad, a, 0, 1);
        fake::bind(hb::Set::Key, a, 0, 0x76);
        fake::bind(hb::Set::Key, b, 0, 0x20);
        let r = MenuRow {
            mod_id: "system/controls".into(),
            key: "bind_a".into(),
            label: "A".into(),
            help: String::new(),
            kind: SettingKind::Binding { pad: true, toggle: true },
            section: crate::settings::Section {
                tab: "controls_page".into(),
                heading: "bindings".into(),
                order: 10,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::Bool(true),
            text: "On".into(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::Bool(false),
            shown: true,
            locked: String::new(),
            preset_changed: false,
            native: crate::settings::NativeUse::default(),
        };
        let j = binding_json(Some(&r), a, 0, false);
        assert_eq!(j["pad"][0], json!({ "key": "A", "vars": [] }), "the Switch's names");
        assert_eq!(j["pad"][1], json!({ "key": "None", "vars": [] }));
        assert_eq!(j["keys"][0], json!({ "key": "F7", "vars": [] }));
        assert_eq!(j["keys"][1], json!({ "key": "None", "vars": [] }));
        assert_eq!(j["toggle"], json!({ "key": "On", "vars": [] }));
        assert_eq!(j["isDefault"], false, "its toggle is not its default");
        assert_eq!(j["inputs"].as_array().map(Vec::len), Some(22), "None, then the gamepad's 21");
        assert_eq!(j["inputs"][0], json!({ "code": null, "name": { "key": "None", "vars": [] } }), "None unbinds");
        assert_eq!(j["inputs"][0]["name"], j["pad"][1], "an unbound slot shows None, not the first button");
        let q = binding_question(a, bind::KEY[1], Some(0x20), 0, false);
        assert_eq!(
            q,
            json!({ "key": "%s is used by %s.", "vars": [{ "key": "Space", "vars": [] },
            { "key": "%s", "vars": [{ "key": "B", "vars": [] }] }] })
        );
        assert_eq!(binding_question(a, bind::KEY[1], Some(0x41), 0, false)["key"], "", "no other control uses it");
        assert_eq!(binding_text(a, 0, false), "A\tNone\tF7\tNone\tB\tR4", "its inputs, then names of its choices");
        assert_eq!(binding_text(a, 0, true), "A\tNone\tF7\tNone\tB\tGR", "no paddle bound: the choices' name moves it");
        assert_eq!(
            binding_json(None, hb::SPRINT, 0, false)["toggle"],
            json!({ "key": "On", "vars": [] }),
            "Sprint's, by default"
        );
    }

    /// `settingsHost.texts` for a `textWhen` slider (like `pad_speaker_sync`, 51 stops) or a `choicesFrom` choice
    /// must resolve capabilities at most once per call rather than once or twice per value (each `fill_capabilities`
    /// FFI call probes upscalers and hashes lists on the main thread, exceeding the 5 ms script budget on 51 stops).
    #[test]
    fn texts_reads_capabilities_once_across_all_values() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        // (it sets the stand-in renderer, which every test of this binary shares)
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let audio_path = format!("{}/../../mods/audio/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let audio_man = parse_toml(&std::fs::read(audio_path).expect("audio mod.toml"), Reader::System).expect("parse");
        let audio_decls: Vec<SettingDecl> = audio_man.settings.iter().map(decl_of).collect();
        let gfx_path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let gfx_man = parse_toml(&std::fs::read(gfx_path).expect("graphics mod.toml"), Reader::System).expect("parse");
        let gfx_decls: Vec<SettingDecl> = gfx_man.settings.iter().map(decl_of).collect();

        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        services.settings.borrow_mut().declare_native("system/audio", Version::new(1, 0, 0), &audio_decls);
        services.settings.borrow_mut().declare_native("system/graphics", Version::new(1, 0, 0), &gfx_decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);

        let mut caps = LsCapabilities { n_sizes: 3, ..LsCapabilities::default() };
        caps.sizes[0] = link::LsSize { w: 1280, h: 720, picture_w: 1280, picture_h: 720, ..link::LsSize::default() };
        caps.sizes[1] =
            link::LsSize { w: 1920, h: 1080, picture_w: 1920, picture_h: 1080, native: 1, ..link::LsSize::default() };
        caps.sizes[2] = link::LsSize { w: 2560, h: 1440, picture_w: 2560, picture_h: 1440, ..link::LsSize::default() };
        link::fake_set(Some(caps), Some(link::LsRendererStatus::default()));

        /// Counts the calls told of work no budget counts.
        struct NoHost(std::rc::Rc<std::cell::Cell<usize>>);
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
            fn uncounted(&mut self, _: i64, _: i64) {
                self.0.set(self.0.get() + 1);
            }
        }

        let menu_id = ModId::new("system/menu");
        let uncounted = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut h = NoHost(std::rc::Rc::clone(&uncounted));
        let mut cx = CallCx::on_main(&main, &menu_id, &mut h);

        // 51-value textWhen slider (pad_speaker_sync: -250..=250 step 10).
        let sync_values: Vec<i64> = (-25..=25).map(|i| i * 10).collect();
        let sync_json = Json::from_value(&json!(sync_values)).expect("values json");
        link::fake_capabilities_reset_asked();
        let out = SettingsHostApi::texts(&services, &mut cx, "pad_speaker_sync", &sync_json)
            .expect("texts")
            .to_value()
            .expect("value");
        let asked_sync = link::fake_capabilities_asked();
        let list = out.as_array().expect("array");
        assert_eq!(list.len(), 51);
        assert_eq!(list[0], "TV waits 250 ms");
        assert_eq!(list[25], "0 ms");
        assert_eq!(list[50], "Controller waits 250 ms");
        assert!(asked_sync <= 1, "expected <= 1 capabilities() call for 51 textWhen values, got {asked_sync}");

        // choicesFrom choice (output_res: own choice + 3 sizes).
        let res_json = Json::from_value(&json!([0, 1, 2, 3])).expect("res values");
        link::fake_capabilities_reset_asked();
        let out = SettingsHostApi::texts(&services, &mut cx, "output_res", &res_json)
            .expect("texts")
            .to_value()
            .expect("value");
        let asked_res = link::fake_capabilities_asked();
        let list = out.as_array().expect("array");
        assert_eq!(list[1], "1280x720 (16:9)");
        assert_eq!(list[2], "1920x1080 (16:9, Native)");
        assert_eq!(list[3], "2560x1440 (Game's)");
        assert!(asked_res <= 1, "expected <= 1 capabilities() call for 4 choicesFrom values, got {asked_res}");

        // decls() caches per (mod_id, generation, keys, pages) and invalidates when generation moves on.
        let empty_keys = Json::from_value(&json!([])).expect("keys");
        let gfx_pages = Json::from_value(&json!(["graphics"])).expect("pages");
        let d1 = SettingsHostApi::decls(&services, &mut cx, &empty_keys, &gfx_pages)
            .expect("decls 1")
            .to_value()
            .expect("v1");
        // (a page's first read a generation is the menu's in no budget: several ms on a slow CPU, the menu stopped)
        assert_eq!(uncounted.get(), 1, "an uncached decls is counted in no budget");
        link::fake_capabilities_reset_asked();
        let d2 = SettingsHostApi::decls(&services, &mut cx, &empty_keys, &gfx_pages)
            .expect("decls 2")
            .to_value()
            .expect("v2");
        assert_eq!(d1, d2, "cached decls match");
        assert_eq!(uncounted.get(), 1, "a cached decls is counted as any call is");
        assert_eq!(link::fake_capabilities_asked(), 1, "cache hit only checks generation, does not rebuild decls");

        let mut caps2 = LsCapabilities { generation: 99, ..LsCapabilities::default() };
        caps2.n_sizes = 1;
        caps2.sizes[0] = link::LsSize { w: 3840, h: 2160, picture_w: 3840, picture_h: 2160, ..link::LsSize::default() };
        link::fake_set(Some(caps2), Some(link::LsRendererStatus::default()));
        let d3 = SettingsHostApi::decls(&services, &mut cx, &empty_keys, &gfx_pages)
            .expect("decls 3")
            .to_value()
            .expect("v3");
        assert_ne!(d3["generation"], d1["generation"], "new capabilities generation invalidates decls cache");

        // Selecting Default clears the missing bit without changing the device list.
        let device_keys = Json::from_value(&json!(["output_device"])).expect("device key");
        let empty_pages = Json::from_value(&json!([])).expect("pages");
        let caps = LsCapabilities::default();
        let missing = link::LsRendererStatus { row_bits: link::ROW_OUTPUT_MISSING, ..Default::default() };
        link::fake_set(Some(caps.clone()), Some(missing));
        let before = SettingsHostApi::decls(&services, &mut cx, &device_keys, &empty_pages)
            .expect("missing decl")
            .to_value()
            .expect("value");
        link::fake_set(Some(caps), Some(link::LsRendererStatus::default()));
        let after = SettingsHostApi::decls(&services, &mut cx, &device_keys, &empty_pages)
            .expect("available decl")
            .to_value()
            .expect("value");
        assert_ne!(before["generation"], after["generation"], "changed notifies subscribers");
        assert_eq!(before["decls"][0]["choices"].as_array().unwrap().len(), 2);
        assert_eq!(after["decls"][0]["choices"].as_array().unwrap().len(), 1);
        assert_eq!(before["decls"][0]["hi"], 1);
        assert_eq!(after["decls"][0]["hi"], 0);
    }

    /// `decls` hands the menu each setting's `wraps` and `stopsAtEnds` (game/crates/api/tests/menu_slider_ends.rs checks which
    /// settings declare them): Sharpness goes round, a stopping slider says it stops.
    #[test]
    fn decls_hand_the_menu_wraps_and_stops_at_ends() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        for m in ["graphics", "fog"] {
            let path = format!("{}/../../mods/{m}/mod.toml", env!("CARGO_MANIFEST_DIR"));
            let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("parse");
            let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
            services.settings.borrow_mut().declare_native(&format!("system/{m}"), Version::new(1, 0, 0), &decls);
        }
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        link::fake_set(Some(LsCapabilities::default()), Some(link::LsRendererStatus::default()));
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let menu = ModId::new("system/menu");
        let mut h = NoHost;
        let mut cx = CallCx::on_main(&main, &menu, &mut h);
        let keys = Json::from_value(&json!(["sharpness", "fog_ground_near_density"])).expect("keys");
        let out = SettingsHostApi::decls(&services, &mut cx, &keys, &Json::from_value(&json!([])).expect("pages"))
            .expect("decls")
            .to_value()
            .expect("value");
        let flags = |key: &str| {
            out["decls"].as_array().expect("decls").iter().find(|d| d["key"] == key).map(|d| d["flags"].clone())
        };
        let sharp = flags("sharpness").expect("Sharpness declared");
        assert_eq!(sharp["wraps"], json!(true), "Sharpness goes round");
        assert_eq!(sharp["stopsAtEnds"], json!(false));
        let fog = flags("fog_ground_near_density").expect("the fog's Near density declared");
        assert_eq!(fog["stopsAtEnds"], json!(true), "a stopping slider says it stops");
        assert_eq!(fog["wraps"], json!(false));
    }

    /// A row's rule reads a hidden setting's value when the rule asks (no menu row of its own, `with_facts_in`): the
    /// fog's Ground scattering at the game's value says "Previous value" once its hidden setting has a value of its
    /// own, and not before.
    #[test]
    fn a_rule_reads_a_hidden_setting_as_it_is_now() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        let path = format!("{}/../../mods/fog/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        services.settings.borrow_mut().declare_native("system/fog", Version::new(1, 0, 0), &decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        link::fake_set(Some(LsCapabilities::default()), Some(link::LsRendererStatus::default()));
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let menu = ModId::new("system/menu");
        let mut h = NoHost;
        let mut cx = CallCx::on_main(&main, &menu, &mut h);
        let keys = Json::from_value(&json!(["fog_ground_scattering_percent"])).expect("keys");
        let mut text = || {
            SettingsHostApi::rows(&services, &mut cx, &keys).expect("rows").to_value().expect("value")[0]["text"]
                .clone()
        };
        assert_ne!(text(), json!("Previous value"), "the hidden setting at its default (-1): the row's own text");
        services
            .settings
            .borrow_mut()
            .native_set(
                &main,
                &mut services.storage.borrow_mut(),
                "system/fog",
                "fog_ground_scattering",
                &SettingValue::Int(5),
            )
            .expect("set");
        assert_eq!(text(), json!("Previous value"), "the hidden setting set: the rule reads its value now");
    }

    /// The events a frame fires, kept: `settingsHost.rowsChanged`'s rows, by the mod they went to.
    #[derive(Default)]
    struct Told(Vec<(u16, J)>);

    impl ScriptHost for Told {
        fn start(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &crate::script::ScriptMod,
        ) -> Result<(), crate::script::StartError> {
            Ok(())
        }
        fn frame_begin(&mut self, _: &MainThread, _: u64) {}
        fn fire(&mut self, _: &MainThread, _: &mut Services, event: u16, payload: &Value, _: Option<&ModId>) {
            // (`settingsHost.rowsChanged`'s record: its `rows`, a JSON object by key)
            if let Value::Record(fields) = payload
                && let Some((_, Value::Json(rows))) = fields.iter().find(|(k, _)| k == "rows")
            {
                self.0.push((event, json!({ "rows": rows.to_value().expect("rows") })));
            }
        }
        fn settle(&mut self, _: &MainThread, _: &mut Services) {}
        fn frame_end(&mut self, _: &MainThread) {}
        fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
        fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
            Vec::new()
        }
        fn fire_handle(&mut self, _: &MainThread, _: &mut Services, _: u16, _: crate::Handle, _: &Value) {}
    }

    /// The controller used last changes the back buttons' names: the Controller page's rows on screen are pushed, a row
    /// with no back button bound too (its choices name them), and nothing is while the same controller is used.
    #[test]
    fn the_controller_used_last_pushes_the_bindings_rows() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        hb::fake::reset();
        let main = MainThread::for_tests();
        let path = format!("{}/../../mods/controls/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("controls mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let mut services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        services.settings.borrow_mut().declare_native("system/controls", Version::new(1, 0, 0), &decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let menu = ModId::new("system/menu");
        services.perms.get_mut().started(menu.as_str(), crate::perms::Grants::from_names(["settings.host"]));
        services.running.get_mut().insert(menu.clone(), true);
        let rows_changed = super::super::event_number("settingsHost.rowsChanged").expect("the event");
        let mut told = Told::default();
        services.settings_host_step(&main, &mut told);
        {
            let rows = services.menu_rows();
            let now = services.rows_raw(&rows, &RowIndex::of(&rows), &["bind_a"]);
            assert!(!now[0].is_null(), "the row is the menu's");
            services.settings_host.borrow_mut().push.watch(&menu, generation_of(&rows), &["bind_a"], &now);
        }
        let mut pushed = |yes: bool| {
            hb::fake::use_switch2_pro(yes);
            services.frame_no.set(services.frame_no.get() + 1);
            told.0.clear();
            services.settings_host_step(&main, &mut told);
            told.0.iter().any(|(e, p)| *e == rows_changed && p["rows"].get("bind_a").is_some())
        };
        assert!(!pushed(false), "the same controller");
        assert!(pushed(true), "a Switch 2 Pro Controller");
        assert!(!pushed(true), "still that one");
        assert!(pushed(false), "another again");
        // (used while a step builds its rows, by the controllers' thread: the rows name the one the step's fact says, and
        //  the next frame's the new one)
        let named = |services: &Services| {
            let rows = services.menu_rows();
            services.rows_raw(&rows, &RowIndex::of(&rows), &["bind_a"])[0]["text"]["key"].to_string().contains("GR")
        };
        services.frame_no.set(services.frame_no.get() + 1);
        let _ = services.row_facts();
        hb::fake::use_switch2_pro(true);
        assert!(!named(&services), "the same frame");
        services.frame_no.set(services.frame_no.get() + 1);
        assert!(named(&services), "the next");
        hb::fake::reset();
    }

    /// #3277: a row read between two of the game's samples of the renderer (a quarter of a second apart) must not keep a
    /// state that neither sample saw. The renderer locks Render resolution (DLAA) and lets it go again inside one
    /// window; the menu reads the row in between. Both samples say "free", so the rows' state fact never moves and the
    /// row is never pushed again: the menu must not be left showing the lock.
    #[test]
    fn a_lock_that_comes_and_goes_between_two_samples_does_not_stay_on_a_row_read_meanwhile() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use host_sys::settings_link::{LsCapabilities, fake_set};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        CAPS_WINDOW_HERE.with(|w| w.set(true));
        CAPS_KEPT_HERE.with(|k| *k.borrow_mut() = Default::default());
        let main = MainThread::for_tests();
        let gfx_path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let gfx_man = parse_toml(&std::fs::read(gfx_path).expect("graphics mod.toml"), Reader::System).expect("parse");
        let gfx_decls: Vec<SettingDecl> = gfx_man.settings.iter().map(decl_of).collect();
        let mut services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        services.settings.borrow_mut().declare_native("system/graphics", Version::new(1, 0, 0), &gfx_decls);
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let menu = ModId::new("system/menu");
        services.perms.get_mut().started(menu.as_str(), crate::perms::Grants::from_names(["settings.host"]));
        services.running.get_mut().insert(menu.clone(), true);

        let free = LsCapabilities { n_sizes: 2, ..LsCapabilities::default() };
        let mut locked = free.clone();
        locked.n_locked = 1;
        locked.locked[0].key[..10].copy_from_slice(b"resolution");
        locked.locked[0].why[..4].copy_from_slice(b"DLAA");
        let mut told = Told::default();
        let rows_changed = super::super::event_number("settingsHost.rowsChanged").expect("the event");

        // (a frame: the game samples the renderer, Render resolution free)
        fake_set(Some(free.clone()), Some(link::LsRendererStatus::default()));
        services.settings_host_step(&main, &mut told);
        // (inside the window the renderer locks it, and the menu reads the row)
        fake_set(Some(locked.clone()), Some(link::LsRendererStatus::default()));
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let mut h = NoHost;
        let read = {
            let mut cx = CallCx::on_main(&main, &menu, &mut h);
            let keys = Json::from_value(&json!(["resolution"])).expect("keys");
            SettingsHostApi::rows(&services, &mut cx, &keys).expect("rows").to_value().expect("value")
        };
        let mut shown = read[0]["locked"].clone();
        // (the lock goes again, still inside the window; the next frames sample after it)
        fake_set(Some(free), Some(link::LsRendererStatus::default()));
        for _ in 0..3 {
            host_sys::fake::advance(CAPS_EVERY_NS);
            services.settings_host_step(&main, &mut told);
        }
        for (event, payload) in &told.0 {
            if *event == rows_changed
                && let Some(row) = payload["rows"].get("resolution")
            {
                shown = row["locked"].clone();
            }
        }
        assert_eq!(shown, json!(""), "the menu's Render resolution: no lock, as the renderer has it");
        // (a lock that stays is pushed once a sample sees it)
        fake_set(Some(locked), Some(link::LsRendererStatus::default()));
        told.0.clear();
        host_sys::fake::advance(CAPS_EVERY_NS);
        services.settings_host_step(&main, &mut told);
        let pushed = told.0.iter().rev().find(|(e, p)| *e == rows_changed && p["rows"].get("resolution").is_some());
        CAPS_WINDOW_HERE.with(|w| w.set(false));
        fake_set(None, None);
        assert_eq!(pushed.map(|(_, p)| p["rows"]["resolution"]["locked"].clone()), Some(json!("DLAA")), "locked");
    }

    /// A slider of fractional steps (0 to 1 by 0.5, -2 to 2 by 0.1) is set from the Insert menu as one of whole numbers
    /// is: the menu's whole numbers are its tenths, `displayScale` showing them as the value; the value kept, the line
    /// written and what the mod reads are the decimal itself, with no float noise. A slider of whole numbers is as it was.
    #[test]
    fn a_slider_of_fractional_steps_is_set_from_the_menu() {
        use crate::manifest::{Reader, parse};
        use crate::settings::options::{MemOptions, OptionsFile};
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let m = parse(
            br#"{"id": "system/half", "name": "Half", "version": "1.0.0", "permissions": [], "settings": [
                {"id": "half", "type": "slider", "label": "Half", "min": 0, "max": 1, "step": 0.5, "default": 0.5,
                 "store": "options", "place": {"tab": "gameplay"}},
                {"id": "exposure", "type": "slider", "label": "Exposure", "min": -2, "max": 2, "step": 0.1,
                 "default": 0, "unit": "EV", "store": "options", "place": {"tab": "gameplay"}},
                {"id": "whole", "type": "slider", "label": "Whole", "min": 0, "max": 10, "default": 5,
                 "store": "options", "place": {"tab": "gameplay"}},
                {"id": "tiny", "type": "slider", "label": "Tiny", "min": 0, "max": 1, "step": 0.5, "default": 0,
                 "displayScale": 0.0001, "store": "options", "place": {"tab": "gameplay"}}]}"#,
            Reader::System,
        )
        .expect("the manifest");
        let options = Arc::new(MemOptions::default());
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        *services.settings.borrow_mut() =
            crate::settings::service::Settings::new(options.clone(), Box::new(|_, _| None));
        let fire = || services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        services.settings.borrow_mut().attach(&main, &mut services.storage.borrow_mut(), "system/half", &m);
        fire();
        struct NoHost;
        impl crate::call::CallHost for NoHost {
            fn promise(&mut self) -> Promise {
                unreachable!()
            }
            fn call_now(&mut self, _: crate::CallbackId) -> ApiResult<Value> {
                unreachable!()
            }
            fn keep(&mut self, _: crate::CallbackId) {}
            fn release(&mut self, _: crate::CallbackId) {}
            fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _: &str, _: &str) {}
        }
        let menu = ModId::new("system/menu");
        let mut host = NoHost;
        let mut cx = CallCx::on_main(&main, &menu, &mut host);
        let list = |keys: J| Json::from_value(&keys).expect("a list");
        let keys = list(json!(["half", "exposure", "whole", "tiny"]));
        let decls = SettingsHostApi::decls(&services, &mut cx, &keys, &list(json!([]))).expect("decls");
        let decls = decls.to_value().expect("value");
        let numbers = |key: &str| {
            let d = decls["decls"].as_array().and_then(|l| l.iter().find(|d| d["key"] == key)).expect("its decl");
            (d["lo"].clone(), d["hi"].clone(), d["step"].clone(), d["default"].clone(), d["displayScale"].clone())
        };
        assert_eq!(numbers("half"), (json!(0), json!(10), json!(5), json!(5), json!(0.1)), "0 to 1 by 0.5, in tenths");
        assert_eq!(numbers("exposure"), (json!(-20), json!(20), json!(1), json!(0), json!(0.1)), "-2 to 2 by 0.1");
        assert_eq!(numbers("whole"), (json!(0), json!(10), json!(1), json!(5), J::Null), "whole numbers as they were");
        let tiny = numbers("tiny");
        assert_eq!(
            (tiny.0, tiny.1, tiny.2),
            (json!(0), json!(10), json!(5)),
            "its steps whole whatever its displayScale"
        );
        let shown = tiny.4.as_f64().expect("its scale");
        assert!((shown - 0.00001).abs() < 1e-15, "{shown}");
        let settlements = Arc::new(crate::call::Settlements::default());
        let mut set = |key: &str, v: i64| {
            SettingsHostApi::set(&services, &mut cx, key, v, settlements.promise(1)).expect("set");
            fire();
        };
        set("half", 10);
        assert_eq!(options.line("half").as_deref(), Some("1"));
        set("half", 5);
        assert_eq!(options.line("half").as_deref(), Some("0.5"), "half a step of the whole number's");
        set("exposure", 3);
        assert_eq!(options.line("exposure").as_deref(), Some("0.3"), "three tenths, no float noise");
        set("whole", 7);
        assert_eq!(options.line("whole").as_deref(), Some("7"));
        set("tiny", 5);
        assert_eq!(options.line("tiny").as_deref(), Some("0.5"), "half, shown times 0.0001");
        let rows = SettingsHostApi::rows(&services, &mut cx, &keys).expect("rows").to_value().expect("value");
        let values: Vec<J> = rows.as_array().expect("a list").iter().map(|r| r["value"].clone()).collect();
        assert_eq!(values, [json!(5), json!(3), json!(7), json!(5)], "each in the menu's whole numbers");
        let texts = SettingsHostApi::texts(&services, &mut cx, "exposure", &list(json!([3, -5]))).expect("texts");
        assert_eq!(texts.to_value().expect("value"), json!(["0.3EV", "-0.5EV"]));
        // (what the mod reads: the decimal itself)
        let read = |key: &str| {
            let text = services.settings.borrow().get(&main, &services.storage.borrow(), "system/half", &m, key);
            serde_json::from_str::<f64>(&text.expect("its value")).expect("a number")
        };
        assert_eq!((read("half"), read("exposure"), read("whole")), (0.5, 0.3, 7.0));
        // (a line kept before, in the long form, reads as the same value)
        options.set_line("exposure", "0.29999999999999999");
        services.settings.borrow().publish_menu(&services.storage.borrow());
        let rows = SettingsHostApi::rows(&services, &mut cx, &list(json!(["exposure"]))).expect("rows");
        assert_eq!(rows.to_value().expect("value")[0]["value"], json!(3));
    }

    /// The hidden settings' fact is kept from step to step, and moves with each thing it is read from: a line of the
    /// options file another thread set (the settings' revision), a value the service keeps for the run or in the
    /// options file, a mod declared, a mod switched off.
    #[test]
    fn the_hidden_settings_fact_is_kept_until_one_of_its_inputs_moves() {
        use super::super::settings_push::Fact;
        use crate::manifest::{Reader, Version, parse};
        use crate::services::host::{Hosts, SettingsAtStart};
        use crate::settings::options::{MemOptions, OptionsFile};
        use std::sync::atomic::{AtomicU64, Ordering};
        struct Revision(AtomicU64);
        impl SettingsAtStart for Revision {
            fn int_at_start(&self, _: &str) -> Option<i64> {
                None
            }
            fn changed_since_start(&self, _: &[&str]) -> Vec<String> {
                Vec::new()
            }
            fn mods_changed(&self) -> bool {
                false
            }
            fn revision(&self) -> Option<u64> {
                Some(self.0.load(Ordering::Relaxed))
            }
        }
        let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let decls = |id: &str, settings: &str| -> Vec<crate::settings::SettingDecl> {
            let text = format!(
                r#"{{"id": "{id}", "name": "H", "version": "1.0.0", "permissions": [], "settings": [{settings}]}}"#
            );
            let m = parse(text.as_bytes(), Reader::System).expect("the manifest");
            m.settings.iter().map(crate::settings::decl::decl_of).collect()
        };
        let a = decls(
            "system/a",
            r#"{"id": "budget", "type": "slider", "label": "B", "min": 0, "max": 100, "default": 10,
                "store": "options", "hidden": true},
               {"id": "trace", "type": "toggle", "label": "T", "store": "run", "hidden": true}"#,
        );
        let b =
            decls("system/b", r#"{"id": "depth", "type": "toggle", "label": "D", "store": "options", "hidden": true}"#);
        let options = Arc::new(MemOptions::default());
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        *services.settings.borrow_mut() =
            crate::settings::service::Settings::new(options.clone(), Box::new(|_, _| None));
        let revision = Arc::new(Revision(AtomicU64::new(1)));
        services.set_hosts(Hosts { at_start: Some(revision.clone() as Arc<dyn SettingsAtStart>), ..Hosts::default() });
        let ver = Version::new(1, 0, 0);
        let fire = || services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        services.settings.borrow_mut().declare_native("system/a", ver, &a);
        fire();
        let hidden = || services.row_facts()[Fact::HiddenSettings as usize];
        let first = hidden();
        options.set_line("budget", "20");
        assert_eq!(hidden(), first, "a line set with the revision as it was: the fact kept, not read again");
        let mut seen = vec![first];
        let mut moved = |why: &str| {
            let now = hidden();
            assert!(!seen.contains(&now), "{why}: the fact moves on");
            seen.push(now);
        };
        revision.0.fetch_add(1, Ordering::Relaxed);
        moved("the revision moved on with the line");
        let set = |key: &str, v: SettingValue| {
            let mut settings = services.settings.borrow_mut();
            settings.native_set(&main, &mut services.storage.borrow_mut(), "system/a", key, &v).expect("set");
        };
        set("trace", SettingValue::Bool(true));
        fire();
        moved("a value kept for the run");
        set("budget", SettingValue::Int(30));
        fire();
        moved("a value the service keeps in the options file");
        services.settings.borrow_mut().declare_native("system/b", ver, &b);
        fire();
        moved("a mod declared");
        services.settings.borrow_mut().set_shown("system/a", false);
        fire();
        moved("a mod switched off");
    }
}
