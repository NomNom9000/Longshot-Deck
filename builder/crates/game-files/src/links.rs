//! A mod's code module may call a routine with BL that never comes back to the call: the routine jumps back into its
//! caller's own code, often the caller's way out, which loads X30 from the stack and returns once (Weather and Time
//! 2.2.0's hook does, #4359). On the console that BL is a B that also sets X30, and nothing reads that X30. The lift
//! makes every BL a call that comes back to the next instruction, so the caller would go on from there: through its way
//! out a second time, its frame popped twice, and the function above it left with SP too high.
//!
//! So such a BL in a mod's module is written as the B it is ([`unlink`]), before the image is built, and its target
//! is kept as an entry of discovery ([`Nso::entries`]): the B is then a tail call of the routine, whose way out returns
//! where the caller's would. The proof is kept narrow:
//! - Only code the module's own entries reach is looked at (its code start, unwind starts, function symbols, DT_INIT
//!   and DT_FINI, relocated addresses, and the code addresses code reached takes with ADR or ADRP+ADD), following its
//!   branches, and going on after a BL only where that BL stays one: a word only a branch-shaped literal's own bits
//!   point at is not code, and neither is a word only a rewritten BL's next address would lead to.
//! - The walk reaches the BL after a store of X30 since its root: a function that calls and returns saves its return
//!   address first (the hook does, `stp x29, x30, [sp, #-N]!`), where a lone literal whose address code takes, a
//!   root too, has none before it. (A pool of such literals whose earlier words read as a store of X30 would still
//!   pass: only hand-written assembly keeps data in `.text`.)
//! - Every path from the target writes X30 before anything reads it, and writes it only by loading it from memory
//!   through a register (a way out's `ldp x29, x30, [sp]`) or by a call (BL, BLR): any other write of X30 (ADR, a
//!   move, arithmetic, a literal load) could make it the call's own return address again, and counts as reading it.
//!   A path reads it too when it leaves the module's `.text`, jumps or returns through a register, traps, runs into a
//!   word that is no instruction, names X30 (or a register field holding 30) in any other way, or is too long to
//!   follow (a barrier, an SVC or a hint other than a pointer-authentication one does nothing to X30).
//! - The address after the BL is taken nowhere in the module (ADR, ADRP, ADRP+ADD, a RELATIVE relocation, or an
//!   ABS64, GLOB_DAT or JUMP_SLOT one of a symbol the module defines), so no load can bring it back either.
//!
//! The game's own modules are untouched.

use crate::le::le32;
use crate::nso::{DT_FINI, DT_INIT, Nso, RelocKind};
use a64::{Addr, BranchAuth, BranchRegOp, Flow, Insn, LsKind, PairKind, Reg};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// The most instructions one proof follows; a longer walk counts as reading X30.
const WALK_LIMIT: usize = 4096;

/// What an instruction does with X30.
#[derive(PartialEq, Eq)]
enum Link {
    /// It may read it, or make it an address the code took.
    Reads,
    /// It loads it from memory through a register, or a call sets it, and reads nothing of it.
    Writes,
    /// Neither.
    Neither,
}

