//! Which mods with a code module (`exefs/subsdk<n>`) can be built into one game ([`keep`]).
//!
//! A module made for the console is linked for one address: where the loader puts it when it is the only one, right
//! after the game's `subsdk0`. Its mod's patches in main branch there by a fixed distance, and its code branches back
//! by one ([`game_files::refs`]). [`crate::build::layout`] puts the modules one after another, so of two such mods the
//! second module is somewhere else: its patches go into the first mod's code, and its own branches miss the game's.
//!
//! So each mod is looked at alone and in the set ([`verdict`]). When everything its code goes to is the same place of
//! the same module in both, it fits. A module that runs at any address (relocations and imports only) has no such
//! reference and fits anywhere. Where something moves, one of the two places is the one the mod was linked for: mostly
//! the one it has alone, but a mod can be made for its place behind another's too. Its code tells which: a hook that
//! comes back to the instruction after it, a hook at the start of a function of its module, and a call that reaches the
//! start of a function of the game's are hardly ever right by chance. A mod is left out where its code shows a
//! conflict:
//!
//! - its patches reach its module alone, and something else in the set;
//! - in the set none of its patches reaches its module, and not all of them reach the start of a function;
//! - a branch ends in the set where there is no code;
//! - more of its code is right alone than in the set, or its hooks all come back the same number of pages off;
//! - nothing shows either, and alone it uses what is in the game (or in its own module), which is what mods are linked
//!   for.
//!
//! A mod that was not linked for the place it has alone (all its patches reach its module in the set and none alone, or
//! a branch ends alone where there is no code) stays where nothing else shows whether it is right in the set, and the
//! build says that it is not sure. So does one whose code has an address out of its module and does nothing with it
//! that shows whose it is ([`game_files::refs::Way`]): the module's end is the first byte of the next one too.
//!
//! The set is all the mods first: where it holds no conflict, all stay. Otherwise the mods are taken from the end of
//! the list, as the mod lower in it wins a byte or a file two mods have: one stays when it and those taken before it
//! all fit together. Any other is left out whole (its modules, its patches, its hook sites; the game does not run its
//! scripts or cheats or serve its files either), since half of it would be worse than none. Two modules of one file
//! name never fit: the loader takes one file of a name. (Eden's layered exefs takes the first mod's file of a name, in
//! name order, and applies the other mod's patches over it all the same.) There the mod left out loses its code only,
//! its modules and code patches, and the rest of it stays on, as in the builds before mods were compared. One whose
//! code is the very same as a kept one's (two variants of a texture mod) loses only its copy of that code.
//!
//! Not seen: a distance the code holds as a number and adds as it runs; code reached only through a table; a patch of a
//! mod without a module that branches into the game's `sdk`, which moves with the modules (patches call it through
//! main's import stubs); a module with no patch made for its place behind another whose code calls no function start
//! (it is left out); the code patches of a mod whose module can't be had for a reason of its own, which stay in as they
//! always did; and a mod left out for one that itself goes only once a third is left out, where a fourth has taken the
//! place meanwhile.

use crate::build::{CODE_39BIT, Options, eden_size, load_slot, take_modules};
use build_base::{IoContext, Result};
use game_files::modules::ModuleFile;
use game_files::nso::Nso;
use game_files::patches::{Kind, PatchFile, Written};
use game_files::refs::{self, Ref, Way};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The size modules are placed by.
const PAGE: i64 = 0x1000;

/// A module in a layout: one of the game's, or a mod's (their index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    Game(usize),
    Mod(usize),
}

/// One module of a mod.
struct Module {
    /// Its index in the build's module files.
    file: usize,
    slot: usize,
    size: u64,
    nso: Nso,
    /// Where its functions start.
    starts: HashSet<u64>,
    /// Where its code goes outside it with its mod alone.
    refs: Vec<Ref>,
    followed: refs::Followed,
}

impl Module {
    fn new(file: usize, name: &str, nso: Nso) -> Module {
        let (slot, size, starts) = (load_slot(name), eden_size(&nso), refs::starts(&nso));
        Module { file, slot, size, nso, starts, refs: Vec::new(), followed: Default::default() }
    }
}

/// One mod with a code module.
struct Mod {
    name: String,
    modules: Vec<Module>,
    /// What its patches leave in main: code of its own too.
    writes: BTreeMap<u64, u8>,
    /// Where its patches go outside main.
    refs: Vec<Ref>,
}

impl Mod {
    /// With where its modules' code goes when it is the only mod.
    fn alone(mut self, game: &Game<'_>) -> Mod {
        let refs = code_refs(&self, game.main, &Places::of(&game.sizes, [&self].into_iter()));
        for (x, refs) in self.modules.iter_mut().zip(refs) {
            x.refs = refs;
        }
        self
    }

    /// Its module `who` is.
    fn module(&self, who: Who) -> Option<&Module> {
        self.modules.iter().find(|x| Who::Mod(x.file) == who)
    }
}

/// The game's modules.
struct Game<'a> {
    nsos: &'a [Nso],
    /// The slot and the size of each.
    sizes: Vec<(usize, u64)>,
    /// Where the functions of each start.
    starts: Vec<HashSet<u64>>,
    main: Who,
}

impl Game<'_> {
    /// `None` without a main.
    fn of(nsos: &[Nso]) -> Option<Game<'_>> {
        let main = Who::Game(nsos.iter().position(|m| m.name == "main")?);
        let sizes = nsos.iter().map(|m| (load_slot(&m.name), eden_size(m))).collect();
        Some(Game { nsos, sizes, starts: nsos.iter().map(refs::starts).collect(), main })
    }

    /// The module `who` and where its functions start, with those of `mods`.
    fn code<'a>(&'a self, who: Who, mods: &[&'a Mod]) -> Option<(&'a Nso, &'a HashSet<u64>)> {
        match who {
            Who::Game(i) => Some((&self.nsos[i], &self.starts[i])),
            Who::Mod(_) => mods.iter().find_map(|m| m.module(who)).map(|x| (&x.nso, &x.starts)),
        }
    }
}

/// Where each module is: its base and its size.
struct Places(Vec<(Who, u64, u64)>);

impl Places {
    /// The game's modules (`game`: slot and size) with those of `mods`, as [`crate::build::layout`] orders them.
    fn of<'a>(game: &[(usize, u64)], mods: impl Iterator<Item = &'a Mod>) -> Places {
        let mut order: Vec<(usize, Who, u64)> =
            game.iter().enumerate().map(|(i, &(slot, size))| (slot, Who::Game(i), size)).collect();
        order.extend(mods.flat_map(|m| &m.modules).map(|m| (m.slot, Who::Mod(m.file), m.size)));
        // (within one slot the game's module first, then the list's order)
        order.sort_by_key(|&(slot, who, _)| match who {
            Who::Game(i) => (slot, false, i),
            Who::Mod(i) => (slot, true, i),
        });
        let mut base = CODE_39BIT;
        Places(
            order
                .into_iter()
                .map(|(_, who, size)| {
                    let at = base;
                    base += size;
                    (who, at, size)
                })
                .collect(),
        )
    }

    /// What is `to` bytes from the start of `from`: the module and the offset in it.
    fn at(&self, from: Who, to: i64) -> Option<(Who, u64)> {
        let start = self.0.iter().find(|p| p.0 == from)?.1.wrapping_add_signed(to);
        self.0.iter().find(|p| (p.1..p.1 + p.2).contains(&start)).map(|p| (p.0, start - p.1))
    }
}

