//! Model and vegetation hooks adapted from siantm (#3082) and Jiro113 (#1784). Steady model detail: [`steady`].
mod steady;

use api::error::ApiError;
use api::mods::{Mod, ModCx, ModError};
use api::services::LogLevel;
use api::services::native::SiteHandler;
use api::settings::{SettingValue, view_distance as view};
use game_core::camera::lens;
use game_core::mem;
use game_sites::{SharedSiteFn, SiteCx, SiteId};
use guest::GuestCtx;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

/// Native mod id.
pub const ID: &str = "system/detail";
/// A model-detail site's register past the 32 vector ones: the model in x(n - [`MODEL`]). Each such site is where a
/// model has read the scene's model LOD coefficient (scene+0xd90), which is scaled there, never where the scene stores
/// it: a read takes whatever the game stored, and a change of the setting reaches every model at once. A model with a
/// progressive transition (its +0x8b bit 0: the trees) keeps the game's own coefficient: scaled, a far pine drew as a
/// bare trunk (#3929), as the older port of these hooks found (#227).
const MODEL: usize = 32;
/// The flag of a model with a progressive transition: bit 0 of its byte at +0x8b.
const PROGRESSIVE: (u64, u8) = (0x8b, 1);
const SITES: [(&str, usize, &[usize]); 11] = [
    ("lod.modelCoefRead1", 0, &[4, MODEL + 25]),
    ("lod.modelCoefRead2", 0, &[4, MODEL + 24]),
    ("lod.modelCoefRead3", 0, &[4, MODEL + 25]),
    ("lod.modelCoefRead4", 0, &[10, MODEL + 22]),
    ("lod.modelCoefRead5", 0, &[5, MODEL + 8]),
    ("lod.modelCoefRead6", 0, &[5, MODEL + 20]),
    ("lod.modelCoefRead7", 0, &[4, MODEL + 20]),
    ("lod.modelCoefRead8", 0, &[5, MODEL + 23]),
    ("foliage.lodDistances", 1, &[8, 9, 11, 12, 13, 0]),
    ("foliage.undergrowthDistances", 1, &[8, 0]),
    ("foliage.groundDetail", 2, &[]),
];
const FACTORS: [&[f32]; 3] =
    [&[0.75, 0.88, 1., 1.25, 1.5, 2.], &[0.6, 0.75, 1., 1.25, 1.5], &[1., 1., 1.5, 2., 2.5, 3., 3.5, 4.]];

fn ground(end: f32, squared: f32, f: f32) -> Option<(f32, f32)> {
    if !(end > 0. && end < 1e9 && squared > 0. && squared < 1e9) {
        return None;
    }
    Some((end * f, squared * f * f))
}
fn apply(g: &mut GuestCtx<'_>, regs: &[usize], f: f32) {
    if f == 1. {
        return;
    }
    if regs.is_empty() {
        let sp = g.sp();
        if let (Some(a), Some(b)) = (mem::read::<f32>(sp, 0x16c), mem::read::<f32>(sp, 0x2b0))
            && let Some((end, sq)) = ground(a, b, f)
        {
            let _ = mem::write(sp, 0x16c, end);
            let _ = mem::write(sp, 0x2b0, sq);
        }
    } else if let &[coef, model] = regs
        && model >= MODEL
    {
        let model = g.x(model - MODEL);
        if model == 0 || !mem::read::<u8>(model, PROGRESSIVE.0).is_some_and(|b| b & PROGRESSIVE.1 != 0) {
            g.set_vreg_f32(coef, g.vreg_f32(coef) * f);
        }
    } else {
        for &reg in regs {
            g.set_vreg_f32(reg, g.vreg_f32(reg) * f);
        }
    }
}
// Both effects use the original per-view input on every draw, never the last scaled value.
const EFFECTS: [(&str, &str); 2] =
    [("bloom_resolution", "bloom.resolutionScale"), ("fog_resolution_limit", "volumeFog.resScale")];
const FOG_MOD: &str = "system/fog";
const FOG_OFF_KEY: &str = "fog_volumetric_off";
const DOF_KEY: &str = "depth_of_field";
const DOF_SITE: &str = "dof.enable";
/// The register holding the DoF object's enable byte (`w8`) at `dof.enable`.
const DOF_ENABLE_REG: usize = 8;

