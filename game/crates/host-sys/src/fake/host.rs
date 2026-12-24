//! The stand-in host's C functions: what `crate::host` names with the feature `fake`. Each function of the host's that
//! the stand-in plays is here, by its name and with a type the wrappers' call takes (a pointer the wrapper hands a
//! local through is a reference here), over this thread's stand-in ([`super`]); every other one is `ffi::stub`'s,
//! which does nothing and gives 0 or null. The host's integer globals are [`Global`]s of the stand-in's fields.
//!
//! A string the host would own and the caller copies at once is the stand-in's last answer ([`said`]).

#![allow(non_upper_case_globals, reason = "the host's own names")]

use core::ffi::{c_char, c_double, c_int, c_uint, c_void};
use core::sync::atomic::Ordering;

pub(crate) use crate::ffi::stub::*;

use super::{Host, InputEvent, with};
use crate::Ctx;
use crate::call::Registers;
use crate::ffi::{GameBinds, GameCallMore, HosPad, HosPadTransform, HosRomfsFile, HosRomfsVisit, MovieMenu};
use crate::host_str;

/// A C string of the caller's as Rust's (`""` for null).
fn text(p: *const c_char) -> String {
    host_str(p).unwrap_or_default()
}

/// `s` kept as the stand-in's last string answer, which lives until the next: its C string (null for `None`).
fn said(s: Option<String>) -> *const c_char {
    with(|h| match s {
        Some(s) => {
            h.said = crate::c_string(&s);
            h.said.as_ptr()
        }
        None => core::ptr::null(),
    })
}

/// `s` written NUL-ended into the caller's `cap` bytes at `out`, cut to fit: 1, or 0 with no room.
///
/// # Safety
///
/// `out` is writable for `cap` bytes.
unsafe fn put_text(out: *mut c_char, cap: usize, s: &str) -> c_int {
    if out.is_null() || cap == 0 {
        return 0;
    }
    let n = s.len().min(cap - 1);
    // SAFETY: the caller's cap bytes at out, of which n + 1 are written.
    unsafe {
        core::ptr::copy_nonoverlapping(s.as_ptr().cast(), out, n);
        out.add(n).write(0);
    }
    1
}

/// `v` written into the caller's `v.len()` values at `out`.
///
/// # Safety
///
/// `out` is writable for `v.len()` values.
unsafe fn put<T: Copy>(out: *mut T, v: &[T]) {
    // SAFETY: the caller's contract.
    unsafe { core::ptr::copy_nonoverlapping(v.as_ptr(), out, v.len()) };
}

/// `bytes` handed to the caller as the host's allocation, kept until its [`hos_free`]: their address, `n` their count.
fn give(bytes: Vec<u8>, n: &mut usize) -> *mut u8 {
    let b = bytes.into_boxed_slice();
    *n = b.len();
    let p = b.as_ptr().cast_mut();
    with(|h| h.given.insert(p as usize, b));
    p
}

/// A global of the host's the wrappers read and write as atomics, in the stand-in: one of its fields, as the global's
/// value. A field the stand-in does not keep reads as the host's start.
pub(crate) struct Global<T> {
    get: fn(&Host) -> T,
    set: fn(&mut Host, T),
}

impl<T> Global<T> {
    /// Reads it (the host's `load`).
    pub(crate) unsafe fn load(&self, _: Ordering) -> T {
        with(|h| (self.get)(h))
    }

    /// Writes it (the host's `store`).
    pub(crate) unsafe fn store(&self, v: T, _: Ordering) {
        with(|h| (self.set)(h, v));
    }
}

impl Global<i32> {
    /// Adds to it (the host's `fetch_add`).
    pub(crate) unsafe fn fetch_add(&self, v: i32, _: Ordering) -> i32 {
        with(|h| {
            let old = (self.get)(h);
            (self.set)(h, old.wrapping_add(v));
            old
        })
    }
}

// (the ones the stand-in has at the host's start, 0, for good)
pub(crate) static hos_chain_on: Global<i32> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_wide_out: Global<u64> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_shadow_res_granted: Global<u32> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_control_on: Global<i32> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_present_count: Global<i64> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_hid_given: Global<u64> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_main_base: Global<u64> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_main_size: Global<u64> = Global { get: |_| 0, set: |_, _| {} };
pub(crate) static hos_main_code_end: Global<u64> = Global { get: |_| 0, set: |_, _| {} };
// (side 1 runs while a test gives any switch an A/B: `hos_ab_value_at` then answers by name)
pub(crate) static hos_ab_side_now: Global<i32> =
    Global { get: |h| if h.ab.is_empty() { -1 } else { 1 }, set: |_, _| {} };
pub(crate) static hos_scene_rgba16f: Global<i32> =
    Global { get: |h| i32::from(h.render.scene_rgba16f), set: |_, _| {} };
pub(crate) static hos_scene_rgba16f_wanted: Global<i32> =
    Global { get: |h| i32::from(h.render.scene_rgba16f_wanted), set: |h, v| h.render.scene_rgba16f_wanted = v != 0 };
pub(crate) static hos_fixed_resolution: Global<i32> =
    Global { get: |h| i32::from(h.render.fixed_resolution), set: |_, _| {} };
pub(crate) static hos_fixed_scale_bits: Global<u32> = Global { get: |h| h.render.fixed_scale_bits, set: |_, _| {} };
pub(crate) static hos_dynres_runs: Global<i32> =
    Global { get: |h| h.render.dynamic_frames, set: |h, v| h.render.dynamic_frames = v };
pub(crate) static hos_res_module: Global<u64> =
    Global { get: |h| h.render.res_module, set: |h, v| h.render.res_module = v };

// ---- guest memory ----

pub(crate) unsafe fn hos_mem_region(addr: u64, size: u64) -> c_int {
    if super::range(addr, size).is_some() { crate::mem::region::HEAP } else { 0 }
}

