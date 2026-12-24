//! `HOS_NATIVE_OCC_RASTER`: the game's software occlusion rasterizer and Hi-Z pyramid (f_808226e0 +0x48c..+0x117c) on
//! host code, bit for bit. On by default; `HOS_NATIVE_OCC_RASTER=0` runs it lifted.
//!
//! f_808226e0 builds the occlusion test's depth tiles each frame: each cell of a heightfield (the terrain's coarse
//! heights) projected to a screen rectangle and ORed into 4x4-pixel tiles, then the tiles classified and reduced into a
//! Hi-Z pyramid. The lifted loop does the rectangle pixel by pixel, a division each; the [`kernel`] does it a tile at a
//! time (AVX2 + FMA for the corners' projection when the CPU has them, else the same operations one corner at a time).
//!
//! The hook is the `occ.raster` site (a `jump` site at the cell loop's set-up, +0x48c, to the routine's way on at
//! +0x117c; game/sites/sites.toml): the call's values read from the routine's object (x19), its stack frame and its
//! registers, every guest range the kernel touches resolved, the kernel run, then what the code after +0x117c reads put
//! back: the four stats, the global min / max / flags and the highest Hi-Z level (in the object), and the pixel count
//! (w8). Its callback is an engine callback ([`callbacks`], installed at start by `game_core::engine`).
//!
//! - `HOS_NATIVE_OCC_RASTER=0`: no callback is installed: every call runs lifted.
//! - unset or `1`: each call on the host, but those it declines: the cell loop's later entries (x9, the row, not 0),
//!   FPCR not at its default (FZ aside), the debug box-dump mode (the object's byte 1, bit 1), sizes out of range, a
//!   range outside guest memory, and a cell whose rectangle falls outside the tiles (the kernel stops; the lifted code
//!   does the call again over what it left, an OR and a max: the same result). `HOS_AB` may flip it off within a run.
//! - `check`: the kernel into copies of the tiles and the Hi-Z cells, the lifted code for real, and both compared at
//!   `occ.rasterEnd` (+0x117c, installed only in check mode): every byte of the tiles and the Hi-Z cells, the stats, the
//!   global values and w8. The lifted result is the one kept. A `occ_raster` line every 10 s counts the calls and the
//!   mismatches (the first one's detail logged), and one at the close. Slow: for a look in the game.
//!
//! Every page the kernel wrote is marked for the renderer's write watch, as the lifted stores mark theirs.
#![allow(unsafe_code)]

mod kernel;

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering::Relaxed};

use game_sites::{SiteCx, SiteFn, SiteId};

use crate::kernel::{Args, BOUNDS, MIP, MIP_DESC, Mem, Out, Path, TILE};

/// How the rasterizer runs (`HOS_NATIVE_OCC_RASTER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Everything lifted.
    Off,
    /// The kernel, the declines lifted (the default).
    On,
    /// Both, compared; the lifted result kept.
    Check,
}

/// `HOS_NATIVE_OCC_RASTER` as read (bit 7: its start line not yet logged; 0xff: not read).
static MODE: AtomicU8 = AtomicU8::new(0xff);
const UNLOGGED: u8 = 0x80;

/// Check mode: the host has no `occ.rasterEnd` site (nothing is compared).
static END_MISSING: AtomicBool = AtomicBool::new(false);

const SWITCH: &str = "HOS_NATIVE_OCC_RASTER";

fn read_mode() -> Mode {
    match host_sys::paths::switch(SWITCH) {
        None => Mode::On,
        Some(v) if host_sys::paths::switch_value_off(&v) => Mode::Off,
        Some(v) if v.trim_start().starts_with(['c', 'C']) => Mode::Check,
        Some(_) => Mode::On,
    }
}

fn mode_bits() -> u8 {
    let m = MODE.load(Relaxed);
    if m != 0xff {
        return m;
    }
    let read = read_mode() as u8 | UNLOGGED;
    match MODE.compare_exchange(0xff, read, Relaxed, Relaxed) {
        Ok(_) => read,
        Err(now) => now,
    }
}

fn mode_of(bits: u8) -> Mode {
    match bits & !UNLOGGED {
        0 => Mode::Off,
        1 => Mode::On,
        _ => Mode::Check,
    }
}

/// `HOS_NATIVE_OCC_RASTER`, read once.
#[must_use]
pub fn mode() -> Mode {
    mode_of(mode_bits())
}

