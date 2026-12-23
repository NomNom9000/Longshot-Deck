//! Shared page marks: stores near each other through one base share one mark.
//!
//! Every plain store to guest memory is followed by its [`Op::Mark`]: the pages of its first and its last byte are
//! marked written, for the GPU's copies of guest memory. Stores through one value of a base register, at constant
//! offsets from it, in one straight run (no call, SVC, fence or atomic between them), mark at most
//! two pages between them when they span 4 KB or less: one mark over the whole span, where the run ends, does what
//! theirs did. Most of a function's stores are such runs (a structure filled in, registers saved to a frame).
//!
//! What a mark is for decides where the shared one may go. The GPU reads the marks when the guest submits work or
//! signals it (an SVC, a call into the host), never in the middle of a run, so a mark moved to the run's end (still
//! before any call, SVC, branch or the register's next value) is seen when every one of the stores' marks would have
//! been. Stores through SP mark nothing to begin with; atomic and exclusive stores keep their own marks.
//!
//! The same holds past a branch: a mark that every way on from it follows with another through the same value is left
//! out, and the others cover its bytes too ([`sink_marks`]).

use mir::{BinOp, BlockId, BlockOrigin, Dest, Edge, Function, Loc, Op, Space, Term, Type, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The widest span one shared mark covers: wider and a page between its first and last could go unmarked.
const SPAN: i64 = 4096;

/// Upper bound on a tracked intra-block stack frame allocation (`SUB SP, SP, #N`) considered provably on the stack.
const MAX_STACK_FRAME: i64 = 1024 * 1024;

/// What [`share_marks`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MarkStats {
    /// Plain stores through a base register that it looked at.
    pub stores: usize,
    /// Groups of two or more that now share one mark.
    pub groups: usize,
    /// The stores of those groups.
    pub grouped: usize,
    /// Marks left out for one that every way on from them makes.
    pub sunk: usize,
}

impl std::ops::AddAssign for MarkStats {
    fn add_assign(&mut self, o: MarkStats) {
        self.stores += o.stores;
        self.groups += o.groups;
        self.grouped += o.grouped;
        self.sunk += o.sunk;
    }
}

/// `f` with the page marks of each group of stores shared, provably stack-derived marks dropped, and
/// loop-invariant marks hoisted out of single-block self-loops; what it did.
pub fn share_marks(f: &mut Function) -> MarkStats {
    let mut stats = MarkStats::default();
    let nb = f.block_count();
    let mut marked = false;
    for b in 0..nb {
        let b = BlockId(b as u32);
        if f.block(b).insts.iter().any(|&v| matches!(f.inst(v).op, Op::Mark { .. })) {
            marked = true;
            stats += share_in(f, b);
        }
    }
    if marked {
        hoist_self_loop_marks(f, nb);
        stats.sunk = sink_marks(f);
    }
    stats
}

/// A mark through the value a register has at its block's start or at its end: its place in the block, the register's
/// value, and the bytes from there.
#[derive(Clone, Copy)]
struct Own {
    at: usize,
    base: Value,
    span: (i64, i64),
    /// Where its own store's bytes start, from the register's value: an address written on every way to it.
    stored: i64,
}

/// What [`sink_marks`] reads of a block, by register: the first mark through the value it has at the block's start and
/// the last one through the value it has at its end, with nothing between the mark and that end that a mark may not
/// move over; and whether the block has neither a new value for it nor such a thing.
#[derive(Default)]
struct Ends {
    first: HashMap<u8, Own>,
    last: HashMap<u8, Own>,
    through: Vec<bool>,
}

/// What may lie between a store and its mark: no call, SVC, fence or atomic.
fn moves_over(op: &Op) -> bool {
    op.is_pure()
        || matches!(
            op,
            Op::Get(_) | Op::Set(..) | Op::Load { order: None, .. } | Op::Store { order: None, .. } | Op::Mark { .. }
        )
}

