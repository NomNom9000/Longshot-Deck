//! The facts a row's data reads ([`super::when`]): the names its `hintWhen`, `textWhen`, `lockedWhen`, `hideWhen`,
//! `valueFrom` and `restartWhen` may use, and what each is now. One table: [`name_value`] gives a name's value,
//! [`COMPUTED`] the computed facts with the names each reads (so a row's dependencies follow from its data).
//!
//! - `value`: the row's own value (as the options file holds it: a choice's `first` plus its index).
//! - `<key>`: another setting's value, by its key (a preset's row with none: its Default).
//! - `status.<field>`: the renderer's status ([`STATUS`]); 0 with no renderer.
//! - `caps`: 1 once the renderer gave its capabilities; `caps.<capability>`: 1 when this PC has it (`CAP_NAMES`).
//! - `env.<NAME>`: 1 when the environment variable is set.
//! - `os.windows`: 1 on Windows, where a letter key is the keyboard layout's letter (elsewhere the key at its place).
//! - `start.dynamicResolution`: the start's; `start.known`: 1 once the start's values came. `start.laptopApplied`:
//!   always 0 (the button it told of is gone; kept for the declarations that name it).
//! - `gyro`: the motion controls' gyroscope (2 one found, 1 the pad has none, 0 no controller).
//! - `missing`: the row's chosen device is not connected (a device list's row).
//! - `render.w`, `render.h`: the 3D's size the renderer draws at Render resolution value `value` (0 at Auto).
//! - `drsMin.w`, `drsMin.h`: the same at Dynamic res. min.'s choice `value`.
//! - the computed facts of [`COMPUTED`].

use host_sys::settings_link::{LsCapabilities, LsRendererStatus, c_text};
use serde_json::{Value as J, json};

use super::when::{Names, Val};
use super::{dlss5, ray_tracing, sim_turf};

/// The renderer's status fields a row may read, by name.
pub const STATUS: &[&str] = &[
    "vibration",
    "pipelineList",
    "gyroCalibration",
    "fgMaker",
    "fgUnavailable",
    "fgSkip",
    "fgMost",
    "fgBits",
    "fgRunning",
    "fgThrough",
    "dlssWhy",
    "hdrSdrWhy",
    "nfcScan",
    "nfcScanName",
    "rowBits",
    "dlssEnvPreset",
    "micTesting",
];

/// Dynamic res. min.'s choices (33%, 42%, 50%, 58%, 67%, 75%) in twelfths of the output.
pub const DRS_MIN_TWELFTHS: [u32; 6] = [4, 5, 6, 7, 8, 9];

/// Dynamic res. min. `hintWhen` template when the saved floor is unsupported by the active upscaler.
pub const DRS_MIN_CLAMPED_HINT: &str =
    "Saved %d%% -> %d%% on %s. Your saved %d%% returns when you switch back to an upscaler that supports it.";