pub(crate) unsafe fn hos_mem_copy_out(a: u64, dst: *mut c_void, n: u64) -> c_int {
    let Some(p) = super::range(a, n) else { return 0 };
    // SAFETY: the stand-in's range is one of this thread's buffers, n bytes long from p; dst is the caller's n bytes.
    unsafe { core::ptr::copy_nonoverlapping(p.as_ptr(), dst.cast::<u8>(), n as usize) };
    1
}

pub(crate) unsafe fn hos_sys_alloc(size: u64, align: u64) -> u64 {
    super::sys_alloc(size, align).unwrap_or(0)
}

pub(crate) unsafe fn hos_free(p: *mut c_void) {
    with(|h| h.given.remove(&(p as usize)));
}

pub(crate) unsafe fn hos_guest_mark(a: u64, size: c_uint) {
    let held = super::range(a, u64::from(size)).map_or_else(Vec::new, |_| super::read(a, size as usize));
    with(|h| {
        h.marks.push((a, u64::from(size)));
        h.held.push(held);
    });
}

/// No other thread wakes the stand-in's wait: 1 (as a wake) when the word does not hold `expected` already, else 0 (as
/// a time run out). An unaligned or unmapped word is no word: 0.
pub(crate) unsafe fn hos_guest_wait32(a: u64, expected: u32, _ms: u32) -> c_int {
    if !a.is_multiple_of(4) {
        return 0;
    }
    let Some(p) = super::range(a, 4) else { return 0 };
    // SAFETY: range checked 4 bytes of this thread's regions; read unaligned, as a test may map at any address.
    let now = unsafe { core::ptr::read_unaligned(p.as_ptr().cast::<u32>()) };
    c_int::from(now != expected)
}

pub(crate) unsafe fn hos_guest_wake32(a: u64, all: c_int) {
    with(|h| h.wakes.push((a, all != 0)));
}

pub(crate) unsafe fn hos_guest_tls_get(slot: u32) -> u64 {
    with(|h| h.tls.get(slot as usize).copied().unwrap_or(0))
}

pub(crate) unsafe fn hos_guest_tls_set(slot: u32, value: u64) {
    super::tls_set(slot, value);
}

// ---- the game's functions ----

pub(crate) unsafe fn game_has(fn_addr: u64) -> c_int {
    with(|h| c_int::from(h.functions.contains_key(&fn_addr) || h.regs_functions.contains_key(&fn_addr)))
}

/// A function of the fake game called with `args`: its x0, s0 and s1, `None` when there is none at `fn_addr`.
fn call(fn_addr: u64, args: *const u64, nargs: c_int) -> Option<crate::call::CallResult> {
    let f = with(|h| h.functions.get(&fn_addr).cloned())?;
    // SAFETY: the wrapper hands args.len() (at most 8) arguments of its own, alive for the call.
    let args = unsafe { core::slice::from_raw_parts(args, usize::try_from(nargs).unwrap_or(0)) };
    Some(f(args))
}

pub(crate) unsafe fn game_call(
    _c: *mut Ctx,
    fn_addr: u64,
    _sp: u64,
    nargs: c_int,
    args: *const u64,
    ret: &mut u64,
) -> c_int {
    call(fn_addr, args, nargs).map_or(0, |r| {
        *ret = r.x0;
        1
    })
}

/// A call with x8, the link register and s0 and s1 back (`game_call_more`), or with every argument register
/// (`nvargs` 8): the latter goes to the functions [`super::add_regs_function`] gave, on the stack at `sp`.
pub(crate) unsafe fn game_call_more(
    _c: *mut Ctx,
    fn_addr: u64,
    sp: u64,
    nargs: c_int,
    args: *const u64,
    ret: &mut u64,
    more: &GameCallMore,
) -> c_int {
    if more.nvargs > 0 {
        let Some(f) = with(|h| h.regs_functions.get(&fn_addr).cloned()) else { return 0 };
        // SAFETY: the wrapper's 8 x and 8 v registers, alive for the call; vret is its 4 values.
        let (x, v) = unsafe { (*args.cast::<[u64; 8]>(), *more.vargs.cast::<[u64; 8]>()) };
        let r = f(sp, &Registers { x, x8: (more.set_x8 != 0).then_some(more.x8), v });
        *ret = r.x0;
        // SAFETY: as above.
        unsafe { put(more.vret, &r.v) };
        return 1;
    }
    let Some(r) = call(fn_addr, args, nargs) else { return 0 };
    *ret = r.x0;
    // SAFETY: s0 and s1 are the wrapper's locals.
    unsafe {
        put(more.s0, &[r.s0]);
        put(more.s1, &[r.s1]);
    }
    1
}

/// A run of a function of the fake game on a context: its arguments are the context's x0 to x7, and its x0, s0 and s1
/// are written back into the context (the rest left as it was).
pub(crate) unsafe fn game_run(c: *mut Ctx, fn_addr: u64) -> c_int {
    let Some(f) = with(|h| h.functions.get(&fn_addr).cloned()) else { return 0 };
    // SAFETY: run_on's contract: c is the caller's context, borrowed by nothing else for the call. The fake function
    // gets a copy of the arguments, so no borrow of the context is held while it runs.
    let Some(c) = (unsafe { c.as_mut() }) else { return 0 };
    let args: [u64; 8] = core::array::from_fn(|i| c.x[i]);
    let r = f(&args);
    c.x[0] = r.x0;
    c.vreg[0] = [u64::from(r.s0.to_bits()), 0];
    c.vreg[1] = [u64::from(r.s1.to_bits()), 0];
    1
}

/// The test thread's own context: null unless [`super::set_own_sp`] made the thread a guest thread.
pub(crate) unsafe fn hos_ctx() -> *mut Ctx {
    with(|h| h.own_ctx.as_mut().map_or(core::ptr::null_mut(), |c| core::ptr::from_mut(&mut **c)))
}

pub(crate) unsafe fn hos_site_callee_get() -> u64 {
    with(|h| h.callee)
}

pub(crate) unsafe fn hos_site_callee_set(callee: u64) {
    with(|h| h.callee = callee);
}

