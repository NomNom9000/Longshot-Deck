//! The float operations' fast paths: the host's IEEE operation inline, and the exact semantics (fp.rs) out of line.
//!
//! **Why it is exact.** The lifted code runs on x86-64 under the host's default MXCSR: round to nearest, DAZ and FTZ
//! clear, every exception masked (nothing in the host changes it; host/hos_setjmp.c saves and restores it as it is).
//! There, an IEEE operation's result is the Arm ARM's for the same operands under this model (fp.rs) except
//! - where it is a NaN: Arm's NaN is chosen from the operands (or is the default NaN, under DN or for an invalid
//!   operation), the host's is not; every NaN operand makes a NaN result, so testing the result covers them;
//! - under FPCR.FZ, where an operand or the result is subnormal (FZ flushes single and double precision only).
//!
//! So each operation is an [`Op::Checked`]: its fast value the host's operation, its slow condition a NaN result or a
//! subnormal operand or result (in any lane of a vector), and its helper the exact semantics, written once per module
//! and called with the operands and FPCR. FPCR.DN changes only NaN results: the helper reads it.
//!
//! The check does not read FZ: a subnormal takes the slow path with FZ clear too, where the fast value would have
//! been right. That is rare (and slow on the host's own float unit anyway), and it keeps the check short: one
//! `is.fpclass` per operand, one for the result (NaN or subnormal), ORed, and for a vector one reduction.

use crate::Sem;
use crate::fp::Env;
use mir::{BinOp, Elem, FBinOp, FClass, FPred, FUnOp, Function, Helper, HelperId, Loc, Op, Reduce, Term, Type, Value};

/// A float operation with a fast path: what [`Sem::fp`] computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Fast {
    /// FPAdd, FPSub, FPMul, FPDiv of `[a, b]` ([`Sem::farith`]).
    Arith(FBinOp),
    /// FPMulX of `[a, b]`.
    MulX,
    /// FPMulAdd of `[addend, a, b]`.
    MulAdd,
    /// FPMax, FPMin, FPMaxNum, FPMinNum of `[a, b]`.
    MinMax {
        /// The larger (else the smaller).
        max: bool,
        /// The Num forms.
        nm: bool,
    },
    /// FPSqrt of `[x]`.
    Sqrt,
    /// FPRoundInt of `[x]` with this rounding.
    Rint(FUnOp),
    /// FPConvert of `[x]` to this float type.
    Convert(Type),
    /// FPToFixed of `[x]` ([`Sem::ftoint`]'s operands).
    ToInt {
        /// The fraction bits.
        fbits: u32,
        /// The rounding (`None`: towards zero).
        round: Option<FUnOp>,
        /// The integer type.
        to: Type,
        /// Unsigned (else signed).
        unsigned: bool,
    },
    /// FRECPS or (`rsqrt`) FRSQRTS of `[n, m]`.
    Step {
        /// FRSQRTS.
        rsqrt: bool,
    },
}

/// A type as a helper's name spells it: f32, v4f32, i64.
fn spell(ty: Type) -> String {
    let scalar = |t: Type| if t.is_float() { format!("f{}", t.bits()) } else { format!("i{}", t.bits()) };
    match ty {
        Type::Vec(n, e) => format!("v{n}{}", scalar(e.scalar())),
        t => scalar(t),
    }
}

fn unop_name(op: FUnOp) -> &'static str {
    match op {
        FUnOp::Sqrt => "sqrt",
        FUnOp::RoundEven => "roundeven",
        FUnOp::Round => "round",
        FUnOp::Floor => "floor",
        FUnOp::Ceil => "ceil",
        FUnOp::Trunc => "trunc",
    }
}

