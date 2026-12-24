//! The kernel against the game's loop done pixel by pixel ([`crate::reference`], main's test model), on both paths
//! (scalar and AVX2 + FMA: the same bits), and the hook on the stand-in host: which callbacks the switch installs, what
//! the hook reads and hands back, its declines, and check mode's compare. Exactness against the game's own routine is
//! held in the game (`HOS_NATIVE_OCC_RASTER=check`): it needs the game.

use game_sites::{Handler, SiteId};
use host_sys::Ctx;
use host_sys::fake;

use crate::kernel::{self, Args, MIP, Mem, Path, TILE};
use crate::{Mode, reference, test_start};

// ---- the cases ----

/// A call's memory, on the host.
#[derive(Clone)]
struct Case {
    heights: Vec<u8>,
    flags: Vec<u8>,
    xb: Vec<u8>,
    zb: Vec<u8>,
    descs: Vec<u8>,
    tiles: Vec<u8>,
    mips: Vec<u8>,
    p: Params,
}

/// A call's values.
#[derive(Clone, Copy)]
struct Params {
    gw: i32,
    gh: i32,
    tw: i32,
    th: i32,
    td: u8,
    fastpath: bool,
    full_mask: u32,
    flag_hi: u32,
    n_mips: u8,
    mip_cap: u32,
    screen_w: i32,
    screen_h: i32,
    vx: [f32; 4],
    vy: [f32; 4],
    vz: [f32; 4],
    vw: [f32; 4],
}

const Y_MIN: f32 = -50.0;
const Y_RANGE: f32 = 100.0;
const HEIGHT_STEP: f32 = 0.08;
const FAR: f32 = 1000.0;
const CULL: f32 = 0.05;
const CLAMP: f32 = 0.2;
const FLAG_THRESH: f32 = 250.0;
const BIAS: f32 = 0.5;
const FLAG_MASK: u32 = 3;

/// main's test generator (its Python test's `frand`, #2903).
struct Lcg(u32);

impl Lcg {
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let t = (self.0 >> 8) as f32 * (1.0 / 16_777_216.0);
        lo + (hi - lo) * t
    }
}

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// main's case: a grid of `gw x gh` cells over `tw x th` tiles of `td` pixels, a mip chain down to 1x1.
fn case(seed: u32, gw: i32, gh: i32, tw: i32, th: i32, td: u8, fastpath: bool) -> Case {
    let mut rng = Lcg(seed);
    let mut descs = Vec::new();
    let (mut nm, mut off) = (0u32, 0u32);
    let (mut mw, mut mh) = (((tw + 1) / 2) as u32, ((th + 1) / 2) as u32);
    while nm < 8 && mw > 0 && mh > 0 {
        for v in [mw as u16, mh as u16, off as u16] {
            descs.extend_from_slice(&v.to_le_bytes());
        }
        off += mw * mh;
        nm += 1;
        if mw == 1 && mh == 1 {
            break;
        }
        mw = if mw > 1 { mw.div_ceil(2) } else { 1 };
        mh = if mh > 1 { mh.div_ceil(2) } else { 1 };
    }
    let mip_cap = off.max(1);
    let gn = (gw * gh) as usize;
    let heights: Vec<f32> = (0..gn).map(|i| if i % 7 == 0 { 1.05 } else { rng.f(0.0, 0.95) }).collect();
    let flags = (0..gn).map(|i| (i & 3) as u8).collect();
    let bounds = |n: i32, base: f32, step: f32, w: f32, d: f32| {
        let mut v = vec![0u8; n as usize * 48];
        for i in 0..n {
            let p0 = base + i as f32 * step;
            let p1 = p0 + w;
            v[i as usize * 48..i as usize * 48 + 16].copy_from_slice(&f32s(&[p0, p1, p0 + d, p1 - d]));
        }
        v
    };
    let mut mips = Vec::new();
    for _ in 0..mip_cap {
        mips.extend(f32s(&[-1.0, -1.0]));
        mips.extend_from_slice(&[0, 0xa5, 0xa5, 0xa5]);
    }
    Case {
        heights: f32s(&heights),
        flags,
        xb: bounds(gw, -80.0, 25.0, 24.0, 1.0),
        zb: bounds(gh, -60.0, 22.0, 21.0, 0.5),
        descs,
        tiles: vec![0; (tw * th) as usize * TILE],
        mips,
        p: Params {
            gw,
            gh,
            tw,
            th,
            td,
            fastpath,
            full_mask: (1u32 << (u32::from(td) * u32::from(td))) - 1,
            flag_hi: if seed & 1 != 0 { 2 } else { 0 },
            n_mips: nm as u8,
            mip_cap,
            screen_w: tw * i32::from(td),
            screen_h: th * i32::from(td),
            vx: [1.4, 0.1, -0.05, 0.0],
            vy: [0.05, 1.6, 0.2, 0.0],
            vz: [0.1, -0.8, 0.3, 120.0],
            vw: [0.02, 0.9, -0.2, 100.0],
        },
    }
}