/// Whether the instruction at `i` of `insts` is the mark of a plain store, which it follows, or of a pair of them
/// (STP), whose second it follows and whose first is at its address.
fn marks_store(f: &Function, insts: &[Value], i: usize) -> bool {
    let Op::Mark { addr, .. } = f.inst(insts[i]).op else { return false };
    let plain = |j: usize| match f.inst(insts[j]).op {
        Op::Store { addr, space: Space::Guest, order: None, .. } => Some(addr),
        _ => None,
    };
    i > 0 && (plain(i - 1) == Some(addr) || (i > 1 && plain(i - 1).is_some() && plain(i - 2) == Some(addr)))
}

fn ends(f: &Function, b: BlockId) -> Ends {
    let insts = &f.block(b).insts;
    let mut e = Ends { through: vec![true; 31], ..Ends::default() };
    let mut origin: HashMap<Value, (u8, Value, i64)> = HashMap::new();
    for (at, &v) in insts.iter().enumerate() {
        match f.inst(v).op {
            Op::Get(Loc::X(reg)) => _ = origin.insert(v, (reg, v, 0)),
            Op::Bin(BinOp::Add, a, k) => {
                if let (Some(&(reg, base, offset)), &Op::Const { value, .. }) = (origin.get(&a), &f.inst(k).op) {
                    origin.insert(v, (reg, base, offset.wrapping_add(value as u64 as i64)));
                }
            }
            Op::Set(Loc::X(reg), _) => {
                origin.retain(|_, o| o.0 != reg);
                e.last.remove(&reg);
                e.through[usize::from(reg)] = false;
            }
            // (an atomic's mark follows it: that one stays)
            Op::Mark { addr, bytes } if at > 0 && moves_over(&f.inst(insts[at - 1]).op) => {
                if let Some(&(reg, base, offset)) = origin.get(&addr) {
                    let span = (offset, offset.saturating_add(i64::from(bytes)));
                    let own = Own { at, base, span, stored: offset };
                    e.last.insert(reg, own);
                    if e.through[usize::from(reg)] {
                        e.first.entry(reg).or_insert(own);
                    }
                }
            }
            ref op if moves_over(op) => {}
            _ => {
                e.last.clear();
                e.through.fill(false);
            }
        }
    }
    e
}

