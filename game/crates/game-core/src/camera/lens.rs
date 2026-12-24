//! The gameplay lens: camera zero's vertical angle at the hook site `camera.lens`, scaled by the mods' field-of-view
//! factors (`longshot/camera`'s `setFovScale`), told to a mod's camera, and an override's angle put in its place. And
//! every 16:9 camera's angle on a picture narrower than 16:9, opened so the picture adds to the 16:9 frame.
//!
//! The site is after the camera update loads its vertical angle into s0, before the game builds its projection
//! (including the cached half-angle tangent CPU culling uses). Only camera zero's gameplay view is changed, and not
//! during an event: event cameras keep their authored angle; portraits, reflections and the UI are left alone. The
//! source camera is never written: zooms still vary with the game, each update starts from its own angle, and a
//! factor of 1 gives the game's back at the next update.
//!
//! The factor is the product of every running mod's (the API composes them on the main thread, [`compose`]) and is
//! read here with one relaxed load: the core's engine callback on `camera.lens` applies it, so no mod's code runs on
//! the game's threads for it.
//!
//! A picture of another shape never crops the 16:9 frame the game was made for (Metal Goose Solid's rule): a wider one
//! keeps the frame's height and adds at its sides (the ratio alone, `system/widescreen`'s sites), a narrower one (16:10,
//! 4:3) keeps the frame's width and adds above and below. The game holds the vertical angle, so on a narrower picture
//! the angle is opened here ([`framed`]), after everything else: a field-of-view factor, an event's lens and an override's
//! angle all say what the 16:9 frame shows, and mean the same on every screen. It is done before the game makes its
//! projection, so what it culls by is opened with what it draws. A camera of another ratio (a portrait) is left alone.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use guest::GuestCtx;

use crate::layout::camera::lens as layout;
use crate::mem;