/// The host's fused multiply-add (Arm's NaNs and flush-to-zero are not modelled in tests).
pub(crate) unsafe fn recomp_fpe_fma32(_c: *mut Ctx, a: u64, b: u64, addend: u64) -> u64 {
    let f = |v: u64| f32::from_bits(v as u32);
    u64::from(f(a).mul_add(f(b), f(addend)).to_bits())
}

pub(crate) unsafe fn recomp_fpe_div32(_c: *mut Ctx, a: u64, b: u64) -> u64 {
    let f = |v: u64| f32::from_bits(v as u32);
    u64::from((f(a) / f(b)).to_bits())
}

// ---- waits and locks ----

pub(crate) unsafe fn hos_wait_bound() -> c_int {
    1
}

pub(crate) unsafe fn hos_ab_value_at(name: *const c_char, normal: c_int, _side: c_int) -> c_int {
    let name = text(name);
    with(|h| h.ab.get(&name).copied().unwrap_or(normal))
}

// ---- the log, the clocks, what this build is ----

/// The log's line, which the wrapper hands as a `"%s"` format and its one argument.
pub(crate) unsafe fn hos_log_at(level: c_int, _fmt: *const c_char, line: *const c_char) {
    use crate::log::Level;
    let level =
        [Level::Error, Level::Warn, Level::Info, Level::Debug].get(level as usize).copied().unwrap_or(Level::Trace);
    let line = text(line);
    with(|h| h.log.push((level, line)));
}

pub(crate) unsafe fn hos_now_ns() -> i64 {
    with(|h| {
        h.now += h.tick;
        h.now
    })
}

pub(crate) unsafe fn hos_thread_cpu_ns() -> i64 {
    with(|h| {
        h.cpu += h.tick;
        h.cpu
    })
}

pub(crate) unsafe fn hos_thread_user_ns() -> i64 {
    with(|h| {
        h.cpu += h.tick;
        h.cpu - h.sys
    })
}

/// User and CPU time as one read: one tick for both. No faults are counted.
pub(crate) unsafe fn hos_thread_usage(out: *mut i64) {
    let v = with(|h| {
        h.cpu += h.tick;
        [h.cpu - h.sys, h.cpu, -1]
    });
    // SAFETY: the wrapper's three slots.
    unsafe { put(out, &v) };
}

pub(crate) unsafe fn hos_thread_major_faults() -> i64 {
    -1
}

pub(crate) unsafe fn hos_version() -> *const c_char {
    said(Some(with(|h| h.version.clone())))
}

pub(crate) unsafe fn hos_game_language() -> *const c_char {
    said(with(|h| h.game_language.as_ref().map(|(code, _)| code.clone())))
}

/// The language chosen: [`hos_game_language`]'s until a test sets it.
pub(crate) unsafe fn hos_game_language_id() -> *const c_char {
    said(with(|h| h.game_language.as_ref().map(|(_, id)| id.clone())))
}

pub(crate) unsafe fn hos_output_size(height: c_int) -> u32 {
    if height == 0 { 2560 } else { 1440 }
}

pub(crate) unsafe fn hos_rt_pool_size(game: u64) -> u64 {
    game
}

// ---- folders, files and switches ----

pub(crate) unsafe fn hos_switch(name: *const c_char) -> *const c_char {
    said(super::switch(&text(name)))
}

pub(crate) unsafe fn hos_switch_set(name: *const c_char, value: *const c_char) -> c_int {
    c_int::from(super::run::switch_set(&text(name), &text(value)))
}

pub(crate) unsafe fn hos_quit(code: c_int) {
    super::set_quit(code);
}

pub(crate) unsafe fn hos_saves_profile(folder: *const c_char) {
    super::set_dir(crate::paths::Dir::Saves, std::path::Path::new(&text(folder)));
}

/// The profile's `settings/settings.ini` when a test sets `LONGSHOT_PROFILE`.
pub(crate) unsafe fn hos_options_file() -> *const c_char {
    let profile = super::switch("LONGSHOT_PROFILE").filter(|p| !p.is_empty());
    said(profile.map(|p| std::path::Path::new(&p).join("settings").join("settings.ini").to_string_lossy().into_owned()))
}

pub(crate) unsafe fn rx_option_set(id: c_int, value: c_int) {
    super::set_renderer_option(id, value);
}

pub(crate) unsafe fn hos_control_adopt(h: isize) -> c_int {
    crate::builder::FAKE_ADOPTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(h);
    1
}

pub(crate) unsafe fn hos_zs_read(path: *const c_char, n: &mut usize, _limit: usize) -> *mut u8 {
    std::fs::read(text(path)).map_or(core::ptr::null_mut(), |b| give(b, n))
}

pub(crate) unsafe fn hos_zs_content_size(path: *const c_char) -> u64 {
    let path = std::path::PathBuf::from(text(path));
    super::written(&path)
        .map(|b| b.len() as u64)
        .or_else(|| std::fs::metadata(&path).ok().map(|m| m.len()))
        .unwrap_or(0)
}

/// `n` bytes at `data` as the stand-in's file at `path`.
///
/// # Safety
///
/// `data` holds `n` bytes.
unsafe fn keep_file(path: *const c_char, data: *const u8, n: usize) -> c_int {
    // SAFETY: the caller's contract.
    let data = unsafe { core::slice::from_raw_parts(data, n) };
    super::write_file(std::path::Path::new(&text(path)), data);
    1
}

pub(crate) unsafe fn hos_zs_write(path: *const c_char, data: *const u8, n: usize) -> c_int {
    // SAFETY: the wrapper's slice.
    unsafe { keep_file(path, data, n) }
}

pub(crate) unsafe fn hos_write_whole(path: *const c_char, data: *const c_void, size: usize) -> c_int {
    // SAFETY: the wrapper's slice.
    unsafe { keep_file(path, data.cast(), size) }
}

/// Game-free storage tests start with one writable mount.
pub(crate) unsafe fn hos_fs_save_mount() -> u64 {
    1
}