/// The computed facts: each a value worked out from others, with the names it reads (its row's dependencies).
/// `"dlss5_*"` stands for every row of DLSS 5's preset, `"sim_turf_*"` for every row of the turf's, `"rt_*"` for every row of
/// the Ray tracing preset's.
pub const COMPUTED: &[(&str, &[&str])] = &[
    // (Frame generation as it runs: while a change of it waits for a restart (the replay's queue's priority follows
    // it), the start's; else the row's)
    ("fg.running", &["status.fgBits", "status.fgRunning", "frame_generation"]),
    // (Frame generation by as it runs: RX_VK_FSR4_FG=1 forces 3 regardless of saved value; otherwise keeps saved choice)
    ("framegen.by", &["value", "caps.fsr4Fg"]),
    // (1 when RX_VK_FSR4_FG=1 forces FSR 4 FG over Frame generation by: LsCapabilities.framegen_by_fixed == 2)
    ("framegen.fsr4Forced", &["caps.fsr4Fg"]),
    // (RX_VK_DLSS_PRESET's letter, a string)
    ("dlss.envPresetLetter", &["status.dlssEnvPreset"]),
    // (the Aspect ratio's monitor's shape (value 1) against 16:9: 2 wider, 3 narrower, 4 16:9, 0 not known or the
    // game's 16:9)
    ("aspect.compare", &["value"]),
    // (the Output resolution's listed size: 1 Custom, 2 the screen's own, 3 the reduced one, 4 larger than the
    // screen, 5 smaller, 0 none)
    ("output.compare", &["value"]),
    // (DLSS 5's preset by its rows: 0 Default, 1 Custom)
    ("dlss5.preset", &["dlss5_*"]),
    // (why DLSS 5's preset waits: no Custom set kept; "" not)
    ("dlss5.noCustom", &["dlss5_*", "dlss5_custom"]),
    // (the turf's preset by its rows, sim_turf::CUSTOM for none)
    ("view.tier", &["quality_preset", "memory_budget", "view_distance_preset"]),
    (
        "view.custom",
        &["lod_distance", "foliage_distance", "ground_detail_distance", "grass_distance", "shadow_distance"],
    ),
    ("simTurf.preset", &["sim_turf_*", "sim_turf_actor_preset"]),
    (
        "turf.density",
        &["sim_turf_*", "sim_turf_actor_preset", "quality_preset", "memory_budget", "view_distance_preset"],
    ),
    (
        "turf.distance",
        &["sim_turf_*", "sim_turf_actor_preset", "quality_preset", "memory_budget", "view_distance_preset"],
    ),
    ("turf.fade", &["sim_turf_*", "sim_turf_actor_preset", "quality_preset", "memory_budget", "view_distance_preset"]),
    // (the Ray tracing preset by its rows, ray_tracing::CUSTOM for none)
    ("rayTracing.preset", &["rt_*"]),
    // (the 3D's width and height at Render resolution value `value` under the Upscaler now, at the picture shown:
    // computed from LsRendererStatus.picture_size + running_upscaler, 0 at Auto or a value past the row.
    // Note: settings_push.rs hashes LsRendererStatus.running_upscaler into Fact::PictureSize ("status.pictureSize"),
    // so any running_upscaler change invalidates render.* and drsMin.* without a separate fact key.)
    ("render.w", &["value", "status.pictureSize", "dlss"]),
    ("render.h", &["value", "status.pictureSize", "dlss"]),
    // (the 3D's size at Dynamic res. min.'s choice `value`: its share (DRS_MIN_TWELFTHS) of the 100% size, as Dynamic
    // resolution draws it under the Upscaler, not snapped to the fixed ladder)
    ("drsMin.w", &["value", "status.pictureSize", "dlss"]),
    ("drsMin.h", &["value", "status.pictureSize", "dlss"]),
    // (1 when Dynamic res. min.'s saved floor is clamped by the running upscaler, its structured hint text, and
    // whether the running upscaler offers the 42% stop so the 33% hint references 42% vs 50% accurately)
    ("drsMin.clamped", &["value", "status.pictureSize", "dlss"]),
    ("drsMin.clampedHint", &["value", "status.pictureSize", "dlss"]),
    ("drsMin.has42", &["status.pictureSize", "dlss"]),
    // (1 when the active upscaler supports neural rendering, from UpscalerSpec)
    ("upscaler.supportsNr", &["dlss"]),
    // (a text: the row's own line with why DLSS, FSR 4 and XeSS are not offered, each after it)
    ("upscalers.whyLine", &["value", "status.rowBits", "caps.fsr3", "caps.sgsr2"]),
    // (Visual FPS target's Display Hz (N) choice text from capabilities refresh_mhz)
    ("framegen.displayHzChoice", &[]),
    // (live display-aware framegen UX hint for Frame generation and Visual FPS target)
    (
        "framegen.uxHint",
        &[
            "frame_generation",
            "frame_generation_multiplier",
            "frame_generation_target",
            "frame_rate_cap",
            "frame_rate_cap_custom",
        ],
    ),
    // (live display- and handheld-aware framegen UX hint for Game frame rate cap)
    (
        "framegen.capHint",
        &[
            "frame_generation",
            "frame_generation_multiplier",
            "frame_generation_target",
            "frame_rate_cap",
            "frame_rate_cap_custom",
            "status.rowBits",
        ],
    ),
    // (two-line cadence bar + live framegen UX hint for Frame generation multiplier, after MFG Unlocker's line)
    (
        "framegen.multiplierHint",
        &[
            "value",
            "status.fgMaker",
            "status.rowBits",
            "status.fgUnavailable",
            "frame_generation",
            "frame_generation_by",
            "frame_generation_multiplier",
            "frame_generation_target",
            "frame_rate_cap",
            "frame_rate_cap_custom",
        ],
    ),
];

/// The names `name` stands for when the dependencies are worked out: a computed fact's inputs (its wildcards
/// expanded), else itself.
#[must_use]
pub fn inputs(name: &str) -> Vec<String> {
    let Some((_, ins)) = COMPUTED.iter().find(|(n, _)| *n == name) else { return vec![name.to_owned()] };
    ins.iter()
        .flat_map(|i| match *i {
            "dlss5_*" => dlss5::ROWS.iter().map(|r| r.key.to_owned()).collect::<Vec<_>>(),
            "sim_turf_*" => sim_turf::ROWS.iter().map(|k| (*k).to_owned()).collect(),
            "rt_*" => ray_tracing::ROWS.iter().map(|k| (*k).to_owned()).collect(),
            i => vec![i.to_owned()],
        })
        .collect()
}

/// Whether `name` is a fact this table knows (else it is read as a setting's key).
#[must_use]
pub fn known(name: &str) -> bool {
    name == "value"
        || name == "caps"
        || name == "gyro"
        || name == "missing"
        || name == "start.laptopApplied"
        || name == "fog.areaLoaded"
        || name == "start.dynamicResolution"
        || name == "start.known"
        || name == "os.windows"
        || name.strip_prefix("status.").is_some_and(|f| STATUS.contains(&f))
        || name.strip_prefix("caps.").is_some_and(|c| host_sys::settings_link::CAP_NAMES.contains(&c))
        || name.strip_prefix("env.").is_some_and(|e| !e.is_empty())
        || COMPUTED.iter().any(|(n, _)| *n == name)
}

/// What one row's facts are read from.
pub struct Ctx<'a> {
    /// The row's value.
    pub value: i64,
    /// The renderer's status.
    pub status: Option<&'a LsRendererStatus>,
    /// This PC's capabilities.
    pub caps: Option<&'a LsCapabilities>,
    /// A map is loaded, so an area fog profile can be edited.
    pub fog_area_loaded: bool,
    /// Dynamic resolution's run value.
    pub dynamic_resolution: Option<bool>,
    /// The gyroscope's state.
    pub gyro: i32,
    /// The row's chosen device is not connected.
    pub missing: bool,
    /// The row's own line before its rules (for `upscalers.whyLine`).
    pub hint: J,
    /// Another setting's value by its key (as the options file holds it).
    pub setting: &'a dyn Fn(&str) -> Option<i64>,
    /// Another setting's text by its key (a text row's).
    pub setting_text: &'a dyn Fn(&str) -> Option<String>,
}

