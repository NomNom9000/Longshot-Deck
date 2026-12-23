//! What a module's code does with an address it makes from its own place (ADR, ADRP), where that shows whose the
//! address is. An address inside the module is its own; one below its start or past its end is another module's; and
//! the one just past it is both the module's own end (of its bss, of an array) and the first byte of the next module.
//!
//! The code is followed from the instruction that makes the address, with the address exact until something not known
//! is added to it. For an address that is not the module's own, each instruction that reads it is looked up in two
//! lists, and what is on neither is not clear ([`Way::Address`], [`Way::Unknown`]):
//!
//! - **It is another module's** ([`Way::Jump`], [`Way::Call`], [`Way::Data`]): a jump to it, since no code of the
//!   module's starts there; and an access of what lies outside the module. In the page after the module's end that is
//!   shown only where no conditional branch comes first and the module does not end exactly there: code for a list that
//!   is empty reads its first entry behind a test, and a list of no entries can lie at the very end. A load that only
//!   runs over the end is not clear either (it may drop what it read too much), nor is one into XZR.
//! - **It is fine**: an access of the module's own bytes, by any exact offset; a compare of the end; a test that comes
//!   out the same wherever the module is (for null, of the low 12 bits); a prefetch; and an address nothing reads again
//!   (it is overwritten, or the code traps). A return with the address in a register, and a call with it in one that a
//!   call may use, are fine where the code shows what it has that very address for (an access, a jump, a compare of the
//!   end, another address made from it): a stub may hand it over in any register.
//!
//! Of an address of the module's own nothing is said but where a known offset leads out of it (by ADD or SUB of a
//! number, an access's offset or writeback; a copy is followed where it is made with XZR) or a word is met that the
//! decoder does not know: with an index that is not known it is an access of an array.
//!
//! Not seen: a number loaded from memory or made apart from the address; where paths meet, an address of the module's
//! own after another was followed on from there; what comes after [`LIMIT`] instructions with an address of the
//! module's own; and code that never runs, which is taken for code that does.

use crate::le::le32;
use crate::nso::Nso;
use crate::refs::{Ref, Way};
use a64::{Access, After, CmpRhs, Extend, Flow, Insn, LogicOp, LsKind, Reg};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;

const PAGE: i64 = 0x1000;

/// The most instructions one address is followed for (a long function; a chain of tail calls ends here at the latest).
const LIMIT: usize = 1 << 16;

/// The most addresses followed on from one place where paths meet (a loop makes ever more of them).
const MEET: usize = 4;

/// A place in the code reached with the address in a register.
#[derive(Clone, Copy)]
struct State {
    /// The next instruction.
    pc: u64,
    reg: Reg,
    /// The address, from the module's start.
    to: i64,
    /// It is ADRP's page: its low bits may still be added.
    page: bool,
    /// No conditional branch came since the address was made.
    straight: bool,
    /// A call since then may have used the register for its own.
    stale: bool,
    /// The instruction before is a call.
    called: bool,
}

struct Follow<'a> {
    nso: &'a Nso,
    text: &'a Range<u64>,
    /// The module's bytes in the image, whole pages.
    size: i64,
    /// Its bss ends where its last page does: something of its own with no bytes may lie just past it.
    full: bool,
    /// The address it began with is the module's own.
    own: bool,
    /// The addresses the code shows a use of, each with whether it is ADRP's page: the page's use says
    /// nothing of the finished address of the same place.
    shown: HashSet<(i64, bool)>,
    todo: VecDeque<State>,
    /// Where a return drops the address or a call may take it.
    dropped: Vec<State>,
    seen: HashMap<(u64, u8, bool, bool, bool), Vec<i64>>,
    /// Where it goes outside the module, and the most that is shown of each place.
    out: BTreeMap<i64, Way>,
}

/// Where the address the ADR or ADRP at `pc` makes, in `nso`'s `text`, is used outside the module of `size` bytes.
pub(crate) fn follow(nso: &Nso, text: &Range<u64>, size: u64, pc: u64) -> Vec<Ref> {
    let Some(insn @ Insn::Adr { page, rd, .. }) = a64::decode(le32(&nso.image, pc as usize)) else {
        return Vec::new();
    };
    let Some(to) = insn.adr_target(pc) else { return Vec::new() };
    let data = &nso.segments[2];
    // (the bss is the header's, or MOD0's where that ends further on in the last page)
    let full = data.offset + data.size + nso.bss_size == size || nso.bss.1 == size;
    let (to, size) = (to as i64, size as i64);
    let mut f = Follow {
        nso,
        text,
        size,
        full,
        own: (0..size).contains(&to),
        shown: HashSet::new(),
        todo: VecDeque::new(),
        dropped: Vec::new(),
        seen: HashMap::new(),
        out: BTreeMap::new(),
    };
    f.go(State { pc: pc + 4, reg: rd, to, page, straight: true, stale: false, called: false });
    f.run();
    f.out.into_iter().map(|(to, way)| Ref { at: pc, to, way }).collect()
}