pub(crate) unsafe fn hos_fs_romfs_rel(path: *const c_char) -> *const c_char {
    said(super::romfs_rel(&text(path)))
}

pub(crate) unsafe fn hos_fs_resolve_read(guest: *const c_char, out: *mut c_char, cap: usize) -> c_int {
    let Some(host) = super::resolve_read(&text(guest)) else { return 0 };
    // SAFETY: the wrapper's buffer of cap bytes.
    unsafe { put_text(out, cap, &host) }
}

/// No builder: the game writes the trust file itself.
pub(crate) unsafe fn hos_trust_set(_: *const c_char, _: *const c_char, _: *const c_char, _: *const c_char) -> c_int {
    -1
}

// ---- the RomFS ----

pub(crate) unsafe fn hos_romfs_ready() -> c_int {
    1
}

pub(crate) unsafe fn hos_romfs_stat(rel: *const c_char, size: &mut u64) -> c_int {
    super::romfs_get(&text(rel)).map_or(0, |b| {
        *size = b.len() as u64;
        1
    })
}

pub(crate) unsafe fn hos_romfs_read(rel: *const c_char, n: &mut usize, limit: usize) -> *mut u8 {
    super::romfs_get(&text(rel)).filter(|b| b.len() <= limit).map_or(core::ptr::null_mut(), |b| give(b, n))
}

/// A file opened is its place among the stand-in's open files, one up.
pub(crate) unsafe fn hos_romfs_open(rel: *const c_char) -> *mut HosRomfsFile {
    let Some(b) = super::romfs_get(&text(rel)) else { return core::ptr::null_mut() };
    with(|h| {
        h.romfs_open.push(Some(b));
        core::ptr::without_provenance_mut(h.romfs_open.len())
    })
}

pub(crate) unsafe fn hos_romfs_file_read(f: *mut HosRomfsFile, off: u64, buf: *mut c_void, n: u64) -> i64 {
    with(|h| {
        let Some(Some(b)) = (f as usize).checked_sub(1).and_then(|i| h.romfs_open.get(i)) else { return -1 };
        let from = usize::try_from(off).unwrap_or(usize::MAX).min(b.len());
        let k = (b.len() - from).min(usize::try_from(n).unwrap_or(usize::MAX));
        // SAFETY: the wrapper's buffer of n bytes, of which k are written.
        unsafe { put(buf.cast(), &b[from..from + k]) };
        k as i64
    })
}

pub(crate) unsafe fn hos_romfs_file_close(f: *mut HosRomfsFile) {
    with(|h| {
        if let Some(open) = (f as usize).checked_sub(1).and_then(|i| h.romfs_open.get_mut(i)) {
            *open = None;
        }
    });
}

pub(crate) unsafe fn hos_romfs_head(rel: *const c_char, buf: *mut c_void, n: usize, _size: *mut u64) -> i64 {
    let Some(b) = super::romfs_get(&text(rel)) else { return -1 };
    let k = b.len().min(n);
    // SAFETY: the wrapper's buffer of n bytes, of which k are written.
    unsafe { put(buf.cast(), &b[..k]) };
    k as i64
}

/// The stand-in's RomFS files are taken as decoded already.
pub(crate) unsafe fn hos_zs_read_romfs_named(
    rel: *const c_char,
    n: &mut usize,
    limit: usize,
    _: *const c_char,
) -> *mut u8 {
    // SAFETY: as the wrapper's for the read.
    unsafe { hos_romfs_read(rel, n, limit) }
}

pub(crate) unsafe fn hos_zs_decode_named(
    z: *const u8,
    zn: usize,
    n: &mut usize,
    limit: usize,
    _: *const c_char,
) -> *mut u8 {
    if zn > limit {
        return core::ptr::null_mut();
    }
    // SAFETY: the wrapper's zn bytes.
    give(unsafe { core::slice::from_raw_parts(z, zn) }.to_vec(), n)
}

pub(crate) unsafe fn hos_zs_romfs_content_size(rel: *const c_char) -> u64 {
    super::romfs_get(&text(rel)).map_or(0, |b| b.len() as u64)
}

/// The file in one piece; what the piece answered (0 it stopped the stream), 0 with no file.
pub(crate) unsafe fn hos_zs_romfs_stream(
    rel: *const c_char,
    piece: unsafe extern "C" fn(arg: *mut c_void, p: *const u8, n: usize) -> c_int,
    arg: *mut c_void,
) -> c_int {
    let Some(b) = super::romfs_get(&text(rel)) else { return 0 };
    // SAFETY: the wrapper's callback and its argument, alive for the call; the bytes are ours for it.
    unsafe { piece(arg, b.as_ptr(), b.len()) }
}

/// A file's own spelling (the stand-in's files are matched as written).
pub(crate) unsafe fn hos_romfs_case(rel: *const c_char, out: *mut c_char, cap: usize) -> c_int {
    let rel = text(rel);
    if super::romfs_get(&rel).is_none() {
        return 0;
    }
    // SAFETY: the wrapper's buffer of cap bytes.
    unsafe { put_text(out, cap, &rel) }
}

/// The folder's entries handed to `visit`: their count, -1 (no folder) for none.
pub(crate) unsafe fn hos_romfs_list(rel: *const c_char, visit: HosRomfsVisit, arg: *mut c_void) -> c_int {
    let Some(entries) = super::romfs_list(&text(rel)) else { return -1 };
    for e in &entries {
        let name = crate::c_string(&e.name);
        // SAFETY: the wrapper's visitor and its argument, alive for the call; the name lives across it.
        unsafe { visit(arg, name.as_ptr(), c_int::from(e.is_dir), e.size) };
    }
    c_int::try_from(entries.len()).unwrap_or(c_int::MAX)
}

/// The renderer's decoder: none in the stand-in, nor ever.
pub(crate) unsafe fn hos_texture_decode(_: u32, _: u32, _: u32, _: u32, _: *const c_void, _: u64, _: *mut u8) -> c_int {
    -3
}