/// A status field's value by name.
fn status_field(s: &LsRendererStatus, f: &str) -> Option<Val> {
    let i = |v: i64| Some(Val::Int(v));
    match f {
        "vibration" => i(s.vibration.into()),
        "pipelineList" => i(s.pipeline_list.into()),
        "gyroCalibration" => i(s.gyro_calibration.into()),
        "fgMaker" => i(s.fg_maker.into()),
        "fgUnavailable" => i(s.fg_unavailable.into()),
        "fgSkip" => i(s.fg_skip.into()),
        "fgMost" => i(s.fg_most.into()),
        "fgBits" => i(s.fg_bits.into()),
        "fgRunning" => i(s.fg_running.into()),
        "fgThrough" => i(s.fg_through.into()),
        "dlssWhy" => i(s.dlss_why.into()),
        "hdrSdrWhy" => i(s.hdr_sdr_why.into()),
        "nfcScan" => i(s.nfc_scan.into()),
        "nfcScanName" => Some(Val::Str(c_text(&s.nfc_scan_name))),
        "rowBits" => i(s.row_bits.into()),
        "dlssEnvPreset" => i(s.dlss_env_preset.into()),
        "micTesting" => i((s.mic_state & 1).into()),
        _ => None,
    }
}

/// The monitor's shape `shape` (`"21:9"`) against 16:9 ([`COMPUTED`]'s `aspect.compare`): 2 wider, 3 narrower, 4
/// 16:9, 0 not known.
#[must_use]
pub fn aspect_compare(shape: &str) -> i64 {
    let Some((w, h)) = shape.split_once(':') else { return 0 };
    let (Ok(w), Ok(h)) = (w.trim().parse::<f64>(), h.trim().parse::<f64>()) else { return 0 };
    if h <= 0.0 {
        return 0;
    }
    let (r, game) = (w / h, 16.0 / 9.0);
    if r > game * 1.01 {
        2
    } else if r < game * 0.99 {
        3
    } else {
        4
    }
}

/// An Output resolution's listed size against the screen's (`native`) ([`COMPUTED`]'s `output.compare`).
#[must_use]
pub fn output_compare(z: &host_sys::settings_link::LsSize, native: Option<&host_sys::settings_link::LsSize>) -> i64 {
    if z.custom != 0 {
        return 1;
    }
    if z.native != 0 {
        return 2;
    }
    if z.reduced != 0 {
        return 3;
    }
    let Some(n) = native else { return 0 };
    let (pw, ph) = if z.picture_w != 0 { (z.picture_w, z.picture_h) } else { (z.w, z.h) };
    if u32::from(pw) * u32::from(ph) > u32::from(n.w) * u32::from(n.h) { 4 } else { 5 }
}

impl Ctx<'_> {
    /// The window's monitor's shape, the Aspect ratio's value 1 (the capabilities' `aspects`, `output.rs`): `""` not
    /// known.
    fn monitor_shape(&self) -> String {
        self.caps.and_then(|c| c.aspects().into_iter().find(|(_, own)| *own)).map(|(s, _)| s).unwrap_or_default()
    }

    fn running_upscaler_spec(&self) -> &'static host_sys::upscaler_spec::UpscalerSpec {
        let idx = self
            .status
            .and_then(|s| (s.running_upscaler > 0).then(|| usize::from(s.running_upscaler - 1)))
            .or_else(|| usize::try_from((self.setting)("dlss").unwrap_or(0)).ok())
            .unwrap_or(0);
        host_sys::upscaler_spec::UPSCALER_SPECS.get(idx).unwrap_or(&host_sys::upscaler_spec::UPSCALER_SPECS[0])
    }

    fn drs_min_pair(&self) -> Option<(&'static host_sys::upscaler_spec::UpscalerSpec, u8, u8)> {
        let &saved = usize::try_from(self.value).ok().and_then(|v| DRS_MIN_TWELFTHS.get(v))?;
        let saved = u8::try_from(saved).ok()?;
        let spec = self.running_upscaler_spec();
        let eff = host_sys::upscaler_spec::effective_drs_min_twelfth(spec, i64::from(saved));
        Some((spec, saved, eff))
    }

    fn computed(&self, name: &str) -> Option<Val> {
        let get = |k: &str| (self.setting)(k);
        Some(match name {
            "fg.running" => {
                let bits = self.status.map_or(0, |s| s.fg_bits);
                Val::Int(if bits & host_sys::settings_link::FG_WAITS_RESTART != 0 {
                    i64::from(self.status.map_or(0, |s| s.fg_running))
                } else {
                    get("frame_generation").unwrap_or(0)
                })
            }
            "dlss.envPresetLetter" => {
                Val::Str(self.status.map(|s| char::from(s.dlss_env_preset).to_string()).unwrap_or_default())
            }
            "aspect.compare" => Val::Int(if self.value == 1 { aspect_compare(&self.monitor_shape()) } else { 0 }),
            "output.compare" => Val::Int(self.caps.map_or(0, |c| {
                let sizes = c.sizes();
                let native = sizes.iter().find(|z| z.native != 0);
                usize::try_from(self.value - 1).ok().and_then(|i| sizes.get(i)).map_or(0, |z| output_compare(z, native))
            })),
            "dlss5.preset" => Val::Int(dlss5::preset_of(&dlss5::values(get))),
            "dlss5.noCustom" => {
                let custom = (self.setting_text)(dlss5::CUSTOM).unwrap_or_default();
                Val::Str(dlss5::no_custom(&dlss5::values(get), &custom).unwrap_or("").to_owned())
            }
            "view.tier" => Val::Int(i64::try_from(super::view_distance::tier(get)).unwrap_or(1)),
            "view.custom" => {
                Val::Int(i64::from(super::view_distance::ROWS.iter().any(|&(k, a)| get(k).is_some_and(|v| v != a))))
            }
            "simTurf.preset" => Val::Int(if get(sim_turf::PRESET) == Some(sim_turf::AUTO) {
                sim_turf::AUTO
            } else {
                sim_turf::preset_of(&sim_turf::values(get))
            }),
            "turf.density" | "turf.distance" | "turf.fade" => {
                let v = if get(sim_turf::PRESET) == Some(sim_turf::AUTO) {
                    sim_turf::recommended(super::view_distance::tier(get))
                } else {
                    sim_turf::values(get)
                };
                Val::Int(
                    v[match name {
                        "turf.density" => 0,
                        "turf.distance" => 1,
                        _ => 2,
                    }],
                )
            }
            "rayTracing.preset" => Val::Int(ray_tracing::preset_of(&ray_tracing::values(get))),
            "framegen.by" => {
                let v = if self.caps.is_some_and(|c| c.framegen_by_fixed == 2) { 3 } else { self.value };
                Val::Int(v)
            }
            "framegen.fsr4Forced" => Val::Int(i64::from(self.caps.is_some_and(|c| c.framegen_by_fixed == 2))),
            "render.w" | "render.h" => {
                // (picture_size holds the picture's whole output size; snap to the exact running upscaler as the renderer does)
                let full = self.status.map_or([0, 0], |s| [u32::from(s.picture_size[0]), u32::from(s.picture_size[1])]);
                let spec = self.running_upscaler_spec();
                let twelfth = if self.value == 0 {
                    0
                } else {
                    i64::from(host_sys::upscaler_spec::snap_twelfth(spec.manual_twelfths, self.value))
                };
                let (w, h) = host_sys::scale_twelfth::size_of_twelfth(full[0], full[1], twelfth);
                Val::Int(i64::from(if name == "render.h" { h } else { w }))
            }
            "drsMin.w" | "drsMin.h" => {
                // (Dynamic resolution's floor share of the picture's whole size (picture_size), rounded up on both
                // axes matching C++ share_size, clamped by the active upscaler's spec)
                let Some((_, _, eff)) = self.drs_min_pair() else {
                    return Some(Val::Int(0));
                };
                let full = self.status.map_or([0, 0], |s| [u32::from(s.picture_size[0]), u32::from(s.picture_size[1])]);
                let (w, h) = host_sys::scale_twelfth::size_of_twelfth(full[0], full[1], i64::from(eff));
                Val::Int(i64::from(if name == "drsMin.h" { h } else { w }))
            }
            "drsMin.clamped" => Val::Int(self.drs_min_pair().map_or(0, |(_, saved, eff)| i64::from(eff != saved))),
            "drsMin.has42" => {
                let spec = self.running_upscaler_spec();
                Val::Int(i64::from(host_sys::upscaler_spec::has_twelfth(spec.supported_twelfths, 5)))
            }
            "upscaler.supportsNr" => {
                let idx = usize::try_from(get("dlss").unwrap_or(0)).unwrap_or(0);
                let spec = host_sys::upscaler_spec::UPSCALER_SPECS
                    .get(idx)
                    .unwrap_or(&host_sys::upscaler_spec::UPSCALER_SPECS[0]);
                Val::Int(i64::from(spec.supports_neural_rendering))
            }
            _ => return None,
        })
    }
}

