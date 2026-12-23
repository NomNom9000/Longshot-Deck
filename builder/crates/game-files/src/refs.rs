//! Where a mod's code goes by a fixed distance: a mod made for the console links its code module (`exefs/subsdk<n>`)
//! where the console's loader puts it alone, so its patches in main branch to it, and its code branches back, by
//! distances that are right at that one place. `image::fits` reads them to tell which mods can be built in together.
//!
//! In a module only code its entries reach is read (as [`crate::links`] does), so a literal that reads as a branch is
//! none; code reached only through a table of offsets is not seen. Of its data only what a relocation makes a pointer.
//! What the code does with an address it makes is told by [`crate::follow`].

use crate::follow::follow;
use crate::le::le32;
use crate::links::{adr_refs, relocated};
use crate::nso::{DT_FINI, DT_INIT, Nso};
use crate::patches::{Kind, PatchFile, Written};
use a64::{Addr, Flow, Insn, LsKind};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

/// One place a mod's code goes to outside the module the code is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ref {
    /// The instruction, or the word of data that holds a pointer, from the start of its module.
    pub at: u64,
    /// Where it goes, from the start of the same module.
    pub to: i64,
    /// What it does there.
    pub way: Way,
}

/// Where each address a module makes is used outside it, by the instruction that makes it: the same wherever the module
/// is, so it is worked out once.
pub type Followed = RefCell<HashMap<u64, Vec<Ref>>>;

/// What an instruction does with the place it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// A branch: the code goes there and does not come back.
    Jump,
    /// A call.
    Call,
    /// It reads or writes there, or (in a patch) takes ADRP's page.
    Data,
    /// It has the address, which may be code's, and nothing shows what for.
    Address,
    /// It may use that place or one near it: nothing shows whether, or which.
    Unknown,
}

impl Way {
    /// Whether what is there is run.
    pub fn runs(self) -> bool {
        matches!(self, Way::Jump | Way::Call)
    }

    /// Whether it names the very place, which may be code's.
    pub fn names(self) -> bool {
        self.runs() || self == Way::Address
    }

    /// Whether the code shows that it uses what is there.
    pub fn uses(self) -> bool {
        self.runs() || self == Way::Data
    }

    /// How much it shows, against another way to the same place.
    pub(crate) fn shows(self) -> u8 {
        match self {
            Way::Unknown => 0,
            Way::Address => 1,
            Way::Data => 2,
            Way::Call => 3,
            Way::Jump => 4,
        }
    }
}

/// Where the branch, the call or the literal load `insn` at `pc` of a module of `size` bytes goes outside it.
fn direct(insn: &Insn, pc: u64, size: u64) -> Option<Ref> {
    let (offset, bytes, way) = match (insn.flow(), insn) {
        (Flow::Jump { offset } | Flow::CondJump { offset }, _) => (offset, 4, Way::Jump),
        (Flow::Call { offset }, _) => (offset, 4, Way::Call),
        // (a prefetch reads nothing the program sees)
        (_, Insn::LoadStore { kind: LsKind::Prefetch, .. }) => return None,
        (_, Insn::LoadStore { addr: Addr::Literal { imm }, size, .. }) => (*imm, i64::from(size.bytes()), Way::Data),
        _ => return None,
    };
    let (to, size) = (pc as i64 + offset, size as i64);
    let (whole, part) = (to >= size || to + bytes <= 0, to < 0 || to + bytes > size);
    // (a load that runs over the start or the end may drop what it read too much)
    let (to, way) = if whole { (to, way) } else { (if to < 0 { to } else { size }, Way::Unknown) };
    part.then_some(Ref { at: pc, to, way })
}

/// What mod `name`'s patch files leave of main, by offset: of two of its files that write one byte, the later one's,
/// where it puts the game's own byte back too (`written`: each file's bytes as it has them, empty with a single file).
pub fn writes_of(name: &str, files: &[PatchFile], written: &Written) -> BTreeMap<u64, u8> {
    let its = |i: usize| {
        let f = &files[i];
        f.mod_name == name && (f.takes() || f.kind == Kind::Empty && f.on)
    };
    let kept = (0..files.len()).filter(|&i| its(i)).flat_map(|i| files[i].writes.iter().copied());
    // (in the files' order: a file's bytes as written hold those it kept)
    kept.chain(written.iter().filter(|w| its(w.1)).map(|&(off, _, byte)| (off, byte))).collect()
}