impl Follow<'_> {
    /// Goes on from `s` later: the one path without a conditional branch first, so that what it shows never depends on
    /// the order.
    fn go(&mut self, s: State) {
        if s.reg.0 == 31 {
            return;
        }
        if s.straight { self.todo.push_front(s) } else { self.todo.push_back(s) }
    }

    /// Goes on with the address of `new`, made from the one of `s`: that is what `s` was for, but where it is the same.
    fn make(&mut self, s: &State, new: State) {
        if (s.to, s.page) != (new.to, new.page) {
            self.shown.insert((s.to, s.page));
        }
        self.go(new);
    }

    fn run(&mut self) {
        let mut steps = 0;
        while let Some(s) = self.todo.pop_front() {
            steps += 1;
            if steps > LIMIT {
                self.unclear(&State { page: true, ..s });
                continue;
            }
            // (a loop that steps through what the module has ends by its own test: one address of its own is enough)
            let own = self.is_own(s.to);
            let seen = self.seen.entry((s.pc, s.reg.0, s.page, s.stale, s.called)).or_default();
            if seen.contains(&s.to) || own && !seen.is_empty() {
                continue;
            }
            if seen.len() == MEET {
                // (it is this place or another further on)
                self.unclear(&State { page: true, ..s });
                continue;
            }
            seen.push(s.to);
            self.step(s);
        }
        for s in std::mem::take(&mut self.dropped) {
            if !self.shown.contains(&(s.to, s.page)) {
                self.unclear(&s);
            }
        }
    }

    /// `s.to` is the module's own.
    fn is_own(&self, to: i64) -> bool {
        (0..self.size).contains(&to)
    }

    fn add(&mut self, to: i64, way: Way) {
        let had = self.out.entry(to).or_insert(way);
        if way.shows() > had.shows() {
            *had = way;
        }
    }

    /// The address of `s` is used in a way that shows nothing.
    fn unclear(&mut self, s: &State) {
        if !self.is_own(s.to) {
            self.add(s.to, if s.page { Way::Unknown } else { Way::Address });
        }
    }

    /// The code does the access `a`, whose address is `from`.
    fn touch(&mut self, s: &State, from: i64, a: &Access) {
        let end = from + i64::from(a.bytes);
        if from >= 0 && end <= self.size || a.up && self.is_own(from) {
            return;
        }
        if a.up && from < 0 {
            return self.unclear(s);
        }
        let whole = from >= self.size || end <= 0;
        let shown = if !a.kept || !whole && !a.store {
            false
        } else if from < 0 {
            s.straight || whole && !self.own
        } else if from < self.size + PAGE {
            s.straight && !self.full
        } else {
            s.straight || !self.own
        };
        let out = if from < 0 { from } else { from.max(self.size) };
        self.add(out, if shown { Way::Data } else { Way::Unknown });
    }

    fn step(&mut self, s: State) {
        let word = (self.text.contains(&s.pc) && s.pc.is_multiple_of(4)).then(|| le32(&self.nso.image, s.pc as usize));
        let Some(insn) = word.filter(|w| w >> 16 != 0).and_then(a64::decode) else {
            // (a word that is none of the decoder's may be an instruction all the same, which does anything with the
            // address; but zeros, or the end of the code, after a call: it does not come back)
            let unknown = word.is_some_and(|w| w >> 16 != 0);
            if unknown || !s.called {
                self.unclear(&s);
            }
            // (one of the module's own can be led out of it)
            if unknown && self.is_own(s.to) {
                self.add(self.size, Way::Unknown);
            }
            return;
        };
        if insn.reads(s.reg.0) > 0 {
            if s.stale {
                return self.unclear(&s);
            }
            self.read(&s, &insn);
        }
        if insn.writes(s.reg.0) {
            return;
        }
        let next = State { pc: s.pc + 4, called: false, ..s };
        let to = |offset: i64| s.pc.wrapping_add_signed(offset);
        match (insn.flow(), s.reg.0) {
            (Flow::Next, _) | (Flow::Svc, 8..) => self.go(next),
            (Flow::Jump { offset }, _) => self.go(State { pc: to(offset), ..next }),
            (Flow::CondJump { offset }, _) => {
                self.go(State { straight: false, ..next });
                self.go(State { pc: to(offset), straight: false, ..next });
            }
            (Flow::Call { .. } | Flow::CallReg, 19..) => self.go(State { called: true, ..next }),
            (Flow::Call { .. } | Flow::CallReg, 9..) => {
                self.dropped.push(s);
                self.go(State { called: true, stale: true, ..next });
            }
            (Flow::Svc | Flow::Call { .. } | Flow::CallReg | Flow::JumpReg, _) | (Flow::Return, 0 | 1) => {
                self.unclear(&s);
            }
            (Flow::Return, _) => self.dropped.push(s),
            (Flow::Trap, _) => {}
        }
    }

    /// What `insn`, which reads the address of `s`, does with it.
    fn read(&mut self, s: &State, insn: &Insn) {
        let (reg, once) = (s.reg, insn.reads(s.reg.0) == 1);
        let next = State { pc: s.pc + 4, called: false, ..*s };
        let its_end = s.to == self.size;
        if let Some(a) = insn.access().filter(|a| a.base == reg) {
            if a.kept {
                self.shown.insert((s.to, s.page));
            }
            let from = s.to + a.offset;
            // (DC ZVA: the 64 bytes it is in)
            let from = if a.bytes == 64 && matches!(insn, Insn::Sys { .. }) { from & !63 } else { from };
            self.touch(s, from, &a);
            match a.after {
                After::Same => {}
                After::By(by) => {
                    // (what it is left with comes with the access)
                    self.shown.insert((s.to + by, false));
                    self.go(State { to: s.to + by, page: false, ..next });
                }
                After::Unknown => self.unclear(s),
            }
            if !once {
                self.unclear(s);
            }
            return;
        }
        if insn.jumps_by() == Some(reg) {
            self.shown.insert((s.to, s.page));
            if !self.is_own(s.to) {
                self.add(s.to, if insn.flow() == Flow::CallReg { Way::Call } else { Way::Jump });
            }
            if !once {
                self.unclear(s);
            }
            return;
        }
        match *insn {
            // ---- fine
            Insn::LoadStore { kind: LsKind::Prefetch, .. }
            | Insn::Cbz { sf: true, .. }
            | Insn::Tbz { bit: 0..12, .. } => {}
            Insn::LogicalImm { imm: 0..0x1000, op: LogicOp::And | LogicOp::Ands, .. } => {}
            // (a compare with 0 is the test for null; one with another number shows as little what the end is for)
            Insn::AddSubImm { sf: true, setflags: true, rd: Reg(31), imm12: 0, .. } => {}
            Insn::AddSubReg { sf: true, setflags: true, rd: Reg(31), rn, rm, amount: 0, .. }
                if rn.0 == 31 || rm.0 == 31 => {}
            Insn::AddSubExt { sf: true, setflags: true, rd: Reg(31), rm: Reg(31), .. } => {}
            Insn::CondCompare { sf: true, rn, rhs, .. }
                if rn.0 == 31 || matches!(rhs, CmpRhs::Imm(0) | CmpRhs::Reg(Reg(31))) => {}
            Insn::AddSubImm { sf: true, setflags: true, rd: Reg(31), .. }
            | Insn::CondCompare { sf: true, negate: false, rhs: CmpRhs::Imm(_), .. }
                if its_end => {}
            Insn::AddSubReg { sf: true, sub: true, setflags: true, rd: Reg(31), amount: 0, .. }
            | Insn::AddSubExt {
                sf: true,
                sub: true,
                setflags: true,
                rd: Reg(31),
                extend: Extend::Uxtx | Extend::Sxtx,
                amount: 0,
                ..
            }
            | Insn::CondCompare { sf: true, negate: false, .. }
                if its_end =>
            {
                self.shown.insert((s.to, s.page));
            }
            // ---- the address goes on in another register, or as another address
            Insn::AddSubImm { sf: true, sub, rd: rd @ Reg(0..31), imm12, shift12, .. } => {
                let by = i64::from(imm12) << if shift12 { 12 } else { 0 };
                self.make(s, State { reg: rd, to: if sub { s.to - by } else { s.to + by }, page: false, ..next });
            }
            // (with XZR: a copy, or a test for null where it is XZR's too)
            Insn::LogicalReg { sf: true, op: LogicOp::Orr | LogicOp::Eor, rd, rn, rm, amount: 0, .. }
            | Insn::AddSubReg { sf: true, sub: false, rd, rn, rm, amount: 0, .. }
                if rn.0 == 31 || rm.0 == 31 =>
            {
                self.go(State { reg: rd, ..next });
            }
            Insn::AddSubReg { sf: true, sub: true, rd, rm: Reg(31), amount: 0, .. } => {
                self.go(State { reg: rd, ..next });
            }
            // (rounded within its page: the module starts at a page's start)
            Insn::LogicalImm { sf: true, op: LogicOp::And, rd: rd @ Reg(0..31), imm, .. }
                if imm | 0xfff == u64::MAX =>
            {
                self.make(s, State { reg: rd, to: s.to & imm as i64, page: false, ..next });
            }
            Insn::Pac { rd, .. } | Insn::Xpac { rd, .. } if rd == reg && once => self.go(next),
            // (the same by a hint, of X17 or X30)
            Insn::Hint { .. } if insn.writes(reg.0) && once => self.go(next),
            // ---- anything else
            _ => self.unclear(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nso::Segment;

    const RET: u32 = 0xd65f_03c0;
    /// ADR of X0 and ADRP of X0 to the page after the module.
    const ADR: u32 = 0x1000_7e00;
    const END: u32 = 0xb000_0000;
    /// ADRP of X0 to the page after that one, and to the one before the module.
    const PAST: u32 = 0xd000_0000;
    const FRONT: u32 = 0xf0ff_ffe0;
    /// `add x0, x0, #0`.
    const TAKE: u32 = 0x9100_0000;

    /// What of `code`, at 0x40 of a module of one page whose last bytes are its own (`full`) or not, is found outside
    /// it.
    fn found(code: &[u32], full: bool) -> Vec<(i64, Way)> {
        found_in(code, 0x1000, if full { 0xe00 } else { 0x40 }, 0)
    }

    /// The same of a module of `size` bytes, with the header's bss of `bss_size` bytes and MOD0's up to `bss_end`.
    fn found_in(code: &[u32], size: usize, bss_size: u64, bss_end: u64) -> Vec<(i64, Way)> {
        let mut image = vec![0u8; size];
        for (i, w) in code.iter().enumerate() {
            image[0x40 + 4 * i..][..4].copy_from_slice(&w.to_le_bytes());
        }
        // (the data last, where the bss follows it)
        let text = 0x100.max(0x40 + 4 * code.len() as u64);
        let segment = |name, offset, size| Segment { name, offset, size };
        let nso = Nso {
            name: "subsdk9".into(),
            build_id: String::new(),
            bss_size,
            segments: [segment(".text", 0, text), segment(".rodata", text, 0), segment(".data", text, 0x100)],
            image,
            mod0: 0,
            bss: (0, bss_end),
            dynamic: Default::default(),
            symbols: vec![],
            relocs: vec![],
            eh_funcs: vec![],
            entries: vec![],
        };
        follow(&nso, &(0..text), size as u64, 0x40).into_iter().map(|r| (r.to, r.way)).collect()
    }

    /// A module may end by MOD0's bss alone, and one address is followed for only so long.
    #[test]
    fn where_the_module_and_the_walk_end() {
        let read = [END, 0xf940_0000, RET];
        assert_eq!(found_in(&read, 0x1000, 0x40, 0x340), [(0x1000, Way::Data)]);
        assert_eq!(found_in(&read, 0x1000, 0x40, 0x1000), [(0x1000, Way::Unknown)]);
        // (adrp x0, the page after 0x50 pages; NOPs; mov x0, #0)
        for (nops, ways) in [(LIMIT - 10, vec![]), (LIMIT + 10, vec![(0x50000, Way::Unknown)])] {
            let mut code = vec![0xd503_201f; nops];
            code.splice(0..0, [0x9000_0280]);
            code.extend([0xd280_0000, RET]);
            assert_eq!(found_in(&code, 0x50000, 0x40, 0), ways, "{nops}");
        }
        // (a word that is no code, after a call that may not come back, and then gone to: adrp x19; b.eq +12;
        // bl; the word; b -4)
        let called = [0xb000_0013, 0x5400_0060, 0x9400_0010, 0x0000_0001, 0x17ff_ffff];
        assert_eq!(found_in(&called, 0x1000, 0x40, 0), [(0x1000, Way::Unknown)]);
    }

    /// `code` (its return after it) finds `ways`, both in a module that ends on its last page's end and in one that
    /// does not.
    fn finds(what: &str, code: &[u32], ways: &[(i64, Way)]) {
        let code: Vec<u32> = code.iter().copied().chain([RET]).collect();
        for full in [false, true] {
            assert_eq!(found(&code, full), ways, "{what}, full: {full}");
        }
    }

    /// The table's rows that show a conflict wherever they are.
    #[test]
    fn what_is_another_modules_for_sure() {
        use Way::{Call, Data, Jump};
        finds("br", &[END, 0x9100_0010, 0xd61f_0200], &[(0x1000, Jump)]);
        finds("blr", &[END, 0x9100_0010, 0xd63f_0200], &[(0x1000, Call)]);
        finds("ret x9", &[END, 0x9100_0009, 0xd65f_0120], &[(0x1000, Jump)]);
        finds("br of a copied page", &[END, 0xaa00_03e9, 0xd61f_0120], &[(0x1000, Jump)]);
        finds("br behind a test", &[END, 0x9100_0010, 0xb400_0041, 0xd61f_0200], &[(0x1000, Jump)]);
        finds("braaz", &[END, 0x9100_0010, 0xd61f_0a1f], &[(0x1000, Jump)]);
        finds("br of a signed one", &[END, TAKE, 0xdac1_23e0, 0xd61f_0000], &[(0x1000, Jump)]);
        // (two pages past the start, one past the end: ldr x0, [x0, #8]; behind cbz x1)
        finds("a page further", &[PAST, 0xf940_0400], &[(0x2008, Data)]);
        finds("a page further, behind a test", &[PAST, 0xb400_0041, 0xf940_0400, 0xd280_0000], &[(0x2008, Data)]);
        finds("in front", &[FRONT, 0xf947_fc00], &[(-8, Data)]);
        finds("in front, behind a test", &[FRONT, 0xb400_0041, 0xf947_fc00, 0xd280_0000], &[(-8, Data)]);
        // (adrp x0, this page; sub x0, x0, #8; ldr x0, [x0])
        finds("in front, from its own page", &[0x9000_0000, 0xd100_2000, 0xf940_0000], &[(-8, Data)]);
    }

    /// The rows that show one only straight on, in a module that does not end on its last page's end.
    #[test]
    fn what_is_read_just_past_the_end() {
        use Way::{Address, Data, Unknown};
        let cases: [(&str, &[u32], i64); 24] = [
            ("ldr", &[END, 0xf940_0000], 0x1000),
            ("ldr of the end", &[END, TAKE, 0xf940_0000], 0x1000),
            ("ldr by adr", &[ADR, 0xf940_0000], 0x1000),
            ("ldr of a copy", &[END, TAKE, 0xaa00_03e9, 0xf940_0120], 0x1000),
            ("ldr x1, [x0, #16]", &[END, 0xf940_0801], 0x1010),
            ("add x0, x0, #8; ldr", &[END, TAKE, 0x9100_2000, 0xf940_0000], 0x1008),
            ("str xzr, [x0], #8", &[END, TAKE, 0xf800_841f], 0x1000),
            ("ldr x1, [x0], #-8", &[END, TAKE, 0xf85f_8401], 0x1000),
            ("ldr x1, [x0, #8]!", &[END, TAKE, 0xf840_8c01], 0x1008),
            // (its own last word, then the word after it)
            ("ldr x1, [x0, #-8]!; ldr x1, [x0, #8]", &[END, TAKE, 0xf85f_8c01, 0xf940_0401], 0x1000),
            ("ldp", &[END, TAKE, 0xa940_0801], 0x1000),
            ("ldr q0", &[END, TAKE, 0x3dc0_0000], 0x1000),
            ("ldr x1, [x0, w2, uxtw #3]", &[END, TAKE, 0xf862_5801], 0x1000),
            ("ldr x1, [x0, xzr]", &[END, TAKE, 0xf87f_6801], 0x1000),
            ("ldxr", &[END, TAKE, 0xc85f_7c01], 0x1000),
            ("ldar", &[END, TAKE, 0xc8df_fc01], 0x1000),
            ("ldadd", &[END, TAKE, 0xf821_0002], 0x1000),
            ("cas", &[END, TAKE, 0xc8a1_7c02], 0x1000),
            ("ld1", &[END, TAKE, 0x4c40_7001], 0x1000),
            ("dc zva", &[END, TAKE, 0xd50b_7420], 0x1000),
            ("ldraa", &[END, TAKE, 0xf820_0401], 0x1000),
            // (a store that runs over the end: stur x1, [x0, #-4]; stp x1, x2, [x0, #-8])
            ("stur over the end", &[END, TAKE, 0xf81f_c001], 0x1000),
            ("stp over the end", &[END, TAKE, 0xa93f_8801], 0x1000),
            // (adrp x0, this page; add x0, x0, #0xff8; str x1, [x0, #8])
            ("from an address of its own", &[0x9000_0000, 0x913f_e000, 0xf900_0401], 0x1000),
        ];
        for (what, code, to) in cases {
            let mut code = code.to_vec();
            code.push(0xd280_0000); // mov x0, #0
            code.push(RET);
            assert_eq!(found(&code, false), [(to, Data)], "{what}");
            assert_eq!(found(&code, true), [(to, Unknown)], "{what}, where the module ends");
            // (cbz x3, +8 before the last: behind a test)
            code.insert(code.len() - 3, 0xb400_0043);
            assert_eq!(found(&code, false), [(to, Unknown)], "{what}, behind a test");
        }
        // (a load into XZR drops all it read, and still moves its base on, as one that keeps it does: from the module's
        // last word to the one after it)
        finds("ldr xzr", &[END, TAKE, 0xf940_001f, 0xd280_0000], &[(0x1000, Unknown)]);
        let last = [0x9000_0000, 0x913f_e000]; // adrp x0, this page; add x0, x0, #0xff8
        for (what, moves_on) in [
            ("ldr xzr, [x0], #8", &[0xf840_841f][..]),
            ("ldr wzr, [x0], #8", &[0xb840_841f]),
            ("ldr xzr, [x0, #-8]!; ldr xzr, [x0], #16", &[0xf85f_8c1f, 0xf841_041f]),
            ("ldp xzr, xzr, [x0, #-8]!; ldr xzr, [x0], #16", &[0xa9ff_fc1f, 0xf841_041f]),
            ("ldr x1, [x0], #8", &[0xf840_8401]),
            ("ldr q1, [x0, #-8]!; ldr x1, [x0], #16", &[0x3cdf_8c01, 0xf841_0401]),
            ("ldraa xzr, [x0, #8]!", &[0xf820_1c1f]),
            (
                "orr x0, x0, xzr; orr x0, xzr, x0; eor, add, sub, adds, subs x0, x0, xzr; ldr x1, [x0], #8",
                &[
                    0xaa1f_0000,
                    0xaa00_03e0,
                    0xca1f_0000,
                    0x8b1f_0000,
                    0xcb1f_0000,
                    0xab1f_0000,
                    0xeb1f_0000,
                    0xf840_8401,
                ],
            ),
        ] {
            let code = [&last, moves_on, &[0xf940_0001, 0xd280_0000, RET]].concat(); // ldr x1, [x0]
            assert_eq!(found(&code, false), [(0x1000, Data)], "{what}");
            assert_eq!(found(&code, true), [(0x1000, Unknown)], "{what}, where the module ends");
        }
        // (a load that runs over the end may drop what it read too much)
        finds("ldur over the end", &[END, TAKE, 0xf85f_c001, 0xd280_0000], &[(0x1000, Unknown)]);
        finds("ldp over the end", &[END, TAKE, 0xa97f_8801, 0xd280_0000], &[(0x1000, Unknown)]);
        // (from its own page: cbz x3, +8; ldur x1, [x0, #-8] in front; ldr x1, [x0] two pages on, by add x0, x0, #2,
        // lsl #12)
        let (own, behind_a_test, clear) = (0x9000_0000, 0xb400_0043, 0xd280_0000);
        let (in_front, further, read) = (0xf85f_8001, 0x9140_0800, 0xf940_0001);
        finds("own, in front", &[own, in_front, clear], &[(-8, Data)]);
        finds("own, in front, behind a test", &[own, behind_a_test, in_front, clear], &[(-8, Unknown)]);
        finds("own, a page further", &[own, further, read, clear], &[(0x2000, Data)]);
        finds("own, a page further, behind a test", &[own, further, behind_a_test, read, clear], &[(0x2000, Unknown)]);
        // (over the start: stur x1, [x0, #-4]; ldur)
        finds("stur over the start", &[own, 0xf81f_c001, clear], &[(-4, Data)]);
        finds("ldur over the start", &[own, 0xf85f_c001, clear], &[(-4, Unknown)]);
        // (its own and one outside meet: add x0, x0, #0xff8; cbz x3, +8; add x0, x0, #0x10; ldr x1, [x0])
        let meet = [own, 0x913f_e000, behind_a_test, 0x9100_4000, read, clear];
        finds("one outside after its own", &meet, &[(0x1008, Unknown)]);
        // (the address read and kept: str x0, [x0])
        let both = [END, TAKE, 0xf900_0000, 0xd280_0000, RET];
        assert_eq!(found(&both, false), [(0x1000, Data)]);
        assert_eq!(found(&both, true), [(0x1000, Address)]);
    }

    /// The rows that are fine, wherever the module ends.
    #[test]
    fn what_is_the_modules_own() {
        let cases: [(&str, &[u32]); 30] = [
            ("cmp x1, x0", &[END, TAKE, 0xeb00_003f]),
            ("cmp x0, x1", &[END, TAKE, 0xeb01_001f]),
            ("cmp of the page", &[END, 0xeb00_003f]),
            ("cmp of a copy", &[ADR, 0xaa00_03e1, 0xeb01_005f, 0xd280_0001]),
            ("ccmp x1, x0", &[END, TAKE, 0xfa40_0020]),
            ("cbz x0", &[END, TAKE, 0xb400_0040, 0xd503_201f]),
            ("tbz x0, #3", &[END, TAKE, 0x3618_0040, 0xd503_201f]),
            ("tst x0, #7", &[END, TAKE, 0xf240_081f]),
            ("and x1, x0, #7", &[END, TAKE, 0x9240_0801]),
            ("prfm", &[END, TAKE, 0xf980_0000]),
            ("prfm x0, x2", &[END, TAKE, 0xf8a2_6800]),
            ("ldur x1, [x0, #-8]", &[END, TAKE, 0xf85f_8001]),
            ("ldur of the page", &[END, 0xf85f_8001]),
            ("ldp x1, x2, [x0, #-16]", &[END, TAKE, 0xa97f_0801]),
            ("sub x0, x0, #8; str xzr, [x0]", &[END, TAKE, 0xd100_2000, 0xf900_001f]),
            // (ldr x1, [x0, #-8]!; cbnz x1, back to it: down from the end)
            ("a loop down", &[END, TAKE, 0xf85f_8c01, 0xb5ff_ffe1]),
            // (add x0, x0, #0xfff; and x0, x0, #~0xfff; cmp x1, x0)
            ("rounded up", &[END, TAKE, 0x913f_fc00, 0x9274_cc00, 0xeb00_003f]),
            ("overwritten", &[END, TAKE]),
            ("brk", &[END, TAKE, 0xd420_0000]),
            // (adrp x9; add x9, x9, #0; cmp x1, x9; blr x2: what it is for is shown)
            ("x9 compared, then at a call", &[0xb000_0009, 0x9100_0129, 0xeb09_003f, 0xd63f_0040]),
            ("x9 compared, then at a return", &[0xb000_0009, 0x9100_0129, 0xeb09_003f]),
            // (adrp x8; add x9, x8, #0; cmp x1, x9: the page stays in x8)
            ("the page left at a return", &[0xb000_0008, 0x9100_0109, 0xeb09_003f]),
            // (str xzr, [x9, #-8]!; str xzr, [x9], #8: what is left in x9 is the end)
            ("its last word cleared", &[0xb000_0009, 0x9100_0129, 0xf81f_8d3f, 0xf800_853f]),
            // (add x10, x9, #0xfff; and x9, x10, #~0xfff; cmp x1, x9: x10 has the value between)
            ("rounded up by x10", &[0xb000_0009, 0x9100_0129, 0x913f_fd2a, 0x9274_cd49, 0xeb09_003f]),
            // (sub x0, x0, #8; dc zva, x0: the 64 bytes that end where the module does)
            ("dc zva of its last bytes", &[END, TAKE, 0xd100_2000, 0xd50b_7420]),
            // (its own: str xzr, [x0], #8; cmp x0, x1; b.ne back)
            ("a loop up through its own", &[0x9000_0000, 0x913f_c000, 0xf800_841f, 0xeb01_001f, 0x54ff_ffc1]),
            ("its own by an index", &[0x9000_0000, 0x913f_e000, 0xf862_6801]),
            ("its own by an unsigned index", &[0x9000_0000, 0x913f_e000, 0xf862_5801]),
            ("its own kept", &[0x9000_0000, 0x913f_e000, 0xf900_03e0]),
            // (add x1, x0, #0; adrp x0, this page; ldr x0, [x0, #0x40]: another address by then)
            ("the register used again", &[END, 0x9100_0001, 0x9000_0000, 0xf940_2000, 0xd280_0001]),
        ];
        for (what, code) in cases {
            let mut code = code.to_vec();
            code.push(0xd280_0000); // mov x0, #0
            finds(what, &code, &[]);
        }
    }

    /// What is on neither list says nothing, and never nothing at all.
    #[test]
    fn anything_else_is_not_clear() {
        let cases: [(&str, &[u32]); 31] = [
            ("str x0, [sp]", &[0xf900_03e0]),
            ("stp x0, x1, [x2]", &[0xa900_0440]),
            ("stlr x0, [x2]", &[0xc89f_fc40]),
            ("swp x0, x1, [x2]", &[0xf820_8041]),
            ("bl", &[0x9400_0004]),
            ("blr x2", &[0xd63f_0040]),
            ("svc", &[0xd400_0581]),
            ("br x2", &[0xd61f_0040]),
            ("ret", &[RET]),
            ("b out of the code", &[0x1400_0100]),
            ("no instruction", &[0x0000_0001]),
            ("csel x1, x0, x2, eq", &[0x9a82_0001]),
            ("fmov d0, x0", &[0x9e67_0000]),
            ("dup v0.2d, x0", &[0x4e08_0c00]),
            ("mov sp, x0", &[0x9100_001f]),
            ("add w1, w0, #0", &[0x1100_0001]),
            ("cmp w0, w1", &[0x6b01_001f]),
            ("cmp x1, x0, lsl #3", &[0xeb00_0c3f]),
            ("sub x1, x0, x2", &[0xcb02_0001]),
            ("add x1, x0, x2", &[0x8b02_0001]),
            ("add x1, x0, w2, uxtw", &[0x8b22_4001]),
            ("lsr x1, x0, #12", &[0xd34c_fc01]),
            ("eor x1, x0, #1", &[0xd240_0001]),
            ("madd x1, x2, x3, x0", &[0x9b03_0041]),
            ("tbz x0, #12", &[0x3660_0040, 0xd503_201f]),
            ("ldr x1, [x0, x2]", &[0xf862_6801]),
            ("ldr x1, [x0, w2, sxtw]", &[0xf862_c801]),
            ("str xzr, [x0, x2]", &[0xf822_681f]),
            ("ldr x1, [x2, x0]", &[0xf860_6841]),
            ("dc cvau, x0", &[0xd50b_7b20]),
            ("msr tpidr_el0, x0", &[0xd51b_d040]),
        ];
        for (what, code) in cases {
            for (make, way) in [(&[END, TAKE][..], Way::Address), (&[ADR], Way::Address), (&[END], Way::Unknown)] {
                // (each once: what is added to the page by the instruction itself is an address)
                let code: Vec<u32> = make.iter().chain(code).copied().chain([0xd280_0000]).collect();
                finds(what, &code, &[(0x1000, way)]);
            }
        }
        // (handed over: adrp x8; adrp x8, add x8, x8, #0; the same with x9, and with bl)
        finds("the page in x8 at a return", &[0xb000_0008], &[(0x1000, Way::Unknown)]);
        finds("x8 at a return", &[0xb000_0008, 0x9100_0108], &[(0x1000, Way::Address)]);
        finds("x9 at a return", &[0xb000_0009, 0x9100_0129], &[(0x1000, Way::Address)]);
        finds("x8 at a call", &[0xb000_0008, 0x9100_0108, 0x9400_0004], &[(0x1000, Way::Address)]);
        finds("x9 at a call", &[0xb000_0009, 0x9100_0129, 0x9400_0004], &[(0x1000, Way::Address)]);
        finds("a place further on at a return", &[0xd000_0008, 0x9101_0108], &[(0x2040, Way::Address)]);
        // (what is shown of one address says nothing of another: adrp x8; add x9, x8, #0; cmp x1, x9; add x8, x8,
        // #0x40)
        let another = [0xb000_0008, 0x9100_0109, 0xeb09_003f, 0x9101_0108];
        finds("another address at a return", &another, &[(0x1040, Way::Address)]);
        // (the same, with x10 = x8 + 0x40 read by ldr x1, [x10]: the end stays in x9)
        let end = [0xb000_0008, 0x9100_0109, 0x9101_010a, 0xf940_0141, 0xaa1f_03ea];
        assert_eq!(found(&[&end[..], &[RET]].concat(), false), [(0x1000, Way::Address), (0x1040, Way::Data)]);
        // (a register a call may use, read after it: adrp x9; add x9, x9, #0; blr x2; ldr x1, [x9])
        let after = [0xb000_0009, 0x9100_0129, 0xd63f_0040, 0xf940_0121];
        finds("x9 read after a call", &after, &[(0x1000, Way::Address)]);
        // (one a call keeps is still the address: adrp x19; blr x2; ldr x1, [x19])
        let kept = [0xb000_0013, 0xd63f_0040, 0xf940_0261, RET];
        assert_eq!(found(&kept, false), [(0x1000, Way::Data)]);
        // (signed by a hint it is the same address: adrp x17; add x17, x17, #0; pacia1716; br x17)
        let signed = [0xb000_0011, 0x9100_0231, 0xd503_211f, 0xd61f_0220];
        assert_eq!(found(&signed, false), [(0x1000, Way::Jump)]);
        // (a test for null shows nothing of what the end is for, nor does a small number: adrp x9; add x9, x9, #0;
        // cmp x9, #0, or xzr, or xzr, uxtx, or cmp x9, #5, or ccmp x9, #0, or xzr, or #5, #0, eq; ret. cmp x9, x10 does,
        // and ccmp x9, x10, #0, eq)
        for (word, clear) in [
            (0xf100_013f, false),
            (0xeb1f_013f, false),
            (0xf100_153f, false),
            (0xeb3f_613f, false),
            (0xfa40_0920, false),
            (0xfa5f_0120, false),
            (0xfa45_0920, false),
            (0xfa4a_0120, true),
            (0xeb0a_013f, true),
        ] {
            let code = [0xb000_0009, 0x9100_0129, word, RET];
            let expected = if clear { vec![] } else { vec![(0x1000, Way::Address)] };
            assert_eq!(found(&code, false), expected, "{word:#x}");
        }
        // (a word the decoder does not know, ldapur x1, [x0] of a later architecture: also right after a call, with the
        // address in x19, and with one of its own, which it can lead out)
        const LATER: u32 = 0xd940_0001;
        assert_eq!(a64::decode(LATER), None);
        finds("not known, the end", &[END, TAKE, LATER, 0xd280_0000], &[(0x1000, Way::Address)]);
        finds("not known, a page", &[END, LATER, 0xd280_0000], &[(0x1000, Way::Unknown)]);
        finds("not known, after a call", &[0xb000_0013, 0x9100_0273, 0xd63f_0040, LATER], &[(0x1000, Way::Address)]);
        finds("not known, its own", &[0x9000_0000, LATER, 0xd280_0000], &[(0x1000, Way::Unknown)]);
        finds("not known, its own after a call", &[0x9000_0013, 0xd63f_0040, LATER], &[(0x1000, Way::Unknown)]);
        finds("zeros after a call", &[0xb000_0013, 0x9100_0273, 0xd63f_0040, 0], &[]);
        // (paths that meet with other addresses: cbz x3, +8; add x0, x0, #8; str x0, [sp])
        let meet = [END, TAKE, 0xb400_0043, 0x9100_2000, 0xf900_03e0, 0xd280_0000];
        finds("two addresses kept", &meet, &[(0x1000, Way::Address), (0x1008, Way::Address)]);
        // (a loop up from the end: add x0, x0, #8; cbnz x3, back to it; what it has after it is not used)
        let up = [END, TAKE, 0x9100_2000, 0xb5ff_ffe3, 0xd280_0000];
        finds("a loop up from the end", &up, &[(0x1020, Way::Unknown)]);
        // (past the end nothing is the module's own: cmp x1, x0)
        finds("cmp of a place past the end", &[END, 0x9100_2000, 0xeb00_003f, 0xd280_0000], &[(0x1008, Way::Address)]);
        finds("an unsigned index from in front", &[FRONT, 0xf862_5801, 0xd280_0000], &[(-0x1000, Way::Unknown)]);
    }

    /// Of several uses of one address the one that shows most counts, in either order.
    #[test]
    fn what_shows_most_counts() {
        const READ: u32 = 0xf940_0001; // ldr x1, [x0]
        const KEEP: u32 = 0xf900_03e0; // str x0, [sp]
        for code in [[END, TAKE, READ, KEEP], [END, TAKE, KEEP, READ]] {
            let code = [&code[..], &[0xd280_0000, RET]].concat();
            assert_eq!(found(&code, false), [(0x1000, Way::Data)]);
        }
    }
}