impl Names for Ctx<'_> {
    fn get(&self, name: &str) -> Option<Val> {
        if name == "value" {
            return Some(Val::Int(self.value));
        }
        if let Some(f) = name.strip_prefix("status.") {
            return self.status.and_then(|s| status_field(s, f));
        }
        if name == "caps" {
            return Some(Val::Int(i64::from(self.caps.is_some())));
        }
        if let Some(c) = name.strip_prefix("caps.") {
            return Some(Val::Int(i64::from(self.caps.is_some_and(|caps| caps.has(c)))));
        }
        if let Some(e) = name.strip_prefix("env.") {
            return Some(Val::Int(i64::from(std::env::var_os(e).is_some())));
        }
        match name {
            "start.laptopApplied" => Some(Val::Int(0)),
            "os.windows" => Some(Val::Int(i64::from(cfg!(windows)))),
            "fog.areaLoaded" => Some(Val::Int(i64::from(self.fog_area_loaded))),
            // These are saved options but have no menu rows of their own.
            key @ ("fog_ground_scattering" | "fog_ground_emission" | "fog_sky_scattering" | "fog_sky_emission") => {
                Some(Val::Int(
                    (self.setting)(key).or_else(|| super::service::options_line(key)?.parse().ok()).unwrap_or(-1),
                ))
            }
            "start.dynamicResolution" => self.dynamic_resolution.map(|d| Val::Int(i64::from(d))),
            "start.known" => Some(Val::Int(i64::from(self.dynamic_resolution.is_some()))),
            "gyro" => Some(Val::Int(i64::from(self.gyro))),
            "missing" => Some(Val::Int(i64::from(self.missing))),
            n if COMPUTED.iter().any(|(c, _)| *c == n) => self.computed(n),
            // (a preset's row with no value reads as its Default, as the presets read it)
            key => (self.setting)(key).or_else(|| preset_default(key)).map(Val::Int),
        }
    }

    fn text(&self, name: &str) -> Option<J> {
        match name {
            "drsMin.clampedHint" => {
                let (spec, saved, eff) = self.drs_min_pair()?;
                if eff == saved {
                    return None;
                }
                let saved_pct = host_sys::scale_twelfth::percent_of_twelfth(i64::from(saved));
                let eff_pct = host_sys::scale_twelfth::percent_of_twelfth(i64::from(eff));
                Some(with(
                    DRS_MIN_CLAMPED_HINT,
                    vec![json!(saved_pct), json!(eff_pct), text_json(spec.label), json!(saved_pct)],
                ))
            }
            // (the game's own network: fallback or software-multiplies base line when set in row_bits, then why DLSS, FSR 4 and XeSS are not offered)
            "upscalers.whyLine" => {
                let bits = self.status.map_or(0, |s| s.row_bits);
                let base = if bits & host_sys::settings_link::ROW_GAME_UPSCALE_FALLBACK != 0 {
                    text_json(game_upscale_fallback_hint(self.caps))
                } else if bits & host_sys::settings_link::ROW_GAME_UPSCALE_SOFTWARE != 0 {
                    text_json(game_upscale_software_hint(self.caps))
                } else {
                    self.hint.clone()
                };
                Some(match self.caps {
                    Some(c) => c
                        .upscaler_why()
                        .iter()
                        .filter(|w| !w.is_empty())
                        .fold(base, |line, why| json!({ "key": "%s %s", "vars": [line, { "key": why, "vars": [] }] })),
                    None => base,
                })
            }
            "framegen.displayHzChoice" => self.caps.and_then(|c| display_hz_choice(c.refresh_mhz)),
            "framegen.uxHint" => self.framegen_hint(false, None),
            "framegen.capHint" => self.framegen_hint(true, None),
            "framegen.multiplierHint" => {
                let mult = multiplier_hint(self.value, self.status.is_some_and(|s| s.fg_maker == 3));
                let hint = match self.framegen_hint(false, Some(self.value)) {
                    Some(h) => join_hints(mult, h),
                    None => mult,
                };
                let bits = self.status.map_or(0, |s| s.row_bits);
                // (DLSS FG as the run makes it: the row's choice, or RX_VK_DLSS_FG=1 choosing it for the run, the high
                // bit of status.fgUnavailable)
                let dlss = (self.setting)("frame_generation_by").unwrap_or(0) == 0
                    || self.status.is_some_and(|s| s.fg_unavailable & 0x80 != 0);
                // (the slider's top: its choiceTop, the most frames the active maker makes here, as
                // settings_host.rs top_in; no line while the maker reports none, with no capabilities yet or
                // fg_maker_most 0 (a non-temporal upscaler): the slider's own 8x then is not the mod's)
                let top = self
                    .caps
                    .and_then(|c| super::decl::choice_top("fgMakerMost", i64::from(c.fg_maker_most), c.refresh_mhz))
                    .map(|t| t.min(8));
                Some(match top.and_then(|top| mfg_unlocker_line(bits, dlss, top)) {
                    Some(line) => join_hints(line, hint),
                    None => hint,
                })
            }
            _ => None,
        }
    }
}