/// Where the code of each of `m`'s modules goes outside it in the layout `p`: the code its entries reach, and what the
/// mod's patches and its other modules enter it at.
fn code_refs(m: &Mod, main: Who, p: &Places) -> Vec<Vec<Ref>> {
    let mut from: Vec<BTreeSet<u64>> = vec![BTreeSet::new(); m.modules.len()];
    let enter = |who: Who, refs: &[Ref], from: &mut [BTreeSet<u64>]| {
        let mut new = false;
        for (to, at) in refs.iter().filter(|r| r.way.names()).filter_map(|r| p.at(who, r.to)) {
            if let Some(i) = m.modules.iter().position(|x| Who::Mod(x.file) == to) {
                new |= from[i].insert(at);
            }
        }
        new
    };
    enter(main, &m.refs, &mut from);
    loop {
        let refs: Vec<Vec<Ref>> = m
            .modules
            .iter()
            .zip(&from)
            .map(|(x, from)| {
                let from: Vec<u64> = from.iter().copied().collect();
                refs::of_module(&x.nso, x.size, &from, &x.followed)
            })
            .collect();
        let mut new = false;
        for (x, refs) in m.modules.iter().zip(&refs) {
            new |= enter(Who::Mod(x.file), refs, &mut from);
        }
        if !new {
            return refs;
        }
    }
}

/// What a mod's code says of its place in a set of mods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// It is right there.
    Right,
    /// Nothing shows that it is, or that it is not.
    Unsure,
    /// It is not: it needs the place of another.
    Wrong,
}

/// What the code of `m`, one of `mods`, says of its place in the game with all of them.
fn verdict(m: &Mod, mods: &[&Mod], game: &Game<'_>) -> Verdict {
    let main = game.main;
    let (alone, set) = (Places::of(&game.sizes, [m].into_iter()), Places::of(&game.sizes, mods.iter().copied()));
    let moved = |from: Who, r: &Ref| alone.at(from, r.to) != set.at(from, r.to);
    // (what a module reaches says nothing where that is no module's alone, but for a mod whose hooks move as well)
    let hooks: Vec<&Ref> = m.refs.iter().filter(|r| moved(main, r)).collect();
    let theirs = |x: &Module, r: &Ref| {
        let from = Who::Mod(x.file);
        moved(from, r) && (!hooks.is_empty() || alone.at(from, r.to).is_some())
    };
    if hooks.is_empty() && !m.modules.iter().any(|x| x.refs.iter().any(|r| theirs(x, r))) {
        return Verdict::Right;
    }

    let own = |to: Option<(Who, u64)>| to.and_then(|(who, at)| Some((m.module(who)?, at)));
    let code = |to: Option<(Who, u64)>| {
        let is = |(who, at)| game.code(who, mods).is_some_and(|(nso, _)| refs::is_code(nso, at));
        // (its own patches may put code in main where the game has none)
        to.is_some_and(|(who, at)| who == main && m.writes.contains_key(&at) || is((who, at)))
    };
    let start = |to: Option<(Who, u64)>| {
        to.and_then(|(who, at)| Some((game.code(who, mods)?, at))).is_some_and(|((_, starts), at)| starts.contains(&at))
    };
    if hooks.iter().any(|r| {
        let (here, there) = (alone.at(main, r.to), set.at(main, r.to));
        own(here).is_some() && own(there).is_none() || r.way.runs() && !code(there)
    }) {
        return Verdict::Wrong;
    }
    // (where its modules' code goes that moves: as it is entered alone, and as it is in the set)
    let of = |refs: &[Vec<Ref>]| -> Vec<(Who, Ref)> {
        let each = m.modules.iter().zip(refs);
        each.flat_map(|(x, refs)| refs.iter().filter(|r| theirs(x, r)).map(|r| (Who::Mod(x.file), *r))).collect()
    };
    let here = of(&m.modules.iter().map(|x| x.refs.clone()).collect::<Vec<_>>());
    let there = of(&code_refs(m, main, &set));
    if here.iter().chain(&there).any(|(w, r)| r.way.runs() && code(alone.at(*w, r.to)) && !code(set.at(*w, r.to))) {
        return Verdict::Wrong;
    }

    // How far from the instruction after it, in main, the code a hook enters comes back.
    let back = |p: &Places, r: &Ref| -> BTreeSet<i64> {
        let Some((x, at)) = own(p.at(main, r.to)).filter(|_| r.way == Way::Jump) else { return BTreeSet::new() };
        let base = |who: Who| p.0.iter().find(|p| p.0 == who).map_or(0, |p| p.1 as i64);
        let after = base(main) + r.at as i64 + 4;
        refs::leaves(&x.nso, x.size, at).iter().map(|to| base(Who::Mod(x.file)) + to - after).collect()
    };
    let backs: Vec<BTreeSet<i64>> = hooks.iter().map(|r| back(&set, r)).filter(|b| !b.is_empty()).collect();
    if let [first, rest @ ..] = backs.as_slice()
        && !backs.iter().any(|b| b.contains(&0))
        && first.iter().any(|by| by % PAGE == 0 && rest.iter().all(|b| b.contains(by)))
        // (a hook that replaces a function leaves for others: one of many is there by chance)
        && (first.len() == 1 || !rest.is_empty())
    {
        return Verdict::Wrong;
    }

    // How much goes where it is hardly ever right by chance: of the hooks, and of the code that goes `after` its module
    // or before it.
    let hooked = |p: &Places| {
        let right = |r: &&&Ref| own(p.at(main, r.to)).is_some() && (start(p.at(main, r.to)) || back(p, r).contains(&0));
        hooks.iter().filter(right).count()
    };
    let calls = |p: &Places, refs: &[(Who, Ref)], after: bool| {
        // (an address just past the module that is only kept is its own end as well, whatever starts there)
        let its_end = |w: Who, r: &Ref| r.way == Way::Address && m.module(w).is_some_and(|x| r.to == x.size as i64);
        let right =
            |(w, r): &&(Who, Ref)| r.way.names() && !its_end(*w, r) && (r.to > 0) == after && start(p.at(*w, r.to));
        refs.iter().filter(right).count()
    };
    let before = (hooked(&alone) + calls(&alone, &here, false)).cmp(&(hooked(&set) + calls(&set, &there, false)));
    let after = calls(&alone, &here, true).cmp(&calls(&set, &there, true));
    // (a mod's hooks are for its own module, or all for functions of another's: with neither the rest is chance)
    let lost =
        !hooks.iter().any(|r| own(set.at(main, r.to)).is_some()) && !hooks.iter().all(|r| start(set.at(main, r.to)));
    if lost || before.is_gt() || after.is_gt() {
        return Verdict::Wrong;
    }
    if after.is_lt() || before.is_lt() && !there.iter().any(|(_, r)| r.to > 0) {
        return Verdict::Right;
    }
    // (a branch that has code to run in the set only: the mod was not linked for the place it has alone)
    let not_alone = |from: Who, r: &Ref| r.way.runs() && code(set.at(from, r.to)) && !code(alone.at(from, r.to));
    let ruled_out =
        hooks.iter().any(|r| not_alone(main, r)) || here.iter().chain(&there).any(|(w, r)| not_alone(*w, r));
    let made_for_it = hooks.iter().all(|r| own(set.at(main, r.to)).is_some() && own(alone.at(main, r.to)).is_none());
    if before.is_lt() || ruled_out || made_for_it && !hooks.is_empty() {
        return Verdict::Unsure;
    }
    let its =
        |to: Option<(Who, u64)>| to.is_some_and(|(who, _)| matches!(who, Who::Game(_)) || m.module(who).is_some());
    let reaches = hooks.iter().any(|r| its(alone.at(main, r.to)))
        || here.iter().any(|(w, r)| r.way.uses() && its(alone.at(*w, r.to)));
    if reaches { Verdict::Wrong } else { Verdict::Unsure }
}