fn mem(v: &mut Vec<u8>) -> Mem {
    // SAFETY: the vector outlives the run that uses it (each test keeps its case alive) and is not resized meanwhile.
    unsafe { Mem::new(v.as_mut_ptr(), v.len()) }
}

/// The kernel's arguments over `c`'s memory.
fn args(c: &mut Case) -> Args {
    let p = c.p;
    let (sw, sh) = (p.screen_w as f32, p.screen_h as f32);
    Args {
        grid_w: p.gw,
        grid_h: p.gh,
        tile_w: p.tw,
        tile_h: p.th,
        screen_h: p.screen_h,
        tile_dim: p.td,
        n_mips: p.n_mips,
        max_mip_cfg: p.n_mips + 1,
        use_interior_fastpath: p.fastpath,
        flag_mask: FLAG_MASK,
        flag_hi_bit: p.flag_hi,
        x_cnt: p.gw as u32,
        z_cnt: p.gh as u32,
        mip_cap: p.mip_cap,
        mip_desc_cnt: u32::from(p.n_mips),
        y_min: Y_MIN,
        y_range: Y_RANGE,
        height_step: HEIGHT_STEP,
        far_depth: FAR,
        cull_min_z: CULL,
        clamp_depth_min: CLAMP,
        flag_depth_thresh: FLAG_THRESH,
        bias: BIAS,
        sw,
        sw_m1: sw - 1.0,
        sh,
        sh_m1: sh - 1.0,
        vx: p.vx,
        vy: p.vy,
        vz: p.vz,
        vw: p.vw,
        heights: mem(&mut c.heights),
        cell_flags: mem(&mut c.flags),
        x_bounds: mem(&mut c.xb),
        z_bounds: mem(&mut c.zb),
        mip_descs: (p.n_mips > 0).then(|| mem(&mut c.descs)),
        tiles: mem(&mut c.tiles),
        mips: (p.n_mips > 0).then(|| mem(&mut c.mips)),
    }
}

/// What a run leaves: its answer's bits, the tiles and the Hi-Z cells.
type Result = ((u32, [u32; 4], u32, u32, u8, u8), Vec<u8>, Vec<u8>);

fn kernel_on(c: &Case, path: Path) -> Option<Result> {
    let mut c = c.clone();
    let out = kernel::run(&args(&mut c), path)?;
    Some((out.bits(), c.tiles, c.mips))
}

fn reference_on(c: &Case) -> Result {
    let mut c = c.clone();
    let full = c.p.full_mask;
    let out = reference::run(&args(&mut c), full);
    (out.bits(), c.tiles, c.mips)
}

/// Both paths this CPU has.
fn paths() -> Vec<Path> {
    let mut v = vec![Path::Scalar];
    if Path::detect() == Path::Avx2 {
        v.push(Path::Avx2);
    } else {
        eprintln!("occ_raster: no AVX2 + FMA on this CPU: the scalar path alone tested");
    }
    v
}

/// main's 24 cases: tiles of 1 to 4 pixels, the interior fast path off and on, three shapes.
fn main_cases() -> Vec<Case> {
    let mut v = Vec::new();
    for td in 1..=4u8 {
        for fp in 0..=1u32 {
            let s = u32::from(td) * 10 + fp;
            v.push(case(100 + s, 8, 8, 24, 16, td, fp == 1));
            v.push(case(200 + s, 16, 12, 32, 18, td, fp == 1));
            v.push(case(300 + s, 1, 1, 8, 8, td, fp == 1));
        }
    }
    v
}

