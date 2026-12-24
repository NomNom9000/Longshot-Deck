//! The settings service (`longshot/settings`, spec 11.5): every mod's declared settings, their values, and
//! `settings.changed`; and the menu's rows of them. A native mod's settings are declared at its registration
//! ([`Settings::declare_native`]), a script mod's at its start ([`Settings::attach`]) from the same manifest fields (`mod.toml`):
//! a setting is kept and shown the same whichever kind of mod declares it.
//!
//! Where a value is kept (its [`Store`]):
//!
//! - with a scope ([`Store::Global`], [`Store::Profile`], [`Store::Save`]): in the mod's settings store beside its data
//!   ([`Storage::setting_get`]), each in its scope's file, so it persists across restarts and the launcher reads it
//!   with the game closed;
//! - with `"store": "options"` ([`Store::Options`]): in `longshot_options.ini` under its key ([`OptionsFile`]), so a
//!   player's file reads as before; a key one mod holds no other may take, nor a mod not Longshot's a key of the
//!   renderer's own ([`Settings::refused`]);
//! - with `"store": "run"` ([`Store::Run`]): in memory for the run alone.
//!
//! A setting with a `"place"` is a row of the menu ([`Settings::publish_menu`]), a native mod's every setting.
//!
//! A value read back is checked against its setting again: one that is not one of its values any more reads as the
//! default. Three places change a value: the mod (`settings.set`, main thread), the player in the Mods tab or the
//! game's menu (queued from the menu's thread, made at the phase), and a save (a setting of scope `save` follows the
//! slot). Each change is queued, and `settings.changed` fires for it after `update` (order 12), once a setting a frame,
//! to the mod alone; a native mod hears it through [`Mod::setting_changed`](crate::mods::Mod::setting_changed).
//!
//! A mod that asks for `audio` has one row more on its page: the host's Sound volume (`$soundVolume`, 0 to 100 in
//! steps of 5); one that asks for `ui.settings` has "Open debug page" (`$debugKey`, a keybind). Neither is declared by
//! the mod, read by a script or told by `settings.changed`.
//!
//! Site handlers on game threads read a setting through a [`Published`] value the service stores on each change.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use game_sites::MainThread;
use serde_json::Value as J;

use super::decl::{self, Codec, Format, Section, SettingDecl, SettingKind, SettingValue, Store};
use super::options::OptionsFile;
use crate::bindings::Permission;
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::json;
use crate::manifest::setting::{self, LockedBy, SettingLayout, SettingScope, SettingSpec, SettingType};
use crate::manifest::{ModManifest, Version};
use crate::storage::{Refused, Storage};
use crate::value::{Json, Value};

/// The options file's lines that are Longshot's own (its bookkeeping: the devices' ids and names, Auto (this PC)'s
/// hardware and tuning and the memory budget, the graphics mod's hidden settings; the file's version, the controls'
/// lines): a player's mod's setting can't be kept under one.
pub const OWN_LINES: [&str; 18] = [
    "options_version",
    "memory_budget",
    "auto_for",
    "auto_tuned",
    "auto_steps",
    "auto_output",
    "gpu_device_id",
    "audio_output_device_id",
    "audio_output_device_name",
    "microphone_device",
    "fullscreen_monitor_id",
    "fullscreen_monitor_name",
    "sprint_auto_bind",
    "key_layout",
    "key_vacated",
    "mesh_shaders",
    "vram_budget",
    "toggle_set",
];
/// The options file the latest [`Settings`] was made over: [`options_line`]'s.
static OPTIONS_NOW: std::sync::RwLock<Option<Arc<dyn OptionsFile>>> = std::sync::RwLock::new(None);

/// The options file's line of `key` as the run has it (its value over the file's), `None` for none or before the
/// settings service starts: what a row's text reads of a line no setting's value holds (a missing device's name).
#[must_use]
pub fn options_line(key: &str) -> Option<String> {
    OPTIONS_NOW.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()?.line(key)
}

/// Canonical twelfth for a `Codec::Resolution` key from an [`OptionsFile`] (`0` when unset or Dynamic, `4..=12` when fixed).
#[must_use]
pub fn resolution_twelfth_from(opts: &dyn OptionsFile, key: &str) -> i64 {
    let twelfth = opts.line(key).and_then(|t| leading_int(&t)).unwrap_or(0);
    if host_sys::scale_twelfth::is_valid_twelfth(twelfth) { twelfth } else { 0 }
}

/// Current canonical twelfth for a `Codec::Resolution` key from the live options file (`Some(0)` when unset or
/// Dynamic, `Some(4..=12)` when fixed, `None` before the settings service starts).
#[must_use]
pub fn resolution_twelfth_now(key: &str) -> Option<i64> {
    let g = OPTIONS_NOW.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    let opts = g.as_ref()?;
    Some(resolution_twelfth_from(&**opts, key))
}

/// Changes told in one frame, at most; more wait for the next frames (none is dropped: a setting waits once, so the
/// queue is never longer than the settings declared).
pub const CHANGES: usize = 256;
/// The Sound volume row's key.
pub const SOUND_VOLUME: &str = "$soundVolume";
/// The Open debug page row's key.
pub const DEBUG_KEY: &str = "$debugKey";

/// The player's places for a mod's HUD roots (the Mods tab's HUD page; `services::shared`), kept in its store as a
/// setting of the host's, never on its page.
pub const HUD_KEY: &str = "$hudLayout";

/// Who changed a setting (`SettingSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The player.
    Player,
    /// The mod itself.
    Mod,
    /// A save of the setting's scope.
    Save,
}

impl Source {
    /// Its name in the schema.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Source::Player => "player",
            Source::Mod => "mod",
            Source::Save => "save",
        }
    }
}

/// The rows of the host's own a mod's page may have, Sound volume and Open debug page, as they are declared: their
/// words are English here, and the Mods tab gives them in the menu's language from its own strings.
#[must_use]
pub fn host_rows() -> [SettingSpec; 2] {
    [sound_volume(), debug_key()]
}

fn sound_volume() -> SettingSpec {
    SettingSpec {
        id: SOUND_VOLUME.into(),
        label: "Sound volume".into(),
        help: Some("How loud this mod's own sounds are, over the game's (after the Audio tab's Volume).".into()),
        kind: SettingType::Slider { min: 0.0, max: 100.0, step: 5.0, unit: Some("%".into()) },
        scope: SettingScope::Global,
        restart: false,
        default: J::from(100),
        ..host_row()
    }
}

fn debug_key() -> SettingSpec {
    SettingSpec {
        id: DEBUG_KEY.into(),
        label: "Open debug page".into(),
        help: Some(
            "A key that opens this mod's debug page over the game, and closes it again. None until you set one.".into(),
        ),
        kind: SettingType::Keybind,
        scope: SettingScope::Global,
        restart: false,
        default: setting::keybind(None, None),
        ..host_row()
    }
}

fn hud_layout() -> SettingSpec {
    SettingSpec {
        id: HUD_KEY.into(),
        label: "HUD layout".into(),
        help: None,
        kind: SettingType::Text { max_length: crate::services::shared::HUD_LAYOUT_BYTES, secret: false },
        scope: SettingScope::Global,
        restart: false,
        default: J::String("{}".into()),
        ..host_row()
    }
}

/// A row of the host's own: kept in the mod's global store, on its page alone.
fn host_row() -> SettingSpec {
    SettingSpec {
        id: String::new(),
        label: String::new(),
        help: None,
        kind: SettingType::Toggle,
        scope: SettingScope::Global,
        restart: false,
        default: J::Null,
        store: Store::Global,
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
        native: crate::settings::NativeUse::default(),
        layout: SettingLayout::default(),
    }
}

/// A native setting's unit as its spec holds it (`None`: none).
fn unit_of(d: &SettingDecl) -> Option<String> {
    (!d.format.unit.is_empty()).then(|| d.format.unit.to_string())
}

/// A native setting's value as its row shows it: [`value_text`], or its format's default text at the default.
fn row_text(d: &SettingDecl, s: &SettingSpec, v: &J) -> String {
    let text = value_text(s, v);
    match (&d.kind, &d.format.default_text) {
        (SettingKind::Slider { .. } | SettingKind::Number { .. }, Some(t)) if from_json(s, v) == d.default => {
            t.to_string()
        }
        _ => text,
    }
}

/// A native setting as the checks and the JSON forms see it.
#[must_use]
pub fn spec_of(d: &SettingDecl) -> SettingSpec {
    let kind = match &d.kind {
        SettingKind::Toggle => SettingType::Toggle,
        SettingKind::Choice { choices, .. } => {
            SettingType::Choice { options: choices.iter().map(|c| (*c).to_owned()).collect() }
        }
        SettingKind::Slider { lo, hi, step } => {
            SettingType::Slider { min: *lo as f64, max: *hi as f64, step: (*step).max(1) as f64, unit: unit_of(d) }
        }
        SettingKind::Number { lo, hi, step } => {
            SettingType::Number { min: Some(*lo), max: Some(*hi), step: *step, unit: unit_of(d) }
        }
        SettingKind::Text { max } => SettingType::Text { max_length: *max, secret: false },
        SettingKind::Color => SettingType::Color,
        SettingKind::Keybind => SettingType::Keybind,
        SettingKind::Button => SettingType::Button,
        SettingKind::Binding { pad, toggle } => SettingType::Binding { pad: *pad, toggle: *toggle },
    };
    let scope = match d.store {
        Store::Global | Store::Options | Store::Run => SettingScope::Global,
        Store::Profile => SettingScope::Profile,
        Store::Save => SettingScope::Save,
    };
    let hints = match &d.kind {
        SettingKind::Choice { hints, .. } => hints.iter().map(|h| (*h).to_owned()).collect(),
        _ => Vec::new(),
    };
    SettingSpec {
        id: d.key.to_string(),
        label: d.label.to_string(),
        help: (!d.help.is_empty()).then(|| d.help.to_string()),
        kind,
        scope,
        restart: d.restart,
        default: to_json(&d.default),
        store: d.store,
        place: (d.section.tab != "mods").then(|| d.section.clone()),
        preset_exempt: d.preset_exempt,
        shown_if: d.shown_if.as_ref().map(ToString::to_string),
        locked_by: d.locked_by.clone(),
        preset_values: d.preset_values.clone(),
        hints,
        default_text: d.format.default_text.as_ref().map(ToString::to_string),
        display_scale: d.format.scale,
        legacy_id: d.legacy_id,
        renamed_from: d.renamed_from.clone(),
        native: d.native.clone(),
        layout: SettingLayout::default(),
    }
}

/// A setting's value as JSON.
#[must_use]
pub fn to_json(v: &SettingValue) -> J {
    match v {
        SettingValue::Bool(b) => J::Bool(*b),
        SettingValue::Int(i) => J::from(*i),
        SettingValue::Number(n) => J::from(*n),
        SettingValue::Text(t) => J::String(t.clone()),
        SettingValue::Keybind { key, pad } => setting::keybind(key.as_deref(), pad.as_deref()),
        SettingValue::None => J::Null,
    }
}

/// A JSON value as a setting's (of `s`'s type).
#[must_use]
pub fn from_json(s: &SettingSpec, v: &J) -> SettingValue {
    match &s.kind {
        SettingType::Toggle | SettingType::Binding { .. } => SettingValue::Bool(v.as_bool().unwrap_or(false)),
        // (a slider of a step that is not whole is a number, as its declaration's kind: decl::decl_of)
        SettingType::Slider { min, max, step, .. } if !decl::whole_slider(*min, *max, *step) => {
            SettingValue::Number(v.as_f64().unwrap_or(0.0))
        }
        SettingType::Choice { .. } | SettingType::Slider { .. } => SettingValue::Int(v.as_f64().unwrap_or(0.0) as i64),
        SettingType::Number { .. } => SettingValue::Number(v.as_f64().unwrap_or(0.0)),
        SettingType::Text { .. } | SettingType::Color => SettingValue::Text(v.as_str().unwrap_or("").to_owned()),
        SettingType::Keybind => SettingValue::Keybind {
            key: v.get("key").and_then(J::as_str).map(str::to_owned),
            pad: v.get("pad").and_then(J::as_str).map(str::to_owned),
        },
        SettingType::Button => SettingValue::None,
    }
}

/// A value as the options file's text (the forms of [`super::options`]).
#[must_use]
pub fn options_text(s: &SettingSpec, v: &J) -> String {
    match &s.kind {
        SettingType::Toggle | SettingType::Binding { .. } => if v.as_bool() == Some(true) { "1" } else { "0" }.into(),
        // (a number that is not whole in its shortest form, `0.3`, which reads back the same)
        SettingType::Choice { .. } | SettingType::Slider { .. } | SettingType::Number { .. } => {
            let n = v.as_f64().unwrap_or(0.0);
            if n.fract() == 0.0 { json::number(n) } else { n.to_string() }
        }
        SettingType::Text { .. } | SettingType::Color => v.as_str().unwrap_or("").to_owned(),
        SettingType::Keybind => {
            let k = v.get("key").and_then(J::as_str).unwrap_or("");
            match v.get("pad").and_then(J::as_str) {
                Some(p) => format!("{k}+{p}"),
                None => k.to_owned(),
            }
        }
        SettingType::Button => String::new(),
    }
}

/// A line's text (the options file's, a switch's) as the setting's value, or `None` when it is not one of its values:
/// a toggle's `0`/`1`/`false`/`true`, a number, a text (and, for the game's own settings, a choice's or slider's
/// whole number, a colour, a keybind).
#[must_use]
pub fn line_value(s: &SettingSpec, text: &str) -> Option<J> {
    let v = match &s.kind {
        SettingType::Toggle | SettingType::Binding { .. } => match text {
            "0" | "false" => J::Bool(false),
            "1" | "true" => J::Bool(true),
            _ => return None,
        },
        SettingType::Number { .. } | SettingType::Choice { .. } | SettingType::Slider { .. } => {
            J::from(text.trim().parse::<f64>().ok()?)
        }
        SettingType::Text { .. } | SettingType::Color => J::String(text.to_owned()),
        SettingType::Keybind => {
            let (k, p) = key_names::split_keybind(text);
            setting::keybind((!k.is_empty()).then_some(k), p.filter(|p| !p.is_empty()))
        }
        SettingType::Button => return None,
    };
    setting::value_ok(s, &v).ok().map(|()| v)
}

/// The whole number at the start of a line, as C's `atoi` reads it (leading blanks, a sign, digits), `None` with none.
fn leading_int(text: &str) -> Option<i64> {
    let t = text.trim_start();
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = digits[..end].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `WxH` as two numbers, `(0, 0)` for anything else.
fn size_of_text(text: &str) -> (u32, u32) {
    let Some((w, h)) = text.trim().split_once(['x', 'X']) else { return (0, 0) };
    match (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => (w, h),
        _ => (0, 0),
    }
}

/// The lines a device's codec keeps its id and name in.
fn device_keys(codec: Codec) -> Option<(&'static str, Option<&'static str>)> {
    match codec {
        Codec::Device => Some(("audio_output_device_id", Some("audio_output_device_name"))),
        Codec::Monitor => Some(("fullscreen_monitor_id", Some("fullscreen_monitor_name"))),
        Codec::Mic => Some(("microphone_device", None)),
        Codec::Gpu => Some(("gpu_device_id", None)),
        _ => None,
    }
}

/// A setting's value as the options file holds it, `None` for no line or not one of its values. The engine's settings
/// (the area mods', [`super::AREA_MODS`]) keep the lines the renderer wrote, by their declaration's codec
/// ([`decl::NativeUse`]): a choice's `first` added to its index, `output_res`'s `WxH` (its place among this PC's output
/// sizes, `host_sys::settings_link::capabilities`), a monitor by its name, a device's choice of none by an empty id.
/// Every other setting reads as [`line_value`] reads its line.
fn options_value(options: &dyn OptionsFile, s: &SettingSpec) -> Option<J> {
    let n = &s.native;
    let choice = matches!(s.kind, SettingType::Choice { .. });
    let v = match n.codec {
        Codec::Size => {
            let (w, h) = size_of_text(&options.line(&s.id)?);
            if (w, h) == (0, 0) {
                J::from(0)
            } else {
                let caps = host_sys::settings_link::capabilities()?;
                let at = caps.sizes().iter().position(|z| u32::from(z.w) == w && u32::from(z.h) == h)?;
                J::from(at + 1)
            }
        }
        Codec::Monitor | Codec::Device => {
            let (id_key, _) = device_keys(n.codec)?;
            let id = options.line(id_key).unwrap_or_default();
            if id.trim().is_empty() {
                J::from(0)
            } else {
                // (the device by its id, where this PC's list has it now: the renderer's capabilities)
                let caps = host_sys::settings_link::capabilities()?;
                let ids = if n.codec == Codec::Monitor { caps.monitor_ids() } else { caps.output_ids() };
                J::from(ids.iter().position(|m| *m == id.trim_end())? + 1)
            }
        }
        // (a preset not installed now reads the default; its line stays until the player picks another)
        #[cfg(feature = "runtime")]
        Codec::Preset => {
            let text = crate::reshade::canonical(&options.line(&s.id)?);
            J::from(crate::reshade::installed().value_of(&text)?)
        }
        // (the Aspect ratio: 0 the game's 16:9, 1 the monitor's shape, as saved; a line past 1 (a shape chosen, or one
        // of the list #2822 offered) is the monitor's shape, as the host and the widescreen mod read it
        // (`ultrawide != 0`). An Output resolution of a shape of its own shows that shape, 2 on, whatever the line
        // says: the picture is that size's (services::output::Output::aspect_value; before the run's Output is made,
        // as in the fake game, by the capabilities' shapes: caps_aspect_value)
        Codec::Aspect if choice => {
            use crate::services::{devices, output};
            let size = options.line("output_res").map(|t| output::line_size(&t));
            let shown = size.and_then(|z| {
                if devices::output_made() {
                    devices::aspect_value(z)
                } else {
                    output::caps_aspect_value(&host_sys::settings_link::capabilities()?, z)
                }
            });
            match shown {
                Some(shape) => J::from(shape),
                None => J::from(leading_int(&options.line(&s.id)?)?.checked_sub(n.first)?.min(1)),
            }
        }
        Codec::Resolution if choice => {
            let twelfth = leading_int(&options.line(&s.id)?)?;
            if twelfth == 0 {
                return None;
            }
            J::from(twelfth.checked_sub(n.first)?)
        }
        Codec::Int | Codec::Mic | Codec::Gpu | Codec::Upscaler if choice => {
            J::from(leading_int(&options.line(&s.id)?)?.checked_sub(n.first)?)
        }
        // (the game's language by its code, its place in the row's list: 0, Auto, none chosen or one no mod on adds)
        Codec::Language => J::from(crate::game_languages::row_value(options.line(&s.id)?.trim_end())),
        // (the Menu theme: a built-in one's number, a mod's by its key; one not there: Modern dark)
        Codec::Theme => J::from(crate::themes::value_of(&options.line(&s.id)?)),
        // (Custom output size: output_res's line as the size typed, "" the game's own)
        Codec::OutputText => {
            let (w, h) = size_of_text(&options.line("output_res")?);
            J::String(if (w, h) == (0, 0) { String::new() } else { format!("{w}x{h}") })
        }
        // (a binding's Toggle: its toggle_<name> line, 1 on and anything else off, as the renderer read it)
        Codec::Binding => J::Bool(leading_int(&options.line(&n.codec.binding_line(&s.id)?)?)? == 1),
        // (a script mod's line under its id, else under an id it had before, `renamedFrom`: the engine's own are
        // read so by the settings file, game/crates/longshot-game/src/settings_file.rs)
        _ => {
            let line = options.line(&s.id).or_else(|| s.renamed_from.iter().find_map(|old| options.line(old)));
            let Some(line) = line else {
                // (a slider that was a choice: its option's number, from the choice's old line)
                let (old, was) = n.legacy_choice.as_ref()?;
                let at = usize::try_from(leading_int(&options.line(old)?)?).ok()?;
                return Some(J::from(was.get(at)?.1)).filter(|v| setting::value_ok(s, v).is_ok());
            };
            return line_value(s, &line);
        }
    };
    setting::value_ok(s, &v).ok().map(|()| v)
}

/// Custom output size's text as `output_res`'s line, as its field took it: empty the game's own (`0x0`); else the
/// width, an x and the height, each rounded down to a multiple of 8, a size the game can draw (at least 640x360, at
/// most 7680x2160's pixels, from 5:4 to 48:9 in shape: `wide_size::output_size_valid`, the host's check).
pub fn output_text_line(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok("0x0".to_owned());
    }
    let parsed = t
        .split_once(['x', 'X'])
        .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)));
    let Some((w, h)) = parsed else { return Err("Type the width, an x, then the height: 3440x1440.".into()) };
    let (w, h) = (w & !7, h & !7);
    if !wide_size::output_size_valid((w, h)) {
        return Err(
            "Not a size the game can draw: at least 640x360, at most 7680x2160's pixels, from 5:4 to 48:9 in shape."
                .into(),
        );
    }
    Ok(format!("{w}x{h}"))
}

/// The Aspect ratio's last value: the game's 16:9 (0), the monitor's shape (1), then the capabilities' `aspects` past
/// the monitor's (the run's sampled ones, else the host's now).
fn aspect_last(sampled: Option<&host_sys::settings_link::LsCapabilities>) -> i64 {
    let caps = sampled.cloned().or_else(host_sys::settings_link::capabilities);
    let shapes = caps.map_or(0, |c| c.aspects().iter().filter(|(_, own)| !own).count());
    i64::try_from(shapes).unwrap_or(0) + 1
}

/// The lines a value is written as (key, text), by its declaration's codec as [`options_value`] reads them; `Err` for a
/// value the file cannot hold here (an output size or a device not in the lists the game knows).
fn options_lines(
    s: &SettingSpec,
    v: &J,
    sampled: Option<&host_sys::settings_link::LsCapabilities>,
) -> Result<Vec<(String, String)>, String> {
    let n = &s.native;
    let choice = matches!(s.kind, SettingType::Choice { .. });
    // (a whole float too: a manifest's default is read as one)
    let index = || {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|n| n.fract() == 0.0 && n.abs() <= 2_147_483_647.0).map(|n| n as i64))
            .unwrap_or(0)
    };
    Ok(match n.codec {
        Codec::Size => {
            let i = index();
            let text = if i <= 0 {
                "0x0".to_owned()
            } else {
                let caps = host_sys::settings_link::capabilities().ok_or("no output sizes known yet")?;
                let z = usize::try_from(i - 1)
                    .ok()
                    .and_then(|i| caps.sizes().get(i).copied())
                    .ok_or("not one of this PC's output sizes")?;
                if z.w == 0 {
                    return Err("Custom has no size yet: type one in Custom output size".into());
                }
                format!("{}x{}", z.w, z.h)
            };
            vec![(s.id.clone(), text)]
        }
        Codec::Monitor | Codec::Device => {
            // (the device kept by its id and its name (for while it is unplugged), from this PC's lists: the capabilities)
            let (id_key, name_key) = device_keys(n.codec).ok_or("no device lines")?;
            let (id, name) = match usize::try_from(index() - 1) {
                Err(_) => (String::new(), String::new()),
                Ok(i) => {
                    let live;
                    let caps = if let Some(caps) = sampled {
                        caps
                    } else {
                        live = host_sys::settings_link::capabilities().ok_or("no devices known yet")?;
                        &live
                    };
                    let (ids, names) = if n.codec == Codec::Monitor {
                        (caps.monitor_ids(), caps.monitors())
                    } else {
                        (caps.output_ids(), caps.outputs())
                    };
                    (
                        ids.get(i).cloned().ok_or("not one of this PC's devices")?,
                        names.get(i).cloned().unwrap_or_default(),
                    )
                }
            };
            let mut out = vec![(id_key.to_owned(), id)];
            out.extend(name_key.map(|k| (k.to_owned(), name)));
            out
        }
        #[cfg(feature = "runtime")]
        Codec::Preset => {
            let text = crate::reshade::installed().text_of(index()).ok_or("not one of the presets installed")?;
            vec![(s.id.clone(), text)]
        }
        // (the Aspect ratio's value as it is: past 1 a shape (the capabilities' `aspects` past the monitor's), which
        // moves the Output resolution to a size of it (settings::service pair_follows) and reads as the monitor's
        // shape to the host, the picture that size's own shape whatever this line says)
        Codec::Aspect if choice => {
            if !(0..=aspect_last(sampled)).contains(&index()) {
                return Err("not one of the Aspect ratio's shapes".into());
            }
            vec![(s.id.clone(), index().saturating_add(n.first).to_string())]
        }
        Codec::Resolution if choice => {
            vec![(s.id.clone(), index().saturating_add(n.first).to_string())]
        }
        Codec::Int | Codec::Mic | Codec::Gpu | Codec::Upscaler if choice => {
            let mut out = vec![(s.id.clone(), index().saturating_add(n.first).to_string())];
            // (a card or a microphone kept by its id too, so it is found again wherever this PC lists it: gpu_choice.h)
            let caps = || sampled.cloned().or_else(host_sys::settings_link::capabilities);
            if n.codec == Codec::Gpu {
                let card = usize::try_from(index() - 1).ok().and_then(|i| caps()?.gpu_ids().get(i).cloned());
                out.push(("gpu_device_id".to_owned(), card.unwrap_or_default()));
            }
            if n.codec == Codec::Mic {
                // (Off and Default first, then the microphones)
                let mic = usize::try_from(index() - 2).ok().and_then(|i| caps()?.mics().get(i).cloned());
                out.push(("microphone_device".to_owned(), mic.unwrap_or_default()));
            }
            out
        }
        // (the game's language by its code, never its place in the list, which the host and the launcher don't read;
        // Auto: an empty line, none chosen)
        Codec::Language => {
            let code = match index() {
                0 => String::new(),
                i => crate::game_languages::row_code(i).ok_or("not one of the game's languages")?,
            };
            vec![(s.id.clone(), code)]
        }
        Codec::Theme => {
            vec![(s.id.clone(), crate::themes::line_of(index()).ok_or("not one of the themes there are")?)]
        }
        Codec::OutputText => vec![("output_res".to_owned(), output_text_line(v.as_str().unwrap_or(""))?)],
        Codec::Binding => {
            let line = n.codec.binding_line(&s.id).ok_or("no toggle line")?;
            vec![(line, options_text(s, v))]
        }
        _ => vec![(s.id.clone(), options_text(s, v))],
    })
}

/// A setting's value published for site handlers on game threads: an atomic copy the service stores on each change.
#[derive(Debug)]
pub struct Published<T> {
    bits: AtomicU64,
    _t: std::marker::PhantomData<fn() -> T>,
}

