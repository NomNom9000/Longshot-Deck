//! What an instruction reads: how many of its operands are a general register ([`Insn::reads`]), and the memory it
//! accesses by one ([`Insn::access`]).

use crate::{
    Addr, BitfieldOp, BranchAuth, BranchRegOp, CmpRhs, DataProc3Op, Extend, Insn, LsKind, MoveOp, PairKind, PostIndex,
    Reg,
};

/// The memory an instruction reads or writes by a register it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// The register with the address.
    pub base: Reg,
    /// How far from it the access starts.
    pub offset: i64,
    /// An index that is never negative is added: it starts there or further on.
    pub up: bool,
    /// Its bytes.
    pub bytes: u32,
    /// Whether it writes them (an atomic does).
    pub store: bool,
    /// Whether the value goes somewhere: a load may be only into XZR.
    pub kept: bool,
    /// What the base register is left with.
    pub after: After,
}

/// What an access leaves in its base register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// The address, as it was (where the instruction does not put its result there).
    Same,
    /// The address and this much.
    By(i64),
    /// The address and what another register has; or what was loaded into it instead (the architecture leaves open
    /// which).
    Unknown,
}

impl Insn {
    /// How many of its operands are X`x` (or W`x`; `x` below 31), read: an address's base and index, a store's data, a
    /// register it keeps bits of, the registers a hint signs. A call's or a system call's arguments are none.
    pub fn reads(&self, x: u8) -> usize {
        let count = |regs: &[Reg]| regs.iter().filter(|r| r.0 == x).count();
        let of = |a: &Addr| match *a {
            Addr::Offset { rn, .. } | Addr::PreIndex { rn, .. } | Addr::PostIndex { rn, .. } => count(&[rn]),
            Addr::RegOffset { rn, rm, .. } => count(&[rn, rm]),
            Addr::Literal { .. } => 0,
        };
        let when = |is: bool, regs: &[Reg]| if is { count(regs) } else { 0 };
        // (no arm for "any other": an instruction that is added must say what it reads)
        match *self {
            Insn::AddSubImm { rn, .. }
            | Insn::LogicalImm { rn, .. }
            | Insn::DataProc1 { rn, .. }
            | Insn::Rmif { rn, .. }
            | Insn::Setf { rn, .. }
            | Insn::IntToFp { rn, .. }
            | Insn::SimdDupGen { rn, .. }
            | Insn::SimdInsGen { rn, .. }
            | Insn::Ldapr { rn, .. }
            | Insn::LdrPac { rn, .. } => count(&[rn]),
            Insn::Extr { rn, rm, .. }
            | Insn::LogicalReg { rn, rm, .. }
            | Insn::AddSubReg { rn, rm, .. }
            | Insn::AddSubExt { rn, rm, .. }
            | Insn::AddSubCarry { rn, rm, .. }
            | Insn::CondSelect { rn, rm, .. }
            | Insn::DataProc2 { rn, rm, .. }
            | Insn::Crc32 { rn, rm, .. } => count(&[rn, rm]),
            // (SMULH and UMULH add nothing: their Ra field is no operand)
            Insn::DataProc3 { op, rn, rm, ra, .. } => {
                count(&[rn, rm]) + when(!matches!(op, DataProc3Op::Smulh | DataProc3Op::Umulh), &[ra])
            }
            Insn::MoveWide { op, rd, .. } => when(op == MoveOp::Movk, &[rd]),
            Insn::Bitfield { op, rd, rn, .. } => count(&[rn]) + when(op == BitfieldOp::Bfm, &[rd]),
            Insn::CondCompare { rn, rhs, .. } => {
                count(&[rn]) + if let CmpRhs::Reg(rm) = rhs { count(&[rm]) } else { 0 }
            }
            Insn::Pac { rd, rn, .. } => count(&[rd]) + rn.map_or(0, |rn| count(&[rn])),
            Insn::Xpac { rd, .. } => count(&[rd]),
            Insn::Cbz { rt, .. } | Insn::Tbz { rt, .. } | Insn::Msr { rt, .. } => count(&[rt]),
            Insn::Sys { l, rt, .. } => when(!l, &[rt]),
            Insn::BranchReg { op, rn, auth } => {
                when(matches!(op, BranchRegOp::Br | BranchRegOp::Blr | BranchRegOp::Ret), &[rn])
                    + if let BranchAuth::Reg { rm, .. } = auth { count(&[rm]) } else { 0 }
            }
            // (XPACLRI and those that sign or check X30, then those of X17 with X16)
            Insn::Hint { imm: 7 | 24..=31 } => count(&[Reg(30)]),
            Insn::Hint { imm: 8 | 10 | 12 | 14 } => count(&[Reg(16), Reg(17)]),
            Insn::LoadStore { kind, rt, addr, .. } => of(&addr) + when(kind == LsKind::Store, &[rt]),
            Insn::Pair { kind, rt, rt2, addr, .. } => of(&addr) + when(kind == PairKind::Store, &[rt, rt2]),
            Insn::Exclusive { load, rt, rt2, rn, .. } => {
                count(&[rn]) + when(!load, &[rt]) + rt2.map_or(0, |rt2| when(!load, &[rt2]))
            }
            Insn::Ordered { load, rt, rn, .. } => count(&[rn]) + when(!load, &[rt]),
            Insn::Cas { pair, rs, rt, rn, .. } => count(&[rs, rt, rn]) + when(pair, &[Reg(rs.0 + 1), Reg(rt.0 + 1)]),
            Insn::Atomic { rs, rn, .. } => count(&[rs, rn]),
            Insn::FmovGen { to_general, gpr, .. } => when(!to_general, &[gpr]),
            Insn::SimdLdSt { rn, post, .. } => {
                count(&[rn]) + if let Some(PostIndex::Reg(rm)) = post { count(&[rm]) } else { 0 }
            }
            Insn::Adr { .. }
            | Insn::B { .. }
            | Insn::BCond { .. }
            | Insn::Svc { .. }
            | Insn::Hvc { .. }
            | Insn::Smc { .. }
            | Insn::Brk { .. }
            | Insn::Hlt { .. }
            | Insn::Dcps { .. }
            | Insn::Udf { .. }
            | Insn::Hint { .. }
            | Insn::Clrex { .. }
            | Insn::Barrier { .. }
            | Insn::Pstate { .. }
            | Insn::Mrs { .. }
            | Insn::Fp1 { .. }
            | Insn::FpCvt { .. }
            | Insn::Fp2 { .. }
            | Insn::Fp3 { .. }
            | Insn::FpCmp { .. }
            | Insn::FpCondCmp { .. }
            | Insn::FpCsel { .. }
            | Insn::FpImm { .. }
            | Insn::FpToInt { .. }
            | Insn::Simd3 { .. }
            | Insn::SimdDiff { .. }
            | Insn::Simd2 { .. }
            | Insn::SimdAcross { .. }
            | Insn::SimdPairwise { .. }
            | Insn::SimdShift { .. }
            | Insn::SimdElem { .. }
            | Insn::SimdPermute { .. }
            | Insn::SimdExt { .. }
            | Insn::SimdTable { .. }
            | Insn::SimdDupElem { .. }
            | Insn::SimdInsElem { .. }
            | Insn::SimdMovToGen { .. }
            | Insn::SimdModImm { .. }
            | Insn::Aes { .. }
            | Insn::Sha3 { .. }
            | Insn::Sha2 { .. } => 0,
        }
    }