/// Marks left out where every way on from them makes another through the same value: that one's span grows to cover
/// theirs. A mark moves over what a shared one may within its block, and over no edge that polls or closes a loop. How
/// many it left out. (A way to the wider mark that did not come by the one left out stored nothing at the bytes added:
/// of those below its own store, the mark's start is that store's address less their number and no less than 0, so that
/// it stays an address of guest memory, as the writer's index of the page bitmap takes it to be.)
fn sink_marks(f: &mut Function) -> usize {
    let nb = f.block_count();
    let mut ends: Vec<Ends> = (0..nb).map(|b| ends(f, BlockId(b as u32))).collect();
    // (the blocks after each, if a mark may move over every way out of it)
    let closing = crate::polls::closing(&f.succs(), f.start.0 as usize);
    let next: Vec<Vec<usize>> = (0..nb)
        .map(|b| {
            let term = f.block(BlockId(b as u32)).term.as_ref().expect("a verified function");
            let to = |e: Edge| match e.to {
                Dest::Block(t) if !e.poll && !closing.contains(&(b, t.0 as usize)) => Some(t.0 as usize),
                _ => None,
            };
            // (a jump table's is out too, for an address it does not hold)
            let on = || term.edges().into_iter().map(to).collect::<Option<_>>();
            (!term.exposes_state()).then(on).flatten().unwrap_or_default()
        })
        .collect();
    let mut gone: Vec<HashSet<usize>> = vec![HashSet::new(); nb];
    for b in 0..nb {
        let mut regs: Vec<u8> = ends[b].last.keys().copied().collect();
        regs.sort_unstable();
        for reg in regs {
            let mark = ends[b].last[&reg];
            let (mut way, mut met, mut to) = (next[b].clone(), HashSet::new(), Vec::new());
            let mut all = !way.is_empty();
            while let Some(s) = way.pop().filter(|_| all) {
                if !met.insert(s) {
                } else if let Some(m) = ends[s].first.get(&reg) {
                    let span = (m.span.0.min(mark.span.0), m.span.1.max(mark.span.1));
                    all = span.1.saturating_sub(span.0) <= SPAN;
                    to.push((s, Own { span, ..*m }));
                } else {
                    all = ends[s].through[usize::from(reg)] && !next[s].is_empty();
                    way.extend(&next[s]);
                }
            }
            if !all {
                continue;
            }
            for (s, m) in to {
                ends[s].first.insert(reg, m);
                ends[s].last.entry(reg).and_modify(|l| {
                    if l.at == m.at {
                        *l = m
                    }
                });
            }
            gone[b].insert(mark.at);
            ends[b].first.retain(|_, m| m.at != mark.at);
        }
    }
    let sunk = gone.iter().map(HashSet::len).sum();
    for (b, gone) in gone.iter().enumerate() {
        if gone.is_empty() && ends[b].first.is_empty() {
            continue;
        }
        let b = BlockId(b as u32);
        let first: HashMap<usize, Own> = ends[b.0 as usize].first.values().map(|m| (m.at, *m)).collect();
        let mut insts = Vec::new();
        for (at, v) in f.block(b).insts.clone().into_iter().enumerate() {
            match (first.get(&at), f.inst(v).op.clone()) {
                _ if gone.contains(&at) => {}
                (Some(m), Op::Mark { bytes, .. }) if i64::from(bytes) != m.span.1 - m.span.0 => {
                    let constant =
                        |f: &mut Function, k: i64| f.detached(Op::Const { ty: Type::I64, value: u128::from(k as u64) });
                    let bytes = u32::try_from(m.span.1 - m.span.0).expect("a span of 4 KB at most");
                    if m.span.0 < m.stored {
                        let (k, less) = (constant(f, m.stored), constant(f, m.stored - m.span.0));
                        let stored = f.detached(Op::Bin(BinOp::Add, m.base, k));
                        let addr = f.detached(Op::Bin(BinOp::USubSat, stored, less));
                        insts.extend([k, less, stored, addr, f.detached(Op::Mark { addr, bytes })]);
                    } else {
                        let k = constant(f, m.span.0);
                        let addr = f.detached(Op::Bin(BinOp::Add, m.base, k));
                        insts.extend([k, addr, f.detached(Op::Mark { addr, bytes })]);
                    }
                }
                _ => insts.push(v),
            }
        }
        f.set_insts(b, insts);
    }
    sunk
}

