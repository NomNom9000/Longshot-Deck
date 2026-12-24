//! The rows' sentences as Longshot's own mods declare them (`hintWhen`, `textWhen`, `lockedWhen`, `hideWhen`,
//! `valueFrom`, `restartWhen` in game/mods/<area>/mod.toml) over the facts ([`super::facts`]): what each row says in
//! each state, as the old renderer rows said it, and that every sentence still has its translation.

use std::collections::HashMap;

use host_sys::settings_link::{LsCapabilities, LsRendererStatus, LsSize};
use serde_json::{Value as J, json};

use super::NativeUse;
use super::facts::Ctx;
use super::when::{Names, Rule, Val};

/// The area mods whose rows carry data.
const MODS: [&str; 7] = ["graphics", "audio", "controls", "developer", "fog", "gameplay", "hdr"];

fn declared() -> HashMap<String, NativeUse> {
    use crate::manifest::{Reader, parse_toml};
    let mut all = HashMap::new();
    for m in MODS {
        let path = format!("{}/../../mods/{m}/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect(m);
        all.extend(man.settings.into_iter().map(|s| (s.id, s.native)));
    }
    all
}

fn t(s: &str) -> J {
    json!({ "key": s, "vars": [] })
}

fn with(key: &str, vars: Vec<J>) -> J {
    json!({ "key": key, "vars": vars })
}

/// A game state: the renderer's status, another setting's values, the row's value.
struct At {
    s: LsRendererStatus,
    caps: Option<LsCapabilities>,
    settings: HashMap<&'static str, i64>,
    gyro: i32,
    missing: bool,
    hint: J,
    dynres: Option<bool>,
}

impl At {
    fn new() -> Self {
        Self {
            s: LsRendererStatus::default(),
            caps: None,
            settings: HashMap::new(),
            gyro: 0,
            missing: false,
            hint: J::Null,
            dynres: None,
        }
    }

    fn ctx<R>(&self, value: i64, f: impl FnOnce(&Ctx<'_>) -> R) -> R {
        let get = |k: &str| self.settings.get(k).copied();
        let ctx = Ctx {
            value,
            status: Some(&self.s),
            caps: self.caps.as_ref(),
            fog_area_loaded: false,
            dynamic_resolution: self.dynres,
            gyro: self.gyro,
            missing: self.missing,
            hint: self.hint.clone(),
            setting: &get,
            setting_text: &|_| None,
        };
        f(&ctx)
    }

    fn hint(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].hint_when, c))
    }

    fn text(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].text_when, c))
    }

    fn note(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].note_when, c))
    }
}

/// `LsRendererStatus.fg_bits`' and the makers' numbers (`vk_framegen.h`, `vk_dlss.h`).
const STREAMLINE: u8 = 1;
const STREAMLINE_RESTART: u8 = 2;
const UPSCALER_KEEPS_OUT: u8 = 4;
const WAITS_RESTART: u8 = 8;
const AUTO_DLSS: u8 = 32;
const AUTO_NO_FIT: u8 = 64;
const AUTO_SWITCH: u8 = 128;
const BUILT_IN: u8 = 1;
const DLSS: u8 = 2;
const FSR3: u8 = 3;
const DLSS_PAUSED: u8 = 4;

/// MFG Unlocker (a community mod, NVIDIA GPU only) loaded beside the game while DLSS FG can run and makes the frames: the
/// Frame gen. multiplier's hint starts with the line naming the multipliers only it makes (facts.rs mfg_unlocker_line,
/// which the menu shows first, under the row's name: `"^"`), from 2x on an RTX 20 or 30 (`LS_ROW_MFG_UNLOCKER_FROM_2X`),
/// from 3x on an RTX 40 (`_FROM_3X`; the renderer's `mfg_unlocker_rules.h` `experimental_from`), up to the slider's top
/// (the most frames DLSS FG makes here, its choiceTop), at every value; one multiplier alone when the top is the first,
/// none when it is below or DLSS FG reports no top. None without the mod or on an RTX 50 (no bit), or with another
/// maker, unless RX_VK_DLSS_FG=1 chooses DLSS FG for the run. The slider's values keep their own "N x".
#[test]
fn mfg_unlocker_heads_the_multipliers_help() {
    use host_sys::settings_link::{ROW_MFG_UNLOCKER_FROM_2X, ROW_MFG_UNLOCKER_FROM_3X};
    const RANGE: &str = "^! %dx-%dx EXPERIMENTAL - Enabled by MFG Unlocker";
    const ONE: &str = "^! %dx EXPERIMENTAL - Enabled by MFG Unlocker";
    let d = declared();
    let mut a = At::new();
    a.settings.insert("frame_generation_by", 0);
    // (DLSS FG makes 5 frames at most here, an RTX 50's runtime: the slider's top 6x)
    let most = |n: u8| Some(LsCapabilities { fg_maker_most: n, ..LsCapabilities::default() });
    a.caps = most(5);
    // (the hint's first paragraph: the line before the rest, "%s\n\n%s")
    let lead = |a: &At, v: i64| {
        a.hint(&d, "frame_generation_multiplier", v)
            .and_then(|h| (h["key"] == "%s\n\n%s").then(|| h["vars"][0].clone()))
    };
    let is_line = |l: &J| l["key"] == RANGE || l["key"] == ONE;
    for v in 2..=8 {
        assert!(!lead(&a, v).is_some_and(|l| is_line(&l)), "without the mod, or on an RTX 50: {v}x");
    }
    a.s.row_bits = ROW_MFG_UNLOCKER_FROM_2X;
    for v in 2..=8 {
        assert_eq!(lead(&a, v), Some(with(RANGE, vec![json!(2), json!(6)])), "an RTX 20 or 30, at {v}x");
    }
    a.s.row_bits = ROW_MFG_UNLOCKER_FROM_3X;
    for v in 2..=8 {
        assert_eq!(lead(&a, v), Some(with(RANGE, vec![json!(3), json!(6)])), "an RTX 40, at {v}x");
    }
    let rest = a.hint(&d, "frame_generation_multiplier", 3).unwrap();
    assert_eq!(rest["vars"][1]["key"], "%s\n%s", "the multiplier's own lines after it");
    // (the slider's top from the runtime: a runtime making 2 frames at most stops at 3x, one at 2x)
    a.caps = most(2);
    assert_eq!(lead(&a, 3), Some(with(ONE, vec![json!(3)])), "an RTX 40 whose runtime stops at 3x");
    a.caps = most(1);
    assert!(!lead(&a, 2).is_some_and(|l| is_line(&l)), "an RTX 40 whose runtime stops at 2x: none");
    a.s.row_bits = ROW_MFG_UNLOCKER_FROM_2X;
    assert_eq!(lead(&a, 2), Some(with(ONE, vec![json!(2)])), "an RTX 20 or 30 whose runtime stops at 2x");
    // (no top from DLSS FG: no capabilities yet, or a runtime reporting none, as with a non-temporal upscaler; the
    // slider's own 8x is not the mod's)
    for bits in [ROW_MFG_UNLOCKER_FROM_2X, ROW_MFG_UNLOCKER_FROM_3X] {
        a.s.row_bits = bits;
        for (caps, why) in [(None, "no capabilities"), (most(0), "fg_maker_most 0")] {
            a.caps = caps;
            for v in 2..=8 {
                assert!(!lead(&a, v).is_some_and(|l| is_line(&l)), "{why} (bits {bits:#x}): none at {v}x");
            }
        }
    }
    a.s.row_bits = ROW_MFG_UNLOCKER_FROM_2X;
    a.caps = most(5);
    for by in [1, 2] {
        a.settings.insert("frame_generation_by", by);
        assert!(!lead(&a, 4).is_some_and(|l| is_line(&l)), "Built-in FG (1) or FSR 3.1 FG (2): {by}");
        a.s.fg_unavailable = 0x80;
        assert_eq!(lead(&a, 4), Some(with(RANGE, vec![json!(2), json!(6)])), "RX_VK_DLSS_FG=1 over {by}: DLSS FG");
        a.s.fg_unavailable = 0;
    }
    assert!(d["frame_generation_multiplier"].text_when.is_empty(), "the slider's values keep their own text");
    assert_eq!(a.note(&d, "frame_generation_by", 0), None, "Frame generation by's DLSS FG: no tag of its own");
}

