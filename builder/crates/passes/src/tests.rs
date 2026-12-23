//! The passes on functions lowered from assembled instructions (none from the game).

use super::*;
use mir::{BinOp, BlockId, Dest, Edge, Function, Loc, Op, Space, Term, Type, Value};

const PC: u64 = 0x8000_0000;
const STR_X1_X0: u32 = 0xf900_0001; // str x1, [x0]
const STR_X2_X0_8: u32 = 0xf900_0402; // str x2, [x0, #8]
const STR_X1_X0_4096: u32 = 0xf908_0001; // str x1, [x0, #4096]
const ADD_X0_1: u32 = 0x9100_0400; // add x0, x0, #1
const STLR_X1_X0: u32 = 0xc89f_fc01; // stlr x1, [x0]
const STR_X1_SP: u32 = 0xf900_03e1; // str x1, [sp]

/// One block of these words (a `None` is a call), then a return.
fn lowered(words: &[Option<u32>]) -> Function {
    let mut f = Function::new(PC);
    let b = f.start;
    for (i, w) in words.iter().enumerate() {
        match w {
            Some(w) => {
                let insn = a64::decode(*w).expect("an instruction");
                sem::lower(&mut f, b, PC + 4 * i as u64, &insn).expect("lowered");
            }
            None => {
                f.push(b, Op::Call { target: PC + 0x1000 });
            }
        }
    }
    f.terminate(b, Term::Return);
    f
}

/// Each mark's size, in order.
fn marks(f: &Function) -> Vec<u32> {
    f.block(f.start)
        .insts
        .iter()
        .filter_map(|&v| match f.inst(v).op {
            Op::Mark { bytes, .. } => Some(bytes),
            _ => None,
        })
        .collect()
}

#[test]
fn stores_through_one_register_share_a_mark_over_their_span() {
    let mut f = lowered(&[Some(STR_X1_X0), Some(STR_X2_X0_8)]);
    assert_eq!(marks(&f), [8, 8]);
    let st = share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [16], "{f}");
    assert_eq!(st, MarkStats { stores: 2, groups: 1, grouped: 2, sunk: 0 });
}

#[test]
fn a_pair_s_store_shares_its_mark_with_the_others() {
    const STP_X1_X2_X0_16: u32 = 0xa901_0801; // stp x1, x2, [x0, #16]
    let mut f = lowered(&[Some(STR_X1_X0), Some(STP_X1_X2_X0_16)]);
    assert_eq!(marks(&f), [8, 16]);
    let st = share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [32], "{f}");
    assert_eq!(st, MarkStats { stores: 2, groups: 1, grouped: 2, sunk: 0 });
    // (an ordered store before the pair keeps its own mark, the pair alone keeps its own)
    let mut f = lowered(&[Some(STLR_X1_X0), Some(STP_X1_X2_X0_16)]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [8, 16], "{f}");
}