#[test]
fn the_kernel_gives_the_pixel_by_pixel_loops_bits_on_mains_cases() {
    for (i, c) in main_cases().iter().enumerate() {
        let want = reference_on(c);
        // (a case that writes nothing would hold nothing to the reference)
        assert!(want.0.0 > 0, "case {i}: no pixel drawn");
        for &path in &paths() {
            let got = kernel_on(c, path).unwrap_or_else(|| panic!("case {i} ({path:?}): declined"));
            assert_eq!(got.0, want.0, "case {i} ({path:?}, td {}): the answer", c.p.td);
            if let Some(t) = got.1.iter().zip(&want.1).position(|(a, b)| a != b) {
                panic!("case {i} ({path:?}, td {}): tile {} byte {} differs", c.p.td, t / TILE, t % TILE);
            }
            if let Some(m) = got.2.iter().zip(&want.2).position(|(a, b)| a != b) {
                panic!("case {i} ({path:?}, td {}): Hi-Z cell {} byte {} differs", c.p.td, m / MIP, m % MIP);
            }
        }
    }
}

/// A case with random transforms and heights: below and above 1 (the two box rules), exactly 1, NaN, infinities,
/// negatives; corners behind the eye (w of either sign).
fn wild_case(seed: u32) -> Case {
    let mut rng = Lcg(seed);
    let td = 1 + (seed % 4) as u8;
    let mut c = case(
        seed,
        1 + (seed % 9) as i32,
        1 + (seed % 7) as i32,
        4 + (seed % 13) as i32,
        3 + (seed % 11) as i32,
        td,
        seed & 2 != 0,
    );
    let specials = [1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0, 0.999_999_94, 1.000_000_1, -3.0];
    let n = c.heights.len() / 4;
    let hs: Vec<f32> = (0..n)
        .map(|i| if i % 5 == 1 { specials[(i / 5 + seed as usize) % specials.len()] } else { rng.f(-0.5, 2.0) })
        .collect();
    c.heights = f32s(&hs);
    for v in [&mut c.p.vx, &mut c.p.vy, &mut c.p.vz, &mut c.p.vw] {
        for x in v.iter_mut() {
            *x = rng.f(-2.0, 2.0);
        }
    }
    c.p.vz[3] = rng.f(-50.0, 200.0);
    c.p.vw[3] = rng.f(-20.0, 120.0);
    c
}

#[test]
fn the_scalar_and_avx2_paths_give_the_same_bits_and_the_references() {
    let mut drawn = 0;
    for seed in 1..400u32 {
        let c = wild_case(seed);
        let want = reference_on(&c);
        drawn += u32::from(want.0.0 > 0);
        for &path in &paths() {
            let got = kernel_on(&c, path).unwrap_or_else(|| panic!("seed {seed} ({path:?}): declined"));
            assert!(got == want, "seed {seed} ({path:?}): differs from the reference");
        }
    }
    // (most cases draw: the comparison is of tiles written, not only of empty ones)
    assert!(drawn > 300, "{drawn} of 399 cases drew");
}

#[test]
fn a_nan_first_corner_above_height_1_takes_arms_min_and_max() {
    // (w = x = px + pz: the cell's first corner (and its upper twin) 0 / 0, a NaN; the others 1. At a height of 1 or
    // more the game starts the box with FMINNM / FMAXNM, which take the number beside the NaN, and the box is drawn)
    let mut c = case(9, 1, 1, 8, 8, 4, false);
    c.heights = f32s(&[1.5]);
    c.xb[..16].copy_from_slice(&f32s(&[-5.0, 3.0, -5.0, 3.0]));
    c.zb[..16].copy_from_slice(&f32s(&[5.0, 7.0, 5.0, 7.0]));
    c.p.vx = [1.0, 1.0, 0.0, 0.0];
    c.p.vy = [0.0, 0.0, 0.0, 0.5];
    c.p.vw = [1.0, 1.0, 0.0, 0.0];
    let want = reference_on(&c);
    assert!(want.0.0 > 0, "nothing drawn");
    for &path in &paths() {
        assert!(kernel_on(&c, path) == Some(want.clone()), "{path:?}");
    }
}

#[test]
fn a_rectangle_outside_the_tiles_stops_the_kernel() {
    // (a screen twice the tiles' height: rows above the tiles)
    let mut c = case(7, 8, 8, 24, 16, 4, true);
    c.p.screen_h *= 2;
    assert!(kernel_on(&c, Path::Scalar).is_none());
    // (and wider than them)
    let mut c = case(7, 8, 8, 24, 16, 4, true);
    c.p.screen_w *= 2;
    assert!(kernel_on(&c, Path::Scalar).is_none());
}