    /// The memory it reads or writes by a register, where the instruction says how far from it: none for a prefetch, a
    /// literal and an index that may be negative (none of those leaves another address in its base). DC ZVA writes the
    /// 64 bytes its address is in: the offset is from an address that is a multiple of 64.
    pub fn access(&self) -> Option<Access> {
        let at =
            |base, bytes, store| Access { base, offset: 0, up: false, bytes, store, kept: true, after: After::Same };
        let by = |addr: Addr, bytes, store| match addr {
            Addr::Offset { rn, imm } => Some(Access { offset: imm, ..at(rn, bytes, store) }),
            Addr::PreIndex { rn, imm } => Some(Access { offset: imm, after: After::By(imm), ..at(rn, bytes, store) }),
            Addr::PostIndex { rn, imm } => Some(Access { after: After::By(imm), ..at(rn, bytes, store) }),
            Addr::RegOffset { rn, rm: Reg(31), .. } => Some(at(rn, bytes, store)),
            Addr::RegOffset { rn, extend: Extend::Uxtw, .. } => Some(Access { up: true, ..at(rn, bytes, store) }),
            Addr::RegOffset { .. } | Addr::Literal { .. } => None,
        };
        // (a load into the general registers `to`)
        let into = |a: Access, to: &[Reg]| {
            let kept = to.iter().any(|r| r.0 != 31);
            let lost = a.after != After::Same && a.base.0 != 31 && to.contains(&a.base);
            Access { kept, after: if lost { After::Unknown } else { a.after }, ..a }
        };
        match *self {
            Insn::LoadStore { kind, size, rt, addr, .. } => match kind {
                LsKind::Prefetch => None,
                LsKind::Load | LsKind::LoadSigned { .. } => by(addr, size.bytes(), false).map(|a| into(a, &[rt])),
                LsKind::Store | LsKind::StoreFp => by(addr, size.bytes(), true),
                LsKind::LoadFp => by(addr, size.bytes(), false),
            },
            Insn::Pair { kind, size, rt, rt2, addr, .. } => match kind {
                PairKind::Load | PairKind::LoadSignedWord => {
                    by(addr, 2 * size.bytes(), false).map(|a| into(a, &[rt, rt2]))
                }
                PairKind::Store | PairKind::StoreFp => by(addr, 2 * size.bytes(), true),
                PairKind::LoadFp => by(addr, 2 * size.bytes(), false),
            },
            Insn::Exclusive { load, size, rt, rt2, rn, .. } => {
                let a = at(rn, if rt2.is_some() { 2 } else { 1 } * size.bytes(), !load);
                Some(if load { into(a, &[rt, rt2.unwrap_or(rt)]) } else { a })
            }
            Insn::Ordered { load, size, rt, rn, .. } => {
                let a = at(rn, size.bytes(), !load);
                Some(if load { into(a, &[rt]) } else { a })
            }
            Insn::Ldapr { size, rt, rn } => Some(into(at(rn, size.bytes(), false), &[rt])),
            Insn::Cas { pair, size, rn, .. } => Some(at(rn, if pair { 2 } else { 1 } * size.bytes(), true)),
            Insn::Atomic { size, rn, .. } => Some(at(rn, size.bytes(), true)),
            Insn::LdrPac { writeback, rt, rn, imm, .. } => {
                let after = if writeback { After::By(imm) } else { After::Same };
                Some(into(Access { offset: imm, after, ..at(rn, 8, false) }, &[rt]))
            }
            Insn::SimdLdSt { load, what, rn, post, .. } => {
                let after = match post {
                    None => After::Same,
                    Some(PostIndex::Imm(by)) => After::By(i64::from(by)),
                    Some(PostIndex::Reg(_)) => After::Unknown,
                };
                Some(Access { after, ..at(rn, what.bytes(), !load) })
            }
            Insn::Sys { l: false, op1: 3, crn: 7, crm: 4, op2: 1, rt } => Some(at(rt, 64, true)),
            _ => None,
        }
    }