fn disable_dof(g: &mut GuestCtx<'_>) {
    g.set_w(DOF_ENABLE_REG, 0);
}

fn on_dof_enable(scx: &mut SiteCx<'_, '_>) -> i32 {
    let answer = scx.next();
    disable_dof(scx.guest());
    answer
}
fn scale(choice: i64) -> f32 {
    match choice {
        0 => 0.5,
        1 => 0.75,
        _ => 1.0,
    }
}
fn fog_factor(limit: f32, volumetric_off: bool) -> f32 {
    if volumetric_off { scale(0) } else { limit }
}
fn capped(value: f32, cap: f32) -> Option<f32> {
    (cap < 1.0 && value.is_finite() && value > cap).then_some(cap)
}
fn effect(g: &mut GuestCtx<'_>, site: &str, factor: f32) {
    if factor == 1.0 {
        return;
    }
    if site == "bloom.resolutionScale" {
        g.set_vreg_f32(10, g.vreg_f32(10) * factor);
    } else if site == "volumeFog.resScale" {
        let fog = g.x(19);
        if fog == 0 {
            return;
        }
        for offset in [0x1168, 0x116c, 0x1170] {
            if let Some(v) = mem::read::<f32>(fog, offset).and_then(|v| capped(v, factor)) {
                let _ = mem::write(fog, offset, v);
            }
        }
    }
}
#[derive(Default)]
/// Main-thread settings shared with the foliage and scene workers.
pub struct Detail {
    revision: usize,
    effects: [Arc<AtomicU32>; 2],
    factors: [Arc<AtomicU32>; 3],
    dof_off: Option<SiteHandler>,
    /// Steady model detail's handlers, on the sites only while the setting is on, and when its line was last said (ns).
    steady: Vec<SiteHandler>,
    steady_told: i64,
}

/// Steady model detail's setting.
const STEADY: &str = "steady_detail";
/// How often steady model detail's line is said while it is on.
const STEADY_EVERY_NS: i64 = 30_000_000_000;
impl Detail {
    fn refresh(&mut self, cx: &mut ModCx<'_>) {
        self.revision = view::revision();
        let steady = matches!(cx.settings().get(STEADY), Ok(SettingValue::Bool(true)));
        if steady != !self.steady.is_empty() {
            self.set_steady(cx, steady);
        }
        for ((key, _), factor) in EFFECTS.into_iter().zip(&self.effects) {
            let value = match cx.settings().get(key) {
                Ok(SettingValue::Int(c)) => scale(c),
                _ => 1.0,
            };
            factor.store(value.to_bits(), Ordering::Relaxed);
        }
        for (i, f) in self.factors.iter().enumerate() {
            let (key, auto) = view::ROWS[i];
            let choice = match cx.settings().get(key) {
                Ok(SettingValue::Int(c)) => c,
                _ => auto,
            };
            let n = usize::try_from(view::resolve(i, choice, view::current())).unwrap_or(usize::MAX);
            f.store(FACTORS[i].get(n).copied().unwrap_or(1.).to_bits(), Ordering::Relaxed);
        }
    }

    fn follow_dof(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        let enabled = cx.settings().get_bool(DOF_KEY).unwrap_or(true);
        if enabled {
            if let Some(h) = self.dof_off.take() {
                cx.api.site_handler_remove(h);
            }
        } else if self.dof_off.is_none() {
            self.dof_off = Some(cx.api.site_handler_fn(DOF_SITE, 0, on_dof_enable)?);
        }
        Ok(())
    }
}
impl Detail {
    /// Steady model detail on or off: its handlers put on the sites or taken off, so with it off nothing of it
    /// runs at the sites, and the core keeps camera zero's lens only while it is on.
    fn set_steady(&mut self, cx: &mut ModCx<'_>, on: bool) {
        for handler in self.steady.drain(..) {
            cx.api.site_handler_remove(handler);
        }
        lens::keep_own(on);
        if !on {
            steady::retire();
            return;
        }
        let round = steady::forget();
        // (the counts start with the line: none left from before the setting went off)
        steady::take();
        let mut sites: Vec<(&'static str, SharedSiteFn)> = vec![
            ("lod.snapshotBuilt", Arc::new(move |scx: &mut SiteCx<'_, '_>| steady::on_built(scx, round))),
            ("lod.modelSize", Arc::new(move |scx: &mut SiteCx<'_, '_>| steady::on_routine(scx, round))),
        ];
        for (name, item, offset, snapshot, place) in steady::INLINE {
            sites.push((
                name,
                Arc::new(move |scx: &mut SiteCx<'_, '_>| steady::on_inline(scx, item, offset, snapshot, place, round)),
            ));
        }
        for (name, item, offset, value, read) in steady::READS {
            sites.push((
                name,
                Arc::new(move |scx: &mut SiteCx<'_, '_>| steady::on_read(scx, item, offset, value, read, round)),
            ));
        }
        let added = all_or_none(
            cx,
            sites,
            |cx: &mut ModCx<'_>, name, handler| cx.api.site_handler(name, 0, handler),
            |cx: &mut ModCx<'_>, handler| cx.api.site_handler_remove(handler),
        );
        match added {
            Ok(handlers) => {
                self.steady = handlers;
                self.steady_told = host_sys::time::now_ns();
            }
            Err((name, e)) => {
                lens::keep_own(false);
                steady::retire();
                cx.api.log(LogLevel::Warn, &format!("steady model detail: {name}: {e}; the setting does nothing"));
            }
        }
    }
}