#[test]
fn streamline_names_dlss_fg_and_says_its_restarts_and_its_pacing() {
    let d = declared();
    let mut a = At::new();
    let by = |a: &At, by: i64| a.text(&d, "frame_generation_by", by);
    let by_hint = |a: &At, by: i64, mode: i64| {
        let mut a2 = At { s: a.s.clone(), ..At::new() };
        a2.settings.insert("frame_generation", mode);
        a2.hint(&d, "frame_generation_by", by)
    };
    assert_eq!(by(&a, 0), None, "no Streamline: the choice's own name");
    a.s.fg_bits = STREAMLINE;
    assert_eq!(by(&a, 0), Some(t("DLSS FG (Streamline)")));
    assert_eq!(by(&a, 1), None, "Built-in FG");
    a.s.fg_unavailable = 2;
    assert_eq!(by(&a, 0), None, "DLSS FG not offered");
    a.s.fg_unavailable = 0;
    a.s.fg_bits = STREAMLINE_RESTART;
    assert!(
        by_hint(&a, 1, 2).is_some_and(|h| h["key"].as_str().unwrap().starts_with("After a restart, NVIDIA Streamline"))
    );
    a.s.fg_bits = STREAMLINE | STREAMLINE_RESTART;
    assert!(by_hint(&a, 0, 0).is_some_and(|h| h["key"].as_str().unwrap().starts_with("NVIDIA Streamline runs until")));
    a.s.fg_maker = DLSS;
    a.s.fg_bits = STREAMLINE;
    assert!(by_hint(&a, 0, 2).is_some_and(|h| h["key"].as_str().unwrap().ends_with("and shown at even times.")));
    a.s.fg_bits = UPSCALER_KEEPS_OUT;
    assert!(
        by_hint(&a, 0, 2).is_some_and(|h| h["key"].as_str().unwrap().starts_with("With this Upscaler NVIDIA's NGX"))
    );
    a.s.fg_bits = 0;
    assert_eq!(by_hint(&a, 0, 2), None, "NGX's DLSS FG: the choice's own line");
}

#[test]
fn a_change_that_waits_for_a_restart_reads_as_what_runs() {
    let d = declared();
    let mut a = At::new();
    a.s.fg_maker = BUILT_IN;
    a.s.fg_bits = WAITS_RESTART;
    a.s.fg_running = 2;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), None, "Auto chosen, 2x still running");
    a.s.fg_skip = 5;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not DLSS FG now");
    assert_eq!(now["key"], "Not DLSS FG now: %s");
    assert!(now["vars"][0]["key"].as_str().unwrap().starts_with("No picture from a temporal Upscaler"));
    a.s.fg_running = 0;
    a.settings.insert("frame_generation", 2);
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "Off chosen, nothing running yet");
    a.s.fg_bits = 0;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (Built-in FG)")), "no restart waiting: the row's value");
}

#[test]
fn the_renderer_says_the_frame_generation_rows_restarts() {
    let d = declared();
    let restarts = |bits: u8| {
        let mut a = At::new();
        a.s.fg_bits = bits;
        ["frame_generation", "frame_generation_by"]
            .into_iter()
            .filter(|k| a.ctx(0, |c| d[*k].restart_when.as_ref().is_some_and(|e| e.eval(c).truth())))
            .collect::<Vec<_>>()
    };
    assert!(restarts(0).is_empty());
    assert_eq!(restarts(WAITS_RESTART), ["frame_generation"]);
    assert_eq!(restarts(WAITS_RESTART | STREAMLINE_RESTART | STREAMLINE), ["frame_generation", "frame_generation_by"]);
    assert_eq!(d["frame_generation_by"].restart_label.as_deref(), Some("Frame generation (Streamline)"));
}

/// `LsRendererStatus.fg_bits`' `LS_FG_THROUGH_RESTART`, and `fg_through`'s `ThroughRow` (`gpu/vk/dlssg_rules.h`).
const THROUGH_RESTART: u8 = 16;
const THROUGH_HIDDEN: u8 = 0;
const THROUGH_SWITCH: u8 = 1;
const THROUGH_AUTO: u8 = 2;
const THROUGH_UPSCALER: u8 = 3;
const THROUGH_CHOICE: u8 = 4;

#[test]
fn dlss_fg_through_follows_the_renderers_row_state() {
    let d = declared();
    let mut a = At::new();
    let hidden = |a: &At| a.ctx(0, |c| d["dlss_fg_through"].hide_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    let locked = |a: &At| a.ctx(0, |c| Rule::first(&d["dlss_fg_through"].locked_when, c));
    let key = |h: Option<J>| h.and_then(|h| h["key"].as_str().map(str::to_owned)).unwrap_or_default();
    let restarts = |a: &At| a.ctx(0, |c| d["dlss_fg_through"].restart_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    a.s.fg_through = THROUGH_HIDDEN;
    assert!(hidden(&a), "nothing to choose: hidden");
    a.s.fg_through = THROUGH_CHOICE;
    assert!(!hidden(&a) && locked(&a).is_none(), "the player's choice");
    assert_eq!(a.hint(&d, "dlss_fg_through", 0), None, "the choice's own line");
    assert_eq!(a.text(&d, "dlss_fg_through", 0), None, "the choice's own name");
    a.s.fg_bits = THROUGH_RESTART;
    assert!(restarts(&a), "its own restart");
    assert!(key(a.hint(&d, "dlss_fg_through", 1)).starts_with("After a restart, NVIDIA's NGX"));
    assert!(key(a.hint(&d, "dlss_fg_through", 0)).starts_with("After a restart, NVIDIA Streamline"));
    a.s.fg_bits = STREAMLINE_RESTART;
    assert!(!restarts(&a), "the Frame generation by row's restart is that row's");
    assert!(
        key(a.hint(&d, "dlss_fg_through", 0)).starts_with("After a restart, NVIDIA Streamline"),
        "but said here too"
    );
    a.s.fg_bits = 0;
    a.s.fg_unavailable = 3;
    assert!(key(a.hint(&d, "dlss_fg_through", 1)).starts_with("DLSS FG is unavailable through NGX"));
    a.s.fg_unavailable = 0;
    a.s.fg_through = THROUGH_SWITCH;
    assert_eq!(a.text(&d, "dlss_fg_through", 0), Some(t("NGX")), "RX_VK_DLSSG=0: NGX whatever is saved");
    assert_eq!(key(locked(&a)), "%s is set: it chooses for this run.");
    a.s.fg_through = THROUGH_AUTO;
    assert!(key(locked(&a)).starts_with("NVIDIA Streamline makes a Fixed multiplier's frames only"));
    a.s.fg_through = THROUGH_UPSCALER;
    assert!(key(locked(&a)).starts_with("With this Upscaler NVIDIA's NGX"));
    assert_eq!(locked(&a), a.hint(&d, "dlss_fg_through", 0), "the lock's reason is its line");
}

#[test]
fn reflex_under_streamline_says_it_is_kept_on_and_its_limit_while_frames_are_made() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "nvidia_reflex", 0), None, "no Streamline: the choice's own");
    a.s.fg_bits = STREAMLINE;
    assert_eq!(a.hint(&d, "nvidia_reflex", 0), Some(t("NVIDIA Streamline keeps Reflex on: Off is On here.")));
    a.s.fg_maker = DLSS;
    let boost = a.hint(&d, "nvidia_reflex", 2).expect("On + Boost");
    let k = boost["key"].as_str().unwrap();
    assert!(k.starts_with("Through NVIDIA Streamline, the GPU's clocks kept up.") && k.contains("116 FPS at 120 Hz"));
}

#[test]
fn hdr_says_why_the_picture_stays_sdr() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "hdr", 1), None, "HDR runs");
    a.s.hdr_sdr_why = 2;
    assert_eq!(a.hint(&d, "hdr", 0), None, "HDR is off");
    assert_eq!(
        a.hint(&d, "hdr", 1),
        Some(t("The picture stays SDR: HDR is off for this display in Windows' display settings."))
    );
    a.s.hdr_sdr_why = 9;
    assert!(
        a.hint(&d, "hdr", 2).unwrap()["key"].as_str().unwrap().starts_with("The picture stays SDR: the display offers")
    );
}