/// Kept ([`super::ui_textures`]) under id `1_000_000 + slot`.
pub(crate) unsafe fn hos_ui_texture_make(slot: u32, format: u32, width: u32, height: u32, pixels: *const u8) -> u32 {
    use crate::textures::UiFormat;
    let (format, bpp) = if format == 0 { (UiFormat::Rgba8Srgb, 4) } else { (UiFormat::R8, 1) };
    // SAFETY: the wrapper checked that pixels holds width * height * bpp bytes.
    let pixels = unsafe { core::slice::from_raw_parts(pixels, (width * height * bpp) as usize) };
    super::ui_texture_put(slot, format, width, height, pixels);
    1_000_000 + slot
}

// ---- the renderer ----

pub(crate) unsafe fn hos_mod_screenshot(_path: *const c_char) -> i64 {
    with(|h| {
        h.render.shots += 1;
        h.render.shots
    })
}

pub(crate) unsafe fn hos_mod_screenshot_state(_ticket: i64) -> c_int {
    with(|h| h.render.shot_state)
}

// ---- input ----

pub(crate) unsafe fn hos_hid_tap(presses: *const c_char) {
    super::tap(&text(presses));
}

pub(crate) unsafe fn hos_input_taken() -> c_int {
    with(|h| c_int::from(h.input_taken || h.ui_focus))
}

pub(crate) unsafe fn hos_pads_taken() -> c_int {
    with(|h| c_int::from((h.input_taken || h.ui_focus) && !h.popout_focus))
}

/// Every key reads up while the player's input is taken.
pub(crate) unsafe fn hos_key_down(vk: c_int) -> c_int {
    with(|h| c_int::from(h.keys.get(&vk).is_some_and(|d| *d && !(h.input_taken || h.ui_focus))))
}

pub(crate) unsafe fn hos_key_held(vk: c_int) -> c_int {
    with(|h| c_int::from(h.keys.get(&vk).copied().unwrap_or(false)))
}

/// Every key's press since the last take, all taken: a bit each, by virtual key.
pub(crate) unsafe fn hos_key_take_presses(out: *mut u8) {
    let mut bits = [0u8; 32];
    for vk in with(|h| core::mem::take(&mut h.key_taps)) {
        if let Ok(vk @ 0..256) = usize::try_from(vk) {
            bits[vk >> 3] |= 1 << (vk & 7);
        }
    }
    // SAFETY: the wrapper's 32 bytes.
    unsafe { put(out, &bits) };
}

pub(crate) unsafe fn hos_hid_stick(lx: c_int, ly: c_int, rx: c_int, ry: c_int, hold_ms: c_int) {
    super::input_event(InputEvent::Stick([lx, ly, rx, ry], hold_ms));
}

pub(crate) unsafe fn hos_hid_drag(dx: c_int, dy: c_int, right: c_int) {
    super::input_event(InputEvent::Drag(dx, dy, right != 0));
}

pub(crate) unsafe fn hos_move_stick_held() -> c_int {
    with(|h| c_int::from(h.move_stick_held))
}

pub(crate) unsafe fn hos_input_clear_toggles() {
    super::input_event(InputEvent::ClearToggles);
}

/// The pads' inputs held: the ones a test said, else those of the buttons the game last read.
pub(crate) unsafe fn hos_pad_raw() -> u32 {
    super::pad_raw()
}

/// What the chords read (`kind`: 0 neither, 1 the pads' inputs, 2 a replay's word): a replay's word, else none while
/// excluded, else the pads'.
pub(crate) unsafe fn hos_pad_raw_player(kind: *mut c_int) -> u32 {
    let (k, v) = match with(|h| (h.pad.given, h.pad.excluded)) {
        (Some(w), _) => (2, w),
        (None, true) => (0, 0),
        (None, false) => (1, super::pad_raw()),
    };
    // SAFETY: the caller's contract, the C function's: kind is valid for a write.
    unsafe { *kind = k };
    v
}

pub(crate) unsafe fn hos_pad_item_use(selected: c_int) {
    with(|h| h.pad.item_use = if selected != 0 { 1 } else { 2 });
}

pub(crate) unsafe fn hos_pad_menu_button(slot: c_int) {
    with(|h| h.pad.menu_button = slot);
}

pub(crate) unsafe fn hos_pad_menu_presses(slot: c_int) -> u32 {
    with(|h| usize::try_from(slot - 1).ok().and_then(|i| h.pad.menu_presses.get(i).copied()).unwrap_or(0))
}

/// Stopping forgets the last read.
pub(crate) unsafe fn hos_pad_watch(on: c_int) {
    with(|h| {
        h.pad.watching = on != 0;
        if on == 0 {
            h.pad.last = None;
        }
    });
}

pub(crate) unsafe fn hos_pad_last(out: &mut HosPad) -> c_int {
    with(|h| match (h.pad.torn, h.pad.last) {
        (true, _) => -1,
        (false, Some(p)) => {
            *out = p;
            1
        }
        (false, None) => 0,
    })
}

pub(crate) unsafe fn hos_pad_set(replace: c_int, pad: *const HosPad, consume: u32) {
    // SAFETY: null or the wrapper's record.
    let pad = (replace != 0).then(|| unsafe { pad.as_ref() }.copied()).flatten();
    with(|h| h.pad.set = Some((pad, consume)));
}

pub(crate) unsafe fn hos_pad_press(button: c_int, until_ns: i64) {
    with(|h| {
        let at = &mut h.pad.presses[button as usize];
        *at = (*at).max(until_ns);
    });
}

pub(crate) unsafe fn hos_pad_press_set(button: c_int, until_ns: i64) {
    with(|h| h.pad.presses[button as usize] = until_ns.max(0));
}

pub(crate) unsafe fn hos_pad_transform(t: *const HosPadTransform) {
    // SAFETY: null or the wrapper's record.
    let t = unsafe { t.as_ref() }.copied();
    with(|h| h.pad.transform = t);
}