impl<T> Default for Published<T> {
    fn default() -> Self {
        Self { bits: AtomicU64::new(0), _t: std::marker::PhantomData }
    }
}

/// A type a [`Published`] holds: whatever fits 64 bits.
pub trait Publish: Copy {
    /// It as bits.
    fn to_bits(self) -> u64;
    /// It of bits.
    fn of_bits(b: u64) -> Self;
    /// It of a setting's value.
    fn of_value(v: &SettingValue) -> Self;
}

impl Publish for bool {
    fn to_bits(self) -> u64 {
        u64::from(self)
    }
    fn of_bits(b: u64) -> Self {
        b != 0
    }
    fn of_value(v: &SettingValue) -> Self {
        match v {
            SettingValue::Bool(b) => *b,
            SettingValue::Int(i) => *i != 0,
            SettingValue::Number(n) => *n != 0.0,
            _ => false,
        }
    }
}

impl Publish for i64 {
    fn to_bits(self) -> u64 {
        self as u64
    }
    fn of_bits(b: u64) -> Self {
        b as i64
    }
    fn of_value(v: &SettingValue) -> Self {
        match v {
            SettingValue::Bool(b) => i64::from(*b),
            SettingValue::Int(i) => *i,
            SettingValue::Number(n) => *n as i64,
            _ => 0,
        }
    }
}

impl Publish for f64 {
    fn to_bits(self) -> u64 {
        f64::to_bits(self)
    }
    fn of_bits(b: u64) -> Self {
        f64::from_bits(b)
    }
    fn of_value(v: &SettingValue) -> Self {
        match v {
            SettingValue::Bool(b) => f64::from(u8::from(*b)),
            SettingValue::Int(i) => *i as f64,
            SettingValue::Number(n) => *n,
            _ => 0.0,
        }
    }
}

impl<T: Publish> Published<T> {
    /// The value now. Any thread: one relaxed load.
    #[must_use]
    pub fn get(&self) -> T {
        T::of_bits(self.bits.load(Ordering::Relaxed))
    }

    fn store(&self, v: T) {
        self.bits.store(v.to_bits(), Ordering::Relaxed);
    }
}

type Publisher = Box<dyn Fn(Option<&SettingValue>) -> bool + Send + Sync>;

/// One row of a mod's page in the Mods tab.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingRow {
    /// The setting.
    pub spec: SettingSpec,
    /// Its value's JSON text now.
    pub value: String,
    /// Nothing valid is stored: its default.
    pub is_default: bool,
    /// The player may change it now (a save's only while a playthrough is open and its mod runs; never while locked).
    pub editable: bool,
    /// The line of help of the option shown now, empty for none ([`RowState::hint`]).
    pub hint: String,
    /// Why the row is locked now, empty when it is not ([`RowState::locked`]).
    pub locked: String,
    /// A preset's row, its option's values changed since ([`RowState::preset_changed`]).
    pub preset_changed: bool,
}

/// What a mod's row says beside its help now, as the Insert menu's rows say it: the Mods tab's rows and the kit's
/// `<SettingRow>` read it ([`Settings::row_state`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowState {
    /// A choice's line of help of the option shown: its mod's `setHints`, else its declaration's; empty for none.
    pub hint: String,
    /// Why it is locked: its mod's `setLocked`, else its `lockedBy` while that other setting is on; empty when it is
    /// not. The player's changes are refused meanwhile.
    pub locked: String,
    /// The value it shows while a `lockedBy` with a `value` locks it (its own is kept as it is).
    pub shown: Option<J>,
    /// A preset setting's row whose option chosen fills in rows of which one is not at its value now: the row says
    /// "<option> (changed)" ([`Settings::preset_changed`]).
    pub preset_changed: bool,
}

/// One row of the game's own settings, as the menu draws it (`game.h`'s menu rows).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuRow {
    /// Its mod.
    pub mod_id: String,
    /// Its key (the options file's line).
    pub key: String,
    /// Its label.
    pub label: String,
    /// Its help.
    pub help: String,
    /// What it holds.
    pub kind: SettingKind,
    /// Where its row goes.
    pub section: Section,
    /// A change takes effect at the next start.
    pub restart: bool,
    /// Quality presets leave it alone.
    pub preset_exempt: bool,
    /// Its value now.
    pub value: SettingValue,
    /// Its value's text, as the row shows it.
    pub text: String,
    /// How a slider's or a number's value reads.
    pub format: Format,
    /// Its default (the format's default text is for it).
    pub default: SettingValue,
    /// Shown now (its `shown_if` setting is on).
    pub shown: bool,
    /// Why its mod locked it now (shown, the player's changes refused), empty when it is not.
    pub locked: String,
    /// A preset's row, its option's values changed since ([`RowState::preset_changed`]).
    pub preset_changed: bool,
    /// What Longshot's own area mods say of it (empty for another mod's): its prompt's verb and question, a choice's
    /// first value and list, how its arrows move.
    pub native: super::NativeUse,
}

