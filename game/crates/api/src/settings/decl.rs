//! How a setting is declared: by a mod's `mod.toml` (`settings`), a script mod's and a built-in Rust mod's alike, read
//! into a [`SettingSpec`] and made into a [`SettingDecl`] by [`decl_of`], what the settings service and the menu's rows
//! take.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use crate::manifest::setting::{SettingSpec, SettingType};

/// What a setting holds, and how the menu shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingKind {
    /// On or off.
    Toggle,
    /// One of a list, by index.
    Choice {
        /// The choices' labels, in order.
        choices: Cow<'static, [&'static str]>,
        /// Each choice's line of help under the row, or empty.
        hints: Cow<'static, [&'static str]>,
    },
    /// A whole number in a range, moved in steps.
    Slider {
        /// The lowest value.
        lo: i64,
        /// The highest value.
        hi: i64,
        /// The step.
        step: i64,
    },
    /// A number in a range.
    Number {
        /// The lowest value.
        lo: f64,
        /// The highest value.
        hi: f64,
        /// The step (0: any).
        step: f64,
    },
    /// Text, at most `max` bytes.
    Text {
        /// Its most bytes.
        max: usize,
    },
    /// A colour, `"#rrggbb"`.
    Color,
    /// A key and controller buttons.
    Keybind,
    /// A control of the Controls page (Longshot's own `system/controls`): its gamepad's two inputs and its two keys,
    /// which the host keeps (`pad_<name>`, `key_<name>`), and its Toggle column, the value (on: a press holds the
    /// button until the next press). Its value is the Toggle's, a [`SettingValue::Bool`].
    Binding {
        /// It takes gamepad inputs (the Switch's buttons, Sprint, the note rows, the HUD's); else keys alone.
        pad: bool,
        /// It has a Toggle column (the Switch's buttons but Plus and Minus, and Sprint).
        toggle: bool,
    },
    /// A button: no value, an action when pressed (the menu's "Restart", "Open folder").
    Button,
}

/// A setting's value.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    /// A toggle's.
    Bool(bool),
    /// A choice's index, or a slider's value.
    Int(i64),
    /// A number's.
    Number(f64),
    /// A text's or a colour's.
    Text(String),
    /// A keybind's: its key's name and its buttons (`None`: none).
    Keybind {
        /// The key's name (`"F6"`).
        key: Option<String>,
        /// The controller buttons (`"L+R"`).
        pad: Option<String>,
    },
    /// A button's (none).
    None,
}

/// Where a setting's value is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    /// The options file, `longshot_options.ini`, under the setting's key: the game's own settings, so a player's
    /// file reads the same as before.
    Options,
    /// The mod's own storage, global (one value for the PC).
    Global,
    /// The mod's own storage, per profile.
    Profile,
    /// The mod's own storage, per save.
    Save,
    /// Not kept: the default at every start (a Debug tab cheat row, which the menu never saved).
    Run,
}

/// Which native side reads a setting: each one named puts its field in the generated `LsSettings` snapshot
/// (`game/settings_abi.h`, made by `schema-gen` from the area mods' `mod.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reader {
    /// The renderer (`gpu/vk`), through `MkwVkRenderer.settings_apply`.
    Renderer,
    /// The host's C (`host/`), through `game_settings()`.
    Host,
}

named_enum::named_enum!(Reader { Renderer => "renderer", Host => "host" });