/// The mode at the hook's call: the first call says it in the log (the callbacks are installed before the log is
/// open).
fn mode_at_call() -> Mode {
    let m = mode_bits();
    if m & UNLOGGED != 0 && MODE.compare_exchange(m, m & !UNLOGGED, Relaxed, Relaxed).is_ok() {
        let mode = mode_of(m);
        if mode != Mode::Off {
            host_sys::log::info(&format!(
                "occ_raster: the occlusion rasterizer f_808226e0 on the host ({SWITCH}{})",
                if mode == Mode::Check {
                    "=check: each call compared with the lifted code, which is kept"
                } else {
                    ", on by default; =0 runs it lifted"
                }
            ));
            if mode == Mode::Check && END_MISSING.load(Relaxed) {
                host_sys::log::info("occ_raster: the host has no occ.rasterEnd site: nothing is compared");
            }
        }
    }
    mode_of(m)
}

/// The engine callbacks, by site: none with `HOS_NATIVE_OCC_RASTER=0`; the way out's (check mode's compare) only in
/// check mode. Called once at start (`game_core::engine::install`).
#[must_use]
pub fn callbacks() -> Vec<(&'static str, SiteFn)> {
    match mode() {
        Mode::Off => Vec::new(),
        Mode::On => vec![("occ.raster", on_raster as SiteFn)],
        Mode::Check => {
            END_MISSING.store(SiteId::by_name("occ.rasterEnd").is_none(), Relaxed);
            vec![("occ.raster", on_raster as SiteFn), ("occ.rasterEnd", on_raster_end as SiteFn)]
        }
    }
}

/// At the close (the game's shutdown): check mode's last counts.
pub fn end() {
    if MODE.load(Relaxed) & !UNLOGGED == Mode::Check as u8 {
        log_stats(" (HOS_NATIVE_OCC_RASTER=check final)");
    }
}

// ---- the call's values ----

/// FPCR bits the kernel cannot follow: everything but FZ (bit 24) of the defaults (as the cloth's gate).
const FPCR_MASK: u64 = 0x06C8_FF07 | 1 << 32;

/// The guest addresses the kernel writes, to mark (and, in check mode, to compare).
struct Written {
    self_va: u64,
    heights_va: u64,
    tiles_va: u64,
    tiles_bytes: usize,
    mips_va: u64,
    mips_bytes: usize,
}

fn rd32(p: Mem, off: usize) -> u32 {
    p.u32(off)
}

fn rd64(p: Mem, off: usize) -> u64 {
    u64::from(p.u32(off)) | u64::from(p.u32(off + 4)) << 32
}

/// The registers the hook reads, copied out of the guest thread's context.
struct Regs {
    /// X0 to X30, then SP.
    x: [u64; 32],
    /// Q0 to Q31, the low half first.
    v: [[u64; 2]; 32],
    fpcr: u64,
}

/// The running hook's registers.
fn regs(cx: &mut SiteCx<'_, '_>) -> Regs {
    let c = cx.guest().as_raw();
    // SAFETY: the context the lifted code handed the running hook; each field is read alone (another thread may set
    // the context's `poll`, never these).
    unsafe { Regs { x: (*c).x, v: (*c).vreg, fpcr: (*c).fpcr } }
}

/// The guest range `[va, va + n)` as a [`Mem`], `None` when any of it is outside guest memory.
fn guest(va: u64, n: u64) -> Option<Mem> {
    let p = host_sys::mem::range(va, n)?;
    // SAFETY: the guest window is mapped once for the run and never moved; the range is wholly inside it.
    Some(unsafe { Mem::new(p.as_ptr(), usize::try_from(n).ok()?) })
}