#[test]
fn framegen_auto_names_its_maker_and_by_says_why_dlss_fg_cannot_run_or_is_paused() {
    let d = declared();
    let mut a = At::new();
    a.s.fg_maker = FSR3;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (FSR 3.1 FG)")));
    a.settings.insert("frame_generation", 2);
    assert_eq!(a.text(&d, "frame_generation", 2), None, "Fixed");
    a.s.fg_maker = DLSS;
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "DLSS FG makes them");
    a.s.fg_maker = DLSS_PAUSED;
    assert!(a.hint(&d, "frame_generation_by", 0).unwrap()["key"].as_str().unwrap().starts_with("DLSS FG paused"));
    a.s.fg_maker = FSR3;
    a.s.fg_skip = 4;
    a.s.fg_most = 3;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert_eq!(now["key"], "Not DLSS FG now: %s");
    assert_eq!(now["vars"][0]["vars"][0], json!(3));
    a.settings.insert("frame_generation", 1);
    // (Auto is the renderer's own: its 2x past the display, or the switch; else why DLSS-G made none, as at a fixed one)
    assert_eq!(a.hint(&d, "frame_generation", 1), None);
    a.s.fg_bits = AUTO_NO_FIT;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert!(now["vars"][0]["key"].as_str().unwrap().starts_with("Its 2x is more frames than this display shows"));
    a.s.fg_bits = AUTO_SWITCH;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert!(now["vars"][0]["key"].as_str().unwrap().ends_with("(RX_VK_FG_AUTO_DLSS=0)."));
    a.s.fg_bits = AUTO_DLSS;
    assert_eq!(a.hint(&d, "frame_generation_by", 0).expect("not now")["vars"][0]["vars"][0], json!(3));
    // (Auto by DLSS FG)
    a.s.fg_maker = DLSS;
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (DLSS FG)")));
    assert!(a.hint(&d, "frame_generation", 1).unwrap()["key"].as_str().unwrap().starts_with("NVIDIA DLSS Frame Gen"));
    assert_eq!(a.hint(&d, "frame_generation", 0), None, "another choice than Auto");
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "DLSS FG makes them");
    a.s.fg_maker = FSR3;
    a.s.fg_bits = 0;
    a.settings.insert("frame_generation", 2);
    a.s.fg_unavailable = 2;
    a.s.dlss_why = 3;
    let off = a.hint(&d, "frame_generation_by", 0).expect("cannot");
    assert_eq!(off, with("DLSS FG cannot run: %s", vec![t("DLSS and DLAA: need an NVIDIA RTX GPU.")]));
    a.s.dlss_why = 7;
    let off = a.hint(&d, "frame_generation_by", 0).expect("cannot");
    let start = "DLSS and DLAA: NVIDIA's NGX could not start DLSS (the log says why).";
    assert_eq!(off, with("DLSS FG cannot run: %s", vec![t(start)]));
    assert_eq!(a.hint(&d, "frame_generation_by", 1), None, "Built-in FG chosen");
    a.s.fg_unavailable = 1;
    assert_eq!(
        a.hint(&d, "frame_generation_by", 2).unwrap()["vars"][0],
        t("DLSS Frame Generation is turned off for this run (RX_VK_DLSS_FG=0).")
    );
    a.s.fg_unavailable = 0x80;
    assert_eq!(
        a.hint(&d, "frame_generation_by", 1),
        Some(with("%s is set: it chooses for this run.", vec![json!("RX_VK_DLSS_FG=1")]))
    );
}

#[test]
fn frame_generation_by_fsr4_fg_explicit_and_forced() {
    let d = declared();
    let mut a = At::new();
    let cap_bit = |name: &str| {
        1u32 << host_sys::settings_link::CAP_NAMES.iter().position(|n| *n == name).expect("capability name")
    };
    let amd_without_fsr4 = cap_bit("builtinFg") | cap_bit("fsr3Fg");
    let amd_with_fsr4 = amd_without_fsr4 | cap_bit("fsr4Fg");
    a.caps = Some(LsCapabilities { has: amd_with_fsr4, ..Default::default() });
    a.s.fg_unavailable = 2;
    a.s.dlss_why = 3;
    a.settings.insert("frame_generation", 2);

    // Default saved 0 stays 0 (FSR 3.1 FG on non-DLSS GPUs) until the player explicitly chooses FSR 4 FG (3).
    assert_eq!(a.ctx(0, |c| c.get("framegen.by")), Some(Val::Int(0)));
    assert_eq!(a.ctx(1, |c| c.get("framegen.by")), Some(Val::Int(1)));
    assert_eq!(a.ctx(2, |c| c.get("framegen.by")), Some(Val::Int(2)));
    assert_eq!(a.ctx(3, |c| c.get("framegen.by")), Some(Val::Int(3)));
    assert_eq!(a.text(&d, "frame_generation_by", 3), Some(t("FSR 4 FG")));
    assert_eq!(
        a.hint(&d, "frame_generation_by", 3),
        Some(t("AMD FSR 4 frame generation (ML), made from the scene's depth, motion and camera (up to 2x)."))
    );

    // Saved 3 without fsr4Fg explains the fallback to FSR 3.1 FG; caps = None stays neutral until caps arrive.
    a.caps = Some(LsCapabilities { has: amd_without_fsr4, ..Default::default() });
    assert_eq!(
        a.hint(&d, "frame_generation_by", 3),
        Some(t("FSR 4 FG cannot run on this setup: FSR 3.1 FG makes the frames instead."))
    );
    a.caps = None;
    assert_eq!(
        a.hint(&d, "frame_generation_by", 3),
        Some(t("AMD FSR 4 frame generation (ML), made from the scene's depth, motion and camera (up to 2x)."))
    );
    a.caps = Some(LsCapabilities { has: amd_with_fsr4, ..Default::default() });

    // Forced FSR 4 FG (RX_VK_FSR4_FG=1, framegen_by_fixed == 2) forces value 3, label "FSR 4 FG", and locked hint.
    a.caps.as_mut().unwrap().framegen_by_fixed = 2;
    assert_eq!(a.ctx(0, |c| c.get("framegen.by")), Some(Val::Int(3)));
    assert_eq!(a.ctx(1, |c| c.get("framegen.by")), Some(Val::Int(3)));
    assert_eq!(a.text(&d, "frame_generation_by", 3), Some(t("FSR 4 FG")));
    assert_eq!(
        a.hint(&d, "frame_generation_by", 3),
        Some(with("%s is set: it chooses for this run.", vec![json!("RX_VK_FSR4_FG=1")]))
    );
    a.caps.as_mut().unwrap().framegen_by_fixed = 0;

    // Forced DLSS FG (RX_VK_DLSS_FG=1) keeps value 0.
    a.s.fg_unavailable = 0x80;
    assert_eq!(a.ctx(0, |c| c.get("framegen.by")), Some(Val::Int(0)));
}