/// Hoist loop-invariant `Op::Mark`s out of single-block self-loops (no calls, SVCs, fences or atomics inside the loop).
/// If a block `b` branches back to itself on one edge and exits to a single non-self block on the other, any `Op::Mark`
/// of a plain store or a pair of them (STP) whose address is `X(reg) + const` where `X(reg)` is never written in `b`
/// marks the exact same page(s) every iteration. We remove it from `b` and emit it once on the loop's exit edge.
fn hoist_self_loop_marks(f: &mut Function, nb: usize) {
    let constant = |f: &Function, v: Value| match f.inst(v).op {
        Op::Const { ty: Type::I64, value } => Some(value as u64 as i64),
        _ => None,
    };

    for bi in 0..nb {
        let b = BlockId(bi as u32);
        let Some(Term::Branch { cond, then, otherwise }) = f.block(b).term.clone() else {
            continue;
        };
        let (self_is_then, self_edge, exit_edge) = match (then, otherwise) {
            (t, o) if matches!(t.to, Dest::Block(x) if x == b) && !matches!(o.to, Dest::Block(x) if x == b) => {
                (true, t, o)
            }
            (t, o) if matches!(o.to, Dest::Block(x) if x == b) && !matches!(t.to, Dest::Block(x) if x == b) => {
                (false, o, t)
            }
            _ => continue,
        };
        // A polled back edge can yield the virtual core to another guest thread while the loop is still running;
        // deferring marks to the exit would leave writes unmarked across the poll (or forever in an infinite loop).
        if self_edge.poll {
            continue;
        }

        let insts = f.block(b).insts.clone();
        let mut written_x = [false; 31];
        let mut has_barrier = false;
        for &v in &insts {
            match f.inst(v).op {
                Op::Set(Loc::X(r), _) => written_x[usize::from(r)] = true,
                ref op if op.is_pure() => {}
                Op::Get(_)
                | Op::Set(..)
                | Op::Load { order: None, .. }
                | Op::Store { order: None, .. }
                | Op::Mark { .. } => {}
                _ => {
                    has_barrier = true;
                    break;
                }
            }
        }
        if has_barrier {
            continue;
        }

        // Track values equal to invariant X(reg) + const
        let mut inv: HashMap<Value, (u8, i64)> = HashMap::new();
        let mut hoisted: Vec<(u8, i64, u32)> = Vec::new();
        let mut seen: HashSet<(u8, i64, u32)> = HashSet::new();
        let mut drop_idx: Vec<bool> = vec![false; insts.len()];

        for (i, &v) in insts.iter().enumerate() {
            match f.inst(v).op {
                Op::Get(Loc::X(r)) if !written_x[usize::from(r)] => {
                    inv.insert(v, (r, 0));
                }
                Op::Bin(BinOp::Add, a, k) => {
                    if let (Some(&(r, off)), Some(k)) = (inv.get(&a), constant(f, k)) {
                        inv.insert(v, (r, off.wrapping_add(k)));
                    }
                }
                Op::Bin(BinOp::Sub, a, k) => {
                    if let (Some(&(r, off)), Some(k)) = (inv.get(&a), constant(f, k)) {
                        inv.insert(v, (r, off.wrapping_sub(k)));
                    }
                }
                Op::Mark { addr, bytes } => {
                    if marks_store(f, &insts, i)
                        && let Some(&(r, off)) = inv.get(&addr)
                    {
                        drop_idx[i] = true;
                        if seen.insert((r, off, bytes)) {
                            hoisted.push((r, off, bytes));
                        }
                    }
                }
                _ => {}
            }
        }

        if hoisted.is_empty() {
            continue;
        }

        // Rebuild loop block without hoisted marks
        let kept: Vec<Value> = insts.iter().enumerate().filter_map(|(i, &v)| (!drop_idx[i]).then_some(v)).collect();
        f.set_insts(b, kept);

        // Emit a fresh exit trampoline block holding the hoisted marks once, then jumping to `exit_edge`
        let exit_blk = f.add_block_of(f.block(b).pc, BlockOrigin::Edit);
        for (r, off, bytes) in hoisted {
            let base = f.push(exit_blk, Op::Get(Loc::X(r)));
            let addr = if off == 0 {
                base
            } else {
                let k = f.push(exit_blk, Op::Const { ty: Type::I64, value: u128::from(off as u64) });
                f.push(exit_blk, Op::Bin(BinOp::Add, base, k))
            };
            f.push(exit_blk, Op::Mark { addr, bytes });
        }
        f.terminate(exit_blk, Term::Jump(exit_edge));

        let new_term = if self_is_then {
            Term::Branch { cond, then: self_edge, otherwise: Edge::new(Dest::Block(exit_blk), false) }
        } else {
            Term::Branch { cond, then: Edge::new(Dest::Block(exit_blk), false), otherwise: self_edge }
        };
        f.terminate(b, new_term);
    }
}

/// Where a value points: `base` (a read of X`reg` as it was at `epoch`) plus `offset`.
#[derive(Clone, Copy)]
struct Origin {
    reg: u8,
    epoch: u32,
    base: Value,
    offset: i64,
}