#[test]
fn arm_min_and_max_take_the_number_beside_a_quiet_nan() {
    use crate::kernel::{arm_fmaxnm, arm_fminnm};
    assert_eq!(arm_fminnm(f32::NAN, 3.0), 3.0);
    assert_eq!(arm_fmaxnm(f32::NAN, -3.0), -3.0);
    assert_eq!(arm_fminnm(-0.0, 0.0).to_bits(), (-0.0f32).to_bits());
    assert_eq!(arm_fmaxnm(-0.0, 0.0).to_bits(), 0);
    // (a signalling NaN comes out quiet)
    let snan = f32::from_bits(0x7f80_0001);
    assert_eq!(arm_fminnm(snan, 1.0).to_bits(), 0x7fc0_0001);
    assert_eq!(kernel::clamp_screen(f32::NAN, 10.0), 0);
    assert_eq!(kernel::clamp_screen(-5.0, 10.0), 0);
    assert_eq!(kernel::clamp_screen(25.0, 10.0), 10);
    assert_eq!(kernel::fcvtzs(3e9), i32::MAX);
}

// ---- the hook ----

const OBJ: u64 = 0x1000_0000;
const STACK: u64 = 0x2000_0000;
const HEIGHTS: u64 = 0x3000_0000;
const FLAGS: u64 = 0x3100_0000;
const XB: u64 = 0x3200_0000;
const ZB: u64 = 0x3300_0000;
const TILES: u64 = 0x3400_0000;
const MIPS: u64 = 0x3500_0000;
const DESCS: u64 = 0x3600_0000;

fn put_f32(a: u64, v: f32) {
    fake::write_u32(a, v.to_bits());
}

fn lane(v: f32) -> [u64; 2] {
    [u64::from(v.to_bits()), 0]
}

/// `c` laid out in the stand-in guest as the routine has it at `occ.raster`; the context there.
fn guest_call(c: &Case) -> Ctx {
    let p = c.p;
    for (a, v) in [
        (HEIGHTS, &c.heights),
        (FLAGS, &c.flags),
        (XB, &c.xb),
        (ZB, &c.zb),
        (TILES, &c.tiles),
        (MIPS, &c.mips),
        (DESCS, &c.descs),
    ] {
        fake::map(a, v.len().max(1));
        fake::write(a, v);
    }
    fake::map(OBJ, 0x700);
    fake::map(STACK, 0xb0);
    put_f32(OBJ + 0x1d8, Y_MIN);
    put_f32(OBJ + 0x1dc, Y_MIN + Y_RANGE);
    put_f32(OBJ + 0x44c, FAR);
    put_f32(OBJ + 0x67c, BIAS);
    for (o, v) in [
        (0x510, p.gw as u32),
        (0x514, p.gh as u32),
        (0x5c0, p.tw as u32),
        (0x5c4, p.th as u32),
        (0x4f0, p.gw as u32),
        (0x500, p.gh as u32),
        (0x6b0, p.mip_cap),
        (0x6c0, u32::from(p.n_mips)),
    ] {
        fake::write_u32(OBJ + o, v);
    }
    for (o, v) in [(0x650, HEIGHTS), (0x658, FLAGS), (0x4f8, XB), (0x508, ZB), (0x6b8, MIPS), (0x6c8, DESCS)] {
        fake::write_u64(OBJ + o, v);
    }
    fake::write(OBJ + 0x6d8, &[p.n_mips, p.n_mips + 1, 0x77, 0, 0, p.td]);
    fake::write_u32(STACK + 0x0c, FLAG_MASK);
    fake::write_u32(STACK + 0x10, p.flag_hi);
    let (sw, sh) = (p.screen_w as f32, p.screen_h as f32);
    for (o, v) in [
        (0x1c, HEIGHT_STEP),
        (0x20, CULL),
        (0x14, CLAMP),
        (0x18, FLAG_THRESH),
        (0x58, sw),
        (0x54, sw - 1.0),
        (0x50, sh),
        (0x4c, sh - 1.0),
        (0xa0, p.vx[2]),
        (0x90, p.vx[3]),
        (0x80, p.vy[2]),
        (0x70, p.vy[3]),
        (0x24, p.vz[1]),
        (0x2c, p.vz[2]),
        (0x28, p.vz[3]),
        (0x60, p.vw[2]),
        (0x5c, p.vw[3]),
    ] {
        put_f32(STACK + o, v);
    }
    let mut x = Ctx::zeroed();
    x.x[19] = OBJ;
    x.x[20] = TILES;
    x.x[31] = STACK;
    x.x[10] = p.screen_h as u64;
    x.x[15] = p.screen_w as u64;
    x.x[13] = u64::from(p.fastpath);
    x.x[12] = u64::from(p.full_mask);
    x.x[8] = 0xdead;
    for (r, v) in
        [(7, p.vx[0]), (25, p.vx[1]), (12, p.vy[0]), (26, p.vy[1]), (31, p.vz[0]), (9, p.vw[0]), (24, p.vw[1])]
    {
        x.vreg[r] = lane(v);
    }
    x
}