impl Fast {
    /// Its helper's name for operands of `params` (the operands', then FPCR's): every field of it is in the name, so
    /// that two helpers of one name compute the same.
    pub(crate) fn helper_name(self, params: &[Type]) -> String {
        let what = match self {
            Fast::Arith(op) => format!("{op:?}").to_lowercase(),
            Fast::MulX => "mulx".into(),
            Fast::MulAdd => "muladd".into(),
            Fast::MinMax { max, nm } => format!("{}{}", if max { "max" } else { "min" }, if nm { "nm" } else { "" }),
            Fast::Sqrt => "sqrt".into(),
            Fast::Rint(op) => format!("rint.{}", unop_name(op)),
            Fast::Convert(to) => format!("cvt.{}", spell(to)),
            Fast::ToInt { fbits, round, to, unsigned } => format!(
                "toint.{}.{}.{fbits}.{}",
                spell(to),
                if unsigned { "u" } else { "s" },
                round.map_or("zero", unop_name)
            ),
            Fast::Step { rsqrt } => if rsqrt { "rsqrts" } else { "recps" }.into(),
        };
        let params: Vec<String> = params.iter().map(|&t| spell(t)).collect();
        format!("lifter.fp.{what}.{}", params.join("."))
    }
}

impl Sem<'_> {
    /// `kind` of `ops`: the host's operation unless its result is a NaN or an operand or the result is subnormal,
    /// else the exact semantics' (an out-of-line helper's).
    pub(crate) fn fp(&mut self, kind: Fast, ops: &[Value]) -> Value {
        let fpcr = self.get(Loc::Fpcr);
        let fast = self.quick(kind, ops);
        // (the values FZ would flush: single and double operands, and the result where it can be subnormal)
        let flushable = |s: &Self, x: Value| matches!(s.ty(x).elem(), Type::F32 | Type::F64);
        let result_flushed = flushable(self, fast)
            && match kind {
                Fast::Arith(_) | Fast::MulX | Fast::MulAdd | Fast::Step { .. } => true,
                Fast::Convert(to) => to.elem().bits() < self.ty(ops[0]).elem().bits(),
                Fast::MinMax { .. } | Fast::Sqrt | Fast::Rint(_) | Fast::ToInt { .. } => false,
            };
        // (an operand whose flush cannot change the result is not tested, each case exact for every input and FPCR:
        // - a conversion to an integer towards zero or to nearest: a subnormal, even times 2^64, is below one half in
        //   magnitude, so it gives the integer 0 flushed or not (floor and ceil of one do not: −1 and 1);
        // - an integral value towards zero or to nearest: a subnormal gives the zero of its own sign, as its flush does;
        // - a narrowing conversion, to half precision too: a subnormal is below half the narrower type's smallest
        //   subnormal, so it gives the zero of its own sign, as its flush does)
        let operand_tested = match kind {
            Fast::ToInt { round, .. } => matches!(round, Some(FUnOp::Floor | FUnOp::Ceil)),
            Fast::Rint(op) => matches!(op, FUnOp::Floor | FUnOp::Ceil),
            Fast::Convert(to) => to.elem().bits() > self.ty(ops[0]).elem().bits(),
            Fast::Arith(_) | Fast::MulX | Fast::MulAdd | Fast::MinMax { .. } | Fast::Sqrt | Fast::Step { .. } => true,
        };
        let mut tests = Vec::new();
        match kind {
            // (FPMax, FPMin and their Num forms: the result alone. A NaN operand gives a NaN (IEEE's maximum and
            // minimum), two subnormal ones a subnormal. One subnormal s and a result c that is neither: c won over s,
            // and wins over s's flush (a zero of s's sign) too, a zero c of the other sign included (FPMax's +0 of a
            // +0 and a −0, FPMin's −0). Half precision, which FZ leaves alone: its NaN alone, below)
            Fast::MinMax { .. } if flushable(self, fast) => {
                tests.push(self.op(Op::FClass(FClass::NanOrSubnormal, fast)))
            }
            // (a widening conversion of a single or a double: its result is a NaN when its operand is one, so one test)
            Fast::Convert(_) if operand_tested && flushable(self, ops[0]) => {
                tests.push(self.op(Op::FClass(FClass::NanOrSubnormal, ops[0])))
            }
            _ => {
                for &x in ops {
                    if operand_tested && flushable(self, x) {
                        tests.push(self.op(Op::FClass(FClass::Subnormal, x)));
                    }
                }
                if result_flushed {
                    tests.push(self.op(Op::FClass(FClass::NanOrSubnormal, fast)));
                } else if self.ty(fast).is_float() {
                    tests.push(self.op(Op::FCmp(FPred::Uno, fast, fast)));
                }
            }
        }
        let Some((&first, rest)) = tests.split_first() else { return fast };
        let mut any = first;
        for &t in rest {
            any = self.bin(BinOp::Or, any, t);
        }
        let slow = self.any_lane(any);
        let helper = self.fp_helper(kind, ops);
        let mut args = ops.to_vec();
        args.push(fpcr);
        self.op(Op::Checked { fast, slow, helper, args })
    }

    /// Whether any lane of the lane mask `m` is set (`m` itself, of a scalar).
    fn any_lane(&mut self, m: Value) -> Value {
        if self.ty(m).is_vector() { self.op(Op::Reduce(Reduce::Or, m)) } else { m }
    }

    /// `kind`'s fast value: the host's operation, the exact one's wherever [`Sem::fp`]'s check passes.
    fn quick(&mut self, kind: Fast, ops: &[Value]) -> Value {
        match kind {
            Fast::Arith(op) => self.host_bin(op, ops[0], ops[1]),
            Fast::MulX => self.host_bin(FBinOp::Mul, ops[0], ops[1]),
            Fast::MulAdd => self.op(Op::Fma(ops[1], ops[2], ops[0])),
            Fast::MinMax { max, .. } => {
                // (without NaNs FPMaxNum is FPMax, and FPMax is IEEE's maximum: −0 below +0)
                let op = if max { FBinOp::Maximum } else { FBinOp::Minimum };
                self.host_bin(op, ops[0], ops[1])
            }
            Fast::Sqrt => self.host_un(FUnOp::Sqrt, ops[0]),
            Fast::Rint(op) => self.host_un(op, ops[0]),
            Fast::Convert(to) => self.fcast_float(ops[0], to),
            Fast::ToInt { fbits, round, to, unsigned } => self.ftoint_core(ops[0], fbits, round, to, unsigned),
            Fast::Step { rsqrt } => {
                let neg = self.fneg(ops[0]);
                self.step_core(neg, ops[1], rsqrt)
            }
        }
    }

    /// `kind`'s exact semantics (fp.rs, simd.rs), under `env`.
    fn exact(&mut self, env: Env, kind: Fast, ops: &[Value]) -> Value {
        match kind {
            Fast::Arith(op) => self.farith(env, op, ops[0], ops[1]),
            Fast::MulX => self.fmulx(env, ops[0], ops[1]),
            Fast::MulAdd => self.fmuladd(env, ops[0], ops[1], ops[2]),
            Fast::MinMax { max, nm } => self.fminmax(env, ops[0], ops[1], max, nm),
            Fast::Sqrt => self.fsqrt(env, ops[0]),
            Fast::Rint(op) => self.frint(env, op, ops[0]),
            Fast::Convert(to) => self.fconvert(env, ops[0], to),
            Fast::ToInt { fbits, round, to, unsigned } => self.ftoint(env, ops[0], fbits, round, to, unsigned),
            Fast::Step { rsqrt } => self.step(env, ops[0], ops[1], rsqrt),
        }
    }

    /// The helper computing `kind` of operands like `ops` exactly, from them and FPCR: the function's own, made once.
    fn fp_helper(&mut self, kind: Fast, ops: &[Value]) -> HelperId {
        let mut params: Vec<Type> = ops.iter().map(|&x| self.ty(x)).collect();
        params.push(Type::I64);
        let name = kind.helper_name(&params);
        if let Some(id) = self.f.helper_named(&name) {
            return id;
        }
        let mut body = Function::new(0);
        let b = body.start;
        let values: Vec<Value> =
            params.iter().enumerate().map(|(i, &ty)| body.push(b, Op::Param { index: i as u8, ty })).collect();
        let (args, fpcr) = values.split_at(ops.len());
        let mut s = Sem::new(&mut body, b, self.pc);
        let env = s.env_of(fpcr[0]);
        let result = s.exact(env, kind, args);
        body.terminate(b, Term::Return);
        self.f.add_helper(Helper { name, params, body, result })
    }
}