/// How a setting's value is written in `longshot_options.ini` and in the snapshot, when not as its whole number.
/// Every form is the one the renderer's file had, so a player's file reads the same (`game/crates/api/tests/settings_keys.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Codec {
    /// `key=<number>` (a toggle's 0 or 1; a choice's `first` plus its index).
    #[default]
    Int,
    /// `key=<w>x<h>` (`output_res=3840x2160`; `0x0` none): two fields in the snapshot, `<key>_w` and `<key>_h`.
    Size,
    /// No `key=` line: `audio_output_device_id=` and `audio_output_device_name=` (the Output device).
    Device,
    /// No `key=` line: `fullscreen_monitor_id=` and `fullscreen_monitor_name=`.
    Monitor,
    /// `microphone=<n>` and `microphone_device=<name>`.
    Mic,
    /// `gpu_device=<n>` and `gpu_device_id=<card>`.
    Gpu,
    /// The Aspect ratio: `ultrawide=1` for the monitor's own shape, `0` the game's 16:9, `2` on a shape of the Output
    /// resolution's sizes (`output::Output::aspect_shapes`), which the host reads as `!= 0`, as it did the list #2822
    /// offered. An `output_res` of a shape of its own draws that shape whatever the line says, and the row shows it.
    Aspect,
    /// Not kept: a view of another setting (Dynamic resolution of Resolution, the multiplier of Frame generation,
    /// Custom output size of Output resolution).
    View,
    /// The game's language, the player's choice (#2794): `game_language=<code>` (`pt-BR`), the value its place in
    /// the game's languages plus one, 0 none chosen (the build's language; no line written).
    Language,
    /// A text view of `output_res`'s line (Custom output size): the size typed, `WxH`, checked as the game can draw
    /// it and written as `output_res=WxH` (`""`: `0x0`, the game's own).
    OutputText,
    /// The Menu theme: `menu_theme=<line>`, a built-in theme's number (0 Modern dark, 1 Classic, 2 Modern blue) or a
    /// mod's theme's `<mod id>:<theme id>`; the value its place in the themes there are (`api::themes`).
    Theme,
    /// A control of the Controls page (`bind_<name>`): its Toggle column's `toggle_<name>=0|1` line. Its inputs'
    /// lines, `pad_<name>=` and `key_<name>=`, are the game's bindings table (`binds::Table`), written back by it.
    Binding,
    /// The ReShade preset: `key=<id>` (`off`, `user` or `<mod id>:<preset>`, [`crate::reshade`]), the value its place
    /// in the list of presets installed.
    Preset,
    /// Render resolution: canonical twelfth (`0` Dynamic or `4..=12` = `33%..=100%`) in memory and snapshot, serialized
    /// as legacy disk integer `1..=9` in `settings.toml` while accepting both `0..=9` and `"auto"` / `"33%"`..`"100%"`.
    Resolution,
    /// Upscaler: canonical dense engine (`0..=7` in `game/upscalers.toml` order) in memory and snapshot, coupled with
    /// `resolution` at external load/save boundaries so legacy `2/5/8` and `"nvidia-dlaa"` / `"amd-fsr-4-native-aa"` /
    /// `"intel-xess-native-aa"` round-trip losslessly.
    Upscaler,
}

named_enum::named_enum!(Codec {
    Int => "int",
    Size => "size",
    Device => "device",
    Monitor => "monitor",
    Mic => "mic",
    Gpu => "gpu",
    Aspect => "aspect",
    View => "view",
    Language => "language",
    OutputText => "outputText",
    Theme => "theme",
    Binding => "binding",
    Preset => "preset",
    Resolution => "resolution",
    Upscaler => "upscaler",
});

impl Codec {
    /// Whether the setting has a `key=` line of its own (Device and Monitor write their id and name lines alone;
    /// View and Language none).
    #[must_use]
    pub fn has_line(self) -> bool {
        !matches!(
            self,
            Codec::Device | Codec::Monitor | Codec::View | Codec::Language | Codec::OutputText | Codec::Binding
        )
    }

    /// The options file's line a binding's value is kept in (`bind_a`: `toggle_a`), `None` for another codec's.
    #[must_use]
    pub fn binding_line(self, key: &str) -> Option<String> {
        (self == Codec::Binding).then(|| format!("toggle_{}", key.strip_prefix("bind_").unwrap_or(key)))
    }
}

/// The capabilities a declaration may name in `"needs"` and `"choiceNeeds"`: what the renderer alone knows of this
/// PC (`LsCapabilities`, game/settings_abi.h), and the host's.
pub const CAPABILITIES: &[&str] = &[
    "dlss",
    "fsr3",
    "fsr4",
    "xess",
    "dlssFg",
    "builtinFg",
    "fsr3Fg",
    "framegen",
    "hdr",
    "reflex",
    "antiLag",
    "intel",
    "presentQueue",
    "gyro",
    "nfc",
    "microphone",
    "laptop",
    "fsr4Lite",
    "dlss5",
    "dlss5Model",
    "simTurf",
    "sgsr2",
    "rayTracing",
    "vrs",
    "fsr4Fg",
];

/// The capabilities' numbers a declaration's values may stop at (`"choiceTop"`): `fgMakerMost`, the most frames the
/// active frame generation maker makes here (`LsCapabilities.fg_maker_most`), its multiplier's top one more (0: no cap);
/// `displayHzTarget`, the highest Visual FPS target stop at or below `LsCapabilities.refresh_mhz` (0: no cap).
pub const CHOICE_TOPS: &[&str] = &["fgMakerMost", "displayHzTarget"];