/// Each of `items` put on with `add`, all or none: at the first that fails, the ones already on are taken off with
/// `remove`, in the order they were put on, and the name that failed comes back with its error.
fn all_or_none<C, T, H, E>(
    cx: &mut C,
    items: Vec<(&'static str, T)>,
    add: impl Fn(&mut C, &'static str, T) -> Result<H, E>,
    remove: impl Fn(&mut C, H),
) -> Result<Vec<H>, (&'static str, E)> {
    let mut on = Vec::with_capacity(items.len());
    for (name, item) in items {
        match add(cx, name, item) {
            Ok(handler) => on.push(handler),
            Err(e) => {
                for handler in on {
                    remove(cx, handler);
                }
                return Err((name, e));
            }
        }
    }
    Ok(on)
}
impl Mod for Detail {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        cx.api.require(api::bindings::Permission::HooksUnsafe)?;
        if SiteId::by_name(DOF_SITE).is_none() {
            return Err(ApiError::not_available(&format!("the hook site {DOF_SITE}")).into());
        }
        self.refresh(cx);
        for (name, row, regs) in SITES {
            let factor = self.factors[row].clone();
            let handler = move |scx: &mut SiteCx<'_, '_>| {
                let answer = scx.next();
                apply(scx.guest(), regs, f32::from_bits(factor.load(Ordering::Relaxed)));
                answer
            };
            let _ = cx.api.site_handler(name, 0, Arc::new(handler))?;
        }
        let fog_off = cx.settings().published_of::<bool>(FOG_MOD, FOG_OFF_KEY).ok();
        for ((_, site), value) in EFFECTS.into_iter().zip(&self.effects) {
            let factor = value.clone();
            let fog_off = (site == "volumeFog.resScale").then(|| fog_off.clone()).flatten();
            let handler = move |scx: &mut SiteCx<'_, '_>| {
                let answer = scx.next();
                let limit = f32::from_bits(factor.load(Ordering::Relaxed));
                let factor = fog_factor(limit, fog_off.as_ref().is_some_and(|p| p.get()));
                effect(scx.guest(), site, factor);
                answer
            };
            let _ = cx.api.site_handler(site, 0, Arc::new(handler))?;
        }
        self.follow_dof(cx)?;
        Ok(())
    }
    fn frame(&mut self, cx: &mut ModCx<'_>) {
        if self.revision != view::revision() {
            self.refresh(cx);
        }
        if self.steady.is_empty() {
            return;
        }
        let now = host_sys::time::now_ns();
        if now - self.steady_told >= STEADY_EVERY_NS {
            self.steady_told = now;
            let [steady, behind, other, unlike, unread, full, picked, missed] = steady::take();
            cx.api.log(
                LogLevel::Info,
                &format!(
                    "steady model detail: {steady} models by distance, {behind} more with their middle on or \
                     behind the view's plane, {picked} level picks given them; {other} of other views left; \
                     {unlike} not read as their place, {unread} with a value missing or unusable, {missed} picks \
                     given the game's value, {full} views with no slot"
                ),
            );
        }
    }
    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == DOF_KEY {
            let _ = self.follow_dof(cx);
        } else {
            self.refresh(cx);
        }
    }
    fn stop(&mut self, _cx: &mut ModCx<'_>) {
        self.dof_off = None;
        self.steady.clear();
        lens::keep_own(false);
        steady::retire();
    }
}
api::native_mod!(Detail::default(), keys: [
    "lod_distance", "foliage_distance", "ground_detail_distance", "view_distance_preset", "bloom_resolution", "depth_of_field", "fog_resolution_limit",
    "steady_detail"
]);
#[test]
fn a_registration_that_fails_takes_off_every_handler_put_on_before_it() {
    // (handlers put on and taken off, in a log; the third of five fails)
    let names = ["a", "b", "c", "d", "e"];
    let mut log: Vec<String> = Vec::new();
    let added = all_or_none(
        &mut log,
        names.iter().map(|&n| (n, ())).collect(),
        |log: &mut Vec<String>, name, ()| {
            if name == "c" {
                return Err("refused");
            }
            log.push(format!("on {name}"));
            Ok(name)
        },
        |log: &mut Vec<String>, name| log.push(format!("off {name}")),
    );
    assert_eq!(added, Err(("c", "refused")), "the name that failed, with its error");
    assert_eq!(log, ["on a", "on b", "off a", "off b"], "nothing of it left on a site");
    let mut log: Vec<String> = Vec::new();
    let added = all_or_none(
        &mut log,
        names.iter().map(|&n| (n, ())).collect(),
        |_: &mut Vec<String>, name, ()| Ok::<_, ()>(name),
        |log: &mut Vec<String>, name| log.push(format!("off {name}")),
    );
    assert_eq!(added, Ok(names.to_vec()), "all put on, none taken off");
    assert!(log.is_empty());
}