pub(crate) unsafe fn hos_pointer_hold(on: c_int) {
    with(|h| h.pad.pointer_held = on != 0);
}

/// The movement a test set, given once.
pub(crate) unsafe fn hos_pointer_motion(dx: &mut c_double, dy: &mut c_double) -> c_int {
    with(|h| {
        let m = h.pad.pointer.as_mut().map(core::mem::take);
        (*dx, *dy) = m.unwrap_or_default();
        c_int::from(m.is_some())
    })
}

pub(crate) unsafe fn hos_rumble_mod(strength: c_double, ms: c_int) {
    with(|h| h.pad.rumbles.push((strength, ms)));
}

pub(crate) unsafe fn hos_pad_motion(accel: *mut f32, gyro: *mut f32) -> c_int {
    let Some(m) = with(|h| h.pad.motion) else { return 0 };
    // SAFETY: the wrapper's two arrays of three floats.
    unsafe {
        put(accel, &m.accel);
        put(gyro, &m.gyro);
    }
    1
}

/// Not known.
pub(crate) unsafe fn hos_sdl_gyro_status() -> c_int {
    -1
}

pub(crate) unsafe fn hos_pad_device() -> c_int {
    let (device, read) = with(|h| (h.pad.device, h.pad.device_read));
    read.map_or(device, |read| read())
}

// ---- input recordings ----

pub(crate) unsafe fn hos_input_movie_active() -> c_int {
    with(|h| c_int::from(h.movie.active))
}

pub(crate) unsafe fn hos_input_movie_playing() -> c_int {
    with(|h| c_int::from(h.movie.playing))
}

/// The live action, never dropped.
pub(crate) unsafe fn hos_input_movie_action(live: c_int, _dropped: &mut c_int) -> c_int {
    live
}

pub(crate) unsafe fn hos_input_movie_clock() -> c_double {
    with(|h| h.movie.clock.unwrap_or(-1.0))
}

pub(crate) unsafe fn hos_input_movie_menu(kind: c_int, screen: u64, button: u64, key: *const c_char) {
    use crate::movie::MenuChoice;
    let choice = if kind == 1 { MenuChoice::Focus(button) } else { MenuChoice::ItemKey(text(key)) };
    with(|h| h.movie_menus.push((screen, choice)));
}

/// The next of the test's choices for this screen (an Items page's on any pause screen).
pub(crate) unsafe fn hos_input_movie_menu_take(screen: u64, pause: c_int, out: &mut MovieMenu) -> c_int {
    use crate::movie::MenuChoice;
    let taken = with(|h| {
        let i = h.movie.menus.iter().position(|(s, choice)| match choice {
            MenuChoice::ItemKey(key) if key.starts_with("tab:") => pause != 0,
            _ => *s == screen,
        })?;
        Some(h.movie.menus.remove(i).1)
    });
    match taken {
        Some(MenuChoice::Focus(button)) => (out.kind, out.button) = (1, button),
        Some(MenuChoice::ItemKey(key)) => {
            out.kind = 2;
            for (k, b) in out.key.iter_mut().zip(key.bytes().take(63)) {
                *k = b as c_char;
            }
        }
        None => return 0,
    }
    1
}

/// Nothing recorded or played.
pub(crate) unsafe fn hos_input_movie_cam_begin(_: *mut crate::ffi::MovieCam, _: *mut u32, _: *mut u32) -> c_int {
    -1
}

// ---- the mouse ----

pub(crate) unsafe fn hos_mouse_sensitivity() -> c_double {
    1.0
}

pub(crate) unsafe fn hos_mouse_cam_aim_scale() -> c_double {
    1.0
}

pub(crate) unsafe fn hos_mouse_item_wheel(notches: c_int) {
    super::tap(&format!("item-wheel:{notches}"));
}

pub(crate) unsafe fn hos_mouse_wheel_take() -> c_int {
    with(|h| core::mem::take(&mut h.mouse.wheel))
}

pub(crate) unsafe fn hos_mouse_left_held() -> c_int {
    with(|h| c_int::from(h.mouse.left_held))
}

/// The pointer a test set: 2 while hidden.
pub(crate) unsafe fn hos_mouse_game_pointer(
    x: &mut c_int,
    y: &mut c_int,
    w: &mut c_int,
    h: &mut c_int,
    pressed: &mut u32,
    wheel: &mut c_int,
) -> c_int {
    let Some(p) = with(|f| f.mouse.pointer) else { return 0 };
    (*x, *y, *w, *h, *pressed, *wheel) = (p.x, p.y, p.width, p.height, p.pressed, p.wheel);
    if p.hidden { 2 } else { 1 }
}

// ---- devices ----

pub(crate) unsafe fn hos_audio_output_count() -> c_int {
    crate::devices::fake::with(|f| c_int::try_from(f.outputs.len()).unwrap_or(c_int::MAX))
}

pub(crate) unsafe fn hos_audio_output_info(
    index: c_int,
    id: *mut c_char,
    id_capacity: c_int,
    name: *mut c_char,
    name_capacity: c_int,
) -> c_int {
    let Some(o) = crate::devices::fake::with(|f| usize::try_from(index).ok().and_then(|i| f.outputs.get(i).cloned()))
    else {
        return 0;
    };
    // SAFETY: the wrapper's two buffers of their capacities.
    unsafe {
        put_text(id, id_capacity as usize, &o.id);
        put_text(name, name_capacity as usize, &o.name)
    }
}

/// What a test reads back of what was asked of the devices.
fn asked(what: String) {
    crate::devices::fake::with(|f| f.asked.push(what));
}

pub(crate) unsafe fn hos_audio_output_select(id: *const c_char) {
    asked(format!("output {}", text(id)));
}

pub(crate) unsafe fn hos_mic_count() -> c_int {
    crate::devices::fake::with(|f| c_int::try_from(f.mics.len()).unwrap_or(c_int::MAX))
}

pub(crate) unsafe fn hos_mic_name(index: c_int) -> *const c_char {
    said(crate::devices::fake::with(|f| usize::try_from(index).ok().and_then(|i| f.mics.get(i).cloned())))
}