/// The top `"choiceTop"`'s capability `name` puts on a setting's values, from the capabilities' `fg_maker_most` and
/// `refresh_mhz`; `None` for no cap.
#[must_use]
pub fn choice_top(name: &str, fg_maker_most: i64, refresh_mhz: u32) -> Option<i64> {
    match name {
        "fgMakerMost" if fg_maker_most > 0 => Some((fg_maker_most + 1).clamp(2, 8)),
        "displayHzTarget" if refresh_mhz > 0 => {
            let hz = refresh_mhz.saturating_add(500) / 1000;
            Some(match hz {
                120.. => 4,
                90.. => 3,
                72.. => 2,
                60.. => 1,
                _ => 0,
            })
        }
        _ => None,
    }
}

/// The lists a declaration may take its choices from (`"choicesFrom"`), after its own fixed `options`.
pub const CHOICE_LISTS: &[&str] = &[
    "outputSizes",
    "aspects",
    "monitors",
    "gpus",
    "audioOutputs",
    "microphones",
    "reshadeFiles",
    "reshadePresets",
    "menuLanguages",
    "menuThemes",
    "gameLanguages",
    "nfcTags",
];

/// A named value a slider offers beside its own scale (`"presets"`): the menu lists them in a dropdown with a Custom
/// after them, and shows the slider's field under it while the value is none of them (Custom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    /// Its text (a translation key, as an option's label).
    pub label: String,
    /// The slider's value it stands for.
    pub value: i64,
    /// Its line of help, `""` for none.
    pub hint: String,
}