/// The Default of a row a preset sets (DLSS 5's, the turf's, Ray tracing's), for a row with no value.
fn preset_default(key: &str) -> Option<i64> {
    dlss5::ROWS
        .iter()
        .find(|r| r.key == key)
        .map(|r| r.default)
        .or_else(|| sim_turf::ROWS.iter().position(|k| *k == key).map(|i| sim_turf::DEFAULTS[i]))
        .or_else(|| ray_tracing::ROWS.iter().position(|k| *k == key).map(|i| ray_tracing::DEFAULTS[i]))
}

fn game_upscale_fallback_hint(caps: Option<&LsCapabilities>) -> &'static str {
    let fsr3 = caps.is_some_and(|c| c.has("fsr3"));
    let sgsr2 = caps.is_some_and(|c| c.has("sgsr2"));
    match (fsr3, sgsr2) {
        (true, true) => {
            "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); FSR 3.1, GSR 2 or MAKO may look sharper."
        }
        (true, false) => {
            "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); FSR 3.1 or MAKO may look sharper."
        }
        (false, true) => {
            "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); GSR 2 or MAKO may look sharper."
        }
        (false, false) => {
            "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); MAKO may look sharper."
        }
    }
}

fn game_upscale_software_hint(caps: Option<&LsCapabilities>) -> &'static str {
    let fsr3 = caps.is_some_and(|c| c.has("fsr3"));
    let sgsr2 = caps.is_some_and(|c| c.has("sgsr2"));
    match (fsr3, sgsr2) {
        (true, true) => {
            "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); FSR 3.1, GSR 2 or MAKO may run faster."
        }
        (true, false) => {
            "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); FSR 3.1 or MAKO may run faster."
        }
        (false, true) => {
            "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); GSR 2 or MAKO may run faster."
        }
        (false, false) => {
            "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); MAKO may run faster."
        }
    }
}

fn text_json(s: &str) -> J {
    json!({ "key": s, "vars": [] })
}

fn with(key: &str, vars: Vec<J>) -> J {
    json!({ "key": key, "vars": vars })
}

/// Visual FPS target's `Display Hz` choice with the active display refresh (`"Display Hz (120)"`), or `None` when
/// unknown (`refresh_mhz == 0`).
#[must_use]
pub fn display_hz_choice(refresh_mhz: u32) -> Option<J> {
    let hz = refresh_hz_from_mhz(refresh_mhz);
    (hz > 0).then(|| with("%s (%d)", vec![text_json("Display Hz"), json!(hz)]))
}

/// Rounded display refresh rate in Hz (`0` when unknown).
#[must_use]
pub fn refresh_hz_from_mhz(refresh_mhz: u32) -> i64 {
    if refresh_mhz == 0 { 0 } else { i64::from(refresh_mhz.saturating_add(500) / 1000) }
}

/// Map `frame_rate_cap` option value (`-2..=14`) to FPS (`0` = Uncapped, `7` = Custom `30..=240`, `8..=14` = display/FG divisor presets).
#[must_use]
pub fn fps_cap_value(cap_opt: i64, custom_fps: i64) -> i64 {
    match cap_opt {
        -2 => 45,
        -1 => 30,
        0 => 60,
        1 => 90,
        2 => 120,
        3 => 144,
        4 => 165,
        5 => 240,
        7 => custom_fps.clamp(30, 240),
        8 => 40,
        9 => 48,
        10 => 50,
        11 => 72,
        12 => 80,
        13 => 100,
        14 => 180,
        _ => 0,
    }
}