/// A row whose `shown_if` row is itself hidden is hidden too, down a chain of them (Fast-forward toggle: shown with a
/// Fast-forward trigger chosen, and that row only with Enable cheats on). `shown_if`, beside each row: its `shownIf` as
/// `<mod>:<key>`; one that names no row leaves the row as it is.
pub fn hide_rows_behind_hidden(rows: &mut [MenuRow], shown_if: &[Option<String>]) {
    let at: BTreeMap<String, usize> =
        rows.iter().enumerate().map(|(i, r)| (format!("{}:{}", r.mod_id, r.key), i)).collect();
    // (each pass hides the rows behind those hidden by the last; a chain ends within as many passes as rows)
    for _ in 0..rows.len() {
        let mut changed = false;
        for (i, other) in shown_if.iter().enumerate() {
            let hidden = other.as_deref().and_then(|o| at.get(o)).is_some_and(|&j| j != i && !rows[j].shown);
            if hidden && rows[i].shown {
                rows[i].shown = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// A menu edit queued for the game's thread: either a single setting edit or a coupled legacy upscaler ID (`0..=10`)
/// whose accompanying `resolution` change resolves against the effective state at application time.
enum MenuEdit {
    Set(String, String, Option<SettingValue>, Option<Arc<host_sys::settings_link::LsCapabilities>>),
    LegacyUpscaler { mod_id: String, key: String, legacy_id: i64 },
}

#[derive(Default)]
struct MenuShared {
    rows: Mutex<Arc<Vec<MenuRow>>>,
    edits: Mutex<Vec<MenuEdit>>,
}

/// The game's settings as the menu's thread reaches them: the rows' snapshot, and a setter.
#[derive(Clone, Default)]
pub struct MenuHandle {
    shared: Arc<MenuShared>,
}

impl MenuHandle {
    /// Every row of the game's settings now. Any thread.
    #[must_use]
    pub fn rows(&self) -> Arc<Vec<MenuRow>> {
        Arc::clone(&self.shared.rows.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// The last edit of a row still queued (made at the next acquire phase), if any: `Some(None)` for a queued reset. Any thread.
    #[must_use]
    pub fn pending(&self, mod_id: &str, key: &str) -> Option<Option<SettingValue>> {
        let edits = self.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        edits.iter().rev().find_map(|e| match e {
            MenuEdit::Set(m, k, v, _) if m == mod_id && k == key => Some(v.clone()),
            MenuEdit::LegacyUpscaler { mod_id: m, key: k, legacy_id } if m == mod_id && k == key => {
                let (engine, _) = host_sys::upscaler_legacy_codec::decode_legacy_upscaler(*legacy_id);
                Some(Some(SettingValue::Int(i64::from(engine as u8))))
            }
            MenuEdit::LegacyUpscaler { mod_id: m, legacy_id, .. } if m == mod_id && key == "resolution" => {
                let (_, is_aa) = host_sys::upscaler_legacy_codec::decode_legacy_upscaler(*legacy_id);
                let max_idx = i64::from(host_sys::scale_twelfth::MAX_TWELFTH - host_sys::scale_twelfth::MIN_TWELFTH);
                is_aa.then_some(Some(SettingValue::Int(max_idx)))
            }
            _ => None,
        })
    }

    /// A row's value set by the player; made at the next acquire phase (and told to its mod then). Any thread.
    pub fn set(&self, mod_id: &str, key: &str, value: SettingValue) {
        self.set_sampled(mod_id, key, Some(value), None);
    }

    /// Queue a legacy upscaler ID (`0..=10`) as one coupled edit so its accompanying `resolution` change resolves
    /// against the effective resolution at application time. Any thread.
    pub fn set_legacy_upscaler(&self, mod_id: &str, key: &str, legacy_id: i64) {
        self.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(MenuEdit::LegacyUpscaler {
            mod_id: mod_id.to_owned(),
            key: key.to_owned(),
            legacy_id,
        });
    }

    /// Remove a player mod override (or reset a `Codec::Resolution` setting to Dynamic `0`).
    /// Selecting the displayed default is still a normal edit.
    pub fn reset(&self, mod_id: &str, key: &str) {
        self.set_sampled(mod_id, key, None, None);
    }

    /// Queue a menu edit with the capabilities that supplied its displayed device choices.
    pub(crate) fn set_sampled(
        &self,
        mod_id: &str,
        key: &str,
        value: Option<SettingValue>,
        caps: Option<Arc<host_sys::settings_link::LsCapabilities>>,
    ) {
        self.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(MenuEdit::Set(
            mod_id.to_owned(),
            key.to_owned(),
            value,
            caps,
        ));
    }
}

/// Where a setting's value is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// The mod's settings store.
    Mod,
    /// The options file.
    Options,
    /// Memory, for the run.
    Run,
}

impl Kept {
    fn of(store: Store) -> Self {
        match store {
            Store::Options => Kept::Options,
            Store::Run => Kept::Run,
            Store::Global | Store::Profile | Store::Save => Kept::Mod,
        }
    }
}

/// A mod's declared settings, as the menu's rows and the menu's edits reach them.
struct Native {
    decls: Vec<SettingDecl>,
    specs: Vec<SettingSpec>,
    ver: Version,
    /// A script mod's (declared at its start, gone at its stop; told by `settings.changed`), else a native mod's.
    script: bool,
}

/// A mod's setting set for this run (a mod test's, `LONGSHOT_SET`'s): (mod, setting) to its
/// value, `None` when no switch sets it.
pub type SettingSwitch = Box<dyn Fn(&str, &str) -> Option<String> + Send>;

/// A keybind setting's key and pad button (`None`: none set).
pub type Keybind = (Option<String>, Option<String>);

/// A setting asked for as a keybind whose type is another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotKeybind;

/// A preset's option about to be chosen ([`Settings::leave_preset`]).
struct Chosen {
    /// The option's index.
    to: usize,
    /// Whether some row names it: it fills rows in. Else it is the player's own (Custom).
    fills_in: bool,
    /// Whether the option kept until now was one that fills rows in, so Custom's values are the remembered ones.
    away: bool,
}

/// A row Custom's own value was put back in ([`Settings::restore_custom`]).
struct PutBack {
    row: SettingSpec,
    /// What was kept there before (`None`: nothing, its default).
    was: Option<J>,
    changed: bool,
}

/// The settings service.
pub struct Settings {
    options: Arc<dyn OptionsFile>,
    /// A mod's setting set for this run (a mod test's, `LONGSHOT_SET`'s): (mod, setting) to its value.
    setting_switch: SettingSwitch,
    native: BTreeMap<String, Native>,
    changes: Vec<(String, String, Source)>,
    native_changes: BTreeMap<String, Vec<String>>,
    save_seen: u32,
    published: BTreeMap<(String, String), Vec<Publisher>>,
    menu: MenuHandle,
    menu_dirty: bool,
    /// The values of the settings kept for the run alone ([`Store::Run`]), by mod and key.
    run: BTreeMap<(String, String), J>,
    /// A choice row's hints as its mod set them now, in place of its declaration's, by mod and key.
    hints_now: BTreeMap<(String, String), Cow<'static, [&'static str]>>,
    /// A row its mod locked now, by mod and key: why, as the player reads it.
    locked_now: BTreeMap<(String, String), String>,
    /// The native mods switched off: their settings stay declared (their values kept, other mods' `shownIf` read
    /// them) but are no rows of the menu.
    hidden: BTreeSet<String>,
    /// Last observed encoded legacy upscaler ID (`0..=10`) for each `Codec::Upscaler` options setting, so changes from
    /// coupled resolution updates (including the host's Dynamic resolution toggle) emit `settings.readChanged`.
    legacy_upscaler: Vec<(String, String, i64)>,
}

fn row_spec(m: &ModManifest, key: &str) -> Option<SettingSpec> {
    match key {
        SOUND_VOLUME if m.asks(Permission::Audio) => Some(sound_volume()),
        DEBUG_KEY if m.asks(Permission::UiSettings) => Some(debug_key()),
        _ => m.setting(key).map(|(_, s)| s.clone()),
    }
}

impl Settings {
    /// The value of hidden native setting `key` (a fact a visible row's rule may read, with no menu row of its own):
    /// that one setting read, not all of them ([`Self::hidden_facts`]).
    pub(crate) fn hidden_fact(&self, storage: &Storage, key: &str) -> Option<SettingValue> {
        self.native
            .iter()
            .filter(|(id, _)| !self.hidden.contains(*id))
            .find_map(|(id, n)| n.decls.iter().any(|d| d.native.hidden && &*d.key == key).then_some(id))
            .and_then(|id| self.native_get_any(storage, id, key).ok())
    }

    /// Hidden native settings may be facts for visible rows, although they have no menu row themselves.
    pub(crate) fn hidden_facts(&self, storage: &Storage) -> Vec<(String, SettingValue)> {
        self.native
            .iter()
            .filter(|(id, _)| !self.hidden.contains(*id))
            .flat_map(|(id, n)| {
                n.decls
                    .iter()
                    .filter(|d| d.native.hidden)
                    .filter_map(move |d| self.native_get_any(storage, id, &d.key).ok().map(|v| (d.key.to_string(), v)))
            })
            .collect()
    }

    /// A service over the options file. `setting_switch`: the build's table's switches of system mods' settings.
    #[must_use]
    pub fn new(options: Arc<dyn OptionsFile>, setting_switch: SettingSwitch) -> Self {
        *OPTIONS_NOW.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&options));
        Settings {
            options,
            setting_switch,
            native: BTreeMap::new(),
            changes: Vec::new(),
            native_changes: BTreeMap::new(),
            save_seen: 0,
            published: BTreeMap::new(),
            menu: MenuHandle::default(),
            menu_dirty: true,
            run: BTreeMap::new(),
            hints_now: BTreeMap::new(),
            locked_now: BTreeMap::new(),
            hidden: BTreeSet::new(),
            legacy_upscaler: Vec::new(),
        }
    }

    /// The menu's handle (its thread's).
    #[must_use]
    pub fn menu(&self) -> MenuHandle {
        self.menu.clone()
    }

    /// A native mod's settings declared (at its registration): their rows join the menu's.
    pub fn declare_native(&mut self, id: &str, ver: Version, decls: &[SettingDecl]) {
        let specs = decls.iter().map(spec_of).collect();
        self.native.insert(id.to_owned(), Native { decls: decls.to_vec(), specs, ver, script: false });
        self.menu_dirty = true;
        self.legacy_upscaler.retain(|(m, _, _)| m != id);
        // (a setting the run sets over the file: shown locked, the player's value kept for the next start)
        for d in decls {
            let line = d.native.codec.binding_line(&d.key).unwrap_or_else(|| d.key.to_string());
            if d.store == Store::Options && self.options.set_by_run(&line) {
                let _ = self.set_locked(id, &d.key, Some(super::options::SET_BY_RUN));
            }
            if d.store == Store::Options && d.native.codec == Codec::Upscaler {
                let encoded = self.encoded_legacy_upscaler(id, &d.key);
                self.legacy_upscaler.push((id.to_owned(), d.key.to_string(), encoded));
            }
        }
    }

    /// The themes changed ([`crate::themes`]): the menu's rows published again, the Menu theme's value by its line.
    pub fn themes_changed(&mut self) {
        self.menu_dirty = true;
    }

    /// A native mod's rows shown in the menu (`shown`, while it is on) or left out (switched off). Its settings stay
    /// declared either way.
    pub fn set_shown(&mut self, id: &str, shown: bool) {
        let changed = if shown { self.hidden.remove(id) } else { self.hidden.insert(id.to_owned()) };
        self.menu_dirty |= changed;
        // (and its "abi" settings at their defaults in the game's snapshot while it is off)
        super::set_native_off(id, !shown);
    }

    /// Why a mod may not start with its settings, `None` when it may: a key of the options file (`"store":
    /// "options"`) that another mod's setting holds, or, for a mod not Longshot's own (`system`), one of the
    /// renderer's own rows' keys.
    #[must_use]
    pub fn refused(&self, id: &str, m: &ModManifest, system: bool) -> Option<String> {
        let lines: Vec<&str> = m.settings.iter().filter(|s| s.store == Store::Options).map(|s| s.id.as_str()).collect();
        if lines.is_empty() {
            return None;
        }
        for (other, n) in self.native.iter().filter(|(o, _)| o.as_str() != id) {
            if let Some(d) = n.decls.iter().find(|d| d.store == Store::Options && lines.contains(&d.key.as_ref())) {
                return Some(format!(
                    "its setting {} is kept in the options file under a key {other}'s setting holds",
                    d.key
                ));
            }
        }
        if !system {
            // (the options file's lines no setting declares: Longshot's own bookkeeping)
            if let Some(key) = lines.iter().find(|k| OWN_LINES.contains(k)) {
                return Some(format!("its setting {key} is kept in the options file under a key of Longshot's own"));
            }
        }
        None
    }

    /// A setting changed, to be told: once a frame, by the last who changed it, at its last change's place (a mod whose
    /// settings act on each other, Cheats' masks, hears them in the order the player left them).
    fn queue(&mut self, id: &str, key: &str, by: Source) {
        if let Some(i) = self.changes.iter().position(|c| c.0 == id && c.1 == key) {
            self.changes.remove(i);
        }
        self.changes.push((id.to_owned(), key.to_owned(), by));
    }

    /// A setting's value now as JSON, and whether something valid is stored: what is kept when it is still one of its
    /// values, else its default.
    fn value_of(&self, storage: &Storage, id: &str, ver: Version, s: &SettingSpec, kept: Kept) -> (J, bool) {
        let pack = self.options.pack().filter(|_| !super::pack::shared(id));
        let stored = match kept {
            Kept::Options => pack.map_or_else(|| options_value(&*self.options, s), |p| p.saved(id, s)),
            Kept::Run => self.run.get(&(id.to_owned(), s.id.clone())).cloned(),
            Kept::Mod => match storage.setting_get(id, ver, s.scope, &s.id) {
                Ok(Some(text)) => serde_json::from_str::<J>(&text).ok().filter(|v| setting::value_ok(s, v).is_ok()),
                _ => None,
            },
        };
        match stored {
            Some(v) => (v, true),
            None => (pack.and_then(|p| p.preset(id, s)).unwrap_or_else(|| s.default.clone()), false),
        }
    }

    /// Effective canonical twelfth (`0` Dynamic, `4..=12` fixed) for a `Codec::Resolution` setting, preferring the
    /// canonical options line (`--settings` / saved) over a raw `setting_switch` override.
    fn resolution_twelfth(&self, id: &str, key: &str) -> Option<i64> {
        self.options.line(key).and_then(|t| leading_int(&t)).or_else(|| {
            (self.setting_switch)(id, key)
                .and_then(|sw| host_sys::upscaler_legacy_codec::parse_resolution_override(&sw).ok())
                .map(i64::from)
        })
    }

    /// Map a canonical twelfth (`0` Dynamic, `4..=12` fixed) to the declared choice index for `Codec::Resolution`.
    /// Dynamic (`0`) returns `s.default` (index 4 = 67%), matching the fixed-mode slider default.
    fn resolution_choice_of(s: &SettingSpec, twelfth: i64) -> Option<J> {
        if twelfth == 0 {
            return Some(s.default.clone());
        }
        let idx = twelfth.checked_sub(s.native.first)?;
        let v = J::from(idx);
        setting::value_ok(s, &v).ok().map(|()| v)
    }

    /// The value this run: a system mod's setting switch when it is set to one of its values, else [`Self::value_of`].
    fn run_value(&self, storage: &Storage, id: &str, ver: Version, s: &SettingSpec, kept: Kept) -> J {
        if kept == Kept::Options
            && s.native.codec == Codec::Resolution
            && let Some(v) = self.resolution_twelfth(id, &s.id).and_then(|t| Self::resolution_choice_of(s, t))
        {
            return v;
        }
        if kept == Kept::Options
            && s.native.codec == Codec::Upscaler
            && let Some(raw) = self.options.line(&s.id).and_then(|t| leading_int(&t))
        {
            let v = J::from(host_sys::upscaler_legacy_codec::upscaler_from_runtime(raw) as u8);
            if setting::value_ok(s, &v).is_ok() {
                return v;
            }
        }
        if let Some(sw) = (self.setting_switch)(id, &s.id) {
            if s.native.codec == Codec::Resolution {
                if let Ok(twelfth) = host_sys::upscaler_legacy_codec::parse_resolution_override(&sw)
                    && let Some(v) = Self::resolution_choice_of(s, i64::from(twelfth))
                {
                    return v;
                }
            } else if s.native.codec == Codec::Upscaler {
                if let Ok((u, _)) = host_sys::upscaler_legacy_codec::parse_upscaler_override(&sw) {
                    let v = J::from(u as u8);
                    if setting::value_ok(s, &v).is_ok() {
                        return v;
                    }
                }
            } else if let Some(v) = line_value(s, &sw) {
                return v;
            }
            host_sys::log::warn(&format!(
                "mods: {id}: the switch for its setting {} is not one of its values: the setting's own",
                s.id
            ));
        }
        self.value_of(storage, id, ver, s, kept).0
    }

    /// A new value (`None` or `null`: the default again), checked and kept: whether it changed.
    #[allow(
        clippy::too_many_arguments,
        reason = "the setting's place as value_of takes it (storage, mod, version, spec, kept), then the value and when"
    )]
    fn put(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        s: &SettingSpec,
        kept: Kept,
        json: Option<&J>,
        now: bool,
    ) -> ApiResult<bool> {
        self.put_sampled(storage, id, ver, s, kept, json, now, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn put_sampled(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        s: &SettingSpec,
        kept: Kept,
        json: Option<&J>,
        now: bool,
        sampled: Option<&host_sys::settings_link::LsCapabilities>,
    ) -> ApiResult<bool> {
        let before = setting::json_of(s, &self.value_of(storage, id, ver, s, kept).0);
        let v = match json.filter(|v| !v.is_null()) {
            None => None,
            Some(v) => {
                setting::value_ok(s, v)
                    .map_err(|why| ApiError::argument(format!("setting \"{}\" (a {}): {why}", s.id, s.kind.name())))?;
                Some(v.clone())
            }
        };
        if kept == Kept::Options {
            if let Some(pack) = self.options.pack().filter(|_| !super::pack::shared(id)) {
                if !pack.put(id, s, v.as_ref()) {
                    return Err(ApiError::argument("could not change the pack's settings file"));
                }
                self.options.pack_changed();
                return Ok(setting::json_of(s, &self.value_of(storage, id, ver, s, kept).0) != before);
            }
            let reset_dynamic = v.is_none() && s.native.codec == Codec::Resolution;
            let val = v.unwrap_or_else(|| s.default.clone());
            let lines = if reset_dynamic {
                vec![(s.id.clone(), "0".to_owned())]
            } else {
                options_lines(s, &val, sampled)
                    .map_err(|why| ApiError::argument(format!("setting \"{}\" (a {}): {why}", s.id, s.kind.name())))?
            };
            // A live index can still be the same after a device list changes while its saved id is different;
            // Codec::Resolution can also move between Dynamic ("0") and the manifest default ("8", 67%).
            let changed = if sampled.is_some() || s.native.codec == Codec::Resolution {
                lines
                    .iter()
                    .any(|(key, text)| self.options.line(key).as_deref().map(str::trim_end) != Some(text.as_str()))
            } else {
                setting::json_of(s, &val) != before
            };
            // Reselecting the same distance preset can clear other mods' overrides.
            let distances = || super::view_distance::ROWS.map(|(k, _)| self.options.line(k));
            let prior = (!changed && s.id == super::view_distance::PRESET).then(distances);
            for (key, text) in lines {
                self.options.owned_by(&key, id);
                self.options.set_line(&key, &text);
            }
            return Ok(changed || prior.is_some_and(|old| old != distances()));
        }
        if kept == Kept::Run {
            let v = v.or_else(|| self.options.pack()?.preset(id, s)).unwrap_or_else(|| s.default.clone());
            let changed = setting::json_of(s, &v) != before;
            self.run.insert((id.to_owned(), s.id.clone()), v);
            return Ok(changed);
        }
        let text = v.as_ref().map(|v| setting::json_of(s, v));
        match storage.setting_put(id, ver, s.scope, &s.id, text.as_deref(), now) {
            Err(Refused) => Err(ApiError::new(
                ErrorClass::NewerData,
                format!(
                    "setting \"{}\" (a {}): the {} settings of this mod were written by a newer version (of the mod or of Longshot): they are kept as they are and not changed",
                    s.id,
                    s.kind.name(),
                    s.scope.name()
                ),
            )
            .with_field(0, s.scope.name())
            .with_field(1, "unknown")),
            Ok(false) => Err(ApiError::new(
                ErrorClass::Quota,
                format!("setting \"{}\" (a {}): it could not be kept (the scope holds too many keys)", s.id, s.kind.name()),
            )
            .with_field(0, s.scope.name())),
            Ok(true) => {
                let after = v.or_else(|| self.options.pack()?.preset(id, s)).unwrap_or_else(|| s.default.clone());
                Ok(setting::json_of(s, &after) != before)
            }
        }
    }

    // ---- script mods ----

    /// A mod that starts with declared settings (or the host's rows): their store opened, and a script mod's settings
    /// declared, for the menu's rows (those with a `"place"`), its edits and the other mods' `shownIf`. A native mod's
    /// were declared at its registration.
    pub fn attach(&mut self, main: &MainThread, storage: &mut Storage, id: &str, m: &ModManifest) {
        if !m.settings.is_empty() || m.asks(Permission::Audio) || m.asks(Permission::UiSettings) {
            storage.settings_attach(main, id, m.version);
        }
        if !m.settings.is_empty() && self.native.get(id).is_none_or(|n| n.script) {
            let decls = m.settings.iter().map(decl::decl_of).collect();
            let n = Native { decls, specs: m.settings.clone(), ver: m.version, script: true };
            self.native.insert(id.to_owned(), n);
            self.menu_dirty = true;
        }
    }

    /// The run ends (the game closes): the values kept for the run alone (`store = "run"`) go with it, so the next
    /// run's start has their defaults. (The game ends with its process; the fake game of `mod test` calls this at
    /// `game.fresh()`, its next session.)
    pub fn run_end(&mut self) {
        self.run.clear();
        self.menu_dirty = true;
    }

    /// A script mod that stopped: its settings are no rows of the menu any more (their values stay where they are kept).
    pub fn detach(&mut self, id: &str) {
        if self.native.get(id).is_some_and(|n| n.script) {
            self.native.remove(id);
            self.hints_now.retain(|(m, _), _| m != id);
            self.locked_now.retain(|(m, _), _| m != id);
            self.menu_dirty = true;
        }
    }

    /// `settings.get`: a declared setting's value now, as JSON text.
    pub fn get(
        &self,
        _main: &MainThread,
        storage: &Storage,
        id: &str,
        m: &ModManifest,
        key: &str,
    ) -> ApiResult<String> {
        self.value(storage, id, m, key)
    }

    /// A declared setting's value as JSON text, read off the main thread: the content stage's `settings.get` (its
    /// module runs before the game; a setting of scope `save` reads its default there, no save being loaded).
    pub fn value(&self, storage: &Storage, id: &str, m: &ModManifest, key: &str) -> ApiResult<String> {
        let (_, s) = m.setting(key).ok_or_else(|| unknown(key))?;
        Ok(setting::json_of(s, &self.run_value(storage, id, m.version, s, Kept::of(s.store))))
    }

    /// Effective canonical dense upscaler engine (`0..=7`) and Native AA flag for a `Codec::Upscaler` setting,
    /// preferring the canonical options line (`--settings` / player edit / saved) over a raw `setting_switch` override.
    fn upscaler_engine(&self, id: &str, key: &str) -> (host_sys::upscaler_spec::Upscaler, bool) {
        if let Some(raw) = self.options.line(key).and_then(|t| leading_int(&t)) {
            return (host_sys::upscaler_legacy_codec::upscaler_from_runtime(raw), false);
        }
        if let Some(sw) = (self.setting_switch)(id, key)
            && let Ok(pair) = host_sys::upscaler_legacy_codec::parse_upscaler_override(&sw)
        {
            return pair;
        }
        (host_sys::upscaler_legacy_codec::upscaler_from_runtime(0), false)
    }

    /// Encoded legacy upscaler ID (`0..=10`) for a `Codec::Upscaler` options setting paired with `resolution`.
    fn encoded_legacy_upscaler(&self, id: &str, key: &str) -> i64 {
        let (engine, forced_aa) = self.upscaler_engine(id, key);
        let twelfth = if forced_aa {
            host_sys::scale_twelfth::MAX_TWELFTH
        } else {
            u8::try_from(self.resolution_twelfth(id, "resolution").unwrap_or(0)).unwrap_or(0)
        };
        host_sys::upscaler_legacy_codec::encode_legacy_pair(engine, twelfth).0
    }

    /// Value as external mods see it (`settings.get("<mod>:<id>")`, `settings.readChanged`):
    /// translates `Codec::Resolution` from canonical twelfths (`0` Dynamic, `4..=12`) to legacy resolution IDs
    /// (`0` = Auto/Dynamic, `1..=9` = fixed scales) and `Codec::Upscaler` from dense engine IDs (`0..=7`) paired with
    /// `resolution` back to legacy upscaler IDs (`0..=10`, including `2`/`5`/`8` Native AA at 100%) so mods keep full
    /// compatibility with `main`.
    fn mod_api_value(&self, storage: &Storage, id: &str, ver: Version, s: &SettingSpec, kept: Kept) -> J {
        if kept == Kept::Options && s.native.codec == Codec::Resolution {
            let twelfth = self.resolution_twelfth(id, &s.id).unwrap_or(0);
            return J::from(host_sys::upscaler_legacy_codec::legacy_resolution_from_twelfth(twelfth));
        }
        if kept == Kept::Options && s.native.codec == Codec::Upscaler {
            return J::from(self.encoded_legacy_upscaler(id, &s.id));
        }
        self.run_value(storage, id, ver, s, kept)
    }

    /// Another mod's setting as JSON text, for a mod whose `reads` lists it (`settings.get("<mod>:<id>")`): `m` that
    /// mod's manifest while it runs. `None` while it does not run, or declares no such setting: a native mod's from
    /// its registration, a script mod's from its manifest.
    #[must_use]
    pub fn other_value(&self, storage: &Storage, id: &str, m: Option<&ModManifest>, key: &str) -> Option<String> {
        let m = m?;
        if let Some((i, n)) = self.native_spec(id, key).filter(|(_, n)| !n.script) {
            let s = &n.specs[i];
            return Some(setting::json_of(s, &self.mod_api_value(storage, id, n.ver, s, Kept::of(n.decls[i].store))));
        }
        self.value(storage, id, m, key).ok()
    }

    /// `settings.set`: a declared setting changed by the mod (`null`: its default); `settings.changed` at the next
    /// settings point.
    pub fn set(
        &mut self,
        _main: &MainThread,
        storage: &mut Storage,
        id: &str,
        m: &ModManifest,
        key: &str,
        value: &J,
    ) -> ApiResult<()> {
        let (_, s) = m.setting(key).ok_or_else(|| unknown(key))?;
        let s = s.clone();
        let kept = Kept::of(s.store);
        // (its preset: nothing filled in, but Custom's values remembered for when the player next chooses another)
        self.leave_preset(storage, id, m.version, &m.settings, &s, Some(value))?;
        if self.put(storage, id, m.version, &s, kept, Some(value), false)? {
            self.queue(id, key, Source::Mod);
            self.menu_dirty |= s.place.is_some();
        }
        Ok(())
    }

    /// Whether [`Self::player_set`] would take `json` (a JSON text) for `key`: a setting of the mod's, the value one of
    /// its own. Nothing is set (`mod test`'s fake game checks a value it keeps for a later start).
    pub fn player_value_ok(m: &ModManifest, key: &str, json: &str) -> bool {
        let Some(s) = row_spec(m, key) else { return false };
        let Ok(v) = serde_json::from_str::<J>(json) else { return false };
        if v.is_null() {
            return true;
        }
        if setting::value_ok(&s, &v).is_err() {
            return false;
        }
        Kept::of(s.store) != Kept::Options || options_lines(&s, &v, None).is_ok()
    }

    /// The player's value for a row of a mod's page (the Mods tab's edit, made on the main thread): `false` when it
    /// is not one of its values, or not editable now (a locked row takes no change of the player's, as the Insert
    /// menu's takes none; a `readOnly` row is the mod's to write), or is a preset whose Custom values could not be
    /// remembered or put back.
    pub fn player_set(
        &mut self,
        storage: &mut Storage,
        id: &str,
        m: &ModManifest,
        key: &str,
        json: Option<&str>,
        editable: bool,
    ) -> bool {
        let Some(s) = row_spec(m, key) else { return false };
        let locked = s.layout.read_only || !self.row_state(storage, id, key).locked.is_empty();
        if locked {
            return false;
        }
        if !editable {
            return false;
        }
        // (a preset: Custom's values remembered or put back first, then its rows filled in; a mod with no script too,
        // from its manifest)
        let value = json.and_then(|t| serde_json::from_str::<J>(t).ok());
        let (chosen, back) = match self.before_preset(storage, id, m.version, &m.settings, &s, value.as_ref()) {
            Ok(before) => before,
            Err(e) => {
                host_sys::log::warn(&format!("mods: {id}: the setting {key} was not changed: {}", e.message));
                return false;
            }
        };
        if !self.player_kept(storage, id, m, key, json, editable) {
            self.undo_custom(storage, id, m.version, back);
            return false;
        }
        if let Some(chosen) = chosen {
            self.fill_in_preset(storage, id, m.version, &m.settings, &s, &chosen, back);
        }
        true
    }

    /// As [`Self::player_set`], for a value the player stored before the game started (a test's start settings, as
    /// the profile's own): kept whatever locks its row as the game starts, as a lock leaves the row's own value.
    pub fn player_kept(
        &mut self,
        storage: &mut Storage,
        id: &str,
        m: &ModManifest,
        key: &str,
        json: Option<&str>,
        editable: bool,
    ) -> bool {
        let Some(s) = row_spec(m, key) else { return false };
        if !editable {
            return false;
        }
        let v = match json.map(serde_json::from_str::<J>) {
            None => None,
            Some(Ok(v)) => Some(v),
            Some(Err(_)) => return false,
        };
        // (the debug page's key is read from the renderer's key queue, which the wheel never reaches: a notch of it
        //  would be a key that opens nothing; a mod's own action reads the game's presses and may take one)
        if key == DEBUG_KEY
            && v.as_ref()
                .and_then(|v| v.get("key"))
                .and_then(J::as_str)
                .and_then(key_names::vk)
                .is_some_and(key_names::press_only)
        {
            return false;
        }
        match self.put(storage, id, m.version, &s, Kept::of(s.store), v.as_ref(), true) {
            Err(e) => {
                host_sys::log::warn(&format!("mods: {id}: the setting {key} was not changed: {}", e.message));
                false
            }
            Ok(was_new) => {
                if key == SOUND_VOLUME || key == DEBUG_KEY {
                    // (the host's rows: no settings.changed)
                    if was_new {
                        host_sys::log::info(&format!(
                            "mods: {id}: the player set its {} to {}",
                            s.label,
                            json.unwrap_or("its default")
                        ));
                    }
                } else if was_new {
                    // (a secret's value never reaches the log)
                    if s.secret() {
                        host_sys::log::info(&format!("mods: {id}: the player set {key}"));
                    } else {
                        host_sys::log::info(&format!(
                            "mods: {id}: the player set {key} to {}",
                            json.unwrap_or("its default")
                        ));
                    }
                    self.queue(id, key, Source::Player);
                    self.menu_dirty |= s.place.is_some();
                }
                true
            }
        }
    }

    /// A mod's page's rows: its declared settings (but those with no row, and the views of another, which has its row
    /// there), then the host's Sound volume (a mod that asks for `audio`).
    #[must_use]
    pub fn rows(
        &self,
        id: &str,
        m: &ModManifest,
        running: bool,
        save_open: bool,
        storage: &Storage,
    ) -> Vec<SettingRow> {
        let shown = |s: &&SettingSpec| !s.native.hidden && s.native.codec != super::Codec::View;
        let mut specs: Vec<SettingSpec> = m.settings.iter().filter(shown).cloned().collect();
        if m.asks(Permission::Audio) {
            specs.push(sound_volume());
        }
        // (the presets among them, found once: only a preset's own row reads whether it is changed)
        let presets: BTreeSet<&str> =
            m.settings.iter().filter_map(|s| s.preset_values.as_ref().map(|p| p.setting.as_str())).collect();
        specs
            .into_iter()
            .map(|s| {
                let preset = presets.contains(s.id.as_str());
                self.row(storage, id, m, s, running, save_open, preset)
            })
            .collect()
    }

    /// A mod's "Open debug page" row (a mod that asks for `ui.settings`).
    #[must_use]
    pub fn debug_key_row(&self, id: &str, m: &ModManifest, storage: &Storage) -> Option<SettingRow> {
        m.asks(Permission::UiSettings).then(|| self.row(storage, id, m, debug_key(), true, true, false))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the page's place (storage, mod, manifest), the row, and its state now"
    )]
    fn row(
        &self,
        storage: &Storage,
        id: &str,
        m: &ModManifest,
        s: SettingSpec,
        running: bool,
        save_open: bool,
        preset: bool,
    ) -> SettingRow {
        let (v, stored) = self.value_of(storage, id, m.version, &s, Kept::of(s.store));
        // (the hint of the value the row shows: its kept one, as the tab shows it)
        let RowState { hint, locked, shown, .. } = self.row_state_of(storage, id, &s.id, Some(&v));
        let preset_changed = preset && self.preset_changed(storage, id, m.version, &m.settings, &s);
        SettingRow {
            value: setting::json_of(&s, shown.as_ref().unwrap_or(&v)),
            is_default: !stored,
            editable: (s.scope != SettingScope::Save || (running && save_open))
                && locked.is_empty()
                && !s.layout.read_only,
            hint,
            locked,
            preset_changed,
            spec: s,
        }
    }

    /// What mod `id`'s row `key` says beside its help now ([`RowState`]): nothing for a setting not declared (a mod
    /// that does not run, a host's row).
    #[must_use]
    pub fn row_state(&self, storage: &Storage, id: &str, key: &str) -> RowState {
        let mut state = self.row_state_of(storage, id, key, None);
        if let Some((i, n)) = self.native_spec(id, key) {
            state.preset_changed = self.preset_changed(storage, id, n.ver, &n.specs, &n.specs[i]);
        }
        state
    }

    /// [`Self::row_state`], its hint of `value` (the run's when `None`: a system mod's setting switch's, else the kept
    /// one) unless a lock shows a value of its own.
    fn row_state_of(&self, storage: &Storage, id: &str, key: &str, value: Option<&J>) -> RowState {
        let Some((i, n)) = self.native_spec(id, key) else { return RowState::default() };
        let (d, s) = (&n.decls[i], &n.specs[i]);
        let k = (id.to_owned(), key.to_owned());
        let declared = self.declared_lock(storage, id, d);
        let shown = declared.and_then(|l| l.value.clone());
        let locked = self.locked_now.get(&k).cloned().or_else(|| declared.map(|l| l.why.clone())).unwrap_or_default();
        let hint = match &d.kind {
            SettingKind::Choice { hints, .. } => {
                // (the option shown: the lock's while it shows one)
                let v = shown
                    .clone()
                    .or_else(|| value.cloned())
                    .unwrap_or_else(|| self.run_value(storage, id, n.ver, s, Kept::of(d.store)));
                let at = usize::try_from(i64::of_value(&from_json(s, &v))).ok();
                let hints = self.hints_now.get(&k).unwrap_or(hints);
                at.and_then(|at| hints.get(at)).copied().unwrap_or("").to_owned()
            }
            _ => String::new(),
        };
        RowState { hint, locked, shown, preset_changed: false }
    }

    // ---- presets: a suggestion, filled in ----

    /// Whether `preset` (one of `specs`, mod `id`'s settings) is a preset: a setting some row's `presetValues` names.
    fn is_preset(specs: &[SettingSpec], preset: &str) -> bool {
        specs.iter().any(|s| s.preset_values.as_ref().is_some_and(|p| p.setting == preset))
    }

    /// The option of `preset` that its value `v` is: its index and label (`None`: no choice, or none of its options).
    fn preset_option<'s>(preset: &'s SettingSpec, v: &J) -> Option<(usize, &'s str)> {
        let SettingType::Choice { options } = &preset.kind else { return None };
        let at = usize::try_from(i64::of_value(&from_json(preset, v))).ok()?;
        options.get(at).map(|o| (at, o.as_str()))
    }

    /// The rows of `specs` preset `preset` fills in under option `label`, each with its value there.
    fn preset_values<'s>(specs: &'s [SettingSpec], preset: &str, label: &str) -> Vec<(&'s SettingSpec, &'s J)> {
        specs
            .iter()
            .filter_map(|s| {
                let p = s.preset_values.as_ref().filter(|p| p.setting == preset)?;
                p.values.iter().find(|(o, _)| o == label).map(|(_, v)| (s, v))
            })
            .collect()
    }

    /// Whether `preset` (one of `specs`, mod `id`'s) is a preset whose option chosen fills in rows, one of which is not
    /// at that option's value now: the player changed it since, and its row says "<option> (changed)". `false` for
    /// any other setting, and under an option no row names (Custom).
    #[must_use]
    pub fn preset_changed(
        &self,
        storage: &Storage,
        id: &str,
        ver: Version,
        specs: &[SettingSpec],
        preset: &SettingSpec,
    ) -> bool {
        if !Self::is_preset(specs, &preset.id) {
            return false;
        }
        let chosen = self.run_value(storage, id, ver, preset, Kept::of(preset.store));
        let Some((_, label)) = Self::preset_option(preset, &chosen) else { return false };
        Self::preset_values(specs, &preset.id, label).into_iter().any(|(s, want)| {
            let now = self.run_value(storage, id, ver, s, Kept::of(s.store));
            from_json(s, &now) != from_json(s, want)
        })
    }

    /// Where Custom's own value of the row of id `row` is remembered while a preset's fills it in: beside the row, in
    /// the same file (the options file, the store's scope) or the run, under its id and a `+` (a character no setting's
    /// id has). One write then holds a preset, its rows and Custom's values, whichever file they are in, so none of them
    /// reaches the disk without the others. A key a row, not one for them all: together they may pass what one stored
    /// value may be ([`crate::storage::VALUE_BYTES`]).
    fn custom_key(row: &str) -> String {
        format!("{row}+custom")
    }

    /// A row of the options file's Custom value as a setting of its own: [`Self::custom_key`], a plain line of text
    /// holding the value's JSON (`null` for none kept: the row's default as it is when Custom comes back). Never the
    /// row's codec, which may write and read other lines than its own (a device's, `output_res`).
    fn custom_spec(s: &SettingSpec) -> SettingSpec {
        let mut c = s.clone();
        c.id = Self::custom_key(&s.id);
        c.renamed_from = s.renamed_from.iter().map(|r| Self::custom_key(r)).collect();
        c.place = None;
        c.preset_values = None;
        c.locked_by = None;
        c.kind = SettingType::Text { max_length: usize::MAX, secret: s.secret() };
        c.default = J::String(String::new());
        c.native = super::NativeUse::default();
        c
    }

    /// What row `s` of mod `id` holds with nothing kept for it: the pack's preset, else its default.
    fn unset_value(&self, id: &str, s: &SettingSpec) -> J {
        let pack = self.options.pack().filter(|_| !super::pack::shared(id));
        pack.and_then(|p| p.preset(id, s)).unwrap_or_else(|| s.default.clone())
    }

    /// Custom's own value of row `s`, when one is remembered (under its id, else one it had before): `null` for its
    /// default, and for one the row does not take any more.
    fn custom_value(&self, storage: &Storage, id: &str, ver: Version, s: &SettingSpec) -> Result<Option<J>, Refused> {
        if s.store == Store::Options {
            // (an empty line: none, as a file that keeps every line keeps a forgotten one)
            let (v, stored) = self.value_of(storage, id, ver, &Self::custom_spec(s), Kept::Options);
            let text = v.as_str().filter(|t| stored && !t.is_empty()).map(str::to_owned);
            return Ok(text.map(|t| {
                serde_json::from_str::<J>(&t).ok().filter(|v| setting::value_ok(s, v).is_ok()).unwrap_or(J::Null)
            }));
        }
        for row in std::iter::once(&s.id).chain(&s.renamed_from) {
            let key = Self::custom_key(row);
            let v = if s.store == Store::Run {
                self.run.get(&(id.to_owned(), key)).cloned()
            } else {
                let text = storage.setting_get(id, ver, s.scope, &key)?;
                text.and_then(|t| serde_json::from_str::<J>(&t).ok())
            };
            if let Some(v) = v {
                return Ok(Some(if setting::value_ok(s, &v).is_ok() { v } else { J::Null }));
            }
        }
        Ok(None)
    }

    /// Whether something is kept for `s` that is none of its values, so that it reads as its default (an option a mod
    /// update took away).
    fn keeps_no_value_of_its_own(&self, storage: &Storage, id: &str, ver: Version, s: &SettingSpec) -> bool {
        let kept = Kept::of(s.store);
        let any = match kept {
            Kept::Options => match self.options.pack().filter(|_| !super::pack::shared(id)) {
                Some(pack) => pack.keeps(id, s),
                None => std::iter::once(&s.id).chain(&s.renamed_from).any(|k| self.options.line(k).is_some()),
            },
            Kept::Run => false,
            Kept::Mod => matches!(storage.setting_get(id, ver, s.scope, &s.id), Ok(Some(_))),
        };
        any && !self.value_of(storage, id, ver, s, kept).1
    }

    /// The rows of `specs` that preset `preset` sets under any of its options.
    fn preset_rows<'s>(specs: &'s [SettingSpec], preset: &str) -> impl Iterator<Item = &'s SettingSpec> {
        specs.iter().filter(move |s| s.preset_values.as_ref().is_some_and(|p| p.setting == preset))
    }

    /// Before setting `preset` (one of `specs`, mod `id`'s) is given `value` (`None` or `null`: its default): when that
    /// is an option rows name, the values of the rows the preset sets are remembered as Custom's, a row at its default
    /// as `null`: every row's when an option no row names (Custom) is left, else those of the rows none is remembered
    /// for (a mod update may have the preset set more rows than when Custom was left). `None` when `preset` is no
    /// preset or `value` none of its options. An error, and the preset is not to change: a value could not be
    /// remembered, or those remembered cannot be read.
    ///
    /// The options are those kept, not a run's switch's: the rows written are the kept ones too.
    fn leave_preset(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        specs: &[SettingSpec],
        preset: &SettingSpec,
        value: Option<&J>,
    ) -> ApiResult<Option<Chosen>> {
        if !Self::is_preset(specs, &preset.id) {
            return Ok(None);
        }
        let now = self.value_of(storage, id, ver, preset, Kept::of(preset.store)).0;
        let pack = self.options.pack().filter(|_| !super::pack::shared(id));
        let next = match value.filter(|v| !v.is_null()) {
            Some(v) if setting::value_ok(preset, v).is_err() => return Ok(None),
            Some(v) => v.clone(),
            None => pack.and_then(|p| p.preset(id, preset)).unwrap_or_else(|| preset.default.clone()),
        };
        // (a pack's settings file that could not be read is not written: its rows read as defaults, not Custom's)
        if preset.store == Store::Options && pack.is_some_and(|p| !p.writable()) {
            return Err(ApiError::argument("could not change the pack's settings file"));
        }
        let (Some((_, now_label)), Some((to, to_label))) =
            (Self::preset_option(preset, &now), Self::preset_option(preset, &next))
        else {
            return Ok(None);
        };
        let names = |label: &str| !Self::preset_values(specs, &preset.id, label).is_empty();
        let chosen = Chosen {
            to,
            fills_in: names(to_label),
            away: names(now_label) || self.keeps_no_value_of_its_own(storage, id, ver, preset),
        };
        let refused = |s: &SettingSpec, why: &str| {
            ApiError::new(
                ErrorClass::Quota,
                format!("setting \"{}\": not changed, as its Custom value of \"{}\" {why}", preset.id, s.id),
            )
            .with_field(0, s.scope.name())
        };
        let mut forgotten = Vec::new();
        for s in Self::preset_rows(specs, &preset.id) {
            let remembered = match self.custom_value(storage, id, ver, s) {
                Ok(v) => v.is_some(),
                Err(Refused) if chosen.away => {
                    return Err(refused(s, "cannot be read (the settings there are a newer version's)"));
                }
                Err(Refused) => false,
            };
            if !(chosen.away && remembered) {
                forgotten.push(s);
            }
        }
        if !chosen.fills_in {
            return Ok(Some(chosen));
        }
        for (i, s) in forgotten.iter().enumerate() {
            let (v, stored) = self.value_of(storage, id, ver, s, Kept::of(s.store));
            // (one file for them all, the manifest's check: the store's scope written once, with the last)
            let last = i + 1 == forgotten.len();
            // (a row with nothing kept as null: it comes back as its default then, a mod update's or a pack release's)
            let v = if stored { v } else { J::Null };
            if s.store == Store::Options {
                // (in the options file, with the preset and its rows)
                let text = J::String(if v.is_null() { "null".to_owned() } else { setting::json_of(s, &v) });
                self.put(storage, id, ver, &Self::custom_spec(s), Kept::Options, Some(&text), last)
                    .map_err(|e| refused(s, &format!("could not be kept ({})", e.message)))?;
                continue;
            }
            let key = Self::custom_key(&s.id);
            if s.store == Store::Run {
                self.run.insert((id.to_owned(), key), v);
                continue;
            }
            match storage.setting_put(id, ver, s.scope, &key, Some(&v.to_string()), last) {
                Ok(true) => {}
                Ok(false) => return Err(refused(s, "could not be kept (the scope holds too many keys)")),
                Err(Refused) => {
                    return Err(refused(s, "could not be kept (the settings there are a newer version's)"));
                }
            }
        }
        Ok(Some(chosen))
    }

    /// The player's choice of `value` for `preset`, before it is kept: [`Self::leave_preset`], then
    /// [`Self::restore_custom`]. An error, and nothing changed: the preset is not to change either.
    fn before_preset(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        specs: &[SettingSpec],
        preset: &SettingSpec,
        value: Option<&J>,
    ) -> ApiResult<(Option<Chosen>, Vec<PutBack>)> {
        let Some(chosen) = self.leave_preset(storage, id, ver, specs, preset, value)? else {
            return Ok((None, Vec::new()));
        };
        let back = self.restore_custom(storage, id, ver, specs, preset, &chosen)?;
        Ok((Some(chosen), back))
    }

    /// The player comes back to an option no row names (Custom): the rows' own values, where they were remembered, put
    /// back, all of them or, with an error, none; the preset is not to change then. Before the preset's own change, and
    /// handed to the writer with it, so the file never holds Custom over another option's rows. Returns the rows put
    /// back, for [`Self::undo_custom`] and [`Self::fill_in_preset`]; none for any other choice.
    fn restore_custom(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        specs: &[SettingSpec],
        preset: &SettingSpec,
        chosen: &Chosen,
    ) -> ApiResult<Vec<PutBack>> {
        if chosen.fills_in || !chosen.away {
            return Ok(Vec::new());
        }
        let mut own: Vec<(&SettingSpec, Option<J>)> = Self::preset_rows(specs, &preset.id)
            .filter_map(|s| {
                let v = self.custom_value(storage, id, ver, s).ok().flatten()?;
                // (one as nothing kept gives it: nothing kept, as it was)
                let unset = setting::json_of(s, &self.unset_value(id, s));
                Some((s, Some(v).filter(|v| !v.is_null() && setting::json_of(s, v) != unset)))
            })
            .collect();
        // (the defaults first: each gives up its key, which a full store may need for the others)
        own.sort_by_key(|(_, v)| v.is_some());
        let mut done = Vec::with_capacity(own.len());
        for (s, v) in own {
            let (was, stored) = self.value_of(storage, id, ver, s, Kept::of(s.store));
            match self.put(storage, id, ver, s, Kept::of(s.store), v.as_ref(), false) {
                Ok(changed) => done.push(PutBack { row: s.clone(), was: stored.then_some(was), changed }),
                Err(e) => {
                    self.undo_custom(storage, id, ver, done);
                    return Err(e);
                }
            }
        }
        Ok(done)
    }

    /// [`Self::restore_custom`] undone, newest first (each step leaves the store as it was, so it has room for it).
    fn undo_custom(&mut self, storage: &mut Storage, id: &str, ver: Version, done: Vec<PutBack>) {
        for p in done.into_iter().rev() {
            if let Err(e) = self.put(storage, id, ver, &p.row, Kept::of(p.row.store), p.was.as_ref(), false) {
                host_sys::log::warn(&format!("mods: {id}: {} was not put back: {}", p.row.id, e.message));
            }
        }
    }

    /// The player chose an option of preset `preset` (one of `specs`, mod `id`'s settings), and it is kept: a preset is
    /// a suggestion. Choosing an option rows name fills each of those rows in with its value there (again, when it was
    /// already chosen), and every row stays the player's to change; [`Self::leave_preset`] remembered Custom's values.
    /// Coming back to an option no row names (Custom), the rows' own values are `back` already
    /// ([`Self::restore_custom`]). A row locked now is filled in under its lock, which leaves the row's own value. Each
    /// row changed is told as the player's change.
    #[allow(
        clippy::too_many_arguments,
        reason = "the preset's place (storage, mod, version, its settings), the preset, its option and the rows put back"
    )]
    fn fill_in_preset(
        &mut self,
        storage: &mut Storage,
        id: &str,
        ver: Version,
        specs: &[SettingSpec],
        preset: &SettingSpec,
        chosen: &Chosen,
        back: Vec<PutBack>,
    ) {
        let SettingType::Choice { options } = &preset.kind else { return };
        let option = &options[chosen.to];
        let mut changed: Vec<String> = back.into_iter().filter(|p| p.changed).map(|p| p.row.id).collect();
        if chosen.fills_in {
            // (a value at the row's default kept as its default: the row is not marked changed for it; those first, as
            // each gives up its key)
            let mut rows: Vec<(&SettingSpec, Option<&J>)> = Self::preset_values(specs, &preset.id, option)
                .into_iter()
                .map(|(s, v)| (s, Some(v).filter(|v| from_json(s, v) != from_json(s, &s.default))))
                .collect();
            rows.sort_by_key(|(_, v)| v.is_some());
            for (s, v) in rows {
                match self.put(storage, id, ver, s, Kept::of(s.store), v, true) {
                    Ok(true) => changed.push(s.id.clone()),
                    Ok(false) => {}
                    Err(e) => host_sys::log::warn(&format!(
                        "mods: {id}: the preset's value of {} was not kept: {}",
                        s.id, e.message
                    )),
                }
            }
        }
        if changed.is_empty() {
            return;
        }
        for key in &changed {
            self.queue(id, key, Source::Player);
        }
        self.menu_dirty = true;
        host_sys::log::info(&format!("mods: {id}: {} {option} filled in {}", preset.id, changed.join(", ")));
    }

    /// Mod `id`'s presets forget Custom's remembered values (a reset of every setting: nothing to come back to).
    pub fn forget_custom_values(&mut self, storage: &mut Storage, id: &str, m: &ModManifest) {
        for s in m.settings.iter().filter(|s| s.preset_values.is_some()) {
            if s.store == Store::Options {
                // (in the options file, written with the rows' own resets or not at all; a file that keeps every line
                // keeps the row's default, which brings back what the reset left)
                if let Err(e) = self.put(storage, id, m.version, &Self::custom_spec(s), Kept::Options, None, true) {
                    host_sys::log::warn(&format!(
                        "mods: {id}: Custom's value of {} was not forgotten: {}",
                        s.id, e.message
                    ));
                }
                continue;
            }
            for row in std::iter::once(&s.id).chain(&s.renamed_from) {
                let key = Self::custom_key(row);
                if s.store == Store::Run {
                    self.run.remove(&(id.to_owned(), key));
                } else {
                    let _ = storage.setting_put(id, m.version, s.scope, &key, None, true);
                }
            }
        }
    }

    /// A mod's HUD layout as its store keeps it (JSON text: `services::shared::hud_layout_of` reads it).
    #[must_use]
    pub fn hud_layout(&self, storage: &Storage, id: &str, ver: Version) -> String {
        self.value_of(storage, id, ver, &hud_layout(), Kept::Mod).0.as_str().unwrap_or("{}").to_owned()
    }

    /// A mod's HUD layout kept (the player's, from the Mods tab): `false` when its store refused it.
    pub fn hud_layout_set(&mut self, storage: &mut Storage, id: &str, ver: Version, text: &str) -> bool {
        let v = J::String(text.to_owned());
        match self.put(storage, id, ver, &hud_layout(), Kept::Mod, Some(&v), true) {
            Ok(_) => true,
            Err(e) => {
                host_sys::log::warn(&format!("mods: {id}: its HUD layout was not kept: {}", e.message));
                false
            }
        }
    }

    /// The host's Sound volume of a mod's sounds, as a gain (the Audio tab's curve: 50% is a quarter).
    #[must_use]
    pub fn sound_volume(&self, storage: &Storage, id: &str, ver: Version) -> f64 {
        let percent =
            self.value_of(storage, id, ver, &sound_volume(), Kept::Mod).0.as_f64().unwrap_or(100.0).clamp(0.0, 100.0);
        (percent / 100.0) * (percent / 100.0)
    }

    /// A keybind setting's key and button now: `None` when the mod declares no such setting; `Err(NotKeybind)` when it
    /// is not a keybind.
    pub fn keybind(
        &self,
        storage: &Storage,
        id: &str,
        m: &ModManifest,
        key: &str,
    ) -> Result<Option<Keybind>, NotKeybind> {
        let Some(s) = row_spec(m, key) else { return Ok(None) };
        if s.kind != SettingType::Keybind {
            return Err(NotKeybind);
        }
        let v = self.value_of(storage, id, m.version, &s, Kept::of(s.store)).0;
        let part = |k: &str| v.get(k).and_then(J::as_str).map(str::to_owned);
        Ok(Some((part("key"), part("pad"))))
    }

    // ---- native mods ----

    /// A native mod's keybind settings, in its declaration's order: each one's key, its label and its value now (the
    /// Keybinds page's; none for a mod that is not native or has none).
    #[must_use]
    pub fn native_keybinds(&self, storage: &Storage, id: &str) -> Vec<(String, String, Keybind)> {
        let Some(n) = self.native.get(id).filter(|n| !n.script) else { return Vec::new() };
        n.decls
            .iter()
            .zip(&n.specs)
            .filter(|(_, s)| s.kind == SettingType::Keybind)
            .map(|(d, s)| {
                let v = self.run_value(storage, id, n.ver, s, Kept::of(d.store));
                let part = |k: &str| v.get(k).and_then(J::as_str).map(str::to_owned);
                (s.id.clone(), s.label.clone(), (part("key"), part("pad")))
            })
            .collect()
    }

    fn native_spec(&self, id: &str, key: &str) -> Option<(usize, &Native)> {
        let n = self.native.get(id)?;
        n.decls.iter().position(|d| d.key == key).map(|i| (i, n))
    }

    /// A native mod's setting's value now.
    pub fn native_get(&self, _main: &MainThread, storage: &Storage, id: &str, key: &str) -> ApiResult<SettingValue> {
        let (i, n) = self.native_spec(id, key).ok_or_else(|| unknown(key))?;
        let s = &n.specs[i];
        Ok(from_json(s, &self.run_value(storage, id, n.ver, s, Kept::of(n.decls[i].store))))
    }

    /// A native mod's setting set by the mod itself.
    pub fn native_set(
        &mut self,
        _main: &MainThread,
        storage: &mut Storage,
        id: &str,
        key: &str,
        value: &SettingValue,
    ) -> ApiResult<()> {
        let (i, n) = self.native_spec(id, key).ok_or_else(|| unknown(key))?;
        let (s, ver, kept) = (n.specs[i].clone(), n.ver, Kept::of(n.decls[i].store));
        if self.put(storage, id, ver, &s, kept, Some(&to_json(value)), false)? {
            self.queue(id, key, Source::Mod);
            self.menu_dirty = true;
        }
        Ok(())
    }

    /// A native mod's choice row's hints (a line a choice, as its declaration's `hints`) set in place of its
    /// declaration's until set again; `None` puts the declaration's back. A row that is not a choice, or a list not
    /// one a choice, is an ArgumentError.
    pub fn native_set_hints(&mut self, id: &str, key: &str, hints: Option<&'static [&'static str]>) -> ApiResult<()> {
        self.set_hints(id, key, hints.map(Cow::Borrowed))
    }

    /// `settings.setHints`: a choice's hints (a line an option, shown under its row in the menu) in place of its
    /// declaration's until set again; `None` puts the declaration's back. As [`Self::native_set_hints`]; each hint is
    /// checked as mod.toml's (its line breaks kept, a `\r\n` one), and one that is not is an ArgumentError.
    pub fn script_set_hints(
        &mut self,
        id: &str,
        m: &ModManifest,
        key: &str,
        hints: Option<&[String]>,
    ) -> ApiResult<()> {
        // (as mod.toml's hints: its line breaks kept, a \r\n one; another control character refused)
        let hints = hints
            .map(|h| {
                h.iter()
                    .map(|t| {
                        setting::para_text(t, setting::HELP_MAX).ok_or_else(|| {
                            ApiError::argument(format!(
                                "setHints(\"{key}\"): a hint is text of at most {} bytes, with no control \
                                 character but line breaks",
                                setting::HELP_MAX
                            ))
                        })
                    })
                    .collect::<ApiResult<Vec<_>>>()
            })
            .transpose()?;
        if m.setting(key).is_none() {
            return Err(unknown(key));
        }
        // (interned only once the setting is the mod's: they last as long as the game)
        self.set_hints(id, key, hints.map(|h| Cow::Owned(h.iter().map(|t| decl::interned(t)).collect())))
    }

    fn set_hints(&mut self, id: &str, key: &str, hints: Option<Cow<'static, [&'static str]>>) -> ApiResult<()> {
        let (i, n) = self.native_spec(id, key).ok_or_else(|| unknown(key))?;
        let SettingKind::Choice { choices, .. } = &n.decls[i].kind else {
            return Err(ApiError::argument(format!("{key}: not a choice, which alone has a hint a choice")));
        };
        let k = (id.to_owned(), key.to_owned());
        match hints {
            Some(h) if h.len() != choices.len() => {
                return Err(ApiError::argument(format!("{key}: {} hints for {} choices", h.len(), choices.len())));
            }
            Some(h) => {
                if self.hints_now.get(&k) != Some(&h) {
                    self.hints_now.insert(k, h);
                    self.menu_dirty = true;
                }
            }
            None => {
                if self.hints_now.remove(&k).is_some() {
                    self.menu_dirty = true;
                }
            }
        }
        Ok(())
    }

    /// A native mod's row locked: shown, but the player cannot change it, `why` saying so under its help (`"Visit an
    /// area to tune its simulated turf."`); `None` unlocks it. The mod itself still sets it. Not kept: a start shows
    /// it unlocked. Its line breaks are kept (a `\r\n` one). An unknown key, or a reason that is empty, too long or holds
    /// another control character, is an ArgumentError.
    pub fn native_set_locked(&mut self, id: &str, key: &str, why: Option<&str>) -> ApiResult<()> {
        self.set_locked(id, key, why)
    }

    /// `settings.setLocked`: as [`Self::native_set_locked`], for a script mod's setting with a place.
    pub fn script_set_locked(&mut self, id: &str, m: &ModManifest, key: &str, why: Option<&str>) -> ApiResult<()> {
        if m.setting(key).is_none() {
            return Err(unknown(key));
        }
        self.set_locked(id, key, why)
    }

    fn set_locked(&mut self, id: &str, key: &str, why: Option<&str>) -> ApiResult<()> {
        self.native_spec(id, key).ok_or_else(|| unknown(key))?;
        let k = (id.to_owned(), key.to_owned());
        // (shown under the row's help, as a lockedBy's why: its line breaks kept)
        let why = why.map(|w| crate::manifest::setting::para_text(w, crate::manifest::setting::HELP_MAX));
        match why {
            Some(w) if w.as_deref().is_none_or(str::is_empty) => {
                return Err(ApiError::argument(format!(
                    "{key}: a lock's reason is text of 1 to {} bytes, with no control character but line breaks",
                    crate::manifest::setting::HELP_MAX
                )));
            }
            Some(w) => {
                let w = w.unwrap_or_default();
                if self.locked_now.get(&k) != Some(&w) {
                    self.locked_now.insert(k, w);
                    self.menu_dirty = true;
                }
            }
            None => {
                if self.locked_now.remove(&k).is_some() {
                    self.menu_dirty = true;
                }
            }
        }
        Ok(())
    }

    /// Why a row is locked now (`None`: it is not).
    #[must_use]
    pub fn locked(&self, id: &str, key: &str) -> Option<&str> {
        self.locked_now.get(&(id.to_owned(), key.to_owned())).map(String::as_str)
    }

    /// A native setting published: an atomic copy kept current while its handle lives (`T` of its value).
    ///
    /// Script-owned settings are rejected because `fire_with` does not run publisher callbacks for them.
    pub fn published<T: Publish + Send + Sync + 'static>(
        &mut self,
        storage: &Storage,
        id: &str,
        key: &str,
    ) -> ApiResult<Arc<Published<T>>> {
        if self.native.get(id).is_some_and(|n| n.script) {
            return Err(ApiError::argument(format!("{id}:{key}: script mod settings cannot be published")));
        }
        let now = self.native_get_any(storage, id, key)?;
        let p = Arc::new(Published::<T>::default());
        p.store(T::of_value(&now));
        let weak = Arc::downgrade(&p);
        let entry = self.published.entry((id.to_owned(), key.to_owned())).or_default();
        entry.retain(|cb| cb(None));
        entry.push(Box::new(move |v| {
            let Some(q) = weak.upgrade() else {
                return false;
            };
            if let Some(value) = v {
                q.store(T::of_value(value));
            }
            true
        }));
        Ok(p)
    }

    /// The `"lockedBy"` of mod `id`'s setting `d` when it locks the row now: its other setting is on (a setting not
    /// known locks nothing).
    fn declared_lock<'d>(&self, storage: &Storage, id: &str, d: &'d SettingDecl) -> Option<&'d LockedBy> {
        let l = d.locked_by.as_ref()?;
        let (owner, key) = l.setting.split_once(':').unwrap_or((id, l.setting.as_str()));
        self.native_get_any(storage, owner, key).is_ok_and(|v| bool::of_value(&v)).then_some(l)
    }

    fn native_get_any(&self, storage: &Storage, id: &str, key: &str) -> ApiResult<SettingValue> {
        let (i, n) = self.native_spec(id, key).ok_or_else(|| unknown(key))?;
        let s = &n.specs[i];
        Ok(from_json(s, &self.run_value(storage, id, n.ver, s, Kept::of(n.decls[i].store))))
    }

    /// The native mod's settings that changed since its last frame (its `setting_changed` calls).
    pub fn take_native_changes(&mut self, id: &crate::call::ModId) -> Vec<String> {
        if self.native_changes.is_empty() {
            return Vec::new(); // (the frame's usual case: no lookup)
        }
        self.native_changes.remove(id.as_str()).unwrap_or_default()
    }

    /// The setting an old input movie names by its `HOS_OPT_*` number.
    #[must_use]
    pub fn by_legacy_id(&self, n: u16) -> Option<(&str, &str)> {
        self.native.iter().find_map(|(id, nat)| {
            nat.decls.iter().find(|d| d.legacy_id == Some(n)).map(|d| (id.as_str(), d.key.as_ref()))
        })
    }

    // ---- the phase ----

    /// At the settings point (after `update`, order 12): the menu's sets made, a save's values (each setting of scope
    /// `save` of a mod that runs took the slot's), the published values stored, and the events' payloads, each
    /// `(mod, event, payload)`: `settings.changed` of a mod's own setting, to it (natives' kept for their next frame),
    /// and `settings.readChanged` to each other mod whose `reads` lists it. `running`: the mods that run, with their
    /// manifests.
    pub fn fire(
        &mut self,
        main: &MainThread,
        storage: &mut Storage,
        running: &[(String, Arc<ModManifest>)],
    ) -> Vec<(String, &'static str, Value)> {
        self.fire_with(main, storage, || running.to_vec())
    }

    /// The Profile saved is Handheld (`handheld_profile`'s line, as the next start reads it).
    fn handheld_saved(&self) -> bool {
        self.options.line("handheld_profile").and_then(|t| leading_int(&t)).unwrap_or(0) != 0
    }

    /// The Aspect ratio and the Output resolution kept one picture (`services::output`): the player's change of one
    /// (`key`, from the menu, its Reset or the control bridge alike) moves the other, as the player's change too. The
    /// Aspect ratio moves the Output resolution to the same height at its shape (the game's 16:9, the monitor's, or
    /// another: 4:3 from 1920x1080 is 1440x1080; typed as Custom's where the list has no such size; the game's own
    /// 2048x1152 back by its own value; a shape with no size the game takes there sets the Aspect ratio back to the
    /// picture the Output resolution draws); an Output resolution chosen sets the Aspect ratio to the shape it draws (a
    /// shape of its own shows as itself: `options_value`). Not under the Handheld profile (saved), whose Output
    /// resolution is docked only and stays as it is (a shape past the monitor's saves as the monitor's: `fire_with`),
    /// nor under `HOS_ASPECT`, which chooses the picture itself, nor into a row the run sets or its mod locked.
    fn pair_follows(&mut self, storage: &mut Storage, id: &str, key: &str) {
        use crate::services::{devices, output};
        let line = |k: &str| self.options.line(k);
        if key != "ultrawide" {
            // (the player's own Output resolution: the way back no longer returns a size they moved from)
            devices::forget_move();
        }
        let handheld = line("handheld_profile").and_then(|t| leading_int(&t)).unwrap_or(0) != 0;
        if handheld || host_sys::paths::switch("HOS_ASPECT").is_some() {
            return;
        }
        let Some(size) = line("output_res").map(|t| output::line_size(&t)) else { return };
        let mut moved = None;
        let (other, value, said) = if key == "ultrawide" {
            let value = line("ultrawide").and_then(|t| leading_int(&t)).unwrap_or(1);
            if let Some(to) = devices::aspect_output(size, value) {
                let said = format!("the Output resolution {}x{} -> {}x{}", size.0, size.1, to.0, to.1);
                moved = Some((size, to));
                if to == output::GAME {
                    ("output_res", J::from(0), said)
                } else {
                    ("custom_output_size", J::String(format!("{}x{}", to.0, to.1)), said)
                }
            } else {
                // (no size of that shape the game takes from this one: the Aspect ratio back to the picture drawn,
                //  the pair as it was)
                let Some(back) = devices::aspect_kept(size, value) else { return };
                let said = format!("no size of that shape from {}x{}: the Aspect ratio back to {back}", size.0, size.1);
                ("ultrawide", J::from(back), said)
            }
        } else {
            // (a 16:9 size on a 16:9 monitor, or one not known, after a shape (`ultrawide=2` on): the line back to the
            // monitor's shape, the default the row shows, the same picture as the game's 16:9 there)
            let saved = line("ultrawide").and_then(|t| leading_int(&t)).unwrap_or(1);
            let Some(monitor) =
                devices::output_aspect(size).or((saved >= 2 && !output::own_shape(size)).then_some(true))
            else {
                return;
            };
            let said = format!(
                "the Aspect ratio -> {}, the picture {}x{} draws",
                if monitor { "the monitor's shape" } else { "the game's 16:9" },
                size.0,
                size.1
            );
            ("ultrawide", J::from(i64::from(monitor)), said)
        };
        // (Custom's text writes the Output resolution's line: a run's or a mod's lock on that row holds it too, as does
        // a row's declared "lockedBy")
        let held = |k: &str| {
            self.locked_now.contains_key(&(id.to_owned(), k.to_owned()))
                || self.native_spec(id, k).is_some_and(|(i, n)| self.declared_lock(storage, id, &n.decls[i]).is_some())
        };
        if held(other) || (other == "custom_output_size" && held("output_res")) {
            return;
        }
        let Some((i, n)) = self.native_spec(id, other) else { return };
        let (s, ver, kept) = (n.specs[i].clone(), n.ver, Kept::of(n.decls[i].store));
        match self.put_sampled(storage, id, ver, &s, kept, Some(&value), true, None) {
            Ok(true) => {
                self.queue(id, other, Source::Player);
                host_sys::log::info(&format!("menu: the {key} change moves the pair to one picture: {said}"));
                // (kept only once applied: a held row or a refused change moved nothing to come back from)
                if let Some((from, to)) = moved {
                    devices::keep_move(from, to);
                }
            }
            Ok(false) => {}
            Err(e) => host_sys::log::warn(&format!("menu: {other} could not follow {key}: {}", e.message)),
        }
    }

    fn apply_set_edit(
        &mut self,
        storage: &mut Storage,
        id: &str,
        key: &str,
        v: Option<&SettingValue>,
        sampled: Option<&host_sys::settings_link::LsCapabilities>,
    ) {
        let Some((i, n)) = self.native_spec(id, key) else { return };
        // (a locked row shows but takes no change: an edit made before it locked comes to nothing; its mod's lock
        // or its "lockedBy")
        if self.locked_now.contains_key(&(id.to_owned(), key.to_owned()))
            || self.declared_lock(storage, id, &n.decls[i]).is_some()
        {
            return;
        }
        // (the Handheld profile (saved) draws the game's 16:9 or the monitor's shape: a shape past the monitor's
        // (from the docked list while a change to Handheld waits for the restart, or the control bridge's) is the
        // monitor's shape before it is compared or written, the one already shown too; a value past the list is
        // left for the codec to refuse)
        let clamped = SettingValue::Int(1);
        let v = match v {
            Some(&SettingValue::Int(shape))
                if id == "system/graphics"
                    && key == "ultrawide"
                    && self.handheld_saved()
                    && (2..=aspect_last(sampled)).contains(&shape) =>
            {
                Some(&clamped)
            }
            v => v,
        };
        let (s, ver, kept) = (n.specs[i].clone(), n.ver, Kept::of(n.decls[i].store));
        // (a preset: its mod's settings, Custom's values remembered or put back first and its rows filled in after)
        let preset = Self::is_preset(&n.specs, key).then(|| n.specs.clone());
        let edit = v.map(to_json);
        let (chosen, back) = match &preset {
            Some(specs) => match self.before_preset(storage, id, ver, specs, &s, edit.as_ref()) {
                Ok(before) => before,
                Err(e) => {
                    host_sys::log::warn(&format!("mods: {id}: the menu's value of {key} was not kept: {}", e.message));
                    // (the row shows the option still chosen again)
                    self.menu_dirty = true;
                    return;
                }
            },
            None => (None, Vec::new()),
        };
        let put = self.put_sampled(storage, id, ver, &s, kept, edit.as_ref(), true, sampled);
        match (&put, &preset, chosen) {
            (Ok(_), Some(specs), Some(chosen)) => {
                self.fill_in_preset(storage, id, ver, specs, &s, &chosen, back);
            }
            (Err(_), ..) => self.undo_custom(storage, id, ver, back),
            _ => {}
        }
        match put {
            // (a button has no value to change: each press is told to its mod)
            Ok(changed) if changed || matches!(s.kind, SettingType::Button) => {
                self.queue(id, key, Source::Player);
                self.menu_dirty = true;
                if changed && matches!(key, "ultrawide" | "output_res" | "custom_output_size") {
                    self.pair_follows(storage, id, key);
                }
            }
            Ok(_) => {}
            Err(e) => {
                host_sys::log::warn(&format!("mods: {id}: the menu's value of {key} was not kept: {}", e.message))
            }
        }
    }

    fn apply_legacy_upscaler_edit(&mut self, storage: &mut Storage, id: &str, key: &str, legacy_id: i64) {
        let Some((i, n)) = self.native_spec(id, key) else { return };
        if self.locked_now.contains_key(&(id.to_owned(), key.to_owned()))
            || self.declared_lock(storage, id, &n.decls[i]).is_some()
        {
            return;
        }
        let (engine, is_aa) = host_sys::upscaler_legacy_codec::decode_legacy_upscaler(legacy_id);
        let val = SettingValue::Int(i64::from(engine as u8));
        self.apply_set_edit(storage, id, key, Some(&val), None);
        let max_t = i64::from(host_sys::scale_twelfth::MAX_TWELFTH);
        let default_t = i64::from(host_sys::scale_twelfth::DEFAULT_FIXED_TWELFTH);
        let target_t = if is_aa {
            Some(max_t)
        } else if host_sys::upscaler_spec::spec_of(engine).native_aa_label.is_some()
            && self.resolution_twelfth(id, "resolution") == Some(max_t)
        {
            Some(default_t)
        } else {
            None
        };
        if let Some(twelfth) = target_t
            && let Some((ri, rn)) = self.native_spec(id, "resolution")
            && let Some(idx) = twelfth.checked_sub(rn.decls[ri].native.first)
        {
            let res_val = SettingValue::Int(idx);
            self.apply_set_edit(storage, id, "resolution", Some(&res_val), None);
        }
    }

    /// [`Settings::fire`], `running` asked for only when there is something to tell (a save's change, a change
    /// queued): a frame with nothing to tell makes no list.
    pub fn fire_with(
        &mut self,
        _main: &MainThread,
        storage: &mut Storage,
        running: impl FnOnce() -> Vec<(String, Arc<ModManifest>)>,
    ) -> Vec<(String, &'static str, Value)> {
        let edits =
            std::mem::take(&mut *self.menu.shared.edits.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        for edit in edits {
            match edit {
                MenuEdit::Set(id, key, v, sampled) => {
                    self.apply_set_edit(storage, &id, &key, v.as_ref(), sampled.as_deref());
                }
                MenuEdit::LegacyUpscaler { mod_id, key, legacy_id } => {
                    self.apply_legacy_upscaler_edit(storage, &mod_id, &key, legacy_id);
                }
            }
        }
        let mut upscaler_changed = Vec::new();
        for idx in 0..self.legacy_upscaler.len() {
            let (id, key, was) = &self.legacy_upscaler[idx];
            let now = self.encoded_legacy_upscaler(id, key);
            if now != *was {
                upscaler_changed.push((id.clone(), key.clone()));
                self.legacy_upscaler[idx].2 = now;
            }
        }
        for (id, key) in upscaler_changed {
            if !self.changes.iter().any(|(ci, ck, _)| ci == &id && ck == &key) {
                self.queue(&id, &key, Source::Player);
            }
        }
        let serial = storage.save_serial();
        // (the running mods' list made only when there is something to tell: a frame with no change makes nothing)
        let running = if serial != self.save_seen || !self.changes.is_empty() { running() } else { Vec::new() };
        let running = running.as_slice();
        if serial != self.save_seen {
            self.save_seen = serial;
            for (id, m) in running {
                for s in m.settings.iter().filter(|s| s.scope == SettingScope::Save) {
                    self.queue(id, &s.id, Source::Save);
                }
            }
            let natives: Vec<(String, String)> = self
                .native
                .iter()
                .filter(|(_, n)| !n.script)
                .flat_map(|(id, n)| {
                    n.decls.iter().filter(|d| d.store == Store::Save).map(move |d| (id.clone(), d.key.to_string()))
                })
                .collect();
            for (id, key) in natives {
                self.queue(&id, &key, Source::Save);
            }
        }
        // (at most CHANGES told a frame, oldest first: the rest wait for the next frames, never dropped)
        let rest = self.changes.split_off(self.changes.len().min(CHANGES));
        let now = std::mem::replace(&mut self.changes, rest);
        let mut out = Vec::new();
        for (id, key, by) in now {
            // (the mods whose "reads" list it are told by settings.readChanged, with its value now: null while its mod
            // does not run, as settings.get("<mod>:<id>") reads it)
            let read = format!("{id}:{key}");
            let mut readers = running.iter().filter(|(r, m)| *r != id && m.reads.contains(&read)).peekable();
            if readers.peek().is_some() {
                let owner = running.iter().find(|(r, _)| *r == id).map(|(_, m)| m.as_ref());
                // (a native mod's, from its registration, running or not listed)
                let native = || {
                    let (i, n) = self.native_spec(&id, &key).filter(|(_, n)| !n.script)?;
                    let s = &n.specs[i];
                    Some(setting::json_of(s, &self.mod_api_value(storage, &id, n.ver, s, Kept::of(n.decls[i].store))))
                };
                let value = self
                    .other_value(storage, &id, owner, &key)
                    .or_else(native)
                    .and_then(|text| Json::parse(&text).ok())
                    .map_or(Value::Null, Value::Json);
                for (r, _) in readers {
                    out.push((
                        r.clone(),
                        "settings.readChanged",
                        Value::Record(vec![
                            ("mod".into(), Value::String(id.clone())),
                            ("id".into(), Value::String(key.clone())),
                            ("value".into(), value.clone()),
                        ]),
                    ));
                }
            }
            if self.native.get(&id).is_some_and(|n| n.script) {
                // (a script mod's row: the menu shows its new value; the mod hears it by settings.changed, below)
                self.menu_dirty = true;
            } else if let Ok(v) = self.native_get_any(storage, &id, &key) {
                let pub_key = (id.clone(), key.clone());
                if let Some(ps) = self.published.get_mut(&pub_key) {
                    ps.retain(|p| p(Some(&v)));
                    if ps.is_empty() {
                        self.published.remove(&pub_key);
                    }
                }
                self.native_changes.entry(id).or_default().push(key);
                self.menu_dirty = true;
                continue;
            }
            if running.iter().any(|(r, m)| *r == id && m.setting(&key).is_some()) {
                out.push((
                    id,
                    "settings.changed",
                    Value::Record(vec![
                        ("id".into(), Value::String(key)),
                        ("by".into(), Value::String(by.name().into())),
                    ]),
                ));
            }
        }
        if std::mem::take(&mut self.menu_dirty) {
            self.publish_menu(storage);
        }
        out
    }

    /// The game's settings' rows published for the menu.
    pub fn publish_menu(&self, storage: &Storage) {
        let mut rows = Vec::new();
        // (each row's shownIf as `<mod>:<key>`, for hide_rows_behind_hidden)
        let mut shown_if = Vec::new();
        for (id, n) in self.native.iter().filter(|(id, _)| !self.hidden.contains(*id)) {
            // (a script mod's settings with a place: a native mod's every one)
            // (a hidden setting has no row: kept and set for a run alone)
            for (d, s) in
                n.decls.iter().zip(&n.specs).filter(|(d, s)| !d.native.hidden && (!n.script || s.place.is_some()))
            {
                let mut v = self.run_value(storage, id, n.ver, s, Kept::of(d.store));
                // (locked by another setting: the reason, and the value it shows meanwhile; its own is kept)
                let declared = self.declared_lock(storage, id, d);
                if let Some(shown) = declared.and_then(|l| l.value.clone()) {
                    v = shown;
                }
                // (`key`: the mod's own setting; `system/<mod>:key`: another system mod's; shown while it is on, or
                // while its value is one of `shownIn`'s)
                let shown = d.shown_if.as_deref().is_none_or(|other| {
                    let (owner, key) = other.split_once(':').unwrap_or((id.as_str(), other));
                    self.native_get_any(storage, owner, key)
                        .map(|v| match d.native.shown_in.as_slice() {
                            [] => bool::of_value(&v),
                            values => values.contains(&i64::of_value(&v)),
                        })
                        .unwrap_or(true)
                });
                // (hints its mod set now, in place of the declaration's)
                let kind = match (&d.kind, self.hints_now.get(&(id.clone(), d.key.to_string()))) {
                    (SettingKind::Choice { choices, .. }, Some(h)) => {
                        SettingKind::Choice { choices: choices.clone(), hints: h.clone() }
                    }
                    (k, _) => k.clone(),
                };
                shown_if.push(
                    d.shown_if
                        .as_deref()
                        .map(|other| if other.contains(':') { other.to_owned() } else { format!("{id}:{other}") }),
                );
                rows.push(MenuRow {
                    mod_id: id.clone(),
                    key: d.key.to_string(),
                    label: d.label.to_string(),
                    help: d.help.to_string(),
                    kind,
                    section: d.section.clone(),
                    restart: d.restart,
                    preset_exempt: d.preset_exempt,
                    value: from_json(s, &v),
                    text: row_text(d, s, &v),
                    format: d.format.clone(),
                    default: self
                        .options
                        .pack()
                        .and_then(|p| p.preset(id, s))
                        .map_or_else(|| d.default.clone(), |v| from_json(s, &v)),
                    shown,
                    locked: self
                        .locked_now
                        .get(&(id.clone(), d.key.to_string()))
                        .cloned()
                        .or_else(|| declared.map(|l| l.why.clone()))
                        .unwrap_or_default(),
                    preset_changed: self.preset_changed(storage, id, n.ver, &n.specs, s),
                    native: d.native.clone(),
                });
            }
        }
        hide_rows_behind_hidden(&mut rows, &shown_if);
        *self.menu.shared.rows.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(rows);
    }
}