/// What Longshot's own area mods (`system/graphics`, `system/audio`, ...) say of a setting beyond any mod's fields:
/// who reads it natively, what it needs of the PC, how it is written. Empty for every other mod's setting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NativeUse {
    /// The native sides that read it (`"abi"`), each a field in the snapshot.
    pub abi: Vec<Reader>,
    /// A capability its row needs to be shown at all (`"needs"`: [`CAPABILITIES`]).
    pub needs: Option<String>,
    /// A choice's capability per option (`"choiceNeeds"`, `""` always offered): an option whose capability is
    /// missing is greyed, with its reason.
    pub choice_needs: Vec<String>,
    /// The list its choices continue with after its own `options` (`"choicesFrom"`: [`CHOICE_LISTS`]).
    pub choices_from: Option<String>,
    /// How it is written ([`Codec`]).
    pub codec: Codec,
    /// A choice's first value as the file and the snapshot hold it (`"first"`): the value is `first` plus the index
    /// (Menu size's 1 to 3, Frame rate cap's -2 for 45).
    pub first: i64,
    /// `shownIf`'s values that show the row (`"shownIn"`), when not every one but 0 (HDR's tone mapper: `[2]`).
    pub shown_in: Vec<i64>,
    /// What a button's press does, for a prompt (`"verb"`: `"Save"`).
    pub verb: Option<String>,
    /// The question asked before a button acts (`"confirm"`).
    pub confirm: Option<String>,
    /// A button's list (`"picks"`): a choice setting of the mod, drawn as a page of one button an option; a press there
    /// sets the choice to it, then presses the button.
    pub picks: Option<String>,
    /// The headings of a choice's options on a picking button's page (`"headings"`): each a title and the first option
    /// under it, in order.
    pub headings: Vec<(String, i64)>,
    /// A button whose press closes the Insert menu first (`"closesMenu"`): what it opens is shown over the game.
    pub closes_menu: bool,
    /// A choice held at its ends, as a slider (`"stopsAtEnds"`).
    pub stops_at_ends: bool,
    /// A slider that goes round past its ends (`"wraps"`).
    pub wraps: bool,
    /// A heavy slider, set when its drag ends (`"commitOnRelease"`).
    pub commit_on_release: bool,
    /// A choice's values shown but never picked (`"notPickable"`: Layout preset's Custom, which the inputs make): the
    /// arrows pass them and a set is refused.
    pub not_pickable: Vec<i64>,
    /// A choice's options in the order its list shows them (`"shownOrder"`: each option's index once); empty, as declared.
    /// Only the list's order: the values, the saved settings and what names them by index stay as they are.
    pub shown_order: Vec<i64>,
    /// A slider's named values (`"presets"`), in the order the menu lists them; empty for none. With them the slider
    /// is a choice of them and Custom, whose own value is the slider's number: one setting, no companion.
    pub presets: Vec<Preset>,
    /// A slider that was a choice (`"legacyChoice"`): its id before, and each of that choice's options as its label and
    /// the slider's value it meant, in the choice's order. A value kept under the old id (an option's index in the
    /// options file, its name in the settings file) and none under this one is read as that option's number.
    pub legacy_choice: Option<(String, Vec<(String, i64)>)>,
    /// The capability whose number its values stop at (`"choiceTop"`: [`CHOICE_TOPS`], [`choice_top`]).
    pub choice_top: Option<String>,
    /// No row anywhere (`"hidden"`): a setting the game or a native side keeps for itself (Auto (this PC)'s
    /// fingerprint, the memory budget) or a developer's choice that was an environment switch. Kept, listed
    /// (`--list-settings`) and set for a run (`LONGSHOT_SET`, `--set`) like any other; never in the menu or a mod's page.
    pub hidden: bool,
    /// The environment switch that sets it for a run (`"switch"`: `RX_VK_...`, `HOS_...`, in the game's process
    /// environment, which the builder makes with `longshot_env.txt` resolved), as `LONGSHOT_SET` would ([`switch_value`]); `gpu/vk/switches.def`'s `SETTING` row names it.
    pub switch: Option<String>,
    /// A choice's switch value per option (`"switchValues"`, `""` for an option no value gives, `a|b` for several spellings, `<empty>` for an empty value, `*` for any value no option names): with none, a choice
    /// of Auto, Off, On takes a switch's off (`0`, `off`, `false`, `no`) as Off and any other value as On, and any
    /// other choice its option's index.
    pub switch_values: Vec<String>,
    /// Added to a slider's switch value (`"switchAdd"`): 1 where the setting's 0 is Auto and the switch's 0 a value.
    pub switch_add: i64,
    /// A slider's switch value multiplied by this before `switch_add` (`"switchScale"`, 1 unless given): a switch in
    /// milliseconds for a setting in microseconds (1000), a fraction for a percent (100), a negative one (-100).
    pub switch_scale: Option<i64>,
    /// Its line by the facts now (`"hintWhen"`, [`super::when`]): the first rule that holds, over its own.
    pub hint_when: Vec<super::when::Rule>,
    /// Its value's text by the facts now (`"textWhen"`): the first rule that holds, over its own.
    pub text_when: Vec<super::when::Rule>,
    /// A note beside each of a choice's values (`"noteWhen"`): the first rule that holds with `value` that value, `""`
    /// none (the Render resolution row's `1920x1080`). The row's state gives them as `notes`.
    pub note_when: Vec<super::when::Rule>,
    /// Why it is locked by the facts now (`"lockedWhen"`): the first rule that holds, over its mod's reason.
    pub locked_when: Vec<super::when::Rule>,
    /// Its row hidden while this holds (`"hideWhen"`).
    pub hide_when: Option<super::when::Expr>,
    /// The fact its row shows as its value (`"valueFrom"`), when that has one: a view of others.
    pub value_from: Option<String>,
    /// A restart applies it while this holds, whatever its value (`"restartWhen"`: the renderer says so).
    pub restart_when: Option<super::when::Expr>,
    /// Its name in the restart question, when not its label (`"restartLabel"`).
    pub restart_label: Option<String>,
}

