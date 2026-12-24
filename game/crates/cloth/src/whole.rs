//! The three whole functions, hooked at their entry (`entry` sites that can return): the bending pass, the
//! skinned-anchor pass, Prepare Matrices.
//!
//! A non-zero answer returns from the routine at once, the call done: natively, or the host ran the lifted routine
//! itself (check mode, and the rest of a bending call done in part). The lifted routine run from its hook reaches the
//! hook again, where the thread's `INSIDE` flag answers 0.

use core::cell::Cell;
use std::thread::LocalKey;

use game_sites::SiteCx;
use host_sys::ctx::Ctx;

use crate::check::{self, Copies, SPAN};
use crate::declines::{self, Region};
use crate::ffi;
use crate::layout::{ANCHOR_FN, BEND_FN, PM_FN, TABLE_PTR};
use crate::mem::{Records, Span, host, mark, overlaps, span, top_u16, u16_span, writing};
use crate::regs::Regs;
use crate::stats::{self, Pass, S};
use crate::{Answer, FPSR_IN, Mode, decline, gate_open};

thread_local! {
    static BEND_INSIDE: Cell<bool> = const { Cell::new(false) };
    static ANCHOR_INSIDE: Cell<bool> = const { Cell::new(false) };
    static PM_INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the build has the lifted routine at `at` (the hook stands aside when not).
fn lifted(at: u64) -> bool {
    host_sys::call::has(at)
}

/// The lifted routine at `at` run on the hook's context, its own hook answering 0 meanwhile.
fn run_lifted(inside: &'static LocalKey<Cell<bool>>, c: *mut Ctx, at: u64) {
    inside.set(true);
    // SAFETY: `c` is the running hook's own context, which the lifted code hands nothing else during the hook.
    let _ = unsafe { host_sys::call::run_on(c, at) };
    inside.set(false);
}

/// The records a call left to the lifted code were done natively (`n` records in all).
fn native(a: Answer, n: u64) -> u64 {
    match a {
        Answer::Done => n,
        Answer::Part(d) => d,
        _ => 0,
    }
}

// ---- f_81c7f880: the bending pass ----

/// The record fields that name particle slots.
const BEND_AT: [u64; 4] = [0x18, 0x1a, 0x1c, 0x1e];

/// The kernel's reasons for stopping (`ClothBendPass.why`), as the log names them.
const BEND_WHY: [&str; 5] = [
    "every record (no stop)",
    "an entry value outside what it takes",
    "a record value outside the exactness class",
    "a reciprocal square root step outside its proven range",
    "another reason",
];

/// `HOS_CLOTH_DECLINES`: the kernel stopped at record `b.done`: its reason counted, and the call captured from there.
fn bend_declined(r: &Regs, b: &ffi::BendPass, rec: Span, p: u64, tp: *const u8, t: *const u8, th: *const u8) {
    let why = (1..=4).contains(&b.why).then(|| BEND_WHY[b.why as usize]);
    let (n, d) = (u64::from(b.n), u64::from(b.done));
    let Some(key) = declines::record(Pass::Bend, why, n, d) else { return };
    let (x1, x2, x3) = (r.x[1], r.x[2], r.x[3]);
    let (lo, hi) = u16_span(rec, d, n, 32, &BEND_AT);
    let span = 16 * u64::from(hi - lo + 1);
    let lo16 = 16 * lo as usize;
    // SAFETY: the slots and the data were resolved for SPAN bytes, the records for n.
    let regions = unsafe {
        [
            Region { a: x1.wrapping_add(16 * u64::from(lo)), p: b.slots.add(lo16), n: span, role: 1 },
            Region { a: x2.wrapping_add(16 * u64::from(lo)), p: b.particles.add(lo16), n: span, role: 2 },
            Region { a: x3.wrapping_add(32 * d), p: b.records.add(32 * d as usize), n: 32 * (n - d), role: 3 },
            Region { a: r.x[4], p: th, n: 8, role: 5 },
            Region { a: r.x[5], p: b.scale, n: 4, role: 6 },
            Region { a: TABLE_PTR, p: tp, n: 8, role: 7 },
            Region { a: p.wrapping_add(0x50), p: t, n: 0x18, role: 8 },
        ]
    };
    let mut s = r.clone();
    s.x[0] = n - d;
    s.x[3] = x3.wrapping_add(32 * d);
    declines::capture(Pass::Bend, key, &s, n, d, [x3.wrapping_add(32 * d), n - d, 0, 0], &regions);
}

/// A leaf (`kernels/cloth_bend.h`): w0 = count, x1 = particle slots, x2 = particle data, x3 = records (32 bytes), x4 =
/// a threshold pair (read once), x5 = the scale (read every record); two pairs of the constants table (read once). What
/// a caller can see of it: the slots it writes and the float status (it returns nothing, and its caller reads none of
/// the scratch registers or flags it leaves), so the hook writes no register. Done: every record; part: the first
/// records, the lifted routine does the rest (nothing but memory is carried from one record to the next).
fn bend_answer(r: &Regs, cp: Option<&mut Copies>) -> Answer {
    let w0 = r.w(0);
    if (w0 as i32) < 1 {
        // (a count below 1: the routine returns at once, nothing read or written)
        return Answer::Done;
    }
    if !gate_open(r) {
        stats::count(Pass::Bend, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let (x1, x2, x3, x4, x5, n) = (r.x[1], r.x[2], r.x[3], r.x[4], r.x[5], u64::from(w0));
    let Some(tp) = span(TABLE_PTR, 8) else { return decline("memory: the constants' pointer") };
    let p = tp.ld64(0);
    let t = span(p.wrapping_add(0x50), 0x18);
    let th = span(x4, 8);
    let pos = host(x1, SPAN);
    let pd = host(x2, SPAN);
    let rec = span(x3, 32 * n);
    let kp = host(x5, 4);
    let (Some(t), Some(th), Some(mut pos), Some(pd), Some(rec), Some(kp)) = (t, th, pos, pd, rec, kp) else {
        return decline(if t.is_none() {
            "memory: the constants"
        } else if th.is_none() {
            "memory: [x4]"
        } else if pos.is_none() {
            "memory: particle slots (1 MB)"
        } else if pd.is_none() {
            "memory: particle data (1 MB)"
        } else if rec.is_none() {
            "memory: records"
        } else {
            "memory: [x5]"
        });
    };
    // (what the game reads once at entry must not be reachable by a slot store: the lifted rest would read it again)
    if overlaps(x1, SPAN, x4, 8) || overlaps(x1, SPAN, TABLE_PTR, 8) || overlaps(x1, SPAN, p.wrapping_add(0x50), 0x18) {
        return decline("overlap: the slots reach [x4] or the constants");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        let recs = Records { p: rec, n, size: 32, at: &BEND_AT };
        let top = u64::from(recs.top());
        let reads = [(rec.ptr().cast_const(), 32 * n), (pd.cast_const(), 16 * (top + 1)), (kp.cast_const(), 4)];
        // SAFETY: the slots were resolved for SPAN.
        if !unsafe { cp.slots(pos, &reads, &recs) } {
            return Answer::Refused;
        }
        pos = check::scratch();
    }
    let (alt, num, thr) = ([t.ld32(0), t.ld32(4)], [t.ld32(0x10), t.ld32(0x14)], [th.ld32(0), th.ld32(4)]);
    let mut b = ffi::BendPass {
        slots: pos,
        particles: pd,
        records: rec.ptr(),
        scale: kp,
        n: w0,
        threshold: thr,
        numerator: num,
        alt_stiffness: alt,
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        done: 0,
        fpsr: 0,
        slot_lo: 0,
        slot_hi: 0,
        why: 0,
    };
    // SAFETY: every range the kernel reads or writes was resolved above (its interface's).
    unsafe { ffi::cloth_bend_pass(&mut b) };
    let done = u64::from(b.done);
    if done < n && declines::on() {
        bend_declined(r, &b, rec, p, tp.ptr(), t.ptr(), th.ptr());
    }
    if done == 0 {
        return Answer::Declined;
    }
    if b.slot_lo <= b.slot_hi && !checking {
        mark(x1.wrapping_add(16 * u64::from(b.slot_lo)), 16 * u64::from(b.slot_hi - b.slot_lo + 1));
    }
    if done < n { Answer::Part(done) } else { Answer::Done }
}

/// `cloth.bend` (entry, can return), first in the routine.
pub(crate) fn on_bend(cx: &mut SiteCx<'_, '_>) -> i32 {
    if BEND_INSIDE.get() {
        return 0;
    }
    let mode = crate::mode_at_call();
    if mode == Mode::Off || !lifted(BEND_FN) {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    let n = u64::from(r.w(0));
    let rn = if (n as u32 as i32) > 0 { n } else { 0 };
    let dx = declines::on();
    stats::count(Pass::Bend, S::Calls, 1);
    if mode == Mode::Check {
        let mut cp = Copies::default();
        let want = r.clone();
        let h = bend_answer(&want, Some(&mut cp));
        if dx && h != Answer::Refused {
            declines::call(Pass::Bend, rn, native(h, rn), h != Answer::Done);
        }
        run_lifted(&BEND_INSIDE, c, BEND_FN);
        if h == Answer::Done {
            stats::count(Pass::Bend, S::All, 1);
            stats::count(Pass::Bend, S::RecNative, rn);
            check::compare(Pass::Bend, check::seen_diff(&want, &crate::regs(c), 0), &cp, n);
        } else {
            check::other(Pass::Bend, h);
        }
        stats::call_done();
        // (the lifted routine ran: its result stays)
        return 1;
    }
    let h = bend_answer(&r, None);
    if dx {
        declines::call(Pass::Bend, rn, native(h, rn), h != Answer::Done);
    }
    match h {
        Answer::Part(done) => {
            // the first `done` records were the host's: the lifted routine does the rest from there (w0 = the records
            // left, x3 at the first of them: the same routine state; it leaves the same registers), then x0 and x3 are
            // given back
            stats::count(Pass::Bend, S::Part, 1);
            stats::count(Pass::Bend, S::RecNative, done);
            stats::count(Pass::Bend, S::RecLifted, n - done);
            let (s0, s3) = (r.x[0], r.x[3]);
            r.x[0] = n - done;
            r.x[3] = s3.wrapping_add(32 * done);
            crate::put(c, &r);
            run_lifted(&BEND_INSIDE, c, BEND_FN);
            let mut after = crate::regs(c);
            after.x[0] = s0;
            after.x[3] = s3;
            crate::put(c, &after);
            stats::call_done();
            1
        }
        Answer::Done => {
            stats::count(Pass::Bend, S::All, 1);
            stats::count(Pass::Bend, S::RecNative, rn);
            stats::call_done();
            1
        }
        _ => {
            stats::count(Pass::Bend, S::Declined, 1);
            stats::count(Pass::Bend, S::RecLifted, rn);
            stats::call_done();
            0
        }
    }
}

// ---- f_81c7bd00: the skinned-anchor distance pass ----

/// The kernel's reasons for declining a call (`ClothAnchorResult.why`), as the log names them.
const ANCHOR_WHY: [&str; 7] = [
    "kernel: (done)",
    "kernel: a range not mapped",
    "kernel: a negative record count",
    "kernel: a value it cannot answer with the game's bits",
    "kernel: a store could reach what it read",
    "kernel: its own storage",
    "kernel: another reason",
];

/// The kernel's guest range resolver.
extern "C" fn anchor_range(a: u64, n: u64) -> *mut core::ffi::c_void {
    host(a, n).map_or(core::ptr::null_mut(), <*mut u8>::cast)
}

/// A leaf (`kernels/cloth_anchor.h`): x0 the anchor constraint, x1 the particle slots (the only memory it writes), x3
/// the skin, x4 the time factor, x5 the scale object or 0. The kernel reads everything else itself through the range
/// resolver and answers the whole call or declines it whole (writing nothing). What a caller can see of the routine:
/// the slots it writes and the float status, so on "done" the hook marks the slots written and returns.
fn anchor_answer(r: &Regs, res: &mut ffi::AnchorResult) -> Answer {
    if !gate_open(r) {
        stats::count(Pass::Anchor, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let k = ffi::AnchorCall {
        constraint: r.x[0],
        slots: r.x[1],
        skin: r.x[3],
        factor: r.x[4],
        scale: r.x[5],
        fz: r.fz(),
        fpsr: FPSR_IN,
        range: anchor_range,
    };
    *res = ffi::AnchorResult::default();
    // SAFETY: the kernel resolves every range it touches through anchor_range.
    if unsafe { ffi::cloth_anchor_81c7bd00(&k, res) } == 0 {
        let i = if (1..=6).contains(&res.why) { res.why as usize } else { 6 };
        return decline(ANCHOR_WHY[i]);
    }
    Answer::Done
}

/// Check mode: the kernel writes guest memory itself, so the slots the call may write (those its records name at
/// entry) are kept in the scratch first; after the kernel the two are swapped (the scratch holds the kernel's result,
/// guest memory the entry bytes again) and the lifted routine runs on the memory the game had. Refused: the object,
/// the records or the slots not mapped, the records among the slots (a store could change which slots a later record
/// names). A kernel that changed a slot while declining, or that stored outside the named slots' range, is a mismatch.
fn anchor_check(r: &Regs, cp: &mut Copies, res: &mut ffi::AnchorResult) -> Answer {
    if !gate_open(r) {
        stats::count(Pass::Anchor, S::Gate, 1);
        return decline("gate: FPCR");
    }
    // (the two record lists and their counts)
    let Some(o) = span(r.x[0].wrapping_add(0x28), 0x1c) else { return Answer::Refused };
    let (n16, n20) = (o.ld32(0x08) as i32, o.ld32(0x18) as i32);
    // (the short list unless it is empty)
    let ns = if n16 != 0 { n16 } else { n20 };
    let size: u64 = if n16 != 0 { 16 } else { 20 };
    let recs = o.ld64(if n16 != 0 { 0 } else { 0x10 });
    let n = if ns > 0 { ns as u64 } else { 0 };
    let (mut lo, mut hi) = (u32::MAX, 0);
    if n != 0 {
        let (Some(rec), Some(pos)) = (span(recs, size * n), host(r.x[1], SPAN)) else { return Answer::Refused };
        (lo, hi) = u16_span(rec, 0, n, size, &[0]);
        let reads = [(rec.ptr().cast_const(), size * n)];
        // SAFETY: the slots resolved for SPAN.
        if !unsafe { cp.slots(pos, &reads, &Records { p: rec, n, size, at: &[0] }) } {
            return Answer::Refused;
        }
    }
    let h = anchor_answer(r, res);
    let done = h == Answer::Done;
    let mut bad = false;
    if let (Some(p), Some(named)) = (&cp.first, &cp.slots) {
        // the swap, and what the kernel left against the entry bytes
        for slot in (0..p.n / 16).filter(|s| named[s / 8] & (1 << (s % 8)) != 0) {
            let mut t = [0u8; 16];
            // SAFETY: both hold the slot.
            unsafe {
                core::ptr::copy_nonoverlapping(p.real.add(16 * slot), t.as_mut_ptr(), 16);
                core::ptr::copy_nonoverlapping(p.buf.add(16 * slot), p.real.add(16 * slot), 16);
                bad |= !done && t[..] != *core::slice::from_raw_parts(p.buf.add(16 * slot), 16);
                core::ptr::copy_nonoverlapping(t.as_ptr(), p.buf.add(16 * slot), 16);
            }
        }
        // (the kernel's stores and the entry bytes put back)
        mark(r.x[1], p.n as u64);
    }
    if done && res.slot_lo <= res.slot_hi && (n == 0 || res.slot_lo < lo || res.slot_hi > hi) {
        bad = true;
    }
    if bad {
        stats::anchor_mismatch(if done {
            "stored outside the slots its records name"
        } else {
            "declined but changed a slot"
        });
    }
    h
}

/// `cloth.anchor` (entry, can return), first in the routine.
pub(crate) fn on_anchor(cx: &mut SiteCx<'_, '_>) -> i32 {
    if ANCHOR_INSIDE.get() {
        return 0;
    }
    let mode = crate::mode_at_call();
    if mode == Mode::Off || !lifted(ANCHOR_FN) {
        return 0;
    }
    let c = crate::ctx(cx);
    let r = crate::regs(c);
    let dx = declines::on();
    stats::count(Pass::Anchor, S::Calls, 1);
    let mut res = ffi::AnchorResult::default();
    if mode == Mode::Check {
        let mut cp = Copies::default();
        let h = anchor_check(&r, &mut cp, &mut res);
        let recs = if h == Answer::Done { u64::from(res.records) } else { 0 };
        if dx && h != Answer::Refused {
            declines::call(Pass::Anchor, recs, recs, h != Answer::Done);
        }
        run_lifted(&ANCHOR_INSIDE, c, ANCHOR_FN);
        if h == Answer::Done {
            stats::count(Pass::Anchor, S::All, 1);
            stats::count(Pass::Anchor, S::RecNative, recs);
            check::compare(Pass::Anchor, check::seen_diff(&r, &crate::regs(c), 0), &cp, recs);
        } else {
            check::other(Pass::Anchor, h);
        }
        stats::call_done();
        return 1;
    }
    // (a declined call's records are not counted: the hook does not read the constraint)
    let h = anchor_answer(&r, &mut res);
    let done = h == Answer::Done;
    let recs = if done { u64::from(res.records) } else { 0 };
    if dx {
        declines::call(Pass::Anchor, recs, recs, !done);
    }
    if done {
        if res.slot_lo <= res.slot_hi {
            mark(r.x[1].wrapping_add(16 * u64::from(res.slot_lo)), 16 * u64::from(res.slot_hi - res.slot_lo + 1));
        }
        stats::count(Pass::Anchor, S::All, 1);
        stats::count(Pass::Anchor, S::RecNative, recs);
    } else {
        stats::count(Pass::Anchor, S::Declined, 1);
    }
    stats::call_done();
    i32::from(done)
}

// ---- f_81cdff40: Prepare Matrices ----

/// The bytes below sp the routine uses as scratch.
const PM_STACK: u64 = 0xc30;
/// `left[k]`: where the callers read it.
const PM_LEFT_REG: [usize; ffi::MX_LEFT] = [3, 4, 5, 6, 7, 16, 17];
const PM_LEFT_MASK: u32 = 1 << 3 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 16 | 1 << 17;

/// A leaf (`kernels/cloth_matrices.h`): x0 M, x1 the bones, x2 the indices, x3 the entries, w4 the count (bits 4..19
/// groups of 16, bits 0..3 the rest), x5 the output. What a caller can see of it: the output it writes, the float
/// status, and the seven vectors it leaves for the caller (the kernel's `left`, put where the callers read them: v3-v7,
/// v16, v17, all 128 bits). Those seven are kept because at 20 of the routine's 60 call sites the caller's blend that
/// follows reads them when the next vertex has no influences; nothing else of the routine's exit state is read by a
/// caller. Declined: the gate, memory, an output that meets what the routine reads or the stack the routine uses below
/// sp, that stack meeting what it reads.
fn pm_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64) -> Answer {
    let w4 = r.w(4);
    let (blocks, rest) = ((w4 >> 4) & 0xffff, w4 & 0xf);
    let n = 16 * u64::from(blocks) + u64::from(rest);
    let (x0, x1, x2, x3, x5) = (r.x[0], r.x[1], r.x[2], r.x[3], r.x[5]);
    let (frame, frame_n) = (r.x[31].wrapping_sub(PM_STACK), PM_STACK);
    *count = n;
    if n == 0 {
        // no entry: the routine writes nothing a caller sees
        return Answer::Done;
    }
    if !gate_open(r) {
        stats::count(Pass::Pm, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let model = host(x0, 64);
    let index = span(x2, 2 * n);
    let input = host(x3, 64 * n);
    let out = host(x5, 64 * n);
    let (Some(model), Some(index), Some(input), Some(mut out)) = (model, index, input, out) else {
        return decline(if model.is_none() {
            "memory: M [x0]"
        } else if index.is_none() {
            "memory: the indices"
        } else if input.is_none() {
            "memory: the entries"
        } else {
            "memory: the output"
        });
    };
    let top = top_u16(index, n, 2, &[0]);
    let bn = 64 * (u64::from(top) + 1);
    let Some(bones) = host(x1, bn) else { return decline("memory: the bones") };
    // (no store may reach a later load: the output and the routine's stack meet nothing the routine reads, nor each other)
    let reads = [(x0, 64), (x1, bn), (x2, 2 * n), (x3, 64 * n)];
    if reads.iter().any(|&(a, an)| overlaps(x5, 64 * n, a, an) || overlaps(frame, frame_n, a, an))
        || overlaps(x5, 64 * n, frame, frame_n)
    {
        return decline("overlap: the output or the stack meets what the routine reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // (check mode: a copy of the output)
        if !cp.whole(false, x5, out, 64 * n, 0, "the output") {
            return Answer::Refused;
        }
        out = check::scratch();
    }
    if !checking {
        writing(x5, 64 * n);
    }
    let mut left = [0u8; 16 * ffi::MX_LEFT];
    let a = ffi::MatricesArgs {
        model,
        bones,
        index: index.ptr(),
        in_: input,
        out,
        count_word: w4,
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        left: left.as_mut_ptr(),
    };
    // SAFETY: every range resolved above. (The flags it reports are not FPSR's: the gate's comment.)
    let _ = unsafe { ffi::cloth_matrices_81cdff40(&a) };
    if !checking {
        mark(x5, 64 * n);
    }
    for (k, &reg) in PM_LEFT_REG.iter().enumerate() {
        let q = &left[16 * k..16 * k + 16];
        r.v[reg] = [
            u64::from_le_bytes(q[..8].try_into().expect("8 bytes")),
            u64::from_le_bytes(q[8..].try_into().expect("8 bytes")),
        ];
    }
    Answer::Done
}

/// `cloth.matrices` (entry, can return), first in the routine.
pub(crate) fn on_matrices(cx: &mut SiteCx<'_, '_>) -> i32 {
    if PM_INSIDE.get() {
        return 0;
    }
    let mode = crate::mode_at_call();
    if mode == Mode::Off || !lifted(PM_FN) {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    let dx = declines::on();
    stats::count(Pass::Pm, S::Calls, 1);
    let mut n = 0;
    if mode == Mode::Check {
        let mut cp = Copies::default();
        let mut want = r.clone();
        let h = pm_answer(&mut want, Some(&mut cp), &mut n);
        if dx && h != Answer::Refused {
            declines::call(Pass::Pm, n, native(h, n), h != Answer::Done);
        }
        run_lifted(&PM_INSIDE, c, PM_FN);
        if h == Answer::Done {
            stats::count(Pass::Pm, S::All, 1);
            stats::count(Pass::Pm, S::RecNative, n);
            check::compare(Pass::Pm, check::seen_diff(&want, &crate::regs(c), PM_LEFT_MASK), &cp, n);
        } else {
            if h == Answer::Declined {
                stats::count(Pass::Pm, S::RecLifted, n);
            }
            check::other(Pass::Pm, h);
        }
        stats::call_done();
        return 1;
    }
    let h = pm_answer(&mut r, None, &mut n);
    if dx {
        declines::call(Pass::Pm, n, native(h, n), h != Answer::Done);
    }
    let done = h == Answer::Done;
    if done {
        crate::put(c, &r);
        stats::count(Pass::Pm, S::All, 1);
        stats::count(Pass::Pm, S::RecNative, n);
    } else {
        stats::count(Pass::Pm, S::Declined, 1);
        stats::count(Pass::Pm, S::RecLifted, n);
    }
    stats::call_done();
    i32::from(done)
}