/// Whether `mods` can't all be had together.
fn clash(mods: &[&Mod], game: &Game<'_>) -> bool {
    let slots: Vec<(usize, &str)> =
        mods.iter().flat_map(|m| m.modules.iter().map(|x| (x.slot, m.name.as_str()))).collect();
    let of_a_name = slots.iter().enumerate().any(|(i, a)| slots[..i].iter().any(|b| a.0 == b.0 && a.1 != b.1));
    of_a_name || mods.iter().any(|m| verdict(m, mods, game) == Verdict::Wrong)
}

/// A mod left out.
struct Left {
    name: String,
    /// Its modules, by their index in the build's module files.
    modules: Vec<usize>,
    /// The kept mods whose modules need its place, in the list's order.
    others: Vec<String>,
    /// Those with a module of a file name it has one of too: it loses its code only.
    named: Vec<String>,
    /// The one of them that brings the very same code, when one does: nothing of the mod's is lost but the copy.
    same: Option<String>,
}

/// The mods of `files` with a module that is built, in the list's order, with where their code goes.
fn mods_of(game: &Game<'_>, files: &[ModuleFile], patches: &[PatchFile], written: &Written) -> Result<Vec<Mod>> {
    let Who::Game(main) = game.main else { return Ok(Vec::new()) };
    let mut names: Vec<&str> = Vec::new();
    for f in files.iter().filter(|f| f.built) {
        if !names.contains(&f.mod_name.as_str()) {
            names.push(&f.mod_name);
        }
    }
    let mut mods = Vec::new();
    for name in names {
        let mut modules = Vec::new();
        for (file, f) in files.iter().enumerate().filter(|(_, f)| f.built && f.mod_name == name) {
            let nso = Nso::parse(f.file.clone(), &std::fs::read(&f.path).at(&f.path)?)?;
            modules.push(Module::new(file, &f.file, nso));
        }
        let writes = refs::writes_of(name, patches, written);
        let refs = refs::of_patches(&game.nsos[main], game.sizes[main].1, &writes);
        mods.push(Mod { name: name.to_owned(), modules, writes, refs }.alone(game));
    }
    Ok(mods)
}

/// The build's module files and what the mods' patch files write.
struct Given<'a> {
    files: &'a [ModuleFile],
    patches: &'a [PatchFile],
    written: &'a Written,
}

/// Whether mods `a` and `b` bring the very same code: module files of one name and content, and patches that leave the
/// same bytes.
fn same_code(a: &Mod, b: &Mod, files: &[ModuleFile]) -> bool {
    let modules =
        |m: &Mod| m.modules.iter().map(|x| (&files[x.file].file, &files[x.file].hash)).collect::<BTreeSet<_>>();
    modules(a) == modules(b) && a.writes == b.writes
}

/// The mods left out: none where all fit together, otherwise those that do not fit with the ones lower in the list.
fn choose(mods: &[Mod], game: &Game<'_>, files: &[ModuleFile]) -> Vec<Left> {
    let (mut kept, mut left): (Vec<&Mod>, Vec<Left>) = Default::default();
    if !clash(&mods.iter().collect::<Vec<_>>(), game) {
        return left;
    }
    for m in mods.iter().rev() {
        let with = |k: &[&Mod]| clash(&k.iter().copied().chain([m]).collect::<Vec<_>>(), game);
        if !with(&kept) {
            kept.push(m);
            continue;
        }
        let same = kept.iter().find(|k| same_code(m, k, files)).map(|k| k.name.clone());
        let mut others: Vec<String> = kept.iter().filter(|k| with(&[**k])).map(|k| k.name.clone()).collect();
        if others.is_empty() {
            // (none by itself: only all of them together)
            others = kept.iter().map(|k| k.name.clone()).collect();
        }
        others.reverse();
        let of_a_name = |k: &&&Mod| k.modules.iter().any(|a| m.modules.iter().any(|b| a.slot == b.slot));
        let named = kept.iter().rev().filter(of_a_name).map(|k| k.name.clone()).collect();
        let modules = m.modules.iter().map(|x| x.file).collect();
        left.push(Left { name: m.name.clone(), modules, others, named, same });
    }
    left
}

/// What [`keep`] has to tell the player, each with its mod.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// The mods left out.
    pub left: Vec<(String, String)>,
    /// The mods that stay though nothing shows that their code is right there.
    pub unsure: Vec<(String, String)>,
    /// Those of `left` that lose their code only, each with the note its files get.
    pub code_only: Vec<(String, String)>,
}

impl Said {
    /// Leaves out each file of a mod without its code that has the game's own byte where a patch of a higher mod
    /// changes `main`'s code: it would put that byte back, and so be one of code ([`game_files::patches::collect`]).
    /// Asked once it is known which files are refused: there is nothing to undo of one that is.
    pub fn undo_no_code(&self, main: &Nso, files: &mut [PatchFile], written: &Written) {
        let code = main.segments[1].offset;
        for (name, note) in &self.code_only {
            for i in 0..files.len() {
                if files[i].mod_name != *name || !(files[i].kind.applies() || files[i].kind == Kind::Empty) {
                    continue;
                }
                let its = written.iter().filter(|w| w.1 == i && w.0 < code).map(|w| (w.0, w.2));
                let its: BTreeMap<u64, u8> = its.collect();
                let undone = |w: &(u64, usize, u8)| its.get(&w.0).is_some_and(|byte| *byte != w.2);
                if !its.is_empty() && written.iter().any(|w| w.1 < i && undone(w) && files[w.1].takes()) {
                    (files[i].kind, files[i].note) = (Kind::Unsupported, note.clone());
                }
            }
        }
    }
}