/// Visual FPS target stop indices (`0..=4`) in FPS (`0` = Display Hz), matching `gpu/vk/framegen_auto.h`.
const TARGET_STOPS: [i64; 5] = [0, 60, 72, 90, 120];

/// Clean integer-divisor game FPS caps for `target`: all `d = target / k` for `k in [4, 3, 2]` where
/// `target % k == 0` and `d` is within Custom's `30..=240` range, formatted ascending (`"30"` for `60`; `"36"` for
/// `72`; `"30, 45"` for `90`; `"30, 40, 60"` for `120`; `"36, 48, 72"` for `144`).
fn clean_target_divisors(target: i64) -> Option<String> {
    if target <= 0 {
        return None;
    }
    let divs: Vec<String> = [4, 3, 2]
        .into_iter()
        .filter(|&k| target % k == 0 && (30..=240).contains(&(target / k)))
        .map(|k| (target / k).to_string())
        .collect();
    (!divs.is_empty()).then(|| divs.join(", "))
}

/// MFG Unlocker's line on the Frame gen. multiplier (a community mod, NVIDIA GPU only), while the renderer says it is
/// loaded and makes this GPU's DLSS FG multipliers past NVIDIA's own (`row_bits`' `LS_ROW_MFG_UNLOCKER_FROM_*`: from 2x
/// on an RTX 20 or 30, from 3x on an RTX 40) and DLSS FG makes the frames (`dlss`): those multipliers up to the slider's
/// `top` (the most DLSS FG reports; the caller gives no line without one), none when it stops below them. A warning
/// (`"! "`) the menu shows first, under the row's name (`"^"`: menu view.ts helpOf, for this row alone), not after its
/// help.
fn mfg_unlocker_line(row_bits: u32, dlss: bool, top: i64) -> Option<J> {
    use host_sys::settings_link::{ROW_MFG_UNLOCKER_FROM_2X, ROW_MFG_UNLOCKER_FROM_3X};
    let from = if row_bits & ROW_MFG_UNLOCKER_FROM_2X != 0 {
        2
    } else if row_bits & ROW_MFG_UNLOCKER_FROM_3X != 0 {
        3
    } else {
        return None;
    };
    if !dlss || top < from {
        return None;
    }
    Some(if top == from {
        with("^! %dx EXPERIMENTAL - Enabled by MFG Unlocker", vec![json!(from)])
    } else {
        with("^! %dx-%dx EXPERIMENTAL - Enabled by MFG Unlocker", vec![json!(from), json!(top)])
    })
}

/// Join two hint text values on separate paragraphs (`"%s\n\n%s"`).
fn join_hints(a: J, b: J) -> J {
    with("%s\n\n%s", vec![a, b])
}

/// Frame generation multiplier's line: how many frames are generated between each real frame (2x to 8x) on line 1
/// (at 2x with AMD FSR 3.1 making them (`fsr3`), noting AMD FSR 3.1), and a compact pure-ASCII frame cadence bar on
/// line 2.
fn multiplier_hint(value: i64, fsr3: bool) -> J {
    let made = value.clamp(2, 8) - 1;
    let line1 = if value == 2 && fsr3 {
        text_json("1 generated frame between each real frame (AMD FSR 3.1).")
    } else if made == 1 {
        text_json("1 generated frame between each real frame.")
    } else {
        with("%d generated frames between each real frame.", vec![json!(made)])
    };
    let mut cadence = String::from("[Real]");
    for _ in 0..made {
        cadence.push_str("  +");
    }
    cadence.push_str("  [Real]");
    with("%s\n%s", vec![line1, json!(cadence)])
}