/// The marks of the stores through one value of a register (a register between two of its writes) in the current
/// run.
struct Group {
    base: Value,
    /// (the mark's place in the block, its first byte's offset, its bytes)
    marks: Vec<(usize, i64, u32)>,
}

/// One mark to write before the instruction at a place of the block: `bytes` from `base + offset`.
struct Shared {
    base: Value,
    offset: i64,
    bytes: u32,
}

struct Run {
    /// By register and its value's epoch: a value of a register still used after the register's next write (the
    /// old value, forwarded) is a group of its own, from its own base.
    groups: BTreeMap<(u8, u32), Group>,
    dropped: Vec<bool>,
    before: BTreeMap<usize, Vec<Shared>>,
    stats: MarkStats,
}

impl Run {
    /// The group of `key` done, its shared mark (if it has one) placed before instruction `at`.
    fn flush(&mut self, key: (u8, u32), at: usize) {
        let Some(g) = self.groups.remove(&key) else { return };
        self.stats.stores += g.marks.len();
        let lo = g.marks.iter().map(|&(_, o, _)| o).min().expect("a group has a mark");
        let hi = g.marks.iter().map(|&(_, o, n)| o + i64::from(n)).max().expect("a group has a mark");
        if g.marks.len() < 2 || hi - lo > SPAN {
            return;
        }
        for &(i, _, _) in &g.marks {
            self.dropped[i] = true;
        }
        let bytes = u32::try_from(hi - lo).expect("a span of 4 KB at most");
        self.before.entry(at).or_default().push(Shared { base: g.base, offset: lo, bytes });
        self.stats.groups += 1;
        self.stats.grouped += g.marks.len();
    }

    fn flush_all(&mut self, at: usize) {
        let keys: Vec<(u8, u32)> = self.groups.keys().copied().collect();
        for k in keys {
            self.flush(k, at);
        }
    }
}

/// Where a stack-derived value points relative to the `SP` at the start of `epoch`.
#[derive(Clone, Copy)]
struct SpOrigin {
    epoch: u32,
    offset: i64,
}