#[test]
fn a_pair_s_store_into_the_frame_drops_its_mark() {
    const SUB_SP_SP_64: u32 = 0xd101_03ff; // sub sp, sp, #64
    const ADD_X0_SP_16: u32 = 0x9100_43e0; // add x0, sp, #16
    const STP_X1_X2_X0: u32 = 0xa900_0801; // stp x1, x2, [x0]
    let mut f = lowered(&[Some(SUB_SP_SP_64), Some(ADD_X0_SP_16), Some(STP_X1_X2_X0)]);
    assert_eq!(marks(&f), [16]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert!(marks(&f).is_empty(), "the pair's mark in the block's own frame is left: {f}");
    // (its second store past the frame's end: the pair's whole span is checked, so it keeps its mark)
    const ADD_X0_SP_56: u32 = 0x9100_e3e0; // add x0, sp, #56
    let mut f = lowered(&[Some(SUB_SP_SP_64), Some(ADD_X0_SP_56), Some(STP_X1_X2_X0)]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [16], "the pair's mark past the frame's end is dropped: {f}");
}

#[test]
fn the_register_written_between_ends_the_group() {
    let mut f = lowered(&[Some(STR_X1_X0), Some(ADD_X0_1), Some(STR_X2_X0_8)]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [8, 8], "{f}");
}

#[test]
fn a_register_s_old_value_used_after_its_write_marks_from_itself() {
    // (x0's value A stored through, x0 written, its new value B stored through, then A again (forwarded, as `mov x1,
    // x0` before the write would leave it): A's stores share a mark from A, B's keeps its own; none from B covers A's)
    let mut f = Function::new(PC);
    let b = f.start;
    let store = |f: &mut Function, addr: mir::Value| {
        let x = f.push(b, Op::Get(Loc::X(1)));
        f.push(b, Op::Store { addr, value: x, space: mir::Space::Guest, order: None });
        f.push(b, Op::Mark { addr, bytes: 8 });
    };
    let a = f.push(b, Op::Get(Loc::X(0)));
    store(&mut f, a);
    let k = f.push(b, Op::Const { ty: Type::I64, value: 0x10_0000 });
    let moved = f.push(b, Op::Bin(BinOp::Add, a, k));
    f.push(b, Op::Set(Loc::X(0), moved));
    let bb = f.push(b, Op::Get(Loc::X(0)));
    store(&mut f, bb);
    let eight = f.push(b, Op::Const { ty: Type::I64, value: 8 });
    let a8 = f.push(b, Op::Bin(BinOp::Add, a, eight));
    store(&mut f, a8);
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    let bases: Vec<(mir::Value, u32)> = f
        .block(b)
        .insts
        .iter()
        .filter_map(|&v| match f.inst(v).op {
            Op::Mark { addr, bytes } => Some((addr, bytes)),
            _ => None,
        })
        .collect();
    assert!(bases.contains(&(a, 16)), "A's two stores share a mark from A: {f}");
    assert!(bases.contains(&(bb, 8)), "B's keeps its own: {f}");
    assert_eq!(bases.len(), 2, "{f}");
}

#[test]
fn a_call_between_ends_the_run() {
    let mut f = lowered(&[Some(STR_X1_X0), None, Some(STR_X2_X0_8)]);
    share_marks(&mut f);
    assert_eq!(marks(&f), [8, 8], "{f}");
}

#[test]
fn a_span_over_4_kb_keeps_its_marks() {
    let mut f = lowered(&[Some(STR_X1_X0), Some(STR_X1_X0_4096)]);
    share_marks(&mut f);
    assert_eq!(marks(&f), [8, 8], "{f}");
}

#[test]
fn atomic_stores_keep_their_own_marks_and_sp_stores_have_none() {
    let mut f = lowered(&[Some(STR_X1_X0), Some(STLR_X1_X0), Some(STR_X2_X0_8), Some(STR_X1_SP)]);
    share_marks(&mut f);
    f.verify().unwrap();
    // (the STLR ends the run: x0's first store alone before it, the third after)
    assert_eq!(marks(&f), [8, 8, 8], "{f}");
}

#[test]
fn the_shared_mark_goes_before_the_block_s_end_and_before_a_branch() {
    let mut f = lowered(&[Some(STR_X2_X0_8), Some(STR_X1_X0)]);
    share_marks(&mut f);
    f.verify().unwrap();
    let last = *f.block(f.start).insts.last().unwrap();
    assert!(matches!(f.inst(last).op, Op::Mark { bytes: 16, .. }), "{f}");
}

const ADDS_X0_X0_1: u32 = 0xb100_0400; // adds x0, x0, #1
const ADD_X1_X0_1: u32 = 0x9100_0401; // add x1, x0, #1

fn count(f: &Function, pred: impl Fn(&Op) -> bool) -> usize {
    f.blocks().map(|(_, b)| b.insts.iter().filter(|&&v| pred(&f.inst(v).op)).count()).sum()
}

#[test]
fn float_conditions_combine_only_dead_flags_from_one_comparison() {
    use mir::FPred;
    const FCMP_S1_S2: u32 = 0x1e22_2020; // fcmp s1, s2
    const CSET_X2_GE: u32 = 0x9a9f_b7e2; // cset x2, ge
    const CSET_X2_GT: u32 = 0x9a9f_d7e2; // cset x2, gt
    for (select, pred) in [(CSET_X2_GE, FPred::Oge), (CSET_X2_GT, FPred::Ogt)] {
        for live in [false, true] {
            let mut words = vec![Some(FCMP_S1_S2), Some(select)];
            if !live {
                words.push(Some(ADDS_X0_X0_1));
            }
            let mut f = lowered(&words);
            simplify(&mut f);
            f.verify().unwrap();
            assert_eq!(count(&f, |op| matches!(op, Op::FCmp(..))), if live { 3 } else { 1 }, "{f}");
            assert_eq!(count(&f, |op| matches!(op, Op::FCmp(p, ..) if *p == pred)), usize::from(!live), "{f}");
        }
    }

    // Keep the flag values themselves across each barrier, bypassing location forwarding.
    for case in 0..5 {
        let mut f = Function::new(PC);
        let b = f.start;
        let x = f.push(b, Op::Const { ty: Type::I32, value: 1 });
        let y = f.push(b, Op::Const { ty: Type::I32, value: 0 });
        let a = f.push(b, Op::Bitcast(Type::F32, x));
        let b0 = f.push(b, Op::Bitcast(Type::F32, y));
        let n = f.push(b, Op::FCmp(FPred::Olt, a, b0));
        let v = f.push(b, if case == 1 { Op::FCmp(FPred::Uno, b0, a) } else { Op::FCmp(FPred::Uno, a, b0) });
        match case {
            2 => {
                let x = f.push(b, Op::Const { ty: Type::I64, value: 1 << 24 });
                f.push(b, Op::Set(Loc::Fpcr, x));
            }
            3 => {
                f.push(b, Op::Call { target: PC + 0x1000 });
            }
            4 => f.as_written = true,
            _ => {}
        }
        let ge = f.push(b, Op::Cmp(mir::Pred::Eq, n, v));
        f.push(b, Op::Set(Loc::Flag(mir::Flag::Z), ge));
        f.terminate(b, Term::Return);
        simplify(&mut f);
        f.verify().unwrap();
        assert_eq!(count(&f, |op| matches!(op, Op::FCmp(FPred::Oge, ..))), usize::from(case == 0), "{f}");
    }
}

#[test]
fn a_signed_condition_of_a_compare_in_its_block_is_the_operands_compared() {
    const CMP_X0_X1: u32 = 0xeb01_001f; // cmp x0, x1
    const CSET_X2_GE: u32 = 0x9a9f_b7e2; // cset x2, ge
    let mut f = lowered(&[Some(CMP_X0_X1), Some(CSET_X2_GE)]);
    simplify(&mut f);
    f.verify().unwrap();
    let sge = |f: &Function| {
        count(f, |op| match *op {
            Op::Cmp(mir::Pred::Sge, a, b) => {
                matches!(f.inst(a).op, Op::Get(mir::Loc::X(0))) && matches!(f.inst(b).op, Op::Get(mir::Loc::X(1)))
            }
            _ => false,
        })
    };
    assert_eq!(sge(&f), 1, "{f}");
    // (a CCMP's flags are chosen by its condition: a GE of the CMP's before it, then its own)
    let mut f = lowered(&[Some(CMP_X0_X1), Some(CCMP_X0_X1_EQ | 0xa000), Some(CSET_X2_GE)]);
    simplify(&mut f);
    f.verify().unwrap();
    assert_eq!(sge(&f), 2, "{f}");
    // (the identity itself, for every pair of 8-bit operands: N == V of a - b is a >= b, signed; of a + k, a >= -k
    // but for the smallest k)
    for a in i8::MIN..=i8::MAX {
        for b in i8::MIN..=i8::MAX {
            let r = a.wrapping_sub(b);
            let (n, v) = (r < 0, (a ^ r) & (!b ^ r) < 0);
            assert_eq!(n == v, a >= b, "{a} - {b}");
            let r = a.wrapping_add(b);
            let (n, v) = (r < 0, (a ^ r) & (b ^ r) < 0);
            if b != i8::MIN {
                assert_eq!(n == v, a >= -b, "{a} + {b}");
            }
        }
    }
}

#[test]
fn a_signed_condition_of_a_cmn_of_a_constant_is_the_operand_compared_with_its_negation() {
    const CMN_X0_1: u32 = 0xb100_041f; // cmn x0, #1 (cmp x0, #-1)
    const CMN_W0_1: u32 = 0x3100_041f; // cmn w0, #1
    const CMN_X0_X1: u32 = 0xab01_001f; // cmn x0, x1
    const CSET_X2_GE: u32 = 0x9a9f_b7e2; // cset x2, ge
    const CSET_X2_LT: u32 = 0x9a9f_a7e2; // cset x2, lt
    for (cmn, ty) in [(CMN_X0_1, mir::Type::I64), (CMN_W0_1, mir::Type::I32)] {
        for cset in [CSET_X2_GE, CSET_X2_LT] {
            let mut f = lowered(&[Some(cmn), Some(cset)]);
            simplify(&mut f);
            f.verify().unwrap();
            let minus_one = |v: mir::Value| f.inst(v).op == Op::Const { ty, value: ty.mask() };
            let sge = count(&f, |op| matches!(*op, Op::Cmp(mir::Pred::Sge, _, k) if minus_one(k)));
            assert_eq!(sge, 1, "{f}");
        }
    }
    // (a register's negation may wrap: its GE stays the flags' formula)
    let mut f = lowered(&[Some(CMN_X0_X1), Some(CSET_X2_GE)]);
    simplify(&mut f);
    f.verify().unwrap();
    assert_eq!(count(&f, |op| matches!(op, Op::Cmp(mir::Pred::Sge, ..))), 0, "{f}");
}

// (each with its nzcv in the low four bits, and its condition in the four from bit 12)
const CCMP_X0_X1_EQ: u32 = 0xfa41_0000; // ccmp x0, x1, #0, eq
const CCMP_W0_W1_EQ: u32 = 0x7a41_0000; // ccmp w0, w1, #0, eq
const FCCMP_S1_S2_EQ: u32 = 0x1e22_0420; // fccmp s1, s2, #0, eq
const FCCMP_D1_D2_EQ: u32 = 0x1e62_0420; // fccmp d1, d2, #0, eq
/// `cset x2, <condition>` of each signed condition, and whether it holds of N, Z and V.
type Signed = (u32, fn(bool, bool, bool) -> bool);
const SIGNED: [Signed; 4] = [
    (0x9a9f_b7e2, |n, _, v| n == v),       // ge
    (0x9a9f_a7e2, |n, _, v| n != v),       // lt
    (0x9a9f_d7e2, |n, z, v| n == v && !z), // gt
    (0x9a9f_c7e2, |n, z, v| n != v || z),  // le
];

/// X2 after `f`, one block of plain integer operations and float compares, from these locations (any other is 0).
fn x2_after(f: &Function, start: &[(Loc, u128)]) -> u64 {
    use mir::{Cast, FPred, Pred, UnOp};
    let mut state: std::collections::HashMap<Loc, u128> = start.iter().copied().collect();
    let mut values: std::collections::HashMap<Value, u128> = std::collections::HashMap::new();
    for &at in &f.block(f.start).insts {
        let signed = |v: Value| {
            let above = 128 - f.ty(v).unwrap().bits();
            ((values[&v] << above) as i128) >> above
        };
        let float = |v: Value| match f.ty(v).unwrap() {
            Type::F32 => f64::from(f32::from_bits(values[&v] as u32)),
            Type::F64 => f64::from_bits(values[&v] as u64),
            ty => unreachable!("{ty}"),
        };
        let value = match f.inst(at).op {
            Op::Get(loc) => state.get(&loc).copied().unwrap_or(0),
            Op::Set(loc, v) => {
                state.insert(loc, values[&v]);
                continue;
            }
            Op::Const { value, .. } => value,
            Op::Bin(op, a, b) => {
                let (a, b) = (values[&a], values[&b]);
                match op {
                    BinOp::Add => a.wrapping_add(b),
                    BinOp::Sub => a.wrapping_sub(b),
                    BinOp::And => a & b,
                    BinOp::Or => a | b,
                    BinOp::Xor => a ^ b,
                    BinOp::LShr => a >> b,
                    _ => unreachable!("{op:?}"),
                }
            }
            Op::Un(UnOp::Not, a) => !values[&a],
            Op::Cmp(pred, a, b) => {
                let ((a, b), (sa, sb)) = ((values[&a], values[&b]), (signed(a), signed(b)));
                u128::from(match pred {
                    Pred::Eq => a == b,
                    Pred::Ne => a != b,
                    Pred::Ult => a < b,
                    Pred::Ule => a <= b,
                    Pred::Ugt => a > b,
                    Pred::Uge => a >= b,
                    Pred::Slt => sa < sb,
                    Pred::Sle => sa <= sb,
                    Pred::Sgt => sa > sb,
                    Pred::Sge => sa >= sb,
                })
            }
            Op::FCmp(pred, a, b) => {
                let (a, b) = (float(a), float(b));
                u128::from(match pred {
                    FPred::Oeq => a == b,
                    FPred::Ogt => a > b,
                    FPred::Oge => a >= b,
                    FPred::Olt => a < b,
                    FPred::Ole => a <= b,
                    FPred::Uno => a.is_nan() || b.is_nan(),
                })
            }
            Op::Select(c, a, b) => values[if values[&c] == 1 { &a } else { &b }],
            Op::Cast(Cast::Sext, _, a) => signed(a) as u128,
            Op::Cast(_, _, a) | Op::Bitcast(_, a) => values[&a],
            Op::Extract(a, i) => values[&a] >> (u32::from(i) * f.ty(at).unwrap().bits()),
            ref op => unreachable!("{op:?}"),
        };
        values.insert(at, value & f.ty(at).unwrap().mask());
    }
    state[&Loc::X(2)] as u64
}

/// `words` lowered, their flags forwarded, and the V that a condition compares with N chosen by another condition (C)
/// than N is.
fn with_another_condition(words: &[u32]) -> Function {
    let mut f = Function::new(PC);
    let b = f.start;
    let other = f.push(b, Op::Get(Loc::Flag(mir::Flag::C)));
    for (i, &w) in words.iter().enumerate() {
        sem::lower(&mut f, b, PC + 4 * i as u64, &a64::decode(w).unwrap()).unwrap();
    }
    f.terminate(b, Term::Return);
    forward(&mut f);
    let v = f.block(b).insts.iter().find_map(|&v| match f.inst(v).op {
        Op::Cmp(mir::Pred::Eq, n, v) if matches!(f.inst(n).op, Op::Select(..)) => Some(v),
        _ => None,
    });
    let v = v.expect("N compared with V");
    let Op::Select(_, holds, given) = f.inst(v).op else { panic!("V is chosen: {f}") };
    *f.op_mut(v) = Op::Select(other, holds, given);
    f.verify().unwrap();
    f
}

#[test]
fn a_signed_condition_of_a_ccmp_is_its_operands_compared_or_what_its_nzcv_gives() {
    let zf = Loc::Flag(mir::Flag::Z);
    for (ccmp, bits) in [(CCMP_X0_X1_EQ, 64), (CCMP_W0_W1_EQ, 32)] {
        let min = i64::MIN >> (64 - bits);
        let edges = [0, 1, -1, min, !min];
        for nzcv in 0..16 {
            for (cset, holds) in SIGNED {
                let before = lowered(&[Some(ccmp | nzcv), Some(cset)]);
                let mut f = before.clone();
                simplify(&mut f);
                f.verify().unwrap();
                assert_eq!(count(&f, |op| matches!(op, Op::Cmp(mir::Pred::Sge, ..))), 1, "{f}");
                let given = holds(nzcv & 8 != 0, nzcv & 4 != 0, nzcv & 1 != 0);
                for (a, b) in edges.iter().flat_map(|&a| edges.map(|b| (a, b))) {
                    // (N and V of `a - b` without wrapping: its sign, and none)
                    let compared = holds(a < b, a == b, false);
                    for (z, want) in [(1, compared), (0, given)] {
                        let start = [(Loc::X(0), a as u64 as u128), (Loc::X(1), b as u64 as u128), (zf, z)];
                        let got = [&before, &f].map(|f| x2_after(f, &start));
                        assert_eq!(got, [u64::from(want); 2], "{a} {b} #{nzcv} z={z} {cset:x}:\n{f}");
                    }
                }
            }
        }
        // (N and V chosen by two conditions: no one choice is the same)
        let mut f = with_another_condition(&[ccmp, SIGNED[0].0]);
        simplify(&mut f);
        f.verify().unwrap();
        assert_eq!(count(&f, |op| matches!(op, Op::Cmp(mir::Pred::Sge, ..))), 0, "{f}");
    }
}

#[test]
fn a_signed_condition_of_a_ccmn_of_the_smallest_constant_stays_the_flags_formula() {
    const CCMN_X0_3_EQ: u32 = 0xba43_0800; // ccmn x0, #3, #0, eq
    const CCMN_W0_3_EQ: u32 = 0x3a43_0800; // ccmn w0, #3, #0, eq
    for (ccmn, ty) in [(CCMN_X0_3_EQ, Type::I64), (CCMN_W0_3_EQ, Type::I32)] {
        for smallest in [false, true] {
            // (no immediate of a CCMN is its type's smallest value: put in its place)
            let mut before = lowered(&[Some(ccmn), Some(SIGNED[0].0)]);
            let k = if smallest { 1u128 << (ty.bits() - 1) } else { 3 };
            let three = before.block(before.start).insts.iter().copied();
            let three = three.filter(|&v| before.inst(v).op == Op::Const { ty, value: 3 }).collect::<Vec<_>>();
            let [three] = three[..] else { panic!("one constant 3: {before}") };
            *before.op_mut(three) = Op::Const { ty, value: k };
            let mut f = before.clone();
            simplify(&mut f);
            f.verify().unwrap();
            let negated = |v: Value| f.inst(v).op == Op::Const { ty, value: k.wrapping_neg() & ty.mask() };
            let sge = count(&f, |op| matches!(*op, Op::Cmp(mir::Pred::Sge, _, b) if negated(b)));
            assert_eq!(sge, usize::from(!smallest), "{f}");
            let sign = 128 - ty.bits();
            let signed = |v: u128| ((v << sign) as i128) >> sign;
            for a in [0, 1, u128::from(u64::MAX), 1u128 << (ty.bits() - 1), (1u128 << (ty.bits() - 1)) - 1] {
                let start = [(Loc::X(0), a), (Loc::Flag(mir::Flag::Z), 1)];
                let want = u64::from(signed(a) + signed(k) >= 0);
                assert_eq!([&before, &f].map(|f| x2_after(f, &start)), [want; 2], "{a:#x} + {k:#x}:\n{f}");
            }
        }
    }
}

#[test]
fn a_float_condition_of_an_fccmp_is_one_ordered_compare_or_what_its_nzcv_gives() {
    use mir::FPred;
    const MSR_FPCR_X3: u32 = 0xd51b_4403; // msr fpcr, x3
    let ordered = |f: &Function| count(f, |op| matches!(op, Op::FCmp(FPred::Oge | FPred::Ogt, ..)));
    let compares = |f: &Function| count(f, |op| matches!(op, Op::FCmp(..)));
    let edges = [0.0, -0.0, 1.0, -1.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, f32::MIN_POSITIVE];
    for (fccmp, double) in [(FCCMP_S1_S2_EQ, false), (FCCMP_D1_D2_EQ, true)] {
        let bits = |x: f32| u128::from(if double { f64::from(x).to_bits() } else { u64::from(x.to_bits()) });
        for (at, (cset, holds)) in SIGNED.into_iter().enumerate() {
            for nzcv in 0..16 {
                // (the ADDS writes the flags again: only the condition reads the FCCMP's)
                let before = lowered(&[Some(fccmp | nzcv), Some(cset), Some(ADDS_X0_X0_1)]);
                let mut f = before.clone();
                simplify(&mut f);
                f.verify().unwrap();
                let pred = if at < 2 { FPred::Oge } else { FPred::Ogt };
                assert_eq!(compares(&f), 1, "{f}");
                assert_eq!(count(&f, |op| matches!(op, Op::FCmp(p, ..) if *p == pred)), 1, "{f}");
                let given = holds(nzcv & 8 != 0, nzcv & 4 != 0, nzcv & 1 != 0);
                for (a, b) in edges.iter().flat_map(|&a| edges.map(|b| (a, b))) {
                    let compared = holds(a < b, a == b, a.is_nan() || b.is_nan());
                    for (z, want) in [(1, compared), (0, given)] {
                        let start = [(Loc::V(1), bits(a)), (Loc::V(2), bits(b)), (Loc::Flag(mir::Flag::Z), z)];
                        let got = [&before, &f].map(|f| x2_after(f, &start));
                        assert_eq!(got, [u64::from(want); 2], "{a} {b} #{nzcv} z={z} {cset:x}:\n{f}");
                    }
                }
            }
            // (an FPCR write in the block, or the flags read after it: the compares stay)
            let kept: [&[u32]; 2] = [&[fccmp, MSR_FPCR_X3, cset, ADDS_X0_X0_1], &[fccmp, cset]];
            for words in kept {
                let mut f = lowered(&words.iter().copied().map(Some).collect::<Vec<_>>());
                simplify(&mut f);
                f.verify().unwrap();
                assert!(ordered(&f) == 0 && compares(&f) > 1, "{f}");
            }
            // (and N and V chosen by two conditions)
            let mut f = with_another_condition(&[fccmp, cset, ADDS_X0_X0_1]);
            simplify(&mut f);
            f.verify().unwrap();
            assert_eq!(ordered(&f), 0, "{f}");
        }
    }
}

#[test]
fn polls_stay_on_the_edges_of_cycles_alone() {
    // b0 -> b1 -> b2 -> b1 (a loop), b1 -> b3 -> b1 too (a second way round), b2 -> b4 -> b2 polled but b4 also only
    // reached from b2 and back: a cycle; b0 -> b5 -> b0's successor b1 polled (a cold block after the code, back to it:
    // no way round); b6 polls itself
    let mut f = Function::new(PC);
    let b: Vec<_> = std::iter::once(f.start).chain((1..7).map(|i| f.add_block(PC + 4 * i))).collect();
    let e = |t: usize, poll: bool| Edge::new(Dest::Block(b[t]), poll);
    let c = f.push(b[0], Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(b[0], Term::Branch { cond: c, then: e(1, false), otherwise: e(5, false) });
    let c = f.push(b[1], Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(b[1], Term::Branch { cond: c, then: e(2, false), otherwise: e(3, false) });
    let c = f.push(b[2], Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(b[2], Term::Branch { cond: c, then: e(1, true), otherwise: e(4, false) });
    f.terminate(b[3], Term::Jump(e(1, true)));
    let c = f.push(b[4], Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(b[4], Term::Branch { cond: c, then: e(2, true), otherwise: e(6, false) });
    f.terminate(b[5], Term::Jump(e(1, true)));
    let c = f.push(b[6], Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(b[6], Term::Branch { cond: c, then: e(6, true), otherwise: Edge::new(Dest::BadTarget(0), false) });
    f.verify().unwrap();
    polls_on_cycles(&mut f);
    let polled = |f: &Function| {
        let mut p: Vec<(usize, usize)> = f
            .blocks()
            .flat_map(|(from, blk)| {
                blk.term.as_ref().unwrap().edges().into_iter().filter_map(move |e| match e.to {
                    Dest::Block(t) if e.poll => Some((from.0 as usize, t.0 as usize)),
                    _ => None,
                })
            })
            .collect();
        p.sort();
        p
    };
    assert_eq!(polled(&f), [(2, 1), (3, 1), (4, 2), (6, 6)], "{f}");
}

/// A walk through `f`, taking way `ways[i]` out of its `i`th block: the marks it made, and each store whose bytes no mark
/// after it covers before the state leaves (a call, an edge that polls, the way out) or the walk is back at its block.
fn walked(f: &Function, ways: &[usize]) -> (usize, Vec<(u64, u64, BlockId)>) {
    let mut regs: Vec<u64> = (0..31).map(|r| r * 0x10_0000).collect();
    let mut values = std::collections::HashMap::new();
    let (mut b, mut loads, mut made) = (f.start, 0, 0);
    let mut open: Vec<(u64, u64, BlockId)> = Vec::new();
    let mut missed = Vec::new();
    for way in ways {
        missed.extend(open.extract_if(.., |s| s.2 == b));
        for &v in &f.block(b).insts {
            let value = match f.inst(v).op {
                Op::Get(Loc::X(r)) => regs[usize::from(r)],
                Op::Get(_) => 0,
                Op::Set(Loc::X(r), x) => {
                    regs[usize::from(r)] = values[&x];
                    0
                }
                Op::Const { value, .. } => value as u64,
                Op::Bin(BinOp::Add, x, y) => values[&x].wrapping_add(values[&y]),
                Op::Bin(BinOp::USubSat, x, y) => values[&x].saturating_sub(values[&y]),
                Op::Load { .. } => {
                    loads += 1;
                    0x1_0000_0000 + loads * 0x10_0000
                }
                Op::Store { addr, .. } => {
                    open.push((values[&addr], values[&addr] + 8, b));
                    0
                }
                Op::Mark { addr, bytes } => {
                    let (lo, hi) = (values[&addr], values[&addr] + u64::from(bytes));
                    assert!(hi - lo <= 4096, "{f}");
                    open.retain(|s| s.0 < lo || s.1 > hi);
                    made += 1;
                    0
                }
                Op::Call { .. } => {
                    missed.append(&mut open);
                    0
                }
                ref op => unreachable!("{op:?}"),
            };
            values.insert(v, value);
        }
        // (a jump table's last way is out: an address it does not hold)
        let term = f.block(b).term.as_ref().unwrap();
        let edges = term.edges();
        let ways = edges.len() + usize::from(!matches!(term, Term::Jump(_) | Term::Branch { .. }));
        let Some(e) = edges.get(way % ways) else {
            missed.append(&mut open);
            break;
        };
        if e.poll {
            missed.append(&mut open);
        }
        let Dest::Block(to) = e.to else { unreachable!() };
        b = to;
    }
    (made, missed)
}

#[test]
fn a_wider_mark_starts_at_no_address_below_guest_memory() {
    // (one way stores at x0-8, the other does not, both go on to a store at x0: with x0 = 0 the wider mark starts at 0,
    // not at -8, which is no address of guest memory, the bitmap's index of it past its end)
    let mut f = Function::new(PC);
    let [low, join] = [4, 8].map(|k| f.add_block(PC + k));
    let edge = |b: BlockId| Edge::new(Dest::Block(b), false);
    let cond = f.push(f.start, Op::Get(Loc::Flag(mir::Flag::Z)));
    f.terminate(f.start, Term::Branch { cond, then: edge(low), otherwise: edge(join) });
    for (b, k) in [(low, -8i64), (join, 0)] {
        let base = f.push(b, Op::Get(Loc::X(0)));
        let k = f.push(b, Op::Const { ty: Type::I64, value: u128::from(k as u64) });
        let addr = f.push(b, Op::Bin(BinOp::Add, base, k));
        f.push(b, Op::Store { addr, value: k, space: Space::Guest, order: None });
        f.push(b, Op::Mark { addr, bytes: 8 });
    }
    f.terminate(low, Term::Jump(edge(join)));
    f.terminate(join, Term::Return);
    assert_eq!(share_marks(&mut f).sunk, 1, "{f}");
    f.verify().unwrap();
    let marks: Vec<(Value, u32)> = f
        .blocks()
        .flat_map(|(_, b)| b.insts.clone())
        .filter_map(|v| if let Op::Mark { addr, bytes } = f.inst(v).op { Some((addr, bytes)) } else { None })
        .collect();
    let [(addr, 16)] = marks[..] else { panic!("one mark of 16 bytes: {f}") };
    let constant =
        |v: Value| if let Op::Const { value, .. } = f.inst(v).op { value as u64 as i64 } else { panic!("{f}") };
    // (the mark's address for a value of x0)
    let start = |x0: u64| {
        let Op::Bin(BinOp::USubSat, stored, less) = f.inst(addr).op else { panic!("{f}") };
        let Op::Bin(BinOp::Add, base, k) = f.inst(stored).op else { panic!("{f}") };
        assert!(matches!(f.inst(base).op, Op::Get(Loc::X(0))), "{f}");
        x0.wrapping_add_signed(constant(k)).saturating_sub(constant(less) as u64)
    };
    assert_eq!((start(0x1000), start(8), start(4), start(0)), (0xff8, 0, 0, 0));
}

#[test]
fn marks_move_past_branches_to_one_made_anyway() {
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let (mut sunk, mut fewer) = (0, 0);
    for round in 0..3000 {
        let mut f = Function::new(PC);
        let n = 2 + random(7);
        let b: Vec<_> = std::iter::once(f.start).chain((1..n).map(|i| f.add_block(PC + 4 * i as u64))).collect();
        for (i, &at) in b.iter().enumerate() {
            for _ in 0..random(4) {
                let reg = Loc::X(random(2) as u8);
                match random(8) {
                    0 => _ = f.push(at, Op::Call { target: PC + 0x1000 }),
                    1 => {
                        let addr = f.push(at, Op::Get(reg));
                        let next = f.push(at, Op::Load { ty: Type::I64, addr, order: None });
                        f.push(at, Op::Set(reg, next));
                    }
                    _ => {
                        let base = f.push(at, Op::Get(reg));
                        let k = f.push(at, Op::Const { ty: Type::I64, value: [0, 8, 64, 2000, 4080, 5000][random(6)] });
                        let addr = f.push(at, Op::Bin(BinOp::Add, base, k));
                        f.push(at, Op::Store { addr, value: k, space: Space::Guest, order: None });
                        f.push(at, Op::Mark { addr, bytes: 8 });
                    }
                }
            }
            // (mostly ahead, sometimes back; without polls not to itself: a mark that stays the same round such a loop
            // is made after it)
            let mut to = || {
                let t = if random(6) == 0 { random(n) } else { (i + 1 + random(2)).min(n - 1) };
                let t = if t == i && round % 2 == 1 { (i + 1) % n } else { t };
                // (and some that close no loop poll, as a jump to a lower address does)
                Edge::new(Dest::Block(b[t]), round % 4 == 3 && random(4) == 0)
            };
            let (then, otherwise) = (to(), to());
            let term = match random(5) {
                _ if i == n - 1 => Term::Return,
                0 | 1 => Term::Jump(then),
                2 if i % 3 == 0 => {
                    let value = f.push(at, Op::Get(Loc::X(9)));
                    Term::Switch { value, cases: vec![(PC, then), (PC + 4, otherwise)] }
                }
                _ => {
                    let cond = f.push(at, Op::Get(Loc::Flag(mir::Flag::Z)));
                    Term::Branch { cond, then, otherwise }
                }
            };
            f.terminate(at, term);
        }
        if round % 2 == 0 {
            polls_on_cycles(&mut f);
        }
        let before = f.clone();
        let stats = share_marks(&mut f);
        f.verify().unwrap();
        sunk += stats.sunk;
        for _ in 0..40 {
            let ways: Vec<usize> = (0..12).map(|_| random(6)).collect();
            let ((was, none), (is, missed)) = (walked(&before, &ways), walked(&f, &ways));
            assert_eq!((none, missed), (vec![], vec![]), "{ways:?}\n{before}\n{f}");
            assert!(is <= was, "{is} marks for {was}: {ways:?}\n{before}\n{f}");
            fewer += usize::from(is < was);
        }
    }
    assert!(sunk > 1000 && fewer > 10000, "{sunk} {fewer}");
}

#[test]
fn every_cycle_polls_and_a_jump_back_inside_a_loop_does_not() {
    let polled = |succs: &[Vec<usize>]| {
        let mut f = Function::new(PC);
        let b: Vec<_> =
            std::iter::once(f.start).chain((1..succs.len()).map(|i| f.add_block(PC + 4 * i as u64))).collect();
        for (from, to) in succs.iter().enumerate() {
            // (as the lifter has them: each edge back polls)
            let e = |t: usize| Edge::new(Dest::Block(b[t]), t <= from);
            let cond = f.push(b[from], Op::Get(Loc::Flag(mir::Flag::Z)));
            f.terminate(
                b[from],
                match to[..] {
                    [] => Term::Return,
                    [t] => Term::Jump(e(t)),
                    _ => Term::Branch { cond, then: e(to[0]), otherwise: e(to[1]) },
                },
            );
        }
        polls_on_cycles(&mut f);
        f.verify().unwrap();
        let edges =
            |(from, blk): (mir::BlockId, &mir::Block)| {
                let edges = blk.term.as_ref().unwrap().edges().into_iter();
                edges
                    .map(|e| {
                        if let Dest::Block(t) = e.to { (from.0 as usize, t.0 as usize, e.poll) } else { unreachable!() }
                    })
                    .collect::<Vec<_>>()
            };
        f.blocks().flat_map(edges).filter(|e| e.2).map(|e| (e.0, e.1)).collect::<Vec<_>>()
    };
    // (b1 to b3 a loop, b5 its cold block, placed after it, which goes back into its middle; and one entered twice)
    assert_eq!(polled(&[vec![1], vec![2, 5], vec![3], vec![1, 4], vec![], vec![2]]), [(3, 1)]);
    assert_eq!(polled(&[vec![1, 2], vec![2], vec![1]]).len(), 1);
    // (any graph: with the edges that poll taken out no way comes round, and each of them is on a way round)
    let mut seed = 1u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for _ in 0..500 {
        let n = 1 + random(9);
        let succs: Vec<Vec<usize>> = (0..n).map(|_| (0..random(3)).map(|_| random(n)).collect()).collect();
        let polls = polled(&succs);
        let reaches = |from: usize, to: usize, all: bool| {
            let (mut met, mut work) = (vec![false; n], vec![from]);
            while let Some(b) = work.pop() {
                for &s in succs[b].iter().filter(|&&s| all || !polls.contains(&(b, s))) {
                    if !std::mem::replace(&mut met[s], true) {
                        work.push(s);
                    }
                }
            }
            met[to]
        };
        assert!((0..n).all(|b| !reaches(b, b, false)), "{succs:?}: {polls:?}");
        assert!(polls.iter().all(|&(from, to)| from == to || reaches(to, from, true)), "{succs:?}: {polls:?}");
    }
}

#[test]
fn a_tail_call_polls_when_it_goes_to_an_entry_at_or_below_the_functions_own() {
    // (functions that tail-call each other round: one of the calls goes down, so every round polls)
    for (to, want) in [(PC - 4, true), (PC, true), (PC + 4, false)] {
        let mut f = Function::new(PC);
        f.terminate(f.start, Term::Jump(Edge::new(Dest::Tail(to), false)));
        polls_on_cycles(&mut f);
        f.verify().unwrap();
        let poll = f.blocks().next().unwrap().1.term.as_ref().unwrap().edges()[0].poll;
        assert_eq!(poll, want, "{f}");
    }
}

#[test]
fn a_location_read_after_its_write_is_the_written_value() {
    let mut f = lowered(&[Some(ADD_X0_1), Some(ADD_X1_X0_1)]);
    assert_eq!(count(&f, |op| matches!(op, Op::Get(mir::Loc::X(0)))), 2);
    let n = forward(&mut f);
    f.verify().unwrap();
    assert_eq!(n, 1, "{f}");
    assert_eq!(count(&f, |op| matches!(op, Op::Get(mir::Loc::X(0)))), 1, "{f}");
}

#[test]
fn the_jump_keeps_its_operands_when_another_use_dies() {
    let mut f = Function::new(PC);
    let b = f.start;
    let unused = f.push(b, Op::Get(Loc::X(1)));
    let x = f.push(b, Op::Get(Loc::X(0)));
    let target = f.push(b, Op::Bin(BinOp::Add, x, x));
    f.push(b, Op::Bin(BinOp::Add, target, unused));
    f.terminate(b, Term::IndirectJump(target));

    assert_eq!(dead_values(&mut f), 2);
    f.verify().unwrap();
    assert_eq!(f.block(b).insts, [x, target]);
    // The target's index now falls outside the remaining instruction count.
    assert_eq!(dead_values(&mut f), 0);

    *f.term_mut(b).unwrap() = Term::IndirectJump(Value(u32::MAX));
    simplify(&mut f);
    assert!(f.verify().unwrap_err().what.contains("no instruction of this function"));
}

#[test]
fn flags_written_again_before_any_read_are_dead() {
    let mut f = lowered(&[Some(ADDS_X0_X0_1), Some(ADDS_X0_X0_1)]);
    let st = simplify(&mut f);
    f.verify().unwrap();
    // (the first ADDS's four flags and its X0 are written again before anything reads them; the second's leave by
    // the return)
    assert_eq!(st.dead_writes, 5, "{f}");
    assert_eq!(count(&f, |op| matches!(op, Op::Set(mir::Loc::Flag(_), _))), 4, "{f}");
}

#[test]
fn a_call_reads_every_location() {
    let mut f = lowered(&[Some(ADDS_X0_X0_1), None, Some(ADDS_X0_X0_1)]);
    let st = simplify(&mut f);
    f.verify().unwrap();
    assert_eq!(st.dead_writes, 0, "{f}");
    assert_eq!(st.forwarded, 0, "{f}");
}

#[test]
fn a_write_read_in_another_block_lives() {
    // b0: adds x0, x0, #1; jump b1.  b1: x1 = x0 + 1; adds; return
    let mut f = Function::new(PC);
    let b0 = f.start;
    let b1 = f.add_block(PC + 4);
    sem::lower(&mut f, b0, PC, &a64::decode(ADDS_X0_X0_1).unwrap()).unwrap();
    f.terminate(b0, Term::Jump(mir::Edge::new(mir::Dest::Block(b1), false)));
    sem::lower(&mut f, b1, PC + 4, &a64::decode(ADD_X1_X0_1).unwrap()).unwrap();
    sem::lower(&mut f, b1, PC + 8, &a64::decode(ADDS_X0_X0_1).unwrap()).unwrap();
    f.terminate(b1, Term::Return);
    let st = simplify(&mut f);
    f.verify().unwrap();
    // (b0's X0 is read in b1; its flags are written again there before any read)
    assert_eq!(st.dead_writes, 4, "{f}");
    assert_eq!(count(&f, |op| matches!(op, Op::Set(mir::Loc::X(0), _))), 2, "{f}");
}

const FADD_S0_S1_S2: u32 = 0x1e22_2820; // fadd s0, s1, s2
const FMUL_S3_S0_S2: u32 = 0x1e22_0803; // fmul s3, s0, s2

#[test]
fn the_fpcr_and_register_reads_of_float_instructions_are_shared() {
    let mut f = lowered(&[Some(FADD_S0_S1_S2), Some(FMUL_S3_S0_S2)]);
    let checked =
        |f: &Function| f.block(f.start).insts.iter().filter(|&&v| matches!(f.inst(v).op, Op::Checked { .. })).count();
    let st = simplify(&mut f);
    f.verify().unwrap();
    assert!(st.shared > 0, "{st:?}");
    assert_eq!(checked(&f), 2, "{f}");
    // (one FPCR read for both instructions' helpers, and V2's lane read once: forwarded, then shared)
    let count =
        |f: &Function, want: fn(&Op) -> bool| f.block(f.start).insts.iter().filter(|&&v| want(&f.inst(v).op)).count();
    assert_eq!(count(&f, |op| matches!(op, Op::Get(mir::Loc::Fpcr))), 1, "{f}");
    assert_eq!(count(&f, |op| matches!(op, Op::Get(mir::Loc::V(2)))), 1, "{f}");
    assert_eq!(f.helpers().count(), 2, "{f}");
}

#[test]
fn a_float_instruction_does_not_end_a_run_of_marks() {
    let mut f = lowered(&[Some(STR_X1_X0), Some(FADD_S0_S1_S2), Some(STR_X2_X0_8)]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [16], "{f}");
}

/// A chain of `n` blocks, each setting X0 and going to the next, the last one returning; the third goes back to the
/// first (a loop).
fn chain(n: u32) -> Function {
    let mut f = Function::new(0x8000_0000);
    let blocks: Vec<mir::BlockId> =
        (0..n).map(|i| if i == 0 { f.start } else { f.add_block(0x8000_0000 + 4 * u64::from(i)) }).collect();
    for (i, &b) in blocks.iter().enumerate() {
        let k = f.push(b, Op::Const { ty: mir::Type::I64, value: i as u128 });
        f.push(b, Op::Set(mir::Loc::X(0), k));
        let term = match blocks.get(i + 1) {
            Some(&next) if i == 2 => {
                let z = f.push(b, Op::Get(mir::Loc::Flag(mir::Flag::Z)));
                let back = mir::Edge::new(mir::Dest::Block(blocks[0]), true);
                Term::Branch { cond: z, then: back, otherwise: mir::Edge::new(mir::Dest::Block(next), false) }
            }
            Some(&next) => Term::Jump(mir::Edge::new(mir::Dest::Block(next), false)),
            None => Term::Return,
        };
        f.terminate(b, term);
    }
    f.verify().unwrap();
    f
}

#[test]
fn only_keep_a_hot_function_whole_when_the_cuts_cost_half_a_piece() {
    // At 120 there are two crossings, costing 80. At 186 only one. Cost 304 is twice 152.
    let f = chain(101);
    assert_eq!(cost(&f), 304);
    let two = SplitOptions { over: 152, piece: 120 };
    assert_eq!(split(f.clone(), two).len(), 4);
    assert_eq!(split_for_unit(f.clone(), two, true), vec![f.clone()]);
    assert_eq!(split_for_unit(f.clone(), SplitOptions { piece: 186, ..two }, true).len(), 3);
    assert_eq!(split_for_unit(f, SplitOptions { over: 151, ..two }, true).len(), 4);
}

#[test]
fn a_small_function_is_not_split() {
    let f = chain(8);
    assert_eq!(split(f.clone(), SplitOptions::default()), vec![f]);
}

#[test]
fn a_split_function_is_a_trampoline_and_pieces_that_go_to_each_other() {
    let f = chain(12);
    let pieces = split(f, SplitOptions { over: 1, piece: 9 });
    assert!(pieces.len() >= 3, "a trampoline and two pieces at least: {}", pieces.len());
    let t = &pieces[0];
    assert_eq!(t.name(), "f_80000000");
    assert!(t.wrapper && t.block_count() == 1);
    assert!(matches!(
        t.block(t.start).term,
        Some(Term::Jump(mir::Edge { to: mir::Dest::Piece { piece: 1, entry: 0 }, .. }))
    ));
    for (i, p) in pieces.iter().enumerate().skip(1) {
        p.verify().unwrap_or_else(|e| panic!("{e}\n{p}"));
        assert_eq!(p.name(), format!("f_80000000.p{i}"));
        assert!(!p.entries.is_empty(), "every piece is entered: {p}");
    }
    mir::verify_pieces(&pieces).unwrap();
    // (every block is in one piece, and the loop's back edge, a poll, keeps its poll across a cut)
    let blocks: usize = pieces[1..].iter().map(Function::block_count).sum();
    assert_eq!(blocks, 12);
    let polls = pieces[1..]
        .iter()
        .flat_map(|p| p.blocks().flat_map(|(_, b)| b.term.as_ref().unwrap().edges()))
        .filter(|e| e.poll)
        .count();
    assert_eq!(polls, 1);
}

#[test]
fn a_cut_goes_where_fewest_edges_cross_and_not_through_a_loop() {
    // (the loop over the first three blocks stays in one piece: its back edge weighs more than a cut elsewhere)
    let f = chain(12);
    let pieces = split(f, SplitOptions { over: 1, piece: 12 });
    let first = &pieces[1];
    let pcs: Vec<u64> = first.blocks().map(|(_, b)| b.pc).collect();
    assert!(pcs.contains(&0x8000_0000) && pcs.contains(&0x8000_0008), "{first}");
    assert!(cost(&chain(12)) > 12);
}

#[test]
fn stack_derived_register_stores_drop_their_marks() {
    let mut f = Function::new(PC);
    let b = f.start;
    let sp0 = f.push(b, Op::Get(Loc::Sp));
    let frame = f.push(b, Op::Const { ty: Type::I64, value: 64 });
    let sp1 = f.push(b, Op::Bin(BinOp::Sub, sp0, frame));
    f.push(b, Op::Set(Loc::Sp, sp1));
    let sp = f.push(b, Op::Get(Loc::Sp));
    let off = f.push(b, Op::Const { ty: Type::I64, value: 16 });
    let ptr = f.push(b, Op::Bin(BinOp::Add, sp, off));
    f.push(b, Op::Set(Loc::X(0), ptr));
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    let val = f.push(b, Op::Get(Loc::X(1)));
    f.push(b, Op::Store { addr: x0, value: val, space: mir::Space::Guest, order: None });
    f.push(b, Op::Mark { addr: x0, bytes: 8 });
    f.terminate(b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    assert!(marks(&f).is_empty(), "in-frame stack-derived store mark should be eliminated: {f}");
}

#[test]
fn stack_derived_store_outside_allocation_keeps_its_mark() {
    // 1. Store through SP + large offset outside a 64-byte stack frame keeps its mark.
    let mut f = Function::new(PC);
    let b = f.start;
    let sp0 = f.push(b, Op::Get(Loc::Sp));
    let frame = f.push(b, Op::Const { ty: Type::I64, value: 64 });
    let sp1 = f.push(b, Op::Bin(BinOp::Sub, sp0, frame));
    f.push(b, Op::Set(Loc::Sp, sp1));
    let sp = f.push(b, Op::Get(Loc::Sp));
    let val = f.push(b, Op::Get(Loc::X(1)));

    // Outside above frame: SP + 0x100000
    let big = f.push(b, Op::Const { ty: Type::I64, value: 0x10_0000 });
    let far = f.push(b, Op::Bin(BinOp::Add, sp, big));
    f.push(b, Op::Set(Loc::X(0), far));
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    f.push(b, Op::Store { addr: x0, value: val, space: mir::Space::Guest, order: None });
    f.push(b, Op::Mark { addr: x0, bytes: 8 });

    // Partially crossing the end of the 64-byte frame: [SP + 60, SP + 68)
    let edge = f.push(b, Op::Const { ty: Type::I64, value: 60 });
    let partial = f.push(b, Op::Bin(BinOp::Add, sp, edge));
    f.push(b, Op::Set(Loc::X(2), partial));
    let x2 = f.push(b, Op::Get(Loc::X(2)));
    f.push(b, Op::Store { addr: x2, value: val, space: mir::Space::Guest, order: None });
    f.push(b, Op::Mark { addr: x2, bytes: 8 });

    // Below SP: SP - 8
    let neg = f.push(b, Op::Const { ty: Type::I64, value: 8 });
    let below = f.push(b, Op::Bin(BinOp::Sub, sp, neg));
    f.push(b, Op::Set(Loc::X(3), below));
    let x3 = f.push(b, Op::Get(Loc::X(3)));
    f.push(b, Op::Store { addr: x3, value: val, space: mir::Space::Guest, order: None });
    f.push(b, Op::Mark { addr: x3, bytes: 8 });

    f.terminate(b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [8, 8, 8], "out-of-frame stack-derived marks must be preserved: {f}");

    // 2. Without an explicit stack allocation in the block, SP + 16 is not proven on the stack.
    let mut g = Function::new(PC);
    let gb = g.start;
    let gsp = g.push(gb, Op::Get(Loc::Sp));
    let goff = g.push(gb, Op::Const { ty: Type::I64, value: 16 });
    let gptr = g.push(gb, Op::Bin(BinOp::Add, gsp, goff));
    g.push(gb, Op::Set(Loc::X(0), gptr));
    let gx0 = g.push(gb, Op::Get(Loc::X(0)));
    let gval = g.push(gb, Op::Get(Loc::X(1)));
    g.push(gb, Op::Store { addr: gx0, value: gval, space: mir::Space::Guest, order: None });
    g.push(gb, Op::Mark { addr: gx0, bytes: 8 });
    g.terminate(gb, Term::Return);
    g.verify().unwrap();
    share_marks(&mut g);
    g.verify().unwrap();
    assert_eq!(marks(&g), [8], "unbounded SP-derived store without frame allocation must keep its mark: {g}");
}

#[test]
fn ordered_atomic_and_exclusive_stack_marks_are_preserved() {
    let mut f = Function::new(PC);
    let b = f.start;
    let sp0 = f.push(b, Op::Get(Loc::Sp));
    let frame = f.push(b, Op::Const { ty: Type::I64, value: 64 });
    let sp1 = f.push(b, Op::Bin(BinOp::Sub, sp0, frame));
    f.push(b, Op::Set(Loc::Sp, sp1));
    let sp = f.push(b, Op::Get(Loc::Sp));
    let val = f.push(b, Op::Get(Loc::X(1)));

    // Direct SP ordered store (STLR X1, [SP])
    f.push(b, Op::Store { addr: sp, value: val, space: mir::Space::Guest, order: Some(mir::Order::SeqCst) });
    f.push(b, Op::Mark { addr: sp, bytes: 8 });

    // Stack-derived register ordered store (X0 = SP + 16; STLR X1, [X0])
    let off16 = f.push(b, Op::Const { ty: Type::I64, value: 16 });
    let ptr16 = f.push(b, Op::Bin(BinOp::Add, sp, off16));
    f.push(b, Op::Set(Loc::X(0), ptr16));
    let x0 = f.push(b, Op::Get(Loc::X(0)));
    f.push(b, Op::Store { addr: x0, value: val, space: mir::Space::Guest, order: Some(mir::Order::SeqCst) });
    f.push(b, Op::Mark { addr: x0, bytes: 8 });

    // Stack-derived register atomic RMW (X2 = SP + 24)
    let off24 = f.push(b, Op::Const { ty: Type::I64, value: 24 });
    let ptr24 = f.push(b, Op::Bin(BinOp::Add, sp, off24));
    f.push(b, Op::Set(Loc::X(2), ptr24));
    let x2 = f.push(b, Op::Get(Loc::X(2)));
    f.push(b, Op::AtomicRmw { op: mir::Rmw::Add, addr: x2, value: val, order: mir::Order::SeqCst });
    f.push(b, Op::Mark { addr: x2, bytes: 8 });

    // Stack-derived register exclusive store followed by a mark (X3 = SP + 32)
    let off32 = f.push(b, Op::Const { ty: Type::I64, value: 32 });
    let ptr32 = f.push(b, Op::Bin(BinOp::Add, sp, off32));
    f.push(b, Op::Set(Loc::X(3), ptr32));
    let x3 = f.push(b, Op::Get(Loc::X(3)));
    f.push(b, Op::Stxr { addr: x3, bytes: 8, value: val });
    f.push(b, Op::Mark { addr: x3, bytes: 8 });

    f.terminate(b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [8, 8, 8, 8], "ordered/atomic/exclusive stack marks must be preserved: {f}");
}

#[test]
fn self_loop_invariant_mark_is_hoisted_to_exit_block() {
    let mut f = Function::new(PC);
    let loop_b = f.start;
    let done_b = f.add_block(PC + 16);
    let x0 = f.push(loop_b, Op::Get(Loc::X(0)));
    let val = f.push(loop_b, Op::Get(Loc::X(1)));
    f.push(loop_b, Op::Store { addr: x0, value: val, space: mir::Space::Guest, order: None });
    f.push(loop_b, Op::Mark { addr: x0, bytes: 8 });
    let cond = f.push(loop_b, Op::Const { ty: Type::I1, value: 1 });
    f.terminate(
        loop_b,
        Term::Branch {
            cond,
            then: mir::Edge::new(mir::Dest::Block(loop_b), false),
            otherwise: mir::Edge::new(mir::Dest::Block(done_b), false),
        },
    );
    f.terminate(done_b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    assert!(marks(&f).is_empty(), "unpolled loop body should have no invariant marks left: {f}");
    let total_marks: usize =
        f.blocks().flat_map(|(_, blk)| blk.insts.iter()).filter(|&&v| matches!(f.inst(v).op, Op::Mark { .. })).count();
    assert_eq!(total_marks, 1, "hoisted mark should appear once in exit trampoline: {f}");
}

/// One block of these words that goes round to itself without a poll, or on to a return.
fn self_loop(words: &[u32]) -> Function {
    let mut f = Function::new(PC);
    let b = f.start;
    for (i, &w) in words.iter().enumerate() {
        sem::lower(&mut f, b, PC + 4 * i as u64, &a64::decode(w).unwrap()).unwrap();
    }
    let done = f.add_block(PC + 4 * words.len() as u64);
    let cond = f.push(b, Op::Get(Loc::Flag(mir::Flag::Z)));
    let to = |b: BlockId| Edge::new(Dest::Block(b), false);
    f.terminate(b, Term::Branch { cond, then: to(b), otherwise: to(done) });
    f.terminate(done, Term::Return);
    f.verify().unwrap();
    f
}

#[test]
fn a_pair_s_mark_is_hoisted_out_of_a_self_loop_its_base_does_not_change_in() {
    const STP_X1_X2_X0_16: u32 = 0xa901_0801; // stp x1, x2, [x0, #16]
    const STP_X1_X2_X0_POST: u32 = 0xa881_0801; // stp x1, x2, [x0], #16
    let all = |f: &Function| count(f, |op| matches!(op, Op::Mark { .. }));
    let mut f = self_loop(&[STP_X1_X2_X0_16]);
    assert_eq!(marks(&f), [16]);
    share_marks(&mut f);
    f.verify().unwrap();
    assert!(marks(&f).is_empty(), "the pair's mark is still in the loop: {f}");
    assert_eq!((all(&f), f.block_count()), (1, 3), "once, on the way out: {f}");
    let (_, out) = f.blocks().last().unwrap();
    let [base, k, addr, mark] = out.insts[..] else { panic!("the mark's address and the mark: {f}") };
    assert_eq!(f.inst(base).op, Op::Get(Loc::X(0)), "{f}");
    assert_eq!(f.inst(k).op, Op::Const { ty: Type::I64, value: 16 }, "{f}");
    assert_eq!(f.inst(addr).op, Op::Bin(BinOp::Add, base, k), "{f}");
    assert_eq!(f.inst(mark).op, Op::Mark { addr, bytes: 16 }, "{f}");

    // (a base that moves, and an ordered store, alone or after the pair: every mark stays in the loop)
    let kept: [(&[u32], &[u32]); 4] = [
        (&[STP_X1_X2_X0_POST], &[16]),
        (&[STP_X1_X2_X0_16, ADD_X0_1], &[16]),
        (&[STLR_X1_X0], &[8]),
        (&[STP_X1_X2_X0_16, STLR_X1_X0], &[16, 8]),
    ];
    for (words, want) in kept {
        let mut f = self_loop(words);
        share_marks(&mut f);
        f.verify().unwrap();
        assert_eq!((marks(&f).as_slice(), f.block_count()), (want, 2), "{f}");
    }

    // (a store, then something else than the pair's second store, then a mark at its address: no pair's)
    let mut f = self_loop(&[STR_X1_X0]);
    let mut insts = f.block(f.start).insts.clone();
    let at = insts.iter().position(|&v| matches!(f.inst(v).op, Op::Mark { .. })).unwrap();
    let Op::Mark { addr, .. } = f.inst(insts[at]).op else { unreachable!() };
    insts.insert(at, f.detached(Op::Load { ty: Type::I64, addr, order: None }));
    f.set_insts(f.start, insts);
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!((marks(&f), f.block_count()), (vec![8], 2), "{f}");
}

#[test]
fn polled_self_loop_keeps_its_mark_in_loop_body() {
    let mut f = Function::new(PC);
    let loop_b = f.start;
    let done_b = f.add_block(PC + 16);
    let x0 = f.push(loop_b, Op::Get(Loc::X(0)));
    let val = f.push(loop_b, Op::Get(Loc::X(1)));
    f.push(loop_b, Op::Store { addr: x0, value: val, space: mir::Space::Guest, order: None });
    f.push(loop_b, Op::Mark { addr: x0, bytes: 8 });
    let cond = f.push(loop_b, Op::Const { ty: Type::I1, value: 1 });
    f.terminate(
        loop_b,
        Term::Branch {
            cond,
            then: mir::Edge::new(mir::Dest::Block(loop_b), true),
            otherwise: mir::Edge::new(mir::Dest::Block(done_b), false),
        },
    );
    f.terminate(done_b, Term::Return);
    f.verify().unwrap();
    share_marks(&mut f);
    f.verify().unwrap();
    assert_eq!(marks(&f), [8], "polled loop must keep its mark before the back-edge poll: {f}");
    assert_eq!(f.block_count(), 2, "polled loop should not create an exit trampoline: {f}");
}

#[test]
fn the_passes_keep_every_ordered_access_and_barrier_in_order() {
    // (#1507: what an ordered access lowers to (sem's each_memory_ordering_class_lowers_with_its_ordering) must reach
    // the writer: the passes the lift runs (share_marks, then simplify) drop a dead plain load, as the control below
    // shows, but never an ordered one, even one whose value goes nowhere (into XZR) or at SP, nor an atomic, an
    // exclusive or a barrier, nor weaken or reorder one)
    // (an ordered access, atomic, exclusive or barrier, as text; empty for any other op)
    fn ordered_one(op: &Op) -> String {
        match op {
            Op::Load { ty, order: Some(o), .. } => format!("load {ty:?} {o:?}"),
            Op::Store { order: Some(o), .. } => format!("store {o:?}"),
            Op::AtomicRmw { op, order, .. } => format!("rmw {op:?} {order:?}"),
            Op::CmpXchg { .. } => "cmpxchg".to_string(),
            Op::Fence => "fence".to_string(),
            Op::Ldxr { bytes, .. } => format!("ldxr {bytes}"),
            Op::Stxr { bytes, .. } => format!("stxr {bytes}"),
            Op::Ldxp { bytes, .. } => format!("ldxp {bytes}"),
            Op::Stxp { bytes, .. } => format!("stxp {bytes}"),
            _ => String::new(),
        }
    }
    fn ordered(f: &Function) -> Vec<String> {
        f.blocks()
            .flat_map(|(_, b)| b.insts.iter().map(|&v| ordered_one(&f.inst(v).op)))
            .filter(|s| !s.is_empty())
            .collect()
    }
    let words = [
        (0xc8df_fc3f, "ldar xzr, [x1]"),
        (0x88df_fc3f, "ldar wzr, [x1]"),
        (0x08df_7c3f, "ldlarb wzr, [x1]"),
        (0xc8df_ffe0, "ldar x0, [sp]"),
        (0xf8bf_c03f, "ldapr xzr, [x1]"),
        (0xc89f_fc3f, "stlr xzr, [x1]"),
        (0xc89f_ffe0, "stlr x0, [sp]"),
        (0xf8e2_003f, "ldaddal x2, xzr, [x1]"),
        (0xb822_103f, "ldclr w2, wzr, [x1]"),
        (0xf8e2_803f, "swpal x2, xzr, [x1]"),
        (0xc8e2_fc3f, "casal x2, xzr, [x1]"),
        (0xc8ff_fc23, "casal xzr, x3, [x1]"),
        (0xc85f_fc3f, "ldaxr xzr, [x1]"),
        (0xc85f_7c3f, "ldxr xzr, [x1]"),
        (0xc803_fc3f, "stlxr w3, xzr, [x1]"),
        (0xc81f_fc22, "stlxr wzr, x2, [x1]"),
        (0xc823_1424, "stxp w3, x4, x5, [x1]"),
        (0xc83f_1424, "stxp wzr, x4, x5, [x1]"),
        (0xc87f_883f, "ldaxp xzr, x2, [x1]"),
        (0xd503_39bf, "dmb ishld"),
        (0xd503_3bbf, "dmb ish"),
        (0xd503_3f9f, "dsb sy"),
        (0xd503_3fdf, "isb sy"),
    ];
    for (w, name) in words {
        assert_eq!(a64::decode(w).expect("a word that decodes").to_string(), name);
    }
    // each on its own, and all in one function (their order kept)
    let all: Vec<Option<u32>> = words.iter().map(|&(w, _)| Some(w)).collect();
    for (name, words) in words.iter().map(|&(w, name)| (name, vec![Some(w)])).chain([("all", all)]) {
        let mut f = lowered(&words);
        let before = ordered(&f);
        assert!(!before.is_empty(), "{name}");
        share_marks(&mut f);
        simplify(&mut f);
        f.verify().unwrap();
        assert_eq!(ordered(&f), before, "{name}:\n{f}");
    }
    // an ordered access kept when its result is overwritten after it (dead as a value, not as an access)
    for (words, name) in [
        ([0xc87f_883f, 0xd280_0002], "ldaxp xzr, x2, [x1]; mov x2, #0"),
        ([0xc85f_fc22, 0xd280_0002], "ldaxr x2, [x1]; mov x2, #0"),
        ([0xc8df_fc22, 0xd280_0002], "ldar x2, [x1]; mov x2, #0"),
        ([0xf8e2_0023, 0xd280_0003], "ldaddal x2, x3, [x1]; mov x3, #0"),
        ([0xf8ff_0023, 0xd280_0003], "ldaddal xzr, x3, [x1]; mov x3, #0"),
    ] {
        let printed: Vec<String> = words.iter().map(|w| a64::decode(*w).expect("a word").to_string()).collect();
        assert_eq!(printed.join("; "), name);
        let mut f = lowered(&words.map(Some));
        let before = ordered(&f);
        share_marks(&mut f);
        simplify(&mut f);
        f.verify().unwrap();
        assert_eq!(ordered(&f), before, "{name}:\n{f}");
    }
    // a plain store's mark before the next barrier or ordered access (the pass shares marks only up to one)
    let words = [
        0xf900_0001,
        0xf900_1004,
        0xd503_3fbf,
        0xf900_0402,
        0xc89f_fc23,
        0xf900_0805,
        0xc8df_fc26,
        0xf900_0c07,
        0xf8bf_c026,
        0xf900_1408,
        0xc85f_fc22,
        0xf900_1809,
        0xf8e2_003f,
        0xf900_1c0a,
        0xc8e2_fc23,
        0xf900_200b,
        0xc823_9424,
        0xf900_240c,
        0xc803_fc22,
        0xf900_280d,
        0xc87f_9424,
        0xf900_2c0e,
    ];
    let names = [
        "str x1, [x0, #0]",
        "str x4, [x0, #32]",
        "dmb sy",
        "str x2, [x0, #8]",
        "stlr x3, [x1]",
        "str x5, [x0, #16]",
        "ldar x6, [x1]",
        "str x7, [x0, #24]",
        "ldapr x6, [x1]",
        "str x8, [x0, #40]",
        "ldaxr x2, [x1]",
        "str x9, [x0, #48]",
        "ldaddal x2, xzr, [x1]",
        "str x10, [x0, #56]",
        "casal x2, x3, [x1]",
        "str x11, [x0, #64]",
        "stlxp w3, x4, x5, [x1]",
        "str x12, [x0, #72]",
        "stlxr w3, x2, [x1]",
        "str x13, [x0, #80]",
        "ldaxp x4, x5, [x1]",
        "str x14, [x0, #88]",
    ];
    for (w, name) in words.iter().zip(names) {
        assert_eq!(a64::decode(*w).expect("a word that decodes").to_string(), name);
    }
    let mut f = lowered(&words.map(Some));
    share_marks(&mut f);
    simplify(&mut f);
    f.verify().unwrap();
    let mut unmarked = 0;
    for &v in &f.block(f.start).insts {
        match f.inst(v).op {
            Op::Store { order: None, .. } => unmarked += 1,
            Op::Mark { .. } => unmarked = 0,
            ref op if !ordered_one(op).is_empty() => assert_eq!(unmarked, 0, "a mark past {op:?}:\n{f}"),
            _ => {}
        }
    }
    // (the first two stores' shared one, then each plain store's own, as a barrier or an ordered access parts each from
    // the next, and STLR's)
    assert_eq!(marks(&f).len(), 14, "{f}");
    // (and two stores, whose marks the pass shares, before each of those barriers and ordered accesses: the shared mark
    // before it, whichever it is)
    for &w in words[2..].iter().step_by(2) {
        let mut f = lowered(&[Some(0xf900_0001), Some(0xf900_1004), Some(w)]);
        share_marks(&mut f);
        simplify(&mut f);
        f.verify().unwrap();
        let (mut unmarked, mut barriers) = (0, 0);
        for &v in &f.block(f.start).insts {
            match f.inst(v).op {
                Op::Store { order: None, .. } => unmarked += 1,
                Op::Mark { .. } => unmarked = 0,
                ref op if !ordered_one(op).is_empty() => {
                    assert_eq!(unmarked, 0, "two stores' mark past {op:?}:\n{f}");
                    barriers += 1
                }
                _ => {}
            }
        }
        assert!(barriers > 0, "{f}");
    }
    // and in a single-block loop, whose invariant marks the pass may move to its exit: not past a barrier in the loop,
    // whichever ordered op it is
    for barrier in 0..10 {
        let mut f = Function::new(PC);
        let (b, l, exit) = (f.start, f.add_block(PC + 4), f.add_block(PC + 8));
        f.terminate(b, Term::Jump(Edge::new(Dest::Block(l), false)));
        let at = f.push(l, Op::Get(Loc::X(0)));
        let v = f.push(l, Op::Get(Loc::X(1)));
        f.push(l, Op::Store { addr: at, value: v, space: Space::Guest, order: None });
        f.push(l, Op::Mark { addr: at, bytes: 8 });
        let flag = f.push(l, Op::Get(Loc::X(2)));
        let (seq, i64) = (mir::Order::SeqCst, Type::I64);
        let (op, writes) = match barrier {
            0 => (Op::Fence, false),
            1 => (Op::Store { addr: flag, value: v, space: Space::Guest, order: Some(seq) }, true),
            2 => (Op::Load { ty: i64, addr: flag, order: Some(seq) }, false),
            3 => (Op::AtomicRmw { op: mir::Rmw::Add, addr: flag, value: v, order: seq }, true),
            4 => (Op::CmpXchg { addr: flag, expected: v, new: v }, true),
            5 => (Op::Ldxr { addr: flag, bytes: 8 }, false),
            6 => (Op::Stxr { addr: flag, bytes: 8, value: v }, true),
            7 => (Op::Ldxp { addr: flag, bytes: 8 }, false),
            8 => (Op::Load { ty: i64, addr: flag, order: Some(mir::Order::Acquire) }, false),
            _ => (Op::Stxp { addr: flag, bytes: 8, lo: v, hi: v }, true),
        };
        f.push(l, op);
        if writes {
            f.push(l, Op::Mark { addr: flag, bytes: 8 });
        }
        let c = f.push(l, Op::Const { ty: Type::I1, value: 1 });
        let (back, out) = (Edge::new(Dest::Block(l), false), Edge::new(Dest::Block(exit), false));
        f.terminate(l, Term::Branch { cond: c, then: back, otherwise: out });
        f.terminate(exit, Term::Return);
        f.verify().unwrap();
        share_marks(&mut f);
        simplify(&mut f);
        f.verify().unwrap();
        let (mut unmarked, mut barriers) = (0, 0);
        for &v in &f.block(l).insts {
            match f.inst(v).op {
                Op::Store { order: None, .. } => unmarked += 1,
                Op::Mark { .. } => unmarked = 0,
                ref op if !ordered_one(op).is_empty() => {
                    assert_eq!(unmarked, 0, "the loop's mark past its {op:?}:\n{f}");
                    barriers += 1
                }
                _ => {}
            }
        }
        assert_eq!(barriers, 1, "{f}");
    }
    // (the control, alone: a plain load into XZR is dead, and simplify drops it)
    let mut f = lowered(&[Some(0xf940_003f)]);
    let plain = |f: &Function| f.block(f.start).insts.iter().any(|&v| matches!(f.inst(v).op, Op::Load { .. }));
    assert!(plain(&f), "ldr xzr, [x1] lowers to a load\n{f}");
    simplify(&mut f);
    assert!(!plain(&f), "the passes drop a dead plain load\n{f}");
}

#[test]
fn a_float_compare_after_an_fpcr_write_is_not_the_one_before_it() {
    const FCMEQ_V0: u32 = 0x4e22_e420; // fcmeq v0.4s, v1.4s, v2.4s
    const MSR_FPCR_X3: u32 = 0xd51b_4403; // msr fpcr, x3
    const FCMEQ_V5: u32 = 0x4e22_e425; // fcmeq v5.4s, v1.4s, v2.4s
    // (how many operands sem::native gave unflushed, and the compares left)
    let compares = |words: &[Option<u32>]| {
        let mut f = lowered(words);
        let unflushed = sem::native(&mut f, false).compares;
        simplify(&mut f);
        f.verify().unwrap();
        (unflushed, count(&f, |op| matches!(op, Op::FCmp(..))))
    };
    let (unflushed, one) = compares(&[Some(FCMEQ_V0)]);
    assert!(one > 0 && (unflushed > 0) == cfg!(target_arch = "x86_64"), "unflushed on x86-64 alone");
    assert_eq!(compares(&[Some(FCMEQ_V0), Some(FCMEQ_V5)]).1, one, "the same compare, shared");
    // (a function that writes FPCR keeps the flushes, which read its FZ on either side of the write)
    assert_eq!(compares(&[Some(FCMEQ_V0), Some(MSR_FPCR_X3), Some(FCMEQ_V5)]), (0, 2 * one), "FZ changed between");
    // (share_pure alone: the same compare of the same operands, an FPCR write between)
    // (built detached: push itself shares a pure op)
    let shared = |write: bool| {
        let mut f = Function::new(PC);
        let bits = f.detached(Op::Const { ty: Type::I32, value: 1 });
        let x = f.detached(Op::Bitcast(Type::F32, bits));
        let mut insts = vec![bits, x, f.detached(Op::FCmp(mir::FPred::Oeq, x, x))];
        if write {
            let fpcr = f.detached(Op::Const { ty: Type::I64, value: 1 << 24 });
            insts.extend([fpcr, f.detached(Op::Set(Loc::Fpcr, fpcr))]);
        }
        insts.push(f.detached(Op::FCmp(mir::FPred::Oeq, x, x)));
        f.set_insts(f.start, insts);
        share_pure(&mut f)
    };
    assert_eq!((shared(false), shared(true)), (1, 0));
}

#[test]
fn a_float_compare_after_a_call_is_not_the_one_before_it() {
    const MOVI_V1: u32 = 0x4f00_0421; // movi v1.4s, #1
    const FCMEQ_V0: u32 = 0x4ea0_d820; // fcmeq v0.4s, v1.4s, #0.0
    const FCMEQ_V5: u32 = 0x4ea0_d825; // fcmeq v5.4s, v1.4s, #0.0
    // (a callee that writes FPCR writes the host's MXCSR with it, that sem::native's unflushed compares read: a function
    // that calls one keeps every compare's flush, as LLVM's EarlyCSE would share an unflushed one across the call. How
    // many operands it gave unflushed, and the compares left)
    let compares = |words: &[Option<u32>], written: bool| {
        let mut f = lowered(words);
        let unflushed = sem::native(&mut f, written).compares;
        simplify(&mut f);
        f.verify().unwrap();
        (unflushed, count(&f, |op| matches!(op, Op::FCmp(..))))
    };
    let (unflushed, one) = compares(&[Some(MOVI_V1), Some(FCMEQ_V0)], false);
    assert!(one > 0 && (unflushed > 0) == cfg!(target_arch = "x86_64"), "a leaf unflushed on x86-64");
    let words = [Some(MOVI_V1), Some(FCMEQ_V0), None, Some(MOVI_V1), Some(FCMEQ_V5)];
    assert_eq!(compares(&words, true), (0, 2 * one), "a call of a writer between");
    assert_eq!(compares(&[Some(MOVI_V1), Some(FCMEQ_V0), None], true).0, 0, "one after: flushed still");
    assert_eq!(compares(&words, false), (2 * unflushed, 2 * one), "a call of another: unflushed, not shared");
}