/// Of the mods whose modules are in `files` (the build's module files, in the list's order), those that can be built in
/// together over the game's modules `game` are kept; each other is left out whole, or its code where it has a module
/// of a kept one's file name, on `files` and `patches` (with `written`, what they write) with why. A module the image
/// could not place anyway ([`take_modules`], `hle` the host's functions) is left out first, as there: nothing has to
/// make room for it.
pub fn keep(
    game: &[Nso],
    files: &mut [ModuleFile],
    patches: &mut [PatchFile],
    written: &Written,
    hle: &BTreeSet<String>,
    log: &mut dyn FnMut(String),
) -> Result<Said> {
    let Some(game) = Game::of(game) else { return Ok(Said::default()) };
    let Picked { left, barred, unsure } = pick(&game, &Given { files, patches, written }, hle)?;
    for (i, note) in barred {
        let f = &mut files[i];
        log(format!("exefs: left out  {}/exefs/{} ({note})", f.mod_name, f.file));
        (f.built, f.note) = (false, note);
    }
    let (mut out, mut code_only) = (Vec::new(), Vec::new());
    for Left { name, modules, others, named, same } in left {
        let note = if let Some(k) = &same {
            format!("{k}, lower in the list, brings the same code: built with that one")
        } else {
            let (names, are, them) = match others.as_slice() {
                [one] => (one.clone(), "is", "it"),
                more => (more.join(" and "), "are", "them"),
            };
            if named.is_empty() {
                let needs =
                    format!("needs the same place in the game's memory as {names}, which {are} lower in the list");
                out.push((
                    name.clone(),
                    format!(
                        "{name} is left out of the game: its code {needs}. To use {name} instead, turn {names} off or \
                         move {name} below {them}, then build the game again."
                    ),
                ));
                format!(
                    "its code {needs}. To use this mod instead, turn {names} off or move this one below {them}, then \
                     build the game again"
                )
            } else {
                let has = if named.len() == 1 { "has" } else { "have" };
                let mut taken =
                    format!("{}, lower in the list, {has} a code module of the same file name", named.join(" and "));
                let rest: Vec<_> = others.iter().filter(|o| !named.contains(*o)).cloned().collect();
                if !rest.is_empty() {
                    let need = if rest.len() == 1 { "needs" } else { "need" };
                    taken += &format!(", and {} {need} the same place in the game's memory", rest.join(" and "));
                }
                out.push((
                    name.clone(),
                    format!(
                        "{name}'s code is left out of the game: {taken}. The rest of {name} stays on, so it may only \
                         half work. To use all of it, turn {names} off or move {name} below {them}. To go without it, \
                         turn {name} off. Then build the game again."
                    ),
                ));
                format!(
                    "this mod's code (its modules and code patches) is left out: {taken}. The rest of it stays on, so \
                     it may only half work. To use all of it, turn {names} off or move this one below {them}, then \
                     build the game again"
                )
            }
        };
        log(format!("exefs: left out  {name} ({note})"));
        for i in modules {
            let f = &mut files[i];
            (f.built, f.whole_mod, f.note) = (false, same.is_none() && named.is_empty(), note.clone());
        }
        // (one that writes only the game's own bytes too: it would undo another mod's patch there. Of a mod that loses
        // its code only, what puts code into the game)
        let its_code = same.is_none() && !named.is_empty();
        let goes =
            |p: &PatchFile| if its_code { p.kind == Kind::Code } else { p.kind.applies() || p.kind == Kind::Empty };
        for p in patches.iter_mut().filter(|p| p.mod_name == name && goes(p)) {
            (p.kind, p.note) = (Kind::Unsupported, note.clone());
        }
        if its_code {
            code_only.push((name, note));
        }
    }
    let unsure = unsure.into_iter().map(|(name, others)| {
        let others = others.join(" and ");
        let text = format!(
            "{name} is in the game with {others}, but its code does not show whether it works beside them. If the game \
             stops or misbehaves, turn {name} or {others} off, then build the game again."
        );
        log(format!("exefs: not sure  {name} (its code does not show whether its place beside {others} is right)"));
        (name, text)
    });
    Ok(Said { unsure: unsure.collect(), left: out, code_only })
}

/// What [`keep`] does.
struct Picked {
    left: Vec<Left>,
    /// The modules the image can't place beside the others, each by its index with why.
    barred: BTreeMap<usize, String>,
    /// The mods that stay with no sign that they are right there, each with the others whose code is in the game.
    unsure: Vec<(String, Vec<String>)>,
}

/// Which mods and modules of those `of` has [`keep`] leaves out.
fn pick(game: &Game<'_>, of: &Given<'_>, hle: &BTreeSet<String>) -> Result<Picked> {
    let opts = Options { hle: hle.clone(), ..Options::default() };
    let without = |out: &BTreeSet<usize>| -> Vec<ModuleFile> {
        let built = |(i, f): (usize, &ModuleFile)| ModuleFile { built: f.built && !out.contains(&i), ..f.clone() };
        of.files.iter().enumerate().map(built).collect()
    };
    // (what the image can't place once the modules of `out` are left out)
    let lost = |out: &BTreeSet<usize>| -> Result<Vec<(usize, String)>> {
        let asked = without(out);
        let mut placed = asked.clone();
        take_modules(game.nsos, &mut placed, &opts, &mut |_| {})?;
        let gone = asked.iter().zip(placed).enumerate().filter(|(_, (a, p))| a.built && !p.built);
        Ok(gone.map(|(i, (_, p))| (i, p.note)).collect())
    };
    let choice = |out: &BTreeSet<usize>| -> Result<Vec<Left>> {
        let files = without(out);
        let mods = mods_of(game, &files, of.patches, of.written)?;
        Ok(choose(&mods, game, &files))
    };
    let out_of = |barred: &BTreeMap<usize, String>, left: &[Left]| -> BTreeSet<usize> {
        barred.keys().copied().chain(left.iter().flat_map(|l| l.modules.iter().copied())).collect()
    };
    // (first what can't be placed with every module there, then what a mod left out takes an import from)
    let mut barred: BTreeMap<usize, String> = lost(&BTreeSet::new())?.into_iter().collect();
    let left = loop {
        let left = choice(&barred.keys().copied().collect())?;
        let more = if left.is_empty() { Vec::new() } else { lost(&out_of(&barred, &left))? };
        if more.is_empty() {
            break left;
        }
        barred.extend(more);
    };
    // (a module that went for one since back, or for the size of a mod since left out, may be had after all: the lower
    // in the list first, as long as everything kept stays)
    let mut again = !left.is_empty();
    while again {
        again = false;
        for i in barred.keys().rev().copied().collect::<Vec<_>>() {
            if left.iter().any(|l| l.name == of.files[i].mod_name) {
                continue;
            }
            let mut out = out_of(&barred, &left);
            out.remove(&i);
            if lost(&out)?.is_empty() && choice(&out)?.is_empty() {
                barred.remove(&i);
                again = true;
            }
        }
    }
    let kept = mods_of(game, &without(&out_of(&barred, &left)), of.patches, of.written)?;
    let all: Vec<&Mod> = kept.iter().collect();
    let unsure = all.iter().filter(|m| verdict(m, &all, game) == Verdict::Unsure).map(|m| {
        let others = all.iter().filter(|o| o.name != m.name).map(|o| o.name.clone()).collect();
        (m.name.clone(), others)
    });
    Ok(Picked { unsure: unsure.collect(), left, barred })
}