#[test]
fn ground_keeps_fade_shape() {
    assert_eq!(ground(35., 125., 4.), Some((140., 2000.)));
    assert_eq!(ground(0., 125., 4.), None);
    assert_eq!(ground(35., f32::NAN, 4.), None);
}

#[test]
fn a_progressive_tree_reads_the_games_own_model_lod_coefficient() {
    // #3929: the scene's model LOD coefficient passes the model-detail sites (factor row 0) on its way to a model:
    // where the scene stores it (lod.modelStartCoef*) if the mod hooks the store, then where a model reads it if the
    // mod hooks the reads. At 200% a model with a progressive transition (model+0x8b bit 0: the trees) must end with
    // the game's own coefficient (scaled, a far pine drew as a bare trunk); every other model with twice it.
    use host_sys::fake;
    let model = 0x9200_0000;
    let rows = |store: bool| -> Vec<_> {
        SITES.iter().filter(|s| s.1 == 0 && s.0.starts_with("lod.modelStartCoef") == store).collect()
    };
    // (the fix hooks the reads alone; main hooked the stores alone, and this test is first run there)
    let (stores, reads) = (rows(true), rows(false));
    assert!(!stores.is_empty() || !reads.is_empty(), "no model-detail site");
    // (the guest as a site sees it: every x register the model, every s register the coefficient)
    let at = |regs: &[usize], coef: f32| {
        let mut raw = guest::Ctx::zeroed();
        raw.x.fill(model);
        let mut g = GuestCtx::new(&mut raw);
        for v in 0..32 {
            g.set_vreg_f32(v, coef);
        }
        apply(&mut g, regs, 2.0);
        g.vreg_f32(regs[0])
    };
    // (bit 0 alone: the byte's other bits don't exempt a model)
    for (flags, want) in [(0_u8, 2.0_f32), (1, 1.0), (2, 2.0), (3, 1.0)] {
        fake::reset();
        fake::map(model, 0x100);
        assert!(mem::write(model, 0x8b, flags));
        let stored: Vec<(&str, f32)> = if stores.is_empty() {
            vec![("the game's store", 1.0)]
        } else {
            stores.iter().map(|s| (s.0, at(s.2, 1.0))).collect()
        };
        for (store, coef) in stored {
            let read: Vec<(&str, f32)> = if reads.is_empty() {
                vec![("the stored value", coef)]
            } else {
                reads.iter().map(|r| (r.0, at(r.2, coef))).collect()
            };
            for (site, value) in read {
                assert_eq!(
                    value, want,
                    "{store}, then {site}: model flags {flags:#x} read {value} at 200%, not {want}"
                );
            }
        }
    }
}