/// Writes each BL in `nso`'s `.text` code whose return address nothing reads as a B, adds its target to
/// `nso.entries`, and returns the BLs' offsets.
pub fn unlink(nso: &mut Nso) -> Vec<u64> {
    let text = nso.segments[0].offset..nso.segments[0].offset + nso.segments[0].size;
    let (taken, pages) = taken(nso, &text);
    let mut roots: Vec<u64> = vec![text.start];
    roots.extend(&nso.eh_funcs);
    roots.extend(nso.symbols.iter().filter(|s| s.defined && s.kind == 2).map(|s| s.value));
    roots.extend([DT_INIT, DT_FINI].iter().filter_map(|t| nso.dynamic.get(t)).flatten());
    roots.extend(relocated(nso).map(|r| r.1));
    // (each with whether the walk to it stored X30 since its root: a function that calls and later returns saves its
    // return address first, as the hook whose way out the helper runs does)
    let mut todo: Vec<(u64, bool)> = roots.into_iter().map(|r| (r, false)).collect();
    let mut made = Vec::new();
    // (each target's proof once: a helper called from many places is walked once)
    let mut proved = HashMap::new();
    let mut reached = HashSet::new();
    while let Some((pc, saved)) = todo.pop() {
        if !text.contains(&pc) || pc % 4 != 0 || !reached.insert((pc, saved)) {
            continue;
        }
        let Some(insn) = a64::decode(le32(&nso.image, pc as usize)) else { continue };
        // (a code address this code takes is code too, a function of its own)
        todo.extend(adr_refs(nso, &text, pc, &insn).into_iter().filter(|&(_, page)| !page).map(|(v, _)| (v, false)));
        let on = saved || saves_link(&insn);
        match insn.flow() {
            Flow::Next | Flow::Svc | Flow::CallReg => todo.push((pc + 4, on)),
            Flow::Jump { offset } => todo.push((pc.wrapping_add_signed(offset), on)),
            Flow::CondJump { offset } => todo.extend([(pc + 4, on), (pc.wrapping_add_signed(offset), on)]),
            Flow::Call { offset } => {
                let target = pc.wrapping_add_signed(offset);
                let reads = *proved.entry(target).or_insert_with(|| reads_link(nso, &text, target));
                todo.push((target, false));
                if reads || taken.contains(&(pc + 4)) || pages.contains(&(pc + 4)) {
                    todo.push((pc + 4, on));
                } else if on {
                    made.push((pc, target));
                }
                // (else no store of X30 came before it, as for a BL-shaped literal whose address code takes: it stays
                // a BL, and what follows it is not walked, which can only leave more BLs as they are)
            }
            Flow::JumpReg | Flow::Return | Flow::Trap => {}
        }
    }
    made.sort_unstable();
    for &(pc, target) in &made {
        let at = pc as usize;
        let b = le32(&nso.image, at) & 0x7fff_ffff;
        nso.image[at..at + 4].copy_from_slice(&b.to_le_bytes());
        if !nso.entries.contains(&target) {
            nso.entries.push(target);
        }
    }
    made.into_iter().map(|(pc, _)| pc).collect()
}

/// Whether `insn` stores X30 (STR, STUR, STP ...): a function saving its return address.
fn saves_link(insn: &Insn) -> bool {
    match insn {
        Insn::LoadStore { kind: LsKind::Store, rt, .. } => rt.0 == 30,
        Insn::Pair { kind: PairKind::Store, rt, rt2, .. } => rt.0 == 30 || rt2.0 == 30,
        _ => false,
    }
}

/// The addresses a relocation writes, each after the place it writes it to: RELATIVE's, and ABS64's, GLOB_DAT's or
/// JUMP_SLOT's of a symbol the module defines.
pub(crate) fn relocated(nso: &Nso) -> impl Iterator<Item = (u64, u64)> + '_ {
    nso.relocs.iter().filter_map(|r| match (r.kind, r.symbol.and_then(|i| nso.symbols.get(i))) {
        (RelocKind::Relative, _) => Some((r.offset, r.addend as u64)),
        (RelocKind::Abs64 | RelocKind::GlobDat | RelocKind::JumpSlot, Some(s)) if s.defined => {
            Some((r.offset, s.value.wrapping_add_signed(r.addend)))
        }
        _ => None,
    })
}

/// The addresses the ADR or ADRP `insn` at `pc` takes, each with whether it is ADRP's page alone: ADR's, ADRP's page,
/// and its sum with each ADD of the page's register the code reaches with it ([`a64::page_adds`]) or in the next four
/// instructions, whatever is between (code that breaks the calling convention may still have the page after a call).
pub(crate) fn adr_refs(nso: &Nso, text: &Range<u64>, pc: u64, insn: &Insn) -> Vec<(u64, bool)> {
    let (Some(v), Insn::Adr { page, rd, .. }) = (insn.adr_target(pc), insn) else { return Vec::new() };
    let mut refs = vec![(v, *page)];
    if *page {
        let word = |at: u64| (text.contains(&at) && at.is_multiple_of(4)).then(|| le32(&nso.image, at as usize));
        let near = (pc + 4..=pc + 16).step_by(4).filter_map(|at| match a64::decode(word(at)?)? {
            Insn::AddSubImm { sub: false, rn, imm12, shift12, .. } if rn == *rd => {
                Some(u64::from(imm12) << if shift12 { 12 } else { 0 })
            }
            _ => None,
        });
        refs.extend(a64::page_adds(pc, *rd, word).into_iter().chain(near).map(|add| (v.wrapping_add(add), false)));
    }
    refs
}