/// Where the code that `writes` put into `main` (of `size` bytes in the image) goes outside it. An instruction left as
/// the game has it is none of the mod's.
pub fn of_patches(main: &Nso, size: u64, writes: &BTreeMap<u64, u8>) -> Vec<Ref> {
    // (the code and the padding after it, where a patch may put code of its own)
    let code = main.segments[0].offset..main.segments[1].offset;
    let mut words = BTreeMap::new();
    for (&off, &byte) in writes.range(code) {
        let at = off & !3;
        let word = words.entry(at).or_insert_with(|| le32(&main.image, at as usize).to_le_bytes());
        word[(off & 3) as usize] = byte;
    }
    words
        .into_iter()
        .map(|(at, word)| (at, u32::from_le_bytes(word)))
        .filter(|&(at, word)| word != le32(&main.image, at as usize))
        .filter_map(|(at, word)| {
            let insn = a64::decode(word)?;
            let taken = || {
                let to = insn.adr_target(at).filter(|&to| to >= size)?;
                let way = if matches!(insn, Insn::Adr { page: true, .. }) { Way::Data } else { Way::Address };
                Some(Ref { at, to: to as i64, way })
            };
            direct(&insn, at, size).or_else(taken)
        })
        .collect()
}

/// Where a mod's module `nso` (of `size` bytes in the image) goes outside it: the code its entries reach, what `from`,
/// the places its mod's patches enter it at, do, and the pointers in its data. `known`: what was found of its
/// addresses before.
pub fn of_module(nso: &Nso, size: u64, from: &[u64], known: &Followed) -> Vec<Ref> {
    let mut todo = vec![nso.segments[0].offset];
    todo.extend(nso.eh_funcs.iter().chain(&nso.entries).chain(from));
    todo.extend(nso.symbols.iter().filter(|s| s.defined && s.is_function()).map(|s| s.value));
    todo.extend([DT_INIT, DT_FINI].iter().filter_map(|t| nso.dynamic.get(t)).flatten());
    todo.extend(relocated(nso).map(|r| r.1));
    let mut out = reached(nso, size, todo, known);
    let past = relocated(nso).filter(|&(_, to)| to >= size);
    out.extend(past.map(|(at, to)| Ref { at, to: to as i64, way: Way::Address }));
    out
}

/// Where the functions of `nso` start that its symbols, its unwind table and its entries name.
pub fn starts(nso: &Nso) -> HashSet<u64> {
    let named = nso.symbols.iter().filter(|s| s.defined && s.is_function()).map(|s| s.value);
    named.chain(nso.eh_funcs.iter().chain(&nso.entries).copied()).collect()
}

/// Whether `at` is an instruction of `nso`'s code (the zeros between two functions are none).
pub fn is_code(nso: &Nso, at: u64) -> bool {
    let text = nso.segments[0].offset..nso.segments[0].offset + nso.segments[0].size;
    let word = |at: u64| le32(&nso.image, at as usize);
    text.contains(&at) && at.is_multiple_of(4) && word(at) >> 16 != 0 && a64::decode(word(at)).is_some()
}

/// Where the code of `nso` entered at `from` leaves the module by a branch, from the module's start: the code itself,
/// not what it calls.
pub fn leaves(nso: &Nso, size: u64, from: u64) -> Vec<i64> {
    let (mut todo, mut seen, mut out) = (vec![from], HashSet::new(), Vec::new());
    while let Some(pc) = todo.pop() {
        if !is_code(nso, pc) || !seen.insert(pc) {
            continue;
        }
        let Some(insn) = a64::decode(le32(&nso.image, pc as usize)) else { continue };
        let (next, to) = match insn.flow() {
            Flow::Next | Flow::Svc | Flow::Call { .. } | Flow::CallReg => (true, None),
            Flow::Jump { offset } => (false, Some(pc.wrapping_add_signed(offset))),
            Flow::CondJump { offset } => (true, Some(pc.wrapping_add_signed(offset))),
            Flow::JumpReg | Flow::Return | Flow::Trap => (false, None),
        };
        todo.extend(next.then_some(pc + 4));
        match to {
            Some(to) if to >= size => out.push(to as i64),
            to => todo.extend(to),
        }
    }
    out
}