/// Live display- and handheld-aware UX hint for Frame generation, multiplier, Visual FPS target, and Game frame rate
/// cap. Actionable warnings start with `"! "` (rendered with an amber `$warn` left bar and `$warn` text, prefix
/// stripped) and informational callouts start with `"> "` (rendered with an `$accent` left bar and `$ink` text, prefix
/// stripped).
fn framegen_ux_hint(
    display_hz: i64,
    cap_fps: i64,
    fg_mode: i64,
    fg_mult: i64,
    target_idx: i64,
    is_handheld: bool,
    dlss_fg_offered: bool,
) -> Option<J> {
    if fg_mode == 2 {
        if cap_fps > 0 && fg_mult >= 2 {
            let out = cap_fps.saturating_mul(fg_mult);
            if display_hz > 0 && out > display_hz {
                return Some(with(
                    "! %d x %d = %d FPS exceeds your %d Hz display: extra frames are dropped. Lower the cap or multiplier, or switch Frame generation to Auto.",
                    vec![json!(cap_fps), json!(fg_mult), json!(out), json!(display_hz)],
                ));
            }
            if display_hz > 0 {
                if display_hz % out == 0 {
                    return Some(with(
                        "> %d x %d = %d FPS: even pacing within your %d Hz display.",
                        vec![json!(cap_fps), json!(fg_mult), json!(out), json!(display_hz)],
                    ));
                }
                return Some(with(
                    "> %d x %d = %d FPS: within your %d Hz display (not an even divisor of %d Hz without VRR).",
                    vec![json!(cap_fps), json!(fg_mult), json!(out), json!(display_hz), json!(display_hz)],
                ));
            }
            return Some(with("> %d x %d = %d FPS: even pacing.", vec![json!(cap_fps), json!(fg_mult), json!(out)]));
        }
        return None;
    }
    if fg_mode == 1 {
        let stop = usize::try_from(target_idx).ok().and_then(|i| TARGET_STOPS.get(i).copied()).unwrap_or(0);
        let target = if stop > 0 { if display_hz > 0 { stop.min(display_hz) } else { stop } } else { display_hz };
        if cap_fps > 0 && target > 0 {
            if cap_fps >= target {
                return Some(with(
                    "> Your %d FPS cap already meets the %d FPS target: frames only generate during drops.",
                    vec![json!(cap_fps), json!(target)],
                ));
            }
            if target <= cap_fps.saturating_mul(4) && target % cap_fps == 0 {
                let mult = target / cap_fps;
                let key = if dlss_fg_offered {
                    "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS, and can use DLSS FG."
                } else {
                    "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS."
                };
                return Some(with(key, vec![json!(cap_fps), json!(target), json!(mult), json!(mult), json!(cap_fps)]));
            }
            if let Some(divisors) = clean_target_divisors(target) {
                return Some(with(
                    "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                    vec![json!(cap_fps), json!(target), json!(target), json!(divisors)],
                ));
            }
            return Some(with(
                "! %d -> %d FPS: uneven pacing, so motion can look less smooth. Pick an even Visual FPS target or Fixed 2x.",
                vec![json!(cap_fps), json!(target)],
            ));
        }
        return None;
    }
    if is_handheld && display_hz > 0 {
        return Some(match display_hz {
            90 => text_json("> 90 Hz handheld: 30, 45, or 90 FPS divides evenly for smooth pacing."),
            60 => text_json("> 60 Hz handheld: 30 or 60 FPS divides evenly for smooth pacing."),
            _ => with(
                "> %d Hz handheld: pick a cap that divides evenly into your screen refresh for smooth pacing.",
                vec![json!(display_hz)],
            ),
        });
    }
    None
}