    /// The register whose address a BR, BLR or RET (with a signed address too) goes to.
    pub fn jumps_by(&self) -> Option<Reg> {
        match *self {
            Insn::BranchReg { op: BranchRegOp::Br | BranchRegOp::Blr | BranchRegOp::Ret, rn, .. } => Some(rn),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode;

    /// Each word with how many operands X0, X1 and X2 are, read.
    #[test]
    fn an_instruction_reads_what_its_operands_name() {
        for (word, reads, what) in [
            (0xf940_0020u32, [0, 1, 0], "ldr x0, [x1]"),
            (0xf900_0020, [1, 1, 0], "str x0, [x1]"),
            (0xf900_0000, [2, 0, 0], "str x0, [x0]"),
            (0xf822_6820, [1, 1, 1], "str x0, [x1, x2]"),
            (0xa900_0801, [1, 1, 1], "stp x1, x2, [x0]"),
            (0xa940_0801, [1, 0, 0], "ldp x1, x2, [x0]"),
            (0x8b02_0020, [0, 1, 1], "add x0, x1, x2"),
            (0xeb02_003f, [0, 1, 1], "cmp x1, x2"),
            (0xd280_0020, [0, 0, 0], "mov x0, #1"),
            (0xf2a0_0020, [1, 0, 0], "movk x0, #1, lsl #16"),
            (0xb340_0020, [1, 1, 0], "bfxil x0, x1, #0, #1"),
            (0xd340_0020, [0, 1, 0], "ubfx x0, x1, #0, #1"),
            (0x9a82_0020, [0, 1, 1], "csel x0, x1, x2, eq"),
            (0x9b02_0020, [1, 1, 1], "madd x0, x1, x2, x0"),
            (0x9b42_0020, [0, 1, 1], "smulh x0, x1, x2 with x0 in the Ra field"),
            (0x9bc2_7c20, [0, 1, 1], "umulh x0, x1, x2"),
            (0xfa42_0020, [0, 1, 1], "ccmp x1, x2, #0, eq"),
            (0xb400_0040, [1, 0, 0], "cbz x0, +8"),
            (0xd61f_0020, [0, 1, 0], "br x1"),
            (0xd71f_0822, [0, 1, 1], "braa x1, x2"),
            (0xdac1_0020, [1, 1, 0], "pacia x0, x1"),
            (0x9e67_0020, [0, 1, 0], "fmov d0, x1"),
            (0x9e66_0020, [0, 0, 0], "fmov x0, d1"),
            (0xf820_0041, [1, 0, 1], "ldadd x0, x1, [x2]"),
            (0xc8a0_7c41, [1, 1, 1], "cas x0, x1, [x2]"),
            (0xc800_7c41, [0, 1, 1], "stxr w0, x1, [x2]"),
            (0xc85f_7c41, [0, 0, 1], "ldxr x1, [x2]"),
            (0xd50b_7420, [1, 0, 0], "dc zva, x0"),
            (0x4c82_7020, [0, 1, 1], "st1 {v0.16b}, [x1], x2"),
            (0xd400_0001, [0, 0, 0], "svc #0"),
        ] {
            let insn = decode(word).unwrap_or_else(|| panic!("{what}"));
            assert_eq!([0, 1, 2].map(|x| insn.reads(x)), reads, "{what}: {insn:?}");
        }
        assert_eq!([16, 17, 30].map(|x| decode(0xd503_211f).unwrap().reads(x)), [1, 1, 0], "pacia1716");
        assert_eq!([16, 17, 30].map(|x| decode(0xd503_233f).unwrap().reads(x)), [0, 0, 1], "paciasp");
        for (word, reads, writes, by, what) in [
            (0xd65f_03c0u32, 1, false, 30, "ret"),
            (0xd65f_0bff, 1, false, 30, "retaa"),
            (0xd63f_0020, 0, true, 1, "blr x1"),
            (0xd73f_0822, 0, true, 1, "blraa x1, x2"),
            (0xd63f_03c0, 1, true, 30, "blr x30"),
        ] {
            let insn = decode(word).unwrap_or_else(|| panic!("{what}"));
            assert_eq!((insn.reads(30), insn.writes(30), insn.jumps_by()), (reads, writes, Some(Reg(by))), "{what}");
        }
    }

    /// Each word with whether it writes X1 and X2, and X17 and X30, which only a call or a hint names without a field.
    #[test]
    fn an_instruction_writes_its_base_and_what_it_names_without_a_field() {
        for (word, writes, what) in [
            (0xf840_843fu32, [true, false, false, false], "ldr xzr, [x1], #8"),
            (0xf840_8c3f, [true, false, false, false], "ldr xzr, [x1, #8]!"),
            (0xf940_003f, [false; 4], "ldr xzr, [x1]"),
            (0xa8c1_7c3f, [true, false, false, false], "ldp xzr, xzr, [x1], #16"),
            (0xa8c1_7c22, [true, true, false, false], "ldp x2, xzr, [x1], #16"),
            (0xf820_0c3f, [true, false, false, false], "ldraa xzr, [x1, #0]!"),
            (0x4c82_7020, [true, false, false, false], "st1 {v0.16b}, [x1], x2"),
            (0x4c00_7020, [false; 4], "st1 {v0.16b}, [x1]"),
            (0x9400_0000, [false, false, false, true], "bl"),
            (0x1400_0000, [false; 4], "b"),
            (0xd63f_0020, [false, false, false, true], "blr x1"),
            (0xd61f_0020, [false; 4], "br x1"),
            (0xd503_20ff, [false, false, false, true], "xpaclri"),
            (0xd503_211f, [false, false, true, false], "pacia1716"),
            (0xd503_21df, [false, false, true, false], "autib1716"),
            (0xd503_233f, [false, false, false, true], "paciasp"),
            (0xd503_23bf, [false, false, false, true], "autiasp"),
            (0xd503_201f, [false; 4], "nop"),
            (0xd503_245f, [false; 4], "bti c"),
        ] {
            let insn = decode(word).unwrap_or_else(|| panic!("{what}"));
            assert_eq!([1, 2, 17, 30].map(|x| insn.writes(x)), writes, "{what}: {insn:?}");
        }
    }

    #[test]
    fn an_access_says_where_and_how_much() {
        let at = |word: u32| decode(word).unwrap().access();
        let load =
            Access { base: Reg(1), offset: 0, up: false, bytes: 8, store: false, kept: true, after: After::Same };
        let store = Access { store: true, ..load };
        for (word, access, what) in [
            (0xf940_0420u32, Some(Access { offset: 8, ..load }), "ldr x0, [x1, #8]"),
            (0xf85f_8020, Some(Access { offset: -8, ..load }), "ldur x0, [x1, #-8]"),
            (0x3dc0_0020, Some(Access { bytes: 16, ..load }), "ldr q0, [x1]"),
            (0xf85f_8c20, Some(Access { offset: -8, after: After::By(-8), ..load }), "ldr x0, [x1, #-8]!"),
            (0xf800_8420, Some(Access { after: After::By(8), ..store }), "str x0, [x1], #8"),
            (0xa900_0820, Some(Access { bytes: 16, ..store }), "stp x0, x2, [x1]"),
            (0xf862_6820, None, "ldr x0, [x1, x2]"),
            (0xf862_c820, None, "ldr x0, [x1, w2, sxtw]"),
            (0xf862_4820, Some(Access { up: true, ..load }), "ldr x0, [x1, w2, uxtw]"),
            (0xf862_5820, Some(Access { up: true, ..load }), "ldr x0, [x1, w2, uxtw #3]"),
            (0xf87f_6820, Some(load), "ldr x0, [x1, xzr]"),
            (0xf940_003f, Some(Access { kept: false, ..load }), "ldr xzr, [x1]"),
            (0xf840_843f, Some(Access { kept: false, after: After::By(8), ..load }), "ldr xzr, [x1], #8"),
            (0xf840_8421, Some(Access { after: After::Unknown, ..load }), "ldr x1, [x1], #8"),
            (0xf800_8421, Some(Access { after: After::By(8), ..store }), "str x1, [x1], #8"),
            (
                0xa8c1_7c3f,
                Some(Access { bytes: 16, kept: false, after: After::By(16), ..load }),
                "ldp xzr, xzr, [x1], #16",
            ),
            (0xa8c1_7c20, Some(Access { bytes: 16, after: After::By(16), ..load }), "ldp x0, xzr, [x1], #16"),
            (0xa8c1_0420, Some(Access { bytes: 16, after: After::Unknown, ..load }), "ldp x0, x1, [x1], #16"),
            (0xc85f_7c3f, Some(Access { kept: false, ..load }), "ldxr xzr, [x1]"),
            (0xf900_003f, Some(store), "str xzr, [x1]"),
            (0xf980_0020, None, "prfm pldl1keep, [x1]"),
            (0x5800_0040, None, "ldr x0, +8"),
            (0xc87f_0820, Some(Access { bytes: 16, ..load }), "ldxp x0, x2, [x1]"),
            (0xc8df_fc20, Some(load), "ldar x0, [x1]"),
            (0xc89f_fc20, Some(store), "stlr x0, [x1]"),
            (0xf820_0020, Some(store), "ldadd x0, x0, [x1]"),
            (0xd50b_7421, Some(Access { bytes: 64, ..store }), "dc zva, x1"),
            (0xd50b_7b21, None, "dc cvau, x1"),
            (0x4c9f_7020, Some(Access { bytes: 16, after: After::By(16), ..store }), "st1 {v0.16b}, [x1], #16"),
            (0x4c82_7020, Some(Access { bytes: 16, after: After::Unknown, ..store }), "st1 {v0.16b}, [x1], x2"),
        ] {
            assert_eq!(at(word), access, "{what}");
        }
    }
}