/// Whether [`keep`] has anything to look at: modules of two mods.
pub fn needed(files: &[ModuleFile]) -> bool {
    let mut built = files.iter().filter(|f| f.built);
    built.next().is_some_and(|first| built.any(|f| f.mod_name != first.mod_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::tests::{put_mod, synthetic};
    use crate::build::{Options, layout};

    /// The game here: main, `subsdk0` and `sdk`, a page each.
    const GAME: [&str; 3] = ["main", "subsdk0", "sdk"];

    /// Where the console's loader puts a mod's only module, from main's start.
    const ALONE: i64 = 0x2000;

    /// Where in main each made-up mod's patches are.
    const HOOK: u64 = 0x50;
    /// Where the function the made-up modules name starts.
    const NAMED: i64 = 0x40;

    /// The B at `from` to `to`.
    fn jump(from: i64, to: i64) -> u32 {
        0x1400_0000 | ((to - from) / 4) as u32 & 0x03ff_ffff
    }

    /// The made-up module with code in it: `code` its words, and NOPs.
    fn nso_of(name: &str, code: &[(usize, u32)]) -> Nso {
        let mut nso = Nso::parse(name.into(), &synthetic()).unwrap();
        let nops = (0x40..0x100).step_by(4).map(|at| (at, 0xd503_201f));
        for (at, word) in nops.chain(code.iter().copied()) {
            nso.image[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        nso
    }

    /// Where the function each of the game's modules names starts: no two at one place of a page, so that a call a page
    /// off reaches none.
    const GAMES: [i64; 3] = [0x80, 0x84, 0x88];

    fn game() -> Vec<Nso> {
        let named = |(n, at): (&&str, i64)| {
            let mut nso = nso_of(n, &[]);
            nso.symbols.iter_mut().filter(|s| s.defined && s.is_function()).for_each(|s| s.value = at as u64);
            nso
        };
        GAME.iter().zip(GAMES).map(named).collect()
    }

    /// A mod of the module `nso`, `file`: its patches go to `refs`, each from its own place in main and by `way`.
    fn made_of(n: usize, file: &str, nso: Nso, refs: &[i64], way: Way) -> Mod {
        let refs = refs.iter().map(|&to| Ref { at: HOOK, to, way }).collect();
        let writes = BTreeMap::new();
        let m = Mod { name: format!("mod{n}"), modules: vec![Module::new(n, file, nso)], writes, refs };
        m.alone(&Game::of(&game()).unwrap())
    }

    /// A mod of one module of a page: its patches jump to `refs`, its code (what starts it, and the stub at 0x60) to
    /// the instruction after them from its place `at`.
    fn made(n: usize, file: &str, refs: &[i64], at: Option<i64>) -> Mod {
        let back = |at: i64| [0, 0x60].map(|from| (from as usize, jump(at + from, HOOK as i64 + 4)));
        let code: Vec<_> = at.into_iter().flat_map(back).collect();
        made_of(n, file, nso_of(file, &code), refs, Way::Jump)
    }

    /// Whether `m` clashes with `kept`.
    fn clashes(m: &Mod, kept: &[&Mod]) -> bool {
        clash(&kept.iter().copied().chain([m]).collect::<Vec<_>>(), &Game::of(&game()).unwrap())
    }

    /// What `m`'s code says of its place beside `others`.
    fn says(m: &Mod, others: &[&Mod]) -> Verdict {
        verdict(m, &others.iter().copied().chain([m]).collect::<Vec<_>>(), &Game::of(&game()).unwrap())
    }

    #[test]
    fn mods_linked_for_one_place_clash_in_either_order() {
        let a = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        let b = made(1, "subsdk9", &[ALONE + 0x60], Some(ALONE));
        assert!(clashes(&a, &[&b]) && clashes(&b, &[&a]));
        assert!(!clashes(&a, &[]) && !clashes(&b, &[]), "each alone");
        // (the module's own branches are enough, and so are the patches)
        let (code, patch) = (made(2, "subsdk9", &[], Some(ALONE)), made(3, "subsdk9", &[ALONE], None));
        assert!(clashes(&code, &[&a]) && clashes(&patch, &[&a]));
    }

    #[test]
    fn a_module_that_runs_anywhere_fits_behind_one_that_does_not() {
        let fixed = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        let behind = made(1, "subsdk9", &[], None);
        assert!(!clashes(&fixed, &[&behind]) && !clashes(&behind, &[&fixed]));
        // (in front of it, it moves the other)
        let before = made(2, "subsdk7", &[], None);
        assert!(clashes(&fixed, &[&before]) && clashes(&before, &[&fixed]));
    }

    #[test]
    fn a_mod_linked_for_its_place_in_the_set_fits_that_set_only() {
        let first = made(0, "subsdk7", &[ALONE + 0x60], Some(ALONE));
        let second = made(1, "subsdk9", &[ALONE + 0x1060], Some(ALONE + 0x1000));
        assert!(!clashes(&second, &[&first]));
        // (two pages behind: its patches reach the module between them)
        let between = made(2, "subsdk8", &[], None);
        assert!(clashes(&second, &[&first, &between]));
    }

    #[test]
    fn two_modules_of_one_name_never_fit() {
        assert!(clashes(&made(0, "subsdk9", &[], None), &[&made(1, "subsdk9", &[], None)]));
    }

    /// `nso` with a second page: of code, or of zeros.
    fn two_pages(mut nso: Nso, code: bool) -> Nso {
        nso.bss_size += 0x1000;
        if code {
            nso.segments[0].size = 0x1100;
            nso.image.resize(0x2000, 0);
            nso.image[0x1000..0x1100].copy_from_slice(&0xd503_201fu32.to_le_bytes().repeat(0x40));
        }
        nso
    }

    /// A patch that ends in its own module in both layouts, at another offset in each, is not right in both.
    #[test]
    fn a_patch_past_the_first_modules_size_is_taken_for_one_linked_for_the_set_only_without_code_alone() {
        let first = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        let big = |code| made_of(1, "subsdk9", two_pages(nso_of("subsdk9", &[]), code), &[ALONE + 0x1060], Way::Jump);
        assert_eq!(says(&big(true), &[&first]), Verdict::Wrong);
        // (alone the hook would end in zeros: it can only be linked for its place behind the other)
        assert_eq!(says(&big(false), &[&first]), Verdict::Unsure);
    }

    /// A module's branch to code its mod's own patches put into main, where the game has none, is one to code.
    #[test]
    fn code_a_mod_puts_into_main_is_code() {
        // (a main of two pages: a branch a page off is in it too, at an instruction)
        let mut game = game();
        game[0] = two_pages(nso_of("main", &[]), true);
        game[0].image[0x400..0x404].copy_from_slice(&0xd503_201fu32.to_le_bytes());
        let game = Game::of(&game).unwrap();
        let first = made(0, "subsdk8", &[], None);
        let at = 0x4000;
        let nso = nso_of("subsdk9", &[(0x60, jump(at + 0x60, 0x1400))]);
        let mut m = made_of(1, "subsdk9", nso, &[at + 0x60], Way::Jump).alone(&game);
        assert_eq!(verdict(&m, &[&first, &m], &game), Verdict::Wrong, "nothing is there");
        m.writes = (0x1400..).zip(0xd503_201fu32.to_le_bytes()).collect();
        assert_eq!(verdict(&m, &[&first, &m], &game), Verdict::Unsure);
    }

    /// A mod whose patches reach its module only behind another's: right where its code shows it, left out where it
    /// shows a conflict, and kept with a word to the player where it shows neither.
    #[test]
    fn a_mod_linked_behind_another_is_left_out_only_for_a_conflict_its_code_shows() {
        let first = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        let at = ALONE + 0x1000;
        let mod_of = |code: &[(usize, u32)], to: i64, way| made_of(1, "subsdk9", nso_of("subsdk9", code), &[to], way);
        let after = HOOK as i64 + 4;
        assert_eq!(says(&mod_of(&[(0x60, jump(at + 0x60, after))], at + 0x60, Way::Jump), &[&first]), Verdict::Right);
        assert_eq!(says(&mod_of(&[], at + NAMED, Way::Call), &[&first]), Verdict::Right, "a function it names");
        assert_eq!(says(&mod_of(&[], at + 0x60, Way::Call), &[&first]), Verdict::Unsure, "one it does not");
        let past = mod_of(&[(0x60, jump(at + 0x60, after + 4))], at + 0x60, Way::Jump);
        assert_eq!(says(&past, &[&first]), Verdict::Unsure, "it comes back further on");
        assert_eq!(says(&mod_of(&[(0x60, 0)], at + 0x60, Way::Call), &[&first]), Verdict::Wrong, "no code there");
        let off = mod_of(&[(0x60, jump(at + 0x60, after - 0x1000))], at + 0x60, Way::Jump);
        assert_eq!(says(&off, &[&first]), Verdict::Wrong, "it comes back a page off");
        // (behind a mod of a page, but linked behind one of two: the hook ends past its code)
        let nso = two_pages(nso_of("subsdk9", &[(0x60, jump(at + 0x1060, after))]), false);
        let far = made_of(1, "subsdk9", nso, &[at + 0x1060], Way::Jump);
        assert_eq!(says(&far, &[&first]), Verdict::Wrong, "a page too far on");
        // (what does not move says nothing: a patch may call the game's `subsdk0` too)
        let both = [at + NAMED, 0x1000 + GAMES[1]];
        let both = made_of(1, "subsdk9", nso_of("subsdk9", &[]), &both, Way::Call);
        assert_eq!(says(&both, &[&first]), Verdict::Right);
    }

    /// With no other mod's code there is no other place: a lone mod always stays, whatever its code shows.
    #[test]
    fn a_lone_mod_always_fits() {
        for to in [ALONE + 0x60, ALONE + 0x1060, ALONE + 0x5000] {
            let m = made_of(0, "subsdk9", nso_of("subsdk9", &[]), &[to], Way::Call);
            assert_eq!(says(&m, &[]), Verdict::Right, "{to:#x}");
        }
    }

    /// The code a made-up module of `words` starts with.
    fn from_code(words: &[u32]) -> Nso {
        let words = words.iter().chain(&[0xd65f_03c0]).enumerate();
        nso_of("subsdk8", &words.map(|(i, &w)| (0x40 + 4 * i, w)).collect::<Vec<_>>())
    }

    /// An address out of the module is a conflict where the code uses what is there, or where only the place the mod
    /// has alone has a function at it; where nothing shows what it is for the mod stays, with a word to the player.
    #[test]
    fn an_address_out_of_the_module_needs_a_use_to_be_a_conflict() {
        const ADRP: u32 = 0xb000_0000; // adrp x0, the next page
        const PUT_AWAY: u32 = 0xf900_03e0; // str x0, [sp]
        const READ: u32 = 0xf940_0001; // ldr x1, [x0]
        let add = |n: i64| 0x9100_0000 | (n as u32) << 10; // add x0, x0, #n
        let behind = made(0, "subsdk9", &[], None);
        for (words, says_it, what) in [
            (&[ADRP, READ][..], Verdict::Wrong, "read"),
            (&[ADRP, PUT_AWAY, READ], Verdict::Wrong, "read, and put away"),
            (&[ADRP, PUT_AWAY], Verdict::Unsure, "the page put away"),
            (&[ADRP, add(0), PUT_AWAY], Verdict::Unsure, "the end put away"),
            (&[ADRP, add(0), 0xeb00_003f, 0xd280_0000], Verdict::Right, "the end compared: cmp x1, x0; mov x0, #0"),
            (&[ADRP, add(GAMES[2]), PUT_AWAY], Verdict::Wrong, "a function of the game's, alone"),
            (&[ADRP, add(NAMED), PUT_AWAY], Verdict::Right, "a function of the other mod's"),
            (&[ADRP, add(0x90), PUT_AWAY], Verdict::Unsure, "no function"),
        ] {
            let m = made_of(1, "subsdk8", from_code(words), &[], Way::Jump);
            assert_eq!(says(&m, &[&behind]), says_it, "{what}");
            assert_eq!(says(&m, &[]), Verdict::Right, "{what}, alone");
        }
    }

    /// The module's own end is no function's start, though a function starts right there in the module behind; a jump
    /// there is one to it.
    #[test]
    fn an_end_that_is_kept_is_no_function() {
        use game_files::nso::{Reloc, RelocKind};
        // (sdk's function is its first byte)
        let mut exefs = game();
        exefs.last_mut().unwrap().symbols.iter_mut().filter(|s| s.is_function()).for_each(|s| s.value = 0);
        let game = Game::of(&exefs).unwrap();
        let behind = made(0, "subsdk9", &[], None);
        let says = |nso: Nso| {
            let m = made_of(1, "subsdk8", nso, &[], Way::Jump);
            assert_eq!(verdict(&m, &[&m], &game), Verdict::Right, "alone");
            verdict(&m, &[&behind, &m], &game)
        };
        // (adrp x0, the next page; add x0, x0, #0; str x0, [sp])
        assert_eq!(says(from_code(&[0xb000_0000, 0x9100_0000, 0xf900_03e0])), Verdict::Unsure, "put away");
        let mut pointer = from_code(&[]);
        pointer.relocs = vec![Reloc { offset: 0x340, kind: RelocKind::Relative, symbol: None, addend: 0x1000 }];
        assert_eq!(says(pointer), Verdict::Unsure, "a pointer");
        // (add x16, x0, #0; br x16)
        assert_eq!(says(from_code(&[0xb000_0000, 0x9100_0010, 0xd61f_0200])), Verdict::Wrong, "gone to");
    }

    /// The same of a pointer in the module's data that a relocation makes from the module's place.
    #[test]
    fn a_pointer_into_another_module_needs_its_place() {
        use game_files::nso::{Reloc, RelocKind};
        let (behind, front) = (made(0, "subsdk9", &[], None), made(0, "subsdk7", &[], None));
        for (to, says_it, what) in [
            (-0x1000 + GAMES[1], Verdict::Wrong, "a function of the game's in front, alone"),
            (-0x1000 + NAMED, Verdict::Right, "a function of the other mod's in front"),
            (-0x1000 + 0x90, Verdict::Unsure, "no function, in front"),
            (0x1000 + GAMES[2], Verdict::Wrong, "a function of the game's, alone"),
            (0x1000 + NAMED, Verdict::Right, "a function of the other mod's"),
            (0x1090, Verdict::Unsure, "no function"),
            (0x1000, Verdict::Unsure, "the module's end"),
            (NAMED, Verdict::Right, "its own"),
        ] {
            let mut nso = from_code(&[]);
            nso.relocs = vec![Reloc { offset: 0x340, kind: RelocKind::Relative, symbol: None, addend: to }];
            let m = made_of(1, "subsdk8", nso, &[], Way::Jump);
            assert_eq!(says(&m, &[if to < 0 { &front } else { &behind }]), says_it, "{what}");
            assert_eq!(says(&m, &[]), Verdict::Right, "{what}, alone");
        }
    }

    /// The calls of a module with no patch tell where it was linked: they reach functions of the game's there.
    #[test]
    fn a_module_with_no_patch_shows_its_place_by_its_calls() {
        let first = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        // (`subsdk0`'s function, from the place alone and from the one behind)
        let linked = |at: i64| {
            let code = [(0, jump(at, 0x1000 + GAMES[1]))];
            made_of(1, "subsdk9", nso_of("subsdk9", &code), &[], Way::Jump)
        };
        assert_eq!(says(&linked(ALONE), &[&first]), Verdict::Wrong);
        assert_eq!(says(&linked(ALONE + 0x1000), &[&first]), Verdict::Right);
    }

    /// A mod made to run on another's code: it calls into the module before it.
    #[test]
    fn a_mod_may_call_the_one_it_is_linked_behind() {
        let base = made(0, "subsdk8", &[ALONE + 0x60], Some(ALONE));
        let code = [(0, jump(0x1000, NAMED))];
        let add_on = made_of(1, "subsdk9", nso_of("subsdk9", &code), &[ALONE + 0x1060], Way::Call);
        assert_eq!(says(&add_on, &[&base]), Verdict::Right);
    }

    /// A mod whose hooks all end in another mod's module: right only where that is a function's start. What its own
    /// code reaches by chance does not help it.
    #[test]
    fn hooks_that_all_run_another_mods_code_are_a_conflict() {
        let first = made(0, "subsdk7", &[ALONE + 0x60], Some(ALONE));
        let between = made(1, "subsdk8", &[], None);
        // (linked right behind `first`, its call reaches a function of `subsdk0`'s two pages behind it)
        let mod_of = |to: &[i64]| {
            let code = [(0, jump(ALONE + 0x2000, 0x1000 + GAMES[1]))];
            made_of(2, "subsdk9", nso_of("subsdk9", &code), to, Way::Call)
        };
        let (inside, named) = (ALONE + 0x1060, ALONE + 0x1000 + NAMED);
        assert_eq!(says(&mod_of(&[inside]), &[&first, &between]), Verdict::Wrong);
        assert_eq!(says(&mod_of(&[inside, named]), &[&first, &between]), Verdict::Wrong, "one of them by chance");
        assert_eq!(says(&mod_of(&[named]), &[&first, &between]), Verdict::Right);
    }

    /// Three mods made for one another: no two of them fit without the third, and all three do.
    #[test]
    fn mods_made_for_the_whole_set_all_stay() {
        let mods: Vec<Mod> = ["subsdk6", "subsdk7", "subsdk8"]
            .iter()
            .enumerate()
            .map(|(n, file)| made(n, file, &[ALONE + 0x1000 * n as i64 + 0x60], Some(ALONE + 0x1000 * n as i64)))
            .collect();
        assert!(clashes(&mods[2], &[&mods[1]]));
        let game = game();
        assert!(choose(&mods, &Game::of(&game).unwrap(), &[]).is_empty());
    }

    /// The code of a module linked for the set still has to reach the game's `sdk`, which another mod behind it moves.
    #[test]
    fn a_mod_linked_for_the_set_needs_what_is_after_it_in_place_too() {
        let first = made(0, "subsdk7", &[ALONE + 0x60], Some(ALONE));
        let at = ALONE + 0x1000;
        let code = [(0, jump(0, 0x1000 + GAMES[2])), (0x60, jump(at + 0x60, HOOK as i64 + 4))];
        let second = made_of(1, "subsdk8", nso_of("subsdk8", &code), &[at + 0x60], Way::Jump);
        assert_eq!(says(&second, &[&first]), Verdict::Right);
        let after = made(2, "subsdk9", &[], None);
        assert_eq!(says(&second, &[&first, &after]), Verdict::Wrong);
    }

    /// A folder of made-up mods' modules, and the game they go over.
    fn files_of(name: &str, list: &[(&str, &str, Vec<u8>)]) -> (std::path::PathBuf, Vec<Nso>, Vec<ModuleFile>) {
        let d = std::env::temp_dir().join(format!("image-fits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let game = GAME.iter().map(|n| Nso::parse((*n).into(), &synthetic()).unwrap()).collect();
        let files = list.iter().map(|(m, f, bytes)| put_mod(&d, m, f, bytes)).collect();
        (d, game, files)
    }

    /// A patch file of mod `m` that writes `writes`.
    fn patch(m: &str, kind: Kind, writes: &[(u64, u8)]) -> PatchFile {
        PatchFile {
            mod_name: m.into(),
            file: format!("{m}.ips"),
            hash: "0".into(),
            kind,
            note: String::new(),
            on: true,
            writes: writes.to_vec(),
            switch: None,
        }
    }

    /// The host's functions here: the one the made-up modules import.
    fn hle() -> BTreeSet<String> {
        ["imp".to_owned()].into()
    }

    /// A module the image leaves out for a missing import takes no place, so no mod has to go for it: the other mod,
    /// linked for the place the console gives it alone, stays, as it did before mods were compared.
    #[test]
    fn a_module_that_can_not_be_placed_pushes_no_mod_out() {
        let mut lost = synthetic();
        let at = lost.windows(5).position(|w| w == b"\0imp\0").unwrap();
        lost[at + 1..at + 4].copy_from_slice(b"nop");
        let (d, game, mut files) = files_of("import", &[("fixed", "subsdk9", synthetic()), ("lost", "subsdk8", lost)]);
        // (a B from the end of main's code to where `fixed`'s module is with no other one)
        let at = game[0].segments[0].offset + game[0].segments[0].size - 4;
        let jump = 0x1400_0000u32 | ((ALONE as u64 - at) / 4) as u32;
        let writes: Vec<(u64, u8)> = (at..).zip(jump.to_le_bytes()).collect();
        let mut patches = vec![patch("fixed", Kind::Code, &writes)];
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |_| {}).unwrap();
        assert_eq!(left, Said::default());
        assert_eq!(files.iter().map(|f| f.built).collect::<Vec<_>>(), [true, false]);
        assert!(!files[1].whole_mod && files[1].note.contains("nop"), "{}", files[1].note);
        assert_eq!(patches[0].kind, Kind::Code);
        // (with that import there, the two do clash)
        let (_, game, mut files) =
            files_of("import", &[("fixed", "subsdk9", synthetic()), ("found", "subsdk8", synthetic())]);
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |_| {}).unwrap();
        assert_eq!((left.left.len(), files[0].whole_mod, patches[0].kind), (1, true, Kind::Unsupported));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// `raw` with the name `from` in its symbols' names now `to`.
    fn renamed(mut raw: Vec<u8>, from: &str, to: &str) -> Vec<u8> {
        let at = raw.windows(5).position(|w| w == format!("\0{from}\0").as_bytes()).unwrap();
        raw[at + 1..at + 4].copy_from_slice(to.as_bytes());
        raw
    }

    /// The patch of mod `m` that jumps from main to where the console puts its module alone.
    fn jumps_there(m: &str, main: &Nso) -> PatchFile {
        let at = main.segments[0].offset + main.segments[0].size - 4;
        let word = jump(at as i64, ALONE);
        patch(m, Kind::Code, &(at..).zip(word.to_le_bytes()).collect::<Vec<_>>())
    }

    /// The names of `files` that are built.
    fn built(files: &[ModuleFile]) -> Vec<&str> {
        files.iter().filter(|f| f.built).map(|f| f.mod_name.as_str()).collect()
    }

    /// A mod that can't be placed for a reason of its own takes no other mod with it, nor what imports from that one.
    #[test]
    fn a_module_whose_import_comes_from_a_kept_mod_stays() {
        let (d, game, mut files) = files_of(
            "comes-back",
            &[
                ("from", "subsdk1", renamed(synthetic(), "exp", "new")),
                ("needs", "subsdk5", renamed(synthetic(), "imp", "new")),
                ("broken", "subsdk4", renamed(synthetic(), "imp", "nop")),
            ],
        );
        let mut patches = vec![jumps_there("from", &game[0]), jumps_there("broken", &game[0])];
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |_| {}).unwrap();
        assert_eq!((left, built(&files)), (Said::default(), vec!["from", "needs"]));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// `b` moves `a`, but can't be placed itself once `d` is left out for `e`: then `a` is there after all, and so is
    /// `c`, which imports from it.
    #[test]
    fn a_module_is_tried_again_once_what_it_imports_from_is_back() {
        let mut to_sdk = renamed(synthetic(), "exp", "two");
        to_sdk[0x100..0x104].copy_from_slice(&jump(0, 0x1040).to_le_bytes());
        let (d, game, mut files) = files_of(
            "again",
            &[
                ("c", "subsdk6", renamed(synthetic(), "imp", "new")),
                ("a", "subsdk5", renamed(synthetic(), "exp", "new")),
                ("b", "subsdk2", renamed(synthetic(), "imp", "two")),
                ("d", "subsdk1", to_sdk),
                ("e", "subsdk8", synthetic()),
            ],
        );
        let mut patches = vec![jumps_there("a", &game[0])];
        let mut said = Vec::new();
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |l| said.push(l)).unwrap();
        assert_eq!(built(&files), ["c", "a", "e"]);
        assert_eq!(left.left.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["d"]);
        assert!(files[0].note.is_empty() && said.len() == 2, "only what is left out is said: {said:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Two mods with the very same code (variants of one mod): the higher one loses its copy of it, not its files.
    #[test]
    fn a_mod_with_the_same_code_loses_only_its_copy() {
        let (d, game, mut files) =
            files_of("same", &[("red", "subsdk9", synthetic()), ("blue", "subsdk9", synthetic())]);
        let mut patches = vec![patch("red", Kind::Data, &[(0x300, 1)]), patch("blue", Kind::Data, &[(0x300, 1)])];
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |_| {}).unwrap();
        assert_eq!(left, Said::default(), "nothing to tell the player");
        assert_eq!(files.iter().map(|f| (f.built, f.whole_mod)).collect::<Vec<_>>(), [(false, false), (true, false)]);
        assert!(files[0].note.starts_with("blue, lower in the list, brings the same code"), "{}", files[0].note);
        assert_eq!((patches[0].kind, patches[1].kind), (Kind::Unsupported, Kind::Data));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn one_mod_or_none_needs_no_look() {
        let (d, _, mut files) = files_of(
            "needed",
            &[("one", "subsdk8", synthetic()), ("one", "subsdk9", synthetic()), ("two", "subsdk9", synthetic())],
        );
        assert!(needed(&files) && !needed(&files[..2]) && !needed(&[]));
        files[2].built = false;
        assert!(!needed(&files), "one already left out");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The places the rule goes by are the ones the image has.
    #[test]
    fn the_places_are_the_layouts() {
        let d = std::env::temp_dir().join(format!("image-fits-places-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let game = || GAME.iter().map(|n| Nso::parse((*n).into(), &synthetic()).unwrap()).collect::<Vec<_>>();
        let mut files: Vec<ModuleFile> = [("a", "subsdk9"), ("b", "subsdk1"), ("c", "subsdk5")]
            .iter()
            .map(|(m, f)| put_mod(&d, m, f, &synthetic()))
            .collect();
        let sizes: Vec<(usize, u64)> = game().iter().map(|m| (load_slot(&m.name), eden_size(m))).collect();
        let mods: Vec<Mod> = files
            .iter()
            .enumerate()
            .map(|(file, f)| {
                let nso = Nso::parse(f.file.clone(), &synthetic()).unwrap();
                let modules = vec![Module::new(file, &f.file, nso)];
                Mod { name: f.mod_name.clone(), modules, writes: BTreeMap::new(), refs: Vec::new() }
            })
            .collect();
        let places = Places::of(&sizes, mods.iter());
        let opts = Options { hle: hle(), ..Options::default() };
        layout(game(), &mut files, &opts, &mut |_| {}).unwrap();
        for (i, f) in files.iter().enumerate() {
            let p = places.0.iter().find(|p| p.0 == Who::Mod(i)).unwrap();
            assert_eq!(f.place, Some((p.1, p.2)), "{}: {}", f.mod_name, f.note);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Of the mods with a module of one name the last in the list stays, and the others lose their code, every module
    /// of theirs and their code patches: their data patches and files stay. A module already left out keeps its own
    /// reason, and a mod with another name is not touched.
    #[test]
    fn of_one_name_the_last_stays_and_the_others_lose_their_code_only() {
        let list = [
            ("first", "subsdk9"),
            ("other", "subsdk3"),
            ("broken", "subsdk9"),
            ("second", "subsdk9"),
            ("first", "subsdk4"),
        ];
        let (d, game, mut files) = files_of("name", &list.map(|(m, f)| (m, f, synthetic())));
        (files[2].built, files[2].note) = (false, "its own reason".into());
        let mut patches = vec![
            patch("first", Kind::Code, &[(0x300, 1)]),
            patch("first", Kind::Data, &[]),
            patch("first", Kind::Empty, &[]),
            patch("other", Kind::Code, &[]),
            patch("second", Kind::Data, &[]),
        ];
        let mut said = Vec::new();
        let left = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |l| said.push(l)).unwrap();
        assert_eq!(files.iter().map(|f| f.built).collect::<Vec<_>>(), [false, true, false, true, false]);
        assert!(files.iter().all(|f| !f.whole_mod));
        assert_eq!(files[2].note, "its own reason");
        let kinds: Vec<Kind> = patches.iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [Kind::Unsupported, Kind::Data, Kind::Empty, Kind::Code, Kind::Data]);
        // (only the mod it clashes with is named, to the player and in the log)
        let left = left.left;
        assert_eq!((left.len(), said.len()), (1, 1));
        assert_eq!(left[0].0, "first");
        assert!(left[0].1.contains("turn second off or move first below it"), "{}", left[0].1);
        assert!(left[0].1.contains("The rest of first stays on, so it may only half work"), "{}", left[0].1);
        assert!(files[4].note.starts_with("this mod's code (its modules and code patches) is left out: second"));
        assert!(!left[0].1.contains("other"), "{}", left[0].1);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A mod that loses its code only puts no byte of the game's own back over another mod's code: the file with it
    /// goes too. One that writes only data, or whose bytes in code no other mod changes, stays.
    #[test]
    fn a_mod_without_its_code_undoes_no_other_mods_patch() {
        let list = [("upper", "subsdk9"), ("lower", "subsdk9")];
        let (d, game, mut files) = files_of("undoes", &list.map(|(m, f)| (m, f, synthetic())));
        let own = |at: u64| game[0].image[at as usize];
        let kinds = [Kind::Code, Kind::Data, Kind::Data, Kind::Empty, Kind::Code];
        let mods = ["high", "upper", "upper", "upper", "lower"];
        let mut patches: Vec<_> = mods.iter().zip(kinds).map(|(m, kind)| patch(m, kind, &[])).collect();
        let (hook, data) = (0x50, 0x340);
        let written = [
            (hook, 0, !own(hook)),
            (data, 0, !own(data)),
            (hook, 1, own(hook)),
            (data, 1, 1),
            (hook + 4, 2, own(hook + 4)),
            (data, 2, own(data)),
            (hook, 3, own(hook)),
            (hook + 4, 4, !own(hook + 4)),
        ];
        let said = keep(&game, &mut files, &mut patches, &written, &hle(), &mut |_| {}).unwrap();
        let no = Kind::Unsupported;
        let kinds = |refused: bool| {
            let mut patches = patches.clone();
            patches[0].kind = if refused { Kind::Refused } else { Kind::Code };
            said.undo_no_code(&game[0], &mut patches, &written);
            patches.iter().map(|p| p.kind).collect::<Vec<_>>()
        };
        assert_eq!(kinds(false), [Kind::Code, no, Kind::Data, no, Kind::Code]);
        assert_eq!(kinds(true), [Kind::Refused, Kind::Data, Kind::Data, Kind::Empty, Kind::Code], "nothing to undo");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A mod with the file name of one kept mod that needs the place of another loses its code only, and is told of
    /// both.
    #[test]
    fn a_mod_with_one_mods_name_and_anothers_place_loses_its_code_only() {
        let list = [("upper", "subsdk9"), ("name", "subsdk9"), ("place", "subsdk8")];
        let (d, game, mut files) = files_of("name-and-place", &list.map(|(m, f)| (m, f, synthetic())));
        let mut patches = vec![jumps_there("upper", &game[0]), jumps_there("place", &game[0])];
        let said = keep(&game, &mut files, &mut patches, &[], &hle(), &mut |_| {}).unwrap();
        assert_eq!((built(&files), files[0].whole_mod), (vec!["name", "place"], false));
        assert_eq!((patches[0].kind, patches[1].kind), (Kind::Unsupported, Kind::Code));
        let text = &said.left[0].1;
        let both = "has a code module of the same file name, and place needs the same place";
        assert!(text.contains(both), "{text}");
        assert!(text.contains("turn name and place off or move upper below them"), "{text}");
        std::fs::remove_dir_all(d).unwrap();
    }
}