/// The value, as an options-file line writes it, that environment switch text `text` gives setting `d`
/// ([`NativeUse::switch`]); `Err` says why it gives none. A toggle's off and a choice of Auto, Off, On's Off are the
/// switches' one rule's ([`host_sys::paths::switch_value_off`]).
#[cfg(feature = "runtime")]
pub fn switch_value(d: &SettingDecl, text: &str) -> Result<String, String> {
    use host_sys::paths::switch_value_off as switch_off;
    let t = text.trim();
    let n = &d.native;
    match &d.kind {
        SettingKind::Toggle => Ok(if switch_off(t) { "0" } else { "1" }.to_owned()),
        SettingKind::Choice { choices, .. } => {
            let index = if !n.switch_values.is_empty() {
                // A choice that names `<empty>` is the Intel compatibility alias, read as the host's old parser did (spaces
                // and tabs off the front, spaces, tabs and line ends off the back; the text `<empty>` itself is no empty
                // value); every other choice keeps `str::trim`.
                let legacy = n.switch_values.iter().any(|v| v.split('|').any(|w| w == "<empty>"));
                let t = if legacy {
                    text.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r', '\n'])
                } else {
                    t
                };
                let spelled = |v: &String, f: &dyn Fn(&str) -> bool| v.split('|').any(f);
                n.switch_values
                    .iter()
                    .position(|v| {
                        spelled(v, &|w| {
                            if t.is_empty() { w == "<empty>" } else { w != "<empty>" && w.eq_ignore_ascii_case(t) }
                        })
                    })
                    .or_else(|| n.switch_values.iter().position(|v| spelled(v, &|w| w == "*")))
            } else if choices.len() == 3 && choices[0] == "Auto" && choices[1] == "Off" && choices[2] == "On" {
                Some(if switch_off(t) { 1 } else { 2 })
            } else {
                t.parse::<usize>().ok().filter(|i| *i < choices.len())
            };
            let i = index.ok_or_else(|| format!("\"{t}\" is none of its values"))?;
            Ok(n.saved(i64::try_from(i).unwrap_or(0)).to_string())
        }
        SettingKind::Slider { lo, hi, .. } => {
            let scale = n.switch_scale.unwrap_or(1);
            let x = t.parse::<f64>().map_err(|_| format!("\"{t}\" is no number"))?;
            #[allow(clippy::cast_precision_loss)]
            let scaled = x * scale as f64;
            if !scaled.is_finite() || (scaled - scaled.round()).abs() > 1e-6 || scaled.abs() > 1e15 {
                return Err(format!("\"{t}\" is not a whole number of its unit (x{scale})"));
            }
            #[allow(clippy::cast_possible_truncation)]
            let v = (scaled.round() as i64).saturating_add(n.switch_add);
            if v < *lo || v > *hi {
                return Err(format!("{v} is outside {lo} to {hi}"));
            }
            Ok(v.to_string())
        }
        SettingKind::Number { lo, hi, .. } => {
            let v = t.parse::<f64>().map_err(|_| format!("\"{t}\" is no number"))?;
            if !(v >= *lo && v <= *hi) {
                return Err(format!("{v} is outside {lo} to {hi}"));
            }
            Ok(v.to_string())
        }
        SettingKind::Text { max } if t.len() <= *max => Ok(t.to_owned()),
        SettingKind::Text { max } => Err(format!("longer than {max} bytes")),
        _ => Err("a switch sets a toggle, a choice, a slider, a number or a text".into()),
    }
}

impl NativeUse {
    /// The value the file and the snapshot hold for the game's `v` (a choice's index, a toggle's 0 or 1).
    #[must_use]
    pub fn saved(&self, v: i64) -> i64 {
        v.saturating_add(self.first)
    }

    /// The game's value for the file's or the snapshot's `n`.
    #[must_use]
    pub fn read(&self, n: i64) -> i64 {
        n.saturating_sub(self.first)
    }
}

/// How a slider's or a number's value reads on its row: `"50%"`, or the default's own text (`"100% (original)"`).
#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    /// Its unit, right after the number (`"%"`), or empty.
    pub unit: Cow<'static, str>,
    /// The default value's own text, over the number and its unit, when given.
    pub default_text: Option<Cow<'static, str>>,
    /// The value shown times this (`"displayScale"`: `0.1` shows `40` as `4.0`), `None` as it is.
    pub scale: Option<f64>,
}

impl Format {
    /// The number alone.
    pub const PLAIN: Self = Self { unit: Cow::Borrowed(""), default_text: None, scale: None };
    /// The number and `%`.
    pub const PERCENT: Self = Self { unit: Cow::Borrowed("%"), default_text: None, scale: None };

    /// A percentage whose default reads `text` (`"100% (original)"`).
    #[must_use]
    pub const fn percent_with_default(text: &'static str) -> Self {
        Self { unit: Cow::Borrowed("%"), default_text: Some(Cow::Borrowed(text)), scale: None }
    }

    /// The number of a value as its row writes it, before its unit: times its scale with the scale's decimals
    /// (`"4.0"`), else as `%g` would (`"40"`, `"0.5"`).
    #[must_use]
    pub fn number(&self, value: f64) -> String {
        self.scale
            .and_then(|k| crate::manifest::setting::scaled_text(value, k))
            .unwrap_or_else(|| crate::json::printf_g(value, 6))
    }