/// The addresses in `.text` the module takes anywhere in it (data too, which only keeps a BL): what its relocations
/// write and its ADR and ADRP+ADD take; then the pages ADRP takes, which may be one too.
fn taken(nso: &Nso, text: &Range<u64>) -> (HashSet<u64>, HashSet<u64>) {
    let mut at: HashSet<u64> = relocated(nso).map(|r| r.1).collect();
    let mut pages = HashSet::new();
    for pc in text.clone().step_by(4) {
        let Some(insn) = a64::decode(le32(&nso.image, pc as usize)) else { continue };
        for (v, page) in adr_refs(nso, text, pc, &insn) {
            if page { &mut pages } else { &mut at }.insert(v);
        }
    }
    at.retain(|v| text.contains(v));
    pages.retain(|v| text.contains(v));
    (at, pages)
}

/// Whether some path from `from` may read X30 before writing it.
fn reads_link(nso: &Nso, text: &Range<u64>, from: u64) -> bool {
    let mut todo = vec![from];
    let mut seen = HashSet::new();
    while let Some(pc) = todo.pop() {
        if !seen.insert(pc) {
            continue;
        }
        if seen.len() > WALK_LIMIT || !text.contains(&pc) || pc % 4 != 0 {
            return true;
        }
        let w = le32(&nso.image, pc as usize);
        let Some(insn) = a64::decode(w) else { return true };
        match link_use(w, &insn) {
            Link::Reads => return true,
            Link::Writes => continue,
            Link::Neither => {}
        }
        match insn.flow() {
            Flow::Next | Flow::Svc => todo.push(pc + 4),
            Flow::Jump { offset } => todo.push(pc.wrapping_add_signed(offset)),
            Flow::CondJump { offset } => todo.extend([pc + 4, pc.wrapping_add_signed(offset)]),
            // (a BL or BLR never gets here: `link_use` takes it as a write, or a read)
            Flow::Call { .. } | Flow::CallReg | Flow::JumpReg | Flow::Return | Flow::Trap => return true,
        }
    }
    false
}