pub(crate) unsafe fn hos_mic_select(mode: c_int, name: *const c_char, index: c_int) {
    asked(format!("mic {mode} {} {index}", text(name)));
}

/// The test's state while on, its levels either way.
pub(crate) unsafe fn hos_mic_test(enabled: c_int, _gain: c_int, levels: *mut c_int) -> c_int {
    let (state, l) = crate::devices::fake::with(|f| (if enabled != 0 { f.mic_state } else { 0 }, f.mic_levels));
    // SAFETY: the wrapper's two levels.
    unsafe { put(levels, &l) };
    state
}

pub(crate) unsafe fn hos_monitor_count() -> c_int {
    crate::devices::fake::with(|f| c_int::try_from(f.monitors.len()).unwrap_or(c_int::MAX))
}

pub(crate) unsafe fn hos_monitor_get(
    index: c_int,
    id: *mut c_char,
    id_capacity: c_int,
    name: *mut c_char,
    name_capacity: c_int,
    flags: &mut c_int,
) -> c_int {
    let Some(m) = crate::devices::fake::with(|f| usize::try_from(index).ok().and_then(|i| f.monitors.get(i).cloned()))
    else {
        return 0;
    };
    *flags = m.flags;
    // SAFETY: the wrapper's two buffers of their capacities.
    unsafe {
        put_text(id, id_capacity as usize, &m.id);
        put_text(name, name_capacity as usize, &m.name)
    }
}

/// A screen's size as the host writes it: 1, or 0 for none.
fn screen(size: Option<crate::devices::ScreenSize>, width: &mut c_int, height: &mut c_int) -> c_int {
    let Some((w, h)) = size else { return 0 };
    (*width, *height) = (w as c_int, h as c_int);
    1
}

pub(crate) unsafe fn hos_monitor_screen_size(width: &mut c_int, height: &mut c_int) -> c_int {
    screen(crate::devices::fake::with(|f| f.screens.1), width, height)
}

pub(crate) unsafe fn hos_screen_primary(width: &mut c_int, height: &mut c_int) -> c_int {
    screen(crate::devices::fake::with(|f| f.screens.2), width, height)
}

/// The modes a test gave; each read of them (from the first) counted.
pub(crate) unsafe fn hos_screen_mode(index: c_int, width: &mut c_int, height: &mut c_int) -> c_int {
    let mode = crate::devices::fake::with(|f| {
        f.mode_reads += usize::from(index == 0);
        usize::try_from(index).ok().and_then(|i| f.screens.0.get(i).copied())
    });
    screen(mode, width, height)
}

pub(crate) unsafe fn hos_monitor_select(id: *const c_char) {
    asked(format!("monitor {}", text(id)));
}

pub(crate) unsafe fn hos_nfc_count() -> c_int {
    crate::devices::fake::with(|f| c_int::try_from(f.nfc_tags.len()).unwrap_or(c_int::MAX))
}

pub(crate) unsafe fn hos_nfc_name(index: c_int) -> *const c_char {
    said(crate::devices::fake::with(|f| usize::try_from(index).ok().and_then(|i| f.nfc_tags.get(i).cloned())))
}

pub(crate) unsafe fn hos_nfc_tap(index: c_int) -> c_int {
    asked(format!("tap {index}"));
    0
}

pub(crate) unsafe fn hos_nfc_scan(start: c_int) -> c_int {
    if start != 0 {
        asked("scan".to_owned());
    }
    crate::devices::fake::with(|f| f.nfc_scan)
}

pub(crate) unsafe fn hos_nfc_scan_name() -> *const c_char {
    said(Some(crate::devices::fake::with(|f| f.nfc_scan_name.clone())))
}

pub(crate) unsafe fn hos_sdl_rumble_test() {
    asked("rumble".to_owned());
}

pub(crate) unsafe fn hos_vibration_status() -> c_int {
    crate::devices::fake::with(|f| f.vibration)
}

pub(crate) unsafe fn hos_keyboard_counts(_vk: c_int) -> c_int {
    1
}

/// No controller's face known.
pub(crate) unsafe fn hos_prompts_face() -> c_int {
    -1
}

pub(crate) unsafe fn hos_window_menu_mouse(free: c_int, esc_opened: c_int) -> c_int {
    asked(format!("mouse {} {}", free != 0, esc_opened != 0));
    1
}

pub(crate) unsafe fn hos_window_focused() -> c_int {
    crate::devices::fake::with(|f| c_int::from(f.focused))
}

pub(crate) unsafe fn hos_window_restart() {
    asked("restart".to_owned());
}

pub(crate) unsafe fn hos_window_quit() {
    asked("quit".to_owned());
}

/// The game's own size table entry: no prompts' font of its own.
pub(crate) unsafe fn hos_prompts_font_entry(entry: u32) -> u32 {
    entry
}

// ---- the input recordings' files (`crate::movies::fake`'s) ----

/// `t` NUL-ended in `N` bytes, cut to fit.
fn c_bytes<const N: usize>(t: &str) -> [u8; N] {
    let mut b = [0u8; N];
    let n = t.len().min(N - 1);
    b[..n].copy_from_slice(&t.as_bytes()[..n]);
    b
}

/// What was asked of the recordings, for a test to read back.
fn movies_asked(what: String) {
    crate::movies::fake::with(|m| m.asked.push(what));
}

pub(crate) unsafe fn hos_input_movie_status(out: *mut crate::ffi::HosInputMovieStatus) {
    let s = crate::movies::fake::with(|m| m.status.clone());
    let last = s.last.unwrap_or_default();
    let raw = crate::ffi::HosInputMovieStatus {
        mode: s.mode,
        started: c_int::from(s.started),
        held: c_int::from(s.held),
        diverged: c_int::from(s.diverged),
        frame: s.frame,
        end: s.end,
        link_apart: 0,
        link_checked: 0,
        syncs: s.syncs,
        anchors: 0,
        anchors_wanted: 0,
        largest: s.largest,
        path: c_bytes(&s.path),
        why: c_bytes(&s.why),
        last_over: c_int::from(s.last.is_some()),
        last_clean: c_int::from(last.clean),
        last_diverged: c_int::from(last.diverged),
        last_frame: last.frame,
        last_end: last.end,
        last_syncs: last.syncs,
    };
    // SAFETY: the wrapper's whole record.
    unsafe { out.write(raw) };
}