#[test]
fn each_model_read_site_names_the_registers_its_table_entry_uses() {
    // (the handler finds the coefficient and the model by the registers in SITES: the site's args must say the same)
    let table = include_str!("../sites.toml");
    let mut reads = 0;
    for (name, _, regs) in SITES {
        let &[coef, model] = regs else { continue };
        if model < MODEL {
            continue;
        }
        reads += 1;
        let site = table.split("[[site]]").find(|s| s.contains(&format!("name = \"{name}\""))).expect(name);
        let args = site.lines().find(|l| l.starts_with("args = ")).expect(name);
        let want = format!("args = [\"x{}:ptr:model\", \"s{coef}:f32:coef\"]", model - MODEL);
        assert_eq!(args, want, "{name}");
    }
    assert_eq!(reads, 8, "the eight places a model reads the coefficient");
}

#[test]
fn effects_leave_original_and_lower_fog_scales_alone() {
    assert_eq!(scale(0), 0.5);
    assert_eq!(scale(1), 0.75);
    assert_eq!(scale(2), 1.0);
    assert_eq!(scale(-1), 1.0);
    assert_eq!(capped(0.7, scale(0)), Some(0.5));
    assert_eq!(capped(0.7, scale(1)), None);
    assert_eq!(capped(1.2, scale(2)), None);
    assert_eq!(capped(f32::NAN, scale(0)), None);
}

#[test]
fn effect_sites_only_touch_their_own_values() {
    use host_sys::fake;
    let fog = 0x9100_0000;
    fake::reset();
    fake::map(fog, 0x1200);
    let mut raw = guest::Ctx::zeroed();
    raw.x[19] = fog;
    let mut g = GuestCtx::new(&mut raw);
    g.set_vreg_f32(10, 0.25);
    let offsets = [0x1168, 0x116c, 0x1170];
    for (offset, value) in offsets.into_iter().zip([1.0_f32, 0.4, 0.7]) {
        assert!(mem::write(fog, offset, value));
    }
    let read = || offsets.map(|offset| mem::read::<f32>(fog, offset).unwrap());
    for (_, site) in EFFECTS {
        effect(&mut g, site, scale(2));
    }
    assert_eq!(g.vreg_f32(10), 0.25);
    assert_eq!(read(), [1.0, 0.4, 0.7]);
    effect(&mut g, EFFECTS[0].1, scale(1));
    assert_eq!(g.vreg_f32(10), 0.1875);
    assert_eq!(read(), [1.0, 0.4, 0.7]);
    effect(&mut g, EFFECTS[1].1, scale(0));
    assert_eq!(g.vreg_f32(10), 0.1875);
    assert_eq!(read(), [0.5, 0.4, 0.5]);
}

#[test]
fn dof_site_clears_enable_register_without_touching_the_object() {
    use host_sys::fake;
    let dof = 0x9300_0000;
    fake::reset();
    fake::map(dof, 0x1100);
    assert!(mem::write(dof, 0x10e0, 1_u8));
    let mut raw = guest::Ctx::zeroed();
    raw.x[0] = dof;
    raw.x[DOF_ENABLE_REG] = 0xffff_ffff_0000_0001;
    let mut g = GuestCtx::new(&mut raw);
    disable_dof(&mut g);
    assert_eq!(g.x(0), dof);
    assert_eq!(g.x(DOF_ENABLE_REG), 0);
    assert_eq!(mem::read::<u8>(dof, 0x10e0), Some(1), "guest memory stays untouched");

    let table = include_str!("../sites.toml");
    let site = table.split("[[site]]").find(|s| s.contains(&format!("name = \"{DOF_SITE}\""))).expect(DOF_SITE);
    let args = site.lines().find(|l| l.starts_with("args = ")).expect(DOF_SITE);
    assert_eq!(args, format!("args = [\"x0:ptr:dof\", \"w{DOF_ENABLE_REG}:u8:enable\"]"));
}