#[test]
fn frame_generation_by_fsr4_fg_through_settings_host() {
    use crate::bindings::SettingsHostApi;
    use crate::call::{CallCx, CallHost, Settled, Settlements};
    use crate::manifest::{Reader, Version, parse_toml};
    use crate::services::Services;
    use crate::services::settings_host::FAKE_RENDERER;
    use crate::settings::decl::{SettingDecl, decl_of};
    use crate::settings::options::{MemOptions, OptionsFile};
    use crate::{ApiResult, CallbackId, Json, ModId, Promise, Value};
    use host_sys::settings_link::{CAP_NAMES, fake_set};
    use std::sync::Arc;

    struct NoHost;
    impl CallHost for NoHost {
        fn promise(&mut self) -> Promise {
            unreachable!()
        }
        fn call_now(&mut self, _: CallbackId) -> ApiResult<Value> {
            unreachable!()
        }
        fn keep(&mut self, _: CallbackId) {}
        fn release(&mut self, _: CallbackId) {}
        fn charge(&mut self, _: usize) -> Option<crate::call::HeapCharge> {
            None
        }
        fn fault(&mut self, _: &str, _: &str) {}
    }

    let _one = FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    let cap_bit = |name: &str| 1u32 << CAP_NAMES.iter().position(|n| *n == name).expect("capability name");
    let amd_without_fsr4 = cap_bit("builtinFg") | cap_bit("fsr3Fg");
    let amd_with_fsr4 = amd_without_fsr4 | cap_bit("fsr4Fg");
    let status = LsRendererStatus { fg_unavailable: 2, dlss_why: 3, fg_running: 2, ..Default::default() };

    let main = game_sites::MainThread::for_tests();
    let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
    let man = parse_toml(&std::fs::read(path).expect("graphics mod.toml"), Reader::System).expect("parse");
    let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
    let options = Arc::new(MemOptions::default());
    options.set_line("frame_generation", "2");
    options.set_line("frame_generation_by", "3");
    let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
    *services.settings.borrow_mut() = crate::settings::service::Settings::new(options.clone(), Box::new(|_, _| None));
    services.settings.borrow_mut().declare_native("system/graphics", Version::new(1, 0, 0), &decls);
    let fire = || services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
    fire();

    let menu = ModId::new("system/menu");
    let mut host = NoHost;
    let mut cx = CallCx::on_main(&main, &menu, &mut host);
    let keys = Json::from_value(&json!(["frame_generation_by"])).expect("keys");
    let pages = Json::from_value(&json!([])).expect("pages");
    let settlements = Arc::new(Settlements::default());
    let settle_action = |cx: &mut CallCx<'_>, id: u64, val: Option<i64>| -> Result<(), String> {
        match val {
            Some(v) => {
                SettingsHostApi::set(&services, cx, "frame_generation_by", v, settlements.promise(id)).expect("set")
            }
            None => {
                SettingsHostApi::reset(&services, cx, "frame_generation_by", settlements.promise(id)).expect("reset")
            }
        }
        let (_, settled) = settlements.take(&main).into_iter().next().expect("settled");
        match settled {
            Settled::Whole(Ok(_)) => {
                fire();
                Ok(())
            }
            Settled::Whole(Err(e)) => Err(e.fields[0].clone().unwrap_or_default()),
            Settled::Part { .. } => unreachable!(),
        }
    };

    // 1. Saved 3 on AMD without fsr4Fg: choiceNeeds hides 0 and 3 from picking, row keeps 3 and shows fallback hint.
    fake_set(Some(LsCapabilities { has: amd_without_fsr4, ..Default::default() }), Some(status.clone()));
    let d_no = SettingsHostApi::decls(&services, &mut cx, &keys, &pages).expect("decls").to_value().expect("value");
    assert_eq!(d_no["decls"][0]["notPickable"], json!([0, 3]));
    let r_fb = SettingsHostApi::rows(&services, &mut cx, &keys).expect("rows").to_value().expect("value");
    assert_eq!(r_fb[0]["value"], json!(3));
    assert_eq!(r_fb[0]["text"], json!("FSR 4 FG"));
    assert_eq!(r_fb[0]["hint"], json!("FSR 4 FG cannot run on this setup: FSR 3.1 FG makes the frames instead."));
    assert_eq!(settle_action(&mut cx, 1, Some(3)), Err("off_step".to_owned()), "3 is notPickable without fsr4Fg");
    assert_eq!(settle_action(&mut cx, 2, Some(2)), Ok(()), "stepping to FSR 3.1 FG (2) works");
    assert_eq!(options.line("frame_generation_by").as_deref(), Some("2"));

    // 2. AMD with fsr4Fg: choiceNeeds hides only 0; stepping to 3/2/1 works, 0 rejected.
    // Note: system/graphics rows are shared system mods, so SettingsHostApi::reset rejects with unknown_row
    // and rows.tsx's resetRow calls set(d, default = 0), which is off_step on non-DLSS GPUs (pre-existing).
    fake_set(Some(LsCapabilities { has: amd_with_fsr4, ..Default::default() }), Some(status));
    let d_yes = SettingsHostApi::decls(&services, &mut cx, &keys, &pages).expect("decls").to_value().expect("value");
    assert_eq!(d_yes["decls"][0]["notPickable"], json!([0]));
    assert_eq!(d_yes["decls"][0]["default"], json!(0));
    assert_eq!(
        settle_action(&mut cx, 3, Some(0)),
        Err("off_step".to_owned()),
        "0 (DLSS FG) is notPickable without dlssFg"
    );
    assert_eq!(settle_action(&mut cx, 4, Some(3)), Ok(()), "stepping to FSR 4 FG (3) works when fsr4Fg is present");
    assert_eq!(options.line("frame_generation_by").as_deref(), Some("3"));
    let r_ok = SettingsHostApi::rows(&services, &mut cx, &keys).expect("rows").to_value().expect("value");
    assert_eq!(
        r_ok[0]["hint"],
        json!("AMD FSR 4 frame generation (ML), made from the scene's depth, motion and camera (up to 2x).")
    );
    assert_eq!(settle_action(&mut cx, 5, Some(1)), Ok(()), "stepping to Built-in FG (1) works");
    assert_eq!(options.line("frame_generation_by").as_deref(), Some("1"));
    assert_eq!(settle_action(&mut cx, 6, None), Err("unknown_row".to_owned()), "host.reset is player-mod only");

    fake_set(None, None);
}

#[test]
fn dynamic_resolution_says_nothing_before_the_start() {
    let d = declared();
    let a = At::new();
    assert_eq!((a.text(&d, "dynamic_resolution", 1), a.hint(&d, "dynamic_resolution", 1)), (None, None));
    let a = At { dynres: Some(true), ..At::new() };
    assert_eq!(a.text(&d, "dynamic_resolution", 1), Some(t("On")));
    assert!(a.hint(&d, "dynamic_resolution", 0).is_some_and(|h| h["key"].as_str().unwrap().starts_with("Fixed")));
}

#[test]
fn the_nfc_scan_says_what_it_did() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "scan_tag", 0), None);
    a.s.nfc_scan = 3;
    assert_eq!(
        a.hint(&d, "scan_tag", 0),
        Some(t("No tag was found in ten seconds. Hold it flat on the controller's logo and scan again."))
    );
    a.s.nfc_scan = 2;
    a.s.nfc_scan_name[..5].copy_from_slice(b"Epona");
    let saved = a.hint(&d, "scan_tag", 0).expect("saved");
    assert!(saved["key"].as_str().unwrap().starts_with("Saved as \"%s\""));
    assert_eq!(saved["vars"][0], json!("Epona"));
}

#[test]
fn the_games_upscaler_says_why_xess_is_not_offered() {
    let d = declared();
    let mut a = At::new();
    let own = t("The game's own network.");
    a.hint = own.clone();
    a.caps = Some(LsCapabilities::default());
    assert_eq!(a.hint(&d, "dlss", 0), Some(own.clone()), "every one offered");
    let xess = b"Intel XeSS: off for this run (RX_VK_XESS=0).";
    a.caps.as_mut().unwrap().upscaler_why[2][..xess.len()].copy_from_slice(xess);
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(with("%s %s", vec![own, t("Intel XeSS: off for this run (RX_VK_XESS=0).")]))
    );
    assert_eq!(a.hint(&d, "dlss", 1), None, "another upscaler: its own line");
}