/// The kinds [`native`] leaves without their check: FPAdd, FPSub, FPMul, FPDiv, FPMulAdd, FPSqrt, FPMax, FPMin (not
/// their Num forms, which drop a quiet NaN) and FPConvert between single and double (from half, the check sees FPCR.AHP's
/// numbers), whose fast value is Arm's but for a NaN's encoding once the host's MXCSR flushes as FPCR.FZ does.
const NATIVE_KINDS: [Fast; 12] = [
    Fast::Arith(FBinOp::Add),
    Fast::Arith(FBinOp::Sub),
    Fast::Arith(FBinOp::Mul),
    Fast::Arith(FBinOp::Div),
    Fast::MulAdd,
    Fast::Sqrt,
    Fast::MinMax { max: true, nm: false },
    Fast::MinMax { max: false, nm: false },
    Fast::Convert(Type::F32),
    Fast::Convert(Type::F64),
    Fast::Convert(Type::Vec(2, Elem::F32)),
    Fast::Convert(Type::Vec(2, Elem::F64)),
];

/// The host function the lifted code calls after each MSR FPCR under [`native`] (host/hos_thread.c): the thread's
/// MXCSR follows the new FPCR's FZ.
pub const NATIVE_FPCR_HOOK: &str = "a64_fpn_mxcsr";