    /// The row's text of `value`: [`Self::number`] with its unit, or the default's own text when it is the default.
    #[must_use]
    pub fn value_text(&self, value: f64, is_default: bool) -> String {
        self.text(&self.number(value), is_default)
    }

    /// The row's text for a number already written out (`"50"`): with its unit, or the default's own text when it is
    /// the default.
    #[must_use]
    pub fn text(&self, number: &str, is_default: bool) -> String {
        match &self.default_text {
            Some(t) if is_default => t.to_string(),
            _ => format!("{number}{}", self.unit),
        }
    }
}

impl Default for Format {
    fn default() -> Self {
        Self::PLAIN
    }
}

/// Where a setting's row goes in the menu: its tab and its section (a heading), and its place among the rows there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The tab (`"gameplay"`, `"controls"`, `"graphics"`), or `"mods"` for a mod's own page.
    pub tab: Cow<'static, str>,
    /// The heading's key (`"accessibility"`), or empty for the tab's top.
    pub heading: Cow<'static, str>,
    /// The row's order among its neighbours (lower first).
    pub order: i32,
    /// A row it goes after (by key), when given.
    pub after: Option<Cow<'static, str>>,
    /// A row it goes before (by key), when given.
    pub before: Option<Cow<'static, str>>,
}

/// One declared setting.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingDecl {
    /// Its key: the line in `longshot_options.ini` for [`Store::Options`] (never changed: players' files and
    /// `game/crates/api/tests/settings_keys.rs`'s FROZEN hold it), else its id in `mod.toml`.
    pub key: Cow<'static, str>,
    /// What it holds.
    pub kind: SettingKind,
    /// Its value until the player sets one.
    pub default: SettingValue,
    /// The row's label.
    pub label: Cow<'static, str>,
    /// The row's help text.
    pub help: Cow<'static, str>,
    /// Where its row goes.
    pub section: Section,
    /// A change takes effect at the next start.
    pub restart: bool,
    /// Quality presets leave it alone.
    pub preset_exempt: bool,
    /// Where its value is kept.
    pub store: Store,
    /// The old `HOS_OPT_*` number, kept only so an input movie that recorded a change of it by number replays.
    pub legacy_id: Option<u16>,
    /// Its keys before (the declaration's `renamedFrom`, newest first): a value under one and none under its key is
    /// read as its own, and saved under its key.
    pub renamed_from: Vec<String>,
    /// The row is shown only while this other setting is not 0 / off: one of the mod's own by its key, or another
    /// system mod's as `system/<name>:<key>`.
    pub shown_if: Option<Cow<'static, str>>,
    /// The row locked while another setting is on (`"lockedBy"`: [`crate::manifest::setting::LockedBy`]).
    pub locked_by: Option<crate::manifest::setting::LockedBy>,
    /// The row locked at a preset's value while that preset is chosen (`"presetValues"`:
    /// [`crate::manifest::setting::PresetValues`]).
    pub preset_values: Option<crate::manifest::setting::PresetValues>,
    /// How a slider's or a number's value reads on its row (no effect on other kinds).
    pub format: Format,
    /// What Longshot's own area mods say of it (empty for any other mod's).
    pub native: NativeUse,
}

/// A text kept for as long as the game runs, once whatever its number of uses: a choice's labels and hints are the
/// menu's `&'static` ones, and a script mod declares its settings again at each start (a reload).
pub(crate) fn interned(text: &str) -> &'static str {
    static TEXTS: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut set = TEXTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(t) = set.get(text) {
        return t;
    }
    let t: &'static str = Box::leak(text.to_owned().into_boxed_str());
    set.insert(t);
    t
}

/// The row a mod's tab holds when its setting names no place: the Mods tab's page of the mod.
#[must_use]
pub fn own_page() -> Section {
    Section { tab: Cow::Borrowed("mods"), heading: Cow::Borrowed(""), order: 0, after: None, before: None }
}

/// Whether a slider of these bounds and step is one of whole numbers, the menu's slider ([`SettingKind::Slider`]); else
/// it is a number ([`SettingKind::Number`]).
#[must_use]
pub fn whole_slider(min: f64, max: f64, step: f64) -> bool {
    [min, max, step].iter().all(|v| v.fract() == 0.0 && v.abs() < 9e15)
}