fn share_in(f: &mut Function, b: BlockId) -> MarkStats {
    let insts = f.block(b).insts.clone();
    let mut run = Run {
        groups: BTreeMap::new(),
        dropped: vec![false; insts.len()],
        before: BTreeMap::new(),
        stats: MarkStats::default(),
    };
    let mut epoch = [0u32; 31];
    let mut origin: HashMap<Value, Origin> = HashMap::new();
    let mut sp_epoch = 0u32;
    let mut sp_cur = 0i64;
    let mut sp_hi = 0i64;
    let mut sp_origin: HashMap<Value, SpOrigin> = HashMap::new();
    let mut sp_reg: [Option<SpOrigin>; 31] = [None; 31];
    let mut dropped_sp = 0usize;
    let constant = |f: &Function, v: Value| match f.inst(v).op {
        Op::Const { ty: Type::I64, value } => Some(value as u64 as i64),
        _ => None,
    };

    for (i, &v) in insts.iter().enumerate() {
        match f.inst(v).op {
            Op::Get(Loc::Sp) => {
                sp_origin.insert(v, SpOrigin { epoch: sp_epoch, offset: sp_cur });
            }
            Op::Get(Loc::X(reg)) => {
                if let Some(so) = sp_reg[usize::from(reg)]
                    && so.epoch == sp_epoch
                {
                    sp_origin.insert(v, so);
                }
                origin.insert(v, Origin { reg, epoch: epoch[usize::from(reg)], base: v, offset: 0 });
            }
            Op::Bin(BinOp::Add, a, k) => {
                if let (Some(so), Some(k)) = (sp_origin.get(&a).copied(), constant(f, k))
                    && let Some(offset) = so.offset.checked_add(k)
                {
                    sp_origin.insert(v, SpOrigin { epoch: so.epoch, offset });
                }
                if let (Some(o), Some(k)) = (origin.get(&a).copied(), constant(f, k)) {
                    origin.insert(v, Origin { offset: o.offset.wrapping_add(k), ..o });
                }
            }
            Op::Bin(BinOp::Sub, a, k) => {
                if let (Some(so), Some(k)) = (sp_origin.get(&a).copied(), constant(f, k))
                    && let Some(offset) = so.offset.checked_sub(k)
                {
                    sp_origin.insert(v, SpOrigin { epoch: so.epoch, offset });
                }
                if let (Some(o), Some(k)) = (origin.get(&a).copied(), constant(f, k)) {
                    origin.insert(v, Origin { offset: o.offset.wrapping_sub(k), ..o });
                }
            }
            Op::Set(Loc::Sp, val) => {
                if let Some(so) = sp_origin.get(&val).copied()
                    && so.epoch == sp_epoch
                {
                    if so.offset < sp_cur {
                        if sp_hi.checked_sub(so.offset).is_some_and(|frame| frame <= MAX_STACK_FRAME) {
                            sp_cur = so.offset;
                        } else {
                            sp_epoch += 1;
                            sp_cur = 0;
                            sp_hi = 0;
                        }
                    } else {
                        sp_cur = so.offset;
                        if sp_cur > sp_hi {
                            sp_hi = sp_cur;
                        }
                    }
                } else {
                    sp_epoch += 1;
                    sp_cur = 0;
                    sp_hi = 0;
                }
            }
            Op::Set(Loc::X(reg), val) => {
                // (the register's next value: its reads from here are another group's; the old value's group goes on,
                // its base still the value it was)
                epoch[usize::from(reg)] += 1;
                sp_reg[usize::from(reg)] = sp_origin.get(&val).copied().filter(|so| so.epoch == sp_epoch);
            }
            Op::Mark { addr, bytes } => {
                let plain_store = marks_store(f, &insts, i);
                if plain_store
                    && let Some(so) = sp_origin.get(&addr).copied()
                    && so.epoch == sp_epoch
                    && so.offset >= sp_cur
                    && so.offset.checked_add(i64::from(bytes)).is_some_and(|end| end <= sp_hi)
                {
                    run.dropped[i] = true;
                    dropped_sp += 1;
                    continue;
                }
                match origin.get(&addr).copied() {
                    Some(o) if plain_store => {
                        let g = run.groups.entry((o.reg, o.epoch)).or_insert(Group { base: o.base, marks: Vec::new() });
                        g.marks.push((i, o.offset, bytes));
                    }
                    _ => {} // (an address the pass does not follow, or an atomic's mark: it keeps its own)
                }
            }
            // (what a run may hold: pure ops, a fast path's among them (its helper touches no memory and is no call
            // into the host), the state's reads and writes, plain loads and stores)
            ref op if op.is_pure() => {}
            Op::Get(_) | Op::Set(..) | Op::Load { order: None, .. } | Op::Store { order: None, .. } => {}
            // (calls, SVCs, fences, atomics and exclusives end the run: its marks go before them)
            _ => {
                run.flush_all(i);
                sp_reg = [None; 31];
            }
        }
    }
    run.flush_all(insts.len());
    if run.stats.groups == 0 && dropped_sp == 0 {
        return run.stats;
    }

    let mut out = Vec::with_capacity(insts.len());
    for i in 0..=insts.len() {
        for s in run.before.remove(&i).unwrap_or_default() {
            let addr = if s.offset == 0 {
                s.base
            } else {
                let k = f.detached(Op::Const { ty: Type::I64, value: u128::from(s.offset as u64) });
                let a = f.detached(Op::Bin(BinOp::Add, s.base, k));
                out.extend([k, a]);
                a
            };
            out.push(f.detached(Op::Mark { addr, bytes: s.bytes }));
        }
        if i < insts.len() && !run.dropped[i] {
            out.push(insts[i]);
        }
    }
    f.set_insts(b, out);
    run.stats
}