/// What [`native`] did to a function: the fast paths left without their check, and the FPCR writes given the hook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeStats {
    /// [`Op::Checked`] operations replaced by their fast value.
    pub plain: usize,
    /// FPCR writes followed by a call of [`NATIVE_FPCR_HOOK`].
    pub fpcr_writes: usize,
    /// Float compares' operands given to them unflushed.
    pub compares: usize,
}

impl std::ops::AddAssign for NativeStats {
    fn add_assign(&mut self, o: NativeStats) {
        self.plain += o.plain;
        self.fpcr_writes += o.fpcr_writes;
        self.compares += o.compares;
    }
}

/// The float fast paths a build leaves without their check (`LONGSHOT_FP_NATIVE`, on unless an off word): FPAdd, FPSub,
/// FPMul, FPDiv, FPMulAdd, FPSqrt, FPMax, FPMin and FPConvert (single and double) as the host's operation alone,
/// without the test of their operands and result for a NaN or a subnormal and the exact helper behind it; every MSR
/// FPCR followed by [`NATIVE_FPCR_HOOK`], so that the host thread's MXCSR has FTZ and DAZ as FPCR has FZ (the host sets
/// it too where a fiber starts with the FPCR it inherits). x86's flush under FTZ and DAZ is the model's (fp.rs: a
/// result tiny after rounding); and a compare's (FCMP, FCCMP and the vector compares, [`Sem::fcompare`]) operands are
/// given to it unflushed on x86-64, as DAZ reads a subnormal operand as the zero of its sign, which is FZ's flush (the
/// writer's `dynamic_denormals` keeps LLVM from turning such a compare into a test of its bits, which DAZ would not
/// see). What differs from the model is a NaN result's encoding (x86's default NaN is negative, it does not follow
/// FPCR.DN, and which operand's NaN an operation passes on can differ); and LLVM takes a sum with a zero and a product
/// or quotient by one for the other operand, unflushed (the writer fences the others it would drop:
/// `FnWriter::fenced`). The other float operations (FPMaxNum and FPMinNum, conversions from and to half and to
/// integers, roundings, FMULX, the reciprocal steps) keep their check: their values, not only their NaNs, differ on
/// x86; it still sends a subnormal operand to the exact semantics, and a result FTZ flushes is one FZ flushes too.
/// FPMax's and FPMin's result is given its NaN's quiet bit ([`quieted_nan`]): the host's maximum hands a signalling NaN
/// on as it is, which a later FPMaxNum or FPMinNum would answer with a NaN where the model's gives its other operand.
/// tests/py/test_lifter_semantics.py runs both under the MXCSR this gives (`--fp-native`, and its fixed NaN cases
/// always). Nothing else of `f` changes; the helpers no fast path calls any more are left for the compiler to drop.
///
/// `fpcr_written`: a function it calls may write FPCR; it then keeps the check of FPMax, FPMin and FPConvert and its
/// compares' flushes, as one that writes FPCR does, and as every function on a host other than x86-64. (Of an indirect
/// call's callee nothing is known here: FPCR's control bits are part of the state a callee leaves as it was, AAPCS64.)
pub fn native(f: &mut Function, fpcr_written: bool) -> NativeStats {
    // (a function that writes FPCR keeps the checks of its maxima, minima and conversions and its compares' flushes:
    // their FZ, read before or after the write, is what tells two of the same operands on either side of it apart, here
    // and in LLVM (its EarlyCSE would take the one after it for the one before). So does one with a call that may write
    // it. A terminator leaving the function has none after it. So does every function of a build for a host other than
    // x86-64: a64_fpn_mxcsr (host/hos_thread.c) sets no flush there, and the IR's target is the builder's own, as
    // llvm::ASM_ARCH)
    let written = |v: &Value| matches!(f.inst(*v).op, Op::Set(Loc::Fpcr, _));
    let written = fpcr_written || f.blocks().any(|(_, b)| b.insts.iter().any(written));
    f.as_written = written;
    let checked = written || cfg!(not(target_arch = "x86_64"));
    let kept = |k: &&Fast| checked && matches!(k, Fast::MinMax { .. } | Fast::Convert(_));
    let plain: std::collections::HashSet<HelperId> = f
        .helpers()
        .filter(|(_, h)| NATIVE_KINDS.iter().filter(|k| !kept(k)).any(|k| k.helper_name(&h.params) == h.name))
        .filter(|(_, h)| !(h.params[0].elem() == Type::F16 && h.name.starts_with("lifter.fp.cvt.")))
        .map(|(id, _)| id)
        .collect();
    // (FPMax's and FPMin's: the host's hands a signalling NaN on as it is, and FPMaxNum and FPMinNum, which keep their
    // check, tell it from a quiet one)
    let minmax =
        |h: &Helper| [true, false].iter().any(|&max| Fast::MinMax { max, nm: false }.helper_name(&h.params) == h.name);
    let quieted: std::collections::HashSet<HelperId> =
        f.helpers().filter(|(id, h)| plain.contains(id) && minmax(h)).map(|(id, _)| id).collect();
    let mut subst: std::collections::HashMap<Value, Value> = std::collections::HashMap::new();
    let mut quiet = Vec::new();
    for (_, b) in f.blocks() {
        for &v in &b.insts {
            if let Op::Checked { fast, helper, .. } = f.inst(v).op
                && plain.contains(&helper)
            {
                subst.insert(v, fast);
                if quieted.contains(&helper) {
                    quiet.push(v);
                }
            }
        }
    }
    let quiet: std::collections::HashSet<Value> = quiet.into_iter().collect();
    let mut stats = NativeStats { plain: subst.len(), ..NativeStats::default() };
    for b in 0..f.block_count() {
        let b = mir::BlockId(b as u32);
        let insts = f.block(b).insts.clone();
        let mut kept = Vec::with_capacity(insts.len());
        for v in insts {
            if let Some(&fast) = subst.get(&v) {
                if quiet.contains(&v) {
                    let quieted = quieted_nan(f, fast, &mut kept);
                    subst.insert(v, quieted);
                }
                continue;
            }
            f.op_mut(v).for_each_operand_mut(|x| {
                if let Some(&y) = subst.get(x) {
                    *x = y;
                }
            });
            if let Op::FCmp(pred, a, b) = f.inst(v).op
                && !checked
            {
                let mut unflushed = |x: Value| match flushed_bits(f, x) {
                    Some((ty, bits)) => {
                        let raw = f.detached(Op::Bitcast(ty, bits));
                        kept.push(raw);
                        stats.compares += 1;
                        raw
                    }
                    None => x,
                };
                let a2 = unflushed(a);
                let b2 = if b == a { a2 } else { unflushed(b) };
                *f.op_mut(v) = Op::FCmp(pred, a2, b2);
            }
            kept.push(v);
            if let Op::Set(Loc::Fpcr, x) = f.inst(v).op {
                let hook = f.detached(Op::HostCall {
                    callee: mir::Callee::Named(NATIVE_FPCR_HOOK.into()),
                    args: vec![mir::HostArg::Value(x)],
                    ret: None,
                });
                kept.push(hook);
                stats.fpcr_writes += 1;
            }
        }
        f.set_insts(b, kept);
        if let Some(x) = f.term_mut(b).and_then(|t| t.operand_mut())
            && let Some(&y) = subst.get(x)
        {
            *x = y;
        }
    }
    stats
}