/// What `insn` (the word `w`) does with X30. Branches, moves, immediates' arithmetic and logic, loads and stores are
/// read from the decoder's fields. Any other form is read from the word's register fields, where 30 in Rd / Rt, Rn,
/// Rt2 / Ra or Rm counts as reading X30 (an immediate in those bits too, which only keeps a BL): a write of X30 that
/// is no load and no call could make it the call's return address again.
fn link_use(w: u32, insn: &Insn) -> Link {
    let lr = |r: &Reg| r.0 == 30;
    let base = |a: &Addr| match a {
        Addr::Offset { rn, .. } | Addr::PreIndex { rn, .. } | Addr::PostIndex { rn, .. } => lr(rn),
        Addr::RegOffset { rn, rm, .. } => lr(rn) || lr(rm),
        Addr::Literal { .. } => false,
    };
    let write = |d: bool| if d { Link::Writes } else { Link::Neither };
    let read = |r: bool, or: Link| if r { Link::Reads } else { or };
    match insn {
        Insn::B { link: true, .. } => Link::Writes,
        // (XPACLRI, PACIASP, AUTIASP and the other hints that sign or check X30; the 1716 forms, which sign X17 with
        // X16 and leave X30 alone, are counted too: that only keeps a BL)
        Insn::Hint { imm: 7..=15 | 24..=31 } => Link::Reads,
        Insn::B { link: false, .. }
        | Insn::BCond { .. }
        | Insn::Hint { .. }
        | Insn::Barrier { .. }
        | Insn::Svc { .. } => Link::Neither,
        Insn::Cbz { rt, .. } | Insn::Tbz { rt, .. } => read(lr(rt), Link::Neither),
        // (BLRAA's modifier is read too)
        Insn::BranchReg { op: BranchRegOp::Blr, rn, auth } => {
            read(lr(rn) || matches!(auth, BranchAuth::Reg { rm, .. } if lr(rm)), Link::Writes)
        }
        Insn::BranchReg { rn, .. } => read(lr(rn), Link::Neither),
        // (their immediates fill the bits a register field would be in)
        Insn::MoveWide { rd, .. } | Insn::Adr { rd, .. } => read(lr(rd), Link::Neither),
        Insn::AddSubImm { rd, rn, .. } | Insn::LogicalImm { rd, rn, .. } => read(lr(rd) || lr(rn), Link::Neither),
        Insn::LoadStore { kind, rt, addr, .. } => match kind {
            _ if base(addr) => Link::Reads,
            // (a literal's value is the module's own: it may be an address the code took)
            LsKind::Load | LsKind::LoadSigned { .. } => {
                read(lr(rt) && matches!(addr, Addr::Literal { .. }), write(lr(rt)))
            }
            LsKind::Store => read(lr(rt), Link::Neither),
            LsKind::StoreFp | LsKind::LoadFp | LsKind::Prefetch => Link::Neither,
        },
        Insn::Pair { kind, rt, rt2, addr, .. } => match kind {
            _ if base(addr) => Link::Reads,
            PairKind::Load | PairKind::LoadSignedWord => write(lr(rt) || lr(rt2)),
            PairKind::Store => read(lr(rt) || lr(rt2), Link::Neither),
            PairKind::StoreFp | PairKind::LoadFp => Link::Neither,
        },
        _ => read([0, 5, 10, 16].iter().any(|lo| (w >> lo) & 31 == 30), Link::Neither),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nso::Segment;

    const BL_HELPER: u32 = 0x9400_0004; // at +0x8: bl +0x10 (the helper at +0x18)
    const NOP: u32 = 0xd503_201f;
    const STP: u32 = 0xa9bf_7bfd; // stp x29, x30, [sp, #-16]!
    const RET: u32 = 0xd65f_03c0;

    /// A module whose `.text` is `code` from offset 0: a hook at 0 (`stp x29, x30, [sp, #-16]!`, `mov x29, sp`,
    /// `bl` the helper at +0x18, `nop`, its way out at +0x10: `ldp x29, x30, [sp], #16`, `ret`), the helper's words at
    /// +0x18 and what follows.
    fn module(helper: &[u32]) -> Nso {
        let mut words = vec![STP, 0x9100_03fd, BL_HELPER, NOP, 0xa8c1_7bfd, RET];
        words.extend_from_slice(helper);
        words.resize(0x40, 0);
        let image: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let segment = |name, offset, size| Segment { name, offset, size };
        Nso {
            name: "mod0.subsdk9".into(),
            build_id: String::new(),
            bss_size: 0,
            segments: [segment(".text", 0, 0x100), segment(".rodata", 0x100, 0), segment(".data", 0x100, 0)],
            image,
            mod0: 0,
            bss: (0, 0),
            dynamic: Default::default(),
            symbols: vec![],
            relocs: vec![],
            eh_funcs: vec![],
            entries: vec![],
        }
    }

    fn unlinked(helper: &[u32]) -> (Vec<u64>, u32) {
        let mut m = module(helper);
        let made = unlink(&mut m);
        (made, le32(&m.image, 8))
    }

    #[test]
    fn a_helper_that_jumps_into_its_callers_way_out_is_jumped_to() {
        // (b -0x8: to the hook's way out)
        assert_eq!(unlinked(&[0x17ff_fffe]), (vec![8], 0x1400_0004));
        // (a hook that saves X30 alone: str x30, [sp, #-16]!; nop; the call; nop; ldr x30, [sp], #16; ret)
        let mut m = module(&[0x17ff_fffe]);
        for (at, w) in [(0, 0xf81f_0ffeu32), (4, NOP), (0x10, 0xf841_07fe)] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(unlink(&mut m), [8]);
        // (and one that saves nothing before the call keeps it: no function returns with X30 it never kept)
        let mut m = module(&[0x17ff_fffe]);
        m.image[..4].copy_from_slice(&NOP.to_le_bytes());
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
        // (the helper stays an entry: the B is a tail call of it, and a branch through a register still finds it)
        let mut m = module(&[0x17ff_fffe]);
        unlink(&mut m);
        assert_eq!(m.entries, [0x18]);
        // (past a branch on a register that is not X30, and a call that writes X30 itself: bl to the hook, which keeps
        // its own call)
        assert_eq!(unlinked(&[0xb400_0040, 0x97ff_fff9, 0x17ff_fffc]).0, [8]);
        // (a load of X30 alone ends the path: ldr x30, [sp], #16; ret)
        assert_eq!(unlinked(&[0xf841_07fe, RET]).0, [8]);
        // (immediates whose bits hold 30 where a register field would be: mov w8, #0xf3c0 (the fields at bits 10 and
        // 16); add x8, x8, #0x780 (the field at bit 16); and x8, x8, #0x7fffffff (bit 10's); ldr x9, [sp, #0xf0]
        // (bit 10's); b -0x18)
        assert_eq!(unlinked(&[0x529e_7808, 0x911e_0108, 0x9240_7908, 0xf940_7be9, 0x17ff_fffa]).0, [8]);
    }

    /// A module that makes `address` with an ADD six after its ADRP: `adrp x0, #0`, five nops, `add x1, x0, #address`,
    /// `ret`, then the hook at +0x20 (its call at +0x28, its way out at +0x30) and the helper at +0x38, which jumps back
    /// into that way out.
    fn far_address(address: u32) -> Nso {
        started([0x9000_0000, NOP, NOP, NOP, NOP, NOP, 0x9100_0001 | address << 10, RET])
    }

    /// [`far_address`]'s module with this code before the hook.
    fn started(start: [u32; 8]) -> Nso {
        let mut m = module(&[]);
        let hook = [STP, 0x9100_03fd, BL_HELPER, NOP, 0xa8c1_7bfd, RET, 0x17ff_fffe];
        let words = start.into_iter().chain(hook);
        let bytes: Vec<u8> = words.flat_map(u32::to_le_bytes).collect();
        m.image[..bytes.len()].copy_from_slice(&bytes);
        m
    }

    #[test]
    fn an_address_made_far_apart_counts_as_one_made_together() {
        // (the hook only that address reaches: its call is jumped to as any other hook's)
        assert_eq!(unlink(&mut far_address(0x20)), [0x28]);
        // (the address after the call taken: the call stays)
        let mut m = far_address(0x2c);
        m.eh_funcs = vec![0x20];
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
    }

    #[test]
    fn an_address_a_system_call_comes_between_is_none() {
        // (adrp x0, #0; svc #0x2c, which answers in x0; add x1, x0, #0x2c: no address of the code, so the hook's call goes)
        let mut m = started([0x9000_0000, NOP, 0xd400_0581, NOP, NOP, NOP, 0x9100_0001 | 0x2c << 10, RET]);
        m.eh_funcs = vec![0x20];
        assert_eq!(unlink(&mut m), [0x28]);
    }

    #[test]
    fn an_address_whose_page_a_call_should_have_lost_counts_too() {
        // (adrp x0, #0; blr x9; add x1, x0, #0x2c: the address after the hook's call, for code that knows x0 is kept)
        let mut m = started([0x9000_0000, 0xd63f_0120, 0x9100_0001 | 0x2c << 10, NOP, NOP, NOP, NOP, RET]);
        m.eh_funcs = vec![0x20];
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
    }

    #[test]
    fn a_helper_that_may_read_its_return_address_keeps_the_call() {
        for (helper, what) in [
            (&[RET][..], "ret"),
            (&[0xa9bf_7bfd, RET][..], "stp x29, x30 (its frame)"),
            (&[0xaa1e_03e0, 0x17ff_fffd][..], "mov x0, x30"),
            (&[0xd61f_0200][..], "br x16"),
            (&[0xd63f_03c0, 0x17ff_fffd][..], "blr x30"),
            (&[0xf2a0_003e, 0x17ff_fffd][..], "movk x30"),
            (&[0xd420_0000][..], "brk"),
            (&[0x1400_0100][..], "b out of .text"),
            (&[0x0000_0000][..], "udf"),
            (&[0xb400_003e, 0x17ff_fffd][..], "cbz x30"),
            (&[0xd503_233f, 0x17ff_fffd][..], "paciasp"),
            (&[0xf800_07fe, 0x17ff_fffd][..], "str x30, [sp], #0"),
            (&[0xf940_03c0, 0x17ff_fffd][..], "ldr x0, [x30]"),
            (&[0xdac1_003e, 0x17ff_fffd][..], "pacia x30, x1"),
            (&[0xdac1_43fe, 0x17ff_fffd][..], "xpaci x30"),
            (&[0xd73f_0a1e, 0x17ff_fffd][..], "blraa x16, x30"),
            (&[0x9b02_7820, 0x17ff_fffd][..], "madd x0, x1, x2, x30 (Ra)"),
            (&[0xc820_7841, 0x17ff_fffd][..], "stxp w0, x1, x30, [x2] (Rt2)"),
            (&[0xb340_001e, 0x17ff_fffd][..], "bfi x30, x0, #0, #1 (BFM keeps X30's other bits)"),
            // (a write that is no load from memory and no call may make X30 the call's return address again)
            (&[0x10ff_ffbe, RET][..], "adr x30, <after the call>; ret"),
            (&[0x1000_003e, RET][..], "adr x30, <the ret>; ret"),
            (&[0xaa00_03fe, RET][..], "mov x30, x0; ret"),
            (&[0xd280_019e, RET][..], "movz x30, #0xc; ret"),
            (&[0x9100_301e, RET][..], "add x30, x0, #0xc; ret"),
            (&[0x5800_005e, RET, 0x0000_000c][..], "ldr x30, <a literal>; ret"),
            // (only the branch taken reads it: cbz x0, +8; b out; ret)
            (&[0xb400_0040, 0x17ff_fffd, RET][..], "ret on cbz's taken side"),
            // (only the side that goes on reads it: cbz x0, +8; ret; b out)
            (&[0xb400_0040, RET, 0x17ff_fffc][..], "ret on cbz's other side"),
        ] {
            assert_eq!(unlinked(helper), (vec![], BL_HELPER), "{what}");
        }
    }

    #[test]
    fn a_call_whose_return_address_the_code_takes_keeps_the_call() {
        for (helper, what) in [
            (&[0x10ff_ffa0, 0x17ff_fffd][..], "adr x0, <after the call>; b out"),
            (&[0x9000_0000, 0x9100_3000, 0x17ff_fffc][..], "adrp x0, <its page>; add x0, x0, #0xc; b out"),
        ] {
            assert_eq!(unlinked(helper), (vec![], BL_HELPER), "{what}");
        }
        // (a call whose next address is a page's start, which ADRP alone takes: the hook moved to +0xff4 in a module
        // of two pages, its BL at +0xffc, the helper `adrp x0, <+0x1000>; b <the way out>` at +0x100c; with a NOP for
        // the ADRP the BL is jumped to)
        for (adrp, made) in [(0x9000_0000_u32, vec![]), (NOP, vec![0xffc])] {
            let mut m = module(&[]);
            m.segments[0].size = 0x2000;
            m.image = vec![0; 0x2000];
            m.image[..4].copy_from_slice(&0x1400_03fd_u32.to_le_bytes());
            let hook = [0xa9bf_7bfd, 0x9100_03fd, 0x9400_0004, NOP, 0xa8c1_7bfd, RET, adrp, 0x17ff_fffd];
            for (k, w) in hook.iter().enumerate() {
                m.image[0xff4 + 4 * k..0xff8 + 4 * k].copy_from_slice(&w.to_le_bytes());
            }
            assert_eq!(unlink(&mut m), made, "{adrp:#x}");
        }
        // (a relocation's value)
        let mut m = module(&[0x17ff_fffe]);
        m.relocs.push(crate::nso::Reloc { offset: 0xf8, kind: RelocKind::Relative, symbol: None, addend: 0xc });
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
        assert!(m.entries.is_empty());
        // (an ABS64 relocation of a symbol the module defines, at the hook, plus 0xc)
        let mut m = module(&[0x17ff_fffe]);
        m.symbols.push(crate::nso::Symbol { name: "hook".into(), kind: 1, bind: 1, defined: true, value: 0, size: 0 });
        m.relocs.push(crate::nso::Reloc { offset: 0xf8, kind: RelocKind::Abs64, symbol: Some(0), addend: 0xc });
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
        // (and a JUMP_SLOT one)
        m.relocs[0].kind = RelocKind::JumpSlot;
        assert_eq!(unlink(&mut m), Vec::<u64>::new());
    }

    #[test]
    fn a_bl_shaped_word_no_code_reaches_is_left() {
        // (bl to itself, right after a call that does not come back, and at +0x40 among the words after the helper's
        // B that no code runs into: words a branch-shaped literal's own bits point at; the words before +0x40 begin
        // with a store of X30 at +0x3c, `stp x29, x30, [sp, #-16]!`, so only the reach leaves them)
        let mut m = module(&[0x17ff_fffe]);
        let selfish = 0x9400_0000u32;
        for (at, w) in [(0xc, selfish), (0x3c, STP), (0x40, selfish)] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(unlink(&mut m), [8]);
        assert_eq!((le32(&m.image, 0xc), le32(&m.image, 0x40)), (selfish, selfish));
        // (nor after a word shaped like an ADR of it that no code reaches: adr x0, +4 at +0x40, bl to itself at +0x44)
        let mut m = module(&[0x17ff_fffe]);
        for (at, w) in [(0x3c, STP), (0x40, 0x1000_0020u32), (0x44, selfish)] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(unlink(&mut m), [8]);
        assert_eq!(le32(&m.image, 0x44), selfish);
    }

    #[test]
    fn a_bl_shaped_literal_reached_code_takes_the_address_of_is_left() {
        // (a function at +0x40, a symbol: `adr x0, <+0x4c>; ldr w0, [x0]; ret`, and at +0x4c its literal, shaped like
        // a BL to itself)
        let mut m = module(&[0x17ff_fffe]);
        let selfish = 0x9400_0000u32;
        for (at, w) in [(0x40, 0x1000_0060u32), (0x44, 0xb940_0000), (0x48, RET), (0x4c, selfish)] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        m.symbols.push(crate::nso::Symbol { name: "f".into(), kind: 2, bind: 1, defined: true, value: 0x40, size: 0 });
        assert_eq!(unlink(&mut m), [8]);
        assert_eq!(le32(&m.image, 0x4c), selfish);
        // (and from a function that saved X30 first: stp x29, x30, [sp, #-16]!; adr x0, <+0x54>; ldr w0, [x0];
        // ldp x29, x30, [sp], #16; ret, its literal at +0x54: the literal is a root of its own, with no store before it)
        let mut m = module(&[0x17ff_fffe]);
        for (at, w) in [
            (0x40, STP),
            (0x44, 0x1000_0080u32),
            (0x48, 0xb940_0000),
            (0x4c, 0xa8c1_7bfd),
            (0x50, RET),
            (0x54, selfish),
        ] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        m.symbols.push(crate::nso::Symbol { name: "f".into(), kind: 2, bind: 1, defined: true, value: 0x40, size: 0 });
        assert_eq!(unlink(&mut m), [8]);
        assert_eq!(le32(&m.image, 0x54), selfish);
    }

    #[test]
    fn a_bl_shaped_word_that_is_data_is_left() {
        // (at +0x40, after the hook's and the helper's last words: a literal no code runs into or branches to, shaped
        // like a BL to the helper, whose return address nothing reads; a store of X30 before it at +0x3c, as above)
        let mut m = module(&[0x17ff_fffe]);
        let data = 0x97ff_fff6u32;
        for (at, w) in [(0x3c, STP), (0x40, data)] {
            m.image[at..at + 4].copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(unlink(&mut m), [8]);
        assert_eq!(le32(&m.image, 0x40), data);
    }
}