/// A value as a row shows it: a toggle On or Off, a choice its label, a number with its unit.
#[must_use]
pub fn value_text(s: &SettingSpec, v: &J) -> String {
    match &s.kind {
        SettingType::Toggle | SettingType::Binding { .. } => {
            if v.as_bool() == Some(true) { "On" } else { "Off" }.into()
        }
        SettingType::Choice { options } => options.get(v.as_f64().unwrap_or(0.0) as usize).cloned().unwrap_or_default(),
        SettingType::Slider { unit, .. } | SettingType::Number { unit, .. } => {
            let n = v.as_f64().unwrap_or(0.0);
            let number =
                s.display_scale.and_then(|k| setting::scaled_text(n, k)).unwrap_or_else(|| json::printf_g(n, 6));
            format!("{number}{}", unit.as_deref().unwrap_or(""))
        }
        SettingType::Text { secret: true, .. } => "•".repeat(v.as_str().map_or(0, |t| t.chars().count())),
        SettingType::Text { .. } | SettingType::Color => v.as_str().unwrap_or("").to_owned(),
        SettingType::Keybind => {
            let k = v.get("key").and_then(J::as_str);
            let p = v.get("pad").and_then(J::as_str);
            match (k, p) {
                (None, None) => "None".into(),
                (Some(k), None) => k.into(),
                (None, Some(p)) => p.into(),
                (Some(k), Some(p)) => format!("{k} / {p}"),
            }
        }
        SettingType::Button => String::new(),
    }
}