/// The floats `x` with each NaN's quiet bit set, the instructions that make it added to `out`: a compare, an OR and a
/// select of its bits.
fn quieted_nan(f: &mut Function, x: Value, out: &mut Vec<Value>) -> Value {
    let ty = f.ty(x).expect("a float operation's value");
    let int = ty.as_int();
    let mut op = |f: &mut Function, op: Op| {
        let v = f.detached(op);
        out.push(v);
        v
    };
    let bit = op(f, Op::Const { ty: int.elem(), value: crate::fp::Fmt::of(ty).quiet() });
    let bit = if int.is_vector() { op(f, Op::Splat(int, bit)) } else { bit };
    let nan = op(f, Op::FCmp(FPred::Uno, x, x));
    let bits = op(f, Op::Bitcast(int, x));
    let quiet = op(f, Op::Bin(BinOp::Or, bits, bit));
    let bits = op(f, Op::Select(nan, quiet, bits));
    op(f, Op::Bitcast(ty, bits))
}

/// `v`'s float type and bits when it is [`Sem::flush`]'s value (fp.rs) of those bits: `select(FZ, select(tiny, bits &
/// sign, bits), bits)` as floats, FZ bit 24 of an FPCR value.
fn flushed_bits(f: &Function, v: Value) -> Option<(Type, Value)> {
    let Op::Bitcast(ty, r) = f.inst(v).op else { return None };
    let Op::Select(fz, flushed, bits) = f.inst(r).op else { return None };
    let Op::Select(_, zero, same) = f.inst(flushed).op else { return None };
    let Op::Bin(BinOp::And, of, _) = f.inst(zero).op else { return None };
    let Op::Cast(mir::Cast::Trunc, Type::I1, at) = f.inst(fz).op else { return None };
    let Op::Bin(BinOp::LShr, _, k) = f.inst(at).op else { return None };
    let fz24 = matches!(f.inst(k).op, Op::Const { value: 24, .. });
    (same == bits && of == bits && fz24).then_some((ty, bits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_differ_where_the_computations_do() {
        let p = [Type::F32, Type::F32, Type::I64];
        let kinds = [
            Fast::Arith(FBinOp::Add),
            Fast::Arith(FBinOp::Sub),
            Fast::Arith(FBinOp::Mul),
            Fast::Arith(FBinOp::Div),
            Fast::MulX,
            Fast::MulAdd,
            Fast::MinMax { max: true, nm: false },
            Fast::MinMax { max: false, nm: false },
            Fast::MinMax { max: true, nm: true },
            Fast::MinMax { max: false, nm: true },
            Fast::Sqrt,
            Fast::Rint(FUnOp::Floor),
            Fast::Rint(FUnOp::Ceil),
            Fast::Convert(Type::F64),
            Fast::Convert(Type::F16),
            Fast::ToInt { fbits: 0, round: None, to: Type::I32, unsigned: false },
            Fast::ToInt { fbits: 0, round: None, to: Type::I32, unsigned: true },
            Fast::ToInt { fbits: 3, round: None, to: Type::I32, unsigned: true },
            Fast::ToInt { fbits: 3, round: Some(FUnOp::Floor), to: Type::I32, unsigned: true },
            Fast::ToInt { fbits: 3, round: Some(FUnOp::Floor), to: Type::I64, unsigned: true },
            Fast::Step { rsqrt: false },
            Fast::Step { rsqrt: true },
        ];
        let names: std::collections::BTreeSet<String> = kinds.iter().map(|k| k.helper_name(&p)).collect();
        assert_eq!(names.len(), kinds.len());
        let v = [Type::Vec(4, mir::Elem::F32), Type::Vec(4, mir::Elem::F32), Type::I64];
        assert_ne!(Fast::Sqrt.helper_name(&p), Fast::Sqrt.helper_name(&v));
        assert_eq!(Fast::Arith(FBinOp::Add).helper_name(&v), "lifter.fp.add.v4f32.v4f32.i64");
    }

    /// A function of these words, one after another, lowered as the lift does (no passes).
    fn lowered(words: &[u32]) -> Function {
        let mut f = Function::new(0x8000_0000);
        let b = f.start;
        for (i, &w) in words.iter().enumerate() {
            let insn = a64::decode(w).unwrap_or_else(|| panic!("{w:08x} decodes"));
            crate::lower(&mut f, b, 0x8000_0000 + 4 * i as u64, &insn).unwrap_or_else(|e| panic!("{w:08x}: {e:?}"));
        }
        f.terminate(b, Term::Return);
        f.verify().unwrap();
        f
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn native_compares_the_operands_unflushed() {
        // (MXCSR's DAZ is FPCR.FZ under native: the compare reads a subnormal as the zero of its sign, as FZ's flush)
        let words = [
            0x1e22_2020, // fcmp s1, s2
            0x1e60_2028, // fcmp d1, #0.0
            0x1e22_0420, // fccmp s1, s2, #0, eq
            0x4e22_e420, // fcmeq v0.4s, v1.4s, v2.4s
            0x4ee0_c820, // fcmgt v0.2d, v1.2d, #0.0
            0x1ee2_2020, // fcmp h1, h2 (FZ flushes no half: nothing to leave out)
        ];
        let compared = |f: &Function| -> Vec<(Value, Option<(Type, Value)>)> {
            f.block(f.start)
                .insts
                .iter()
                .filter_map(|&v| match f.inst(v).op {
                    Op::FCmp(_, a, b) => Some([a, b]),
                    _ => None,
                })
                .flatten()
                .map(|x| (x, flushed_bits(f, x)))
                .collect()
        };
        let mut f = lowered(&words);
        let before = compared(&f);
        let flushed = before.iter().filter(|(_, b)| b.is_some()).count();
        assert!(flushed >= 10, "every single and double compare's operands flushed: {before:?}\n{f}");
        let stats = native(&mut f, false);
        f.verify().unwrap();
        let after = compared(&f);
        assert_eq!(after.len(), before.len());
        for ((_, was), (x, now)) in before.iter().zip(&after) {
            assert!(now.is_none(), "{x:?} still flushed:\n{f}");
            // (each flushed operand now the bits the flush was given, as floats)
            if let Some((ty, bits)) = *was {
                assert_eq!(f.inst(*x).op, Op::Bitcast(ty, bits), "{f}");
            }
        }
        assert!(stats.compares > 0 && stats.compares <= flushed, "{stats:?}");
    }

    #[test]
    fn native_drops_the_checks_of_its_kinds_alone_and_hooks_fpcr_writes() {
        let words = [
            0x4e22_d420, // fadd v0.4s, v1.4s, v2.4s
            0x4ea2_d420, // fsub v0.4s, v1.4s, v2.4s
            0x1e22_0820, // fmul s0, s1, s2
            0x1e62_1820, // fdiv d0, d1, d2
            0x4e22_dc20, // fmulx v0.4s, v1.4s, v2.4s
            0x4e62_cc20, // fmla v0.2d, v1.2d, v2.2d
            0x1ee2_2820, // fadd h0, h1, h2
            0x1e21_c020, // fsqrt s0, s1
            0x1e22_4820, // fmax s0, s1, s2
            0x4e22_fc20, // frecps v0.4s, v1.4s, v2.4s
            0x1e22_6820, // fmaxnm s0, s1, s2
            0x1e22_c020, // fcvt d0, s1
            0x1ee2_4020, // fcvt s0, h1
            0xd51b_4400, // msr fpcr, x0
        ];
        let checks = |f: &Function| -> Vec<String> {
            let helper = |v: Value| match f.inst(v).op {
                Op::Checked { helper, .. } => Some(f.helper(helper).name.clone()),
                _ => None,
            };
            f.block(f.start).insts.iter().filter_map(|&v| helper(v)).collect()
        };
        let always = ["mulx.v4f32.v4f32", "recps.v4f32.v4f32", "maxnm.f32.f32", "cvt.f32.f16"];
        let beside_a_write =
            ["mulx.v4f32.v4f32", "max.f32.f32", "recps.v4f32.v4f32", "maxnm.f32.f32", "cvt.f64.f32", "cvt.f32.f16"];
        let named = |names: &[&str]| -> Vec<String> { names.iter().map(|n| format!("lifter.fp.{n}.i64")).collect() };
        let alone =
            if cfg!(target_arch = "x86_64") { (false, 9, &always[..]) } else { (false, 7, &beside_a_write[..]) };
        for (written, plain, kept) in [alone, (true, 7, &beside_a_write[..])] {
            let mut f = lowered(&words[..words.len() - 1]);
            assert_eq!(native(&mut f, written), NativeStats { plain, fpcr_writes: 0, compares: 0 });
            f.verify().unwrap();
            assert_eq!(checks(&f), named(kept));
        }
        let mut f = lowered(&words);
        let stats = native(&mut f, false);
        f.verify().unwrap();
        assert_eq!(stats, NativeStats { plain: 7, fpcr_writes: 1, compares: 0 });
        assert_eq!(checks(&f), named(&beside_a_write));
        let insts = f.block(f.start).insts.clone();
        // (the hook right after the write, given the value written)
        let at = insts.iter().position(|&v| matches!(f.inst(v).op, Op::Set(Loc::Fpcr, _))).expect("the write");
        let Op::Set(Loc::Fpcr, written) = f.inst(insts[at]).op else { unreachable!() };
        assert_eq!(
            f.inst(insts[at + 1]).op,
            Op::HostCall {
                callee: mir::Callee::Named(NATIVE_FPCR_HOOK.into()),
                args: vec![mir::HostArg::Value(written)],
                ret: None
            }
        );
        // (no value of the function names a fast path taken out)
        let gone: Vec<Value> = lowered(&words)
            .blocks()
            .flat_map(|(_, b)| b.insts.clone())
            .filter(|&v| !insts.contains(&v) && v.0 < f.inst_count() as u32)
            .collect();
        for &v in &insts {
            for x in f.inst(v).op.operands() {
                assert!(!gone.contains(&x), "{v:?} still reads {x:?}, a fast path taken out:\n{f}");
            }
        }
    }
}