/// A setting as `mod.toml` declares it (read and checked: [`crate::manifest::setting::read`]), as the settings service
/// and the menu's rows take it. A slider of whole numbers is the menu's slider; one with a step that is not whole, a
/// number.
#[must_use]
pub fn decl_of(s: &SettingSpec) -> SettingDecl {
    let num = |v: &serde_json::Value| v.as_f64().unwrap_or(0.0);
    #[allow(clippy::cast_possible_truncation, reason = "whole numbers of at most 9e15, checked")]
    let (kind, default, unit) = match &s.kind {
        SettingType::Toggle => (SettingKind::Toggle, SettingValue::Bool(s.default.as_bool().unwrap_or(false)), None),
        SettingType::Choice { options } => (
            SettingKind::Choice {
                choices: Cow::Owned(options.iter().map(|o| interned(o)).collect()),
                hints: Cow::Owned(s.hints.iter().map(|h| interned(h)).collect()),
            },
            SettingValue::Int(num(&s.default) as i64),
            None,
        ),
        SettingType::Slider { min, max, step, unit } if whole_slider(*min, *max, *step) => (
            SettingKind::Slider { lo: *min as i64, hi: *max as i64, step: *step as i64 },
            SettingValue::Int(num(&s.default) as i64),
            unit.as_deref(),
        ),
        SettingType::Slider { min, max, step, unit } => (
            SettingKind::Number { lo: *min, hi: *max, step: *step },
            SettingValue::Number(num(&s.default)),
            unit.as_deref(),
        ),
        SettingType::Number { min, max, step, unit } => (
            SettingKind::Number { lo: min.unwrap_or(f64::MIN), hi: max.unwrap_or(f64::MAX), step: *step },
            SettingValue::Number(num(&s.default)),
            unit.as_deref(),
        ),
        SettingType::Text { max_length, .. } => (
            SettingKind::Text { max: *max_length },
            SettingValue::Text(s.default.as_str().unwrap_or("").to_owned()),
            None,
        ),
        SettingType::Color => {
            (SettingKind::Color, SettingValue::Text(s.default.as_str().unwrap_or("#ffffff").to_owned()), None)
        }
        SettingType::Keybind => {
            let part = |k: &str| s.default.get(k).and_then(serde_json::Value::as_str).map(str::to_owned);
            (SettingKind::Keybind, SettingValue::Keybind { key: part("key"), pad: part("pad") }, None)
        }
        SettingType::Button => (SettingKind::Button, SettingValue::None, None),
        SettingType::Binding { pad, toggle } => (
            SettingKind::Binding { pad: *pad, toggle: *toggle },
            SettingValue::Bool(s.default.as_bool().unwrap_or(false)),
            None,
        ),
    };
    SettingDecl {
        key: Cow::Owned(s.id.clone()),
        kind,
        default,
        label: Cow::Owned(s.label.clone()),
        help: Cow::Owned(s.help.clone().unwrap_or_default()),
        section: s.place.clone().unwrap_or_else(own_page),
        restart: s.restart,
        preset_exempt: s.preset_exempt,
        store: s.store,
        legacy_id: s.legacy_id,
        renamed_from: s.renamed_from.clone(),
        shown_if: s.shown_if.clone().map(Cow::Owned),
        locked_by: s.locked_by.clone(),
        preset_values: s.preset_values.clone(),
        format: Format {
            unit: Cow::Owned(unit.unwrap_or("").to_owned()),
            default_text: s.default_text.clone().map(Cow::Owned),
            scale: s.display_scale,
        },
        native: s.native.clone(),
    }
}