#[test]
fn the_games_upscaler_says_when_it_falls_back_on_this_gpu() {
    let d = declared();
    let mut a = At::new();
    let own = t("The game's own network.");
    let cap_bit = |name: &str| {
        1u32 << host_sys::settings_link::CAP_NAMES.iter().position(|n| *n == name).expect("capability name")
    };
    let fsr3_bit = cap_bit("fsr3");
    let sgsr2_bit = cap_bit("sgsr2");
    let fb_both = t(
        "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); FSR 3.1, GSR 2 or MAKO may look sharper.",
    );
    let fb_fsr3 = t(
        "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); FSR 3.1 or MAKO may look sharper.",
    );
    let fb_sgsr2 = t(
        "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); GSR 2 or MAKO may look sharper.",
    );
    let fb_mako = t(
        "Fallback upscaling on this GPU (no native matrix multiplies for the game's network); MAKO may look sharper.",
    );
    let sw_both = t(
        "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); FSR 3.1, GSR 2 or MAKO may run faster.",
    );
    let sw_fsr3 = t(
        "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); FSR 3.1 or MAKO may run faster.",
    );
    let sw_sgsr2 = t(
        "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); GSR 2 or MAKO may run faster.",
    );
    let sw_mako = t(
        "Software matrix multiplies on this GPU (no native matrix multiplies for the game's network); MAKO may run faster.",
    );
    a.hint = own.clone();
    a.s.row_bits = host_sys::settings_link::ROW_GAME_UPSCALE_FALLBACK;
    assert_eq!(a.hint(&d, "dlss", 0), Some(fb_mako.clone()), "before caps arrive, only always-available MAKO is named");
    a.s.row_bits = host_sys::settings_link::ROW_GAME_UPSCALE_SOFTWARE;
    assert_eq!(a.hint(&d, "dlss", 0), Some(sw_mako.clone()), "before caps arrive, software hint names MAKO only");
    a.s.row_bits = 0;
    a.caps = Some(LsCapabilities { has: fsr3_bit | sgsr2_bit, ..LsCapabilities::default() });
    assert_eq!(a.hint(&d, "dlss", 0), Some(own.clone()), "native coopmat/WMMA16 GPU keeps default line");
    a.s.row_bits = host_sys::settings_link::ROW_GAME_UPSCALE_FALLBACK;
    assert_eq!(a.hint(&d, "dlss", 0), Some(fb_both.clone()), "fallback GPU with fsr3 + sgsr2 names all three");
    a.caps.as_mut().unwrap().has = fsr3_bit;
    assert_eq!(a.hint(&d, "dlss", 0), Some(fb_fsr3), "fallback GPU with fsr3 only omits GSR 2");
    a.caps.as_mut().unwrap().has = sgsr2_bit;
    assert_eq!(a.hint(&d, "dlss", 0), Some(fb_sgsr2), "fallback GPU with sgsr2 only omits FSR 3.1");
    a.caps.as_mut().unwrap().has = 0;
    assert_eq!(a.hint(&d, "dlss", 0), Some(fb_mako), "fallback GPU without push descriptors names MAKO only");
    a.s.row_bits = host_sys::settings_link::ROW_GAME_UPSCALE_SOFTWARE;
    a.caps.as_mut().unwrap().has = fsr3_bit | sgsr2_bit;
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(sw_both.clone()),
        "software-multiplies path with fsr3 + sgsr2 names all three"
    );
    a.caps.as_mut().unwrap().has = fsr3_bit;
    assert_eq!(a.hint(&d, "dlss", 0), Some(sw_fsr3), "software-multiplies path with fsr3 only omits GSR 2");
    a.caps.as_mut().unwrap().has = sgsr2_bit;
    assert_eq!(a.hint(&d, "dlss", 0), Some(sw_sgsr2), "software-multiplies path with sgsr2 only omits FSR 3.1");
    a.caps.as_mut().unwrap().has = 0;
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(sw_mako),
        "software-multiplies path without push descriptors names MAKO only"
    );
    a.caps.as_mut().unwrap().has = fsr3_bit | sgsr2_bit;
    let xess = b"Intel XeSS: off for this run (RX_VK_XESS=0).";
    a.caps.as_mut().unwrap().upscaler_why[2][..xess.len()].copy_from_slice(xess);
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(with("%s %s", vec![sw_both, t("Intel XeSS: off for this run (RX_VK_XESS=0).")])),
        "unavailable-upscaler reasons still append to the software-multiplies base line"
    );
    a.s.row_bits = host_sys::settings_link::ROW_GAME_UPSCALE_FALLBACK;
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(with("%s %s", vec![fb_both, t("Intel XeSS: off for this run (RX_VK_XESS=0).")])),
        "unavailable-upscaler reasons still append to the fallback base line"
    );
    assert_eq!(a.hint(&d, "dlss", 1), None, "other upscalers keep their own line");
}

#[test]
fn the_rows_lines_by_value_are_the_old_renderers() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(
        a.hint(&d, "frame_pacing", 0),
        Some(t("As soon as it is ready. Frame generation's fixed multipliers show each frame at its own time."))
    );
    assert_eq!(a.hint(&d, "invert_mouse_vertical", 0), None, "no line Off");
    // (one line for every upscaler, model and Render resolution)
    for (dlss, model, resolution) in [(0, 1, 4), (1, 0, 3), (1, 1, 4), (3, 2, 3), (6, 0, 1), (9, 0, 1), (10, 0, 4)] {
        a.settings.insert("dlss", dlss);
        a.settings.insert("dlss_model", model);
        a.settings.insert("resolution", resolution);
        for value in [0, 60] {
            assert_eq!(
                a.hint(&d, "sharpness", value),
                Some(t("A good start with this upscaler: around 50–80%.")),
                "{dlss} {model} {resolution}"
            );
        }
    }
    a.settings.insert("dlss", 0);
    let mult4 = a.hint(&d, "frame_generation_multiplier", 4).unwrap();
    assert_eq!(mult4["key"], "%s\n%s");
    assert_eq!(mult4["vars"][0], with("%d generated frames between each real frame.", vec![json!(3)]));
    assert_eq!(mult4["vars"][1], json!("[Real]  +  +  +  [Real]"));
    a.s.fg_maker = FSR3;
    let mult2 = a.hint(&d, "frame_generation_multiplier", 2).unwrap();
    assert_eq!(mult2["key"], "%s\n%s");
    assert_eq!(mult2["vars"][0], t("1 generated frame between each real frame (AMD FSR 3.1)."));
    assert_eq!(mult2["vars"][1], json!("[Real]  +  [Real]"));
    a.settings.insert("dlss", 2);
    assert_eq!(
        a.hint(&d, "resolution", 8),
        Some(t("FSR's Quality mode, 1.5x: the sharpest of AMD's upscaling modes."))
    );
    assert_eq!(a.hint(&d, "resolution", 5), None, "42% is no FSR step");
    a.settings.insert("dlss", 7);
    assert_eq!(
        a.hint(&d, "resolution", 9),
        Some(t("A steady size, stretched to the output: lower is faster, and blurrier."))
    );
    a.settings.insert("microphone", 1);
    a.s.mic_state = 1;
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Stop test")));
    a.settings.insert("microphone", 0);
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Microphone Off")));
    a.caps = Some(LsCapabilities::default());
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Unavailable")), "no microphone here");
}