/// The call's values and memory, or `None` (declined: lifted).
fn extract(c: &Regs) -> Option<(Args, Mem, Written)> {
    if c.fpcr & FPCR_MASK != 0 {
        return None;
    }
    let self_va = c.x[19];
    let tiles_va = c.x[20];
    let sp_va = c.x[31];
    let obj = guest(self_va, 0x700)?;
    let sp = guest(sp_va, 0xb0)?;

    // (the debug box-dump mode, +0x14ac, is kept lifted)
    if obj.u8(1) & 2 != 0 {
        return None;
    }

    let grid_w = rd32(obj, 0x510) as i32;
    let grid_h = rd32(obj, 0x514) as i32;
    let tile_w = rd32(obj, 0x5c0) as i32;
    let tile_h = rd32(obj, 0x5c4) as i32;
    let tile_dim = obj.u8(0x6dd);
    if grid_w < 1 || grid_h < 1 || tile_w < 1 || tile_h < 1 || tile_dim == 0 || tile_dim > 4 {
        return None;
    }

    let heights_va = rd64(obj, 0x650);
    let flags_va = rd64(obj, 0x658);
    let x_bounds_va = rd64(obj, 0x4f8);
    let z_bounds_va = rd64(obj, 0x508);
    let x_cnt = rd32(obj, 0x4f0);
    let z_cnt = rd32(obj, 0x500);
    let mip_cap = rd32(obj, 0x6b0);
    let mips_va = rd64(obj, 0x6b8);
    let mip_desc_cnt = rd32(obj, 0x6c0);
    let mip_descs_va = rd64(obj, 0x6c8);
    let n_mips = obj.u8(0x6d8);

    let grid_n = u64::from(grid_w as u32) * u64::from(grid_h as u32);
    let tile_n = u64::from(tile_w as u32) * u64::from(tile_h as u32);
    if grid_n > 1 << 24 || tile_n > 1 << 22 || mip_cap > 1 << 22 {
        return None;
    }
    if n_mips > 0 && mip_cap == 0 {
        return None;
    }
    // (the last bounds record read: the grid's last column / row, or the last record when there are fewer)
    let last = |n: u32, cnt: u32| if cnt > 0 { u64::from(n.min(cnt)) - 1 } else { 0 };
    let x_max_idx = last(grid_w as u32, x_cnt);
    let z_max_idx = last(grid_h as u32, z_cnt);
    let md_count = match (n_mips, mip_desc_cnt) {
        (0, _) => 0,
        (_, 0) => 1,
        (n, d) => u64::from(u32::from(n).min(d)),
    };
    let tiles_bytes = tile_n * TILE as u64;
    let mips_bytes = if n_mips > 0 { u64::from(mip_cap) * MIP as u64 } else { 0 };

    let heights = guest(heights_va, grid_n * 4)?;
    let cell_flags = guest(flags_va, grid_n)?;
    let x_bounds = guest(x_bounds_va, x_max_idx * BOUNDS as u64 + 16)?;
    let z_bounds = guest(z_bounds_va, z_max_idx * BOUNDS as u64 + 16)?;
    let tiles = guest(tiles_va, tiles_bytes)?;
    let (mip_descs, mips) = if n_mips > 0 {
        (Some(guest(mip_descs_va, md_count * MIP_DESC as u64)?), Some(guest(mips_va, mips_bytes)?))
    } else {
        (None, None)
    };

    let s = |n: usize| f32::from_bits(c.v[n][0] as u32);
    let y_min = obj.f32(0x1d8);
    let a = Args {
        grid_w,
        grid_h,
        tile_w,
        tile_h,
        screen_h: c.x[10] as i32,
        tile_dim,
        n_mips,
        max_mip_cfg: obj.u8(0x6d9),
        use_interior_fastpath: c.x[13] & 1 != 0,
        flag_mask: rd32(sp, 0x0c),
        flag_hi_bit: rd32(sp, 0x10),
        x_cnt,
        z_cnt,
        mip_cap,
        mip_desc_cnt,
        y_min,
        y_range: obj.f32(0x1dc) - y_min,
        height_step: sp.f32(0x1c),
        far_depth: obj.f32(0x44c),
        cull_min_z: sp.f32(0x20),
        clamp_depth_min: sp.f32(0x14),
        flag_depth_thresh: sp.f32(0x18),
        bias: obj.f32(0x67c),
        sw: sp.f32(0x58),
        sw_m1: sp.f32(0x54),
        sh: sp.f32(0x50),
        sh_m1: sp.f32(0x4c),
        vx: [s(7), s(25), sp.f32(0xa0), sp.f32(0x90)],
        vy: [s(12), s(26), sp.f32(0x80), sp.f32(0x70)],
        vz: [s(31), sp.f32(0x24), sp.f32(0x2c), sp.f32(0x28)],
        vw: [s(9), s(24), sp.f32(0x60), sp.f32(0x5c)],
        heights,
        cell_flags,
        x_bounds,
        z_bounds,
        mip_descs,
        tiles,
        mips,
    };
    let w = Written {
        self_va,
        heights_va,
        tiles_va,
        tiles_bytes: tiles_bytes as usize,
        mips_va,
        mips_bytes: mips_bytes as usize,
    };
    Some((a, obj, w))
}

/// The object's bytes the code after the loop reads: the stats (+0x690..+0x6a8) and the highest Hi-Z level (+0x6da).
const OUT_LO: usize = 0x690;
const OUT_HI: usize = 0x6db;