/// A choice's label as the player's settings file names it: lower case, each run of other characters than letters and
/// digits one `-` (`"Auto (this PC)"`: `auto-this-pc`; `"2x"`: `2x`). The game's `settings.toml` and the mod tool's
/// writes of it alike.
#[must_use]
pub fn choice_name(label: &str) -> String {
    let mut out = String::new();
    for c in label.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

impl SettingDecl {
    /// A choice setting's names in the player's settings file ([`choice_name`]), `None` when it keeps a number (its
    /// list from the PC, a number the host reads as it is (the Aspect ratio), or names that are not each one's own: two
    /// alike, an empty one, one that reads as a number).
    #[must_use]
    pub fn choice_names(&self) -> Option<Vec<String>> {
        let SettingKind::Choice { choices, .. } = &self.kind else { return None };
        // (the Aspect ratio's value is the host's number, 0 or not: its shapes, 2 on, are the list's of the moment)
        if self.native.choices_from.is_some() || matches!(self.native.codec, Codec::Aspect) {
            return None;
        }
        let names: Vec<String> = choices.iter().map(|c| choice_name(c)).collect();
        let own = names.iter().enumerate().all(|(i, n)| {
            !n.is_empty()
                && n.parse::<i64>().is_err()
                && !names[..i].contains(n)
                && !matches!(n.as_str(), "true" | "false")
        });
        own.then_some(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifests_setting_is_the_menus_row() {
        let read = |j: serde_json::Value| crate::manifest::setting::read(&j, true).unwrap();
        let d = decl_of(&read(serde_json::json!({
            "id": "crt_filter", "type": "choice", "label": "CRT filter", "options": ["Off", "On"], "default": 1,
            "store": "options", "presetExempt": true, "hints": ["None.", "One."], "shownIf": "system/x:y",
            "place": { "tab": "graphics", "section": "screen", "after": "fullscreen_monitor", "order": 30 }
        })));
        assert_eq!((d.key.as_ref(), d.store, d.preset_exempt), ("crt_filter", Store::Options, true));
        assert_eq!(d.default, SettingValue::Int(1));
        assert!(matches!(&d.kind, SettingKind::Choice { choices, hints } if choices[1] == "On" && hints[0] == "None."));
        assert_eq!((d.section.tab.as_ref(), d.section.heading.as_ref(), d.section.order), ("graphics", "screen", 30));
        assert_eq!(d.shown_if.as_deref(), Some("system/x:y"));
        let fov = decl_of(&read(serde_json::json!({
            "id": "fov", "type": "slider", "label": "FOV", "min": 50, "max": 150, "step": 5, "default": 100,
            "unit": "%", "defaultText": "100% (original)", "legacyId": 51
        })));
        assert_eq!(
            (fov.kind, fov.default, fov.legacy_id),
            (SettingKind::Slider { lo: 50, hi: 150, step: 5 }, SettingValue::Int(100), Some(51))
        );
        assert_eq!((fov.store, fov.section.tab.as_ref()), (Store::Profile, "mods"), "its scope's, on its own page");
        assert_eq!(fov.format.text("100", true), "100% (original)");
        let half = decl_of(&read(serde_json::json!({ "id": "h", "type": "slider", "label": "H", "min": 0, "max": 1,
                                                     "step": 0.5 })));
        assert_eq!(half.kind, SettingKind::Number { lo: 0.0, hi: 1.0, step: 0.5 }, "a step that is not whole");
        assert!(std::ptr::eq(interned("Off"), interned("Off")), "a label kept once");
    }

    #[test]
    fn display_hz_target_choice_top() {
        assert_eq!(choice_top("displayHzTarget", 0, 0), None);
        assert_eq!(choice_top("displayHzTarget", 0, 40_000), Some(0));
        assert_eq!(choice_top("displayHzTarget", 0, 59_940), Some(1));
        assert_eq!(choice_top("displayHzTarget", 0, 60_000), Some(1));
        assert_eq!(choice_top("displayHzTarget", 0, 71_499), Some(1));
        assert_eq!(choice_top("displayHzTarget", 0, 71_999), Some(2));
        assert_eq!(choice_top("displayHzTarget", 0, 72_000), Some(2));
        assert_eq!(choice_top("displayHzTarget", 0, 89_500), Some(3));
        assert_eq!(choice_top("displayHzTarget", 0, 119_500), Some(4));
        assert_eq!(choice_top("displayHzTarget", 0, 144_000), Some(4));
        assert_eq!(choice_top("fgMakerMost", 0, 120_000), None);
        assert_eq!(choice_top("fgMakerMost", 1, 120_000), Some(2));
    }

    #[test]
    fn a_format_writes_the_unit_or_the_defaults_own_text() {
        assert_eq!(Format::PLAIN.text("40", true), "40");
        assert_eq!(Format::PERCENT.text("40", false), "40%");
        let fov = Format::percent_with_default("100% (original)");
        assert_eq!(fov.text("100", true), "100% (original)");
        assert_eq!(fov.text("120", false), "120%");
    }

    #[test]
    fn every_upscaler_spec_cap_is_in_capabilities() {
        for spec in host_sys::upscaler_spec::UPSCALER_SPECS {
            if let Some(cap) = spec.cap {
                assert!(
                    CAPABILITIES.contains(&cap),
                    "upscaler {} cap {cap:?} is missing from decl::CAPABILITIES",
                    spec.id
                );
            }
        }
    }
}