#[test]
fn depth_of_field_setting_installs_and_removes_its_hook() {
    use std::sync::{Arc, LazyLock};

    use api::ModId;
    use api::disk::MemDisk;
    use api::manifest::{Reader, file, parse};
    use api::perms::Grants;
    use api::services::Services;
    use api::settings::Store;
    use game_sites::{MainThread, chain};

    static MANIFEST: LazyLock<api::mods::Manifest> = LazyLock::new(manifest);
    host_sys::fake::reset();
    assert!(MANIFEST.sites.contains(&DOF_SITE));
    let decl = MANIFEST.settings.iter().find(|s| s.key.as_ref() == DOF_KEY).expect("depth_of_field setting");
    assert_eq!(decl.default, SettingValue::Bool(true));
    assert_eq!(decl.store, Store::Options);
    assert!(decl.preset_exempt);
    assert_eq!((decl.section.tab.as_ref(), decl.section.heading.as_ref()), ("graphics", "detail"));

    let site = SiteId::by_name(DOF_SITE).expect(DOF_SITE);
    assert!(!site.is_outcome());

    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::new(MemDisk::new()));
    let json = file::to_value(include_bytes!("../mod.toml")).unwrap().to_string();
    let parsed = Arc::new(parse(json.as_bytes(), Reader::System).unwrap());
    let id = ModId::new(parsed.id.as_str());
    let grants = Grants::from_names(["hooks.unsafe"]);
    services.set_native(&id, &MANIFEST);
    services.mod_starting(&main, &id, &parsed, &grants, true);

    let hit = || {
        let mut raw = guest::Ctx::zeroed();
        raw.x[DOF_ENABLE_REG] = 1;
        let _ = chain::fake_hit(site, &mut raw);
        raw.x[DOF_ENABLE_REG] as u32
    };

    let mut detail = Detail::default();
    {
        let mut cx = services.cx(&main, &id, grants.clone());
        detail.start(&mut cx).unwrap();
    }
    assert!(detail.dof_off.is_none(), "dormant while Depth of field is On");
    assert_eq!(hit(), 1);

    {
        let mut cx = services.cx(&main, &id, grants.clone());
        cx.settings().set(DOF_KEY, &SettingValue::Bool(false)).unwrap();
        detail.setting_changed(&mut cx, DOF_KEY);
    }
    assert!(detail.dof_off.is_some(), "active while Depth of field is Off");
    assert_eq!(hit(), 0);

    {
        let mut cx = services.cx(&main, &id, grants.clone());
        cx.settings().set(DOF_KEY, &SettingValue::Bool(true)).unwrap();
        detail.setting_changed(&mut cx, DOF_KEY);
    }
    assert!(detail.dof_off.is_none(), "dormant again when turned back On");
    assert_eq!(hit(), 1);

    {
        let mut cx = services.cx(&main, &id, grants.clone());
        cx.settings().set(DOF_KEY, &SettingValue::Bool(false)).unwrap();
        detail.setting_changed(&mut cx, DOF_KEY);
    }
    assert_eq!(hit(), 0);
    services.mod_stopped(&main, &id);
    assert_eq!(hit(), 1, "undo journal removes the handler when the mod stops");

    services.mod_starting(&main, &id, &parsed, &grants, true);
    let mut restarted = Detail::default();
    {
        let mut cx = services.cx(&main, &id, grants.clone());
        assert_eq!(cx.settings().get_bool(DOF_KEY), Ok(false), "the saved Off survives the restart");
        restarted.start(&mut cx).unwrap();
    }
    assert!(restarted.dof_off.is_some(), "a start with Depth of field saved Off hooks at once");
    assert_eq!(hit(), 0);
    services.mod_stopped(&main, &id);
}