/// Where the code reached from `todo` goes outside `nso`. An address the code takes is followed too where all that is
/// reached from it is code: a text or a table is not.
fn reached(nso: &Nso, size: u64, todo: Vec<u64>, known: &Followed) -> Vec<Ref> {
    let mut all = Walk::default();
    all.walk(nso, size, todo, &HashSet::new());
    let mut tried = HashSet::new();
    while let Some(at) = all.taken.pop() {
        if all.seen.contains(&at) || !tried.insert(at) {
            continue;
        }
        let mut its = Walk::default();
        if its.walk(nso, size, vec![at], &all.seen) {
            all.seen.extend(its.seen);
            all.out.extend(its.out);
            all.taken.extend(its.taken);
            all.adrs.extend(its.adrs);
        }
    }
    let (text, mut known) = (nso.segments[0].offset..nso.segments[0].offset + nso.segments[0].size, known.borrow_mut());
    for pc in all.adrs {
        all.out.extend(known.entry(pc).or_insert_with(|| follow(nso, &text, size, pc)).iter());
    }
    all.out
}

/// What a walk through a module's code met.
#[derive(Default)]
struct Walk {
    seen: HashSet<u64>,
    /// Where it goes outside the module.
    out: Vec<Ref>,
    /// The addresses in the module it takes.
    taken: Vec<u64>,
    /// The instructions that make an address (ADR, ADRP).
    adrs: Vec<u64>,
}

impl Walk {
    /// Follows the code from `todo` past what is in `before`. Whether all of it is code (but for what follows a call,
    /// which may not come back).
    fn walk(&mut self, nso: &Nso, size: u64, todo: Vec<u64>, before: &HashSet<u64>) -> bool {
        let text = nso.segments[0].offset..nso.segments[0].offset + nso.segments[0].size;
        let mut todo: Vec<(u64, bool)> = todo.into_iter().map(|at| (at, false)).collect();
        let mut code = true;
        while let Some((pc, after_call)) = todo.pop() {
            if !is_code(nso, pc) {
                // (a branch out of the module is a reference, noted where it is)
                code &= after_call || pc >= size;
                continue;
            }
            if before.contains(&pc) || !self.seen.insert(pc) {
                continue;
            }
            let Some(insn) = a64::decode(le32(&nso.image, pc as usize)) else { continue };
            self.out.extend(direct(&insn, pc, size));
            self.adrs.extend(matches!(insn, Insn::Adr { .. }).then_some(pc));
            let taken = adr_refs(nso, &text, pc, &insn).into_iter().filter(|(to, page)| !page && text.contains(to));
            self.taken.extend(taken.map(|r| r.0));
            match insn.flow() {
                Flow::Next | Flow::Svc => todo.push((pc + 4, false)),
                Flow::CallReg => todo.push((pc + 4, true)),
                Flow::Jump { offset } => todo.push((pc.wrapping_add_signed(offset), false)),
                Flow::CondJump { offset } => todo.extend([(pc + 4, false), (pc.wrapping_add_signed(offset), false)]),
                Flow::Call { offset } => todo.extend([(pc + 4, true), (pc.wrapping_add_signed(offset), false)]),
                Flow::JumpReg | Flow::Return | Flow::Trap => {}
            }
        }
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A branch and a literal load say where they go; one whose bytes are only in part the module's says too little.
    #[test]
    fn a_fixed_distance_out_of_the_module() {
        let at = |word: u32, to: i64| {
            let insn = a64::decode(word | (((to - 0x40) / 4) as u32 & 0x7_ffff) << 5).unwrap();
            direct(&insn, 0x40, 0x1000).map(|r| (r.to, r.way))
        };
        let (branch, load, wide, ahead) = (0x5400_0000, 0x5800_0000, 0x9c00_0000, 0xd800_0000);
        for (word, to, finds, what) in [
            (branch, 0xffc, None, "b.eq to the last word"),
            (branch, 0x1000, Some((0x1000, Way::Jump)), "b.eq to the end"),
            (branch, 0, None, "b.eq to the start"),
            (branch, -4, Some((-4, Way::Jump)), "b.eq in front"),
            (load, 0xff8, None, "ldr x0 of the last 8 bytes"),
            (load, 0xffc, Some((0x1000, Way::Unknown)), "ldr x0 over the end"),
            (load, 0x1000, Some((0x1000, Way::Data)), "ldr x0 of the end"),
            (load, -8, Some((-8, Way::Data)), "ldr x0 in front"),
            (load, -4, Some((-4, Way::Unknown)), "ldr x0 over the start"),
            (wide, 0xff4, Some((0x1000, Way::Unknown)), "ldr q0 over the end"),
            (ahead, 0x1000, None, "prfm of the end"),
        ] {
            assert_eq!(at(word, to), finds, "{what}");
        }
        let call = a64::decode(0x9400_03f0).unwrap(); // bl +0xfc0
        assert_eq!(direct(&call, 0x40, 0x1000).map(|r| (r.to, r.way)), Some((0x1000, Way::Call)));
    }
}