fn unknown(key: &str) -> ApiError {
    let k: String = key.chars().take(64).collect();
    ApiError::new(ErrorClass::UnknownName, format!("its manifest (mod.toml) declares no setting \"{k}\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{Disk, MemDisk};
    use crate::manifest::{Reader, parse};
    use crate::settings::options::MemOptions;
    use crate::storage::StorageConfig;

    fn storage() -> Storage {
        Storage::new(StorageConfig {
            disk: Arc::new(MemDisk::new()) as Arc<dyn Disk>,
            root: "/u/modstore".into(),
            save_root: None,
            save_profile: None,
            mods_list: None,
            save_user: Box::new(|| None),
        })
    }

    fn man() -> Arc<ModManifest> {
        Arc::new(
            parse(
                b"{\"id\":\"system/x\",\"name\":\"X\",\"version\":\"1.0.0\",\"permissions\":[\"audio\"],\"settings\":[\
                  {\"id\":\"speed\",\"type\":\"slider\",\"label\":\"Speed\",\"min\":0,\"max\":10,\"default\":5},\
                  {\"id\":\"on\",\"type\":\"toggle\",\"label\":\"On\"}]}",
                Reader::System,
            )
            .unwrap(),
        )
    }

    /// A keybind's line and its value, both ways: Num+'s name ends in the `+` its chord follows.
    #[test]
    fn a_keybinds_line_is_its_value_num_plus_too() {
        let s = debug_key();
        for (line, key, pad) in
            [("Num+", Some("Num+"), None), ("Num++l", Some("Num+"), Some("l")), ("F6+l+r", Some("F6"), Some("l+r"))]
        {
            let v = line_value(&s, line).unwrap_or_else(|| panic!("{line:?}"));
            assert_eq!(v, setting::keybind(key, pad), "{line:?}");
            assert_eq!(options_text(&s, &v), line);
        }
    }

    #[test]
    fn a_read_setting_is_told_by_read_changed_not_changed() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let owner = Arc::new(
            parse(
                br#"{"id":"mooki/a","name":"A","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","settings":[
                  {"id":"speed","type":"slider","label":"Speed","min":0,"max":10,"default":5}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        let reader = Arc::new(
            parse(
                br#"{"id":"mooki/b","name":"B","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js",
                  "permissions":["settings.read"],"reads":["mooki/a:speed"]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/a", &owner);
        s.set(&main, &mut st, "mooki/a", &owner, "speed", &J::from(7)).unwrap();
        let running = [("mooki/a".to_owned(), Arc::clone(&owner)), ("mooki/b".to_owned(), Arc::clone(&reader))];
        let told = s.fire(&main, &mut st, &running);
        assert_eq!(told.len(), 2, "{told:?}");
        let to = |m: &str| told.iter().filter(|(r, _, _)| r == m).collect::<Vec<_>>();
        let (_, ev, p) = to("mooki/a")[0];
        assert_eq!((*ev, p.field("id")), ("settings.changed", Some(&Value::String("speed".into()))));
        let b = to("mooki/b");
        assert_eq!(b.len(), 1, "the reader's changed is not told: {told:?}");
        let (_, ev, p) = b[0];
        assert_eq!(*ev, "settings.readChanged");
        assert_eq!(p.field("mod"), Some(&Value::String("mooki/a".into())));
        assert_eq!(p.field("id"), Some(&Value::String("speed".into())));
        assert_eq!(p.field("value"), Some(&Value::Json(Json::parse("7").unwrap())));
    }

    #[test]
    fn a_frame_with_nothing_to_tell_asks_for_no_list_of_the_running_mods() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let m = man();
        s.attach(&main, &mut st, "system/x", &m);
        let _ = s.fire(&main, &mut st, &[("system/x".into(), Arc::clone(&m))]);
        let asked = std::cell::Cell::new(false);
        let told = s.fire_with(&main, &mut st, || {
            asked.set(true);
            Vec::new()
        });
        assert!(told.is_empty());
        assert!(!asked.get(), "nothing changed: the list is not made");
        s.set(&main, &mut st, "system/x", &m, "speed", &J::from(7)).unwrap();
        let told = s.fire_with(&main, &mut st, || {
            asked.set(true);
            vec![("system/x".into(), Arc::clone(&m))]
        });
        assert!(asked.get(), "a change: the list is made");
        assert_eq!(told.len(), 1);
    }

    #[test]
    fn more_changes_than_a_frame_tells_wait_for_the_next_frames() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let n = CHANGES + 44;
        let decls: Vec<String> = (0..n).map(|i| format!(r#"{{"id":"s{i}","type":"toggle","label":"S{i}"}}"#)).collect();
        let text = format!(
            r#"{{"id":"mooki/a","name":"A","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","settings":[{}]}}"#,
            decls.join(",")
        );
        let m = Arc::new(parse(text.as_bytes(), Reader::Player).unwrap());
        s.attach(&main, &mut st, "mooki/a", &m);
        for i in 0..n {
            s.set(&main, &mut st, "mooki/a", &m, &format!("s{i}"), &J::from(true)).unwrap();
        }
        let running = [("mooki/a".to_owned(), Arc::clone(&m))];
        let ids = |told: &[(String, &'static str, Value)]| -> Vec<String> {
            told.iter()
                .filter_map(|(_, _, p)| match p.field("id") {
                    Some(Value::String(id)) => Some(id.clone()),
                    _ => None,
                })
                .collect()
        };
        let first = ids(&s.fire(&main, &mut st, &running));
        assert_eq!(first.len(), CHANGES, "a frame tells at most CHANGES");
        let second = ids(&s.fire(&main, &mut st, &running));
        assert_eq!(second.len(), 44, "the rest told the next frame, none dropped");
        let all: BTreeSet<String> = first.into_iter().chain(second).collect();
        assert_eq!(all.len(), n, "each setting told once");
        assert!(s.fire(&main, &mut st, &running).is_empty(), "then nothing waits");
    }

    #[test]
    fn script_settings_are_checked_kept_and_told_once() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[("x_on", "1")])), Box::new(|_, _| None));
        let m = man();
        s.attach(&main, &mut st, "system/x", &m);
        assert_eq!(s.get(&main, &st, "system/x", &m, "on").unwrap(), "false", "an old options line is not read");
        assert_eq!(s.get(&main, &st, "system/x", &m, "speed").unwrap(), "5");
        assert_eq!(
            s.set(&main, &mut st, "system/x", &m, "speed", &J::from(11)).unwrap_err().class,
            ErrorClass::Argument
        );
        s.set(&main, &mut st, "system/x", &m, "speed", &J::from(7)).unwrap();
        s.set(&main, &mut st, "system/x", &m, "speed", &J::from(8)).unwrap();
        assert_eq!(s.get(&main, &st, "system/x", &m, "nope").unwrap_err().class, ErrorClass::UnknownName);
        let fired = s.fire(&main, &mut st, &[("system/x".into(), Arc::clone(&m))]);
        assert_eq!(fired.len(), 1, "once a frame");
        let rows = s.rows("system/x", &m, true, false, &st);
        assert_eq!(rows.len(), 3, "and the Sound volume row");
        assert_eq!(rows[0].value, "8");
        assert!(s.player_set(&mut st, "system/x", &m, SOUND_VOLUME, Some("50"), true));
        assert!((s.sound_volume(&st, "system/x", m.version) - 0.25).abs() < 1e-9);
        assert!(s.fire(&main, &mut st, &[("system/x".into(), m)]).is_empty(), "the host's rows tell nothing");
    }

    /// A view of a setting is a second row of it elsewhere in the menu: the mod's own page has the setting alone.
    #[test]
    fn a_mods_page_lists_neither_a_hidden_setting_nor_a_view_of_another() {
        host_sys::fake::reset();
        let st = storage();
        let s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let toggle = |id: &str, more: &str| {
            format!(r#"{{"id":"{id}","type":"toggle","label":"{id}","default":true,"store":"run"{more}}}"#)
        };
        let settings =
            [toggle("on", ""), toggle("on_now", r#","codec":"view""#), toggle("flag", r#","hidden":true"#)].join(",");
        let m = parse(
            format!(r#"{{"id":"system/x","name":"X","version":"1.0.0","settings":[{settings}]}}"#).as_bytes(),
            Reader::System,
        )
        .unwrap();
        let ids: Vec<String> = s.rows("system/x", &m, true, false, &st).into_iter().map(|r| r.spec.id).collect();
        assert_eq!(ids, ["on"]);
    }

    /// The "Open debug page" key is read from the renderer's key queue, which the wheel never reaches: a wheel's notch
    /// is refused there, as a key a mod's own keybind may take.
    #[test]
    fn the_debug_pages_key_is_never_the_wheel() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"some/x","name":"X","version":"1.0.0","permissions":["ui.settings"],"settings":[
                    {"id":"step","type":"keybind","label":"Step"}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "some/x", &m);
        let wheel = Some(r#"{"key":"WheelUp","pad":null}"#);
        assert!(!s.player_set(&mut st, "some/x", &m, DEBUG_KEY, wheel, true), "the debug page's: no wheel");
        assert!(s.player_set(&mut st, "some/x", &m, DEBUG_KEY, Some(r#"{"key":"F9","pad":null}"#), true));
        assert!(s.player_set(&mut st, "some/x", &m, "step", wheel, true), "a mod's own keybind: the wheel too");
    }

    #[test]
    fn a_pack_menu_reset_removes_the_override_and_follows_the_release_again() {
        use crate::settings::pack::PackSettings;
        struct Options(PackSettings);
        impl OptionsFile for Options {
            fn pack(&self) -> Option<&PackSettings> {
                Some(&self.0)
            }
            fn line(&self, _: &str) -> Option<String> {
                panic!("no profile read")
            }
            fn set_line(&self, _: &str, _: &str) {
                panic!("no profile write")
            }
        }
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let dir = std::env::temp_dir().join(format!("ls-pack-menu-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("release")).unwrap();
        std::fs::write(dir.join("release/settings.toml"), "[\"me/compass\"]\nshow=true\n").unwrap();
        let opts = Arc::new(Options(PackSettings::open(&dir)));
        let mut st = storage();
        let mut settings = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = parse(
            br#"{"id":"me/compass","name":"Compass","version":"1.0.0","settings":[
              {"id":"show","type":"toggle","label":"Show","store":"options","place":{"tab":"gameplay","order":5}},
              {"id":"extra","type":"toggle","label":"Extra","store":"options","place":{"tab":"gameplay","order":6}}]}"#,
            Reader::Player,
        )
        .unwrap();
        settings.attach(&main, &mut st, "me/compass", &m);
        settings.publish_menu(&st);
        let menu = settings.menu();
        menu.set("me/compass", "extra", SettingValue::Bool(true));
        settings.fire(&main, &mut st, &[]);
        menu.set("me/compass", "extra", SettingValue::Bool(false));
        settings.fire(&main, &mut st, &[]);
        assert!(
            opts.0
                .flush(|_, text| {
                    assert!(text.contains("extra"), "choosing the default explicitly must keep the override");
                    Ok(())
                })
                .unwrap()
        );
        menu.reset("me/compass", "extra");
        settings.fire(&main, &mut st, &[]);
        let reset = menu.rows()[0].default.clone();
        assert_eq!(reset, SettingValue::Bool(true));
        menu.set("me/compass", "show", SettingValue::Bool(false));
        settings.fire(&main, &mut st, &[]);
        assert_eq!(menu.rows()[0].value, SettingValue::Bool(false));
        menu.set("me/compass", "show", reset);
        settings.fire(&main, &mut st, &[]);
        assert!(
            opts.0
                .flush(|_, text| {
                    assert!(text.contains("show"), "explicitly selecting the preset value is still an override");
                    Ok(())
                })
                .unwrap()
        );
        menu.reset("me/compass", "show");
        settings.fire(&main, &mut st, &[]);
        assert_eq!(menu.rows()[0].value, SettingValue::Bool(true));
        assert!(opts.0.flush(|_, _| Err(std::io::Error::other("try again"))).is_err());
        assert!(
            opts.0
                .flush(|_, text| {
                    assert!(!text.contains("show"));
                    assert!(!text.contains("extra"));
                    Ok(())
                })
                .unwrap()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A saved Aspect ratio past the monitor's shape (`ultrawide=2` and on: a shape chosen, or one of the list #2822
    /// offered, which the host and the widescreen mod read as `!= 0`) reads as the monitor's shape, the picture it
    /// drew, unless the Output resolution is of a shape of its own: then that shape, the picture drawn.
    #[test]
    fn a_saved_aspect_ratio_past_the_monitors_shape_reads_as_the_monitors_shape() {
        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man =
            crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
        let spec = man.settings.iter().find(|s| s.id == "ultrawide").expect("the Aspect ratio");
        for (line, value) in [("0", 0), ("1", 1), ("2", 1), ("4", 1), ("9", 1)] {
            let opts = MemOptions::with(&[("ultrawide", line)]);
            assert_eq!(options_value(&opts, spec), Some(J::from(value)), "ultrawide={line}");
        }
        // (kept as the host's number in the settings file, as before, not by its two names)
        assert_eq!(crate::settings::decl::decl_of(spec).choice_names(), None);

        // (the shapes past the two, from the capabilities (the run's Output not made, as here): an Output resolution
        // of one shows it whatever the line says, 2 on; a 16:9 one or the monitor's shape the line's)
        let mut caps = host_sys::settings_link::LsCapabilities::default();
        for (field, name) in caps.aspects.iter_mut().zip(["21:9", "4:3", "16:10"]) {
            field[..name.len()].copy_from_slice(name.as_bytes());
        }
        (caps.n_aspects, caps.aspect_monitors) = (3, 1);
        host_sys::settings_link::fake_set(Some(caps.clone()), None);
        for (size, line, value) in [
            ("1440x1080", "0", 2),
            ("1024x768", "1", 2),
            ("1728x1080", "9", 3),
            ("2560x1080", "0", 0),
            ("2560x1080", "3", 1),
            ("1920x1080", "2", 1),
        ] {
            let opts = MemOptions::with(&[("ultrawide", line), ("output_res", size)]);
            assert_eq!(options_value(&opts, spec), Some(J::from(value)), "{size}, ultrawide={line}");
        }
        // (written as it is, up to the last shape the capabilities list)
        for (v, ok) in [(0, true), (1, true), (2, true), (3, true), (4, false), (-1, false)] {
            assert_eq!(options_lines(spec, &J::from(v), Some(&caps)).is_ok(), ok, "{v}");
        }
        assert_eq!(
            options_lines(spec, &J::from(3), Some(&caps)).ok(),
            Some(vec![("ultrawide".to_owned(), "3".to_owned())])
        );
        host_sys::settings_link::fake_set(None, None);
    }

    /// The Aspect ratio and the Output resolution move each other through the menu (`pair_follows`), at a 16:9
    /// monitor: a shape moves the size to it at the same height and the way back returns it; the monitor's shape picked
    /// while the line already says so, at a 4:3 size the row shows as 4:3, still moves (the change is the shown
    /// value's); and a 16:9 size typed after a shape puts the line back to the monitor's shape.
    #[test]
    fn the_aspect_ratio_and_the_output_resolution_move_each_other_from_the_menu() {
        use crate::services::{devices, output};
        host_sys::fake::reset();
        let screen = (1920, 1080);
        let modes = vec![screen, (1440, 1080), (2560, 1080), (1920, 1200), (1280, 1024)];
        let o = output::Output::new(
            output::Start { ultrawide: true, ..output::Start::default() },
            output::Screens { modes, window: Some(screen), main: Some(screen) },
        );
        let four_three = 2 + i64::try_from(o.aspect_shapes().iter().position(|s| s == "4:3").expect("4:3")).unwrap();
        // (the capabilities the host hands the game from it: the row's values to check a write against)
        let mut caps = host_sys::settings_link::LsCapabilities::default();
        o.capabilities(&mut caps);
        host_sys::settings_link::fake_set(Some(caps), None);
        devices::set_output_for_tests(Some(o));
        devices::forget_move();

        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man =
            crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
        let decls: Vec<SettingDecl> = man.settings.iter().map(crate::settings::decl::decl_of).collect();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[("output_res", "1920x1080"), ("ultrawide", "1")]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/graphics", Version::new(1, 0, 0), &decls);
        s.fire(&main, &mut st, &[]);
        let mut pick = |key: &str, v: SettingValue| {
            s.menu().set("system/graphics", key, v);
            s.fire(&main, &mut st, &[]);
            (opts.line("output_res").unwrap_or_default(), opts.line("ultrawide").unwrap_or_default())
        };

        // (4:3 from 1920x1080: 1440x1080, and back with the monitor's shape)
        assert_eq!(pick("ultrawide", SettingValue::Int(four_three)), ("1440x1080".into(), four_three.to_string()));
        assert_eq!(pick("ultrawide", SettingValue::Int(1)), ("1920x1080".into(), "1".into()));
        // (the way back is the size the move came from, kept by the move: 1600x896, not 1592x896, the 16:9 size at
        // 1192x896's height)
        opts.set_line("output_res", "1600x896");
        assert_eq!(pick("ultrawide", SettingValue::Int(four_three)), ("1192x896".into(), four_three.to_string()));
        assert_eq!(pick("ultrawide", SettingValue::Int(1)), ("1600x896".into(), "1".into()));
        // (a 4:3 size with the line at 1: the row shows 4:3, so the monitor's shape picked is a change, and moves it)
        opts.set_line("output_res", "1440x1080");
        devices::forget_move();
        assert_eq!(pick("ultrawide", SettingValue::Int(1)), ("1920x1080".into(), "1".into()));
        // (a shape, then a 16:9 size typed: the line back to the monitor's shape, the row's default here)
        assert_eq!(pick("ultrawide", SettingValue::Int(four_three)).1, four_three.to_string());
        assert_eq!(
            pick("custom_output_size", SettingValue::Text("2560x1440".into())),
            ("2560x1440".into(), "1".into())
        );
        devices::set_output_for_tests(None);
        host_sys::settings_link::fake_set(None, None);
    }

    /// Under the Handheld profile the Aspect ratio is the game's 16:9 or the monitor's shape, drawn at the handheld
    /// size whatever the Output resolution (docked only): a saved shape (`ultrawide=2` on, which the host reads as
    /// `!= 0`) and an Output resolution of a shape of its own show the line, 1 at most; a value past the two is
    /// refused; and a choice leaves the saved Output resolution as it is.
    #[test]
    fn under_the_handheld_profile_the_aspect_ratio_is_two_pictures_and_leaves_the_output_resolution() {
        use crate::services::{devices, output};
        host_sys::fake::reset();
        let screen = (3440, 1440);
        let modes = vec![screen, (1440, 1080), (2560, 1080), (1920, 1080), (5120, 1440)];
        let o = output::Output::new(
            output::Start { handheld: true, ultrawide: true, size: (1440, 1080), ..output::Start::default() },
            output::Screens { modes, window: Some(screen), main: Some(screen) },
        );
        let mut caps = host_sys::settings_link::LsCapabilities::default();
        o.capabilities(&mut caps);
        host_sys::settings_link::fake_set(Some(caps.clone()), None);
        devices::set_output_for_tests(Some(o));
        devices::forget_move();

        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man =
            crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
        let spec = man.settings.iter().find(|s| s.id == "ultrawide").expect("the Aspect ratio");
        for (size, line, value) in [
            ("1440x1080", "0", 0),
            ("1440x1080", "1", 1),
            ("1440x1080", "3", 1),
            ("5120x1440", "2", 1),
            ("1920x1080", "4", 1),
            ("2560x1080", "0", 0),
        ] {
            let opts = MemOptions::with(&[("ultrawide", line), ("output_res", size), ("handheld_profile", "1")]);
            assert_eq!(options_value(&opts, spec), Some(J::from(value)), "{size}, ultrawide={line}");
        }
        for (v, ok) in [(0, true), (1, true), (2, false)] {
            assert_eq!(options_lines(spec, &J::from(v), Some(&caps)).is_ok(), ok, "{v}");
        }

        let decls: Vec<SettingDecl> = man.settings.iter().map(crate::settings::decl::decl_of).collect();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts =
            Arc::new(MemOptions::with(&[("output_res", "1440x1080"), ("ultrawide", "0"), ("handheld_profile", "1")]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/graphics", Version::new(1, 0, 0), &decls);
        s.fire(&main, &mut st, &[]);
        let mut pick = |v: i64| {
            s.menu().set("system/graphics", "ultrawide", SettingValue::Int(v));
            s.fire(&main, &mut st, &[]);
            (opts.line("output_res").unwrap_or_default(), opts.line("ultrawide").unwrap_or_default())
        };
        assert_eq!(pick(1), ("1440x1080".into(), "1".into()), "the monitor's shape: the docked size stays");
        assert_eq!(pick(0), ("1440x1080".into(), "0".into()), "the game's 16:9: the docked size stays");
        devices::set_output_for_tests(None);
        host_sys::settings_link::fake_set(None, None);
    }

    /// A docked run with the Profile changed to Handheld, waiting for its restart, still lists the docked shapes: one
    /// picked saves as the monitor's shape, the picture the Handheld profile draws, and the docked Output resolution
    /// stays as it is (no `ultrawide=3` left for the next docked run to widen 1920x1080 by), the shape already shown
    /// too.
    #[test]
    fn a_shape_picked_while_the_handheld_profile_waits_for_the_restart_saves_as_the_monitors_shape() {
        use crate::services::{devices, output};
        host_sys::fake::reset();
        let screen = (3440, 1440);
        let modes = vec![screen, (1440, 1080), (2560, 1080), (1920, 1080), (5120, 1440)];
        let o = output::Output::new(
            output::Start { ultrawide: true, size: (1920, 1080), ..output::Start::default() },
            output::Screens { modes, window: Some(screen), main: Some(screen) },
        );
        let four_three = 2 + i64::try_from(o.aspect_shapes().iter().position(|s| s == "4:3").expect("4:3")).unwrap();
        let mut caps = host_sys::settings_link::LsCapabilities::default();
        o.capabilities(&mut caps);
        host_sys::settings_link::fake_set(Some(caps), None);
        devices::set_output_for_tests(Some(o));
        devices::forget_move();

        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man =
            crate::manifest::parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
        let decls: Vec<SettingDecl> = man.settings.iter().map(crate::settings::decl::decl_of).collect();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts =
            Arc::new(MemOptions::with(&[("output_res", "1920x1080"), ("ultrawide", "1"), ("handheld_profile", "1")]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/graphics", Version::new(1, 0, 0), &decls);
        s.fire(&main, &mut st, &[]);
        let mut pick = |v: i64| {
            s.menu().set("system/graphics", "ultrawide", SettingValue::Int(v));
            s.fire(&main, &mut st, &[]);
            (opts.line("output_res").unwrap_or_default(), opts.line("ultrawide").unwrap_or_default())
        };
        assert_eq!(pick(3), ("1920x1080".into(), "1".into()), "a shape: the monitor's, the docked size stays");
        assert_eq!(pick(0), ("1920x1080".into(), "0".into()), "the game's 16:9: the docked size stays");
        assert_eq!(pick(999), ("1920x1080".into(), "0".into()), "a value past the list: refused, nothing changes");
        // (1440x1080 shows its own 4:3: picking the 4:3 already shown saves the monitor's shape too)
        opts.set_line("output_res", "1440x1080");
        opts.set_line("ultrawide", "1");
        assert_eq!(pick(four_three), ("1440x1080".into(), "1".into()), "the shape already shown: the monitor's");
        devices::set_output_for_tests(None);
        host_sys::settings_link::fake_set(None, None);
    }

    #[test]
    fn a_script_mods_setting_kept_in_the_options_file_is_a_row_of_the_menu() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[("hearts_on", "1")]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/hearts","name":"H","version":"1.0.0","settings":[
                  {"id":"hearts_on","type":"toggle","label":"Hearts","store":"options","presetExempt":true,
                   "place":{"tab":"gameplay","order":5}},
                  {"id":"hearts-style","type":"choice","label":"Style","options":["A","B"],"store":"options",
                   "hints":["a","b"],"shownIf":"hearts_on","place":{"tab":"gameplay","order":6}},
                  {"id":"note","type":"text","label":"Note"}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        assert_eq!(s.refused("mooki/hearts", &m, false), None);
        s.attach(&main, &mut st, "mooki/hearts", &m);
        assert_eq!(s.get(&main, &st, "mooki/hearts", &m, "hearts_on").unwrap(), "true", "the file's line is its value");
        s.set(&main, &mut st, "mooki/hearts", &m, "hearts-style", &J::from(1)).unwrap();
        assert_eq!(opts.line("hearts-style").as_deref(), Some("1"), "kept in the file under its id");
        let running = [("mooki/hearts".to_owned(), Arc::clone(&m))];
        assert_eq!(s.fire(&main, &mut st, &running).len(), 1, "settings.changed, by the mod");
        let rows = s.menu().rows();
        let keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["hearts_on", "hearts-style"], "the rows with a place alone");
        assert!(rows[0].preset_exempt && rows[1].shown);
        // (a hint's line breaks kept as mod.toml's, a \r\n one; any other control character refused)
        s.script_set_hints("mooki/hearts", &m, "hearts-style", Some(&["x\r\nz".to_owned(), "y".to_owned()])).unwrap();
        s.fire(&main, &mut st, &running);
        assert!(
            matches!(&s.menu().rows()[1].kind, SettingKind::Choice { hints, .. } if hints.as_ref() == ["x\nz", "y"])
        );
        assert!(
            s.script_set_hints("mooki/hearts", &m, "hearts-style", Some(&["x\ty".to_owned(), "y".to_owned()])).is_err()
        );
        s.script_set_hints("mooki/hearts", &m, "hearts-style", Some(&["x".to_owned(), "y".to_owned()])).unwrap();
        assert!(s.script_set_hints("mooki/hearts", &m, "hearts-style", Some(&["x".to_owned()])).is_err());
        assert!(s.script_set_hints("mooki/hearts", &m, "hearts_on", None).is_err(), "not a choice");
        // (the player's change in the menu: kept in the file, told to the mod by "player", the row's new value shown)
        s.menu().set("mooki/hearts", "hearts_on", SettingValue::Bool(false));
        let told = s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("hearts_on").as_deref(), Some("0"));
        assert_eq!(told.len(), 1);
        let rows = s.menu().rows();
        assert!(!rows[1].shown, "shown only while hearts_on is on");
        assert!(matches!(&rows[1].kind, SettingKind::Choice { hints, .. } if hints.as_ref() == ["x", "y"]));
        // (another mod may not take its lines; its own start again may)
        let other = Arc::new(
            parse(
                br#"{"id":"other/x","name":"X","version":"1.0.0","settings":[
                  {"id":"hearts_on","type":"toggle","label":"Mine","store":"options"}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        assert!(s.refused("other/x", &other, false).is_some_and(|w| w.contains("mooki/hearts")));
        assert_eq!(s.refused("mooki/hearts", &m, false), None);
        s.detach("mooki/hearts");
        s.fire(&main, &mut st, &[]);
        assert!(s.menu().rows().is_empty(), "its rows go with it");
        assert_eq!(s.refused("other/x", &other, false), None);
    }

    #[test]
    fn a_mods_setting_may_not_take_one_of_the_options_files_own_lines() {
        host_sys::fake::reset();
        let s = Settings::new(Arc::new(MemOptions::with(&[])) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let with = |key: &str, kept: &str| {
            let text = format!(
                r#"{{"id":"other/x","name":"X","version":"1.0.0","settings":[
                  {{"id":"{key}","type":"toggle","label":"Mine"{kept}}}]}}"#
            );
            Arc::new(parse(text.as_bytes(), Reader::Player).unwrap())
        };
        let options = r#","store":"options""#;
        for key in OWN_LINES {
            let why = s.refused("other/x", &with(key, options), false);
            assert!(why.is_some_and(|w| w.contains("Longshot's own")), "{key}");
            assert_eq!(s.refused("system/x", &with(key, options), true), None, "a system mod's own: {key}");
        }
        // (the bindings' bookkeeping beside Sprint's: the keyboard the default keys are laid out for)
        let why = s.refused("other/x", &with("key_layout", options), false);
        assert!(why.is_some_and(|w| w.contains("Longshot's own")), "key_layout");
        assert_eq!(s.refused("other/x", &with("memory_budget", ""), false), None, "not kept in the options file");
        assert_eq!(s.refused("other/x", &with("budget_of_mine", options), false), None);
    }

    #[test]
    fn a_row_locked_by_another_setting_shows_its_value_and_why_while_that_one_is_on() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/pause","name":"P","version":"1.0.0","settings":[
                  {"id":"pause","type":"toggle","label":"Pause","store":"options","place":{"tab":"gameplay","order":1}},
                  {"id":"mute","type":"toggle","label":"Mute","store":"options","place":{"tab":"audio","order":1},
                   "lockedBy":{"setting":"pause","why":"On while Pause is on.","value":true}}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/pause", &m);
        let running = [("mooki/pause".to_owned(), Arc::clone(&m))];
        s.fire(&main, &mut st, &running);
        let mute = |s: &Settings| s.menu().rows().iter().find(|r| r.key == "mute").cloned().unwrap();
        assert_eq!((mute(&s).locked.as_str(), &mute(&s).value), ("", &SettingValue::Bool(false)), "unlocked");
        s.menu().set("mooki/pause", "pause", SettingValue::Bool(true));
        s.fire(&main, &mut st, &running);
        assert_eq!(mute(&s).locked, "On while Pause is on.");
        assert_eq!(mute(&s).value, SettingValue::Bool(true), "it shows the locked value");
        assert_eq!(opts.line("mute"), None, "its own value is kept as it was");
        s.menu().set("mooki/pause", "mute", SettingValue::Bool(true));
        s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("mute"), None, "the player's change of a locked row comes to nothing");
        s.menu().set("mooki/pause", "pause", SettingValue::Bool(false));
        s.fire(&main, &mut st, &running);
        assert_eq!((mute(&s).locked.as_str(), &mute(&s).value), ("", &SettingValue::Bool(false)), "unlocked again");
        // (checked when read: a reason, a value the setting takes, a setting of the mod's own)
        for bad in [
            r#"{"setting":"pause"}"#,
            r#"{"setting":"pause","why":"x","value":3}"#,
            r#"{"setting":"nope","why":"x"}"#,
            r#"{"setting":"pause","why":"x","more":1}"#,
        ] {
            let text = format!(
                r#"{{"id":"mooki/p","name":"P","version":"1.0.0","settings":[
                  {{"id":"pause","type":"toggle","label":"Pause"}},
                  {{"id":"mute","type":"toggle","label":"Mute","lockedBy":{bad}}}]}}"#
            );
            assert!(parse(text.as_bytes(), Reader::Player).is_err(), "{bad}");
        }
    }

    /// A preset is a suggestion (`presetValues`): choosing Beginner in the Mods tab or the Insert menu fills its rows in
    /// with Beginner's values, as the player's changes; every row stays editable, and one the player changes after
    /// makes the preset's row "changed" until Beginner is chosen again. Custom's own values come back when Custom is
    /// chosen again. The mod's own `settings.set` of the preset fills nothing in.
    #[test]
    fn choosing_a_preset_fills_in_its_rows_which_stay_the_players_and_custom_comes_back() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/rando","name":"R","version":"1.0.0","settings":[
                  {"id":"preset","type":"choice","label":"Preset","options":["Custom","Beginner","Standard"],
                   "store":"options","place":{"tab":"gameplay","order":0}},
                  {"id":"doors","type":"toggle","label":"Doors","store":"options",
                   "presetValues":{"setting":"preset","values":{"Beginner":true,"Standard":false}}},
                  {"id":"hearts","type":"slider","label":"Hearts","min":1,"max":20,"default":3,
                   "store":"options","place":{"tab":"gameplay","order":1},
                   "presetValues":{"setting":"preset","values":{"Beginner":10}}}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/rando", &m);
        let running = [("mooki/rando".to_owned(), Arc::clone(&m))];
        let id = "mooki/rando";
        let row = |s: &Settings, st: &Storage, key: &str| {
            s.rows(id, &m, true, true, st).into_iter().find(|r| r.spec.id == key).unwrap()
        };
        let values = |s: &Settings, st: &Storage| (row(s, st, "doors").value, row(s, st, "hearts").value);
        // (Custom: the player's own)
        assert!(s.player_set(&mut st, id, &m, "doors", Some("false"), true));
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
        // (Beginner: filled in, every row still editable, the preset not changed)
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert_eq!(values(&s, &st), ("true".into(), "10".into()), "Beginner's values filled in");
        assert!(
            row(&s, &st, "doors").editable
                && row(&s, &st, "hearts").editable
                && row(&s, &st, "doors").locked.is_empty()
        );
        assert!(!row(&s, &st, "preset").preset_changed);
        // (a row changed after: kept, and the preset's row says it is changed)
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("7"), true), "a filled-in row is the player's to change");
        assert_eq!(row(&s, &st, "hearts").value, "7");
        assert!(row(&s, &st, "preset").preset_changed, "Beginner (changed)");
        assert!(!row(&s, &st, "hearts").preset_changed, "only the preset's row says it");
        s.fire(&main, &mut st, &running);
        let menu = |s: &Settings, key: &str| s.menu().rows().iter().find(|r| r.key == key).cloned().unwrap();
        assert!(menu(&s, "preset").preset_changed, "the Insert menu's row too");
        assert!(menu(&s, "hearts").locked.is_empty());
        // (Beginner chosen again: its values again)
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert_eq!(values(&s, &st), ("true".into(), "10".into()), "Beginner again puts its values back");
        assert!(!row(&s, &st, "preset").preset_changed);
        // (Standard, from the Insert menu: only the rows it names; hearts keeps Beginner's)
        s.menu().set(id, "preset", SettingValue::Int(2));
        s.fire(&main, &mut st, &running);
        assert_eq!(values(&s, &st), ("false".into(), "10".into()), "Standard names doors alone");
        // (Custom: its own values back, from before Beginner)
        s.menu().set(id, "preset", SettingValue::Int(0));
        s.fire(&main, &mut st, &running);
        assert_eq!(values(&s, &st), ("false".into(), "5".into()), "Custom's own values come back");
        assert!(!row(&s, &st, "preset").preset_changed, "Custom is never changed");
        // (the mod's own set of the preset fills nothing in)
        s.set(&main, &mut st, id, &m, "preset", &J::from(1)).unwrap();
        assert_eq!(values(&s, &st), ("false".into(), "5".into()), "the mod's own set: nothing filled in");
        assert!(row(&s, &st, "preset").preset_changed, "and its rows differ from Beginner's");
    }

    /// A store on `disk`, of the launcher profile whose list is `list`.
    fn storage_of(disk: &Arc<MemDisk>, list: &str) -> Storage {
        Storage::new(StorageConfig {
            disk: Arc::clone(disk) as Arc<dyn Disk>,
            root: "/u/modstore".into(),
            save_root: None,
            save_profile: None,
            mods_list: Some(list.to_owned()),
            save_user: Box::new(|| None),
        })
    }

    /// A mod whose preset (Custom, Beginner, Standard) and one row it sets, `hearts`, are kept in the options file.
    fn preset_man() -> Arc<ModManifest> {
        Arc::new(
            parse(
                br#"{"id":"mooki/rando","name":"R","version":"1.0.0","settings":[
                  {"id":"preset","type":"choice","label":"Preset","options":["Custom","Beginner","Standard"],
                   "store":"options","place":{"tab":"gameplay","order":0}},
                  {"id":"hearts","type":"slider","label":"Hearts","min":1,"max":20,"default":3,
                   "store":"options","place":{"tab":"gameplay","order":1},
                   "presetValues":{"setting":"preset","values":{"Beginner":10,"Standard":12}}}]}"#,
                Reader::Player,
            )
            .unwrap(),
        )
    }

    /// [`preset_man`], kept in the mod's settings store (`scope = "profile"`) instead of the options file.
    fn store_preset_man() -> Arc<ModManifest> {
        Arc::new(
            parse(
                br#"{"id":"mooki/rando","name":"R","version":"1.0.0","settings":[
                  {"id":"preset","type":"choice","label":"Preset","options":["Custom","Beginner","Standard"],
                   "scope":"profile"},
                  {"id":"hearts","type":"slider","label":"Hearts","min":1,"max":20,"default":3,"scope":"profile",
                   "presetValues":{"setting":"preset","values":{"Beginner":10,"Standard":12}}}]}"#,
                Reader::Player,
            )
            .unwrap(),
        )
    }

    /// Custom's values of rows kept in the options file are kept in that file too, beside them: one write holds the
    /// preset, its rows and Custom's values, so the mod's settings store (another file, its own writer) failing to be
    /// written, or being full, loses none of them. Whichever the manifest declares first.
    #[test]
    fn customs_values_of_the_options_files_rows_are_kept_in_that_file() {
        for (preset_first, full) in [(true, false), (false, false), (true, true), (false, true)] {
            host_sys::fake::reset();
            let main = MainThread::for_tests();
            let disk = Arc::new(WrittenDisk::default());
            disk.refuse_writes.store(!full, std::sync::atomic::Ordering::Relaxed);
            let options = Arc::new(MemOptions::with(&[]));
            let preset =
                r#"{"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"],"store":"options"}"#;
            let row = |id: &str| {
                format!(
                    r#"{{"id":"{id}","type":"slider","label":"L","min":1,"max":20,"store":"options",
                        "presetValues":{{"setting":"preset","values":{{"Beginner":10}}}}}}"#
                )
            };
            let rows = format!("{},{}", row("a"), row("b"));
            let list = if preset_first { format!("{preset},{rows}") } else { format!("{rows},{preset}") };
            let (m, id) = (man_of(0, &list), "mooki/rando");
            let start = || {
                let mut st = Storage::new(StorageConfig {
                    disk: Arc::clone(&disk) as Arc<dyn Disk>,
                    root: "/u/modstore".into(),
                    save_root: None,
                    save_profile: None,
                    mods_list: Some("/p/profile.json".into()),
                    save_user: Box::new(|| None),
                });
                let mut s = Settings::new(Arc::clone(&options) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
                s.attach(&main, &mut st, id, &m);
                (s, st)
            };
            let (mut s, mut st) = start();
            if full {
                fill_store(&mut st, &m, crate::storage::KEYS);
            }
            let says = format!("preset first: {preset_first}, full: {full}");
            for (key, json) in [("a", "5"), ("b", "6"), ("preset", "1")] {
                assert!(s.player_set(&mut st, id, &m, key, Some(json), true), "{key}={json} ({says})");
            }
            let _ = st.wait_written(5_000_000_000);
            // (the next start: what the store's disk has, and the options file)
            let (mut s, mut st) = start();
            assert_eq!(s.value(&st, id, &m, "a").unwrap(), "10", "{says}");
            assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true), "{says}");
            let values = ["a", "b"].map(|k| s.value(&st, id, &m, k).unwrap());
            assert_eq!(values, ["5", "6"], "Custom's own ({says})");
        }
    }

    /// Custom's values are remembered however long they are: all of them together may pass what one stored value may
    /// be, and a file holding such a value is put aside whole at the next start, with every setting in it.
    #[test]
    fn customs_long_values_come_back_after_a_restart() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let rows: Vec<String> = (0..80)
            .map(|i| {
                format!(
                    r#"{{"id":"t{i}","type":"text","label":"T","maxLength":4096,
                        "presetValues":{{"setting":"preset","values":{{"Beginner":"b"}}}}}}"#
                )
            })
            .collect();
        let m = Arc::new(
            parse(
                format!(
                    r#"{{"id":"mooki/long","name":"L","version":"1.0.0","settings":[
                      {{"id":"preset","type":"choice","label":"Preset","options":["Custom","Beginner"]}},
                      {{"id":"other","type":"toggle","label":"Other"}},{}]}}"#,
                    rows.join(",")
                )
                .as_bytes(),
                Reader::Player,
            )
            .unwrap(),
        );
        let id = "mooki/long";
        let start = || {
            let mut st = storage_of(&disk, "/p/profile.json");
            let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
            s.attach(&main, &mut st, id, &m);
            (s, st)
        };
        let long = serde_json::to_string(&"x".repeat(4096)).unwrap();
        let (mut s, mut st) = start();
        assert!(s.player_set(&mut st, id, &m, "other", Some("true"), true));
        for i in 0..80 {
            assert!(s.player_set(&mut st, id, &m, &format!("t{i}"), Some(&long), true));
        }
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert_eq!(s.value(&st, id, &m, "t0").unwrap(), "\"b\"");
        assert!(st.wait_written(5_000_000_000));
        let (mut s, mut st) = start();
        assert_eq!(s.value(&st, id, &m, "other").unwrap(), "true", "the store is read again, not put aside");
        assert_eq!(s.value(&st, id, &m, "preset").unwrap(), "1");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        for i in 0..80 {
            assert_eq!(s.value(&st, id, &m, &format!("t{i}")).unwrap(), long, "Custom's own t{i}");
        }
    }

    /// Custom's values that cannot be remembered (a full store, or one a newer version wrote) are not written over:
    /// the preset is not chosen, in the Mods tab nor in the Insert menu. (Rows kept in the store: those of the options
    /// file are remembered in it.)
    #[test]
    fn a_preset_is_not_chosen_when_customs_values_cannot_be_remembered() {
        for full in [true, false] {
            host_sys::fake::reset();
            let main = MainThread::for_tests();
            let disk = Arc::new(MemDisk::new());
            let m = store_preset_man();
            let id = "mooki/rando";
            if !full {
                let mut newer = storage_of(&disk, "/p/profile.json");
                for sc in [SettingScope::Global, SettingScope::Profile] {
                    newer.setting_put(id, Version { major: 9, ..m.version }, sc, "x", Some("1"), true).unwrap();
                }
                assert!(newer.wait_written(5_000_000_000));
            }
            let mut st = storage_of(&disk, "/p/profile.json");
            let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
            s.attach(&main, &mut st, id, &m);
            if full {
                // (the player's value, then the store at its limit)
                assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
                fill_store(&mut st, &m, crate::storage::KEYS - 1);
            }
            let values = |s: &Settings, st: &Storage| {
                (s.value(st, id, &m, "preset").unwrap(), s.value(st, id, &m, "hearts").unwrap())
            };
            let own = values(&s, &st);
            assert_eq!(own.0, "0");
            assert!(!s.player_set(&mut st, id, &m, "preset", Some("1"), true), "said to the caller (full: {full})");
            assert_eq!(values(&s, &st), own, "the Mods tab: Custom still, its value kept (full: {full})");
            s.menu().set(id, "preset", SettingValue::Int(1));
            s.fire(&main, &mut st, &[(id.to_owned(), Arc::clone(&m))]);
            assert_eq!(values(&s, &st), own, "the Insert menu: the same (full: {full})");
        }
    }

    /// Rows kept in the options file are each launcher profile's own, and so are Custom's values remembered for them:
    /// two profiles that share the game's user folder never get each other's.
    #[test]
    fn customs_values_are_each_launcher_profiles_own() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let m = preset_man();
        let id = "mooki/rando";
        let files = [Arc::new(MemOptions::with(&[])), Arc::new(MemOptions::with(&[]))];
        let run = |n: usize, edits: &[(&str, &str)]| {
            let mut st = storage_of(&disk, ["/a/profile.json", "/b/profile.json"][n]);
            let mut s = Settings::new(Arc::clone(&files[n]) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
            s.attach(&main, &mut st, id, &m);
            for (key, json) in edits {
                assert!(s.player_set(&mut st, id, &m, key, Some(json), true));
            }
            assert!(st.wait_written(5_000_000_000));
            s.value(&st, id, &m, "hearts").unwrap()
        };
        assert_eq!(run(0, &[("hearts", "5"), ("preset", "1")]), "10");
        assert_eq!(run(1, &[("hearts", "7"), ("preset", "1")]), "10");
        assert_eq!(run(0, &[("preset", "0")]), "5", "the first profile's own");
        assert_eq!(run(1, &[("preset", "0")]), "7", "the second's");
    }

    /// The mod's own `settings.set` of its preset fills nothing in, so the rows still hold Custom's values: they are
    /// remembered then too, for the player who chooses another preset after it.
    #[test]
    fn customs_values_come_back_after_the_mod_chose_a_preset_itself() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let (m, id) = (preset_man(), "mooki/rando");
        s.attach(&main, &mut st, id, &m);
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
        s.set(&main, &mut st, id, &m, "preset", &J::from(1)).unwrap();
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "5", "nothing filled in");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("2"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "12", "Standard's");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "5", "Custom's own");
    }

    /// A preset set for the run alone (`LONGSHOT_SET`) hides the option kept: what is remembered goes by the kept one,
    /// so Custom's values are not written over unremembered.
    #[test]
    fn a_preset_set_for_the_run_does_not_lose_customs_values() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let (m, id) = (preset_man(), "mooki/rando");
        let of_run = |_: &str, key: &str| (key == "preset").then(|| "1".to_owned());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(of_run));
        s.attach(&main, &mut st, id, &m);
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
        assert!(s.player_set(&mut st, id, &m, "preset", Some("2"), true));
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "5", "Custom's own");
    }

    /// A mod at version 1.`minor`.0 whose settings are `settings` (JSON).
    fn man_of(minor: u32, settings: &str) -> Arc<ModManifest> {
        let text = format!(r#"{{"id":"mooki/rando","name":"R","version":"1.{minor}.0","settings":[{settings}]}}"#);
        Arc::new(parse(text.as_bytes(), Reader::Player).unwrap())
    }

    /// `n` more keys kept in the mod's settings store, at no setting's name.
    fn fill_store(st: &mut Storage, m: &ModManifest, n: usize) {
        for i in 0..n {
            assert_eq!(
                st.setting_put("mooki/rando", m.version, SettingScope::Profile, &format!("k{i}"), Some("1"), false),
                Ok(true)
            );
        }
    }

    /// Coming back to Custom in a store at its key limit: a row Beginner put at its default needs its key again, which
    /// the row Beginner gave a value of its own holds until it is put back. Both come back, whichever the manifest
    /// declares first, and are there the next time too.
    #[test]
    fn customs_values_come_back_through_a_full_store() {
        for own_first in [true, false] {
            host_sys::fake::reset();
            let main = MainThread::for_tests();
            let mut st = storage();
            let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
            let own = r#"{"id":"own","type":"toggle","label":"O",
                "presetValues":{"setting":"preset","values":{"Beginner":false}}}"#;
            let filled = r#"{"id":"filled","type":"toggle","label":"F",
                "presetValues":{"setting":"preset","values":{"Beginner":true}}}"#;
            let rows = if own_first { [own, filled] } else { [filled, own] }.join(",");
            let preset = r#"{"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"]}"#;
            let (m, id) = (man_of(0, &format!("{preset},{rows}")), "mooki/rando");
            s.attach(&main, &mut st, id, &m);
            let values = |s: &Settings, st: &Storage| {
                ["preset", "own", "filled"].map(|k| s.value(st, id, &m, k).unwrap()).join(" ")
            };
            assert!(s.player_set(&mut st, id, &m, "own", Some("true"), true));
            // (with the preset's key and the two remembered values, the store is at its limit)
            fill_store(&mut st, &m, crate::storage::KEYS - 4);
            for round in 0..2 {
                assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
                assert_eq!(values(&s, &st), "1 false true", "Beginner's (own first: {own_first}, round {round})");
                assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
                assert_eq!(values(&s, &st), "0 true false", "Custom's (own first: {own_first}, round {round})");
            }
        }
    }

    /// One of Custom's values that cannot be put back (its key was taken since, and the store is full): Custom is not
    /// chosen, nothing changes, and the values stay remembered, for when there is room.
    #[test]
    fn custom_is_not_chosen_while_its_values_cannot_be_put_back() {
        for insert_menu in [false, true] {
            host_sys::fake::reset();
            let main = MainThread::for_tests();
            let mut st = storage();
            let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
            let row = |id: &str| {
                format!(
                    r#"{{"id":"{id}","type":"toggle","label":"L",
                        "presetValues":{{"setting":"preset","values":{{"Beginner":false}}}}}}"#
                )
            };
            let preset = r#"{"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"]}"#;
            let (m, id) = (man_of(0, &format!("{preset},{},{}", row("a"), row("b"))), "mooki/rando");
            s.attach(&main, &mut st, id, &m);
            let running = [(id.to_owned(), Arc::clone(&m))];
            let choose = |s: &mut Settings, st: &mut Storage, n: i64| {
                if insert_menu {
                    s.menu().set(id, "preset", SettingValue::Int(n));
                    s.fire(&main, st, &running);
                } else {
                    s.player_set(st, id, &m, "preset", Some(&n.to_string()), true);
                }
            };
            let values =
                |s: &Settings, st: &Storage| ["preset", "a", "b"].map(|k| s.value(st, id, &m, k).unwrap()).join(" ");
            for k in ["a", "b"] {
                assert!(s.player_set(&mut st, id, &m, k, Some("true"), true));
            }
            choose(&mut s, &mut st, 1);
            assert_eq!(values(&s, &st), "1 false false");
            // (room for one of the two)
            fill_store(&mut st, &m, crate::storage::KEYS - 4);
            for _ in 0..2 {
                choose(&mut s, &mut st, 0);
                assert_eq!(values(&s, &st), "1 false false", "Beginner still, its rows with it ({insert_menu})");
                choose(&mut s, &mut st, 1);
            }
            assert_eq!(st.setting_put(id, m.version, SettingScope::Profile, "k0", None, false), Ok(true));
            choose(&mut s, &mut st, 0);
            assert_eq!(values(&s, &st), "0 true true", "with room, Custom's own ({insert_menu})");
        }
    }

    /// The disk never holds Custom chosen over the preset's rows: a game that ends between two writes would start so,
    /// and the next preset would remember the wrong values as Custom's.
    #[test]
    fn custom_and_its_values_are_written_at_once() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(WrittenDisk::default());
        let mut st = Storage::new(StorageConfig {
            disk: Arc::clone(&disk) as Arc<dyn Disk>,
            root: "/u/modstore".into(),
            save_root: None,
            save_profile: None,
            mods_list: None,
            save_user: Box::new(|| None),
        });
        st.write_at_once_for_tests();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let row = |id: &str| {
            format!(
                r#"{{"id":"{id}","type":"slider","label":"L","min":1,"max":20,
                    "presetValues":{{"setting":"preset","values":{{"Beginner":10}}}}}}"#
            )
        };
        let preset = r#"{"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"]}"#;
        let (m, id) = (man_of(0, &format!("{preset},{},{}", row("a"), row("b"))), "mooki/rando");
        s.attach(&main, &mut st, id, &m);
        for (key, json) in [("a", "5"), ("b", "6"), ("preset", "1"), ("preset", "0")] {
            assert!(s.player_set(&mut st, id, &m, key, Some(json), true));
        }
        let files = disk.files.lock().unwrap().clone();
        let of = |text: &str, key: &str| {
            let v: J = serde_json::from_str(text).unwrap();
            fn find(v: &J, key: &str) -> Option<i64> {
                match v {
                    J::Object(o) => o.get(key).and_then(J::as_i64).or_else(|| o.values().find_map(|v| find(v, key))),
                    _ => None,
                }
            }
            find(&v, key)
        };
        assert!(files.iter().any(|f| of(f, "preset") == Some(1)), "Beginner was written: {files:?}");
        for f in files.iter().skip_while(|f| of(f, "preset") != Some(1)) {
            let (a, b) = (of(f, "a"), of(f, "b"));
            assert_eq!((of(f, "a+custom"), of(f, "b+custom")), (Some(5), Some(6)), "remembered first: {f}");
            assert!(of(f, "preset") != Some(0) || (a, b) == (Some(5), Some(6)), "Custom over Beginner's rows: {f}");
        }
        let last = files.last().unwrap();
        assert_eq!((of(last, "preset"), of(last, "a"), of(last, "b")), (Some(0), Some(5), Some(6)));
    }

    /// A disk in memory that keeps the text of each file written to it, in order.
    #[derive(Default)]
    struct WrittenDisk {
        mem: MemDisk,
        files: std::sync::Mutex<Vec<String>>,
        /// Every write fails (a full or failing disk).
        refuse_writes: std::sync::atomic::AtomicBool,
    }

    impl Disk for WrittenDisk {
        fn read(&self, path: &std::path::Path, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
            self.mem.read(path, limit)
        }
        fn read_inside(
            &self,
            root: &std::path::Path,
            rel: &str,
            limit: usize,
        ) -> Result<Vec<u8>, crate::disk::DiskError> {
            self.mem.read_inside(root, rel, limit)
        }
        fn list(&self, dir: &std::path::Path) -> Option<Vec<crate::disk::Entry>> {
            self.mem.list(dir)
        }
        fn kind(&self, path: &std::path::Path) -> Option<crate::disk::EntryKind> {
            self.mem.kind(path)
        }
        fn write_atomic(&self, path: &std::path::Path, data: &[u8]) -> bool {
            if self.refuse_writes.load(std::sync::atomic::Ordering::Relaxed) {
                return false;
            }
            self.files.lock().unwrap().push(String::from_utf8_lossy(data).into_owned());
            self.mem.write_atomic(path, data)
        }
        fn write_in_place(&self, path: &std::path::Path, data: &[u8]) -> bool {
            self.mem.write_in_place(path, data)
        }
        fn rename(&self, from: &std::path::Path, to: &std::path::Path) -> bool {
            self.mem.rename(from, to)
        }
        fn link(&self, from: &std::path::Path, to: &std::path::Path) -> bool {
            self.mem.link(from, to)
        }
        fn remove_file(&self, path: &std::path::Path) -> bool {
            self.mem.remove_file(path)
        }
        fn remove_dir(&self, path: &std::path::Path) -> bool {
            self.mem.remove_dir(path)
        }
        fn sync_dir(&self, path: &std::path::Path) {
            self.mem.sync_dir(path);
        }
        fn make_dirs(&self, path: &std::path::Path) -> bool {
            self.mem.make_dirs(path)
        }
        fn edit_lock(&self, profile: &std::path::Path) -> Option<crate::disk::EditLock> {
            self.mem.edit_lock(profile)
        }
        fn file_lock(&self, path: &std::path::Path, alone: bool) -> crate::disk::Locking {
            self.mem.file_lock(path, alone)
        }
    }

    /// A mod update that changes what its preset sets: the player's own values are kept through each, rows kept in the
    /// options file and in the mod's settings store alike.
    #[test]
    fn customs_values_come_back_after_a_mod_update() {
        for (store, place) in [("options", r#""store":"options""#), ("profile", r#""scope":"profile""#)] {
            let preset = |options: &str| {
                format!(r#"{{"id":"preset","type":"choice","label":"P","options":[{options}],{place}}}"#)
            };
            let row = |id: &str, max: u32, more: &str, set: bool| {
                let values = r#","presetValues":{"setting":"preset","values":{"Beginner":2,"Standard":3}}"#;
                format!(
                    r#"{{"id":"{id}","type":"slider","label":"L","min":1,"max":{max},{place}{more}{}}}"#,
                    if set { values } else { "" }
                )
            };
            let three = r#""Custom","Beginner","Standard""#;
            // (the player's edits on version 1.0, the update, then edits on 1.1; hearts as it reads at the end)
            let play = |was: String, edits: &[(&str, &str)], now: String, then: &[(&str, &str)], key: &str| {
                host_sys::fake::reset();
                let main = MainThread::for_tests();
                let (disk, options) = (Arc::new(MemDisk::new()), Arc::new(MemOptions::with(&[])));
                let mut value = String::new();
                for (m, edits) in [(man_of(0, &was), edits), (man_of(1, &now), then)] {
                    let mut st = storage_of(&disk, "/p/profile.json");
                    let mut s = Settings::new(Arc::clone(&options) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
                    s.attach(&main, &mut st, "mooki/rando", &m);
                    for (k, v) in edits {
                        assert!(s.player_set(&mut st, "mooki/rando", &m, k, Some(v), true), "{store}: {k}={v}");
                    }
                    assert!(st.wait_written(5_000_000_000));
                    value = s.value(&st, "mooki/rando", &m, key).unwrap_or_default();
                }
                value
            };
            let plain = |set: bool| format!("{},{}", preset(three), row("hearts", 9, "", set));
            // (a version that applied its presets itself, then one that has presetValues)
            let own = [("hearts", "5"), ("preset", "1")];
            for then in [[("preset", "2"), ("preset", "0")], [("preset", "1"), ("preset", "0")]] {
                assert_eq!(play(plain(false), &own, plain(true), &then, "hearts"), "5", "{store}: a row named now");
            }
            // (a row the update adds to a preset, beside one it had)
            let two = format!("{},{}", plain(true), row("keys", 9, "", true));
            let was = format!("{},{}", plain(true), row("keys", 9, "", false));
            let own_keys = [("keys", "7"), ("hearts", "5"), ("preset", "1")];
            let then = [("preset", "2"), ("preset", "0")];
            assert_eq!(play(was.clone(), &own_keys, two.clone(), &then, "keys"), "7", "{store}: a row added");
            assert_eq!(play(was, &own_keys, two, &then, "hearts"), "5", "{store}: the row beside it");
            // (a row the update renames)
            let renamed = format!("{},{}", preset(three), row("lives", 9, r#","renamedFrom":"hearts""#, true));
            assert_eq!(play(plain(true), &own, renamed, &[("preset", "0")], "lives"), "5", "{store}: renamed");
            // (the option chosen is gone: the preset reads as its default, Custom, over the rows that option set)
            let fewer = format!(
                "{},{}",
                preset(r#""Custom","Beginner""#),
                row("hearts", 9, "", true).replace(r#","Standard":3"#, "")
            );
            let gone = [("hearts", "5"), ("preset", "2")];
            for then in [&[("preset", "1"), ("preset", "0")][..], &[("preset", "0")]] {
                assert_eq!(play(plain(true), &gone, fewer.clone(), then, "hearts"), "5", "{store}: an option gone");
            }
            // (a value the row does not take any more reads as its default, as any setting's, and keeps no other away)
            let narrow = format!("{},{},{}", preset(three), row("hearts", 4, "", true), row("keys", 9, "", true));
            let was = format!("{},{}", plain(true), row("keys", 9, "", true));
            let back = [("preset", "0")];
            assert_eq!(play(was.clone(), &own_keys, narrow.clone(), &back, "hearts"), "1", "{store}: narrower");
            assert_eq!(play(was, &own_keys, narrow, &back, "keys"), "7", "{store}: the row beside it");
        }
    }

    /// A mod that sets its preset back to Custom itself brings nothing back, as its `set` fills nothing in: the rows as
    /// they are then are Custom's, and come back after another preset.
    #[test]
    fn a_mod_that_chooses_custom_itself_keeps_the_rows_as_they_are_for_custom() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let (m, id) = (preset_man(), "mooki/rando");
        s.attach(&main, &mut st, id, &m);
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("7"), true));
        s.set(&main, &mut st, id, &m, "preset", &J::from(0)).unwrap();
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "7", "nothing brought back");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("2"), true));
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "7");
    }

    /// A mod pack whose settings file cannot be read is not written: its preset and rows read as defaults, and choosing
    /// a preset is refused before those defaults are remembered over Custom's values.
    #[test]
    fn customs_values_outlast_a_packs_unreadable_settings_file() {
        use crate::settings::pack::PackSettings;
        struct Options(PackSettings);
        impl OptionsFile for Options {
            fn pack(&self) -> Option<&PackSettings> {
                Some(&self.0)
            }
            fn line(&self, _: &str) -> Option<String> {
                None
            }
            fn set_line(&self, _: &str, _: &str) {}
        }
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let dir = std::env::temp_dir().join(format!("ls-pack-preset-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("settings")).unwrap();
        let file = dir.join("settings/settings.toml");
        let disk = Arc::new(MemDisk::new());
        let (m, id) = (preset_man(), "mooki/rando");
        let start = || {
            let opts = Arc::new(Options(PackSettings::open(&dir)));
            let mut st = storage_of(&disk, "/p/profile.json");
            let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
            s.attach(&main, &mut st, id, &m);
            (opts, s, st)
        };
        let (opts, mut s, mut st) = start();
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert!(opts.0.flush(|path, text| std::fs::write(path, text)).unwrap());
        assert!(st.wait_written(5_000_000_000));
        let good = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, "not = = toml").unwrap();
        let (_, mut s, mut st) = start();
        assert!(!s.player_set(&mut st, id, &m, "preset", Some("1"), true), "the pack's file is not written");
        assert!(st.wait_written(5_000_000_000));
        std::fs::write(&file, good).unwrap();
        let (_, mut s, mut st) = start();
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "10");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "5", "Custom's own");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A row Custom left at its default is remembered as that, not as the value it read: a mod update that changes
    /// the default while another preset is chosen gives Custom the new default, kept in the options file or the store.
    #[test]
    fn customs_default_comes_back_as_the_default_of_the_update() {
        for place in [r#""store":"options""#, r#""scope":"profile""#] {
            let man = |minor: u32, default: u32| {
                man_of(
                    minor,
                    &format!(
                        r#"{{"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"],{place}}},
                           {{"id":"hearts","type":"slider","label":"L","min":1,"max":9,"default":{default},{place},
                            "presetValues":{{"setting":"preset","values":{{"Beginner":2}}}}}}"#
                    ),
                )
            };
            host_sys::fake::reset();
            let main = MainThread::for_tests();
            let (disk, options) = (Arc::new(MemDisk::new()), Arc::new(MemOptions::with(&[])));
            let mut hearts = String::new();
            for (m, choice) in [(man(0, 3), "1"), (man(1, 5), "0")] {
                let mut st = storage_of(&disk, "/p/profile.json");
                let mut s = Settings::new(Arc::clone(&options) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
                s.attach(&main, &mut st, "mooki/rando", &m);
                assert!(s.player_set(&mut st, "mooki/rando", &m, "preset", Some(choice), true), "{place}: {choice}");
                assert!(st.wait_written(5_000_000_000));
                hearts = s.value(&st, "mooki/rando", &m, "hearts").unwrap_or_default();
            }
            assert_eq!(hearts, "5", "{place}: the update's default");
        }
    }

    /// The same for a mod pack's release: its preset for a row Custom left unset changes while another preset is
    /// chosen, and Custom comes back with the release's new one.
    #[test]
    fn customs_unset_row_comes_back_as_the_packs_release_of_then() {
        use crate::settings::pack::PackSettings;
        struct Options(PackSettings);
        impl OptionsFile for Options {
            fn pack(&self) -> Option<&PackSettings> {
                Some(&self.0)
            }
            fn line(&self, _: &str) -> Option<String> {
                None
            }
            fn set_line(&self, _: &str, _: &str) {}
        }
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let dir = std::env::temp_dir().join(format!("ls-pack-release-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("settings")).unwrap();
        std::fs::create_dir_all(dir.join("release")).unwrap();
        let disk = Arc::new(MemDisk::new());
        let (m, id) = (preset_man(), "mooki/rando");
        let start = |release: u32| {
            std::fs::write(dir.join("release/settings.toml"), format!("[\"mooki/rando\"]\nhearts = {release}\n"))
                .unwrap();
            let opts = Arc::new(Options(PackSettings::open(&dir)));
            let mut st = storage_of(&disk, "/p/profile.json");
            let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
            s.attach(&main, &mut st, id, &m);
            (opts, s, st)
        };
        let (opts, mut s, mut st) = start(4);
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "4", "the release's");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert!(opts.0.flush(|path, text| std::fs::write(path, text)).unwrap());
        assert!(st.wait_written(5_000_000_000));
        let (_, mut s, mut st) = start(6);
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "10");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "6", "the release's now");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Custom's value of a row the options file writes by its codec (a Custom output size's `output_res` line) is
    /// remembered on a line of its own, never the row's: the live line changing meanwhile (another profile's file, the
    /// renderer's) leaves Custom's value as it was.
    #[test]
    fn customs_value_of_a_coded_row_is_kept_on_a_line_of_its_own() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"system/x","name":"X","version":"1.0.0","settings":[
                  {"id":"preset","type":"choice","label":"P","options":["Custom","Beginner"],"store":"options"},
                  {"id":"size","type":"text","label":"Size","maxLength":16,"store":"options","codec":"outputText",
                   "presetValues":{"setting":"preset","values":{"Beginner":"1280x720"}}}]}"#,
                Reader::System,
            )
            .unwrap(),
        );
        let id = "system/x";
        s.attach(&main, &mut st, id, &m);
        assert!(s.player_set(&mut st, id, &m, "size", Some("\"1920x1080\""), true));
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert_eq!(opts.line("output_res").as_deref(), Some("1280x720"), "the preset's, live");
        assert!(opts.line("size+custom").is_some(), "Custom's on a line of its own");
        opts.set_line("output_res", "2560x1440");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(opts.line("output_res").as_deref(), Some("1920x1080"), "Custom's own");
    }

    /// A row locked when a preset is chosen is filled in under its lock, as a lock leaves the row's own value: the
    /// lock's value shows until it ends, and Custom's own comes back all the same.
    #[test]
    fn a_locked_row_is_filled_in_under_its_lock() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let mut s = Settings::new(Arc::new(MemOptions::with(&[])), Box::new(|_, _| None));
        let (m, id) = (preset_man(), "mooki/rando");
        s.attach(&main, &mut st, id, &m);
        assert!(s.player_set(&mut st, id, &m, "hearts", Some("5"), true));
        s.script_set_locked(id, &m, "hearts", Some("Not now.")).unwrap();
        assert!(s.player_set(&mut st, id, &m, "preset", Some("1"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "10");
        assert!(!s.player_set(&mut st, id, &m, "hearts", Some("7"), true), "still locked to the player");
        assert!(s.player_set(&mut st, id, &m, "preset", Some("0"), true));
        assert_eq!(s.value(&st, id, &m, "hearts").unwrap(), "5");
    }

    /// A read-only row (`readOnly`) is the mod's to write: not editable on its page, the player's change refused, the
    /// mod's own `settings.set` taken.
    #[test]
    fn a_read_only_row_takes_the_mods_value_and_not_the_players() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/seed","name":"S","version":"1.0.0","settings":[
                  {"id":"before","type":"text","label":"Before","readOnly":true}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/seed", &m);
        assert!(!s.player_set(&mut st, "mooki/seed", &m, "before", Some("\"x\""), true), "the player's: refused");
        s.set(&main, &mut st, "mooki/seed", &m, "before", &J::from("WW1")).unwrap();
        let row = s.rows("mooki/seed", &m, true, true, &st).remove(0);
        assert_eq!((row.value.as_str(), row.editable), ("\"WW1\"", false));
    }

    #[test]
    fn a_mods_tab_row_says_its_hint_and_why_it_is_locked_and_takes_no_change_while_locked() {
        // (settings with no place: rows of the mod's page in the Mods tab alone, as the tab reads them)
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/marks","name":"M","version":"1.0.0","settings":[
                  {"id":"show","type":"toggle","label":"Show","help":"Marks pots."},
                  {"id":"extra","type":"toggle","label":"Extra","help":"Marks crates.",
                   "lockedBy":{"setting":"show","why":"On while Show is on.","value":true}},
                  {"id":"style","type":"choice","label":"Style","help":"How a mark looks.",
                   "options":[{"label":"Dot","hint":"A small dot."},{"label":"Ring","hint":"A ring round it."}]}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/marks", &m);
        let row = |s: &Settings, st: &Storage, key: &str| {
            let rows = s.rows("mooki/marks", &m, true, true, st);
            crate::services::mods_host::setting_json(rows.iter().find(|r| r.spec.id == key).unwrap())
        };
        let style = row(&s, &st, "style");
        assert_eq!((style["help"].as_str(), style["hint"].as_str()), (Some("How a mark looks."), Some("A small dot.")));
        s.set(&main, &mut st, "mooki/marks", &m, "style", &J::from(1)).unwrap();
        assert_eq!(row(&s, &st, "style")["hint"], "A ring round it.", "the option chosen's");
        s.script_set_hints("mooki/marks", &m, "style", Some(&["Now a dot.".into(), "Now a ring.".into()])).unwrap();
        assert_eq!(row(&s, &st, "style")["hint"], "Now a ring.", "its mod's hints now");
        let extra = row(&s, &st, "extra");
        assert_eq!((extra["locked"].as_str(), extra["editable"].as_bool()), (Some(""), Some(true)), "unlocked");
        assert_eq!(extra["hint"], "", "a toggle has none");
        // (locked by its other setting: why, the value it shows meanwhile, and the player's change refused)
        s.set(&main, &mut st, "mooki/marks", &m, "show", &J::from(true)).unwrap();
        let extra = row(&s, &st, "extra");
        assert_eq!(extra["locked"], "On while Show is on.");
        assert_eq!((extra["value"].as_bool(), extra["editable"].as_bool()), (Some(true), Some(false)));
        assert!(!s.player_set(&mut st, "mooki/marks", &m, "extra", Some("false"), true), "refused while locked");
        assert_eq!(s.value(&st, "mooki/marks", &m, "extra").unwrap(), "false", "its own value kept as it was");
        // (locked by its mod: the same)
        s.set(&main, &mut st, "mooki/marks", &m, "show", &J::from(false)).unwrap();
        s.script_set_locked("mooki/marks", &m, "style", Some("Set by the run.")).unwrap();
        let style = row(&s, &st, "style");
        assert_eq!((style["locked"].as_str(), style["editable"].as_bool()), (Some("Set by the run."), Some(false)));
        assert!(!s.player_set(&mut st, "mooki/marks", &m, "style", Some("0"), true), "refused while locked");
        assert!(s.player_set(&mut st, "mooki/marks", &m, "extra", Some("true"), true), "unlocked: the player's again");
    }

    #[test]
    fn a_locked_row_shows_why_and_takes_no_change_of_the_players() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::with(&[]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let m = Arc::new(
            parse(
                br#"{"id":"mooki/turf","name":"T","version":"1.0.0","settings":[
                  {"id":"turf_mult","type":"slider","min":0,"max":100,"default":10,"displayScale":0.1,"unit":"x",
                   "label":"Multiplier","store":"options","place":{"tab":"graphics","order":5}}]}"#,
                Reader::Player,
            )
            .unwrap(),
        );
        s.attach(&main, &mut st, "mooki/turf", &m);
        let running = [("mooki/turf".to_owned(), Arc::clone(&m))];
        s.fire(&main, &mut st, &running);
        let rows = s.menu().rows();
        assert_eq!(rows[0].text, "1.0x", "shown scaled, with the scale's decimals");
        assert_eq!(rows[0].format.value_text(45.0, false), "4.5x", "any value, as the row moves");
        assert_eq!(rows[0].locked, "", "unlocked until its mod locks it");
        s.script_set_locked("mooki/turf", &m, "turf_mult", Some("Visit an area.")).unwrap();
        assert!(s.script_set_locked("mooki/turf", &m, "turf_mult", Some("")).is_err(), "a reason says why");
        assert!(s.script_set_locked("mooki/turf", &m, "turf_mult", Some("a\u{7}b")).is_err());
        s.script_set_locked("mooki/turf", &m, "turf_mult", Some("Visit\r\nan area.")).unwrap();
        assert_eq!(s.locked("mooki/turf", "turf_mult"), Some("Visit\nan area."), "its line breaks kept, a \\r\\n one");
        s.script_set_locked("mooki/turf", &m, "turf_mult", Some("Visit an area.")).unwrap();
        assert_eq!(s.script_set_locked("mooki/turf", &m, "nope", None).unwrap_err().class, ErrorClass::UnknownName);
        s.fire(&main, &mut st, &running);
        assert_eq!(s.menu().rows()[0].locked, "Visit an area.");
        assert_eq!(s.locked("mooki/turf", "turf_mult"), Some("Visit an area."));
        // (the player's change of a locked row comes to nothing; the mod's own still sets it)
        s.menu().set("mooki/turf", "turf_mult", SettingValue::Int(30));
        assert!(s.fire(&main, &mut st, &running).is_empty(), "nothing told");
        assert_eq!(opts.line("turf_mult"), None, "nothing kept");
        s.set(&main, &mut st, "mooki/turf", &m, "turf_mult", &J::from(20)).unwrap();
        assert_eq!(opts.line("turf_mult").as_deref(), Some("20"));
        s.script_set_locked("mooki/turf", &m, "turf_mult", None).unwrap();
        s.menu().set("mooki/turf", "turf_mult", SettingValue::Int(30));
        s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("turf_mult").as_deref(), Some("30"), "unlocked: the player's again");
        assert_eq!(s.menu().rows()[0].locked, "");
        // (a stop unlocks it)
        s.script_set_locked("mooki/turf", &m, "turf_mult", Some("x")).unwrap();
        s.detach("mooki/turf");
        assert_eq!(s.locked("mooki/turf", "turf_mult"), None);
    }

    fn decls() -> Vec<SettingDecl> {
        let section = Section { tab: "gameplay".into(), heading: "".into(), order: 0, after: None, before: None };
        vec![
            SettingDecl {
                key: "sprint".into(),
                kind: SettingKind::Toggle,
                default: SettingValue::Bool(false),
                label: "Sprint".into(),
                help: "".into(),
                section: section.clone(),
                restart: false,
                preset_exempt: false,
                store: Store::Options,
                legacy_id: Some(41),
                renamed_from: Vec::new(),
                shown_if: None,
                locked_by: None,
                preset_values: None,
                format: Format::PLAIN,
                native: crate::settings::NativeUse::default(),
            },
            SettingDecl {
                key: "sprint_speed".into(),
                kind: SettingKind::Slider { lo: 1, hi: 3, step: 1 },
                default: SettingValue::Int(2),
                label: "Sprint speed".into(),
                help: "".into(),
                section,
                restart: false,
                preset_exempt: false,
                store: Store::Options,
                legacy_id: None,
                renamed_from: Vec::new(),
                shown_if: Some("sprint".into()),
                locked_by: None,
                preset_values: None,
                format: Format::PLAIN,
                native: crate::settings::NativeUse::default(),
            },
        ]
    }

    /// A choice kept in the options file is written as its index whatever form of number it comes in: a manifest's
    /// default (`default = 1`, read as `1.0`) is the second option, not the first. A reset, and a preset's value at
    /// the row's default, write the default.
    #[test]
    fn a_choice_in_the_options_file_is_written_as_its_index_from_a_whole_float() {
        let mut spec = spec_of(&decls()[1]);
        spec.kind = SettingType::Choice { options: vec!["Original".into(), "Anywhere".into(), "Given".into()] };
        for v in [J::from(1), J::from(1.0)] {
            assert_eq!(
                options_lines(&spec, &v, None).ok(),
                Some(vec![("sprint_speed".to_owned(), "1".to_owned())]),
                "{v}"
            );
        }
    }

    #[test]
    fn reselecting_a_preset_republishes_dependent_menu_rows() {
        use crate::settings::view_distance::PRESET;
        struct Options(MemOptions);
        impl OptionsFile for Options {
            fn line(&self, key: &str) -> Option<String> {
                self.0.line(key)
            }
            fn set_line(&self, key: &str, value: &str) {
                self.0.set_line(key, value);
                if key == PRESET {
                    self.0.set_line("grass_distance", "4");
                }
            }
        }
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Options(MemOptions::with(&[(PRESET, "0"), ("grass_distance", "1")]));
        let mut s = Settings::new(Arc::new(opts), Box::new(|_, _| None));
        for (id, key) in [("system/detail", PRESET), ("system/grass", "grass_distance")] {
            let mut row = decls().remove(1);
            row.key = key.into();
            row.shown_if = None;
            row.default = SettingValue::Int(0);
            row.kind = SettingKind::Slider { lo: 0, hi: 6, step: 1 };
            s.declare_native(id, Version::new(1, 0, 0), &[row]);
        }
        s.fire(&main, &mut st, &[]);
        let grass = || s.menu().rows().iter().find(|r| r.key == "grass_distance").unwrap().value.clone();
        assert_eq!(grass(), SettingValue::Int(1));
        s.menu().set("system/detail", PRESET, SettingValue::Int(0));
        s.fire(&main, &mut st, &[]);
        assert_eq!(s.menu().rows().iter().find(|r| r.key == "grass_distance").unwrap().value, SettingValue::Int(4));
    }

    #[test]
    fn the_games_settings_live_in_the_options_file_and_reach_the_menu_and_handlers() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/sprint", Version::new(1, 0, 0), &decls());
        let on = s.published::<bool>(&st, "system/sprint", "sprint").unwrap();
        assert!(!on.get());
        s.fire(&main, &mut st, &[]);
        let rows = s.menu().rows();
        assert_eq!(rows.len(), 2);
        assert!(!rows[1].shown, "shown only while sprint is on");
        s.menu().set("system/sprint", "sprint", SettingValue::Bool(true));
        s.fire(&main, &mut st, &[]);
        assert_eq!(opts.line("sprint").as_deref(), Some("1"));
        assert!(on.get(), "published at the change");
        assert!(s.menu().rows()[1].shown);
        assert_eq!(s.take_native_changes(&crate::call::ModId::new("system/sprint")), ["sprint"]);
        assert_eq!(s.by_legacy_id(41), Some(("system/sprint", "sprint")));
        assert_eq!(s.native_get(&main, &st, "system/sprint", "sprint_speed").unwrap(), SettingValue::Int(2));
    }

    #[test]
    fn published_rejects_script_settings_and_prunes_dropped_handles() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/sprint", Version::new(1, 0, 0), &decls());
        s.native.get_mut("system/sprint").unwrap().script = true;
        assert!(s.published::<bool>(&st, "system/sprint", "sprint").is_err(), "script settings cannot be published");

        s.native.get_mut("system/sprint").unwrap().script = false;
        let key = ("system/sprint".to_owned(), "sprint".to_owned());
        let h1 = s.published::<bool>(&st, "system/sprint", "sprint").unwrap();
        assert_eq!(s.published.get(&key).map(Vec::len), Some(1));
        drop(h1);
        let h2 = s.published::<bool>(&st, "system/sprint", "sprint").unwrap();
        assert_eq!(s.published.get(&key).map(Vec::len), Some(1), "dead handle pruned on next subscribe");
        drop(h2);
        s.menu().set("system/sprint", "sprint", SettingValue::Bool(true));
        s.fire(&main, &mut st, &[]);
        assert!(!s.published.contains_key(&key), "empty publisher list removed on change");
    }

    #[test]
    fn settings_changed_in_one_frame_are_told_in_the_order_of_their_last_changes() {
        // (Cheats' Debug tab, its masks: one mask given returns the other, so the one checked last must reach the game
        // last. Keaton checked, Truth checked, then Keaton cleared and checked again, all before the next frame: Keaton
        // was told first, at its first change's place, and Truth was given last.)
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let rows: Vec<SettingDecl> = ["keaton", "truth"]
            .into_iter()
            .map(|key| {
                let mut row = decls().remove(0);
                row.key = key.into();
                row.legacy_id = None;
                row
            })
            .collect();
        s.declare_native("system/cheats", Version::new(1, 0, 0), &rows);
        s.fire(&main, &mut st, &[]);
        let id = crate::call::ModId::new("system/cheats");
        let _ = s.take_native_changes(&id);
        for (key, on) in [("keaton", true), ("truth", true), ("keaton", false), ("keaton", true)] {
            s.menu().set("system/cheats", key, SettingValue::Bool(on));
        }
        s.fire(&main, &mut st, &[]);
        assert_eq!(s.take_native_changes(&id), ["truth", "keaton"]);
    }

    #[test]
    fn a_row_behind_a_hidden_row_is_hidden_too() {
        // (Fast-forward toggle: shown with a trigger chosen, whose row shows only with Enable cheats on; here a row shown
        // with Sprint speed past 0, which shows only while Sprint is on)
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let mut d = decls();
        let mut third = d[1].clone();
        third.key = "sprint_sound".into();
        third.label = "Sprint sound".into();
        third.kind = SettingKind::Toggle;
        third.default = SettingValue::Bool(true);
        third.shown_if = Some("sprint_speed".into());
        d.push(third);
        s.declare_native("system/sprint", Version::new(1, 0, 0), &d);
        s.fire(&main, &mut st, &[]);
        let rows = s.menu().rows();
        assert!(!rows[1].shown, "Sprint off: Sprint speed hidden");
        assert!(!rows[2].shown, "behind it, though Sprint speed is 2, not 0");
        s.menu().set("system/sprint", "sprint", SettingValue::Bool(true));
        s.fire(&main, &mut st, &[]);
        let rows = s.menu().rows();
        assert!(rows[1].shown && rows[2].shown, "Sprint on: both");
    }

    #[test]
    fn a_switched_off_native_mods_rows_leave_the_menu_and_its_values_stay() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/sprint", Version::new(1, 0, 0), &decls());
        s.fire(&main, &mut st, &[]);
        assert_eq!(s.menu().rows().len(), 2);
        s.set_shown("system/sprint", false);
        s.fire(&main, &mut st, &[]);
        assert!(s.menu().rows().is_empty(), "no row of an off mod");
        assert_eq!(s.native_get(&main, &st, "system/sprint", "sprint_speed").unwrap(), SettingValue::Int(2));
        s.set_shown("system/sprint", true);
        s.fire(&main, &mut st, &[]);
        assert_eq!(s.menu().rows().len(), 2);
    }

    #[test]
    fn each_press_of_a_button_is_told_to_its_mod() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        let section = Section { tab: "debug".into(), heading: "".into(), order: 0, after: None, before: None };
        let mark = SettingDecl {
            key: "mark_position".into(),
            kind: SettingKind::Button,
            default: SettingValue::None,
            label: "Mark position".into(),
            help: "".into(),
            section,
            restart: false,
            preset_exempt: true,
            store: Store::Run,
            legacy_id: None,
            renamed_from: Vec::new(),
            shown_if: None,
            locked_by: None,
            preset_values: None,
            format: Format::PLAIN,
            native: crate::settings::NativeUse::default(),
        };
        s.declare_native("system/cheats", Version::new(1, 0, 0), &[mark]);
        let id = crate::call::ModId::new("system/cheats");
        for _ in 0..2 {
            s.menu().set("system/cheats", "mark_position", SettingValue::None);
            s.fire(&main, &mut st, &[]);
            assert_eq!(s.take_native_changes(&id), ["mark_position"], "a press, though no value changed");
        }
    }

    #[test]
    fn the_game_language_rows_choice_is_kept_by_its_code() {
        // (the row kept its place in the list, `game_language=6` for Italian, which the host reads as no language: the
        // game played in English; and a code showed as Auto)
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/interface/mod.toml"))
            .expect("the interface mod");
        let m = crate::manifest::native::parse(&toml).expect("its manifest").manifest;
        let opts = Arc::new(MemOptions::with(&[("game_language", "it")]));
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/interface", Version::new(1, 0, 0), &m.settings);
        let get = |s: &Settings, st: &Storage| s.native_get(&main, st, "system/interface", "game_language").unwrap();
        assert_eq!(get(&s, &st), SettingValue::Int(6), "Italian, by its code");
        let rows = crate::game_languages::STOCK.iter().zip(1..).map(|(code, row)| (row, *code));
        for (row, code) in rows.chain([(6, "it")]) {
            s.menu().set("system/interface", "game_language", SettingValue::Int(row));
            s.fire(&main, &mut st, &[]);
            assert_eq!(opts.line("game_language").as_deref(), Some(code));
            assert_eq!(get(&s, &st), SettingValue::Int(row));
        }
        // (Auto: none chosen; a row past the languages changes nothing)
        s.menu().set("system/interface", "game_language", SettingValue::Int(99));
        s.fire(&main, &mut st, &[]);
        assert_eq!(opts.line("game_language").as_deref(), Some("it"));
        s.menu().set("system/interface", "game_language", SettingValue::Int(0));
        s.fire(&main, &mut st, &[]);
        assert_eq!(opts.line("game_language").as_deref(), Some(""));
        assert_eq!(get(&s, &st), SettingValue::Int(0));
    }

    static RESOLUTION_OPTIONS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn resolution_mod_api_translates_between_canonical_twelfths_and_legacy_ids() {
        let _guard = RESOLUTION_OPTIONS_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/graphics/mod.toml"))
            .expect("the graphics mod");
        let parsed = crate::manifest::native::parse(&toml).expect("its manifest");
        let m = parsed.manifest;
        let graphics_mod =
            parse(b"{\"id\":\"system/graphics\",\"name\":\"Graphics\",\"version\":\"1.0.0\"}", Reader::System)
                .expect("graphics stub");
        let reader = Arc::new(
            parse(
                br#"{"id":"local/reader","name":"Reader","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","permissions":["settings.read"],"reads":["system/graphics:resolution"]}"#,
                Reader::Player,
            )
            .expect("reader manifest"),
        );

        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        let running = vec![("local/reader".to_owned(), Arc::clone(&reader))];
        s.fire(&main, &mut st, &running);

        // Unset (Dynamic default) reads as legacy 0, never the fixed manifest default index 4 (67%).
        assert_eq!(s.other_value(&st, "system/graphics", Some(&graphics_mod), "resolution").as_deref(), Some("0"));
        assert_eq!(resolution_twelfth_from(&*opts, "resolution"), 0);

        // Explicit Dynamic ("0") also reads as legacy 0.
        opts.set_line("resolution", "0");
        assert_eq!(s.other_value(&st, "system/graphics", Some(&graphics_mod), "resolution").as_deref(), Some("0"));

        // Every fixed twelfth 4..=12 maps to its exact main legacy resolution ID 1..=9.
        for (twelfth, want_legacy) in
            [(12, "1"), (9, "2"), (8, "3"), (6, "4"), (7, "5"), (4, "6"), (5, "7"), (10, "8"), (11, "9")]
        {
            opts.set_line("resolution", &twelfth.to_string());
            assert_eq!(
                s.other_value(&st, "system/graphics", Some(&graphics_mod), "resolution").as_deref(),
                Some(want_legacy),
                "twelfth {twelfth} -> legacy {want_legacy}"
            );
        }

        // Switching Dynamic ("0") -> 67% (index 4 -> twelfth 8) fires settings.readChanged with legacy 3,
        // and MenuHandle::reset returns to Dynamic ("0") firing settings.readChanged with legacy 0.
        opts.set_line("resolution", "0");
        s.menu().set("system/graphics", "resolution", SettingValue::Int(4));
        let evs = s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("resolution").as_deref(), Some("8"));
        assert!(
            evs.iter().any(|(target, ev, payload)| {
                target == "local/reader"
                    && *ev == "settings.readChanged"
                    && matches!(payload, Value::Record(fields) if fields.iter().any(|(k, v)| k == "value" && *v == Value::Json(Json::parse("3").unwrap())))
            }),
            "Dynamic -> 67% must notify readers with legacy 3: {evs:?}"
        );

        s.menu().reset("system/graphics", "resolution");
        let evs = s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("resolution").as_deref(), Some("0"));
        assert!(
            evs.iter().any(|(target, ev, payload)| {
                target == "local/reader"
                    && *ev == "settings.readChanged"
                    && matches!(payload, Value::Record(fields) if fields.iter().any(|(k, v)| k == "value" && *v == Value::Json(Json::parse("0").unwrap())))
            }),
            "reset to Dynamic must notify readers with legacy 0: {evs:?}"
        );
    }

    #[test]
    fn run_value_decodes_resolution_overrides_via_codec() {
        let _guard = RESOLUTION_OPTIONS_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let st = storage();
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/graphics/mod.toml"))
            .expect("the graphics mod");
        let m = crate::manifest::native::parse(&toml).expect("its manifest").manifest;

        for (raw, want_idx) in [("1", 8), ("3", 4), ("0", 4), ("67%", 4), ("auto", 4), ("9", 7)] {
            let opts = Arc::new(MemOptions::default());
            let raw_owned = raw.to_owned();
            let mut s = Settings::new(
                Arc::clone(&opts) as Arc<dyn OptionsFile>,
                Box::new(move |id, key| (id == "system/graphics" && key == "resolution").then(|| raw_owned.clone())),
            );
            s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
            assert_eq!(
                s.native_get(&main, &st, "system/graphics", "resolution").unwrap(),
                SettingValue::Int(want_idx),
                "resolution override {raw:?} -> choice index {want_idx}"
            );
        }

        // Effective canonical options line (--settings) takes precedence over raw LONGSHOT_SET in both run_value and mod_api_value.
        let graphics_mod =
            parse(b"{\"id\":\"system/graphics\",\"name\":\"Graphics\",\"version\":\"1.0.0\"}", Reader::System)
                .expect("graphics stub");
        let opts = Arc::new(MemOptions::with(&[("resolution", "8")]));
        let mut s = Settings::new(
            Arc::clone(&opts) as Arc<dyn OptionsFile>,
            Box::new(|id, key| (id == "system/graphics" && key == "resolution").then(|| "1".to_owned())),
        );
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        assert_eq!(s.native_get(&main, &st, "system/graphics", "resolution").unwrap(), SettingValue::Int(4));
        assert_eq!(s.other_value(&st, "system/graphics", Some(&graphics_mod), "resolution").as_deref(), Some("3"));

        // Invalid override falls back to the stored file value (50% -> index 2).
        let opts = Arc::new(MemOptions::with(&[("resolution", "6")]));
        let mut s = Settings::new(
            Arc::clone(&opts) as Arc<dyn OptionsFile>,
            Box::new(|id, key| (id == "system/graphics" && key == "resolution").then(|| "99".to_owned())),
        );
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        assert_eq!(s.native_get(&main, &st, "system/graphics", "resolution").unwrap(), SettingValue::Int(2));
    }

    #[test]
    fn run_value_decodes_upscaler_overrides_via_codec() {
        let _guard = RESOLUTION_OPTIONS_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let st = storage();
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/graphics/mod.toml"))
            .expect("the graphics mod");
        let m = crate::manifest::native::parse(&toml).expect("its manifest").manifest;

        for (raw, want_idx) in [("off-no-upscaling", 7), ("nvidia-dlaa", 1), ("6", 7), ("4", 3), ("2", 1)] {
            let opts = Arc::new(MemOptions::default());
            let raw_owned = raw.to_owned();
            let mut s = Settings::new(
                Arc::clone(&opts) as Arc<dyn OptionsFile>,
                Box::new(move |id, key| (id == "system/graphics" && key == "dlss").then(|| raw_owned.clone())),
            );
            s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
            assert_eq!(
                s.native_get(&main, &st, "system/graphics", "dlss").unwrap(),
                SettingValue::Int(want_idx),
                "upscaler override {raw:?} -> runtime index {want_idx}"
            );
        }

        // Invalid override falls back to the stored file value (Sgsr2 -> 5).
        let opts = Arc::new(MemOptions::with(&[("dlss", "5")]));
        let mut s = Settings::new(
            Arc::clone(&opts) as Arc<dyn OptionsFile>,
            Box::new(|id, key| (id == "system/graphics" && key == "dlss").then(|| "not-an-upscaler".to_owned())),
        );
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        assert_eq!(s.native_get(&main, &st, "system/graphics", "dlss").unwrap(), SettingValue::Int(5));

        // Shadowed Native AA override: effective canonical options line (--settings Off) wins over raw LONGSHOT_SET DLAA.
        let graphics_mod =
            parse(b"{\"id\":\"system/graphics\",\"name\":\"Graphics\",\"version\":\"1.0.0\"}", Reader::System)
                .expect("graphics stub");
        for raw_aa in ["2", "nvidia-dlaa"] {
            let opts = Arc::new(MemOptions::with(&[("dlss", "7"), ("resolution", "8")]));
            let raw_owned = raw_aa.to_owned();
            let mut s = Settings::new(
                Arc::clone(&opts) as Arc<dyn OptionsFile>,
                Box::new(move |id, key| (id == "system/graphics" && key == "dlss").then(|| raw_owned.clone())),
            );
            s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
            assert_eq!(s.native_get(&main, &st, "system/graphics", "dlss").unwrap(), SettingValue::Int(7));
            assert_eq!(
                s.other_value(&st, "system/graphics", Some(&graphics_mod), "dlss").as_deref(),
                Some("6"),
                "shadowed {raw_aa:?} must not mask effective Off (6)"
            );
        }

        // Player edit replacing a run override updates both other_value and settings.readChanged.
        let reader = Arc::new(
            parse(
                br#"{"id":"local/reader","name":"Reader","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","permissions":["settings.read"],"reads":["system/graphics:dlss"]}"#,
                Reader::Player,
            )
            .expect("reader manifest"),
        );
        let running = vec![("local/reader".to_owned(), reader)];
        let opts = Arc::new(MemOptions::with(&[("dlss", "1"), ("resolution", "12")]));
        let mut s = Settings::new(
            Arc::clone(&opts) as Arc<dyn OptionsFile>,
            Box::new(|id, key| (id == "system/graphics" && key == "dlss").then(|| "2".to_owned())),
        );
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        let mut st = st;
        s.fire(&main, &mut st, &running);
        s.menu().set("system/graphics", "dlss", SettingValue::Int(7));
        let evs = s.fire(&main, &mut st, &running);
        assert_eq!(s.other_value(&st, "system/graphics", Some(&graphics_mod), "dlss").as_deref(), Some("6"));
        let want_off = Value::Json(Json::parse("6").unwrap());
        assert!(
            evs.iter().any(|(_, ev, payload)| {
                *ev == "settings.readChanged"
                    && matches!(
                        payload,
                        Value::Record(fields)
                            if fields.iter().any(|(k, v)| k == "id" && *v == Value::String("dlss".into()))
                                && fields.iter().any(|(k, v)| k == "value" && *v == want_off)
                    )
            }),
            "player edit replacing run override must emit legacy 6 (Off): {evs:?}"
        );
    }

    #[test]
    fn upscaler_mod_api_translates_between_dense_engines_and_legacy_ids() {
        let _guard = RESOLUTION_OPTIONS_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut st = storage();
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/graphics/mod.toml"))
            .expect("the graphics mod");
        let m = crate::manifest::native::parse(&toml).expect("its manifest").manifest;
        let graphics_mod =
            parse(b"{\"id\":\"system/graphics\",\"name\":\"Graphics\",\"version\":\"1.0.0\"}", Reader::System)
                .expect("graphics stub");
        let reader = Arc::new(
            parse(
                br#"{"id":"local/reader","name":"Reader","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","permissions":["settings.read"],"reads":["system/graphics:dlss"]}"#,
                Reader::Player,
            )
            .expect("reader manifest"),
        );

        let opts = Arc::new(MemOptions::default());
        let mut s = Settings::new(Arc::clone(&opts) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
        s.declare_native("system/graphics", Version::new(1, 0, 0), &m.settings);
        let running = vec![("local/reader".to_owned(), Arc::clone(&reader))];
        s.fire(&main, &mut st, &running);

        // Every dense engine + resolution pair maps back to main's legacy upscaler ID 0..=10.
        for (dense, res, want_legacy) in [
            ("0", "0", "0"),
            ("1", "8", "1"),
            ("1", "12", "2"),
            ("2", "12", "3"),
            ("3", "8", "4"),
            ("3", "12", "5"),
            ("7", "8", "6"),
            ("4", "8", "7"),
            ("4", "12", "8"),
            ("5", "8", "9"),
            ("6", "8", "10"),
        ] {
            opts.set_line("dlss", dense);
            opts.set_line("resolution", res);
            assert_eq!(
                s.other_value(&st, "system/graphics", Some(&graphics_mod), "dlss").as_deref(),
                Some(want_legacy),
                "dense {dense} + res {res} -> legacy {want_legacy}"
            );
        }

        let has_dlss_event = |evs: &[(String, &str, Value)], want: &str| {
            let want_json = Value::Json(Json::parse(want).unwrap());
            evs.iter().any(|(target, ev, payload)| {
                if target != "local/reader" || *ev != "settings.readChanged" {
                    return false;
                }
                let Value::Record(fields) = payload else { return false };
                let is_dlss = fields.iter().any(|(k, v)| k == "id" && *v == Value::String("dlss".into()));
                let is_val = fields.iter().any(|(k, v)| k == "value" && *v == want_json);
                is_dlss && is_val
            })
        };

        // Switching resolution 67% -> 100% under DLSS notifies dlss readers with legacy 2 (DLAA),
        // and back to 67% notifies with legacy 1 (DLSS).
        opts.set_line("dlss", "1");
        opts.set_line("resolution", "8");
        s.menu().set("system/graphics", "resolution", SettingValue::Int(8));
        let evs = s.fire(&main, &mut st, &running);
        assert!(has_dlss_event(&evs, "2"), "DLSS 67% -> 100% must fire dlss readChanged with legacy 2 (DLAA): {evs:?}");

        s.menu().set("system/graphics", "resolution", SettingValue::Int(4));
        let evs = s.fire(&main, &mut st, &running);
        assert!(has_dlss_event(&evs, "1"), "DLSS 100% -> 67% must fire dlss readChanged with legacy 1 (DLSS): {evs:?}");

        // Queuing DLAA (2) then scaled DLSS (1) in the same settings phase resolves against post-DLAA state,
        // leaving scaled DLSS at 67% instead of sticking on DLAA (100%).
        opts.set_line("dlss", "1");
        opts.set_line("resolution", "8");
        s.fire(&main, &mut st, &running);
        s.menu().set_legacy_upscaler("system/graphics", "dlss", 2);
        s.menu().set_legacy_upscaler("system/graphics", "dlss", 1);
        s.fire(&main, &mut st, &running);
        assert_eq!(opts.line("dlss").as_deref(), Some("1"));
        assert_eq!(opts.line("resolution").as_deref(), Some("8"));
        assert_eq!(s.other_value(&st, "system/graphics", Some(&graphics_mod), "dlss").as_deref(), Some("1"));

        // Toggling Dynamic resolution directly through the host from fixed Native AA (100% -> 0 -> 100%)
        // notifies dlss readers of the 2 -> 1 -> 2 legacy ID transition.
        opts.set_line("dlss", "1");
        opts.set_line("resolution", "12");
        s.fire(&main, &mut st, &running);
        opts.set_line("resolution", "0");
        s.menu().set("system/graphics", "dynamic_resolution", SettingValue::Bool(true));
        let evs = s.fire(&main, &mut st, &running);
        assert!(has_dlss_event(&evs, "1"), "Dynamic res on from DLAA must fire legacy 1 (DLSS): {evs:?}");

        opts.set_line("resolution", "12");
        s.menu().set("system/graphics", "dynamic_resolution", SettingValue::Bool(false));
        let evs = s.fire(&main, &mut st, &running);
        assert!(has_dlss_event(&evs, "2"), "Dynamic res off back to DLAA must fire legacy 2 (DLAA): {evs:?}");
    }
}