#[test]
fn volumetric_fog_off_caps_resolution_without_altering_saved_limit() {
    use std::sync::{Arc, LazyLock};

    use api::ModId;
    use api::disk::MemDisk;
    use api::manifest::{Reader, file, parse};
    use api::perms::Grants;
    use api::services::Services;
    use game_sites::{MainThread, chain};
    use host_sys::fake;

    static MANIFEST: LazyLock<api::mods::Manifest> = LazyLock::new(manifest);
    fake::reset();
    let fog = 0x9400_0000;
    let offsets = [0x1168, 0x116c, 0x1170];
    let site = SiteId::by_name("volumeFog.resScale").expect("volumeFog.resScale");

    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::new(MemDisk::new()));
    let fog_json = file::to_value(include_bytes!("../../fog/mod.toml")).unwrap().to_string();
    let fog_parsed = Arc::new(parse(fog_json.as_bytes(), Reader::System).unwrap());
    let fog_id = ModId::new(fog_parsed.id.as_str());
    let fog_decls: Vec<api::settings::SettingDecl> =
        fog_parsed.settings.iter().map(api::settings::decl::decl_of).collect();
    services.settings.get_mut().declare_native(fog_id.as_str(), fog_parsed.version, &fog_decls);
    services.mod_starting(&main, &fog_id, &fog_parsed, &Grants::default(), true);

    let json = file::to_value(include_bytes!("../mod.toml")).unwrap().to_string();
    let parsed = Arc::new(parse(json.as_bytes(), Reader::System).unwrap());
    let id = ModId::new(parsed.id.as_str());
    let grants = Grants::from_names(["hooks.unsafe"]);
    services.set_native(&id, &MANIFEST);
    services.mod_starting(&main, &id, &parsed, &grants, true);

    let hit = |input: [f32; 3]| {
        fake::reset();
        fake::map(fog, 0x1200);
        for (offset, value) in offsets.into_iter().zip(input) {
            assert!(mem::write(fog, offset, value));
        }
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = fog;
        let _ = chain::fake_hit(site, &mut raw);
        offsets.map(|offset| mem::read::<f32>(fog, offset).unwrap())
    };
    let set_fog_off = |services: &mut Services, off: bool| {
        services
            .settings
            .get_mut()
            .native_set(
                &main,
                services.storage.get_mut(),
                fog_id.as_str(),
                "fog_volumetric_off",
                &SettingValue::Bool(off),
            )
            .unwrap();
        let _ = services.settings.get_mut().fire(&main, services.storage.get_mut(), &[]);
    };

    let mut detail = Detail::default();
    {
        let mut cx = services.cx(&main, &id, grants.clone());
        detail.start(&mut cx).unwrap();
    }

    // Matrix of fog_volumetric_off (false/true) x fog_resolution_limit (50%, 75%, Original),
    // including a scale already below 50% (0.4) that must stay untouched.
    for (limit, off_want) in [(0_i64, [0.5, 0.4, 0.5]), (1, [0.75, 0.4, 0.7]), (2, [1.0, 0.4, 0.7])] {
        set_fog_off(&mut services, false);
        {
            let mut cx = services.cx(&main, &id, grants.clone());
            cx.settings().set("fog_resolution_limit", &SettingValue::Int(limit)).unwrap();
            detail.setting_changed(&mut cx, "fog_resolution_limit");
        }
        assert_eq!(hit([1.0, 0.4, 0.7]), off_want, "fog_volumetric_off=false, limit={limit}");

        set_fog_off(&mut services, true);
        assert_eq!(hit([1.0, 0.4, 0.7]), [0.5, 0.4, 0.5], "fog_volumetric_off=true, limit={limit}");
        assert_eq!(
            services.settings.borrow().native_get(
                &main,
                &services.storage.borrow(),
                id.as_str(),
                "fog_resolution_limit"
            ),
            Ok(SettingValue::Int(limit)),
            "saved fog_resolution_limit must stay unchanged"
        );

        // Live restore back to Off (false) returns the saved limit.
        set_fog_off(&mut services, false);
        assert_eq!(hit([1.0, 0.4, 0.7]), off_want, "live restore fog_volumetric_off=false, limit={limit}");
    }

    services.mod_stopped(&main, &id);

    // Restart with fog_volumetric_off saved On (true) and fog_resolution_limit saved Original (2).
    set_fog_off(&mut services, true);
    services.mod_starting(&main, &id, &parsed, &grants, true);
    let mut restarted = Detail::default();
    {
        let mut cx = services.cx(&main, &id, grants);
        cx.settings().set("fog_resolution_limit", &SettingValue::Int(2)).unwrap();
        restarted.start(&mut cx).unwrap();
    }
    assert_eq!(hit([1.0, 0.4, 0.7]), [0.5, 0.4, 0.5], "start with fog_volumetric_off saved true");
    assert_eq!(
        services.settings.borrow().native_get(&main, &services.storage.borrow(), id.as_str(), "fog_resolution_limit"),
        Ok(SettingValue::Int(2))
    );
    services.mod_stopped(&main, &id);
    services.mod_stopped(&main, &fog_id);
}