fn run(site: &str, c: &mut Ctx) -> i32 {
    let f = crate::callbacks().into_iter().find(|(s, _)| *s == site).unwrap_or_else(|| panic!("{site}: no callback")).1;
    Handler::Fn(f).run_for_test(SiteId::by_name(site).expect("a site of the table"), c)
}

/// What the object holds of the answer.
fn guest_out() -> (u32, [u32; 4], u32, u32, u8, u8) {
    let o = fake::read(OBJ + 0x690, 0x4b);
    let w = |i: usize| u32::from_le_bytes(o[i..i + 4].try_into().unwrap());
    (0, [w(0), w(4), w(8), w(12)], w(0x10), w(0x14), o[0x18], o[0x4a])
}

/// The answer `want` written into the guest as the lifted code would leave it; the context's w8.
fn lifted_writes(c: &Case, want: &Result, x: &mut Ctx) {
    fake::write(TILES, &want.1);
    fake::write(MIPS, &want.2);
    let b = want.0;
    for (i, v) in b.1.iter().enumerate() {
        fake::write_u32(OBJ + 0x690 + 4 * i as u64, *v);
    }
    fake::write_u32(OBJ + 0x6a0, b.2);
    fake::write_u32(OBJ + 0x6a4, b.3);
    fake::write(OBJ + 0x6a8, &[b.4]);
    fake::write(OBJ + 0x6da, &[b.5]);
    x.x[8] = u64::from(b.0);
    let _ = c;
}

#[test]
fn the_switch_installs_the_hook_and_check_its_compare() {
    let _g = test_start(Mode::Off);
    assert!(crate::callbacks().is_empty());
    crate::MODE.store(Mode::On as u8, core::sync::atomic::Ordering::Relaxed);
    assert_eq!(crate::callbacks().iter().map(|c| c.0).collect::<Vec<_>>(), ["occ.raster"]);
    crate::MODE.store(Mode::Check as u8, core::sync::atomic::Ordering::Relaxed);
    assert_eq!(crate::callbacks().iter().map(|c| c.0).collect::<Vec<_>>(), ["occ.raster", "occ.rasterEnd"]);
    // (the sites are the table's)
    assert!(SiteId::by_name("occ.raster").is_some() && SiteId::by_name("occ.rasterEnd").is_some());
}

#[test]
fn the_switch_reads_as_the_switches_do() {
    for (v, m) in [
        ("0", Mode::Off),
        ("off", Mode::Off),
        ("No", Mode::Off),
        ("1", Mode::On),
        ("check", Mode::Check),
        ("Check", Mode::Check),
    ] {
        let _g = test_start(Mode::On);
        fake::set_switch("HOS_NATIVE_OCC_RASTER", v);
        assert_eq!(crate::read_mode(), m, "{v}");
    }
    let _g = test_start(Mode::On);
    assert_eq!(crate::read_mode(), Mode::On, "unset");
}

#[test]
fn the_hook_does_the_call_and_hands_back_what_the_game_reads() {
    let _g = test_start(Mode::On);
    let c = case(211, 16, 12, 32, 18, 4, true);
    let want = kernel_on(&c, Path::detect()).unwrap();
    assert_eq!(want, reference_on(&c));
    let mut x = guest_call(&c);
    assert_eq!(run("occ.raster", &mut x), 1);
    assert_eq!(x.x[8], u64::from(want.0.0), "w8: the pixel count");
    let got = guest_out();
    assert_eq!((got.1, got.2, got.3, got.4, got.5), (want.0.1, want.0.2, want.0.3, want.0.4, want.0.5));
    assert_eq!(fake::read(TILES, c.tiles.len()), want.1);
    assert_eq!(fake::read(MIPS, c.mips.len()), want.2);
    // (the object's bytes between the stats and +0x6da are the game's: untouched)
    assert_eq!(fake::read(OBJ + 0x6d8, 6), [c.p.n_mips, c.p.n_mips + 1, want.0.5, 0, 0, c.p.td]);
    let (marks, held) = (fake::marks(), fake::held_at_marks());
    for (a, n) in [(TILES, c.tiles.len() as u64), (MIPS, c.mips.len() as u64), (OBJ + 0x690, 0x4b)] {
        // (more than a page: before the loop too)
        let times = marks.iter().filter(|m| **m == (a, n)).count();
        assert_eq!(times, 1 + usize::from(n > 4096), "{a:#x}, {n} bytes ({marks:?})");
    }
    assert!(c.tiles.len() > 4096, "the tiles are more than a page");
    let first = marks.iter().position(|m| m.0 == TILES).unwrap();
    assert_eq!(held[first], c.tiles, "the tiles' first mark comes before the loop");
    assert_ne!(c.tiles, want.1, "the loop changes the tiles");
}