fn store_out(obj: Mem, o: &Out) {
    for (i, v) in o.stats.iter().enumerate() {
        obj.set_f32(0x690 + 4 * i, *v);
    }
    obj.set_f32(0x6a0, o.global_min);
    obj.set_f32(0x6a4, o.global_max);
    obj.set_u8(0x6a8, o.global_flags);
    obj.set_u8(0x6da, o.max_mip_out);
}

// ---- the hook ----

/// `occ.raster` (the cell loop's set-up, a jump to +0x117c): non-zero, the host did the loop and the pyramid.
fn on_raster(cx: &mut SiteCx<'_, '_>) -> i32 {
    // (the loop's later entries: only its first, row 0, is taken)
    if cx.guest().x(9) != 0 {
        return 0;
    }
    match mode_at_call() {
        Mode::Off => 0,
        Mode::On => {
            let Some(w8) = raster(&regs(cx)) else { return 0 };
            cx.guest().set_x(8, u64::from(w8));
            1
        }
        Mode::Check => {
            check_start(&regs(cx));
            0
        }
    }
}

/// The plain path: the pixel count (w8) when the call was done, `None` when it is the lifted code's.
fn raster(c: &Regs) -> Option<u32> {
    if host_sys::paths::ab_value(c"HOS_NATIVE_OCC_RASTER", 1) == 0 {
        return None;
    }
    let (a, obj, w) = extract(c)?;
    host_sys::mem::writing(w.tiles_va, w.tiles_bytes as u64);
    host_sys::mem::writing(w.mips_va, w.mips_bytes as u64);
    let out = kernel::run(&a, Path::detect())?;
    store_out(obj, &out);
    host_sys::mem::mark(w.tiles_va, w.tiles_bytes as u64);
    if w.mips_bytes > 0 {
        host_sys::mem::mark(w.mips_va, w.mips_bytes as u64);
    }
    host_sys::mem::mark(w.self_va + OUT_LO as u64, (OUT_HI - OUT_LO) as u64);
    Some(out.pixel_count)
}

// ---- check mode ----

/// A call the kernel did into copies, waiting for the lifted code's way out.
struct Pending {
    expected: Out,
    w: Written,
    /// The kernel's tiles, then its Hi-Z cells.
    copy: Vec<u8>,
    grid: (i32, i32),
    tiles: (i32, i32),
}

thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

static CALLS: AtomicI64 = AtomicI64::new(0);
static NATIVE: AtomicI64 = AtomicI64::new(0);
static DECLINED: AtomicI64 = AtomicI64::new(0);
static CHECKED: AtomicI64 = AtomicI64::new(0);
static UNCHECKED: AtomicI64 = AtomicI64::new(0);
static MISMATCHES: AtomicI64 = AtomicI64::new(0);
static REPORTED: AtomicBool = AtomicBool::new(false);
static LAST_LOG: AtomicI64 = AtomicI64::new(0);
const LOG_NS: i64 = 10_000_000_000;

fn log_stats(what: &str) {
    host_sys::log::info(&format!(
        "occ_raster{what}: calls {} (native {}, lifted {}), compared {}, not compared {}, MISMATCHES {}",
        CALLS.load(Relaxed),
        NATIVE.load(Relaxed),
        DECLINED.load(Relaxed),
        CHECKED.load(Relaxed),
        UNCHECKED.load(Relaxed),
        MISMATCHES.load(Relaxed),
    ));
}

/// Guest bytes copied out without faulting (`None`: some of them have no memory behind them now).
fn copy_out(va: u64, n: usize) -> Option<Vec<u8>> {
    let mut v = vec![0u8; n];
    host_sys::mem::copy_out(va, &mut v).then_some(v)
}

/// At `occ.raster` in check mode: the kernel into copies of what it writes (and of the heights, the one large input),
/// the lifted code left to run for real.
fn check_start(c: &Regs) {
    PENDING.with_borrow_mut(|p| *p = None);
    CALLS.fetch_add(1, Relaxed);
    let Some((mut a, _, w)) = extract(c) else {
        DECLINED.fetch_add(1, Relaxed);
        return;
    };
    let heights_bytes = a.grid_w as usize * a.grid_h as usize * 4;
    let (Some(mut copy), Some(mut mips), Some(mut heights), false) = (
        copy_out(w.tiles_va, w.tiles_bytes),
        copy_out(w.mips_va, w.mips_bytes),
        copy_out(w.heights_va, heights_bytes),
        END_MISSING.load(Relaxed),
    ) else {
        UNCHECKED.fetch_add(1, Relaxed);
        return;
    };
    // SAFETY: the copies are this function's vectors, alive for the kernel's run and not otherwise borrowed.
    unsafe {
        a.tiles = Mem::new(copy.as_mut_ptr(), copy.len());
        a.mips = a.mips.map(|_| Mem::new(mips.as_mut_ptr(), mips.len()));
        a.heights = Mem::new(heights.as_mut_ptr(), heights.len());
    }
    let Some(expected) = kernel::run(&a, Path::detect()) else {
        DECLINED.fetch_add(1, Relaxed);
        return;
    };
    copy.extend_from_slice(&mips);
    NATIVE.fetch_add(1, Relaxed);
    PENDING.with_borrow_mut(|p| {
        *p = Some(Pending { expected, w, copy, grid: (a.grid_w, a.grid_h), tiles: (a.tile_w, a.tile_h) });
    });
}

