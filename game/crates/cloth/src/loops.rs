//! The loops answered whole or declined whole: the particle boxes, the cull, the Verlet step, bone deform.
//!
//! The hook is at the loop's entry (a jump site to the loop's way out): the answer (on: done, the lifted code goes on
//! at the way out), or in check mode the answer into a copy of the registers (and of what the loop writes), the lifted
//! loop for real, and the two compared at the way out (its `cloth.*End` site).

use game_sites::SiteCx;

use crate::check::{self, Copies, PENDING, Pending, SPAN};
use crate::declines;
use crate::ffi;
use crate::layout::TABLE_PTR;
use crate::mem::{host, mark, overlaps, span, writing};
use crate::regs::Regs;
use crate::stats::{self, Pass, S};
use crate::{Answer, FPSR_IN, Mode, decline, gate_open};

type CountAnswer = fn(&mut Regs, Option<&mut Copies>, &mut u64) -> Answer;

/// The hook of a loop answered whole: `count` the particles (records) of the call.
fn count_hook(cx: &mut SiteCx<'_, '_>, k: Pass, answer: CountAnswer) -> i32 {
    let mode = crate::mode_at_call();
    if mode == Mode::Off {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    let dx = declines::on();
    stats::count(k, S::Calls, 1);
    let mut n = 0;
    if mode == Mode::Check {
        // (a pending answer left by a loop that did not reach its way out: dropped)
        PENDING.set(None);
        let mut want = r;
        let mut cp = Copies::default();
        let h = answer(&mut want, Some(&mut cp), &mut n);
        if dx && h != Answer::Refused {
            declines::call(k, n, if h == Answer::Done { n } else { 0 }, h != Answer::Done);
        }
        if h == Answer::Done {
            stats::count(k, S::All, 1);
            stats::count(k, S::RecNative, n);
            // (the lifted loop runs; its way out compares)
            PENDING.set(Some(Pending { k, records: n, cp, want }));
            return 0;
        }
        if h == Answer::Declined {
            stats::count(k, S::RecLifted, n);
        }
        check::other(k, h);
        stats::call_done();
        return 0;
    }
    let h = answer(&mut r, None, &mut n);
    if dx {
        declines::call(k, n, if h == Answer::Done { n } else { 0 }, h != Answer::Done);
    }
    let done = h == Answer::Done;
    if done {
        crate::put(c, &r);
        stats::count(k, S::All, 1);
        stats::count(k, S::RecNative, n);
    } else {
        stats::count(k, S::Declined, 1);
        stats::count(k, S::RecLifted, n);
    }
    stats::call_done();
    i32::from(done)
}

/// A loop's way out (check mode): the pending answer of pass `k`, what it hands back (`xs`, `vs`) and the memory it
/// wrote, against the lifted loop's.
pub(crate) fn exit_kept(cx: &mut SiteCx<'_, '_>, k: Pass, xs: u32, vs: u32) -> i32 {
    check::exit(k, &crate::regs(crate::ctx(cx)), xs, vs);
    0
}

// ---- f_81b38800's loop: hclSimClothInstance::updateAabbs ----

/// At `cloth.boxes` (the loop's set-up, after the timer scope's begin; x20 the instance): the whole loop
/// (`kernels/cloth_aabb.h`). It writes no memory. After it the routine reads the three boxes (the positions' box, the
/// marked box and the moving box, each a minimum and a maximum corner) and the particle data's pointer, which the
/// set-up loads and the site skips; nothing else the loop or its set-up leaves is read again. So those seven registers
/// are what the hook hands back: v1 / v0 the positions' box, v2 / v3 the marked box, v4 / v5 the moving box, x9 the
/// pointer. An empty count hands back the boxes at their start value.
const AABB_KEPT_X: u32 = 1 << 9;
const AABB_KEPT_V: u32 = 0x3f;

fn aabb_answer(r: &mut Regs, _cp: Option<&mut Copies>, count: &mut u64) -> Answer {
    *count = 0;
    let x20 = r.x[20];
    // (+0x18 data, +0x20 cur, +0x28 n, +0x30 prev)
    let (tp, o) = (span(TABLE_PTR, 8), span(x20.wrapping_add(0x18), 0x20));
    let (Some(tp), Some(o)) = (tp, o) else {
        return decline(if tp.is_none() {
            "memory: the constants' pointer"
        } else {
            "memory: the instance +0x18..+0x38"
        });
    };
    let Some(init) = span(tp.ld64(0).wrapping_add(0x250), 16) else { return decline("memory: the constants") };
    let (data, w10, s) = (o.ld64(0), o.ld32(0x10), init.ld128(0));
    if (w10 as i32) < 1 {
        // no particles: the minimum corners at the start value, the maximum ones at its negation
        let neg = s.map(|l| l ^ 0x8000_0000);
        for q in [1, 2, 4] {
            r.set_q(q, s);
        }
        for q in [0, 3, 5] {
            r.set_q(q, neg);
        }
        r.x[9] = data;
        return Answer::Done;
    }
    if !gate_open(r) {
        stats::count(Pass::Aabb, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let n = u64::from(w10);
    *count = n;
    // (+0x40 the inverse masses, +0xe8 the masks)
    let Some(pd) = span(data.wrapping_add(0x40), 0xb0) else {
        return decline("memory: the particle data +0x40..+0xf0");
    };
    let (cur, prev, im, mk) = (o.ld64(8), o.ld64(0x18), pd.ld64(0).wrapping_add(4), pd.ld64(0xa8));
    let (pos, prv, mask, inv) = (host(cur, 16 * n), host(prev, 16 * n), host(mk, 4 * n), host(im, 16 * (n - 1) + 4));
    let (Some(pos), Some(prv), Some(mask), Some(inv)) = (pos, prv, mask, inv) else {
        return decline(if pos.is_none() {
            "memory: positions"
        } else if prv.is_none() {
            "memory: previous positions"
        } else if mask.is_none() {
            "memory: masks"
        } else {
            "memory: inverse masses"
        });
    };
    let a = ffi::AabbArgs { pos, prev: prv, mask, inv_mass: inv, n: w10, start: s, fz: r.fz(), fpsr_in: FPSR_IN };
    let mut res = ffi::AabbResult::default();
    // SAFETY: every range resolved above. (Its float status is not put into FPSR: the gate's comment.)
    let _ = unsafe { ffi::cloth_aabb_81b38800(&a, &mut res) };
    r.set_q(0, res.pos_max);
    r.set_q(1, res.pos_min);
    r.set_q(2, res.marked_min);
    r.set_q(3, res.marked_max);
    r.set_q(4, res.moving_min);
    r.set_q(5, res.moving_max);
    r.x[9] = data;
    Answer::Done
}

/// `cloth.boxes` (a jump to the loop's way out: non-zero, the loop done).
pub(crate) fn on_boxes(cx: &mut SiteCx<'_, '_>) -> i32 {
    count_hook(cx, Pass::Aabb, aabb_answer)
}

/// `cloth.boxesEnd` (check mode only: the compare).
pub(crate) fn on_boxes_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::Aabb, AABB_KEPT_X, AABB_KEPT_V)
}

// ---- f_81b5a3c0's cull loop: the capsule collidable's particles inside its box ----

/// At `cloth.cull` (x19 the cloth instance, x20 its particle data, w22 the particles, w24 bit 0 the form, w21 != 0: no
/// box test, w23 the collidable's group bits, x0 the list, sp + 0x90 the box): the whole loop (`kernels/cloth_cull.h`),
/// the list written. After it the routine reads the count taken and the frame word at [x29-8], which the set-up loads
/// and the site skips; nothing else the loop or its set-up leaves is read again. So the hook hands back x28 the count
/// and x26 the frame word. Declined: the gate, memory, over 0xffff particles (the loop's index is kept as a u16), or a
/// list that would reach what the loop reads (positions, masses or masks, the box).
const CULL_KEPT_X: u32 = 1 << 26 | 1 << 28;

fn cull_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64) -> Answer {
    *count = 0;
    let w22 = r.w(22);
    let Some(fp) = span(r.x[29].wrapping_sub(8), 8) else { return decline("memory: [x29-8]") };
    // (read before the loop, as the game does: a list store may reach it)
    let frame = fp.ld64(0);
    if (w22 as i32) < 1 {
        // no particles: none taken
        r.x[26] = frame;
        r.x[28] = 0;
        return Answer::Done;
    }
    if w22 > 0xffff {
        return decline("count over 0xffff");
    }
    if !gate_open(r) {
        stats::count(Pass::Cull, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let (n, x0, sp) = (u64::from(w22), r.x[0], r.x[31]);
    *count = n;
    let form_a = r.x[24] & 1 != 0;
    let test = r.w(21) == 0;
    let pp = span(r.x[19].wrapping_add(0x20), 8);
    let dp = span(r.x[20].wrapping_add(if form_a { 0x40 } else { 0xe8 }), 8);
    let (Some(pp), Some(dp)) = (pp, dp) else {
        return decline(if pp.is_none() { "memory: the instance +0x20" } else { "memory: the particle data" });
    };
    let (pos, arr) = (pp.ld64(0), dp.ld64(0).wrapping_add(if form_a { 4 } else { 0 }));
    let arr_n = if form_a { 16 * (n - 1) + 4 } else { 4 * n };
    let positions = host(pos, 16 * n);
    let arr_p = host(arr, arr_n);
    let box_ = if test { host(sp.wrapping_add(0x90), 32) } else { None };
    let out = host(x0, 2 * n);
    let (Some(positions), Some(arr_p), Some(mut out)) = (positions, arr_p, out) else {
        return decline(if positions.is_none() {
            "memory: positions"
        } else if arr_p.is_none() {
            "memory: masses or masks"
        } else {
            "memory: the list"
        });
    };
    if test && box_.is_none() {
        return decline("memory: the box [sp+0x90]");
    }
    // (the loop reads the positions, the masses or masks and the box again for every particle: no list store may reach
    // them. What it reads once before the loop, it has read before any store)
    if overlaps(x0, 2 * n, pos, 16 * n)
        || overlaps(x0, 2 * n, arr, arr_n)
        || (test && overlaps(x0, 2 * n, sp.wrapping_add(0x90), 32))
    {
        return decline("overlap: the list reaches what the loop reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // (check mode: the kernel writes a copy of the list)
        if !cp.whole(false, x0, out, 2 * n, 0, "the list") {
            return Answer::Refused;
        }
        out = check::scratch();
    }
    if !checking {
        writing(x0, 2 * n);
    }
    let k = ffi::CullArgs {
        positions,
        masses: if form_a { arr_p } else { core::ptr::null() },
        masks: if form_a { core::ptr::null() } else { arr_p },
        box_: box_.map_or(core::ptr::null(), <*mut u8>::cast_const),
        list: out,
        n: w22,
        group: r.w(23),
        mass_form: i32::from(form_a),
        box_test: i32::from(test),
        fz: r.fz(),
    };
    let mut res = ffi::CullResult::default();
    // SAFETY: every range resolved above. (Its float status is not put into FPSR: the gate's comment.)
    unsafe { ffi::cloth_cull_81b5a3c0(&k, &mut res) };
    if res.count != 0 && !checking {
        mark(x0, 2 * u64::from(res.count));
    }
    r.x[26] = frame;
    r.x[28] = u64::from(res.count);
    Answer::Done
}

/// `cloth.cull` (a jump to the loop's way out: non-zero, the loop done).
pub(crate) fn on_cull(cx: &mut SiteCx<'_, '_>) -> i32 {
    count_hook(cx, Pass::Cull, cull_answer)
}

/// `cloth.cullEnd` (check mode only: the compare).
pub(crate) fn on_cull_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::Cull, CULL_KEPT_X, 0)
}

// ---- f_81c66a60's Verlet loop: hclSimulateOperator::_integrateTask ----

/// At `cloth.verlet` (x22 the cloth instance, [sp+8] its particle data, w25 the particle count for the groups of four,
/// w28 the routine's copy of it for the rest, x21 the forces, x23 the gravity vector, v22 lane 0 the squared time
/// step, v23 the damping): the whole loop (`kernels/cloth_verlet.h`), the positions and previous positions written.
/// Nothing the loop or its set-up leaves in a register is read after it, so the hook hands back no register. Declined:
/// the gate, memory, or written arrays that meet each other or what the loop reads.
fn verlet_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64) -> Answer {
    *count = 0;
    let (x22, sp) = (r.x[22], r.x[31]);
    let (pp, o) = (span(sp.wrapping_add(8), 8), span(x22.wrapping_add(0x20), 0x18));
    let (Some(pp), Some(o)) = (pp, o) else {
        return decline(if pp.is_none() { "memory: [sp+8]" } else { "memory: the instance +0x20..+0x38" });
    };
    let Some(pdp) = span(pp.ld64(0).wrapping_add(0x40), 8) else {
        return decline("memory: the particle data +0x40");
    };
    let (cur, prev, sab) = (o.ld64(0), o.ld64(0x10), pdp.ld64(0));
    let (acc, g) = (r.x[21], r.x[23]);
    let (w25, w28) = (r.w(25), r.w(28));
    // (no group below four particles)
    let groups = if (w25 as i32) >= 4 { w25 >> 2 } else { 0 };
    let singles = w28 & 3;
    let n = 4 * u64::from(groups) + u64::from(singles);
    *count = n;
    if n == 0 {
        // (no particles: nothing to do, nothing handed back)
        return Answer::Done;
    }
    if !gate_open(r) {
        stats::count(Pass::Verlet, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let sab_n = 16 * (n - 1) + 8;
    let (hc, hp) = (host(cur, 16 * n), host(prev, 16 * n));
    let (force, scale, gravity) = (host(acc, 16 * n), host(sab, sab_n), host(g, 16));
    let (Some(mut hc), Some(mut hp), Some(force), Some(scale), Some(gravity)) = (hc, hp, force, scale, gravity) else {
        return decline(if hc.is_none() {
            "memory: positions"
        } else if hp.is_none() {
            "memory: previous positions"
        } else if force.is_none() {
            "memory: forces"
        } else if scale.is_none() {
            "memory: the particle data's pairs"
        } else {
            "memory: [x23]"
        });
    };
    // (every load sees what the game's would whatever the order: the written arrays meet nothing the loop reads)
    if overlaps(cur, 16 * n, prev, 16 * n)
        || [(acc, 16 * n), (sab, sab_n), (g, 16)]
            .iter()
            .any(|&(a, an)| overlaps(cur, 16 * n, a, an) || overlaps(prev, 16 * n, a, an))
    {
        return decline("overlap: the positions meet each other or what the loop reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // (check mode: the kernel writes copies of both arrays)
        if 32 * n > SPAN
            || !cp.whole(false, cur, hc, 16 * n, 0, "the positions")
            || !cp.whole(true, prev, hp, 16 * n, 16 * n, "the previous positions")
        {
            return Answer::Refused;
        }
        hc = check::scratch();
        // SAFETY: inside the scratch (32 n <= SPAN).
        hp = unsafe { hc.add(16 * n as usize) };
    }
    // (the kernel's values of the last particles: not read after the loop)
    let mut last: ffi::VerletLast = [0; 73];
    let a = ffi::VerletArgs {
        pos: hc,
        prev: hp,
        force,
        scale,
        gravity,
        groups,
        singles,
        dt2: r.v[22][0] as u32,
        damping: [r.v[23][0] as u32, (r.v[23][0] >> 32) as u32, r.v[23][1] as u32, (r.v[23][1] >> 32) as u32],
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        last: &mut last,
    };
    // SAFETY: every range resolved above. (Its float status is not put into FPSR: the gate's comment.)
    let _ = unsafe { ffi::cloth_verlet_81c66a60(&a) };
    if !checking {
        mark(cur, 16 * n);
        mark(prev, 16 * n);
    }
    Answer::Done
}

/// `cloth.verlet` (a jump to the loop's way out: non-zero, the loop done).
pub(crate) fn on_verlet(cx: &mut SiteCx<'_, '_>) -> i32 {
    count_hook(cx, Pass::Verlet, verlet_answer)
}

/// `cloth.verletEnd` (check mode only: the compare).
pub(crate) fn on_verlet_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::Verlet, 0, 0)
}

// ---- f_81ce6500's bone loop: Mesh Bone Deform ----

/// At `cloth.bones` (after the timer scope's begin; x19, x20, x21 the operator's objects; `kernels/cloth_bones.h` has
/// the loop): the loop's set-up and every bone. [x19+0x38] zero is the routine's own way out (not the loop's):
/// declined. No bones ([x21+0x58] below 1): answered, nothing to do. Else every bone's 64 bytes are stored, in order.
/// Nothing is handed back: the rest of the routine reads none of the registers the loop leaves, and the values the last
/// bone leaves are read neither there nor by its callers (docs/dev/reference/native-cloth/README.md). Declined: the
/// gate, memory, stores that meet anything the loop reads (the pairs, the triangles they name, the positions those
/// name, the records) or what the hook read once (the operator's fields, the constants' pointer and its two constants).
fn bones_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64) -> Answer {
    *count = 0;
    let (x19, x20, x21) = (r.x[19], r.x[20], r.x[21]);
    let (f38, f58) = (span(x19.wrapping_add(0x38), 4), span(x21.wrapping_add(0x58), 4));
    let (Some(f38), Some(f58)) = (f38, f58) else { return decline("memory: [x19+0x38] / [x21+0x58]") };
    let (v38, w8) = (f38.ld32(0), f58.ld32(0));
    if v38 == 0 {
        return decline("[x19+0x38] = 0: the routine's own way out");
    }
    if (w8 as i32) < 1 {
        // (the bone count at +0x58 below 1: no bones)
        return Answer::Done;
    }
    let n = u64::from(w8);
    *count = n;
    if !gate_open(r) {
        stats::count(Pass::Bones, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let f19 = span(x19.wrapping_add(0x18), 0x20);
    let f21 = span(x21.wrapping_add(0x50), 0x18);
    let f20 = span(x20.wrapping_add(0x18), 8);
    let tp = span(TABLE_PTR, 8);
    let (Some(f19), Some(f21), Some(f20), Some(tp)) = (f19, f21, f20, tp) else {
        return decline(if tp.is_none() { "memory: the constants" } else { "memory: the operator's fields" });
    };
    let tab = tp.ld64(0);
    let (q0, q2) = (span(tab.wrapping_add(0x160), 16), span(tab.wrapping_add(0x60), 16));
    let (Some(q0), Some(q2)) = (q0, q2) else { return decline("memory: the constants") };
    let (pbase, tbase, pairs_at, rec_at, obase) =
        (f19.ld64(0), f19.ld64(0x18), f21.ld64(0), f21.ld64(0x10), f20.ld64(0));
    let (pairs, rec) = (span(pairs_at, 4 * n), host(rec_at, 64 * n));
    let (Some(pairs), Some(rec)) = (pairs, rec) else {
        return decline(if pairs.is_none() { "memory: the pairs" } else { "memory: the records" });
    };
    let (mut olo, mut ohi, mut tlo, mut thi, mut plo, mut phi) = (0xffff, 0, 0xffff, 0, 0xffff, 0);
    for (o, t) in pairs.u16s(0, n as usize, 4).zip(pairs.u16s(2, n as usize, 4)) {
        (olo, ohi, tlo, thi) = (olo.min(o), ohi.max(o), tlo.min(t), thi.max(t));
    }
    let (tg, tn) = (tbase.wrapping_add(u64::from(tlo)), u64::from(thi - tlo) + 6);
    let Some(tri) = span(tg, tn) else { return decline("memory: the triangles") };
    // (the triangles resolved for every offset the pairs name: each triangle's three u16)
    for p in tri.u16_runs(pairs.u16s(2, n as usize, 4), tlo, thi, 3) {
        (plo, phi) = (plo.min(p), phi.max(p));
    }
    let (pg, pn) = (pbase.wrapping_add(16 * u64::from(plo)), 16 * u64::from(phi - plo + 1));
    let (og, on) = (obase.wrapping_add(u64::from(olo)), u64::from(ohi - olo) + 64);
    let (pos, out) = (host(pg, pn), host(og, on));
    let (Some(pos), Some(mut out)) = (pos, out) else {
        return decline(if pos.is_none() { "memory: the positions" } else { "memory: the output" });
    };
    // (every load sees what the Arm's would, and the stores land as the Arm's in their order: no store meets a read)
    let reads = [
        (pairs_at, 4 * n),
        (tg, tn),
        (pg, pn),
        (rec_at, 64 * n),
        (x19.wrapping_add(0x18), 0x24),
        (x21.wrapping_add(0x50), 0x18),
        (x20.wrapping_add(0x18), 8),
        (TABLE_PTR, 8),
        (tab.wrapping_add(0x160), 16),
        (tab.wrapping_add(0x60), 16),
    ];
    if reads.iter().any(|&(a, an)| overlaps(og, on, a, an)) {
        return decline("overlap: the bones' stores reach what the loop reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // (check mode: the kernel writes a copy of the output)
        if !cp.whole(false, og, out, on, 0, "the bones' matrices") {
            return Answer::Refused;
        }
        out = check::scratch();
    }
    if !checking {
        writing(og, on);
    }
    // (the kernel's; not handed back)
    let mut last: ffi::BonesLast = [0; 39];
    let (cw, t) = (q0.ld128(0), q2.ld32(0));
    let k = ffi::BonesArgs {
        positions: pos,
        pos_first: plo,
        triangles: tri.ptr(),
        tri_first: tlo,
        pairs: pairs.ptr(),
        records: rec,
        out,
        out_first: olo,
        count: w8,
        centre_weight: cw,
        t,
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        last: &mut last,
    };
    // SAFETY: every range resolved above. (Its flags: none are put into FPSR.)
    let _ = unsafe { ffi::cloth_bones_81ce6500(&k) };
    if !checking {
        mark(og, on);
    }
    Answer::Done
}

/// `cloth.bones` (a jump to the loop's way out: non-zero, the loop done).
pub(crate) fn on_bones(cx: &mut SiteCx<'_, '_>) -> i32 {
    count_hook(cx, Pass::Bones, bones_answer)
}

/// `cloth.bonesEnd` (check mode only: the compare).
pub(crate) fn on_bones_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::Bones, 0, 0)
}