#[test]
fn the_hook_declines_what_it_cannot_do() {
    let c = case(105, 8, 8, 24, 16, 4, false);
    let untouched = |why: &str, x: &mut Ctx| {
        assert_eq!(run("occ.raster", x), 0, "{why}");
        assert_eq!(x.x[8], 0xdead, "{why}: w8");
        assert_eq!(fake::read(TILES, c.tiles.len()), c.tiles, "{why}: the tiles");
        assert!(fake::marks().is_empty(), "{why}: marks");
    };
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        x.x[9] = 3;
        untouched("a later row", &mut x);
    }
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        x.fpcr = 1 << 25;
        untouched("FPCR.DN", &mut x);
    }
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        fake::write(OBJ + 1, &[2]);
        untouched("the debug dump", &mut x);
    }
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        fake::write(OBJ + 0x6dd, &[5]);
        untouched("tiles of 5", &mut x);
    }
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        fake::write_u64(OBJ + 0x650, 0x7000_0000);
        untouched("heights outside guest memory", &mut x);
    }
    {
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        fake::set_ab("HOS_NATIVE_OCC_RASTER", Some(0));
        untouched("HOS_AB's side 0", &mut x);
    }
    {
        // (FZ alone is taken)
        let _g = test_start(Mode::On);
        let mut x = guest_call(&c);
        x.fpcr = 1 << 24;
        assert_eq!(run("occ.raster", &mut x), 1);
    }
}

#[test]
fn check_mode_compares_the_lifted_result_and_keeps_it() {
    let c = case(321, 8, 8, 24, 16, 2, true);
    let want = reference_on(&c);
    {
        let _g = test_start(Mode::Check);
        let mut x = guest_call(&c);
        assert_eq!(run("occ.raster", &mut x), 0, "check: the lifted code runs");
        assert_eq!(fake::read(TILES, c.tiles.len()), c.tiles, "check: the guest's tiles untouched");
        assert_eq!(x.x[8], 0xdead);
        lifted_writes(&c, &want, &mut x);
        assert_eq!(run("occ.rasterEnd", &mut x), 0);
        assert_eq!(crate::CHECKED.load(core::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(crate::MISMATCHES.load(core::sync::atomic::Ordering::Relaxed), 0);
        assert!(!fake::log_lines().iter().any(|l| l.1.contains("MISMATCH")));
    }
    {
        let _g = test_start(Mode::Check);
        let mut x = guest_call(&c);
        assert_eq!(run("occ.raster", &mut x), 0);
        let mut bad = want.clone();
        bad.1[5 * TILE + 4] ^= 1;
        lifted_writes(&c, &bad, &mut x);
        assert_eq!(run("occ.rasterEnd", &mut x), 0);
        assert_eq!(crate::MISMATCHES.load(core::sync::atomic::Ordering::Relaxed), 1);
        let lines = fake::log_lines();
        assert!(
            lines.iter().any(|l| l.1.contains("occ_raster: MISMATCH") && l.1.contains("tile 5 byte 4")),
            "{lines:?}"
        );
        // (the way out with nothing pending: nothing compared)
        assert_eq!(run("occ.rasterEnd", &mut x), 0);
        assert_eq!(crate::CHECKED.load(core::sync::atomic::Ordering::Relaxed), 1);
    }
    {
        let _g = test_start(Mode::Check);
        let mut x = guest_call(&c);
        assert_eq!(run("occ.raster", &mut x), 0);
        let mut bad = want.clone();
        bad.0.0 += 1;
        lifted_writes(&c, &bad, &mut x);
        assert_eq!(run("occ.rasterEnd", &mut x), 0);
        assert!(fake::log_lines().iter().any(|l| l.1.contains("MISMATCH") && l.1.contains("w8 host")));
    }
}