/// `occ.rasterEnd` (+0x117c, check mode): the kernel's answer against the lifted code's.
fn on_raster_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    let Some(p) = PENDING.with_borrow_mut(Option::take) else { return 0 };
    let what = compare(cx.guest().w(8), &p);
    CHECKED.fetch_add(1, Relaxed);
    if let Some(what) = what {
        MISMATCHES.fetch_add(1, Relaxed);
        if !REPORTED.swap(true, Relaxed) {
            host_sys::log::info(&format!(
                "occ_raster: MISMATCH (grid {}x{} tile {}x{}): {what}",
                p.grid.0, p.grid.1, p.tiles.0, p.tiles.1
            ));
        }
    }
    let now = host_sys::time::now_ns();
    let last = LAST_LOG.load(Relaxed);
    if last == 0 {
        let _ = LAST_LOG.compare_exchange(0, now, Relaxed, Relaxed);
    } else if now - last >= LOG_NS && LAST_LOG.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        log_stats(" (HOS_NATIVE_OCC_RASTER=check)");
    }
    0
}

/// The first difference between the kernel's answer and the lifted code's, said; `None` when they are the same bits.
fn compare(w8: u32, p: &Pending) -> Option<String> {
    let e = &p.expected;
    if w8 != e.pixel_count {
        return Some(format!("w8 host {} lifted {w8}", e.pixel_count));
    }
    let Some(obj) = guest(p.w.self_va, 0x700) else { return Some("the object is gone".into()) };
    for (i, v) in e.stats.iter().enumerate() {
        let got = rd32(obj, 0x690 + 4 * i);
        if got != v.to_bits() {
            return Some(format!(
                "stat[{i}] host {:08x} ({v}) lifted {got:08x} ({})",
                v.to_bits(),
                f32::from_bits(got)
            ));
        }
    }
    let lifted = (rd32(obj, 0x6a0), rd32(obj, 0x6a4), obj.u8(0x6a8), obj.u8(0x6da));
    let host = (e.global_min.to_bits(), e.global_max.to_bits(), e.global_flags, e.max_mip_out);
    if lifted != host {
        return Some(format!(
            "global min/max/flags host ({:08x},{:08x},{:02x},{:02x}) lifted ({:08x},{:08x},{:02x},{:02x})",
            host.0, host.1, host.2, host.3, lifted.0, lifted.1, lifted.2, lifted.3
        ));
    }
    let (tiles, mips) = p.copy.split_at(p.w.tiles_bytes);
    for (name, va, mine, size) in [("tile", p.w.tiles_va, tiles, TILE), ("mip", p.w.mips_va, mips, MIP)] {
        if mine.is_empty() {
            continue;
        }
        let Some(real) = copy_out(va, mine.len()) else { return Some(format!("the {name}s are gone")) };
        if let Some(i) = mine.iter().zip(&real).position(|(a, b)| a != b) {
            return Some(format!("{name} {} byte {} host {:02x} lifted {:02x}", i / size, i % size, mine[i], real[i]));
        }
    }
    None
}

/// Serialises the tests that use the crate's shared state (the mode, the counts).
#[cfg(test)]
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A test's start: the stand-in host empty, the mode `m` (its start line logged already), the counts at zero. Hold the
/// guard for the test.
#[cfg(test)]
pub(crate) fn test_start(m: Mode) -> std::sync::MutexGuard<'static, ()> {
    let g = TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    MODE.store(m as u8, Relaxed);
    END_MISSING.store(false, Relaxed);
    for c in [&CALLS, &NATIVE, &DECLINED, &CHECKED, &UNCHECKED, &MISMATCHES, &LAST_LOG] {
        c.store(0, Relaxed);
    }
    REPORTED.store(false, Relaxed);
    PENDING.with_borrow_mut(|p| *p = None);
    g
}

#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;