#[test]
fn a_list_choices_line_compares_it() {
    use super::facts::{aspect_compare, output_compare};
    let d = declared();
    struct V(i64, i64);
    impl Names for V {
        fn get(&self, k: &str) -> Option<Val> {
            Some(Val::Int(if k == "value" { self.0 } else { self.1 }))
        }
    }
    // (the monitor's shape, the row's value 1)
    let shape = |s: &str| Rule::first(&d["ultrawide"].hint_when, &V(1, aspect_compare(s)));
    assert_eq!(
        shape("21:9"),
        Some(t("Wider than 16:9: the camera sees more at the sides. The HUD and menus keep the middle 16:9."))
    );
    assert!(shape("4:3").unwrap()["key"].as_str().unwrap().starts_with("Narrower than 16:9"));
    assert_eq!(shape(""), None, "not known: Monitor's shape's own hint");
    assert_eq!(Rule::first(&d["ultrawide"].hint_when, &V(0, aspect_compare("21:9"))), None, "the game's 16:9: its own");
    let size = |z: &LsSize, n: Option<&LsSize>| Rule::first(&d["output_res"].hint_when, &V(1, output_compare(z, n)));
    let native = LsSize { w: 2560, h: 1440, native: 1, ..LsSize::default() };
    assert!(size(&native, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Your screen's own size"));
    let big = LsSize { w: 3840, h: 2160, ..LsSize::default() };
    assert!(size(&big, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Larger than your screen"));
    let small = LsSize { w: 1280, h: 720, ..LsSize::default() };
    assert!(size(&small, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Smaller than your screen"));
    assert_eq!(size(&small, None), None);
    let custom = LsSize { w: 3000, h: 1500, custom: 1, ..Default::default() };
    assert_eq!(size(&custom, None), Some(t("Your own size, from Custom output size below.")));
}

#[test]
fn the_rows_state_the_game_is_given_words_them() {
    let d = declared();
    let mut a = At::new();
    for (status, label) in [
        (0, "Start"),
        (1, "Set it down"),
        (2, "Done"),
        (3, "No motion controller"),
        (4, "Motion controls are off"),
        (5, "Calibration interrupted"),
    ] {
        a.s.gyro_calibration = status;
        assert_eq!(a.text(&d, "recalibrate_gyro", 0), Some(t(label)));
    }
    a.gyro = 2;
    assert_eq!(a.text(&d, "motion_controls", 1), Some(t("On (gyro found)")));
    a.gyro = 1;
    assert_eq!(a.text(&d, "motion_controls", 0), Some(t("Off (no gyro on this pad)")));
    a.gyro = -1;
    assert_eq!(a.text(&d, "motion_controls", 1), None, "not known: the choice's own");
    a.s.row_bits = 1 << 5;
    assert_eq!(a.text(&d, "dlss_model", 0), Some(t("CNN (E)")));
    assert!(a.hint(&d, "dlss_model", 0).is_some(), "the CNN line on a small card");
    assert_eq!(a.text(&d, "dlss_model", 1), None);
    a.s.dlss_env_preset = b'0';
    assert_eq!(a.text(&d, "dlss_model", 2), Some(t("NVIDIA default (RX_VK_DLSS_PRESET)")));
    a.s.dlss_env_preset = b'K';
    assert_eq!(a.text(&d, "dlss_model", 2), Some(with("Preset %c (RX_VK_DLSS_PRESET)", vec![json!("K")])));
    assert_eq!(a.text(&d, "pad_speaker_sync", -30), Some(with("TV waits %d ms", vec![json!(30)])));
    assert_eq!(a.text(&d, "pad_speaker_sync", 0), Some(with("%d ms", vec![json!(0)])));
    assert_eq!(a.text(&d, "pad_speaker_sync", 40), Some(with("Controller waits %d ms", vec![json!(40)])));
    assert_eq!(a.text(&d, "dlss5_skin", 74), Some(with("%d.%02d", vec![json!(0), json!(74)])));
    assert_eq!(a.text(&d, "dlss5_skin", -2), Some(t("Follows local structure")));
    a.s.vibration = 3;
    assert_eq!(a.text(&d, "test_vibration", 0), Some(t("HD rumble")));
    a.s.vibration = 15;
    assert_eq!((a.text(&d, "test_vibration", 0), a.hint(&d, "test_vibration", 0)), (Some(t("Motors")), Some(t(""))));
    a.s.pipeline_list = 3;
    assert_eq!(a.text(&d, "save_pipeline_list", 0), Some(t("Not saved")));
    a.missing = true;
    assert_eq!(a.hint(&d, "microphone", 3), Some(t("Not plugged in: Default stands in until it is back.")));
    a.s.row_bits = 1 << 3;
    assert_eq!(a.text(&d, "output_device", 0), Some(t("Overridden by HOS_AUDIO_DEVICE")));
}

#[test]
fn dlss5s_rows_hide_lock_and_show_their_preset_from_the_data() {
    let d = declared();
    let mut a = At::new();
    let hidden = |a: &At, k: &str| a.ctx(0, |c| d[k].hide_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    for (dlss, hide) in [(0, true), (1, false), (2, false), (3, false), (4, true), (5, true), (6, true), (7, true)] {
        a.settings.insert("dlss", dlss);
        assert_eq!(hidden(&a, "dlss5_preset"), hide, "Upscaler {dlss}");
        assert_eq!(hidden(&a, "dlss5_skin"), hide);
    }
    let preset = a.ctx(0, |c| c.get(d["dlss5_preset"].value_from.as_deref().unwrap()));
    assert_eq!(preset, Some(Val::Int(0)), "every row at Default");
    assert_eq!(
        a.ctx(0, |c| Rule::first(&d["dlss5_preset"].locked_when, c)),
        Some(t("Change a row below to make your Custom set."))
    );
    a.settings.insert("dlss5_detail", 3);
    assert_eq!(a.ctx(0, |c| c.get("dlss5.preset")), Some(Val::Int(1)), "a row moved: Custom");
    assert_eq!(a.ctx(1, |c| Rule::first(&d["dlss5_preset"].text_when, c)), Some(t("Custom")));
    assert!(a.ctx(0, |c| Rule::first(&d["dlss5_intensity"].locked_when, c)).is_none(), "no strengths row: Applied");
    a.settings.insert("dlss5_strengths", 1);
    assert!(a.ctx(0, |c| Rule::first(&d["dlss5_intensity"].locked_when, c)).is_some(), "strengths not Applied");
    a.settings.insert("sim_turf_actor_blades", 150);
    a.settings.insert("sim_turf_actor_reach", 100);
    a.settings.insert("sim_turf_actor_fade_start", 43);
    let p = a.ctx(0, |c| c.get("simTurf.preset"));
    assert_eq!(p, Some(Val::Int(4)));
    assert_eq!(a.ctx(4, |c| Rule::first(&d["sim_turf_actor_preset"].text_when, c)), Some(t("Extreme")));
}

#[test]
fn unavailable_turf_shows_the_original_fallback_and_locks_the_choice() {
    let d = declared();
    let row = &d["sim_turf_actor_renderer"];
    let mut a = At::new();
    a.caps = Some(LsCapabilities::default());
    assert_eq!(a.ctx(2, |c| Rule::first(&row.text_when, c)), Some(t("Original")));
    assert!(a.ctx(2, |c| Rule::first(&row.locked_when, c)).is_some());
}

/// The Aspect ratio is locked only where something else chooses the picture (`HOS_ASPECT`). An Output resolution of any
/// shape, on any monitor (a 16:9 one too), leaves the choice to the player: the two rows move each other (a third
/// shape's size shows that shape, `settings::service`'s `options_value`). The Handheld profile takes it too, as v4.1.0
/// did: the game's 16:9 or the monitor's shape at the handheld size.
#[test]
fn the_aspect_ratio_is_locked_only_where_something_else_chooses_the_picture() {
    use crate::services::output::{Output, Screens, Start};
    let d = declared();
    let row = &d["ultrawide"];
    let caps = |screen: (u32, u32)| {
        let start = Start { ultrawide: true, size: (2560, 1440), ..Start::default() };
        let modes = vec![(3440, 1440), (2560, 1080), (2560, 1440), (1920, 1080), (1024, 768), screen];
        let o = Output::new(start, Screens { modes, window: Some(screen), main: Some(screen) });
        let mut c = LsCapabilities::default();
        o.capabilities(&mut c);
        c
    };
    // (the Output resolution's value of a size: the game's own 0, then the list's)
    let value_of = |c: &LsCapabilities, size: (u16, u16)| {
        let at = c.sizes().iter().position(|z| (z.w, z.h) == size).expect("listed");
        i64::try_from(at).expect("small") + 1
    };
    let mut a = At::new();
    let locked = |a: &At| a.ctx(1, |c| Rule::first(&row.locked_when, c));
    let shown = |a: &At| a.ctx(1, |c| Rule::first(&row.text_when, c));
    let wide = caps((3440, 1440));
    a.settings.insert("output_res", value_of(&wide, (2560, 1440)));
    a.settings.insert("handheld_profile", 0);
    a.caps = Some(wide);
    assert_eq!((locked(&a), shown(&a)), (None, None), "21:9 monitor, 16:9 output: the player's choice");
    // (the game's own 2048x1152, and a size of the monitor's shape: the rows move each other)
    for size in [None, Some((2560, 1080)), Some((3440, 1440))] {
        a.settings.insert("output_res", size.map_or(0, |z| value_of(a.caps.as_ref().expect("caps"), z)));
        assert_eq!((locked(&a), shown(&a)), (None, None), "{size:?}: the player's choice");
    }
    // (a 16:9 size past the widening budget at the monitor's shape: the picture the host draws for it, 5120x2144)
    a.settings.insert("output_res", value_of(a.caps.as_ref().expect("caps"), (5120, 2880)));
    assert_eq!(locked(&a), None, "5120x2880 at 21:9 is drawn 5120x2144");
    a.settings.insert("output_res", value_of(a.caps.as_ref().expect("caps"), (3840, 2160)));
    assert_eq!(locked(&a), None, "3840x2160 at 21:9 is drawn 5120x2144");

    a.settings.insert("handheld_profile", 1);
    for value in [0, 1] {
        let at = |c: &Ctx<'_>| (Rule::first(&row.locked_when, c), Rule::first(&row.text_when, c));
        assert_eq!(a.ctx(value, at), (None, None), "the Handheld profile at {value}: the player's choice");
    }
    a.settings.insert("handheld_profile", 0);

    // (a size of a third shape: the row shows it as its own value and moves the size back, never locked)
    let four_three = value_of(a.caps.as_ref().expect("caps"), (1024, 768));
    a.settings.insert("output_res", four_three);
    assert_eq!((locked(&a), shown(&a)), (None, None), "a 4:3 Output resolution: the player's choice");

    // (a 16:9 monitor: the other shapes are still the player's)
    let sixteen_nine = caps((1920, 1080));
    a.settings.insert("output_res", value_of(&sixteen_nine, (1920, 1080)));
    a.caps = Some(sixteen_nine);
    assert_eq!((locked(&a), shown(&a)), (None, None), "a 16:9 monitor: the player's choice");
}

/// Texts of the rows' data no strings file has yet (English until translated): every other sentence the data says is
/// a key of the menu's strings, so a sentence moved into the data letter for letter keeps its translations.
const UNTRANSLATED: &[&str] = &[
    "%dx%d", // (the Render resolution's 3D size: digits in every language)
    "DLSS FG (Streamline)",
    "NGX", // (the DLSS FG through row's value under RX_VK_DLSSG=0: NVIDIA's name, as its option)
    "CNN (E)",
    "Preset %c (RX_VK_DLSS_PRESET)",
    "%d.%02d",
    "FSR 4 FG",
];

#[test]
fn every_sentence_still_has_its_translation() {
    fn texts<'a>(o: &'a super::when::Out, out: &mut Vec<&'a str>) {
        o.texts(out);
    }
    let d = declared();
    let path = format!("{}/../../mods/menu/strings/de.json", env!("CARGO_MANIFEST_DIR"));
    let de: serde_json::Map<String, J> = serde_json::from_slice(&std::fs::read(path).expect("de.json")).expect("json");
    let mut said = Vec::new();
    for n in d.values() {
        for r in n.hint_when.iter().chain(&n.text_when).chain(&n.locked_when).chain(&n.note_when) {
            texts(&r.out, &mut said);
        }
    }
    let missing: Vec<&str> =
        said.iter().copied().filter(|s| !s.is_empty() && !de.contains_key(*s) && !UNTRANSLATED.contains(s)).collect();
    assert!(missing.is_empty(), "no translation, and not on UNTRANSLATED: {missing:#?}");
    let gone: Vec<&&str> = UNTRANSLATED.iter().filter(|u| !said.contains(u) || de.contains_key(**u)).collect();
    assert!(gone.is_empty(), "off UNTRANSLATED (said no more, or translated now): {gone:?}");
}

/// The Render resolution row's notes: each twelfth's 3D size computed from `LsRendererStatus.picture_size`, none at Auto.
#[test]
fn render_resolution_says_each_shares_size() {
    let d = declared();
    let mut a = At::new();
    a.s.picture_size = [3840, 2160];
    assert_eq!(a.note(&d, "resolution", 6), Some(with("%dx%d", vec![json!(1920), json!(1080)])), "4K 16:9 at 50%");
    assert_eq!(a.note(&d, "resolution", 12), Some(with("%dx%d", vec![json!(3840), json!(2160)])), "100%");
    assert_eq!(a.note(&d, "resolution", 0), None, "Auto: its size moves as it runs");
    assert_eq!(a.note(&d, "resolution", 13), None, "past the row");
    // (saved DLSS on a GPU without DLSS: renderer reports running_upscaler = GAME (1), which snaps 33% (4/12) to 50% (6/12))
    a.settings.insert("dlss", 1);
    a.s.running_upscaler = 1; // GAME + 1
    assert_eq!(
        a.note(&d, "resolution", 4),
        Some(with("%dx%d", vec![json!(1920), json!(1080)])),
        "DLSS fallback to Game's own snaps 33% to 50% (1920x1080)"
    );
}

/// Dynamic res. min.'s notes: each floor's 3D size, the Render resolution value of its share (33% to 75%).
#[test]
fn drs_min_says_each_floors_size() {
    let d = declared();
    let mut a = At::new();
    a.s.picture_size = [3840, 2160]; // (the picture's whole size)
    a.settings.insert("dlss", 2); // (AMD FSR 3.1: every floor)
    for (choice, w, h) in
        [(0, 1280, 720), (1, 1600, 900), (2, 1920, 1080), (3, 2240, 1260), (4, 2560, 1440), (5, 2880, 1620)]
    {
        assert_eq!(
            a.note(&d, "drs_min_scale", choice),
            Some(with("%dx%d", vec![json!(w), json!(h)])),
            "choice {choice}"
        );
    }
    assert_eq!(a.note(&d, "drs_min_scale", 6), None, "past the row");
    // (Game's own: the fixed ladder has no 58%, Dynamic resolution has; its floor is 50%)
    a.settings.insert("dlss", 0);
    for (choice, w, h) in [(0, 1920, 1080), (1, 1920, 1080), (3, 2240, 1260), (4, 2560, 1440)] {
        assert_eq!(
            a.note(&d, "drs_min_scale", choice),
            Some(with("%dx%d", vec![json!(w), json!(h)])),
            "Game's own {choice}"
        );
    }
    // (DLSS skips 42%: 50%; floors are cut from the whole picture)
    a.settings.insert("dlss", 1);
    assert_eq!(a.note(&d, "drs_min_scale", 3), Some(with("%dx%d", vec![json!(2240), json!(1260)])), "DLSS 58%");
    assert_eq!(a.note(&d, "drs_min_scale", 1), Some(with("%dx%d", vec![json!(1920), json!(1080)])), "DLSS 42%");
}

/// Frame generation by shows only while Frame generation makes frames (its `shownIf`).
#[test]
fn frame_generation_by_hides_with_frame_generation_off() {
    use crate::manifest::{Reader, parse_toml};
    let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
    let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
    let by = man.settings.iter().find(|s| s.id == "frame_generation_by").expect("frame_generation_by");
    assert_eq!(by.shown_if.as_deref(), Some("frame_generation"));
}

#[test]
fn framegen_rows_wire_live_ux_and_display_hz_hints() {
    let d = declared();
    assert_eq!(d["frame_rate_cap"].first, -2, "frame_rate_cap choice index 2 (default 60 FPS) is INI 0");

    let mut a = At::new();
    a.caps = Some(LsCapabilities { refresh_mhz: 120_000, ..LsCapabilities::default() });
    a.settings.insert("frame_generation", 1); // Auto
    a.settings.insert("frame_generation_target", 0); // Display Hz (120)
    a.settings.insert("frame_generation_multiplier", 2);
    a.settings.insert("frame_rate_cap", 0); // default 60 FPS (choice index 2 + first -2 = 0)

    assert_eq!(a.text(&d, "frame_generation_target", 0), Some(with("%s (%d)", vec![t("Display Hz"), json!(120)])));
    let expected_60_to_120 = with(
        "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
        vec![json!(60), json!(120), json!(2), json!(2), json!(60)],
    );
    assert_eq!(a.hint(&d, "frame_generation", 1), Some(expected_60_to_120.clone()));
    assert_eq!(a.hint(&d, "frame_generation_target", 0), Some(expected_60_to_120.clone()));
    assert_eq!(a.hint(&d, "frame_rate_cap", 0), Some(expected_60_to_120));

    // Uneven ratio (45 FPS = choice 0 + first -2 = -2 -> 120 Hz) warns with divisors "30, 40, 60".
    a.settings.insert("frame_rate_cap", -2);
    let expected_warn = with(
        "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
        vec![json!(45), json!(120), json!(120), json!("30, 40, 60")],
    );
    assert_eq!(a.hint(&d, "frame_generation", 1), Some(expected_warn.clone()));
    assert_eq!(a.hint(&d, "frame_rate_cap", -2), Some(expected_warn));

    // Frame generation Off + handheld: capHint shows handheld callout, frame_generation keeps its own hint.
    a.settings.insert("frame_generation", 0);
    a.caps = Some(LsCapabilities { refresh_mhz: 90_000, ..LsCapabilities::default() });
    a.s.row_bits = host_sys::settings_link::ROW_HANDHELD;
    assert_eq!(a.hint(&d, "frame_generation", 0), None);
    assert_eq!(
        a.hint(&d, "frame_rate_cap", 0),
        Some(t("> 90 Hz handheld: 30, 45, or 90 FPS divides evenly for smooth pacing."))
    );
}

#[test]
fn drs_min_rounds_height_up_and_resolution_options_are_ascending() {
    let d = declared();
    let mut a = At::new();
    a.s.picture_size = [4416, 1864];
    a.settings.insert("dlss", 2); // AMD FSR 3.1
    assert_eq!(
        a.note(&d, "drs_min_scale", 0),
        Some(with("%dx%d", vec![json!(1472), json!(622)])),
        "4416x1864 at 4/12 rounds both axes up, matching C++ share_size"
    );

    use crate::manifest::{Reader, SettingType, parse_toml};
    let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
    let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
    let res = man.settings.iter().find(|s| s.id == "resolution").expect("resolution");
    assert!(res.native.shown_order.is_empty(), "ascending options need no shownOrder");
    assert_eq!(
        res.kind,
        SettingType::Choice {
            options: vec!["33%", "42%", "50%", "58%", "67%", "75%", "83%", "92%", "100%"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    );
}

/// Dynamic res. min.'s `hintWhen`: reports the active clamp with the unified template when the saved floor is
/// unsupported by the active upscaler, and stays clear when supported.
#[test]
fn drs_min_clamped_hint_explains_saved_to_effective_floor() {
    let d = declared();
    let mut a = At::new();

    // DLSS skips 42% (option 1 -> effective 50%); 33% (option 0) and 50..75% are supported.
    // Because 42% is not offered on DLSS, 33% uses the 50%-referencing hint rather than mentioning 42%.
    a.settings.insert("dlss", 1);
    assert_eq!(
        a.hint(&d, "drs_min_scale", 0),
        Some(t("Looks blurry in heavy scenes. Use only when 50% still cannot hold your target FPS.")),
        "DLSS 33% hint references 50% (not unsupported 42%)"
    );
    assert_eq!(
        a.hint(&d, "drs_min_scale", 1),
        Some(with(super::facts::DRS_MIN_CLAMPED_HINT, vec![json!(42), json!(50), t("NVIDIA DLSS"), json!(42)])),
        "DLSS clamps saved 42% to 50%"
    );
    assert_eq!(a.hint(&d, "drs_min_scale", 2), None, "DLSS supports 50%");

    // Game's own starts at 50%: 33% (option 0) and 42% (option 1) both clamp to 50%.
    a.settings.insert("dlss", 0);
    assert_eq!(
        a.hint(&d, "drs_min_scale", 0),
        Some(with(super::facts::DRS_MIN_CLAMPED_HINT, vec![json!(33), json!(50), t("Game's own"), json!(33)])),
        "Game's own clamps saved 33% to 50%"
    );
    assert_eq!(
        a.hint(&d, "drs_min_scale", 1),
        Some(with(super::facts::DRS_MIN_CLAMPED_HINT, vec![json!(42), json!(50), t("Game's own"), json!(42)])),
        "Game's own clamps saved 42% to 50%"
    );
    assert_eq!(a.hint(&d, "drs_min_scale", 2), None, "Game's own supports 50%");

    // FSR 4 supports all 6 stops (33%..75%).
    a.settings.insert("dlss", 3);
    for opt in 0..=5 {
        assert_eq!(a.hint(&d, "drs_min_scale", opt), None, "FSR 4 supports option {opt}");
    }

    // F3: When selected upscaler (XeSS = 4) falls back to Game's own (running_upscaler = 1), clamp hint and pixel
    // notes must follow the running engine (Game's own clamps 42% -> 50%).
    a.settings.insert("dlss", 4);
    a.s.running_upscaler = 1; // Game's own + 1
    a.s.picture_size = [3840, 2160];
    assert_eq!(
        a.hint(&d, "drs_min_scale", 1),
        Some(with(super::facts::DRS_MIN_CLAMPED_HINT, vec![json!(42), json!(50), t("Game's own"), json!(42)])),
        "XeSS fallback to Game's own clamps 42% to 50%"
    );
    assert_eq!(
        a.note(&d, "drs_min_scale", 1),
        Some(with("%dx%d", vec![json!(1920), json!(1080)])),
        "XeSS fallback to Game's own shows 50% size (1920x1080)"
    );
}

/// Every `Names::text()` template key (including `DRS_MIN_CLAMPED_HINT`) has a non-empty translation across all 13
/// menu locale files.
#[test]
fn drs_min_clamped_hint_translated_in_all_13_locales() {
    let dir = format!("{}/../../mods/menu/strings", env!("CARGO_MANIFEST_DIR"));
    let mut locales: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .expect("strings dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    locales.sort();
    assert_eq!(locales.len(), 13, "expected 13 menu locale files");
    for path in locales {
        let table: serde_json::Map<String, J> =
            serde_json::from_slice(&std::fs::read(&path).expect("locale json")).expect("json");
        for key in [
            super::facts::DRS_MIN_CLAMPED_HINT,
            "Looks blurry in heavy scenes. Use only when 50% still cannot hold your target FPS.",
        ] {
            let val =
                table.get(key).and_then(J::as_str).unwrap_or_else(|| panic!("{} missing {key:?}", path.display()));
            assert!(!val.is_empty(), "{} has empty {key:?}", path.display());
            assert_ne!(val, key, "{} left {key:?} untranslated", path.display());
        }
    }
}

#[test]
fn vrs_debug_overlay_locked_when_vrs_off() {
    let d = declared();
    let row = d.get("vrs_debug_overlay").expect("vrs_debug_overlay row");
    let mut a = At::new();
    // Locked when attachment VRS is not active right now:
    // - Off (0): asks to turn on VRS.
    // - On (>0) before a restart (ROW_VRS_BOOTED clear): asks to restart.
    let locked_key = |a: &At| {
        a.ctx(0, |c| Rule::first(&row.locked_when, c))
            .and_then(|v| v.get("key").and_then(|k| k.as_str()).map(str::to_owned))
    };
    a.s.row_bits = 0;
    a.settings.insert("variable_rate_shading", 0);
    assert_eq!(
        locked_key(&a).as_deref(),
        Some("Turn on Variable Rate Shading under Graphics to use this overlay."),
        "debug overlay should ask to turn on VRS when Off"
    );
    for mode in [1, 2, 3, 4] {
        a.settings.insert("variable_rate_shading", mode);
        assert_eq!(
            locked_key(&a).as_deref(),
            Some("Restart the game to use this overlay."),
            "debug overlay should ask for a restart when VRS was turned on without a restart (mode={mode})"
        );
    }
    // Once started with VRS enabled (ROW_VRS_BOOTED set) and switched back to Off live, asks to turn on VRS.
    a.s.row_bits = host_sys::settings_link::ROW_VRS_BOOTED;
    a.settings.insert("variable_rate_shading", 0);
    assert_eq!(locked_key(&a).as_deref(), Some("Turn on Variable Rate Shading under Graphics to use this overlay."),);
    // Unlocked dynamically while attachment VRS is active.
    a.s.row_bits = host_sys::settings_link::ROW_VRS_ATTACH_ACTIVE;
    for mode in [0, 1, 2, 3, 4] {
        a.settings.insert("variable_rate_shading", mode);
        assert_eq!(
            a.ctx(0, |c| Rule::first(&row.locked_when, c)),
            None,
            "debug overlay should unlock when ROW_VRS_ATTACH_ACTIVE is set (mode={mode})"
        );
    }
}

#[test]
fn variable_rate_shading_live_switch_restart_when() {
    let d = declared();
    let row = d.get("variable_rate_shading").expect("variable_rate_shading row");
    let vrs_bit = 1u32 << host_sys::settings_link::CAP_NAMES.iter().position(|n| *n == "vrs").expect("vrs capability");
    let restarts = |a: &At, value: i64| a.ctx(value, |c| row.restart_when.as_ref().is_some_and(|e| e.eval(c).truth()));

    // Without capabilities yet, never show a false restart banner.
    let mut a = At::new();
    for mode in [0, 1, 2, 3, 4] {
        assert!(!restarts(&a, mode), "no caps should not restart (mode={mode})");
    }

    // Non-VRS GPU (caps present, LS_CAP_VRS clear): never show an unfixable restart banner.
    let mut caps = LsCapabilities::default();
    a.caps = Some(caps.clone());
    for mode in [0, 1, 2, 3, 4] {
        assert!(!restarts(&a, mode), "non-VRS GPU should never restart (mode={mode})");
    }

    // Cold Off boot on a VRS-capable GPU: Off stays live; turning on asks for one restart.
    caps.has = vrs_bit;
    a.caps = Some(caps);
    assert!(!restarts(&a, 0), "cold Off boot at Off should not restart");
    for mode in [1, 2, 3, 4] {
        assert!(restarts(&a, mode), "cold Off boot enabling mode={mode} must restart");
    }

    // Explicit RX_VK_VRS override suppresses the restart prompt on a cold Off boot (no unsafe env mutation).
    struct EnvOverride<'a> {
        inner: &'a Ctx<'a>,
    }
    impl Names for EnvOverride<'_> {
        fn get(&self, name: &str) -> Option<Val> {
            if name == "env.RX_VK_VRS" { Some(Val::Int(1)) } else { self.inner.get(name) }
        }
    }
    let expr = row.restart_when.as_ref().expect("restart_when");
    for mode in [0, 1, 2, 3, 4] {
        let suppressed = a.ctx(mode, |c| expr.eval(&EnvOverride { inner: c }).truth());
        assert!(!suppressed, "RX_VK_VRS env override should suppress restart (mode={mode})");
    }

    // Booted with attachment VRS enabled: Off/Quality/Balanced/Performance/Fixed focal all switch live.
    a.s.row_bits = host_sys::settings_link::ROW_VRS_BOOTED;
    for mode in [0, 1, 2, 3, 4] {
        assert!(!restarts(&a, mode), "booted with VRS should switch live (mode={mode})");
    }
    a.s.row_bits = host_sys::settings_link::ROW_VRS_BOOTED | host_sys::settings_link::ROW_VRS_ATTACH_ACTIVE;
    for mode in [0, 1, 2, 3, 4] {
        assert!(!restarts(&a, mode), "booted and active VRS should switch live (mode={mode})");
    }
}