impl Ctx<'_> {
    fn framegen_hint(&self, allow_handheld: bool, mult_override: Option<i64>) -> Option<J> {
        let display_hz = self.caps.map_or(0, |c| refresh_hz_from_mhz(c.refresh_mhz));
        let cap_opt = (self.setting)("frame_rate_cap").unwrap_or(0);
        let custom_fps = (self.setting)("frame_rate_cap_custom").unwrap_or(45);
        let cap_fps = fps_cap_value(cap_opt, custom_fps);
        let fg_mode = (self.setting)("frame_generation").unwrap_or(0);
        let fg_mult = mult_override.unwrap_or_else(|| (self.setting)("frame_generation_multiplier").unwrap_or(2));
        let target_idx = (self.setting)("frame_generation_target").unwrap_or(0);
        let is_handheld =
            allow_handheld && self.status.is_some_and(|s| s.row_bits & host_sys::settings_link::ROW_HANDHELD != 0);
        let dlss_fg_offered = self.caps.is_some_and(|c| c.has("dlssFg"));
        framegen_ux_hint(display_hz, cap_fps, fg_mode, fg_mult, target_idx, is_handheld, dlss_fg_offered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplier_hint_includes_cadence_bar() {
        let mult2 = multiplier_hint(2, false);
        assert_eq!(mult2["key"], "%s\n%s");
        assert_eq!(mult2["vars"][0], text_json("1 generated frame between each real frame."));
        assert_eq!(mult2["vars"][1], json!("[Real]  +  [Real]"));
        let mult4 = multiplier_hint(4, false);
        assert_eq!(mult4["key"], "%s\n%s");
        assert_eq!(mult4["vars"][0], with("%d generated frames between each real frame.", vec![json!(3)]));
        assert_eq!(mult4["vars"][1], json!("[Real]  +  +  +  [Real]"));
        let mult5 = multiplier_hint(5, false);
        assert_eq!(mult5["vars"][0], with("%d generated frames between each real frame.", vec![json!(4)]));
        assert_eq!(mult5["vars"][1], json!("[Real]  +  +  +  +  [Real]"));
        let mult2_fsr = multiplier_hint(2, true);
        assert_eq!(mult2_fsr["key"], "%s\n%s");
        assert_eq!(mult2_fsr["vars"][0], text_json("1 generated frame between each real frame (AMD FSR 3.1)."));
        assert_eq!(mult2_fsr["vars"][1], json!("[Real]  +  [Real]"));
    }

    #[test]
    fn framegen_ux_hints_cover_all_six_states() {
        assert_eq!(display_hz_choice(0), None);
        assert_eq!(display_hz_choice(119_980), Some(with("%s (%d)", vec![text_json("Display Hz"), json!(120)])));
        assert_eq!(fps_cap_value(-2, 45), 45);
        assert_eq!(fps_cap_value(-1, 45), 30);
        assert_eq!(fps_cap_value(0, 45), 60);
        assert_eq!(fps_cap_value(6, 45), 0);
        assert_eq!(fps_cap_value(7, 40), 40);
        assert_eq!(fps_cap_value(7, 72), 72);
        assert_eq!(fps_cap_value(7, 20), 30);
        assert_eq!(fps_cap_value(7, 300), 240);
        assert_eq!(fps_cap_value(8, 45), 40);
        assert_eq!(fps_cap_value(9, 45), 48);
        assert_eq!(fps_cap_value(10, 45), 50);
        assert_eq!(fps_cap_value(11, 45), 72);
        assert_eq!(fps_cap_value(12, 45), 80);
        assert_eq!(fps_cap_value(13, 45), 100);
        assert_eq!(fps_cap_value(14, 45), 180);

        // Auto: clean integer ratio (60 -> 120 = 2x, 40 -> 120 = 3x)
        assert_eq!(
            framegen_ux_hint(120, 60, 1, 2, 0, false, false),
            Some(with(
                "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                vec![json!(60), json!(120), json!(2), json!(2), json!(60)],
            ))
        );
        assert_eq!(
            framegen_ux_hint(120, 60, 1, 2, 0, false, true),
            Some(with(
                "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS, and can use DLSS FG.",
                vec![json!(60), json!(120), json!(2), json!(2), json!(60)],
            ))
        );
        assert_eq!(
            framegen_ux_hint(120, 40, 1, 2, 0, false, false),
            Some(with(
                "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                vec![json!(40), json!(120), json!(3), json!(3), json!(40)],
            ))
        );
        // Auto: fractional with clean integer divisors (60 -> 144: divisors "36, 48, 72")
        assert_eq!(
            framegen_ux_hint(144, 60, 1, 2, 0, false, false),
            Some(with(
                "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                vec![json!(60), json!(144), json!(144), json!("36, 48, 72")],
            ))
        );
        // Auto: fractional at 90 Hz (60 -> 90: divisors "30, 45") emits "! " warning
        assert_eq!(
            framegen_ux_hint(90, 60, 1, 2, 0, false, false),
            Some(with(
                "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                vec![json!(60), json!(90), json!(90), json!("30, 45")],
            ))
        );
        // Auto: visual 72 at cap 30, 46, 48 all warn recommending 36 FPS; cap 36 is clean (2x)
        for cap in [30, 46, 48] {
            assert_eq!(
                framegen_ux_hint(120, cap, 1, 2, 2, false, false),
                Some(with(
                    "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                    vec![json!(cap), json!(72), json!(72), json!("36")],
                ))
            );
        }
        assert_eq!(
            framegen_ux_hint(120, 36, 1, 2, 2, false, false),
            Some(with(
                "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                vec![json!(36), json!(72), json!(2), json!(2), json!(36)],
            ))
        );
        // Auto: visual 120 at cap 48 warns recommending "30, 40, 60"
        assert_eq!(
            framegen_ux_hint(120, 48, 1, 2, 4, false, false),
            Some(with(
                "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                vec![json!(48), json!(120), json!(120), json!("30, 40, 60")],
            ))
        );
        // Auto: fractional with no integer divisor >= 30 (30 -> 40 Hz) still emits "! " warning
        assert_eq!(
            framegen_ux_hint(40, 30, 1, 2, 0, false, false),
            Some(with(
                "! %d -> %d FPS: uneven pacing, so motion can look less smooth. Pick an even Visual FPS target or Fixed 2x.",
                vec![json!(30), json!(40)],
            ))
        );
        assert_eq!(clean_target_divisors(60).as_deref(), Some("30"));
        assert_eq!(clean_target_divisors(72).as_deref(), Some("36"));
        assert_eq!(clean_target_divisors(90).as_deref(), Some("30, 45"));
        assert_eq!(clean_target_divisors(120).as_deref(), Some("30, 40, 60"));
        assert_eq!(clean_target_divisors(144).as_deref(), Some("36, 48, 72"));
        assert_eq!(clean_target_divisors(40), None);
        assert_eq!(clean_target_divisors(50), None);
        // Auto: cap meets target (60 -> 60)
        assert_eq!(
            framegen_ux_hint(120, 60, 1, 2, 1, false, false),
            Some(with(
                "> Your %d FPS cap already meets the %d FPS target: frames only generate during drops.",
                vec![json!(60), json!(60)],
            ))
        );
        // Fixed: exceeds display vs clean divisor vs non-divisor within display vs unknown display Hz
        assert_eq!(
            framegen_ux_hint(120, 60, 2, 3, 0, false, false),
            Some(with(
                "! %d x %d = %d FPS exceeds your %d Hz display: extra frames are dropped. Lower the cap or multiplier, or switch Frame generation to Auto.",
                vec![json!(60), json!(3), json!(180), json!(120)],
            ))
        );
        assert_eq!(join_hints(text_json("a"), text_json("b")), with("%s\n\n%s", vec![text_json("a"), text_json("b")]));
        assert_eq!(
            framegen_ux_hint(120, 60, 2, 2, 0, false, false),
            Some(with(
                "> %d x %d = %d FPS: even pacing within your %d Hz display.",
                vec![json!(60), json!(2), json!(120), json!(120)],
            ))
        );
        assert_eq!(
            framegen_ux_hint(120, 45, 2, 2, 0, false, false),
            Some(with(
                "> %d x %d = %d FPS: within your %d Hz display (not an even divisor of %d Hz without VRR).",
                vec![json!(45), json!(2), json!(90), json!(120), json!(120)],
            ))
        );
        assert_eq!(
            framegen_ux_hint(0, 60, 2, 2, 0, false, false),
            Some(with("> %d x %d = %d FPS: even pacing.", vec![json!(60), json!(2), json!(120)]))
        );
        // Off + handheld divisor hints
        assert_eq!(
            framegen_ux_hint(90, 60, 0, 2, 0, true, false),
            Some(text_json("> 90 Hz handheld: 30, 45, or 90 FPS divides evenly for smooth pacing."))
        );
        assert_eq!(
            framegen_ux_hint(60, 60, 0, 2, 0, true, false),
            Some(text_json("> 60 Hz handheld: 30 or 60 FPS divides evenly for smooth pacing."))
        );
        assert_eq!(
            framegen_ux_hint(120, 60, 0, 2, 0, true, false),
            Some(with(
                "> %d Hz handheld: pick a cap that divides evenly into your screen refresh for smooth pacing.",
                vec![json!(120)],
            ))
        );
        assert_eq!(framegen_ux_hint(120, 60, 0, 2, 0, false, false), None);
    }
}