pub(crate) unsafe fn hos_input_recording_at(i: c_int, out: *mut c_char, cap: usize) -> c_int {
    let Some(f) = crate::movies::fake::with(|m| usize::try_from(i).ok().and_then(|i| m.files.get(i).cloned())) else {
        return 0;
    };
    // SAFETY: the wrapper's buffer of cap bytes.
    unsafe { put_text(out, cap, &f) }
}

pub(crate) unsafe fn hos_input_record_start(_path: *const c_char, _route: c_int) -> c_int {
    movies_asked("record 1".to_owned());
    1
}

pub(crate) unsafe fn hos_input_record_stop() {
    movies_asked("record 0".to_owned());
}

pub(crate) unsafe fn hos_input_play_start(path: *const c_char, sync: c_int, _sync_max: f32) -> c_int {
    movies_asked(match host_str(path) {
        Some(p) => format!("play {p} {sync}"),
        None => format!("play last {sync}"),
    });
    crate::movies::fake::with(|m| m.play_answer)
}

pub(crate) unsafe fn hos_input_play_follow(path: *const c_char) -> c_int {
    movies_asked(format!("play follow {}", text(path)));
    crate::movies::fake::with(|m| m.play_answer)
}

pub(crate) unsafe fn hos_input_play_stop() {
    movies_asked("stop".to_owned());
}

/// The one size the preview takes, kept for a test to read back ([`crate::output_preview::fake::take`]).
pub(crate) unsafe fn nvn_output_preview_request(width: u32, height: u32) -> c_int {
    let taken = (width, height) == crate::output_preview::SIZE;
    if taken {
        crate::output_preview::fake::REQUESTS.with(|r| r.borrow_mut().push((width, height)));
    }
    c_int::from(taken)
}

// ---- the controls' bindings (`crate::bindings::fake`'s: the game's table, as a test sets it) ----

use crate::bindings::fake::with as binds;

pub(crate) unsafe fn game_binds_generation() -> u32 {
    binds(|b| b.generation)
}

/// The bindings read at once: a gamepad slot no test bound is at its default, as the game's table starts.
pub(crate) unsafe fn game_binds_read(out: &mut GameBinds) {
    out.pad = core::array::from_fn(|c| [0, 1].map(|s| i8::try_from(crate::bindings::pad_slot(c, s)).unwrap_or(-1)));
}

/// A slot no test bound has none: -1 the gamepad's, 0 a key.
pub(crate) unsafe fn game_binding(set: c_int, button: c_int, slot: c_int) -> c_int {
    binds(|b| b.binds.get(&(set, button, slot)).copied()).unwrap_or(if set == 0 { -1 } else { 0 })
}

pub(crate) unsafe fn game_binding_is_default(button: c_int) -> c_int {
    c_int::from(!binds(|b| b.changed.contains(&button)))
}

pub(crate) unsafe fn game_binding_reset(button: c_int) {
    binds(|b| {
        b.binds.retain(|(_, k, _), _| *k != button);
        b.changed.remove(&button);
    });
}

pub(crate) unsafe fn game_bind(set: c_int, button: c_int, slot: c_int, code: c_int) {
    binds(|b| b.binds.insert((set, button, slot), code));
}

/// The other controls of the set that hold `code` (a bit each) in `*conflicts`; bound (1) unless that is only a
/// probe, or others hold it and `approved` does not name exactly them. The others lose it, or with a swap get the
/// slot's old one.
pub(crate) unsafe fn game_rebind_control(
    set: c_int,
    button: c_int,
    slot: c_int,
    code: c_int,
    approved: u64,
    conflicts: &mut u64,
) -> c_int {
    use crate::bindings::{REBIND_ONE_KEY, REBIND_PROBE, REBIND_SWAP};
    binds(|b| {
        let others = b.binds.iter().filter(|((s, k, _), v)| *s == set && *k != button && **v == code);
        *conflicts = others.fold(0u64, |m, ((_, k, _), _)| {
            u32::try_from(*k).ok().and_then(|k| 1u64.checked_shl(k)).map_or(m, |bit| m | bit)
        });
        let mine = approved & !(REBIND_ONE_KEY | REBIND_SWAP | REBIND_PROBE);
        if approved & REBIND_PROBE != 0 || (*conflicts != 0 && *conflicts != mine) {
            return 0;
        }
        let old = b.binds.get(&(set, button, slot)).copied();
        for v in b.binds.iter_mut().filter(|((s, k, _), v)| *s == set && *k != button && **v == code) {
            *v.1 = if approved & REBIND_SWAP != 0 { old.unwrap_or(-1) } else { -1 };
        }
        b.binds.insert((set, button, slot), code);
        b.changed.insert(button);
        1
    })
}

pub(crate) unsafe fn hos_sdl_pad_used_is_switch2_pro() -> c_int {
    binds(|b| c_int::from(b.switch2_pro))
}

// ---- the settings snapshot (`crate::settings_link::fake`'s: the last one handed over) ----

pub(crate) unsafe fn rx_settings_apply(
    now: &'static crate::settings_abi::LsSettings,
    _at_start: &'static crate::settings_abi::LsSettings,
) -> c_int {
    *crate::settings_link::fake::lock(&crate::settings_link::fake::APPLIED) = Some(now);
    1
}

pub(crate) unsafe fn game_settings() -> *const crate::settings_abi::LsSettings {
    crate::settings_link::fake::lock(&crate::settings_link::fake::APPLIED)
        .map_or(core::ptr::null(), core::ptr::from_ref)
}