/// The mods' factor on the gameplay angle, an f32's bits (1.0: the game's angle).
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The picture's width over its height, an f32's bits (0: the game's own 16:9).
static PICTURE: AtomicU32 = AtomicU32::new(0);

/// The game's own lens, kept for the features that ask for it ([`keep_own`]).
struct Own {
    /// The activation: moved on each time the keeping is turned on or off.
    activation: u64,
    /// Camera zero's projection (x20 at the site) as its last update built it, and the vertical angle the game gave it
    /// then, before a factor, an override or a taller picture changed it. The snapshots the game culls and picks model
    /// detail with are built from that projection (`system/detail`'s steady model detail knows them by this address, not
    /// by an angle).
    lens: Option<(u64, f32)>,
}
static OWN: Mutex<Own> = Mutex::new(Own { activation: 0, lens: None });

/// The activation camera updates keep the lens for, 0 while nothing keeps it: the site's one load.
static OWN_KEPT: AtomicU64 = AtomicU64::new(0);

fn own() -> MutexGuard<'static, Own> {
    OWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep camera zero's projection and its own angle at each camera update from now on (steady model detail turns it
/// on while it is on); off, the lens site does nothing more for it than one load. Either way the lens kept so far is let
/// go and a new activation begins: a camera update that began in an earlier one and finishes late keeps nothing.
pub fn keep_own(on: bool) {
    let mut own = own();
    own.activation += 1;
    own.lens = None;
    OWN_KEPT.store(if on { own.activation } else { 0 }, Ordering::Release);
}

/// Camera zero's projection and the game's own vertical angle for it (radians), as its last camera update had them,
/// events' cameras included; `None` before one, or while nothing keeps them.
#[must_use]
pub fn own_lens() -> Option<(u64, f32)> {
    own().lens.filter(|&(_, angle)| is_lens(angle))
}

/// The ratio the 16:9 cameras are drawn at from the next camera update on (the widescreen mod's); one that is not
/// finite and above 0 is the game's own 16:9.
pub fn set_picture(ratio: f32) {
    let ratio = if ratio.is_finite() && ratio > 0.0 { ratio } else { 0.0 };
    PICTURE.store(ratio.to_bits(), Ordering::Relaxed);
}

/// The ratio the 16:9 cameras are drawn at now.
#[must_use]
pub fn picture() -> f32 {
    let ratio = f32::from_bits(PICTURE.load(Ordering::Relaxed));
    if ratio > 0.0 { ratio } else { layout::SIXTEEN_NINE }
}

/// How many times the 16:9 frame's height a picture of `ratio` shows: above 1 on one narrower than 16:9 (the frame's
/// width kept), 1 on any other (its height kept).
#[must_use]
pub fn taller(ratio: f32) -> f32 {
    if ratio > 0.0 && ratio < layout::SIXTEEN_NINE { layout::SIXTEEN_NINE / ratio } else { 1.0 }
}

/// The vertical angle (radians) of a picture that shows [`taller`] times the height of the frame of `angle`.
#[must_use]
pub fn framed(angle: f32, taller: f32) -> f32 {
    2.0 * ((angle * 0.5).tan() * taller).atan()
}

/// Whether `camera`'s own ratio is 16:9: the cameras that take the picture's.
fn is_sixteen_nine(camera: u64) -> bool {
    layout::CAMERA_RATIO.read(camera).is_some_and(|r| (r - layout::SIXTEEN_NINE).abs() <= layout::RATIO_NEAR)
}

/// The factor on the gameplay angle from the next camera update on (the API's, composed: [`compose`]); one that is not
/// finite and above 0 is 1 (the game's angle).
pub fn set_scale(k: f32) {
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    SCALE.store(k.to_bits(), Ordering::Relaxed);
}

/// The factor on the gameplay angle now (1: the game's).
#[must_use]
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// The mods' factors as the one the site applies: their product, as an f32 (1 with none).
#[must_use]
pub fn compose(factors: impl IntoIterator<Item = f64>) -> f32 {
    #[allow(clippy::cast_possible_truncation, reason = "the site's angle is an f32: its factor is one")]
    let k = factors.into_iter().product::<f64>() as f32;
    k
}

/// Whether `camera` builds the gameplay view: camera zero's ([`is_camera_zero`]), and no event runs.
#[must_use]
pub fn is_gameplay_camera(camera: u64) -> bool {
    is_camera_zero(camera) && crate::state::event() != Some(true)
}

/// Whether `camera`'s view is a `sead::LookAtCamera`, the view CameraMgr's camera zero supplies (the same ownership check
/// as the free camera's), an event's or not.
#[must_use]
pub fn is_camera_zero(camera: u64) -> bool {
    let Some(views) = layout::CAMERA_VIEWS.read_ptr(camera) else { return false };
    let Some(view) = layout::VIEWS_FIRST.read_ptr(views) else { return false };
    if mem::read::<u64>(view, 0) != Some(layout::LOOK_AT_CAMERA_VTABLE) {
        return false;
    }
    main_camera_view() == Some(view)
}

/// The view CameraMgr's first camera builds, `None` when there is no manager or no camera.
#[must_use]
pub fn main_camera_view() -> Option<u64> {
    let holder = mem::read_ptr(layout::CAMERA_MGR_HOLDER, 0)?;
    let manager = mem::read_ptr(holder, 0)?;
    if layout::CAMERA_MGR_COUNT.read(manager)? == 0 {
        return None;
    }
    let cameras = layout::CAMERA_MGR_CAMERAS.read_ptr(manager)?;
    let first = mem::read_ptr(cameras, 0)?;
    layout::CAMERA_VIEW.read_ptr(first)
}

/// Whether `angle` is a lens the site changes: finite, above 0, below pi.
#[must_use]
pub fn is_lens(angle: f32) -> bool {
    angle.is_finite() && angle > 0.0 && angle < layout::ANGLE_PI
}

/// The game's angle times the factor, kept within 5 to 140 degrees even during an extreme zoom.
#[must_use]
pub fn scaled(angle: f32, k: f32) -> f32 {
    (angle * k).clamp(layout::ANGLE_MIN, layout::ANGLE_MAX)
}

/// The angle a lens of `angle` (radians) is drawn with at the factor `k`: `None` when it is none the site changes
/// (the fake game's camera uses it as the site does).
#[must_use]
pub fn angle_at(angle: f32, k: f32) -> Option<f32> {
    (is_lens(angle) && k != 1.0).then(|| scaled(angle, k))
}

/// `camera.lens`'s logic, the core's engine callback there: the vertical angle in s0 of camera zero's gameplay view
/// (the camera in x19) becomes the game's times the mods' factor ([`scale`]); a mod's camera hears it, and an
/// override's angle takes its place (and its near plane the projection's, x20). Any 16:9 camera's angle is then opened
/// for a picture narrower than 16:9 ([`picture`]). s0 is written only when it changes. Camera zero's projection and its
/// angle as the game gave it are kept first ([`own_lens`]).
pub fn lens(g: &mut GuestCtx<'_>) {
    lens_by(g, scale(), taller(picture()));
}

/// [`lens`] at the factor `k`, on a picture `taller` times the 16:9 frame's height.
#[allow(clippy::float_cmp, reason = "1 exactly is the game's angle: no factor set, no taller picture")]
pub fn lens_by(g: &mut GuestCtx<'_>, k: f32, taller: f32) {
    let camera = g.x(layout::CAMERA_REG);
    if camera == 0 {
        return;
    }
    let activation = OWN_KEPT.load(Ordering::Acquire);
    if activation != 0 {
        keep(activation, camera, g.x(crate::layout::camera::LENS_PROJECTION_REG), g.vreg_f32(layout::ANGLE_VREG));
    }
    let taller = if taller != 1.0 && is_sixteen_nine(camera) { taller } else { 1.0 };
    gameplay(g, camera, k, taller);
    let angle = g.vreg_f32(layout::ANGLE_VREG);
    if taller != 1.0 && is_lens(angle) {
        g.set_vreg_f32(layout::ANGLE_VREG, framed(angle, taller));
    }
}

/// Camera zero's `projection` and the `angle` the game gave it kept, for the `activation` the camera update began in and no
/// other; a projection kept before and now another camera's (its object reused) let go.
fn keep(activation: u64, camera: u64, projection: u64, angle: f32) {
    if projection == 0 {
        return;
    }
    let zero = is_camera_zero(camera);
    let mut own = own();
    if own.activation != activation {
        return;
    }
    if zero {
        own.lens = Some((projection, angle));
    } else if own.lens.is_some_and(|(kept, _)| kept == projection) {
        own.lens = None;
    }
}

/// The gameplay camera's part: the mods' factor `k`, and their cameras.
fn gameplay(g: &mut GuestCtx<'_>, camera: u64, k: f32, taller: f32) {
    // (a mod's camera: with no mod watching, one relaxed load)
    let mods = super::active();
    let focal = super::focal_wanted();
    #[allow(clippy::float_cmp, reason = "1 exactly is the game's angle: no factor set")]
    let plain = k == 1.0;
    if (plain && !mods && !focal) || !is_gameplay_camera(camera) {
        return;
    }
    if mods {
        // (a rig's near plane, written into the projection the site's next instruction stores the angle in)
        super::near_hook(g.x(crate::layout::camera::LENS_PROJECTION_REG));
    }
    let mut angle = g.vreg_f32(layout::ANGLE_VREG);
    if !is_lens(angle) {
        return;
    }
    if !plain {
        angle = scaled(angle, k);
    }
    // (a mod's camera.override with a field of view puts its own here, 5 to 140 degrees already)
    let replaced = if mods { super::fov_hook(angle) } else { None };
    if let Some(theirs) = replaced {
        angle = theirs;
    }
    if focal {
        super::focal_fov_hook(angle);
    }
    if mods {
        // (what an override's lens tells the gameplay projection's rows by at the jitter sites: as it is drawn)
        #[allow(clippy::float_cmp, reason = "1 exactly: no taller picture")]
        super::lens_angle(if taller == 1.0 { angle } else { framed(angle, taller) });
    }
    if replaced.is_none() && plain {
        return; // (only seen: the register is the game's, untouched)
    }
    g.set_vreg_f32(layout::ANGLE_VREG, angle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::{Location, fake as locations};
    use host_sys::fake;

    /// The field-of-view percentages a slider of 50 to 150 in steps of 5 gives.
    fn percents() -> impl Iterator<Item = i32> {
        (50..=150).step_by(5)
    }

    #[test]
    fn a_percentage_over_100_is_the_f32_factor_the_c_had() {
        for p in percents() {
            #[allow(clippy::cast_precision_loss, reason = "50 to 150: exact")]
            let c = p as f32 / 100.0;
            assert_eq!(compose([f64::from(p) / 100.0]).to_bits(), c.to_bits(), "{p}%");
        }
        assert_eq!(compose([]), 1.0);
        assert!((compose([1.5, 0.5]) - 0.75).abs() < f32::EPSILON, "several mods' factors multiply");
    }

    #[test]
    fn a_factor_that_is_no_factor_is_the_games() {
        for k in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            set_scale(k);
            assert_eq!(scale(), 1.0, "{k}");
        }
        set_scale(1.25);
        assert_eq!(scale(), 1.25);
        set_scale(1.0);
    }

    #[test]
    fn the_scaled_angle_stays_a_lens() {
        assert!(!is_lens(f32::NAN));
        assert!(!is_lens(0.0));
        assert!(!is_lens(3.2));
        assert!((scaled(1.0, 1.2) - 1.2).abs() < 1e-6);
        assert_eq!(scaled(2.4, 1.5), layout::ANGLE_MAX, "140 degrees at most");
        assert_eq!(scaled(0.1, 0.5), layout::ANGLE_MIN, "5 at least");
        assert_eq!(angle_at(1.0, 1.0), None);
        assert_eq!(angle_at(f32::NAN, 1.5), None);
        assert_eq!(angle_at(1.0, 1.5), Some(1.5));
    }

    /// The made-up world of one camera update: camera zero's gameplay view, no event. The camera's address and the
    /// addresses of the links a test may break.
    pub(crate) struct World {
        pub(crate) camera: u64,
        pub(crate) views: u64,
        pub(crate) view: u64,
        pub(crate) holder: u64,
        pub(crate) mgr: u64,
        pub(crate) cameras: u64,
        pub(crate) zero: u64,
        pub(crate) events: u64,
    }

    /// The event manager's holder in the made-up world.
    pub(crate) const EVENT_MGR_HOLDER: u64 = 0x84c9_e090;
    /// EventMgr's event, in it.
    pub(crate) const EVENT_ACTIVE: u64 = 0x68;

    pub(crate) fn world() -> World {
        fake::reset();
        locations::reset();
        locations::set(Location::state_eventMgr, EVENT_MGR_HOLDER);
        let heap = 0x9000_0000;
        fake::map(heap, 0x1000);
        fake::map(layout::CAMERA_MGR_HOLDER, 8);
        fake::map(EVENT_MGR_HOLDER, 8);
        let (camera, views, view, mgr, cameras, zero, holder, events) =
            (heap, heap + 0x100, heap + 0x200, heap + 0x300, heap + 0x400, heap + 0x500, heap + 0x800, heap + 0x900);
        fake::write_u64(camera + layout::CAMERA_VIEWS.offset(), views);
        fake::write_u64(views + layout::VIEWS_FIRST.offset(), view);
        fake::write_u64(view, layout::LOOK_AT_CAMERA_VTABLE);
        fake::write_u64(layout::CAMERA_MGR_HOLDER, holder);
        fake::write_u64(holder, mgr);
        fake::write_u32(mgr + layout::CAMERA_MGR_COUNT.offset(), 1);
        fake::write_u64(mgr + layout::CAMERA_MGR_CAMERAS.offset(), cameras);
        fake::write_u64(cameras, zero);
        fake::write_u64(zero + layout::CAMERA_VIEW.offset(), view);
        fake::write_u64(EVENT_MGR_HOLDER, heap + 0xa00);
        fake::write_u64(heap + 0xa00, events);
        World { camera, views, view, holder, mgr, cameras, zero, events }
    }

    /// V0 after one update of `camera` at the factor `k` from `angle`, V0's other bits set as the game leaves them.
    pub(crate) fn v0_after(camera: u64, k: f32, angle: f32) -> [u64; 2] {
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::CAMERA_REG] = camera;
        raw.vreg[layout::ANGLE_VREG] = game(angle);
        lens_by(&mut GuestCtx::new(&mut raw), k, 1.0);
        raw.vreg[layout::ANGLE_VREG]
    }

    /// The angle drawn after one update of `camera` on a picture of `ratio`, from `angle` at the factor `k`.
    fn drawn_at(camera: u64, k: f32, angle: f32, ratio: f32) -> f32 {
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::CAMERA_REG] = camera;
        raw.vreg[layout::ANGLE_VREG] = game(angle);
        lens_by(&mut GuestCtx::new(&mut raw), k, taller(ratio));
        angle_of(raw.vreg[layout::ANGLE_VREG])
    }

    /// Half the height and half the width a lens of `angle` shows one metre away on a picture of `ratio`.
    fn shown(angle: f32, ratio: f32) -> (f32, f32) {
        let h = (angle * 0.5).tan();
        (h, h * ratio)
    }

    const SIXTEEN_NINE: f32 = 16.0 / 9.0;

    /// The made-up world, its camera a 16:9 one.
    fn wide_world() -> World {
        let w = world();
        fake::write_u32(w.camera + layout::CAMERA_RATIO.offset(), SIXTEEN_NINE.to_bits());
        w
    }

    #[test]
    fn a_picture_of_any_shape_shows_the_whole_16_9_frame() {
        let w = wide_world();
        let (h, across) = shown(0.8, SIXTEEN_NINE);
        // (3:4 and 1:1: a headset's eye, the narrowest the picture takes)
        for ratio in [3.0 / 4.0, 1.0, 5.0 / 4.0, 4.0 / 3.0, 1.5, 1.6] {
            let (tall, wide) = shown(drawn_at(w.camera, 1.0, 0.8, ratio), ratio);
            assert!((wide - across).abs() < 1e-5, "{ratio}: the frame's width, {wide} for {across}");
            assert!((tall - h * SIXTEEN_NINE / ratio).abs() < 1e-5 && tall > h, "{ratio}: more above and below");
        }
        for ratio in [SIXTEEN_NINE, 21.0 / 9.0, 32.0 / 9.0, 48.0 / 9.0] {
            assert_eq!(drawn_at(w.camera, 1.0, 0.8, ratio), 0.8, "{ratio}: the frame's height, the game's own angle");
        }
    }

    #[test]
    fn the_field_of_view_is_the_16_9_frames_on_every_screen() {
        let w = wide_world();
        for k in [0.5, 0.9, 1.1, 1.5] {
            let frame = shown(drawn_at(w.camera, k, 0.8, SIXTEEN_NINE), SIXTEEN_NINE);
            let deck = shown(drawn_at(w.camera, k, 0.8, 1.6), 1.6);
            assert!((deck.1 - frame.1).abs() < 1e-5, "{k}: 16:10 shows 16:9's width");
            assert!((deck.0 - frame.0 * SIXTEEN_NINE / 1.6).abs() < 1e-5, "{k}");
        }
    }

    #[test]
    fn an_event_camera_is_opened_and_only_a_16_9_one() {
        let w = wide_world();
        fake::write_u64(EVENT_ACTIVE + w.events, 1);
        assert_eq!(drawn_at(w.camera, 1.5, 0.8, 1.6), framed(0.8, SIXTEEN_NINE / 1.6), "an event: no factor, opened");
        fake::write_u32(w.camera + layout::CAMERA_RATIO.offset(), 1.0f32.to_bits());
        assert_eq!(drawn_at(w.camera, 1.0, 0.8, 1.6), 0.8, "a square view (a portrait) keeps the game's");
        let w = wide_world();
        assert_eq!(drawn_at(w.camera, 1.0, 3.2, 1.6), 3.2, "not a lens");
        assert_eq!(drawn_at(0, 1.0, 0.8, 1.6), 0.8, "no camera");
    }

    #[test]
    fn the_pictures_ratio_is_kept_while_it_is_one() {
        for none in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            set_picture(none);
            assert_eq!(picture(), SIXTEEN_NINE, "{none}");
        }
        assert_eq!(taller(f32::NAN), 1.0);
        set_picture(1.6);
        assert_eq!(picture(), 1.6);
        set_picture(0.0);
    }

    pub(crate) fn game(angle: f32) -> [u64; 2] {
        [0x5a5a_5a5a_0000_0000 | u64::from(angle.to_bits()), 7]
    }

    fn angle_of(v: [u64; 2]) -> f32 {
        f32::from_bits(v[0] as u32)
    }

    /// The kept lens is the process's: the tests that turn it on take turns (plain `cargo test` runs them on threads).
    static KEEPING: Mutex<()> = Mutex::new(());

    #[test]
    fn a_camera_update_from_an_earlier_activation_keeps_no_lens() {
        let _t = KEEPING.lock().unwrap_or_else(PoisonError::into_inner);
        let w = wide_world();
        let projection = 0x9000_0c00;
        keep_own(true);
        // (a camera update has read that the lens is kept, and is held up there)
        let began = OWN_KEPT.load(Ordering::Acquire);
        keep_own(false);
        keep(began, w.camera, projection, 0.8);
        assert_eq!(own_lens(), None, "it finishes with the setting off");
        keep_own(true);
        keep(began, w.camera, projection, 0.8);
        assert_eq!(
            own_lens(),
            None,
            "it finishes after the setting is on again: the earlier activation's lens refused"
        );
        let now = OWN_KEPT.load(Ordering::Acquire);
        keep(now, w.camera, projection, 0.6);
        assert_eq!(own_lens(), Some((projection, 0.6)), "this activation's own update is kept");
        fake::write_u64(w.zero + layout::CAMERA_VIEW.offset(), w.view + 8);
        keep(began, w.camera, projection, 0.3);
        assert_eq!(own_lens(), Some((projection, 0.6)), "nor does a late update of another camera let it go");
        keep_own(false);
    }

    #[test]
    fn camera_zeros_projection_and_its_own_angle_are_kept_before_any_change() {
        let _t = KEEPING.lock().unwrap_or_else(PoisonError::into_inner);
        keep_own(true);
        let w = wide_world();
        let projection = 0x9000_0c00;
        let update = |camera: u64, angle: f32, k: f32, ratio: f32| {
            let mut raw = guest::Ctx::zeroed();
            raw.x[layout::CAMERA_REG] = camera;
            raw.x[crate::layout::camera::LENS_PROJECTION_REG] = projection;
            raw.vreg[layout::ANGLE_VREG] = game(angle);
            lens_by(&mut GuestCtx::new(&mut raw), k, taller(ratio));
            angle_of(raw.vreg[layout::ANGLE_VREG])
        };
        // (a wide Field of view on a 4:3 picture: drawn wider, kept as the game gave it)
        assert!(update(w.camera, 0.8, 1.5, 4.0 / 3.0) > 1.2);
        assert_eq!(own_lens(), Some((projection, 0.8)));
        // (an event's camera zero: its authored angle is the game's own too)
        fake::write_u64(EVENT_ACTIVE + w.events, 1);
        update(w.camera, 0.6, 1.5, 4.0 / 3.0);
        assert_eq!(own_lens(), Some((projection, 0.6)));
        // (another camera, a portrait's: not kept)
        let w = wide_world();
        fake::write_u64(w.zero + layout::CAMERA_VIEW.offset(), w.view + 8);
        update(w.camera, 0.3, 1.0, SIXTEEN_NINE);
        assert_eq!(own_lens(), None, "its projection now another camera's: let go");
        let w = wide_world();
        update(w.camera, 0.6, 1.0, SIXTEEN_NINE);
        assert_eq!(own_lens(), Some((projection, 0.6)));
        // (turned on again, as the setting is: the projection from before is not given out until a camera update)
        keep_own(true);
        assert_eq!(own_lens(), None, "turned on again: none kept until the next camera update");
        update(w.camera, 0.6, 1.0, SIXTEEN_NINE);
        assert_eq!(own_lens(), Some((projection, 0.6)));
        keep_own(false);
        assert_eq!(own_lens(), None, "nothing keeps it");
        update(w.camera, 0.7, 1.0, SIXTEEN_NINE);
        assert_eq!(own_lens(), None, "and the site keeps nothing");
    }

    #[test]
    fn only_camera_zeros_look_at_view_is_the_gameplay_camera() {
        let w = world();
        assert!(is_gameplay_camera(w.camera));
        fake::write_u64(w.holder, 0);
        assert!(!is_gameplay_camera(w.camera), "no camera manager");
        let w = world();
        fake::write_u64(w.zero + layout::CAMERA_VIEW.offset(), w.view + 8);
        assert!(!is_gameplay_camera(w.camera), "another camera's view");
    }

    #[test]
    fn the_factor_scales_the_gameplay_angle() {
        let w = world();
        let [lo, hi] = v0_after(w.camera, 1.2, 1.0);
        assert_eq!(f32::from_bits(lo as u32), 1.2);
        assert_eq!((lo >> 32, hi), (0, 0), "s0 written as a scalar write: the rest of V0 cleared");
        assert!((angle_of(v0_after(w.camera, 1.5, 1.0)) - 1.5).abs() < 1e-6);
        assert!((angle_of(v0_after(w.camera, 0.5, 1.0)) - 0.5).abs() < 1e-6);
        assert!((angle_of(v0_after(w.camera, 1.25, 0.4)) - 0.5).abs() < 1e-6, "a zoom, from its current angle");
    }

    #[test]
    fn the_scaled_angle_is_bounded_and_nothing_else_is_changed() {
        let w = world();
        assert!((angle_of(v0_after(w.camera, 1.5, 3.0)) - layout::ANGLE_MAX).abs() < 1e-6, "140 degrees at most");
        assert!((angle_of(v0_after(w.camera, 0.5, 0.01)) - layout::ANGLE_MIN).abs() < 1e-6, "5 at least");
        for angle in [f32::NAN, f32::INFINITY, 0.0, -1.0, 3.2] {
            let got = v0_after(w.camera, 1.5, angle);
            assert_eq!(got[1], 7, "{angle}: not a lens, left as the game left it");
            assert_eq!(got[0] >> 32, 0x5a5a_5a5a, "{angle}");
        }
    }

    #[test]
    fn the_games_factor_leaves_the_register_as_the_game_left_it() {
        let w = world();
        assert_eq!(v0_after(w.camera, 1.0, 1.0), game(1.0));
        assert_eq!(v0_after(w.camera, 1.0, 0.4), game(0.4), "each update starts from the game's own angle");
    }

    #[test]
    fn another_view_an_event_or_a_broken_link_keeps_the_games_angle() {
        let w = world();
        assert_eq!(v0_after(0, 1.5, 1.0), game(1.0), "no camera");
        fake::write_u64(EVENT_ACTIVE + w.events, 1);
        assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "an event runs");
        let breaks: [(u64, u64); 7] = [
            (w.view, 0),
            (w.camera + layout::CAMERA_VIEWS.offset(), 0),
            (w.views + layout::VIEWS_FIRST.offset(), 0),
            (layout::CAMERA_MGR_HOLDER, 0),
            (w.holder, 0),
            (w.mgr + layout::CAMERA_MGR_CAMERAS.offset(), 0),
            (w.cameras, 0), // (a null first camera)
        ];
        for (at, value) in breaks {
            let w = world();
            fake::write_u64(at, value);
            assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "the link at {at:#x} broken");
        }
        let w = world();
        fake::write_u32(w.mgr + layout::CAMERA_MGR_COUNT.offset(), 0);
        assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "no camera in the manager");
    }

    /// With no EventMgr, or its slot holding null, no event is known to run: the angle is the factor's, whatever an
    /// event word behind it holds.
    #[test]
    fn no_event_manager_is_no_event() {
        for (what, at) in [("no EventMgr", EVENT_MGR_HOLDER), ("EventMgr's slot holding null", 0x9000_0a00)] {
            let w = world();
            fake::write_u64(EVENT_ACTIVE + w.events, 1);
            fake::write_u64(at, 0);
            assert!((angle_of(v0_after(w.camera, 1.5, 1.0)) - 1.5).abs() < 1e-6, "{what}: the factor's angle");
        }
    }
}
