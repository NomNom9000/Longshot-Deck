//! Event flow patches: a mod's changes to one of the game's event flows (BFEVFL: `Event/EventFlow/<name>.bfevfl.zs`),
//! named by the flow's own event names, applied by Longshot's own writer to the player's copy of the file (the merge,
//! as the other typed patches). Nothing of the game's file is in the mod. docs/modding/files.md "Event flows"
//! has the format for authors; [`crate::patch`] reads the patch file (`"flow"`).
//!
//! The ops, in order, each on what the ones before it made:
//!
//! ```json
//! { "op": "action", "id": "Tune", "actor": "GameSystemActor", "action": "EventTriggerPlayAutoFixedTune",
//!   "params": { "IsLearningWarpMelodyDemo": false }, "next": "Event245" }
//! ```
//!
//! A new action event: an action of an actor by their names, its params (a bool, a whole number: an int, another
//! number: a float, text: a string; none: no params), then `next` (an event, or none: the end of the branch). Its name
//! in the flow is `<mod>.<id>` (the mod's id, then the op's id). An actor the flow lacks is added to it (bound with the
//! game's params for an actor of the scene found by its name), and an action or query one of its actors lacks is added
//! to that actor's list, after the game's. The game makes an added actor that is not in the scene as soon as it loads the
//! flow, or a flow that calls it, whether its events are reached or not; `"create": false` on the op that adds it binds
//! it only when it is there (an event of an actor that is not does nothing). `"instance"` names the one of that actor the
//! op means, by its own name in the scene (Link's own horse is `<actor>_Owned`), as the flow's actors of one name differ.
//!
//! ```json
//! { "op": "branch", "id": "TuneIfSung", "before": "Event19", "flag": ":Sung", "then": "Tune" }
//! ```
//!
//! A check of a bool game flag put before an event: every event that went to `before` goes to the check instead (a
//! fork's join is left alone: the fork still waits on its own join), and an entry point that started at it starts at
//! the check. The flag set goes to `then`, clear to `before`. The flag is a game name, or a mod's content flag by its
//! id as the runtime takes a mod's content (`":Sung"` the patching mod's own, `"owner/name:Sung"` another's), named as
//! `content.flag` names it ([`crate::plan::word`] and the id). The check is a switch of the flow's `GameDataActor` on its
//! query `EventQueryIsGameDataBool`, as the game's own flows check a flag. That query answers 0 for a flag that is set
//! and 1 for one that is clear (the game's own checks: `IsGet.Item_Melody_*` sends case 0 to the lines for a song Link
//! has), so the check's case 0 goes to `then` and its case 1 to `before`. A check whose `then`, followed by `next` and
//! by every case of a switch or subflow switch and a fork's branches (this patch's checks, an earlier patch's, the flow's own), reaches `before` would
//! route to itself (that link is the check's now) and loop forever: it is refused. A check of a flag already read
//! since the last action takes only the case that flag's value takes.
//!
//! ```json
//! { "op": "params", "event": "Event40", "set": { "ActorName": "Item_Made", "Count": 3 } }
//! ```
//!
//! New values for params an event of the flow already has (an action's, a switch's query's, a subflow's): each param
//! by its name in the event, its value of the same type (a bool; an int, a whole number of 32 bits; a float, a number an
//! f32 holds, a whole one only exactly; text).
//! The event gets a new container written after the data: the game's name dictionary and its other params' items are
//! the old ones, pointed at again, and only the params set are new items. An event the flow lacks, a fork or a join,
//! a param the event lacks, a value of another type or one the param cannot hold, a param of another kind (an argument,
//! wide text, an array, an actor), or the flag (`GameDataName`, `Index`) of a check an earlier patch added (the loop
//! guard counted on it) is refused. The event is found by its name in the flow alone (an id of the patch that is the
//! same names the patch's own new event). A later op, or a later mod's, sets over an earlier one's (two mods' different
//! last values: a conflict, named).
//!
//!
//! ```json
//! { "op": "subflow", "id": "Get", "flowchart": "Dm_SY_GetInEvent", "entry": "GetInEvent_NotTurn",
//!   "params": { "ActorName": "Obj_Rupee_Blue", "Npc_EventStarter": { "actor": "Npc_EventStarter" } }, "next": "End" }
//! ```
//!
//! A new subflow event: a call of a flow's entry point by their names (the game finds them as it plays: the talk's
//! event row lists the flows it calls), its params (as an action's, and an actor it binds: an actor identifier, its
//! name and sub name), then `next`.
//!
//! An event is named by its name in the flow (`"Event19"`), by an id an op of the same patch gave (`"Tune"`; an id is
//! looked for first; a params op's event: its name alone), or by `"@<entry point>"` (`"@Talk"`: where that entry point starts now). A
//! `GameDataName` param with a `:` (an action's, a switch's, a subflow's, or one a params op sets) names a content flag as a check's flag does, and so does a `ChoiceExcludeGameData1`
//! to `5` param (the flags the game's `EventTriggerExcludeNextTalkChoice` hides the next question's answers by). An op
//! that does not apply (an event the flow does not have, an id used twice, a flag's `:id` that names no flag, a check
//! that would route to itself) is left out, the others are applied, and the log and the Mods tab say why.
//!
//! How the file is written: every byte of the game's file up to its relocation table is kept as it is. The events move
//! to a longer array after it (the old one left unused), the new events' params (each with its name dictionary, built
//! as Nintendo's DIC tree so the game finds each param by its name), case arrays and texts follow, then a new relocation
//! table naming every pointer of the old one and the new ones (an event whose params are set points at its new
//! container). When a patch adds actors, actions or queries, the actors move the same way (the lists that grow written
//! again after the data). The flowchart's counts and its events' and actors' pointers and the file's header (its
//! table's offset, its size) are the only bytes of the game's changed, with the indices the ops redirect.
//! The layouts read are the BFEVFL's (versions 0x300 and 0x400), as the evfl library (github.com/leoetlino/evfl)
//! documents them. Every read is bounded by the file's size: a malformed file is refused whole, never read past.
//! Ported from `host/mod_evfl.c`.

use crate::json::Json;
use crate::patch::value::{Num, Value};
use crate::patch::{OpFailure, PatchOp, PatchUse};

/// The largest flow read or written.
pub const MAX: usize = 64 << 20;
/// New events in one file, at most.
pub const NEW: usize = 4096;

// ---- the file's layout (BFEVFL)
const HDR_VERSION: usize = 0x08;
const HDR_RELT: usize = 0x18; // u32: the relocation table's offset
const HDR_SIZE: usize = 0x1c; // u32: the file's size
const HDR_FLOWCHARTS: usize = 0x20; // u16: 0 or 1
const HDR_FLOWCHART_PTR: usize = 0x28; // u64: where the flowchart's pointer is
const FC_COUNTS: usize = 0x10; // u16 x5: actors, actions, queries, events, entry points
const FC_EVENTS_N: usize = 0x16;
const FC_NAME: usize = 0x20; // u64: the flowchart's name (a pascal string)
const HDR_NAME: usize = 0x10; // u32: the file's name, the offset of its characters (the flowchart's name's)
const FC_ACTORS: usize = 0x28;
const FC_EVENTS: usize = 0x30;
const FC_ENTRY_NAMES: usize = 0x38; // u64: the entry points' names, a DIC (in the entry points' order)
const FC_ENTRIES: usize = 0x40;
const ACTOR_SIZE: usize = 0x38; // name, sub name, argument name, actions, queries, params, 4 u16
const ACTOR_INSTANCE: usize = 8;
const ACTOR_ACTIONS: usize = 0x18;
const ACTOR_QUERIES: usize = 0x20;
const ACTOR_PARAMS: usize = 0x28;
const ACTOR_NACTIONS: usize = 0x30;
const ACTOR_NQUERIES: usize = 0x32;
const ENTRY_SIZE: usize = 0x20;
const ENTRY_MAIN: usize = 0x1c; // u16: the entry point's first event
const ENTRY_SUBFLOWS: usize = 0x00; // u64: the subflow events it reaches (u16 indices), which the game prepares
const ENTRY_NSUBFLOWS: usize = 0x18; // u16: their count
// an event: its name (a pointer), its type (u8 at +8), then its type's fields from +0xa
const EV_ACTION: u8 = 0;
const EV_SWITCH: u8 = 1;
const EV_FORK: u8 = 2;
const EV_JOIN: u8 = 3;
const EV_SUBFLOW: u8 = 4;
const EV_SUBFLOW_SWITCH: u8 = 5;
const EV_TYPE: usize = 0x08;
const EV_A: usize = 0x0a; // u16: next (action, join, subflow), the cases' count (switches), the forks' (fork)
const EV_B: usize = 0x0c; // u16: the actor (action, switch), the join (fork)
const EV_C: usize = 0x0e; // u16: the action or the query
const EV_PARAMS: usize = 0x10; // u64: params (action, switch, subflow, subflow switch), the forks' array (fork)
const EV_CASES: usize = 0x18; // u64: the cases (switch, subflow switch)
const NONE: u16 = 0xffff;
/// The most states (an event and the flags known there) the loop guard looks at for one check: a chain of checks of
/// many flags whose cases meet again has a state for every combination of them.
const ROUTES_MAX: usize = 1 << 16;

/// Where an event names another: in the events' copy, or in the file's copy (cases, forks' branches).
#[derive(Clone, Copy)]
enum Slot {
    Ev(usize),
    File(usize),
}
// a container item's types (ContainerDataType)
const CT_ARGUMENT: u8 = 0;
const CT_CONTAINER: u8 = 1;
const CT_INT: u8 = 2;
const CT_BOOL: u8 = 3;
const CT_FLOAT: u8 = 4;
const CT_STRING: u8 = 5;
const CT_WSTRING: u8 = 6;
const CT_ACTOR: u8 = 12; // an actor identifier: its name and sub name (two texts)
const EV_SUBFLOW_FLOWCHART: usize = 0x18; // u64: the called flowchart's name (subflow)
const EV_SUBFLOW_ENTRY: usize = 0x20; // u64: its entry point's name (subflow)
/// How much farther in a subflow switch both names are (its cases come first; version 0x400's events alone hold them).
const EV_SUBFLOW_SWITCH_NAMES: usize = 8;

fn r16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}
fn r32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}
fn r64(b: &[u8], at: usize) -> u64 {
    u64::from(r32(b, at)) | u64::from(r32(b, at + 4)) << 32
}
fn w16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn w64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
/// An offset or count the writer keeps under [`MAX`] (64 MiB), as the file's u32 fields.
fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
/// The longest text an event flow holds: its length is a u16.
const TEXT_MAX: usize = u16::MAX as usize;

/// An event's index, under [`NONE`] ([`Work::op`] keeps the count below it).
fn u16_of(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(NONE)
}

// ---- a growing output: its bytes, held under MAX, and the pointers it holds (the relocation table's)

struct Out {
    b: Vec<u8>,
    ptrs: Vec<u32>,
    /// Texts written after the new data: each slot (a u64) that points to one, filled in at the end.
    texts: Vec<(usize, Vec<u8>)>,
}

/// The flow would grow past [`MAX`].
struct TooLarge;

impl Out {
    /// `n` zero bytes at the end: their offset.
    fn room(&mut self, n: usize) -> Result<usize, TooLarge> {
        if n > MAX || self.b.len() + n > MAX {
            return Err(TooLarge);
        }
        let at = self.b.len();
        self.b.resize(at + n, 0);
        Ok(at)
    }
    fn align(&mut self, a: usize) -> Result<(), TooLarge> {
        let r = self.b.len() % a;
        if r != 0 {
            self.room(a - r)?;
        }
        Ok(())
    }
    fn put(&mut self, d: &[u8]) -> Result<usize, TooLarge> {
        let at = self.room(d.len())?;
        self.b[at..at + d.len()].copy_from_slice(d);
        Ok(at)
    }
    fn ptr(&mut self, at: usize) {
        self.ptrs.push(u32_of(at));
    }
    fn text_at(&mut self, slot: usize, s: &[u8]) {
        self.texts.push((slot, s.to_vec()));
        self.ptr(slot);
    }
}

// ---- the DIC: Nintendo's radix tree over the names (as evfl/dic.py builds it), each name a big-endian number

struct Node<'a> {
    s: &'a [u8],
    bit: i32,
    child: [usize; 2],
    parent: usize,
}

/// Bit `b` of a name, counted from the lowest; none below 0 (python's `b & 0xffffffff`).
fn bit_of(s: &[u8], b: i32) -> usize {
    let Ok(b) = usize::try_from(b) else { return 0 };
    if b / 8 >= s.len() {
        return 0;
    }
    usize::from((s[s.len() - 1 - b / 8] >> (b % 8)) & 1)
}
fn bit_length(s: &[u8]) -> i32 {
    for (i, &c) in s.iter().enumerate() {
        if c != 0 {
            for k in (0..8).rev() {
                if c >> k & 1 == 1 {
                    return i32::try_from((s.len() - 1 - i) * 8).unwrap_or(i32::MAX) + k + 1;
                }
            }
        }
    }
    0
}
fn mismatch(a: &[u8], b: &[u8]) -> i32 {
    let n = bit_length(a).max(bit_length(b));
    (0..n).find(|&i| bit_of(a, i) != bit_of(b, i)).unwrap_or(-1)
}
fn first_1bit(s: &[u8]) -> i32 {
    (0..bit_length(s)).find(|&i| bit_of(s, i) == 1).unwrap_or(0)
}

/// The tree over a container's names, at most [`TREE`] nodes (its root, then one a name).
const TREE: usize = 64;

struct Tree<'a> {
    v: Vec<Node<'a>>,
}

impl<'a> Tree<'a> {
    fn new() -> Tree<'a> {
        Tree { v: vec![Node { s: b"", bit: -1, child: [0, 0], parent: 0 }] }
    }
    /// `Tree.search`.
    fn search(&self, s: &[u8], prev: bool) -> usize {
        if self.v[0].child[0] == 0 {
            return 0;
        }
        let mut node = self.v[0].child[0];
        let mut p;
        loop {
            p = node;
            node = self.v[node].child[bit_of(s, self.v[node].bit)];
            if self.v[node].bit <= self.v[p].bit {
                break;
            }
        }
        if prev { p } else { node }
    }
    /// `Tree.insert`: the three cases as the library has them. False when it is full or holds the name.
    fn insert(&mut self, s: &'a [u8]) -> bool {
        if self.v.len() >= TREE {
            return false;
        }
        let mut cur = self.search(s, true);
        let bit = mismatch(self.v[cur].s, s);
        if bit < 0 {
            return false; // (a name twice)
        }
        while bit < self.v[self.v[cur].parent].bit {
            cur = self.v[cur].parent;
        }
        let me = self.v.len();
        let mut d = Node { s, bit: 0, child: [me, me], parent: 0 };
        let sb = bit_of(s, bit);
        if bit < self.v[cur].bit {
            d.bit = bit;
            d.parent = self.v[cur].parent;
            d.child[sb ^ 1] = cur;
            let par = self.v[cur].parent;
            let pb = bit_of(s, self.v[par].bit);
            self.v[par].child[pb] = me;
            self.v[cur].parent = me;
        } else if bit > self.v[cur].bit {
            d.bit = bit;
            d.parent = cur;
            d.child[sb ^ 1] = if bit_of(self.v[cur].s, bit) == sb ^ 1 { cur } else { 0 };
            let cb = bit_of(s, self.v[cur].bit);
            self.v[cur].child[cb] = me;
        } else {
            let mut nb = first_1bit(s);
            let other = self.v[cur].child[sb];
            if other != 0 {
                nb = mismatch(self.v[other].s, s);
            }
            d.bit = nb;
            d.parent = cur;
            d.child[bit_of(s, nb) ^ 1] = other;
            self.v[cur].child[sb] = me;
        }
        self.v.push(d);
        true
    }
}

// ---- the flow as read

struct Flow<'a> {
    b: &'a [u8],
    es: usize,
    fc: usize,
    events: usize,
    actors: usize,
    entries: usize,
    nevents: usize,
    nactors: usize,
    nentries: usize,
    relt: usize,
}

impl<'a> Flow<'a> {
    /// Whether `n` bytes at `at` are inside the file.
    fn holds(&self, at: u64, n: u64) -> bool {
        at <= self.b.len() as u64 && n <= self.b.len() as u64 - at
    }
    /// A pascal string at a pointer: its text, `None` when it is not one inside the file.
    fn pstr(&self, at: u64) -> Option<&'a [u8]> {
        if !self.holds(at, 3) {
            return None;
        }
        let at = usize::try_from(at).ok()?;
        let l = usize::from(r16(self.b, at));
        if !self.holds((at + 2) as u64, (l + 1) as u64) || self.b[at + 2 + l] != 0 {
            return None;
        }
        Some(&self.b[at + 2..at + 2 + l])
    }
}

fn flow_read(b: &[u8]) -> Result<Flow<'_>, String> {
    if b.len() < 0x48 || &b[..8] != b"BFEVFL\0\0" {
        return Err("not an event flow (BFEVFL)".to_owned());
    }
    let version = r16(b, HDR_VERSION);
    if version != 0x300 && version != 0x400 {
        return Err(format!("an event flow of version {version:#x} (0x300 and 0x400 are read)"));
    }
    if r16(b, 0xc) != 0xfeff {
        return Err("an event flow of the other byte order".to_owned());
    }
    let mut f = Flow {
        b,
        es: if version >= 0x400 { 0x30 } else { 0x28 },
        fc: 0,
        events: 0,
        actors: 0,
        entries: 0,
        nevents: 0,
        nactors: 0,
        nentries: 0,
        relt: r32(b, HDR_RELT) as usize,
    };
    let fcp = r64(b, HDR_FLOWCHART_PTR);
    if r16(b, HDR_FLOWCHARTS) != 1 || !f.holds(fcp, 8) {
        return Err("an event flow with no flowchart".to_owned());
    }
    let fc = r64(b, usize::try_from(fcp).unwrap_or(usize::MAX));
    if !f.holds(fc, 0x48) || &b[fc as usize..fc as usize + 4] != b"EVFL" {
        return Err("an event flow whose flowchart is not one".to_owned());
    }
    f.fc = fc as usize;
    f.nactors = usize::from(r16(b, f.fc + FC_COUNTS));
    f.nevents = usize::from(r16(b, f.fc + FC_EVENTS_N));
    f.nentries = usize::from(r16(b, f.fc + 0x18));
    let (actors, events, entries) = (r64(b, f.fc + FC_ACTORS), r64(b, f.fc + FC_EVENTS), r64(b, f.fc + FC_ENTRIES));
    if (f.nactors > 0 && !f.holds(actors, (f.nactors * ACTOR_SIZE) as u64))
        || !f.holds(events, (f.nevents * f.es) as u64)
        || (f.nentries > 0 && !f.holds(entries, (f.nentries * ENTRY_SIZE) as u64))
    {
        return Err("an event flow whose actors, events or entry points are not inside it".to_owned());
    }
    // (inside the file: each fits a usize)
    (f.actors, f.events, f.entries) = (actors as usize, events as usize, entries as usize);
    if !f.relt.is_multiple_of(8) || !f.holds(f.relt as u64, 16) || &b[f.relt..f.relt + 4] != b"RELT" {
        return Err("an event flow whose relocation table is not one".to_owned());
    }
    // (the writer keeps the bytes before the relocation table and writes into the flowchart and the events: what it
    // writes or moves must be before the table)
    let before = |at: usize, n: usize| at.checked_add(n).is_some_and(|end| end <= f.relt);
    if !before(f.fc, 0x48)
        || !before(f.actors, f.nactors * ACTOR_SIZE)
        || !before(f.events, f.nevents * f.es)
        || !before(f.entries, f.nentries * ENTRY_SIZE)
    {
        return Err(
            "an event flow whose flowchart, actors, events or entry points are not before its relocation table"
                .to_owned(),
        );
    }
    // (a list that grows is copied from these bytes: each actor's nonempty lists must be inside them)
    for i in 0..f.nactors {
        let a = f.actors + i * ACTOR_SIZE;
        for (at_list, at_n) in [(ACTOR_ACTIONS, ACTOR_NACTIONS), (ACTOR_QUERIES, ACTOR_NQUERIES)] {
            let (list, n) = (r64(b, a + at_list), usize::from(r16(b, a + at_n)));
            if n > 0 && !usize::try_from(list).is_ok_and(|l| before(l, n * 8)) {
                return Err(
                    "an event flow whose actor's actions or queries are not before its relocation table".to_owned()
                );
            }
        }
    }
    // (and each entry point's list of the subflows it reaches, which the writer reads and copies)
    for i in 0..f.nentries {
        let ent = f.entries + i * ENTRY_SIZE;
        let (list, n) = (r64(b, ent + ENTRY_SUBFLOWS), usize::from(r16(b, ent + ENTRY_NSUBFLOWS)));
        if n > 0 && !usize::try_from(list).is_ok_and(|l| before(l, n * 2)) {
            return Err(
                "an event flow whose entry point's list of subflows is not before its relocation table".to_owned()
            );
        }
    }
    Ok(f)
}

/// Whether `b` is an event flow by its header (`BFEVFL`): the flow patches' file, and none of the others'.
#[must_use]
pub fn is_flow(b: &[u8]) -> bool {
    b.starts_with(b"BFEVFL\0\0")
}

/// The relocation table's pointers, sorted; `None` when it is not one.
fn relt_read(f: &Flow<'_>) -> Option<Vec<u32>> {
    let t = f.relt;
    let nsections = r32(f.b, t + 8) as usize;
    if nsections > 64 || !f.holds((t + 16) as u64, (nsections * 24) as u64) {
        return None;
    }
    let entries = t + 16 + nsections * 24;
    let mut out = Vec::new();
    for k in 0..nsections {
        let s = t + 16 + k * 24;
        let (base, first, count) = (u64::from(r32(f.b, s + 8)), r32(f.b, s + 16) as usize, r32(f.b, s + 20) as usize);
        if !f.holds((entries + first * 8) as u64, (count * 8) as u64) {
            return None;
        }
        for e in 0..count {
            let x = entries + (first + e) * 8;
            let (at, bits) = (u64::from(r32(f.b, x)), r32(f.b, x + 4));
            for i in 0..32 {
                if bits >> i & 1 == 1 {
                    // (a pointer of the data, before the table: the writer keeps those bytes alone)
                    let p = base + at + 8 * i;
                    if p + 8 > t as u64 {
                        return None;
                    }
                    out.push(u32::try_from(p).ok()?);
                }
            }
        }
    }
    out.sort_unstable();
    Some(out)
}

// ---- the ops

/// A param's value, as the op's JSON wrote it.
#[derive(Debug, Clone)]
enum Param {
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(String),
    /// An actor identifier (a subflow's param): the actor's name and sub name.
    Actor(String, String),
}

enum Kind {
    /// A new action event: its next event.
    Action { next: u16, params: Vec<(String, Param)> },
    /// A check of a flag: case 0 (set) and 1 (clear), and the flag's game name.
    Branch { then: u16, before: u16, flag: String },
    /// A query's answer choosing the next event: its params, and the event of each answer (answer 0 first).
    Switch { params: Vec<(String, Param)>, cases: Vec<u16> },
    /// A call of another flow's entry point (by names: the game finds them as it plays), its params, then `next`.
    Subflow { next: u16, params: Vec<(String, Param)>, flowchart: String, entry: String },
}

struct New {
    /// `<mod>.<id>`.
    name: String,
    id: String,
    actor: u16,
    verb: u16,
    kind: Kind,
}

/// A container of params as read: each param's name (its DIC's, in its items' order), and its item's place and type.
/// (its names borrowed from the file: a malformed one may name every param by one long text, never copied)
struct Container<'a> {
    names: Vec<&'a [u8]>,
    types: Vec<u8>,
}

/// An event's params a params op sets: its container in the file, and the new values by item (the others' places read
/// from the container as it is written: only what is written takes memory, and the writer bounds that).
struct ParamSet {
    at: usize,
    n: usize,
    set: std::collections::BTreeMap<usize, Param>,
}

/// An actor a patch adds to the flow (one the flow did not have): its name, and the actions and queries its ops use.
struct NewActor {
    name: String,
    /// Its own name in the scene (the game's second name); empty: any of that actor.
    instance: String,
    /// The game makes it when it is not in the scene ([`CREATE`]); if not, it is bound only when it is ([`BIND_ONLY`]).
    create: bool,
    verbs: [Vec<String>; 2],
}

/// How the game brings in a flow's actor as it loads the flow.
const CREATE_METHOD: &str = "EventMemberCreateMethod";
/// [`CREATE_METHOD`]: found in the scene, made when it is not there (most of the game's actors).
const CREATE: i32 = 0;
/// [`CREATE_METHOD`]: found in the scene, or left out (`Dm_SY_Ocarina_SariaSong`'s Saria).
const BIND_ONLY: i32 = 3;

/// The other params a flow actor added by a patch is bound with: the game's own for an actor of the scene found by its name
/// (`Get_Epona`'s `Animal_Epona_Adult`, its other actors).
const NEW_ACTOR_PARAMS: [(&str, &str); 5] = [
    ("IsBindNearestActor", "false"),
    ("IsGrounding", "false"),
    ("IsWorld", "false"),
    ("UseEventModelAnime", "\u{4f7f}\u{7528}\u{3057}\u{306a}\u{3044}"),
    ("UseEventAS", "\u{4f7f}\u{7528}\u{3057}\u{306a}\u{3044}"),
];

struct Work<'a> {
    f: Flow<'a>,
    /// How many of the flow's actors are the game's own: the ones after them are earlier patches'.
    game_actors: usize,
    /// The actors a patch adds, after the game's.
    actors: Vec<NewActor>,
    /// The actions (0) and queries (1) a patch adds to the game's own actors, by actor, after theirs.
    verbs: std::collections::BTreeMap<usize, [Vec<String>; 2]>,
    /// The game's events, copied: their links redirected here.
    ev: Vec<u8>,
    /// A copy of the game's file up to its relocation table: the old switches' cases, the forks, the entry points are
    /// changed in it.
    file: Vec<u8>,
    nw: Vec<New>,
    /// The params the patch sets, by the game event's index.
    sets: std::collections::BTreeMap<usize, ParamSet>,
    /// The patching mod's id: its new events' names, and the owner of a flag named `":id"`.
    prefix: &'a str,
    /// The checks earlier patches added (their names in the flow): the loop guard counted on each one's flag.
    checks: &'a std::collections::BTreeSet<String>,
}

/// A flag named as the mod names its content (`":Sung"` the patching mod's own, `"<mod>:Sung"` another's): its game
/// name, as `content.flag` makes it; `None` when it names none. A name without a `:` is a game name, as it is.
pub(crate) fn flag_name(prefix: &str, flag: &str) -> Option<String> {
    let Some((owner, id)) = flag.split_once(':') else { return Some(flag.to_owned()) };
    let owner = if owner.is_empty() { prefix } else { owner };
    (!owner.is_empty() && crate::plan::id_ok(id)).then(|| format!("{}.{id}", crate::plan::word(owner)))
}

/// Whether a param of this name holds a flag's name, so that a mod may give a content flag's `:id` there: the one an
/// event sets or reads (`GameDataName`), or one that hides a question's answer (`ChoiceExcludeGameData1` to `5`, the
/// game's `EventTriggerExcludeNextTalkChoice`).
pub(crate) fn is_flag_param(name: &str) -> bool {
    name == "GameDataName" || name.starts_with("ChoiceExcludeGameData")
}

/// An op's string member.
fn op_str<'o>(op: &'o Json, key: &str) -> Option<&'o str> {
    op.get(key).and_then(Json::as_str)
}

/// Each op of a flow patch (an action, branch, switch, subflow or entry) whose `next`, `before`, `then`, `to` or one
/// of whose `cases` is an id that only an op after it gives (an action's, branch's, switch's or subflow's: an entry
/// names an entry point, no event):
/// the ops apply in order, so when it is applied that id names no event of the patch yet. Each such op's index, and
/// why. Read from the patch alone, so it can't tell whether the flow has an event of that name: when it has none, the
/// game leaves the op out; when it has one, the op names the flow's event (a name is the patch's own id only once an
/// op before has given it) and putting the later op first would change where it goes. A check reports these as
/// warnings for that reason.
#[must_use]
pub fn later_ids(ops: &[PatchOp]) -> Vec<(usize, String)> {
    // (the ops that make an event of their id)
    fn id_of(op: &PatchOp) -> Option<&str> {
        let j = op.value.as_ref()?;
        matches!(op_str(j, "op"), Some("action" | "branch" | "switch" | "subflow"))
            .then_some(op.key.as_deref())
            .flatten()
    }
    // (the ops that name events: those, and an entry's `to`)
    fn names_events(op: &PatchOp) -> bool {
        id_of(op).is_some() || op.value.as_ref().is_some_and(|j| op_str(j, "op") == Some("entry"))
    }
    // (each id's ops, in order: once for the patch, not once per name an op gives)
    let mut at: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
    for (i, op) in ops.iter().enumerate() {
        if let Some(id) = id_of(op) {
            at.entry(id).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let Some(j) = op.value.as_ref().filter(|_| names_events(op)) else { continue };
        let cases = j.get("cases").and_then(Json::as_array).unwrap_or_default();
        let named = ["next", "before", "then", "to"]
            .into_iter()
            .filter_map(|key| op_str(j, key).map(|n| (key, n)))
            .chain(cases.iter().filter_map(Json::as_str).map(|n| ("cases", n)));
        for (key, name) in named {
            let Some(list) = at.get(name) else { continue };
            if list[0] < i {
                continue;
            }
            let Some(&k) = list.get(list.partition_point(|&x| x <= i)) else { continue };
            let what = if key == "cases" { "one of its \"cases\"".to_owned() } else { format!("its \"{key}\"") };
            out.push((
                i,
                format!(
                    "{what} is \"{}\", the id of op {}, after it: the ops apply in order, so an op names only the \
                     flow's events and the ids of the ops before it. If the flow has no event \"{}\", the game leaves \
                     this op out: put op {} before op {} (if it has one, this op goes to the flow's event)",
                    cut(name, 40),
                    k + 1,
                    cut(name, 40),
                    k + 1,
                    i + 1
                ),
            ));
            break;
        }
    }
    out
}

impl Work<'_> {
    /// An actor by its name: one of the flow's, or one a patch added (numbered after them).
    ///
    /// With an `instance`, the one of that name in the scene. With none, the first of the game's own flow, else the one
    /// a patch added with none: never one an earlier patch added for an instance.
    fn actor_find(&self, name: &str, instance: Option<&str>) -> Option<usize> {
        let text = |at: usize, s: &str| self.f.pstr(r64(self.f.b, at)) == Some(s.as_bytes());
        let own = instance.unwrap_or_default();
        (0..self.f.nactors)
            .find(|&i| {
                let a = self.f.actors + i * ACTOR_SIZE;
                text(a, name) && ((instance.is_none() && i < self.game_actors) || text(a + ACTOR_INSTANCE, own))
            })
            .or_else(|| {
                let added = self.actors.iter().position(|a| a.name == name && a.instance == own);
                added.map(|k| self.f.nactors + k)
            })
    }
    /// The subflow events the events from `start` reach (through nexts, switches' cases, forks and their joins), new
    /// or the flow's own: what an entry point that starts there lists of them. The game runs a subflow only from that
    /// list (its context prepared as the entry point starts), so one missing from it faults as it is reached: a new
    /// one, or one of the flow's that an entry point reaches now only through a route a patch changed.
    fn subflows_from(&self, start: u16) -> Vec<u16> {
        let total = self.f.nevents + self.nw.len();
        let mut seen = vec![false; total];
        let mut stack = vec![start];
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            let i = usize::from(i);
            if i >= total || seen[i] {
                continue;
            }
            seen[i] = true;
            if i >= self.f.nevents {
                match &self.nw[i - self.f.nevents].kind {
                    Kind::Action { next, .. } => stack.push(*next),
                    Kind::Subflow { next, .. } => {
                        out.push(u16_of(i));
                        stack.push(*next);
                    }
                    Kind::Branch { then, before, .. } => stack.extend([*then, *before]),
                    Kind::Switch { cases, .. } => stack.extend(cases),
                }
                continue;
            }
            // (the game's events: a subflow among them, their links, and a fork's join)
            if matches!(self.ev[i * self.f.es + EV_TYPE], EV_SUBFLOW | EV_SUBFLOW_SWITCH) {
                out.push(u16_of(i));
            }
            stack.extend(self.links(i).into_iter().map(|(x, _)| self.slot(x)));
            stack.extend(self.fork_join(i).map(u16_of));
        }
        out.sort_unstable();
        out
    }

    /// Whether the flow's actor `i` is bound only when it is in the scene.
    fn bind_only(&self, i: usize) -> bool {
        if i >= self.f.nactors {
            return !self.actors[i - self.f.nactors].create;
        }
        // (the actors are before the relocation table: their bytes in the file are never changed)
        let at = r64(&self.file, self.f.actors + i * ACTOR_SIZE + ACTOR_PARAMS);
        let Some(c) = self.container(at) else { return false };
        c.names.iter().position(|n| *n == CREATE_METHOD.as_bytes()).is_some_and(|k| {
            let item = r64(&self.file, at as usize + 16 + k * 8) as usize;
            c.types[k] == CT_INT && self.file.len() >= item + 20 && r32(&self.file, item + 16) == BIND_ONLY as u32
        })
    }
    /// An actor by its name, added to the flow when it has none of that name. `create` is what the op says of an actor
    /// that is not in the scene: an actor the flow has is as it is, so `false` is refused for one the game makes.
    fn actor_or_add(&mut self, name: &str, instance: Option<&str>, create: Option<bool>) -> Result<usize, String> {
        if let Some(a) = self.actor_find(name, instance) {
            if create == Some(false) && !self.bind_only(a) {
                return Err(format!(
                    "the flow has the actor \"{}\" already, made when it is not there (\"create\": false goes on the \
                     op that adds an actor)",
                    cut(name, 80)
                ));
            }
            return Ok(a);
        }
        if self.f.nactors + self.actors.len() >= usize::from(NONE) - 1 {
            return Err("the flow has as many actors as it can".to_owned());
        }
        self.actors.push(NewActor {
            name: name.to_owned(),
            instance: instance.unwrap_or_default().to_owned(),
            create: create.unwrap_or(true),
            verbs: [Vec::new(), Vec::new()],
        });
        Ok(self.f.nactors + self.actors.len() - 1)
    }
    /// An action (queries: a query) of an actor by its name, added to the actor when it has none of that name. The
    /// limits are checked before a name is added, so an op refused here leaves the lists as they were.
    fn verb_or_add(&mut self, actor: usize, queries: bool, name: &str) -> Result<usize, String> {
        let q = usize::from(queries);
        let what = if queries { "queries" } else { "actions" };
        let (n, list) = if actor >= self.f.nactors {
            (0, &self.actors[actor - self.f.nactors].verbs[q][..])
        } else {
            if let Some(i) = self.verb_find(actor, queries, name) {
                return Ok(i);
            }
            let a = self.f.actors + actor * ACTOR_SIZE;
            let n = usize::from(r16(self.f.b, a + if queries { ACTOR_NQUERIES } else { ACTOR_NACTIONS }));
            (n, self.verbs.get(&actor).map_or(&[][..], |l| &l[q][..]))
        };
        if let Some(i) = list.iter().position(|v| v == name) {
            return Ok(n + i);
        }
        if n + list.len() >= usize::from(NONE) {
            return Err(format!("the actor has as many {what} as it can"));
        }
        // (the flowchart's total of actions or queries is a u16 too)
        let game = usize::from(r16(self.f.b, self.f.fc + FC_COUNTS + 2 + 2 * q));
        let added = self.verbs.values().map(|l| l[q].len()).sum::<usize>()
            + self.actors.iter().map(|a| a.verbs[q].len()).sum::<usize>();
        if game + added >= usize::from(NONE) {
            return Err(format!("the flow has as many {what} as it can"));
        }
        let list = if actor >= self.f.nactors {
            &mut self.actors[actor - self.f.nactors].verbs[q]
        } else {
            &mut self.verbs.entry(actor).or_default()[q]
        };
        list.push(name.to_owned());
        Ok(n + list.len() - 1)
    }
    /// The index of `name` in the actor's actions (queries: true) list.
    fn verb_find(&self, actor: usize, queries: bool, name: &str) -> Option<usize> {
        let a = self.f.actors + actor * ACTOR_SIZE;
        let list = r64(self.f.b, a + if queries { ACTOR_QUERIES } else { ACTOR_ACTIONS });
        let n = usize::from(r16(self.f.b, a + if queries { ACTOR_NQUERIES } else { ACTOR_NACTIONS }));
        if n > 0 && !self.f.holds(list, (n * 8) as u64) {
            return None;
        }
        let list = usize::try_from(list).ok()?;
        (0..n).find(|&i| self.f.pstr(r64(self.f.b, list + i * 8)) == Some(name.as_bytes()))
    }
    /// The entry point named `name`'s index.
    fn entry_index(&self, name: &str) -> Option<usize> {
        let dic = r64(self.f.b, self.f.fc + FC_ENTRY_NAMES);
        // (a DIC: its root, then one 16-byte node a name, the name's pointer at +8)
        (0..self.f.nentries).find(|&i| {
            let node = dic.saturating_add(8 + 16 * (i as u64 + 1));
            self.f.holds(node, 16) && self.f.pstr(r64(self.f.b, node as usize + 8)) == Some(name.as_bytes())
        })
    }
    /// The entry point named `name`: its first event now (what the ops before moved it to).
    fn entry_find(&self, name: &str) -> Option<usize> {
        let i = self.entry_index(name)?;
        let first = r16(&self.file, self.f.entries + i * ENTRY_SIZE + ENTRY_MAIN);
        (first != NONE).then_some(usize::from(first))
    }
    /// An event by an id of this patch's ops (first), its name in the flow, or `@<entry>`: an entry point's first
    /// event.
    fn event_find(&self, name: &str) -> Option<usize> {
        if let Some(entry) = name.strip_prefix('@') {
            return self.entry_find(entry);
        }
        if let Some(i) = self.nw.iter().position(|x| x.id == name) {
            return Some(self.f.nevents + i);
        }
        (0..self.f.nevents).find(|&i| self.f.pstr(r64(&self.ev, i * self.f.es)) == Some(name.as_bytes()))
    }

    /// Where a game event `i` names the events it goes on to, each a link `redirect` rewrites, and whether the flags
    /// known before it are still known after it: an action's, a subflow's (it runs another flow) and a join's `next`
    /// (a join only waits); a switch's cases (a query changes no flag) and a subflow switch's (it runs another flow); a
    /// fork's branches (each starts with nothing run). A fork's join is no link (the fork waits on its own join, never
    /// redirected): [`Work::fork_join`]. A list outside the bytes before the relocation table has none.
    fn links(&self, i: usize) -> Vec<(Slot, bool)> {
        let e = i * self.f.es;
        let list = |at: usize, count: usize, size: usize| -> Option<usize> {
            let at = usize::try_from(r64(&self.ev, at)).ok()?;
            (at.checked_add(count.checked_mul(size)?)? <= self.f.relt).then_some(at)
        };
        let n = usize::from(r16(&self.ev, e + EV_A));
        match self.ev[e + EV_TYPE] {
            EV_ACTION | EV_SUBFLOW => vec![(Slot::Ev(e + EV_A), false)],
            EV_JOIN => vec![(Slot::Ev(e + EV_A), true)],
            t @ (EV_SWITCH | EV_SUBFLOW_SWITCH) => list(e + EV_CASES, n, 8)
                .map(|c| (0..n).map(|k| (Slot::File(c + k * 8 + 4), t == EV_SWITCH)).collect())
                .unwrap_or_default(),
            EV_FORK => list(e + EV_PARAMS, n, 2)
                .map(|f| (0..n).map(|k| (Slot::File(f + k * 2), true)).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }
    /// The flow's links all checked, once, before any op: each switch's, subflow switch's and fork's list inside the
    /// bytes before the relocation table, and every link, fork's join and entry point naming one of the flow's events
    /// (or none). The search and `redirect` read these: a flow that fails is refused.
    fn check_links(&self) -> Result<(), String> {
        let n = self.f.nevents;
        // (first, from the counts alone: the lists' bytes in all no more than the bytes before the relocation table.
        // The game's lists are each their own; a flow whose events share one long list many times over is refused,
        // so this check, `redirect` and the loop guard read each at most as many entries as the file has bytes)
        let mut bytes = 0usize;
        for i in 0..n {
            let e = i * self.f.es;
            let count = usize::from(r16(&self.ev, e + EV_A));
            bytes += match self.ev[e + EV_TYPE] {
                EV_SWITCH | EV_SUBFLOW_SWITCH => count * 8,
                EV_FORK => count * 2,
                _ => 0,
            };
            if bytes > self.f.relt {
                return Err("an event flow whose events' cases and branches are more than its data holds".to_owned());
            }
        }
        let mut done = std::collections::BTreeSet::new();
        for i in 0..n {
            let e = i * self.f.es;
            let t = self.ev[e + EV_TYPE];
            // (a list named again, the same place and count: checked once)
            if matches!(t, EV_SWITCH | EV_SUBFLOW_SWITCH | EV_FORK)
                && !done.insert((
                    t == EV_FORK,
                    r64(&self.ev, e + if t == EV_FORK { EV_PARAMS } else { EV_CASES }),
                    r16(&self.ev, e + EV_A),
                ))
            {
                if t == EV_FORK && r16(&self.ev, e + EV_B) != NONE && usize::from(r16(&self.ev, e + EV_B)) >= n {
                    return Err(format!("an event flow whose event {i}'s join is an event it does not have"));
                }
                continue;
            }
            let links = self.links(i);
            let lists = matches!(t, EV_SWITCH | EV_SUBFLOW_SWITCH | EV_FORK);
            if lists && links.len() != usize::from(r16(&self.ev, e + EV_A)) {
                return Err(format!(
                    "an event flow whose event {i}'s cases or branches are not before its relocation table"
                ));
            }
            let to =
                links.into_iter().map(|(s, _)| self.slot(s)).chain((t == EV_FORK).then(|| r16(&self.ev, e + EV_B)));
            if let Some(bad) = to.into_iter().find(|&x| x != NONE && usize::from(x) >= n) {
                return Err(format!("an event flow whose event {i} goes on to event {bad}, which it does not have"));
            }
        }
        for k in 0..self.f.nentries {
            let x = r16(&self.file, self.f.entries + k * ENTRY_SIZE + ENTRY_MAIN);
            if x != NONE && usize::from(x) >= n {
                return Err(format!("an event flow whose entry point starts at event {x}, which it does not have"));
            }
        }
        Ok(())
    }
    /// A game fork's join, when `i` is a fork.
    fn fork_join(&self, i: usize) -> Option<usize> {
        let e = i * self.f.es;
        let j = r16(&self.ev, e + EV_B);
        (self.ev[e + EV_TYPE] == EV_FORK && j != NONE).then_some(usize::from(j))
    }
    fn slot(&self, s: Slot) -> u16 {
        match s {
            Slot::Ev(at) => r16(&self.ev, at),
            Slot::File(at) => r16(&self.file, at),
        }
    }

    /// Every reference to event `from` now names `to`: every link of [`Work::links`] (the events' nexts, the switches'
    /// and subflow switches' cases, the forks' branches, never a fork's join), the new events' and the entry points'
    /// first events; `skip`: the event that must keep its own (the new check).
    fn redirect(&mut self, from: u16, to: u16, skip: usize) {
        for i in 0..self.f.nevents {
            for (s, _) in self.links(i) {
                if self.slot(s) == from {
                    match s {
                        Slot::Ev(at) => w16(&mut self.ev, at, to),
                        Slot::File(at) => w16(&mut self.file, at, to),
                    }
                }
            }
        }
        let first = self.f.nevents;
        for (i, x) in self.nw.iter_mut().enumerate() {
            if first + i == skip {
                continue;
            }
            match &mut x.kind {
                Kind::Action { next, .. } | Kind::Subflow { next, .. } if *next == from => *next = to,
                Kind::Branch { then, before, .. } => {
                    for c in [then, before] {
                        if *c == from {
                            *c = to;
                        }
                    }
                }
                Kind::Switch { cases, .. } => {
                    for c in cases.iter_mut().filter(|c| **c == from) {
                        *c = to;
                    }
                }
                Kind::Action { .. } | Kind::Subflow { .. } => {}
            }
        }
        for i in 0..self.f.nentries {
            let at = self.f.entries + i * ENTRY_SIZE + ENTRY_MAIN;
            if r16(&self.file, at) == from {
                w16(&mut self.file, at, to);
            }
        }
    }

    /// The text of the param `name` as the flow holds it: a flag ([`is_flag_param`]) named by a content flag's `:id`
    /// by its game name, any other text as it is.
    fn flag_text(&self, name: &str, text: &str) -> Result<String, String> {
        if !is_flag_param(name) || !text.contains(':') {
            return Ok(text.to_owned());
        }
        flag_name(self.prefix, text).filter(|n| n.len() < 256).ok_or_else(|| {
            format!("\"{}\" names no content flag (\":id\", the mod's own; \"<mod>:id\", another's)", cut(text, 80))
        })
    }

    /// An op's params as the flow holds them: a flag by its game name ([`Work::flag_text`]), each text checked for
    /// length.
    fn flag_params(&self, mut params: Vec<(String, Param)>) -> Result<Vec<(String, Param)>, String> {
        for (k, v) in &mut params {
            if let Param::Str(text) = v {
                *text = self.flag_text(k, text)?;
            }
        }
        let long = |t: &str| t.len() > TEXT_MAX;
        let long_param = |v: &Param| match v {
            Param::Str(s) => long(s),
            Param::Actor(a, b) => long(a) || long(b),
            _ => false,
        };
        if let Some((k, _)) = params.iter().find(|(k, v)| long(k) || long_param(v)) {
            return Err(format!(
                "the param \"{}\" is over {TEXT_MAX} bytes, the longest text an event flow holds",
                cut(k, 40)
            ));
        }
        Ok(params)
    }

    /// Whether a check of `flag` put before `before`, its case 0 (the flag set) to `then`, would route to itself:
    /// from `then`, by every link (as [`Work::links`] and the new events have them), `before` is reached, whose links
    /// the check takes over. The flags this patch's checks read are known along a route until something that may
    /// change one (an action, a subflow): a check of a known flag takes only the case its value takes. A fork's join
    /// is followed but is no link to `before`. The event whose link is `before`, when it is; `Err` when the search
    /// would keep more than [`ROUTES_MAX`] states of 24 bytes (the check is refused). The first 64 flags are tracked.
    fn reaches(&self, then: usize, before: usize, flag: &str) -> Result<Option<usize>, ()> {
        // (`then` the same event as `before`: the check's case 0 keeps its own link to it, no loop)
        if then == before {
            return Ok(None);
        }
        // (the flags by a small id, the new check's 0: the first 64 are tracked, a bit each, the others never known,
        // so their checks take both cases. A state, an event and the flags known there, is a fixed 24 bytes)
        let mut ids: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::from([(flag, 0)]);
        let branch_bit: Vec<u64> = self
            .nw
            .iter()
            .map(|x| match &x.kind {
                Kind::Branch { flag, .. } => {
                    let n = u32::try_from(ids.len()).unwrap_or(u32::MAX);
                    1u64.checked_shl(*ids.entry(flag.as_str()).or_insert(n)).unwrap_or(0)
                }
                Kind::Action { .. } | Kind::Switch { .. } | Kind::Subflow { .. } => 0,
            })
            .collect();
        // (known: the bits of the flags known; set: of those, the ones set)
        type State = (usize, u64, u64);
        let total = self.f.nevents + self.nw.len();
        let start: State = (then, 1, 1);
        let mut seen = std::collections::BTreeSet::from([start]);
        let mut todo = vec![start];
        while let Some((at, known, set)) = todo.pop() {
            let mut step = |n: usize, link: bool, st: (u64, u64)| -> Result<Option<usize>, ()> {
                if link && n == before {
                    return Ok(Some(at));
                }
                // (a link past the events: the flow's are checked before any op, the new ones name events found)
                if n < total && seen.insert((n, st.0, st.1)) {
                    if seen.len() > ROUTES_MAX {
                        return Err(());
                    }
                    todo.push((n, st.0, st.1));
                }
                Ok(None)
            };
            if at < self.f.nevents {
                for (s, keep) in self.links(at) {
                    let n = self.slot(s);
                    if n != NONE
                        && let Some(r) = step(usize::from(n), true, if keep { (known, set) } else { (0, 0) })?
                    {
                        return Ok(Some(r));
                    }
                }
                if let Some(j) = self.fork_join(at) {
                    step(j, false, (0, 0))?;
                }
                continue;
            }
            let k = at - self.f.nevents;
            match &self.nw[k].kind {
                Kind::Action { next, .. } | Kind::Subflow { next, .. } => {
                    if *next != NONE
                        && let Some(r) = step(usize::from(*next), true, (0, 0))?
                    {
                        return Ok(Some(r));
                    }
                }
                // (a query changes no flag: what is known goes on with each case)
                Kind::Switch { cases, .. } => {
                    for &c in cases {
                        if c != NONE
                            && let Some(r) = step(usize::from(c), true, (known, set))?
                        {
                            return Ok(Some(r));
                        }
                    }
                }
                Kind::Branch { then, before: b, .. } => {
                    let bit = branch_bit[k];
                    for (on, c) in [(true, *then), (false, *b)] {
                        let v = if on { bit } else { 0 };
                        if known & bit != 0 && set & bit != v {
                            continue;
                        }
                        if let Some(r) = step(usize::from(c), true, (known | bit, (set & !bit) | v))? {
                            return Ok(Some(r));
                        }
                    }
                }
            }
        }
        Ok(None)
    }
    /// An event's name in the flow, or a new one's id.
    fn event_name(&self, i: usize) -> String {
        if i < self.f.nevents {
            let name = self.f.pstr(r64(&self.ev, i * self.f.es));
            return name.map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
        }
        self.nw.get(i - self.f.nevents).map(|x| x.id.clone()).unwrap_or_default()
    }

    /// One op on the work, or why it does not apply.
    fn op(&mut self, op: &PatchOp) -> Result<(), String> {
        let (Some(j), Some(id)) = (op.value.as_ref(), op.key.as_deref()) else {
            return Err("an op is checked as the file is read: this one was not".to_owned());
        };
        let kind = op_str(j, "op").unwrap_or("");
        if kind == "params" {
            return self.params(id, op);
        }
        if self.nw.len() >= NEW || self.f.nevents + self.nw.len() >= usize::from(NONE) - 1 {
            return Err("the flow has as many events as it can".to_owned());
        }
        if self.nw.iter().any(|x| x.id == id) {
            return Err(format!("the id \"{}\" is this patch's already", cut(id, 40)));
        }
        let name = format!("{}.{id}", self.prefix);
        if name.len() >= 160 {
            return Err("the new event's name would be over 159 bytes".to_owned());
        }
        if self.event_find(&name).is_some() {
            return Err(format!("the flow has an event named \"{}\" already", cut(&name, 80)));
        }
        let me = self.f.nevents + self.nw.len();
        if kind == "actor" {
            // (no event made: the actor, and the verbs it lacks, for the events of this patch's ops after it)
            let actor = op_str(j, "actor").unwrap_or("");
            let a = self.actor_or_add(actor, op_str(j, "instance"), j.get("create").and_then(|v| v.as_bool()))?;
            for (key, queries) in [("actions", false), ("queries", true)] {
                for v in j.get(key).and_then(Json::as_array).unwrap_or(&[]).iter().filter_map(Json::as_str) {
                    self.verb_or_add(a, queries, v)?;
                }
            }
            return Ok(());
        }
        if kind == "entry" {
            // (no event made: the entry point starts at an event of the flow's, or an op's)
            let (entry, to) = (op_str(j, "entry").unwrap_or(""), op_str(j, "to").unwrap_or(""));
            let i =
                self.entry_index(entry).ok_or_else(|| format!("the flow has no entry point \"{}\"", cut(entry, 80)))?;
            let t = self.event_find(to).ok_or_else(|| format!("the flow has no event \"{}\" (to)", cut(to, 80)))?;
            w16(&mut self.file, self.f.entries + i * ENTRY_SIZE + ENTRY_MAIN, u16_of(t));
            return Ok(());
        }
        if kind == "switch" {
            let (actor, query) = (op_str(j, "actor").unwrap_or(""), op_str(j, "query").unwrap_or(""));
            let mut cases = Vec::new();
            for c in j.get("cases").and_then(Json::as_array).unwrap_or(&[]).iter().filter_map(Json::as_str) {
                let t =
                    self.event_find(c).ok_or_else(|| format!("the flow has no event \"{}\" (cases)", cut(c, 80)))?;
                cases.push(u16_of(t));
            }
            let params = self.flag_params(params_of(op, "params"))?;
            // (an actor or query the flow lacks is added, as an action's: checked last)
            let a = self.actor_or_add(actor, op_str(j, "instance"), j.get("create").and_then(|v| v.as_bool()))?;
            let v = self.verb_or_add(a, true, query)?;
            self.nw.push(New {
                name,
                id: id.to_owned(),
                actor: u16_of(a),
                verb: u16_of(v),
                kind: Kind::Switch { params, cases },
            });
            return Ok(());
        }
        if kind == "subflow" {
            let (flowchart, entry) = (op_str(j, "flowchart").unwrap_or(""), op_str(j, "entry").unwrap_or(""));
            if flowchart.is_empty() || entry.is_empty() || flowchart.len() > TEXT_MAX || entry.len() > TEXT_MAX {
                return Err("a subflow names its flowchart and its entry point".to_owned());
            }
            let next = match op_str(j, "next") {
                Some(n) => u16_of(
                    self.event_find(n).ok_or_else(|| format!("the flow has no event \"{}\" (next)", cut(n, 80)))?,
                ),
                None => NONE,
            };
            let params = self.flag_params(params_of(op, "params"))?;
            self.nw.push(New {
                name,
                id: id.to_owned(),
                actor: 0,
                verb: 0,
                kind: Kind::Subflow { next, params, flowchart: flowchart.to_owned(), entry: entry.to_owned() },
            });
            return Ok(());
        }
        if kind == "action" {
            let (actor, action) = (op_str(j, "actor").unwrap_or(""), op_str(j, "action").unwrap_or(""));
            let next = match op_str(j, "next") {
                Some(n) => u16_of(
                    self.event_find(n).ok_or_else(|| format!("the flow has no event \"{}\" (next)", cut(n, 80)))?,
                ),
                None => NONE,
            };
            let params = self.flag_params(params_of(op, "params"))?;
            // (an actor or action the flow lacks is added to it, as the game's own flows name them: checked last, so an
            // op that does not apply adds nothing)
            let a = self.actor_or_add(actor, op_str(j, "instance"), j.get("create").and_then(|v| v.as_bool()))?;
            let v = self.verb_or_add(a, false, action)?;
            self.nw.push(New {
                name,
                id: id.to_owned(),
                actor: u16_of(a),
                verb: u16_of(v),
                kind: Kind::Action { next, params },
            });
            return Ok(());
        }
        let (before, then, flag) =
            (op_str(j, "before").unwrap_or(""), op_str(j, "then").unwrap_or(""), op_str(j, "flag").unwrap_or(""));
        let b =
            self.event_find(before).ok_or_else(|| format!("the flow has no event \"{}\" (before)", cut(before, 80)))?;
        let t = self.event_find(then).ok_or_else(|| format!("the flow has no event \"{}\" (then)", cut(then, 80)))?;
        let flag = flag_name(self.prefix, flag).filter(|n| n.len() < 256).ok_or_else(|| {
            format!("\"{}\" names no content flag (\":id\", the mod's own; \"<mod>:id\", another's)", cut(flag, 80))
        })?;
        let reached = self.reaches(t, b, &flag).map_err(|()| {
            format!(
                "the check's routes from \"{}\" (then) are too many to tell whether it routes to itself (over \
                 {ROUTES_MAX} ways through the flow's checks): put it before another event",
                cut(then, 80)
            )
        })?;
        if let Some(at) = reached {
            return Err(format!(
                "the check would route to itself: \"{}\" (then) goes on to \"{}\", whose next or a check's \
                 case is \"{}\" (before), the event the check is put before: the event would loop forever",
                cut(then, 80),
                cut(&self.event_name(at), 80),
                cut(before, 80)
            ));
        }
        // (the game's own check of a flag: GameDataActor's query, added to a flow that lacks it)
        let a = self.actor_or_add("GameDataActor", None, None)?;
        let v = self.verb_or_add(a, true, "EventQueryIsGameDataBool")?;
        self.nw.push(New {
            name,
            id: id.to_owned(),
            actor: u16_of(a),
            verb: u16_of(v),
            kind: Kind::Branch { then: u16_of(t), before: u16_of(b), flag },
        });
        self.redirect(u16_of(b), u16_of(me), me);
        Ok(())
    }
}

impl<'a> Work<'a> {
    /// The container of params at `at` in the bytes before the relocation table; `None` when it is not one inside
    /// those bytes.
    fn container(&self, at: u64) -> Option<Container<'a>> {
        let b = &self.file;
        let inside =
            |at: u64, n: usize| usize::try_from(at).ok().and_then(|a| a.checked_add(n)).is_some_and(|e| e <= b.len());
        if !inside(at, 16) || b[at as usize] != CT_CONTAINER {
            return None;
        }
        let at = at as usize;
        let n = usize::from(r16(b, at + 2));
        let dic = r64(b, at + 8);
        if !inside(at as u64, 16 + n * 8) || !inside(dic, 8 + (n + 1) * 16) {
            return None;
        }
        let dic = dic as usize;
        if &b[dic..dic + 4] != b"DIC " || r32(b, dic + 4) as usize != n {
            return None;
        }
        let mut names = Vec::with_capacity(n);
        let mut types = Vec::with_capacity(n);
        for i in 0..n {
            // (a DIC's entry 0 is its root: entry i + 1 names item i)
            let name = self.f.pstr(r64(b, dic + 8 + (i + 1) * 16 + 8))?;
            names.push(name);
            let item = r64(b, at + 16 + i * 8);
            if !inside(item, 16) {
                return None;
            }
            types.push(b[item as usize]);
        }
        Some(Container { names, types })
    }

    /// A params op: new values for some of an event's params, each checked against the param the event has.
    fn params(&mut self, event: &str, op: &PatchOp) -> Result<(), String> {
        // (by its name in the flow alone: an id of this patch's that is the same as a flow event's name means its own
        // new event, "<mod>.<id>", not the flow's)
        let found = (0..self.f.nevents).find(|&i| self.f.pstr(r64(&self.ev, i * self.f.es)) == Some(event.as_bytes()));
        let Some(i) = found else {
            let own = self.nw.iter().any(|x| x.id == event || format!("{}.{}", self.prefix, x.id) == event);
            return Err(if own {
                format!("\"{}\" is an event of this patch: an action op gives its params itself", cut(event, 80))
            } else {
                format!("the flow has no event \"{}\" (event)", cut(event, 80))
            });
        };
        let e = i * self.f.es;
        if !matches!(self.ev[e + EV_TYPE], EV_ACTION | EV_SWITCH | EV_SUBFLOW | EV_SUBFLOW_SWITCH) {
            return Err(format!("the event \"{}\" is a fork or a join: it has no params", cut(event, 80)));
        }
        let at = r64(&self.ev, e + EV_PARAMS);
        let wanted: Vec<(String, Value)> = match op.raw.as_deref().and_then(|r| r.get("set")) {
            Some(Value::Obj(m)) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => Vec::new(),
        };
        // (a check an earlier patch added was let through by the loop guard for the flag it reads: another one could
        // make it and another check call each other forever. A flow's own switch the guard follows by both cases)
        if self.checks.contains(event) && wanted.iter().any(|(k, _)| k == "GameDataName" || k == "Index") {
            return Err(format!(
                "\"{}\" is a check an earlier patch added: its flag (GameDataName, Index) is its branch op's, which the \
                 loop guard counted on",
                cut(event, 80)
            ));
        }
        if at == 0 {
            let first = wanted.first().map(|(k, _)| k.as_str()).unwrap_or_default();
            return Err(format!("the event \"{}\" has no params (\"{}\" is set)", cut(event, 80), cut(first, 60)));
        }
        let Container { names, types } = self
            .container(at)
            .ok_or_else(|| format!("the event \"{}\"'s params are not a container inside the flow", cut(event, 80)))?;
        let mut set = std::collections::BTreeMap::new();
        for (k, v) in wanted {
            let Some(n) = names.iter().position(|x| *x == k.as_bytes()) else {
                // (the names listed up to 200 bytes: a malformed flow's may be many and long)
                let mut list = String::new();
                for x in &names {
                    if list.len() > 200 {
                        break;
                    }
                    if !list.is_empty() {
                        list.push_str(", ");
                    }
                    list.push_str(&String::from_utf8_lossy(&x[..x.len().min(201)]));
                }
                if list.len() > 200 {
                    list = format!("{}...", cut(&list, 200));
                }
                return Err(format!(
                    "the event \"{}\" has no param \"{}\" (its params: {list})",
                    cut(event, 80),
                    cut(&k, 60)
                ));
            };
            let t = types[n];
            let head = format!("the event \"{}\"'s param \"{}\"", cut(event, 80), cut(&k, 60));
            let given = match &v {
                Value::Bool(_) => "a bool",
                Value::Num(n) if n.int.is_some() => "a whole number",
                Value::Num(_) => "a number written with a fraction or an exponent",
                _ => "text",
            };
            let want = match t {
                CT_BOOL => "a bool (true or false)",
                CT_INT => "an int (a whole number)",
                CT_FLOAT => "a float (a number)",
                CT_STRING => "text",
                CT_ARGUMENT => "an argument (the value its flow is called with)",
                CT_CONTAINER => "a container",
                CT_WSTRING => "wide text",
                CT_ACTOR => "an actor",
                _ => "an array",
            };
            let value = match (t, &v) {
                (CT_BOOL, Value::Bool(b)) => Param::Bool(*b),
                (CT_INT, Value::Num(n)) => int_param(n).map_err(|why| format!("{head} is an int (32 bits){why}"))?,
                (CT_FLOAT, Value::Num(n)) => {
                    float_param(n).map_err(|why| format!("{head} is a float (32 bits): {why}"))?
                }
                (CT_STRING, Value::Str(s)) if s.len() > TEXT_MAX => {
                    return Err(format!(
                        "the param \"{}\" is over {TEXT_MAX} bytes, the longest text an event flow holds",
                        cut(&k, 40)
                    ));
                }
                (CT_STRING, Value::Str(s)) => Param::Str(self.flag_text(&k, s)?),
                (CT_BOOL | CT_INT | CT_FLOAT | CT_STRING, _) => return Err(format!("{head} is {want}, not {given}")),
                _ => return Err(format!("{head} is {want}: only a bool, an int, a float or text is set")),
            };
            set.insert(n, value);
        }
        // (checked whole first: an op that does not apply sets nothing)
        let ps = self.sets.entry(i).or_insert_with(|| ParamSet {
            at: at as usize,
            n: types.len(),
            set: std::collections::BTreeMap::new(),
        });
        ps.set.extend(set);
        Ok(())
    }
}

/// A params op's number for an int param: a whole number of 32 bits, or what follows "is an int (32 bits)" in why not.
fn int_param(n: &Num) -> Result<Param, &'static str> {
    let range = -2_147_483_648.0..=2_147_483_647.0;
    if n.value.fract() == 0.0 && !range.contains(&n.value) {
        return Err(": this whole number is past its range (-2147483648 to 2147483647)");
    }
    if n.int.is_none() {
        return Err(", a whole number: not one written with a fraction or an exponent");
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(Param::Int(n.value as i32))
}

/// A params op's number for a float param: the f32 that holds it, or why none does. A whole number is held only
/// exactly (past 16777216 an f32 skips some); a number with a fraction is held as nearly as an f32 can.
fn float_param(n: &Num) -> Result<Param, &'static str> {
    #[allow(clippy::cast_possible_truncation)]
    let f = n.value as f32;
    if !f.is_finite() {
        return Err("this number is past its range");
    }
    if f == 0.0 && n.value != 0.0 {
        return Err("this number is too small for it (it would be 0)");
    }
    // (however the number is written: 16777217, 16777217.0, 1.6777217e7; patch/parse.rs refuses one the f64 itself
    // rounds)
    if n.value.fract() == 0.0 && f64::from(f) != n.value {
        return Err("this whole number is past 16777216, and a float does not hold it exactly");
    }
    Ok(Param::Float(f))
}

/// An op's params (an action op's `"params"`, a params op's `"set"`), in their order, each by how the JSON wrote it.
fn params_of(op: &PatchOp, key: &str) -> Vec<(String, Param)> {
    let Some(Value::Obj(m)) = op.raw.as_deref().and_then(|r| r.get(key)) else { return Vec::new() };
    m.iter()
        .map(|(k, v)| {
            let p = match v {
                Value::Bool(b) => Param::Bool(*b),
                // (checked as the file is read: a whole number fits 32 bits)
                Value::Num(n) if n.int.is_some() => Param::Int(n.value as i32),
                #[allow(clippy::cast_possible_truncation)]
                Value::Num(n) => Param::Float(n.value as f32),
                Value::Str(s) => Param::Str(s.clone()),
                // (checked as the file is read: only a subflow's, `{ "actor", "sub"? }`)
                Value::Obj(a) => {
                    let t =
                        |k: &str| a.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.as_str()).unwrap_or("").to_owned();
                    Param::Actor(t("actor"), t("sub"))
                }
                _ => Param::Str(String::new()),
            };
            (k.clone(), p)
        })
        .collect()
}

fn cut(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut e = n;
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    &s[..e]
}

// ---- writing

/// A container of params (`Container._do_write`), its pointers and texts registered: an action's params in their
/// order, or a branch's `GameDataName` (the flag) and `Index` (-1).
fn write_container(o: &mut Out, params: &[(String, Param)]) -> Result<usize, TooLarge> {
    let n = params.len();
    o.align(8)?;
    let at = o.room(8 + 8 + n * 8)?;
    o.b[at] = CT_CONTAINER;
    w16(&mut o.b, at + 2, u16_of(n));
    o.ptr(at + 8);
    for i in 0..n {
        o.ptr(at + 16 + i * 8);
    }
    // the DIC
    let mut tree = Tree::new();
    for (k, _) in params {
        tree.insert(k.as_bytes());
    }
    let dic = o.put(b"DIC ")?;
    o.room(4)?;
    w32(&mut o.b, dic + 4, u32_of(tree.v.len() - 1));
    w64(&mut o.b, at + 8, dic as u64);
    for d in &tree.v {
        let e = o.room(16)?;
        w32(&mut o.b, e, d.bit as u32);
        w16(&mut o.b, e + 4, u16_of(d.child[0]));
        w16(&mut o.b, e + 6, u16_of(d.child[1]));
        o.text_at(e + 8, d.s);
    }
    // the items
    for (i, (_, v)) in params.iter().enumerate() {
        let item = write_item(o, v)?;
        w64(&mut o.b, at + 16 + i * 8, item as u64);
    }
    Ok(at)
}

/// One param's item (`Container._write_item`): its type, its count (1), its value after its 16 bytes.
fn write_item(o: &mut Out, v: &Param) -> Result<usize, TooLarge> {
    o.align(8)?;
    let item = o.room(16)?;
    w16(&mut o.b, item + 2, 1);
    match v {
        Param::Bool(b) => {
            o.b[item] = CT_BOOL;
            let x = o.room(4)?;
            w32(&mut o.b, x, if *b { 0x8000_0001 } else { 0 });
        }
        Param::Int(n) => {
            o.b[item] = CT_INT;
            let x = o.room(4)?;
            w32(&mut o.b, x, n.cast_unsigned());
        }
        Param::Float(f) => {
            o.b[item] = CT_FLOAT;
            let x = o.room(4)?;
            w32(&mut o.b, x, f.to_bits());
        }
        Param::Str(s) => {
            // (a container's string follows its pointer, not in the string pool: Container._write_item)
            o.b[item] = CT_STRING;
            let slot = o.room(8)?;
            let str_at = o.room(2 + s.len() + 1)?;
            w64(&mut o.b, slot, str_at as u64);
            o.ptr(slot);
            w16(&mut o.b, str_at, u16_of(s.len()));
            o.b[str_at + 2..str_at + 2 + s.len()].copy_from_slice(s.as_bytes());
        }
        Param::Actor(name, sub) => {
            // (its name and sub name, each a pointer to a text of the pool: Container._write_item)
            o.b[item] = CT_ACTOR;
            let x = o.room(16)?;
            o.text_at(x, name.as_bytes());
            o.text_at(x + 8, sub.as_bytes());
        }
    }
    Ok(item)
}

/// The containers of the events whose params a params op sets: each the old one's header (its count, its DIC: the
/// game's names, found as before), its items the old ones but for the new values' items, written after the data; the
/// event points at it.
fn write_sets(w: &Work<'_>, o: &mut Out, events: usize) -> Result<(), TooLarge> {
    for (&i, ps) in &w.sets {
        o.align(8)?;
        let n = ps.n;
        let at = o.room(16 + n * 8)?;
        o.b[at..at + 16].copy_from_slice(&w.file[ps.at..ps.at + 16]);
        o.ptr(at + 8);
        for k in 0..n {
            let item = match ps.set.get(&k) {
                Some(v) => write_item(o, v)? as u64,
                // (the game's item, its place as the container has it: read when the params were, inside the file)
                None => r64(&w.file, ps.at + 16 + k * 8),
            };
            w64(&mut o.b, at + 16 + k * 8, item);
            o.ptr(at + 16 + k * 8);
        }
        let e = events + i * w.f.es;
        w64(&mut o.b, e + EV_PARAMS, at as u64);
        o.ptr(e + EV_PARAMS);
    }
    Ok(())
}

/// The actors' longer array when a patch adds actors, or actions or queries to the game's: the game's actors copied
/// (their pointers at their new places), each one's lists that grow written again after the data, and the new actors
/// (their names, empty sub and argument names, their lists, the game's bind params). The flowchart's actor array,
/// count and its actions' and queries' totals are changed; nothing when nothing is added.
fn write_actors(w: &Work<'_>, o: &mut Out, old: &[u32]) -> Result<(), TooLarge> {
    let f = &w.f;
    if w.actors.is_empty() && w.verbs.is_empty() {
        return Ok(());
    }
    o.align(8)?;
    let total = f.nactors + w.actors.len();
    let arr = o.room(total * ACTOR_SIZE)?;
    o.b[arr..arr + f.nactors * ACTOR_SIZE].copy_from_slice(&w.file[f.actors..f.actors + f.nactors * ACTOR_SIZE]);
    for i in 0..f.nactors {
        for s in (0..ACTOR_SIZE).step_by(8).filter(|s| s + 8 <= ACTOR_SIZE) {
            if old.binary_search(&u32_of(f.actors + i * ACTOR_SIZE + s)).is_ok() {
                o.ptr(arr + i * ACTOR_SIZE + s);
            }
        }
    }
    w64(&mut o.b, f.fc + FC_ACTORS, arr as u64);
    // (a flow with no actors may have no relocation entry here: named now, the table dedups it)
    o.ptr(f.fc + FC_ACTORS);
    w16(&mut o.b, f.fc + FC_COUNTS, u16_of(total));
    let mut added = [0usize; 2];
    // (a list grown: the game's pointers to its names kept, the new names after them)
    let mut grow = |o: &mut Out, a: usize, q: usize, names: &[String]| -> Result<(), TooLarge> {
        if names.is_empty() {
            return Ok(());
        }
        let (at_list, at_n) = if q == 1 { (ACTOR_QUERIES, ACTOR_NQUERIES) } else { (ACTOR_ACTIONS, ACTOR_NACTIONS) };
        let (list, n) = (r64(&o.b, a + at_list) as usize, usize::from(r16(&o.b, a + at_n)));
        o.align(8)?;
        let new = o.room((n + names.len()) * 8)?;
        for k in 0..n {
            let p = r64(&o.b, list + k * 8);
            w64(&mut o.b, new + k * 8, p);
            o.ptr(new + k * 8);
        }
        for (k, name) in names.iter().enumerate() {
            o.text_at(new + (n + k) * 8, name.as_bytes());
        }
        w64(&mut o.b, a + at_list, new as u64);
        o.ptr(a + at_list);
        w16(&mut o.b, a + at_n, u16_of(n + names.len()));
        added[q] += names.len();
        Ok(())
    };
    for (&i, lists) in &w.verbs {
        for (q, list) in lists.iter().enumerate() {
            grow(o, arr + i * ACTOR_SIZE, q, list)?;
        }
    }
    let others: Vec<(String, Param)> = NEW_ACTOR_PARAMS
        .iter()
        .map(|(k, v)| {
            let p = match *v {
                "false" => Param::Bool(false),
                s => Param::Str(s.to_owned()),
            };
            ((*k).to_owned(), p)
        })
        .collect();
    for (j, x) in w.actors.iter().enumerate() {
        let a = arr + (f.nactors + j) * ACTOR_SIZE;
        o.text_at(a, x.name.as_bytes());
        o.text_at(a + ACTOR_INSTANCE, x.instance.as_bytes());
        o.text_at(a + 0x10, b"");
        w16(&mut o.b, a + 0x34, NONE);
        w16(&mut o.b, a + 0x36, 1);
        for q in 0..2 {
            grow(o, a, q, &x.verbs[q])?;
        }
        let method = (CREATE_METHOD.to_owned(), Param::Int(if x.create { CREATE } else { BIND_ONLY }));
        let params: Vec<_> = std::iter::once(method).chain(others.iter().cloned()).collect();
        let c = write_container(o, &params)?;
        w64(&mut o.b, a + ACTOR_PARAMS, c as u64);
        o.ptr(a + ACTOR_PARAMS);
    }
    for (q, at) in [(0, FC_COUNTS + 2), (1, FC_COUNTS + 4)] {
        let n = usize::from(r16(&o.b, f.fc + at)) + added[q];
        w16(&mut o.b, f.fc + at, u16_of(n));
    }
    Ok(())
}

/// The flow written again with the work's new events: every byte of the game's file before its relocation table, the
/// events' longer array, the new data, a new table.
fn write(w: &Work<'_>, old: &[u32]) -> Result<Vec<u8>, TooLarge> {
    write_named(w, old, None)
}

/// [`write`], the flowchart named `name` when one is given (its name's pointer set to a new text).
fn write_named(w: &Work<'_>, old: &[u32], name: Option<&str>) -> Result<Vec<u8>, TooLarge> {
    let f = &w.f;
    let mut o = Out { b: Vec::new(), ptrs: Vec::new(), texts: Vec::new() };
    // the game's bytes up to the relocation table, then the events' longer array
    o.put(&w.file)?;
    o.align(8)?;
    let total = f.nevents + w.nw.len();
    let events = o.room(total * f.es)?;
    o.b[events..events + f.nevents * f.es].copy_from_slice(&w.ev[..f.nevents * f.es]);
    w64(&mut o.b, f.fc + FC_EVENTS, events as u64);
    w16(&mut o.b, f.fc + FC_EVENTS_N, u16_of(total));
    // every pointer of the old table, and each of the moved events' that it named, at its new place
    o.ptrs.extend_from_slice(old);
    for i in 0..f.nevents {
        for s in (0..f.es).step_by(8).filter(|s| s + 8 <= f.es) {
            if old.binary_search(&u32_of(f.events + i * f.es + s)).is_ok() {
                o.ptr(events + i * f.es + s);
            }
        }
    }
    write_actors(w, &mut o, old)?;
    write_sets(w, &mut o, events)?;
    // the new events, and their params, cases and names
    for (i, x) in w.nw.iter().enumerate() {
        let e = events + (f.nevents + i) * f.es;
        o.text_at(e, x.name.as_bytes());
        o.b[e + EV_TYPE] = match x.kind {
            Kind::Action { .. } => EV_ACTION,
            Kind::Subflow { .. } => EV_SUBFLOW,
            Kind::Branch { .. } | Kind::Switch { .. } => EV_SWITCH,
        };
        w16(&mut o.b, e + EV_B, x.actor);
        w16(&mut o.b, e + EV_C, x.verb);
        match &x.kind {
            Kind::Action { next, params } => {
                w16(&mut o.b, e + EV_A, *next);
                if !params.is_empty() {
                    let c = write_container(&mut o, params)?;
                    w64(&mut o.b, e + EV_PARAMS, c as u64);
                    o.ptr(e + EV_PARAMS);
                }
            }
            Kind::Subflow { next, params, flowchart, entry } => {
                w16(&mut o.b, e + EV_A, *next);
                if !params.is_empty() {
                    let c = write_container(&mut o, params)?;
                    w64(&mut o.b, e + EV_PARAMS, c as u64);
                    o.ptr(e + EV_PARAMS);
                }
                o.text_at(e + EV_SUBFLOW_FLOWCHART, flowchart.as_bytes());
                o.text_at(e + EV_SUBFLOW_ENTRY, entry.as_bytes());
            }
            Kind::Branch { then, before, flag } => {
                w16(&mut o.b, e + EV_A, 2);
                let c = write_container(
                    &mut o,
                    &[("GameDataName".to_owned(), Param::Str(flag.clone())), ("Index".to_owned(), Param::Int(-1))],
                )?;
                w64(&mut o.b, e + EV_PARAMS, c as u64);
                o.ptr(e + EV_PARAMS);
                o.align(8)?;
                let cases = o.room(16)?;
                // (EventQueryIsGameDataBool answers 0 for a flag that is set and 1 for one that is clear: the game's own
                // checks say so, IsGet.Item_Melody_* sending case 0 to the lines for a song Link has)
                w32(&mut o.b, cases, 0);
                w16(&mut o.b, cases + 4, *then);
                w32(&mut o.b, cases + 8, 1);
                w16(&mut o.b, cases + 12, *before);
                w64(&mut o.b, e + EV_CASES, cases as u64);
                o.ptr(e + EV_CASES);
            }
            Kind::Switch { params, cases: to } => {
                w16(&mut o.b, e + EV_A, u16_of(to.len()));
                if !params.is_empty() {
                    let c = write_container(&mut o, params)?;
                    w64(&mut o.b, e + EV_PARAMS, c as u64);
                    o.ptr(e + EV_PARAMS);
                }
                o.align(8)?;
                // (each case: its answer (u32), its event (u16), as the game's own switches hold them)
                let cases = o.room(8 * to.len())?;
                for (k, t) in to.iter().enumerate() {
                    w32(&mut o.b, cases + 8 * k, u32_of(k));
                    w16(&mut o.b, cases + 8 * k + 4, *t);
                }
                w64(&mut o.b, e + EV_CASES, cases as u64);
                o.ptr(e + EV_CASES);
            }
        }
    }
    // each entry point's list of the subflows it reaches, those it now reaches and does not list added, new ones or the
    // flow's own reached through a changed route (a new array: the old one left unused; none missing, left as it is)
    for i in 0..f.nentries {
        let ent = f.entries + i * ENTRY_SIZE;
        let (list, n) = (r64(&w.file, ent + ENTRY_SUBFLOWS), usize::from(r16(&w.file, ent + ENTRY_NSUBFLOWS)));
        // (inside the file, flow_read: it fits a usize)
        let mut all: Vec<u16> = (0..n).map(|k| r16(&w.file, list as usize + k * 2)).collect();
        let add: Vec<u16> =
            w.subflows_from(r16(&w.file, ent + ENTRY_MAIN)).into_iter().filter(|x| !all.contains(x)).collect();
        if add.is_empty() {
            continue;
        }
        all.extend(add);
        o.align(8)?;
        let arr = o.room(2 * all.len())?;
        for (k, x) in all.iter().enumerate() {
            w16(&mut o.b, arr + 2 * k, *x);
        }
        w64(&mut o.b, ent + ENTRY_SUBFLOWS, arr as u64);
        if old.binary_search(&u32_of(ent + ENTRY_SUBFLOWS)).is_err() {
            o.ptr(ent + ENTRY_SUBFLOWS);
        }
        w16(&mut o.b, ent + ENTRY_NSUBFLOWS, u16_of(all.len()));
    }
    if let Some(name) = name {
        o.text_at(f.fc + FC_NAME, name.as_bytes());
    }
    // the texts, as pascal strings (each pointer at its length)
    for (slot, s) in std::mem::take(&mut o.texts) {
        o.align(2)?;
        let at = o.room(2 + s.len() + 1)?;
        w16(&mut o.b, at, u16_of(s.len()));
        o.b[at + 2..at + 2 + s.len()].copy_from_slice(&s);
        w64(&mut o.b, slot, at as u64);
    }
    // the relocation table: one section over the data, each entry up to 32 pointers in a row (WriteStream's)
    o.align(8)?;
    let (data_end, relt) = (o.b.len(), o.b.len());
    let mut ptrs = std::mem::take(&mut o.ptrs);
    ptrs.sort_unstable();
    ptrs.dedup(); // (a pointer named twice: once)
    o.put(b"RELT")?;
    o.room(12 + 24)?;
    w32(&mut o.b, relt + 4, u32_of(relt));
    w32(&mut o.b, relt + 8, 1);
    w32(&mut o.b, relt + 16 + 12, u32_of(data_end));
    // (each pointer not taken yet starts an entry, which takes the ones of the next 32 slots of 8 bytes)
    let mut taken = vec![false; ptrs.len()];
    let mut entries = 0u32;
    for i in 0..ptrs.len() {
        if taken[i] {
            continue;
        }
        let base = ptrs[i];
        let mut bits = 0u32;
        for j in i..ptrs.len() {
            if ptrs[j] >= base + 32 * 8 {
                break;
            }
            if !taken[j] && (ptrs[j] - base).is_multiple_of(8) {
                bits |= 1 << ((ptrs[j] - base) / 8);
                taken[j] = true;
            }
        }
        let x = o.room(8)?;
        w32(&mut o.b, x, base);
        w32(&mut o.b, x + 4, bits);
        entries += 1;
    }
    w32(&mut o.b, relt + 16 + 20, entries);
    w32(&mut o.b, HDR_RELT, u32_of(relt));
    let n = u32_of(o.b.len());
    w32(&mut o.b, HDR_SIZE, n);
    Ok(o.b)
}

/// What each entry point of a flow calls, by its name: the flow (empty: this one) and the entry point of it.
pub type Calls = std::collections::BTreeMap<String, Vec<(String, String)>>;

/// The calls each entry point of the flow in `bytes` (decompressed) can reach, as the file lists them (its subflows and
/// subflow switches). `None` when it has no flowchart or cannot be read.
#[must_use]
pub fn calls(bytes: &[u8]) -> Option<Calls> {
    let f = flow_read(bytes).ok()?;
    let text = |at: usize| f.holds(at as u64, 8).then(|| f.pstr(r64(bytes, at))).flatten();
    let owned = |t: &[u8]| String::from_utf8_lossy(t).into_owned();
    let call = |i: usize| {
        let e = f.events + i * f.es;
        let more = match bytes[e + EV_TYPE] {
            EV_SUBFLOW => 0,
            EV_SUBFLOW_SWITCH if f.es >= EV_SUBFLOW_ENTRY + EV_SUBFLOW_SWITCH_NAMES + 8 => EV_SUBFLOW_SWITCH_NAMES,
            _ => return None,
        };
        // (no flowchart named: an entry point of this one)
        let flow = text(e + EV_SUBFLOW_FLOWCHART + more).map(owned).unwrap_or_default();
        Some((flow, owned(text(e + EV_SUBFLOW_ENTRY + more)?)))
    };
    let mut out = Calls::new();
    for k in 0..f.nentries {
        // (the names' DIC: its root, then one 16-byte node a name, the name's pointer at +8)
        let node = usize::try_from(r64(bytes, f.fc + FC_ENTRY_NAMES)).ok()?.checked_add(8 + 16 * (k + 1) + 8)?;
        let Some(name) = text(node) else { continue };
        let ent = f.entries + k * ENTRY_SIZE;
        let (list, n) = (r64(bytes, ent + ENTRY_SUBFLOWS), usize::from(r16(bytes, ent + ENTRY_NSUBFLOWS)));
        // (inside the file, flow_read: it fits a usize)
        let events = (0..n).map(|j| usize::from(r16(bytes, list as usize + j * 2)));
        out.insert(owned(name), events.filter(|&i| i < f.nevents).filter_map(call).collect());
    }
    Some(out)
}

/// The flow in `bytes` (decompressed) with its flowchart named `name`, as the file's header names it too: a flow made
/// from another file (a patch's `from`) is found by the game under its own file's name. `None` when it cannot be read
/// or would be too large; the bytes as they are when the name is its name already.
#[must_use]
pub fn renamed(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    if bytes.len() > MAX || name.is_empty() || name.len() > TEXT_MAX {
        return None;
    }
    let f = flow_read(bytes).ok()?;
    if f.pstr(r64(bytes, f.fc + FC_NAME)) == Some(name.as_bytes()) {
        return Some(bytes.to_vec());
    }
    let old = relt_read(&f)?;
    let ev = bytes[f.events..f.events + f.nevents * f.es].to_vec();
    let file = bytes[..f.relt].to_vec();
    let checks = std::collections::BTreeSet::new();
    let game_actors = f.nactors;
    let w = Work {
        f,
        game_actors,
        actors: Vec::new(),
        verbs: std::collections::BTreeMap::new(),
        ev,
        file,
        nw: Vec::new(),
        sets: std::collections::BTreeMap::new(),
        prefix: "",
        checks: &checks,
    };
    let mut made = write_named(&w, &old, Some(name)).ok()?;
    // (the header's name: the offset of the flowchart's name's characters, past its length)
    let fc = usize::try_from(r64(&made, usize::try_from(r64(&made, HDR_FLOWCHART_PTR)).ok()?)).ok()?;
    let at = usize::try_from(r64(&made, fc + FC_NAME)).ok()?;
    w32(&mut made, HDR_NAME, u32_of(at + 2));
    Some(made)
}

/// One patch's ops applied to the flow in `bytes` (decompressed), its new events named after `prefix` (its mod's id):
/// the new file and the number of ops applied, or why the flow was not written (it cannot be read, no op applies, it
/// would be too large). `game_actors`: how many of its actors are the game's own, `None` for all (no patch before this
/// one). Each op that does not apply is told to `failed` with its index.
fn apply_one(
    bytes: &[u8],
    ops: &[PatchOp],
    prefix: &str,
    checks: &std::collections::BTreeSet<String>,
    game_actors: Option<usize>,
    failed: &mut dyn FnMut(usize, String),
) -> Result<(Vec<u8>, usize, Vec<String>), String> {
    if bytes.len() > MAX {
        return Err(format!("an event flow over {MAX} bytes"));
    }
    let f = flow_read(bytes)?;
    let old = relt_read(&f).ok_or_else(|| {
        "an event flow whose relocation table cannot be read, or names a pointer past the data".to_owned()
    })?;
    let ev = bytes[f.events..f.events + f.nevents * f.es].to_vec();
    let file = bytes[..f.relt].to_vec();
    let mut w = Work {
        game_actors: game_actors.unwrap_or(f.nactors),
        f,
        actors: Vec::new(),
        verbs: std::collections::BTreeMap::new(),
        ev,
        file,
        nw: Vec::new(),
        sets: std::collections::BTreeMap::new(),
        prefix,
        checks,
    };
    w.check_links()?;
    let mut done = 0;
    for (i, op) in ops.iter().enumerate() {
        match w.op(op) {
            Ok(()) => done += 1,
            Err(why) => failed(i, why),
        }
    }
    if done == 0 {
        return Err("no op applies".to_owned());
    }
    let made = write(&w, &old).map_err(|TooLarge| format!("the flow would be over {MAX} bytes"))?;
    let added = w.nw.iter().filter(|x| matches!(x.kind, Kind::Branch { .. })).map(|x| format!("{prefix}.{}", x.id));
    Ok((made, done, added.collect()))
}

/// What applying a target's flow patches came to.
#[derive(Debug, Default)]
pub struct Applied {
    /// The flow written again, `None` when nothing applied.
    pub flow: Option<Vec<u8>>,
    /// How many ops applied.
    pub applied: usize,
    /// Each op that did not apply, and why (a patch that did not apply at all: its first op, with why).
    pub failures: Vec<OpFailure>,
}

/// The event flow `bytes` (a decompressed BFEVFL) with the flow patches of `uses` applied in their order, each on what
/// the ones before it made; `mod_id` gives each use's mod's id (by its layer): its new events' names and the owner of a
/// flag named `":id"`.
#[must_use]
pub fn apply(bytes: &[u8], uses: &[PatchUse<'_>], mod_id: &dyn Fn(i32) -> String) -> Applied {
    let mut out = Applied::default();
    let mut cur: Option<Vec<u8>> = None;
    let mut checks = std::collections::BTreeSet::new();
    let game_actors = flow_read(bytes).ok().map(|f| f.nactors);
    for (u, used) in uses.iter().enumerate() {
        let prefix = mod_id(used.layer);
        let mut failures = Vec::new();
        let base = cur.as_deref().unwrap_or(bytes);
        let failed = &mut |op, why| failures.push(OpFailure { patch: u, op, why });
        match apply_one(base, &used.patch.ops, &prefix, &checks, game_actors, failed) {
            Ok((made, done, added)) => {
                cur = Some(made);
                checks.extend(added);
                out.applied += done;
                out.failures.extend(failures);
            }
            Err(why) => {
                out.failures.extend(failures);
                if !out.failures.iter().any(|f| f.patch == u) {
                    out.failures.push(OpFailure { patch: u, op: 0, why });
                }
            }
        }
    }
    out.flow = cur;
    out
}

#[cfg(test)]
pub(crate) mod tests {
    //! A made-up event flow (BFEVFL 0x400: two actors, a fork and its join, a switch, a subflow, an entry point, params
    //! on three events; nothing of the game), written here as the evfl library lays one out, gets patches through
    //! [`apply`]; the result is read back
    //! by a reader of this module's own, which finds each param by its name as the game does (Nintendo's DIC lookup).

    use super::*;
    use crate::patch::{Patch, conflicts};
    use std::collections::{BTreeMap, BTreeSet};

    const ES: usize = 0x30;

    // ---- the made-up flow
    struct Writer {
        b: Vec<u8>,
        ptrs: BTreeSet<usize>,
    }
    impl Writer {
        fn alloc(&mut self, n: usize, align: usize) -> usize {
            while !self.b.len().is_multiple_of(align) {
                self.b.push(0);
            }
            let at = self.b.len();
            self.b.resize(at + n, 0);
            at
        }
        fn ptr(&mut self, slot: usize, target: usize) {
            w64(&mut self.b, slot, target as u64);
            self.ptrs.insert(slot);
        }
        fn string(&mut self, s: &str) -> usize {
            let at = self.alloc(2 + s.len() + 1, 2);
            w16(&mut self.b, at, u16_of(s.len()));
            self.b[at + 2..at + 2 + s.len()].copy_from_slice(s.as_bytes());
            at
        }
    }

    const ACTORS: [(&str, &[&str], &[&str]); 2] = [
        ("EventSystemActor", &["EventWait"], &[]),
        ("GameDataActor", &["EventTriggerSetGameDataBool"], &["EventQueryIsGameDataBool"]),
    ];
    /// (name, what): an action (actor, action, next), a fork (branches, join), a join (next), a switch (actor, query,
    /// cases), a subflow (next, its flowchart and entry point).
    enum Ev {
        Action(u16, u16, u16),
        Fork(&'static [u16], u16),
        Join(u16),
        Switch(u16, u16, &'static [(u32, u16)]),
        Subflow(u16, &'static str, &'static str),
    }
    const EVENTS: [(&str, Ev); 9] = [
        ("Start", Ev::Action(0, 0, 1)),
        ("Fork", Ev::Fork(&[2, 3], 4)),
        ("A", Ev::Action(0, 0, NONE)),
        ("B", Ev::Action(0, 0, NONE)),
        ("Join", Ev::Join(5)),
        ("Choice", Ev::Switch(1, 0, &[(0, 6), (1, 7)])),
        ("End0", Ev::Action(0, 0, NONE)),
        ("End1", Ev::Action(0, 0, NONE)),
        ("Call", Ev::Subflow(NONE, "Other", "Give")),
    ];
    /// A made-up param: an int, a bool, a float, text, or an argument (the name of one the flow is called with).
    enum Fp {
        I(i32),
        B(bool),
        F(f32),
        S(&'static str),
        Arg(&'static str),
    }
    /// The events with params (by index), each param's name and value, in their order.
    const PARAMS: [(usize, &[(&str, Fp)]); 3] = [
        (5, &[("GameDataName", Fp::S("Test.Flag")), ("Index", Fp::I(-1))]),
        (6, &[("Frames", Fp::I(30)), ("IsWaitEnd", Fp::B(false)), ("Rate", Fp::F(1.0)), ("Note", Fp::S("old"))]),
        (8, &[("ActorName", Fp::S("Item_Old")), ("Count", Fp::I(1)), ("Who", Fp::Arg("Giver"))]),
    ];

    /// The made-up flow (`Event/EventFlow/MadeUp.bfevfl.zs`'s bytes in a test).
    pub(crate) fn made_up_flow() -> Vec<u8> {
        let mut w = Writer { b: Vec::new(), ptrs: BTreeSet::new() };
        let h = w.alloc(0x48, 8);
        w.b[0..8].copy_from_slice(b"BFEVFL\0\0");
        w16(&mut w.b, 8, 0x400);
        w16(&mut w.b, 0xc, 0xfeff);
        w.b[0xe] = 3;
        w16(&mut w.b, 0x20, 1);
        let arr = w.alloc(8, 8);
        w.ptr(h + 0x28, arr);
        let fc = w.alloc(0x48, 8);
        w.ptr(arr, fc);
        w.b[fc..fc + 4].copy_from_slice(b"EVFL");
        let nact: usize = ACTORS.iter().map(|a| a.1.len()).sum();
        let nq: usize = ACTORS.iter().map(|a| a.2.len()).sum();
        for (k, v) in [ACTORS.len(), nact, nq, EVENTS.len(), 1].into_iter().enumerate() {
            w16(&mut w.b, fc + 0x10 + 2 * k, u16_of(v));
        }
        let actors = w.alloc(0x38 * ACTORS.len(), 8);
        let events = w.alloc(ES * EVENTS.len(), 8);
        let entries = w.alloc(0x20, 8);
        w.ptr(fc + 0x28, actors);
        w.ptr(fc + 0x30, events);
        w.ptr(fc + 0x40, entries);
        w16(&mut w.b, entries + 0x1c, 0); // (the entry point starts at Start)
        // (its name, "Talk": a DIC of one, its root then its node, each name's pointer at +8)
        let names = w.alloc(8 + 16 * 2, 8);
        w.b[names..names + 4].copy_from_slice(b"DIC ");
        w32(&mut w.b, names + 4, 1);
        w.ptr(fc + 0x38, names);
        let mut strings: Vec<(usize, &str)> =
            vec![(fc + 0x20, "MadeUp"), (names + 8 + 8, ""), (names + 8 + 16 + 8, "Talk")];
        for (i, (name, actions, queries)) in ACTORS.iter().enumerate() {
            let a = actors + i * 0x38;
            strings.extend([(a, *name), (a + 8, ""), (a + 0x10, "")]);
            for (off, names) in [(0x18, *actions), (0x20, *queries)] {
                if !names.is_empty() {
                    let lst = w.alloc(8 * names.len(), 8);
                    w.ptr(a + off, lst);
                    strings.extend(names.iter().enumerate().map(|(k, n)| (lst + 8 * k, *n)));
                }
            }
            w16(&mut w.b, a + 0x30, u16_of(actions.len()));
            w16(&mut w.b, a + 0x32, u16_of(queries.len()));
            w16(&mut w.b, a + 0x34, NONE);
            w16(&mut w.b, a + 0x36, 1);
        }
        for (i, (name, ev)) in EVENTS.iter().enumerate() {
            let e = events + i * ES;
            strings.push((e, name));
            match ev {
                Ev::Action(actor, action, next) => {
                    w.b[e + 8] = 0;
                    w16(&mut w.b, e + 0xa, *next);
                    w16(&mut w.b, e + 0xc, *actor);
                    w16(&mut w.b, e + 0xe, *action);
                }
                Ev::Switch(actor, query, cases) => {
                    w.b[e + 8] = 1;
                    w16(&mut w.b, e + 0xa, u16_of(cases.len()));
                    w16(&mut w.b, e + 0xc, *actor);
                    w16(&mut w.b, e + 0xe, *query);
                    let c = w.alloc(8 * cases.len(), 8);
                    for (k, (v, to)) in cases.iter().enumerate() {
                        w32(&mut w.b, c + 8 * k, *v);
                        w16(&mut w.b, c + 8 * k + 4, *to);
                    }
                    w.ptr(e + 0x18, c);
                }
                Ev::Fork(branches, join) => {
                    w.b[e + 8] = 2;
                    w16(&mut w.b, e + 0xa, u16_of(branches.len()));
                    w16(&mut w.b, e + 0xc, *join);
                    let f = w.alloc(2 * branches.len(), 8);
                    for (k, to) in branches.iter().enumerate() {
                        w16(&mut w.b, f + 2 * k, *to);
                    }
                    w.ptr(e + 0x10, f);
                }
                Ev::Join(next) => {
                    w.b[e + 8] = 3;
                    w16(&mut w.b, e + 0xa, *next);
                }
                Ev::Subflow(next, flowchart, entry) => {
                    w.b[e + 8] = 4;
                    w16(&mut w.b, e + 0xa, *next);
                    strings.extend([(e + 0x18, *flowchart), (e + 0x20, *entry)]);
                }
            }
        }
        // (each container as the evfl library writes one: its header and item pointers, its DIC, then its items, a
        // text's after its pointer)
        for (i, ps) in PARAMS {
            let c = w.alloc(16 + 8 * ps.len(), 8);
            w.b[c] = 1;
            w16(&mut w.b, c + 2, u16_of(ps.len()));
            let mut tree = Tree::new();
            for (k, _) in ps {
                assert!(tree.insert(k.as_bytes()));
            }
            let dic = w.alloc(8 + 16 * tree.v.len(), 8);
            w.b[dic..dic + 4].copy_from_slice(b"DIC ");
            w32(&mut w.b, dic + 4, u32_of(ps.len()));
            for (k, d) in tree.v.iter().enumerate() {
                let x = dic + 8 + 16 * k;
                w32(&mut w.b, x, d.bit.cast_unsigned());
                w16(&mut w.b, x + 4, u16_of(d.child[0]));
                w16(&mut w.b, x + 6, u16_of(d.child[1]));
                strings.push((x + 8, std::str::from_utf8(d.s).unwrap()));
            }
            w.ptr(c + 8, dic);
            for (k, (_, v)) in ps.iter().enumerate() {
                let item = w.alloc(16 + 8, 8);
                w16(&mut w.b, item + 2, 1);
                w.ptr(c + 16 + 8 * k, item);
                let (t, text) = match v {
                    Fp::I(n) => {
                        w32(&mut w.b, item + 16, n.cast_unsigned());
                        (2, None)
                    }
                    Fp::B(b) => {
                        w32(&mut w.b, item + 16, if *b { 0x8000_0001 } else { 0 });
                        (3, None)
                    }
                    Fp::F(f) => {
                        w32(&mut w.b, item + 16, f.to_bits());
                        (4, None)
                    }
                    Fp::S(t) => (5, Some(*t)),
                    Fp::Arg(t) => (0, Some(*t)),
                };
                w.b[item] = t;
                if let Some(t) = text {
                    let at = w.string(t);
                    w.ptr(item + 16, at);
                }
            }
            w.ptr(events + i * ES + 0x10, c);
        }
        let pool = w.alloc(0, 8);
        w32(&mut w.b, fc + 4, u32_of(pool - fc));
        for (slot, text) in strings {
            let at = w.string(text);
            w.ptr(slot, at);
        }
        let data_end = w.b.len();
        let relt = w.alloc(16 + 24, 8);
        w.b[relt..relt + 4].copy_from_slice(b"RELT");
        w32(&mut w.b, relt + 4, u32_of(relt));
        w32(&mut w.b, relt + 8, 1);
        let ptrs: Vec<usize> = w.ptrs.iter().copied().collect();
        let mut left: BTreeSet<usize> = w.ptrs.clone();
        let mut n = 0;
        for p in ptrs {
            if !left.contains(&p) {
                continue;
            }
            let mut bits = 0u32;
            for i in 0..32 {
                if left.remove(&(p + 8 * i)) {
                    bits |= 1 << i;
                }
            }
            let x = w.alloc(8, 8);
            w32(&mut w.b, x, u32_of(p));
            w32(&mut w.b, x + 4, bits);
            n += 1;
        }
        w32(&mut w.b, relt + 16 + 12, u32_of(data_end));
        w32(&mut w.b, relt + 16 + 20, n);
        w32(&mut w.b, 0x18, u32_of(relt));
        let len = u32_of(w.b.len());
        w32(&mut w.b, 0x1c, len);
        w.b
    }

    // ---- the reader
    fn relt(b: &[u8]) -> (usize, BTreeSet<usize>) {
        let at = r32(b, 0x18) as usize;
        assert_eq!(&b[at..at + 4], b"RELT", "the relocation table is where the header says");
        let ns = r32(b, at + 8) as usize;
        let ents = at + 16 + 24 * ns;
        let mut out = BTreeSet::new();
        for k in 0..ns {
            let s = at + 16 + 24 * k;
            let (base, first, count) = (r32(b, s + 8) as usize, r32(b, s + 16) as usize, r32(b, s + 20) as usize);
            for e in 0..count {
                let (off, bits) = (r32(b, ents + 8 * (first + e)) as usize, r32(b, ents + 8 * (first + e) + 4));
                out.extend((0..32).filter(|i| bits >> i & 1 == 1).map(|i| base + off + 8 * i));
            }
        }
        (at, out)
    }
    fn pstr(b: &[u8], at: usize) -> String {
        let n = usize::from(r16(b, at));
        assert_eq!(b[at + 2 + n], 0, "a text ends with a NUL");
        String::from_utf8(b[at + 2..at + 2 + n].to_vec()).unwrap()
    }
    fn dic_bit(key: &str, b: i32) -> bool {
        let k = key.as_bytes();
        let Ok(b) = usize::try_from(b) else { return false };
        b >> 3 < k.len() && (k[k.len() - 1 - (b >> 3)] >> (b & 7)) & 1 == 1
    }
    /// Nintendo's lookup: from the root, down the tree by the key's bits while the bit index grows.
    fn dic_find(b: &[u8], dic: usize, key: &str) -> Option<usize> {
        let entry = |i: usize| {
            let e = dic + 8 + 16 * i;
            (
                r32(b, e).cast_signed(),
                usize::from(r16(b, e + 4)),
                usize::from(r16(b, e + 6)),
                pstr(b, r64(b, e + 8) as usize),
            )
        };
        let mut prev = entry(0).0;
        let mut idx = entry(0).1;
        let mut node = entry(idx);
        while prev < node.0 {
            prev = node.0;
            idx = if dic_bit(key, node.0) { node.2 } else { node.1 };
            node = entry(idx);
        }
        (node.3 == key).then_some(idx)
    }
    #[derive(Debug, Clone, PartialEq)]
    enum P {
        I(i32),
        B(bool),
        F(f32),
        S(String),
        Arg(String),
        A(String, String),
    }
    fn params(b: &[u8], at: usize) -> BTreeMap<String, P> {
        assert_eq!(b[at], 1, "params are a container");
        let n = usize::from(r16(b, at + 2));
        let dic = r64(b, at + 8) as usize;
        let names: Vec<String> = (1..=n).map(|i| pstr(b, r64(b, dic + 8 + 16 * i + 8) as usize)).collect();
        let mut out = BTreeMap::new();
        for name in names {
            let i = dic_find(b, dic, &name).unwrap_or_else(|| panic!("the param {name} is found by its name"));
            assert!(i >= 1);
            let item = r64(b, at + 16 + 8 * (i - 1)) as usize;
            let v = match b[item] {
                2 => P::I(r32(b, item + 16).cast_signed()),
                3 => P::B(r32(b, item + 16) != 0),
                4 => P::F(f32::from_bits(r32(b, item + 16))),
                0 => P::Arg(pstr(b, r64(b, item + 16) as usize)),
                12 => P::A(pstr(b, r64(b, item + 16) as usize), pstr(b, r64(b, item + 24) as usize)),
                _ => P::S(pstr(b, r64(b, item + 16) as usize)),
            };
            out.insert(name, v);
        }
        out
    }
    #[derive(Debug)]
    struct E {
        name: String,
        kind: u8,
        actor: u16,
        verb: u16,
        next: u16,
        params: Option<BTreeMap<String, P>>,
        cases: BTreeMap<u32, u16>,
        forks: Vec<u16>,
        join: u16,
        /// A subflow's flowchart and entry point.
        call: (String, String),
    }
    fn events(b: &[u8]) -> (Vec<E>, u16) {
        let fc = r64(b, r64(b, 0x28) as usize) as usize;
        let n = usize::from(r16(b, fc + 0x16));
        let base = r64(b, fc + 0x30) as usize;
        let entries = r64(b, fc + 0x40) as usize;
        let mut out = Vec::new();
        for i in 0..n {
            let e = base + i * ES;
            let kind = b[e + 8];
            let (a, x, y) = (r16(b, e + 0xa), r16(b, e + 0xc), r16(b, e + 0xe));
            let p = r64(b, e + 0x10) as usize;
            let mut ev = E {
                name: pstr(b, r64(b, e) as usize),
                kind,
                actor: x,
                verb: y,
                next: NONE,
                params: None,
                cases: BTreeMap::new(),
                forks: Vec::new(),
                join: NONE,
                call: (String::new(), String::new()),
            };
            match kind {
                0 => {
                    ev.next = a;
                    ev.params = (p != 0).then(|| params(b, p));
                }
                1 => {
                    ev.params = (p != 0).then(|| params(b, p));
                    let c = r64(b, e + 0x18) as usize;
                    ev.cases = (0..usize::from(a)).map(|k| (r32(b, c + 8 * k), r16(b, c + 8 * k + 4))).collect();
                }
                2 => {
                    ev.forks = (0..usize::from(a)).map(|k| r16(b, p + 2 * k)).collect();
                    ev.join = x;
                }
                4 => {
                    ev.next = a;
                    ev.params = (p != 0).then(|| params(b, p));
                    ev.call = (pstr(b, r64(b, e + 0x18) as usize), pstr(b, r64(b, e + 0x20) as usize));
                }
                _ => ev.next = a,
            }
            out.push(ev);
        }
        (out, r16(b, entries + 0x1c))
    }

    /// Each actor of a flow: its name and its queries' names.
    fn queries_of(b: &[u8]) -> Vec<(String, Vec<String>)> {
        let fc = r64(b, r64(b, 0x28) as usize) as usize;
        let (n, at) = (usize::from(r16(b, fc + 0x10)), r64(b, fc + 0x28) as usize);
        (0..n)
            .map(|i| {
                let a = at + i * 0x38;
                let (list, k) = (r64(b, a + 0x20) as usize, usize::from(r16(b, a + 0x32)));
                (pstr(b, r64(b, a) as usize), (0..k).map(|j| pstr(b, r64(b, list + j * 8) as usize)).collect())
            })
            .collect()
    }

    /// Each actor of a flow: its name and its actions' names.
    fn actors_of(b: &[u8]) -> Vec<(String, Vec<String>)> {
        let fc = r64(b, r64(b, 0x28) as usize) as usize;
        let (n, at) = (usize::from(r16(b, fc + 0x10)), r64(b, fc + 0x28) as usize);
        (0..n)
            .map(|i| {
                let a = at + i * 0x38;
                let (list, k) = (r64(b, a + 0x18) as usize, usize::from(r16(b, a + 0x30)));
                (pstr(b, r64(b, a) as usize), (0..k).map(|j| pstr(b, r64(b, list + j * 8) as usize)).collect())
            })
            .collect()
    }

    // ---- the patches
    const TARGET: &str = "Event/EventFlow/MadeUp.bfevfl.zs";
    fn patch(flow: &str) -> Patch {
        Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{flow}]}}"#).as_bytes()).expect("a flow patch")
    }

    #[test]
    fn an_op_naming_an_id_of_a_later_op_is_named_and_the_order_that_works_applies() {
        let later = r#"
            {"op": "action", "id": "First", "actor": "EventSystemActor", "action": "EventWait", "next": "Second"},
            {"op": "action", "id": "Second", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
            {"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "First"}"#;
        let p = patch(later);
        let found = later_ids(&p.ops);
        assert_eq!(found.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0], "op 1 alone: {found:?}");
        assert!(found[0].1.contains("its \"next\" is \"Second\", the id of op 2, after it"), "{found:?}");
        assert!(found[0].1.contains("put op 2 before op 1"), "{found:?}");
        assert!(found[0].1.contains("if it has one, this op goes to the flow's event"), "{found:?}");
        // (as the game applies it: op 1 left out, as `later_ids` says; op 3's First then names no event either)
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        assert_eq!(
            why,
            [(0, "the flow has no event \"Second\" (next)"), (2, "the flow has no event \"First\" (then)")]
        );
        // (the same ops in the order that works: none named, all applied)
        let p = patch(
            r#"
            {"op": "action", "id": "Second", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
            {"op": "action", "id": "First", "actor": "EventSystemActor", "action": "EventWait", "next": "Second"},
            {"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "First"}"#,
        );
        assert!(later_ids(&p.ops).is_empty());
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert_eq!(out.applied, 3);
        // (a params op's event is the flow's: never an id, so never named)
        let p = patch(
            r#"{"op": "params", "event": "Later", "set": {"Frames": 2}},
               {"op": "action", "id": "Later", "actor": "EventSystemActor", "action": "EventWait"}"#,
        );
        assert!(later_ids(&p.ops).is_empty());
        // (a name that is one of the flow's events and a later op's id: named, as the patch alone can't tell, but it
        // applies, the op going to the flow's event)
        let p = patch(
            r#"{"op": "action", "id": "Wait", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
               {"op": "action", "id": "End1", "actor": "EventSystemActor", "action": "EventWait"}"#,
        );
        assert_eq!(later_ids(&p.ops).iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0]);
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert_eq!(out.applied, 2);
        // (#3939 review 8593: a switch's case, a subflow's next and an entry's `to` are named too; an entry's id is
        // no event, so naming it is never "later")
        let p = patch(
            r#"{"op": "entry", "id": "Go", "entry": "Talk", "to": "Ask"},
               {"op": "switch", "id": "Ask", "actor": "GameSystemActor", "query": "EventQueryTalkChoice2",
                "cases": ["End0", "Get"]},
               {"op": "subflow", "id": "Get", "flowchart": "F", "entry": "E", "next": "Done"},
               {"op": "action", "id": "Done", "actor": "EventSystemActor", "action": "EventWait", "next": "Go"}"#,
        );
        let found = later_ids(&p.ops);
        assert_eq!(found.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 1, 2], "{found:?}");
        assert!(found[0].1.starts_with("its \"to\" is \"Ask\", the id of op 2"), "{found:?}");
        assert!(found[1].1.starts_with("one of its \"cases\" is \"Get\", the id of op 3"), "{found:?}");
        assert!(found[2].1.starts_with("its \"next\" is \"Done\", the id of op 4"), "{found:?}");
    }
    const PATCH_A: &str = r#"
        {"op": "action", "id": "Extra", "actor": "EventSystemActor", "action": "EventWait",
         "params": {"Frames": 30, "IsWaitEnd": true, "Rate": 1.5, "Note": "hi"}, "next": "End1"},
        {"op": "branch", "id": "CheckStart", "before": "Start", "flag": "Test.Flag", "then": "Extra"},
        {"op": "branch", "id": "CheckStart2", "before": "Start", "flag": "Test.Other", "then": "End0"},
        {"op": "branch", "id": "CheckA", "before": "A", "flag": "Test.Flag", "then": "B"},
        {"op": "branch", "id": "CheckJoin", "before": "Join", "flag": "Test.Flag", "then": "End1"},
        {"op": "branch", "id": "CheckEnd0", "before": "End0", "flag": "Test.Flag", "then": "Extra"},
        {"op": "action", "id": "NewActor", "actor": "Made_Horse", "action": "EventMadeRegister",
         "params": {"IsWaitEnd": true}, "next": "End1"},
        {"op": "action", "id": "NewVerb", "actor": "EventSystemActor", "action": "EventMadeVerb"},
        {"op": "branch", "id": "Bad3", "before": "Nope", "flag": "Test.Flag", "then": "End1"},
        {"op": "action", "id": "Extra", "actor": "EventSystemActor", "action": "EventWait"}"#;
    const PATCH_B: &str = r#"
        {"op": "action", "id": "Extra", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
         "params": {"GameDataName": "B.Flag", "Index": -1, "Value": true}},
        {"op": "branch", "id": "Check", "before": "Start", "flag": "B.Flag", "then": "Extra"}"#;

    fn names(layer: i32) -> String {
        ["", "modA", "modB", "local/sing"][usize::try_from(layer).unwrap()].to_owned()
    }

    #[test]
    fn actions_and_checks_two_mods_in_order_their_params_by_name_and_the_files_pointers() {
        let flow = made_up_flow();
        let (a, b) = (patch(PATCH_A), patch(PATCH_B));
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        let out = apply(&flow, &uses, &names);
        assert_eq!(out.applied, 8 + 2, "the eight ops of the first that apply, both of the second");
        let why: Vec<(usize, usize, &str)> = out.failures.iter().map(|f| (f.patch, f.op, f.why.as_str())).collect();
        assert_eq!(why.len(), 2, "{why:?}");
        for (k, (op, text)) in
            [(8, "no event \"Nope\""), (9, "the id \"Extra\" is this patch's already")].into_iter().enumerate()
        {
            assert!(why[k].0 == 0 && why[k].1 == op && why[k].2.contains(text), "op {op} left out: {text} ({why:?})");
        }
        assert!(conflicts(&uses).is_empty(), "flow patches are no conflict");
        let made = out.flow.expect("a flow written");

        let (ev, main) = events(&made);
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, e)| (e.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| &ev[usize::from(by[n])];
        assert_eq!(ev.len(), EVENTS.len() + 8 + 2);
        let x = e("modA.Extra");
        assert_eq!((x.kind, x.actor, x.verb, x.next), (0, 0, 0, by["End1"]), "the new action");
        let want: BTreeMap<String, P> = [
            ("Frames".to_owned(), P::I(30)),
            ("IsWaitEnd".to_owned(), P::B(true)),
            ("Rate".to_owned(), P::F(1.5)),
            ("Note".to_owned(), P::S("hi".to_owned())),
        ]
        .into();
        assert_eq!(x.params.as_ref(), Some(&want), "its params, each found by its name");
        let (c1, c2) = (e("modA.CheckStart"), e("modA.CheckStart2"));
        assert_eq!(main, by["modA.CheckStart"], "the entry point starts at the first check before Start");
        let check: BTreeMap<String, P> =
            [("GameDataName".to_owned(), P::S("Test.Flag".to_owned())), ("Index".to_owned(), P::I(-1))].into();
        assert_eq!((c1.kind, c1.actor, c1.verb), (1, 1, 0), "GameDataActor's EventQueryIsGameDataBool");
        assert_eq!(c1.params.as_ref(), Some(&check));
        // (EventQueryIsGameDataBool answers 0 for a flag that is set, 1 for one that is clear: a check's case 0 is "then")
        assert_eq!(c1.cases, [(0, by["modA.Extra"]), (1, by["modA.CheckStart2"])].into());
        assert_eq!(c2.cases[&1], by["modB.Check"], "the second mod's check is behind the first mod's");
        assert_eq!(e("modB.Check").cases, [(0, by["modB.Extra"]), (1, by["Start"])].into());
        assert_eq!(c2.cases[&0], by["modA.CheckEnd0"], "a check added before End0 later takes a new check's case too");
        assert_eq!(e("Choice").cases, [(0, by["modA.CheckEnd0"]), (1, by["End1"])].into(), "a switch's case");
        assert_eq!(e("Fork").forks, vec![by["modA.CheckA"], by["B"]], "a fork's branch to A goes to its check");
        assert_eq!(e("Fork").join, by["Join"], "a fork's join is never redirected");
        assert_eq!(e("Start").next, by["Fork"], "the game's own events keep their own next");
        let set: BTreeMap<String, P> = [
            ("GameDataName".to_owned(), P::S("B.Flag".to_owned())),
            ("Index".to_owned(), P::I(-1)),
            ("Value".to_owned(), P::B(true)),
        ]
        .into();
        assert_eq!((e("modB.Extra").params.as_ref(), e("modB.Extra").next), (Some(&set), NONE), "its own id first");
        // (an actor the flow lacked, and an action its own actor lacked: added to the flow)
        let actors = actors_of(&made);
        let n_old = actors_of(&flow).len();
        assert_eq!(actors.len(), n_old + 1, "one actor added");
        let horse = &actors[n_old];
        assert_eq!((horse.0.as_str(), horse.1.as_slice()), ("Made_Horse", &["EventMadeRegister".to_owned()][..]));
        let x = e("modA.NewActor");
        assert_eq!((x.kind, x.actor, x.verb, x.next), (0, u16_of(n_old), 0, by["End1"]), "its event names it");
        let system = actors.iter().position(|a| a.0 == "EventSystemActor").unwrap();
        let old_system = &actors_of(&flow)[system].1;
        assert_eq!(actors[system].1[..old_system.len()], old_system[..], "the game's actions kept, in their order");
        assert_eq!(actors[system].1.last().map(String::as_str), Some("EventMadeVerb"), "the new one after them");
        assert_eq!(e("modA.NewVerb").verb, u16_of(old_system.len()));
        let fc = r64(&made, r64(&made, 0x28) as usize) as usize;
        let total: usize = actors.iter().map(|a| a.1.len()).sum();
        assert_eq!(usize::from(r16(&made, fc + 0x12)), total, "the flowchart's count of actions");
        let horse_params = params(&made, r64(&made, r64(&made, fc + 0x28) as usize + n_old * 0x38 + 0x28) as usize);
        assert_eq!(horse_params.get("EventMemberCreateMethod"), Some(&P::I(0)), "bound as the game's own actors are");

        // the file: the made-up flow's bytes kept but where the ops write, its pointers kept and the new ones added
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert_eq!(r32(&made, 0x1c) as usize, made.len(), "the header's size is the file's");
        assert!(old_ptrs.is_subset(&new_ptrs), "every old pointer kept");
        assert!(new_ptrs.iter().all(|p| p + 8 <= new_at), "none outside the data");
        let fc = r64(&flow, r64(&flow, 0x28) as usize) as usize;
        let mut allowed: BTreeSet<usize> =
            (0x18..0x20).chain(fc + 0x10..fc + 0x18).chain(fc + 0x28..fc + 0x38).collect();
        let entries = r64(&flow, fc + 0x40) as usize;
        let evs = r64(&flow, fc + 0x30) as usize;
        let (cases, forks) = (r64(&flow, evs + 5 * ES + 0x18) as usize, r64(&flow, evs + ES + 0x10) as usize);
        allowed.extend([entries + 0x1c, entries + 0x1d, cases + 4, cases + 5, forks, forks + 1]);
        let changed: Vec<usize> = (0..old_at).filter(|&i| flow[i] != made[i] && !allowed.contains(&i)).collect();
        assert!(
            changed.is_empty(),
            "only the header, the counts, the actors' and events' pointers and the indices change: {changed:x?}"
        );
        let base = r64(&made, fc + 0x30) as usize;
        for (i, x) in ev.iter().enumerate() {
            let at = base + i * ES;
            assert!(new_ptrs.contains(&at), "the event {}'s name is relocated", x.name);
            if x.kind == 1 {
                assert!(new_ptrs.contains(&(at + 0x18)), "a switch's cases are relocated");
            }
            if x.params.is_some() {
                assert!(new_ptrs.contains(&(at + 0x10)), "the event {}'s params are relocated", x.name);
            }
        }
    }

    #[test]
    fn a_flag_by_a_mods_id_the_patching_mods_own_or_anothers() {
        let p = patch(
            r#"{"op": "branch", "id": "Own", "before": "A", "flag": ":Sung", "then": "B"},
               {"op": "branch", "id": "Other", "before": "End1", "flag": "other/mod:Seen", "then": "B"},
               {"op": "branch", "id": "Bad1", "before": "B", "flag": ":9Sung", "then": "End1"},
               {"op": "branch", "id": "Bad2", "before": "B", "flag": ":", "then": "End1"},
               {"op": "branch", "id": "Bad3", "before": "B", "flag": "a:b:c", "then": "End1"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 2, "{:?}", out.failures);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![2, 3, 4]);
        assert!(out.failures.iter().all(|f| f.why.contains("names no content flag")), "{:?}", out.failures);
        let (ev, _) = events(&out.flow.unwrap());
        let flag =
            |n: &str| match ev.iter().find(|e| e.name == n).and_then(|e| e.params.as_ref()).map(|p| &p["GameDataName"])
            {
                Some(P::S(s)) => s.clone(),
                other => panic!("{other:?}"),
            };
        assert_eq!(
            flag("local/sing.Own"),
            format!("{}.Sung", crate::plan::word("local/sing")),
            "the patching mod's own"
        );
        assert_eq!(flag("local/sing.Other"), format!("{}.Seen", crate::plan::word("other/mod")), "another mod's");
    }

    /// The event named `n` of a flow read back.
    fn event<'e>(ev: &'e [E], n: &str) -> &'e E {
        ev.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("the event {n}"))
    }
    fn ps(v: &[(&str, P)]) -> BTreeMap<String, P> {
        v.iter().map(|(k, p)| ((*k).to_owned(), p.clone())).collect()
    }
    /// The params container of the flow's event `i` (of the game's): its DIC and its items' places.
    fn container_of(b: &[u8], i: usize) -> (u64, Vec<u64>) {
        let fc = r64(b, r64(b, 0x28) as usize) as usize;
        let c = r64(b, r64(b, fc + 0x30) as usize + i * ES + 0x10) as usize;
        let n = usize::from(r16(b, c + 2));
        (r64(b, c + 8), (0..n).map(|k| r64(b, c + 16 + 8 * k)).collect())
    }

    #[test]
    fn params_of_an_action_a_switch_and_a_subflow_are_set_by_name_and_the_rest_kept() {
        let flow = made_up_flow();
        let p = patch(
            r#"{"op": "params", "event": "End0", "set": {"Frames": 45, "Note": "a longer text than before", "Rate": 2}},
               {"op": "params", "event": "Choice", "set": {"GameDataName": "Test.Other"}},
               {"op": "params", "event": "Call", "set": {"ActorName": "Item_New", "Count": 3}},
               {"op": "params", "event": "End0", "set": {"IsWaitEnd": true, "Frames": 60}}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!((out.applied, out.failures.len()), (4, 0), "{:?}", out.failures);
        let made = out.flow.expect("a flow written");
        let ((old, old_main), (ev, main)) = (events(&flow), events(&made));
        assert_eq!((ev.len(), main), (old.len(), old_main), "no event added, the entry point where it was");
        assert_eq!(
            event(&ev, "End0").params,
            Some(ps(&[
                ("Frames", P::I(60)),
                ("IsWaitEnd", P::B(true)),
                ("Rate", P::F(2.0)),
                ("Note", P::S("a longer text than before".to_owned()))
            ])),
            "an action's: a later op over an earlier one, a whole number for a float, each found by its name"
        );
        assert_eq!(
            event(&ev, "Choice").params,
            Some(ps(&[("GameDataName", P::S("Test.Other".to_owned())), ("Index", P::I(-1))])),
            "a switch's query's"
        );
        assert_eq!(
            event(&ev, "Call").params,
            Some(ps(&[
                ("ActorName", P::S("Item_New".to_owned())),
                ("Count", P::I(3)),
                ("Who", P::Arg("Giver".to_owned()))
            ])),
            "a subflow's, its argument kept"
        );
        for (a, b) in old.iter().zip(&ev) {
            assert_eq!(
                (&a.name, a.kind, a.actor, a.verb, a.next, &a.cases, &a.forks, a.join),
                (&b.name, b.kind, b.actor, b.verb, b.next, &b.cases, &b.forks, b.join),
                "the event {} is as it was but for its params",
                a.name
            );
            if !["End0", "Choice", "Call"].contains(&a.name.as_str()) {
                assert_eq!(a.params, b.params, "{}'s params are its own", a.name);
            }
        }
        // the file: the game's bytes kept but the header and the events' pointer, every old pointer kept; each new
        // container's DIC the old one, and the items not set the old ones
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        let fc = r64(&flow, r64(&flow, 0x28) as usize) as usize;
        let allowed: BTreeSet<usize> = (0x18..0x20).chain(fc + 0x30..fc + 0x38).collect();
        let changed: Vec<usize> = (0..old_at).filter(|&i| flow[i] != made[i] && !allowed.contains(&i)).collect();
        assert!(changed.is_empty(), "only the header and the events' pointer change: {changed:x?}");
        assert!(old_ptrs.is_subset(&new_ptrs) && new_ptrs.iter().all(|p| p + 8 <= new_at));
        let events_at = r64(&made, fc + 0x30) as usize;
        for (i, kept) in [(6, vec![]), (5, vec![1]), (8, vec![2])] {
            let ((dic0, items0), (dic1, items1)) = (container_of(&flow, i), container_of(&made, i));
            assert_eq!(dic1, dic0, "the event {i}'s names are the game's DIC");
            assert!(items1.iter().all(|&x| x != 0));
            for k in 0..items0.len() {
                assert_eq!(items1[k] == items0[k], kept.contains(&k), "the event {i}'s item {k}: kept or new");
            }
            assert!(new_ptrs.contains(&(events_at + i * ES + 0x10)), "its params pointer is relocated");
            let c = r64(&made, events_at + i * ES + 0x10) as usize;
            assert!(c >= old_at && new_ptrs.contains(&(c + 8)), "the container after the data, its DIC relocated");
            assert!((0..items1.len()).all(|k| new_ptrs.contains(&(c + 16 + 8 * k))), "its items relocated");
        }
    }

    #[test]
    fn a_params_op_is_refused_for_an_event_or_param_the_flow_lacks_or_a_value_of_another_type() {
        let p = patch(
            r#"{"op": "params", "event": "Nope", "set": {"Frames": 1}},
               {"op": "params", "event": "Fork", "set": {"Frames": 1}},
               {"op": "params", "event": "Start", "set": {"Frames": 1}},
               {"op": "params", "event": "End0", "set": {"Frame": 1}},
               {"op": "params", "event": "End0", "set": {"Frames": 1.5}},
               {"op": "params", "event": "End0", "set": {"IsWaitEnd": 1}},
               {"op": "params", "event": "Choice", "set": {"GameDataName": true}},
               {"op": "params", "event": "Call", "set": {"Who": "Other"}},
               {"op": "params", "event": "End0", "set": {"Note": "half", "Frames": true}},
               {"op": "action", "id": "New", "actor": "EventSystemActor", "action": "EventWait", "params": {"Frames": 1}},
               {"op": "params", "event": "New", "set": {"Frames": 2}},
               {"op": "params", "event": "End0", "set": {"Rate": 3}}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        let want = [
            (0, "the flow has no event \"Nope\" (event)"),
            (1, "the event \"Fork\" is a fork or a join: it has no params"),
            (2, "the event \"Start\" has no params (\"Frames\" is set)"),
            (3, "the event \"End0\" has no param \"Frame\" (its params: Frames, IsWaitEnd, Rate, Note)"),
            (
                4,
                "the event \"End0\"'s param \"Frames\" is an int (32 bits), a whole number: not one written with a fraction or \
                 an exponent",
            ),
            (5, "the event \"End0\"'s param \"IsWaitEnd\" is a bool (true or false), not a whole number"),
            (6, "the event \"Choice\"'s param \"GameDataName\" is text, not a bool"),
            (
                7,
                "the event \"Call\"'s param \"Who\" is an argument (the value its flow is called with): only a bool, an \
                 int, a float or text is set",
            ),
            (8, "the event \"End0\"'s param \"Frames\" is an int (a whole number), not a bool"),
            (10, "\"New\" is an event of this patch: an action op gives its params itself"),
        ];
        assert_eq!(why, want);
        assert_eq!(out.applied, 2, "the action, and the float set by a whole number");
        let (ev, _) = events(&out.flow.unwrap());
        assert_eq!(
            event(&ev, "End0").params,
            Some(ps(&[
                ("Frames", P::I(30)),
                ("IsWaitEnd", P::B(false)),
                ("Rate", P::F(3.0)),
                ("Note", P::S("old".to_owned()))
            ])),
            "an op refused sets none of its params"
        );
        assert_eq!(event(&ev, "Call").params.as_ref().map(|p| &p["Who"]), Some(&P::Arg("Giver".to_owned())));
    }

    #[test]
    fn two_mods_params_in_order_the_later_over_the_earlier_one_param_set_twice_a_conflict() {
        let a = patch(
            r#"{"op": "action", "id": "Extra", "actor": "EventSystemActor", "action": "EventWait",
                "params": {"Frames": 1}, "next": "End1"},
               {"op": "params", "event": "End0", "set": {"Frames": 40, "Note": "same", "Rate": 2}},
               {"op": "params", "event": "Call", "set": {"Count": 2}}"#,
        );
        let b = patch(
            r#"{"op": "params", "event": "End0", "set": {"Frames": 50, "Note": "same", "Rate": 2.0}},
               {"op": "params", "event": "modA.Extra", "set": {"Frames": 7}},
               {"op": "branch", "id": "Check", "before": "End0", "flag": "B.Flag", "then": "End1"},
               {"op": "params", "event": "Call", "set": {"ActorName": "Item_B"}}"#,
        );
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        let out = apply(&made_up_flow(), &uses, &names);
        assert_eq!((out.applied, out.failures.len()), (3 + 4, 0), "{:?}", out.failures);
        assert_eq!(
            conflicts(&uses),
            [crate::patch::Conflict { path: "End0/Frames".to_owned(), loser: 0, winner: 1 }],
            "the same value twice is no conflict (2 and 2.0 for a float), nor two params of one event"
        );
        let made = out.flow.unwrap();
        let (ev, _) = events(&made);
        let end0 = event(&ev, "End0").params.clone().unwrap();
        assert_eq!((&end0["Frames"], &end0["Note"]), (&P::I(50), &P::S("same".to_owned())), "the later mod's");
        assert_eq!(
            event(&ev, "modA.Extra").params,
            Some(ps(&[("Frames", P::I(7))])),
            "another mod's event, by its name"
        );
        assert_eq!(
            event(&ev, "Call").params,
            Some(ps(&[
                ("ActorName", P::S("Item_B".to_owned())),
                ("Count", P::I(2)),
                ("Who", P::Arg("Giver".to_owned()))
            ])),
            "each mod's params of one event both kept"
        );
        assert_eq!(event(&ev, "modB.Check").cases[&1], event_index(&ev, "End0"), "a check before an event set");
        // (the written flow read again as the game's: a third patch on it sets and reads what the two left)
        let c = patch(r#"{"op": "params", "event": "End0", "set": {"Rate": 0.25}}"#);
        let again = apply(&made, &[PatchUse { patch: &c, layer: 3 }], &names);
        assert_eq!(again.applied, 1, "{:?}", again.failures);
        let (ev, _) = events(&again.flow.unwrap());
        let end0 = event(&ev, "End0").params.clone().unwrap();
        assert_eq!((&end0["Frames"], &end0["Rate"]), (&P::I(50), &P::F(0.25)));
    }
    fn event_index(ev: &[E], n: &str) -> u16 {
        u16_of(ev.iter().position(|e| e.name == n).unwrap())
    }

    // (each thread's bytes allocated now and at most, so a test can say what one call of its own allocated)
    struct Counting;
    thread_local! {
        static NOW: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    // SAFETY: the system's allocator, with a count beside it (the tests' own: the crate has no unsafe code of its own).
    #[allow(unsafe_code)]
    unsafe impl std::alloc::GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
            let _ = NOW.try_with(|n| {
                n.set(n.get() + l.size());
                let _ = PEAK.try_with(|p| p.set(p.get().max(n.get())));
            });
            // SAFETY: as the caller's.
            unsafe { std::alloc::System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
            let _ = NOW.try_with(|n| n.set(n.get().saturating_sub(l.size())));
            // SAFETY: as the caller's.
            unsafe { std::alloc::System.dealloc(p, l) }
        }
    }
    #[global_allocator]
    static COUNTING: Counting = Counting;
    /// The most `f` had allocated at once on this thread, past what was allocated when it began.
    fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let start = NOW.with(std::cell::Cell::get);
        PEAK.with(|p| p.set(start));
        let out = f();
        (out, PEAK.with(std::cell::Cell::get) - start)
    }

    #[test]
    fn a_params_container_whose_names_share_one_long_text_is_read_in_little_memory() {
        // (End0's params made a container of 2000 params, every one named by the same 65535-byte text, its name
        // dictionary's entries all pointing at it: each name copied would be 131 MB, the list of them for the log
        // again)
        let flow = made_up_flow();
        let relt = r32(&flow, HDR_RELT) as usize;
        let mut b = flow[..relt].to_vec();
        let n = 2000;
        let at = |b: &mut Vec<u8>, len: usize| {
            while !b.len().is_multiple_of(8) {
                b.push(0);
            }
            let at = b.len();
            b.resize(at + len, 0);
            at
        };
        let text = at(&mut b, 2 + 65535 + 1);
        w16(&mut b, text, 65535);
        b[text + 2..text + 2 + 65535].fill(b'x');
        let item = at(&mut b, 24);
        b[item] = CT_INT;
        w16(&mut b, item + 2, 1);
        let dic = at(&mut b, 8 + (n + 1) * 16);
        b[dic..dic + 4].copy_from_slice(b"DIC ");
        w32(&mut b, dic + 4, u32_of(n));
        for k in 0..=n {
            w64(&mut b, dic + 8 + k * 16 + 8, text as u64);
        }
        let c = at(&mut b, 16 + n * 8);
        b[c] = CT_CONTAINER;
        w16(&mut b, c + 2, u16_of(n));
        w64(&mut b, c + 8, dic as u64);
        for k in 0..n {
            w64(&mut b, c + 16 + k * 8, item as u64);
        }
        let fc = r64(&b, r64(&b, 0x28) as usize) as usize;
        let end0 = r64(&b, fc + 0x30) as usize + 6 * ES;
        w64(&mut b, end0 + EV_PARAMS, c as u64);
        let _ = at(&mut b, 0);
        let new_relt = b.len();
        b.extend_from_slice(&flow[relt..]);
        w32(&mut b, new_relt + 4, u32_of(new_relt));
        w32(&mut b, HDR_RELT, u32_of(new_relt));
        let size = u32_of(b.len());
        w32(&mut b, HDR_SIZE, size);
        let p = patch(r#"{"op": "params", "event": "End0", "set": {"Nope": 1}}"#);
        let (out, peak) = peak_of(|| apply(&b, &[PatchUse { patch: &p, layer: 1 }], &names));
        let why = &out.failures[0].why;
        assert!(why.starts_with("the event \"End0\" has no param \"Nope\" (its params: xxxx"), "{why}");
        assert!(why.len() < 400, "the list cut: {why}");
        assert!(peak < 16 << 20, "{peak} bytes allocated at once (the flow is {} bytes)", b.len());
    }

    #[test]
    fn a_params_op_names_a_flow_event_by_its_name_even_when_an_id_of_the_patch_is_the_same() {
        // (an action of this patch with the id End0 is "local/sing.End0" in the flow: the params op means the flow's End0)
        let p = patch(
            r#"{"op": "action", "id": "End0", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
               {"op": "params", "event": "End0", "set": {"Frames": 5}},
               {"op": "params", "event": "local/sing.End0", "set": {"Frames": 6}}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(
            out.failures.iter().map(|f| (f.op, f.why.as_str())).collect::<Vec<_>>(),
            [(2, "\"local/sing.End0\" is an event of this patch: an action op gives its params itself")]
        );
        let (ev, _) = events(&out.flow.unwrap());
        assert_eq!(event(&ev, "End0").params.as_ref().map(|p| &p["Frames"]), Some(&P::I(5)));
    }

    #[test]
    fn a_mods_last_value_of_a_param_over_its_patch_files_is_the_one_its_conflicts_compare() {
        // (modA's first file sets Rate 1, its second 2; modB sets 2: no conflict. Then modB 3: modA's second file loses)
        let (a1, a2) = (
            patch(r#"{"op": "params", "event": "End0", "set": {"Rate": 1}}"#),
            patch(r#"{"op": "params", "event": "End0", "set": {"Rate": 2}}"#),
        );
        let (b2, b3) = (
            patch(r#"{"op": "params", "event": "End0", "set": {"Rate": 2.0}}"#),
            patch(r#"{"op": "params", "event": "End0", "set": {"Rate": 3}}"#),
        );
        let uses =
            |b| [PatchUse { patch: &a1, layer: 1 }, PatchUse { patch: &a2, layer: 1 }, PatchUse { patch: b, layer: 2 }];
        assert_eq!(conflicts(&uses(&b2)), [], "both mods leave 2");
        assert_eq!(
            conflicts(&uses(&b3)),
            [crate::patch::Conflict { path: "End0/Rate".to_owned(), loser: 1, winner: 2 }],
            "modA's last file against modB"
        );
    }

    #[test]
    fn flow_conflicts_are_compared_within_the_bound_of_the_other_patches() {
        // (two mods' 640 params each, every one different: 640 compared at most 100 times)
        let set = |v: i32| -> String {
            (0..20)
                .map(|e| {
                    let ps: Vec<String> = (0..32).map(|k| format!(r#""P{k}": {v}"#)).collect();
                    format!(r#"{{"op": "params", "event": "Event{e}", "set": {{{}}}}}"#, ps.join(", "))
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        let (a, b) = (patch(&set(1)), patch(&set(2)));
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        assert_eq!(conflicts(&uses).len(), 640);
        assert!(crate::patch::conflicts_up_to(&uses, 100).len() <= 100, "the bound counts flow params too");
    }

    #[test]
    fn many_mods_flow_patches_without_params_ops_are_passed_over_in_linear_work() {
        // (40000 mods' flow patches, each its own layer, none setting a param: nothing to compare, so no pair of them
        // is visited; each pair visited would be 800 million steps the bound never counts)
        let a = patch(PATCH_A);
        let uses: Vec<PatchUse<'_>> = (0..40_000).map(|l| PatchUse { patch: &a, layer: l }).collect();
        let start = std::time::Instant::now();
        assert!(conflicts(&uses).is_empty());
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn a_params_op_cannot_change_the_flag_of_a_check_an_earlier_patch_added() {
        // (modA's two checks of one flag are no loop: C2's set case goes to C1, which reads the same flag. The guard
        // counted on that flag: another one on C1 would let C1's clear case go back to C2, and C2's set case to C1,
        // with nothing between, forever. A flow's own switch is followed by both cases already: its flag may change)
        let a = patch(
            r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"},
               {"op": "branch", "id": "C2", "before": "End0", "flag": "Test.F", "then": "C1"}"#,
        );
        let b = patch(
            r#"{"op": "params", "event": "modA.C1", "set": {"GameDataName": "Test.G"}},
               {"op": "params", "event": "modA.C2", "set": {"Index": 3}},
               {"op": "params", "event": "Choice", "set": {"GameDataName": "Test.G"}}"#,
        );
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        let out = apply(&made_up_flow(), &uses, &names);
        let why: Vec<(usize, usize, &str)> = out.failures.iter().map(|f| (f.patch, f.op, f.why.as_str())).collect();
        let refused = |e: &str| {
            format!(
                "\"{e}\" is a check an earlier patch added: its flag (GameDataName, Index) is its branch op's, which \
                 the loop guard counted on"
            )
        };
        assert_eq!(why, [(1, 0, refused("modA.C1").as_str()), (1, 1, refused("modA.C2").as_str())]);
        assert_eq!(out.applied, 2 + 1, "the flow's own switch's flag set");
        let (ev, _) = events(&out.flow.unwrap());
        assert_eq!(event(&ev, "Choice").params.as_ref().map(|p| &p["GameDataName"]), Some(&P::S("Test.G".to_owned())));
        assert_eq!(event(&ev, "modA.C1").params.as_ref().map(|p| &p["GameDataName"]), Some(&P::S("Test.F".to_owned())));
    }

    #[test]
    fn a_params_op_number_its_param_cannot_hold_is_refused_not_rounded() {
        // (the parser takes any number for a params op that a value keeps as written (patch/parse.rs: a whole one past
        // 64 bits it refuses): the param's type decides, as the op is applied)
        let p = Patch::parse(
            format!(
                r#"{{"target": "{TARGET}", "flow": [
                   {{"op": "params", "event": "End0", "set": {{"Rate": 1e40}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": -1e40}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 1e-60}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 16777217}}}},
                   {{"op": "params", "event": "End0", "set": {{"Frames": 4294967296}}}},
                   {{"op": "params", "event": "End0", "set": {{"Frames": 3.0}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 4294967296}}}},
                   {{"op": "params", "event": "End0", "set": {{"Frames": -2147483648}}}}]}}"#
            )
            .as_bytes(),
        )
        .expect("any number is read: a whole one past 32 bits too");
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        let float = "the event \"End0\"'s param \"Rate\" is a float (32 bits)";
        let int = "the event \"End0\"'s param \"Frames\" is an int (32 bits)";
        let want = [
            (0, format!("{float}: this number is past its range")),
            (1, format!("{float}: this number is past its range")),
            (2, format!("{float}: this number is too small for it (it would be 0)")),
            (3, format!("{float}: this whole number is past 16777216, and a float does not hold it exactly")),
            (4, format!("{int}: this whole number is past its range (-2147483648 to 2147483647)")),
            (5, format!("{int}, a whole number: not one written with a fraction or an exponent")),
        ];
        assert_eq!(why, want.iter().map(|(i, w)| (*i, w.as_str())).collect::<Vec<_>>());
        assert_eq!(out.applied, 2);
        let (ev, _) = events(&out.flow.unwrap());
        let end0 = event(&ev, "End0").params.clone().unwrap();
        assert_eq!((&end0["Rate"], &end0["Frames"]), (&P::F(4_294_967_296.0), &P::I(i32::MIN)), "2^32 a float holds");
    }

    #[test]
    fn a_params_op_whole_number_written_with_a_fraction_or_an_exponent_is_refused_where_a_float_rounds_it() {
        // (16777217 a float does not hold, however it is written; 16777216.0 it holds, and 0.1 is a fraction: the
        // nearest float)
        let p = Patch::parse(
            format!(
                r#"{{"target": "{TARGET}", "flow": [
                   {{"op": "params", "event": "End0", "set": {{"Rate": 16777217.0}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 1.6777217e7}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 167772170e-1}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 16777216.0}}}},
                   {{"op": "params", "event": "End0", "set": {{"Rate": 0.1}}}}]}}"#
            )
            .as_bytes(),
        )
        .expect("read");
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        let w = "the event \"End0\"'s param \"Rate\" is a float (32 bits): this whole number is past 16777216, and a \
                 float does not hold it exactly";
        assert_eq!(why, [(0, w), (1, w), (2, w)]);
        assert_eq!(out.applied, 2);
        let (ev, _) = events(&out.flow.unwrap());
        assert_eq!(event(&ev, "End0").params.clone().unwrap()["Rate"], P::F(0.1));
    }

    #[test]
    fn two_mods_different_whole_numbers_are_a_conflict_even_where_a_float_would_round_them_alike() {
        let a = patch(r#"{"op": "params", "event": "End0", "set": {"Frames": 16777216, "Rate": 2}}"#);
        let b = patch(r#"{"op": "params", "event": "End0", "set": {"Frames": 16777217, "Rate": 2.0}}"#);
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        assert_eq!(
            conflicts(&uses),
            [crate::patch::Conflict { path: "End0/Frames".to_owned(), loser: 0, winner: 1 }],
            "two whole numbers compared as they are; 2 and 2.0 alike"
        );
    }

    #[test]
    fn a_params_op_on_a_param_of_another_kind_or_too_long_text_or_no_container_is_refused() {
        // (the made-up flow's Call has an argument as its third param, Who: here made each other kind in turn)
        let who = container_of(&made_up_flow(), 8).1[2] as usize;
        for (kind, said) in
            [(6u8, "wide text"), (7, "an array"), (11, "an array"), (12, "an actor"), (1, "a container")]
        {
            let mut flow = made_up_flow();
            flow[who] = kind;
            let p = patch(r#"{"op": "params", "event": "Call", "set": {"Who": "Other"}}"#);
            let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
            assert_eq!(
                out.failures.iter().map(|f| f.why.as_str()).collect::<Vec<_>>(),
                [format!("the event \"Call\"'s param \"Who\" is {said}: only a bool, an int, a float or text is set")
                    .as_str()],
                "kind {kind}"
            );
        }
        let long = "x".repeat(TEXT_MAX + 1);
        let p = patch(&format!(
            r#"{{"op": "params", "event": "End0", "set": {{"Note": "{long}"}}}},
               {{"op": "params", "event": "Call", "set": {{"ActorName": "{}"}}}}"#,
            &long[1..]
        ));
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(
            out.failures.iter().map(|f| (f.op, f.why.as_str())).collect::<Vec<_>>(),
            [(
                0,
                format!("the param \"Note\" is over {TEXT_MAX} bytes, the longest text an event flow holds").as_str()
            )]
        );
        let (ev, _) = events(&out.flow.unwrap());
        assert_eq!(event(&ev, "Call").params.as_ref().map(|p| &p["ActorName"]), Some(&P::S(long[1..].to_owned())));
        // (End0's params' name dictionary damaged: not a container the op can read)
        let mut flow = made_up_flow();
        let dic = container_of(&flow, 6).0 as usize;
        flow[dic] = b'X';
        let p = patch(r#"{"op": "params", "event": "End0", "set": {"Frames": 1}}"#);
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(
            out.failures.iter().map(|f| f.why.as_str()).collect::<Vec<_>>(),
            ["the event \"End0\"'s params are not a container inside the flow"]
        );
    }

    #[test]
    fn an_added_actor_is_bound_only_when_it_is_there_if_its_op_says_so() {
        // (the method the game reads as it loads the flow: 0 makes an actor that is not in the scene, 3 leaves it out)
        let method = |b: &[u8], name: &str| {
            let i = actors_of(b).iter().position(|a| a.0 == name).unwrap();
            let actors = r64(b, r64(b, r64(b, 0x28) as usize) as usize + 0x28) as usize;
            params(b, r64(b, actors + i * 0x38 + 0x28) as usize)["EventMemberCreateMethod"].clone()
        };
        let a = patch(
            r#"{"op": "action", "id": "Off", "actor": "Made_Horse", "create": false, "action": "EventMadeOff"},
               {"op": "action", "id": "Reg", "actor": "Made_Horse", "action": "EventMadeRegister", "next": "Off"},
               {"op": "action", "id": "Cow", "actor": "Made_Cow", "create": true, "action": "EventMadeMoo"},
               {"op": "action", "id": "Cow2", "actor": "Made_Cow", "create": false, "action": "EventMadeMoo"},
               {"op": "action", "id": "Game", "actor": "EventSystemActor", "create": false, "action": "EventWait"}"#,
        );
        // (a second mod's: the first mod's actors are the flow's own by then)
        let b = patch(
            r#"{"op": "action", "id": "Off", "actor": "Made_Horse", "create": false, "action": "EventMadeOff"},
               {"op": "action", "id": "Cow", "actor": "Made_Cow", "create": false, "action": "EventMadeMoo"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }], &names);
        let made = out.flow.expect("a flow written");
        assert_eq!(method(&made, "Made_Horse"), P::I(3));
        assert_eq!(method(&made, "Made_Cow"), P::I(0));
        let refused: Vec<_> = out.failures.iter().map(|f| (f.patch, f.op)).collect();
        assert_eq!(refused, [(0, 3), (0, 4), (1, 1)], "an actor the game makes stays so: {:?}", out.failures);
        assert!(out.failures.iter().all(|f| f.why.contains("made when it is not there")), "{:?}", out.failures);
    }

    #[test]
    fn one_actor_by_its_own_name_in_the_scene_beside_any_of_that_actor() {
        let p = patch(
            r#"{"op": "action", "id": "Come", "actor": "Made_Horse", "instance": "Made_Horse_Owned", "create": false,
                "action": "EventMadeWarp"},
               {"op": "action", "id": "Reg", "actor": "Made_Horse", "action": "EventMadeRegister", "next": "Come"},
               {"op": "action", "id": "Again", "actor": "Made_Horse", "instance": "Made_Horse_Owned",
                "action": "EventMadeStop"}"#,
        );
        let flow = made_up_flow();
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        let made = out.flow.expect("a flow written");
        let n = actors_of(&flow).len();
        let actors = actors_of(&made);
        let verbs = |i: usize| actors[i].1.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(actors.len(), n + 2, "the owned one and any other are two actors of the flow");
        assert_eq!((verbs(n), verbs(n + 1)), (vec!["EventMadeWarp", "EventMadeStop"], vec!["EventMadeRegister"]));
        let table = r64(&made, r64(&made, r64(&made, 0x28) as usize) as usize + 0x28) as usize;
        let second = |i: usize| {
            let at = r64(&made, table + i * 0x38 + 8) as usize;
            String::from_utf8(made[at + 2..at + 2 + usize::from(r16(&made, at))].to_vec()).unwrap()
        };
        assert_eq!((second(n), second(n + 1)), ("Made_Horse_Owned".to_owned(), String::new()));
    }

    #[test]
    fn an_op_with_no_instance_means_the_games_first_actor_of_the_name_and_never_one_an_earlier_patch_named() {
        let come = patch(
            r#"{"op": "action", "id": "Come", "actor": "Made_Horse", "instance": "Made_Horse_Owned", "create": false,
                "action": "EventMadeWarp"}"#,
        );
        let reg = patch(r#"{"op": "action", "id": "Reg", "actor": "Made_Horse", "action": "EventMadeRegister"}"#);
        let horses = |b: &[u8]| -> Vec<Vec<String>> {
            actors_of(b).into_iter().filter(|a| a.0 == "Made_Horse").map(|a| a.1).collect()
        };
        let made = |b: &[u8], uses: &[PatchUse<'_>]| {
            let out = apply(b, uses, &names);
            assert!(out.failures.is_empty(), "{:?}", out.failures);
            out.flow.expect("a flow written")
        };
        // (two patch files, of one mod or two: the second's horse is another actor, not the first's owned one)
        let both = made(&made_up_flow(), &[PatchUse { patch: &come, layer: 1 }, PatchUse { patch: &reg, layer: 2 }]);
        assert_eq!(horses(&both), [["EventMadeWarp"], ["EventMadeRegister"]]);
        // (a flow of the game with the two of them, the named one first, as Dm_SY_InsertBottle has: its first)
        let game = patch(r#"{"op": "action", "id": "Stop", "actor": "Made_Horse", "action": "EventMadeStop"}"#);
        let again = made(&both, &[PatchUse { patch: &game, layer: 3 }]);
        assert_eq!(horses(&again), [vec!["EventMadeWarp", "EventMadeStop"], vec!["EventMadeRegister"]]);
    }

    #[test]
    fn an_entry_point_by_its_name_and_a_flag_an_action_sets_by_a_mods_id() {
        let p = patch(
            r#"{"op": "action", "id": "Said", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
                "params": {"GameDataName": ":Said", "Value": true, "Index": -1}},
               {"op": "branch", "id": "Hi", "before": "@Talk", "flag": ":Hi", "then": "Said"},
               {"op": "branch", "id": "Yo", "before": "@Talk", "flag": ":Yo", "then": "Said"},
               {"op": "branch", "id": "Nope", "before": "@Nope", "flag": ":Hi", "then": "Said"},
               {"op": "action", "id": "Game", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
                "params": {"GameDataName": "Game.Flag", "Value": true, "Index": -1}},
               {"op": "action", "id": "Bad", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
                "params": {"GameDataName": ":9", "Value": true, "Index": -1}}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        assert_eq!(out.applied, 4, "{why:?}");
        assert!(why[0].0 == 3 && why[0].1.contains("no event \"@Nope\""), "{why:?}");
        assert!(why[1].0 == 5 && why[1].1.contains("names no content flag"), "{why:?}");
        let (ev, main) = events(&out.flow.unwrap());
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, e)| (e.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| &ev[usize::from(by[n])];
        let word = crate::plan::word("local/sing");
        // (the second check is put before what the entry point started at by then: the first)
        assert_eq!(main, by["local/sing.Yo"], "the entry point starts at the last check put before it");
        assert_eq!(e("local/sing.Yo").cases[&1], by["local/sing.Hi"]);
        assert_eq!(e("local/sing.Hi").cases[&1], by["Start"], "then where it started");
        let flag = |n: &str| match e(n).params.as_ref().map(|p| &p["GameDataName"]) {
            Some(P::S(s)) => s.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(flag("local/sing.Said"), format!("{word}.Said"), "a content flag an action sets");
        assert_eq!(flag("local/sing.Game"), "Game.Flag", "a game flag as it is");
    }

    #[test]
    fn a_params_op_names_a_flag_by_a_mods_id_as_an_actions_params_do() {
        // (#4528 review 8871: the text was written in the flow as it was, and the op counted as applied)
        let set = |v: &str| {
            let p = patch(&format!(
                r#"{{"op": "params", "event": "Choice", "set": {{"GameDataName": "{v}"}}}},
                   {{"op": "params", "event": "End0", "set": {{"Note": ":Said"}}}}"#
            ));
            let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
            let (ev, _) = events(&out.flow.expect("a flow written"));
            let param = |of: &str, name: &str| event(&ev, of).params.as_ref().map(|p| p[name].clone()).unwrap();
            assert_eq!(param("End0", "Note"), P::S(":Said".to_owned()), "a text that is no flag's is kept");
            (param("Choice", "GameDataName"), out.failures.first().map(|f| f.why.clone()))
        };
        let own = format!("{}.Said", crate::plan::word("local/sing"));
        assert_eq!(set(":Said"), (P::S(own), None), "the mod's own flag");
        let other = format!("{}.Said", crate::plan::word("me/other"));
        assert_eq!(set("me/other:Said"), (P::S(other), None), "another mod's");
        assert_eq!(set("Game.Flag"), (P::S("Game.Flag".to_owned()), None), "a game flag as it is");
        let (kept, why) = set(":9");
        assert!(!matches!(&kept, P::S(s) if s.contains(':')), "refused, not written: {kept:?}");
        assert!(why.as_deref().is_some_and(|w| w.contains("\":9\" names no content flag")), "{why:?}");
    }

    #[test]
    fn two_mods_flags_conflict_by_the_flags_they_name() {
        let mods = |layer: i32| ["me/a", "me/b"][usize::try_from(layer).unwrap() - 1].to_owned();
        let conflicts = |param: &str, a: &str, b: &str| {
            let of = |v: &str| patch(&format!(r#"{{"op": "params", "event": "Choice", "set": {{"{param}": "{v}"}}}}"#));
            let (a, b) = (of(a), of(b));
            let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
            crate::patch::conflicts_in(&uses, None, &mods).len()
        };
        for flag in ["GameDataName", "ChoiceExcludeGameData2"] {
            assert_eq!(conflicts(flag, ":Said", ":Said"), 1, "{flag}: each mod's own flag");
            assert_eq!(conflicts(flag, ":Said", "me/a:Said"), 0, "{flag}: one flag, the first mod's");
            assert_eq!(conflicts(flag, "me/b:Said", ":Said"), 0, "{flag}: one flag, the second mod's");
            assert_eq!(conflicts(flag, "me/a:Said", "me/a:Said"), 0, "{flag}: one flag");
            assert_eq!(conflicts(flag, ":Said", "me/a:Sung"), 1, "{flag}: two flags of one mod");
            let game = super::flag_name("me/a", ":Said").unwrap();
            assert_eq!(conflicts(flag, ":Said", &game), 0, "{flag}: one flag, by its game name");
            assert_eq!(conflicts(flag, "Game.Flag", "Game.Flag"), 0);
            assert_eq!(conflicts(flag, "Game.Flag", "Game.Other"), 1);
        }
        assert_eq!(conflicts("ActorName", ":Said", ":Said"), 0, "a param that names no flag: its text");
        assert_eq!(conflicts("ActorName", ":Said", "me/a:Said"), 1);
    }

    #[test]
    fn the_flags_that_hide_a_questions_answers_by_a_mods_id() {
        // (a shop's talk hides an answer sold out: the game's EventTriggerExcludeNextTalkChoice names a flag an answer)
        let p = patch(
            r#"{"op": "actor", "id": "Data", "actor": "GameDataActor", "actions": ["EventTriggerExcludeNextTalkChoice"]},
               {"op": "action", "id": "Hide", "actor": "GameDataActor", "action": "EventTriggerExcludeNextTalkChoice",
                "params": {"ChoiceExcludeGameData1": ":SoldOut", "ChoiceExcludeGameData2": "Game.Flag",
                           "ChoiceExcludeGameData3": "", "IsInvertGameData1": false}},
               {"op": "action", "id": "Bad", "actor": "GameDataActor", "action": "EventTriggerExcludeNextTalkChoice",
                "params": {"ChoiceExcludeGameData1": ":9"}}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        assert_eq!(out.applied, 2, "{why:?}");
        assert!(why.len() == 1 && why[0].0 == 2 && why[0].1.contains("names no content flag"), "{why:?}");
        let (ev, _) = events(&out.flow.unwrap());
        let hide = ev.iter().find(|e| e.name == "local/sing.Hide").and_then(|e| e.params.as_ref()).unwrap();
        let word = crate::plan::word("local/sing");
        assert_eq!(hide["ChoiceExcludeGameData1"], P::S(format!("{word}.SoldOut")), "a content flag by its id");
        assert_eq!(hide["ChoiceExcludeGameData2"], P::S("Game.Flag".to_owned()), "a game flag as it is");
        assert_eq!(hide["ChoiceExcludeGameData3"], P::S(String::new()), "no flag: no answer hidden");
    }

    #[test]
    fn a_flow_named_after_its_own_file() {
        let flow = made_up_flow();
        let made = super::renamed(&flow, "Mod_Talk_smith").unwrap();
        let f = flow_read(&made).unwrap();
        assert_eq!(f.pstr(r64(&made, f.fc + FC_NAME)), Some(b"Mod_Talk_smith".as_slice()), "the flowchart's name");
        let at = r32(&made, HDR_NAME) as usize;
        assert_eq!(&made[at..at + 15], b"Mod_Talk_smith\0", "the header's name: its characters");
        assert_eq!(r16(&made, at - 2), 14, "past its length");
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert!(old_ptrs.is_subset(&new_ptrs) && new_ptrs.iter().all(|p| p + 8 <= new_at) && old_at <= new_at);
        assert_eq!(events(&made).0.len(), events(&flow).0.len(), "its events as they were");
        let again = super::renamed(&made, "Mod_Talk_smith").unwrap();
        assert_eq!(again, made, "a flow of that name already: as it is");
        assert!(super::renamed(b"nope", "X").is_none());
    }

    #[test]
    fn a_subflow_calls_another_flows_entry_point_with_its_params() {
        // (as the game's talks call its item-get scene: Dm_SY_GetInEvent's GetInEvent_NotTurn, the item and the NPC
        // named, the NPC's actor passed by its identifier)
        let p = patch(
            r#"{"op": "subflow", "id": "Get", "flowchart": "Dm_SY_GetInEvent", "entry": "GetInEvent_NotTurn",
                "params": {"Target": 3, "ActorName": "Obj_Rupee_Blue", "Npc_EventStarter": {"actor": "Npc_EventStarter"},
                           "Who": {"actor": "Npc_Some", "sub": "Two"}}, "next": "End1"},
               {"op": "subflow", "id": "Bare", "flowchart": "Other", "entry": "Start"},
               {"op": "entry", "id": "Go", "entry": "Talk", "to": "Get"}"#,
        );
        let flow = made_up_flow();
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 3, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        let made = out.flow.unwrap();
        let (ev, entry) = events(&made);
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, x)| (x.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| ev.iter().find(|x| x.name == n).unwrap();
        let (get, bare) = (e("local/sing.Get"), e("local/sing.Bare"));
        assert_eq!((get.kind, bare.kind), (4, 4));
        assert_eq!(get.call, ("Dm_SY_GetInEvent".to_owned(), "GetInEvent_NotTurn".to_owned()));
        assert_eq!(bare.call, ("Other".to_owned(), "Start".to_owned()));
        assert_eq!((get.next, bare.next), (by["End1"], NONE));
        let params = get.params.as_ref().unwrap();
        assert_eq!(params["Target"], P::I(3));
        assert_eq!(params["ActorName"], P::S("Obj_Rupee_Blue".to_owned()));
        assert_eq!(params["Npc_EventStarter"], P::A("Npc_EventStarter".to_owned(), String::new()));
        assert_eq!(params["Who"], P::A("Npc_Some".to_owned(), "Two".to_owned()));
        assert!(bare.params.is_none());
        assert_eq!(entry, by["local/sing.Get"]);
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert!(old_ptrs.is_subset(&new_ptrs) && new_ptrs.iter().all(|p| p + 8 <= new_at) && old_at <= new_at);
        let at = |n: &str, off: usize| {
            let i = usize::from(by[n]);
            let fc = r64(&made, r64(&made, 0x28) as usize) as usize;
            r64(&made, fc + 0x30) as usize + i * ES + off
        };
        for off in [0x10, 0x18, 0x20] {
            assert!(new_ptrs.contains(&at("local/sing.Get", off)), "the subflow's pointer at {off:#x} is relocated");
        }
        // (a branch can be put before it: a redirect reaches a subflow's next)
        let p = patch(
            r#"{"op": "subflow", "id": "Get", "flowchart": "F", "entry": "E", "next": "End1"},
               {"op": "branch", "id": "Check", "before": "End1", "flag": "Test.Flag", "then": "B"}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 2);
        let made = out.flow.unwrap();
        let (ev, _) = events(&made);
        let check = u16_of(ev.iter().position(|x| x.name == "local/sing.Check").unwrap());
        assert_eq!(ev.iter().find(|x| x.name == "local/sing.Get").unwrap().next, check);
        // (what a subflow op cannot be)
        for (bad, why) in [
            (r#"{"op": "subflow", "id": "S", "flowchart": "F"}"#, "an entry point of it"),
            (r#"{"op": "subflow", "id": "S", "flowchart": "F", "entry": "E", "actor": "A"}"#, "a subflow op has no"),
            (
                r#"{"op": "subflow", "id": "S", "flowchart": "F", "entry": "E", "params": {"X": {"sub": "B"}}}"#,
                "actor it passes",
            ),
            (r#"{"op": "action", "id": "S", "actor": "A", "action": "B", "params": {"X": {"actor": "B"}}}"#, "or text"),
            (
                r#"{"op": "action", "id": "S", "actor": "A", "action": "B", "flowchart": "F"}"#,
                r#"an action op has no \"flowchart\""#,
            ),
        ] {
            let why_read = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{bad}]}}"#).as_bytes())
                .err()
                .map(|e| format!("{e:?}"))
                .unwrap_or_default();
            assert!(why_read.contains(why), "{bad}: {why_read}");
        }
        let p = patch(r#"{"op": "subflow", "id": "S", "flowchart": "F", "entry": "E", "next": "Nope"}"#);
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert!(out.failures.iter().any(|f| f.why.contains("no event")));
    }

    #[test]
    fn an_entry_point_lists_the_new_subflows_it_reaches() {
        // (the game runs a subflow only from its entry point's list: one missing faults as the talk reaches it)
        let p = patch(
            r#"{"op": "subflow", "id": "Get", "flowchart": "F", "entry": "E", "next": "End1"},
               {"op": "subflow", "id": "Lone", "flowchart": "F", "entry": "E"},
               {"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "Get"}"#,
        );
        let flow = made_up_flow();
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 3, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        let made = out.flow.unwrap();
        let (ev, _) = events(&made);
        let fc = r64(&made, r64(&made, 0x28) as usize) as usize;
        let entry = r64(&made, fc + 0x40) as usize;
        let (list, n) = (r64(&made, entry) as usize, usize::from(r16(&made, entry + 0x18)));
        let listed: Vec<&str> = (0..n).map(|k| ev[usize::from(r16(&made, list + 2 * k))].name.as_str()).collect();
        assert_eq!(listed, ["local/sing.Get"], "Talk reaches Get (through the check), never Lone");
        let (_, ptrs) = relt(&made);
        assert!(ptrs.contains(&entry), "the list's pointer is relocated");
        // (a patch with no new subflow leaves the lists as they were)
        let p = patch(r#"{"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "End1"}"#);
        let made = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names).flow.unwrap();
        let entry = r64(&made, r64(&made, r64(&made, 0x28) as usize) as usize + 0x40) as usize;
        assert_eq!((r64(&made, entry), r16(&made, entry + 0x18)), (0, 0));
    }

    #[test]
    fn an_entry_point_lists_a_subflow_switch_it_reaches_now_and_its_calls_are_read() {
        // (the flow's own Call made a subflow switch, a call whose end picks the next event: the game's entry points list
        // those as they list subflows. Its names are 8 bytes farther in, after its cases)
        let mut flow = made_up_flow();
        let fc = r64(&flow, r64(&flow, 0x28) as usize) as usize;
        let e = r64(&flow, fc + 0x30) as usize + 8 * ES;
        flow[e + EV_TYPE] = EV_SUBFLOW_SWITCH;
        let (flowchart, entry) = (r64(&flow, e + 0x18), r64(&flow, e + 0x20));
        w16(&mut flow, e + EV_A, 0);
        w64(&mut flow, e + 0x20, flowchart);
        w64(&mut flow, e + 0x28, entry);
        assert_eq!(calls(&flow).unwrap()["Talk"], [], "Talk reaches no call yet");
        let p = patch(
            r#"{"op": "subflow", "id": "Own", "flowchart": "MadeUp", "entry": "Talk", "next": "Call"},
               {"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "Own"}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 2, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        let call = |flow: &str, entry: &str| (flow.to_owned(), entry.to_owned());
        assert_eq!(calls(&out.flow.unwrap()).unwrap()["Talk"], [call("Other", "Give"), call("MadeUp", "Talk")]);
        assert_eq!(calls(b"no flow"), None);
    }

    #[test]
    fn an_entry_point_routed_to_a_subflow_of_the_flows_own_lists_it() {
        // (the flow made by one patch has a subflow no entry point reaches; a later patch's route reaches it: the entry
        // point lists it then, though the subflow is the flow's own, not that patch's)
        let first = patch(r#"{"op": "subflow", "id": "Lone", "flowchart": "F", "entry": "E", "next": "End1"}"#);
        let flow = apply(&made_up_flow(), &[PatchUse { patch: &first, layer: 3 }], &names).flow.unwrap();
        let listed = |made: &[u8]| -> Vec<String> {
            let (ev, _) = events(made);
            let entry = r64(made, r64(made, r64(made, 0x28) as usize) as usize + 0x40) as usize;
            let (list, n) = (r64(made, entry) as usize, usize::from(r16(made, entry + 0x18)));
            (0..n).map(|k| ev[usize::from(r16(made, list + 2 * k))].name.clone()).collect()
        };
        assert!(listed(&flow).is_empty(), "nothing reaches Lone yet");
        let route = patch(
            r#"{"op": "branch", "id": "Check", "before": "Start", "flag": "Test.Flag", "then": "local/sing.Lone"}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &route, layer: 3 }], &names);
        assert_eq!(out.applied, 1, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        assert_eq!(listed(&out.flow.unwrap()), ["local/sing.Lone"], "reached now: listed");
    }

    #[test]
    fn a_question_and_the_switch_on_its_answer() {
        let p = patch(
            r#"{"op": "actor", "id": "Sys", "actor": "GameSystemActor", "queries": ["EventQueryTalkChoice2"]},
               {"op": "actor", "id": "Pouch", "actor": "PouchSystemActor", "queries": ["EventQueryHasRuppe"]},
               {"op": "switch", "id": "Paid", "actor": "PouchSystemActor", "query": "EventQueryHasRuppe",
                "params": {"Value": 10}, "cases": ["End0", "End1"]},
               {"op": "switch", "id": "Answer", "actor": "GameSystemActor", "query": "EventQueryTalkChoice2",
                "cases": ["Paid", "B"]},
               {"op": "action", "id": "Ask", "actor": "EventSystemActor", "action": "EventWait",
                "params": {"ChoiceNumber": 2, "ChoiceLabel1": 1, "ChoiceLabel2": 2}, "next": "Answer"},
               {"op": "entry", "id": "Go", "entry": "Talk", "to": "Ask"}"#,
        );
        let flow = made_up_flow();
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 6, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        let made = out.flow.unwrap();
        let (ev, entry) = events(&made);
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, x)| (x.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| ev.iter().find(|x| x.name == n).unwrap();
        let (paid, answer, ask) = (e("local/sing.Paid"), e("local/sing.Answer"), e("local/sing.Ask"));
        assert_eq!((paid.kind, answer.kind, ask.kind), (1, 1, 0));
        assert_eq!(paid.cases, [(0, by["End0"]), (1, by["End1"])].into());
        assert_eq!(answer.cases, [(0, by["local/sing.Paid"]), (1, by["B"])].into());
        assert!(matches!(paid.params.as_ref().unwrap()["Value"], P::I(10)));
        assert!(answer.params.is_none());
        assert_eq!(ask.next, by["local/sing.Answer"]);
        assert_eq!(entry, by["local/sing.Ask"]);
        let new = flow_read(&made).unwrap();
        let actor = |a: u16| {
            String::from_utf8(new.pstr(r64(&made, new.actors + usize::from(a) * ACTOR_SIZE)).unwrap().to_vec()).unwrap()
        };
        assert_eq!((actor(answer.actor), answer.verb), ("GameSystemActor".to_owned(), 0));
        assert_eq!((actor(paid.actor), paid.verb), ("PouchSystemActor".to_owned(), 0));
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert!(old_ptrs.is_subset(&new_ptrs) && new_ptrs.iter().all(|p| p + 8 <= new_at) && old_at <= new_at);
        // (a query its actor lacks: added after the actor's own, as an action's is)
        let p = patch(
            r#"{"op": "switch", "id": "S", "actor": "GameDataActor", "query": "EventQueryMade", "cases": ["A", "B"]}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 1, "{:?}", out.failures);
        let q = queries_of(&out.flow.unwrap());
        let data = q.iter().find(|a| a.0 == "GameDataActor").unwrap();
        assert_eq!(data.1.last().map(String::as_str), Some("EventQueryMade"));
        // (what a switch op cannot be: a case to an event the flow does not have)
        let p = patch(
            r#"{"op": "switch", "id": "S", "actor": "GameDataActor", "query": "EventQueryIsGameDataBool", "cases": ["A", "Nope"]}"#,
        );
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert!(
            out.failures.iter().any(|f| f.why.contains("no event")),
            "{:?}",
            out.failures.iter().map(|f| &f.why).collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_actor_the_flow_lacks_and_a_verb_its_actor_lacks_for_the_ops_after() {
        let p = patch(
            r#"{"op": "actor", "id": "Ch", "actor": "ChallengeSystemActor", "actions": ["EventExecuteProgressChallengeStep"]},
               {"op": "action", "id": "Step", "actor": "ChallengeSystemActor", "action": "EventExecuteProgressChallengeStep",
                "params": {"ChallengeName": "Mine", "StepName": "Ready", "IsWaitEnd": true}},
               {"op": "actor", "id": "Gd", "actor": "GameDataActor", "actions": ["EventTriggerSetGameDataInt"],
                "queries": ["EventQueryIsGameDataBool"]},
               {"op": "action", "id": "Count", "actor": "GameDataActor", "action": "EventTriggerSetGameDataInt",
                "params": {"GameDataName": ":Count", "Value": 2, "Index": -1}}"#,
        );
        let flow = made_up_flow();
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 4, "{:?}", out.failures.iter().map(|f| &f.why).collect::<Vec<_>>());
        let made = out.flow.unwrap();
        let (old, new) = (flow_read(&flow).unwrap(), flow_read(&made).unwrap());
        let verbs = |f: &Flow<'_>, a: usize, q: bool| -> Vec<String> {
            let at = f.actors + a * ACTOR_SIZE;
            let n = usize::from(r16(f.b, at + if q { ACTOR_NQUERIES } else { ACTOR_NACTIONS }));
            let list = r64(f.b, at + if q { ACTOR_QUERIES } else { ACTOR_ACTIONS }) as usize;
            (0..n).map(|i| String::from_utf8(f.pstr(r64(f.b, list + i * 8)).unwrap().to_vec()).unwrap()).collect()
        };
        let name =
            |f: &Flow<'_>, a: usize| String::from_utf8(f.pstr(r64(f.b, f.actors + a * ACTOR_SIZE)).unwrap().to_vec());
        assert_eq!(new.nactors, old.nactors + 1, "one actor more");
        let ch = old.nactors;
        assert_eq!(name(&new, ch).unwrap(), "ChallengeSystemActor");
        assert_eq!(verbs(&new, ch, false), ["EventExecuteProgressChallengeStep"]);
        assert!(verbs(&new, ch, true).is_empty());
        assert_eq!(
            &made[new.actors + ch * ACTOR_SIZE + 0x34..new.actors + ch * ACTOR_SIZE + 0x38],
            &[0xff, 0xff, 1, 0]
        );
        let gd = (0..old.nactors).find(|&a| name(&old, a).unwrap() == "GameDataActor").unwrap();
        let mut want = verbs(&old, gd, false);
        let had = want.len();
        want.push("EventTriggerSetGameDataInt".to_owned());
        assert_eq!(verbs(&new, gd, false), want, "the verb it lacked, after its own");
        assert_eq!(verbs(&new, gd, true), verbs(&old, gd, true), "a verb it has is not added again");
        for a in (0..old.nactors).filter(|&a| a != gd) {
            assert_eq!(
                (name(&new, a), verbs(&new, a, false)),
                (name(&old, a), verbs(&old, a, false)),
                "the others kept"
            );
        }
        let count = |f: &Flow<'_>, k: usize| r16(f.b, f.fc + FC_COUNTS + 2 * k);
        assert_eq!(
            (count(&new, 0), count(&new, 1), count(&new, 2)),
            (count(&old, 0) + 1, count(&old, 1) + 2, count(&old, 2))
        );
        let (ev, _) = events(&made);
        let e = |n: &str| ev.iter().find(|x| x.name == n).unwrap();
        assert_eq!((e("local/sing.Step").actor, e("local/sing.Step").verb), (u16_of(ch), 0));
        assert_eq!((e("local/sing.Count").actor, e("local/sing.Count").verb), (u16_of(gd), u16_of(had)));
        assert!(ev.iter().all(|x| x.name != "local/sing.Ch"), "an actor op makes no event");
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert!(old_ptrs.is_subset(&new_ptrs) && new_ptrs.iter().all(|p| p + 8 <= new_at) && old_at <= new_at);
        for a in 0..new.nactors {
            for s in [0, 8, 16] {
                assert!(new_ptrs.contains(&(new.actors + a * ACTOR_SIZE + s)), "actor {a}'s names are relocated");
            }
        }
        for (text, why) in [
            (r#"{"op": "actor", "id": "X", "actor": "A"}"#, "one at least"),
            (r#"{"op": "actor", "id": "X", "actor": "A", "actions": ["B"], "next": "C"}"#, "has no \"next\""),
            (
                r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "actions": ["C"]}"#,
                "an action op has no \"actions\"",
            ),
            (r#"{"op": "actor", "id": "X", "actor": "A", "queries": [3]}"#, "at most 16"),
        ] {
            let e = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{text}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains(why), "{text}: {e}");
        }
    }

    #[test]
    fn an_entry_point_started_at_an_event_of_the_patchs_own() {
        let p = patch(
            r#"{"op": "action", "id": "Said", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
                "params": {"GameDataName": ":Said", "Value": true, "Index": -1}},
               {"op": "entry", "id": "Here", "entry": "Talk", "to": "Said"},
               {"op": "entry", "id": "NoEntry", "entry": "Nope", "to": "Said"},
               {"op": "entry", "id": "NoEvent", "entry": "Talk", "to": "Nowhere"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        let why: Vec<(usize, &str)> = out.failures.iter().map(|f| (f.op, f.why.as_str())).collect();
        assert_eq!(out.applied, 2, "{why:?}");
        assert!(why[0].0 == 2 && why[0].1.contains("no entry point \"Nope\""), "{why:?}");
        assert!(why[1].0 == 3 && why[1].1.contains("no event \"Nowhere\""), "{why:?}");
        let (ev, main) = events(&out.flow.unwrap());
        assert_eq!(ev[usize::from(main)].name, "local/sing.Said", "the entry point starts at the new event");
        assert!(ev.iter().all(|e| e.name != "local/sing.Here"), "an entry op makes no event");
        for (text, why) in [
            (r#"{"op": "entry", "id": "X", "entry": "Talk"}"#, "\"to\""),
            (r#"{"op": "entry", "id": "X", "entry": "Talk", "to": "A", "next": "B"}"#, "has no \"next\""),
            (r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "to": "C"}"#, "has no \"to\""),
        ] {
            let e = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{text}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains(why), "{text}: {e}");
        }
    }

    #[test]
    fn a_check_that_would_route_to_itself_is_refused() {
        // (a check put before X takes over every link to X: a `then` that goes on by `next` to X would come back to
        // the check and loop forever, which aborts the game)
        let p = patch(
            r#"{"op": "action", "id": "Call", "actor": "Made_Horse", "action": "EventMadeCall", "next": "End1"},
               {"op": "branch", "id": "Loop", "before": "End1", "flag": "Test.Flag", "then": "Call"},
               {"op": "branch", "id": "GameLoop", "before": "Choice", "flag": "Test.Flag", "then": "Join"},
               {"op": "branch", "id": "Fine", "before": "End1", "flag": "Test.Flag", "then": "End0"},
               {"op": "action", "id": "Hop", "actor": "EventSystemActor", "action": "EventWait", "next": "Join"},
               {"op": "branch", "id": "Loop2", "before": "Choice", "flag": "Test.Flag", "then": "Hop"},
               {"op": "branch", "id": "Same", "before": "B", "flag": "Test.Flag", "then": "B"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![1, 2, 5], "{:?}", out.failures);
        assert!(out.failures.iter().all(|f| f.why.contains("would route to itself")), "{:?}", out.failures);
        assert!(out.failures[0].why.contains("\"Call\" (then)"), "{:?}", out.failures[0]);
        assert!(out.failures[2].why.contains("\"Join\""), "names the event that goes back: {:?}", out.failures[2]);
        assert_eq!(out.applied, 4);
        let (ev, _) = events(&out.flow.unwrap());
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, e)| (e.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| &ev[usize::from(by[n])];
        assert_eq!(e("modA.Call").next, by["modA.Fine"], "the refused check redirected nothing");
        assert_eq!(e("Join").next, by["Choice"], "nor did the game's");
        assert_eq!(e("modA.Same").cases[&0], by["B"], "a check whose then is its before: case 0 to the event itself");
    }

    #[test]
    fn chained_checks_that_would_route_to_each_other_are_refused() {
        // (a first check before End0; a second before End0 too, its `then` the first: the first's clear case now goes
        // to the second, so with the first flag clear and the second set the two checks repeat with nothing between)
        let p = patch(
            r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"},
               {"op": "branch", "id": "C2", "before": "End0", "flag": "Test.G", "then": "C1"},
               {"op": "branch", "id": "C3", "before": "End0", "flag": "Test.G", "then": "End1"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![1], "{:?}", out.failures);
        assert!(out.failures[0].why.contains("would route to itself"), "{:?}", out.failures);
        assert!(out.failures[0].why.contains("\"C1\""), "names the check that goes back: {:?}", out.failures);
        // (the first check from an earlier patch: in the flow it is a switch of GameDataActor's query, followed too)
        let (a, b) = (
            patch(r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"}"#),
            patch(r#"{"op": "branch", "id": "C2", "before": "End0", "flag": "Test.G", "then": "modA.C1"}"#),
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }], &names);
        assert_eq!(out.applied, 1, "{:?}", out.failures);
        assert_eq!((out.failures[0].patch, out.failures[0].op), (1, 0), "{:?}", out.failures);
        assert!(out.failures[0].why.contains("would route to itself"), "{:?}", out.failures);
    }

    #[test]
    fn chained_checks_of_the_same_flag_do_not_loop_and_are_applied() {
        // (C2's set case goes to C1, which reads the same flag with nothing between: C1 sends it on to End1, never by
        // its clear case back to End0)
        let p = patch(
            r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"},
               {"op": "branch", "id": "C2", "before": "End0", "flag": "Test.F", "then": "C1"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert_eq!(out.applied, 2);
        // (an action between the two: it may clear the flag, so C1's clear case is followed and the loop refused)
        let p = patch(
            r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"},
               {"op": "action", "id": "Set", "actor": "EventSystemActor", "action": "EventWait", "next": "C1"},
               {"op": "branch", "id": "C2", "before": "End0", "flag": "Test.F", "then": "Set"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![2], "{:?}", out.failures);
    }

    #[test]
    fn a_route_back_through_one_of_the_flows_own_switches_is_refused() {
        // (Choice, the flow's switch, sends case 0 to End0: a check before End0 whose then is Choice comes back)
        let p = patch(r#"{"op": "branch", "id": "C", "before": "End0", "flag": "Test.F", "then": "Choice"}"#);
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures[0].why.contains("would route to itself"), "{:?}", out.failures);
        let q = renamed("EventQueryIsGameDataBool", "EventQueryIsGameDataBoox");
        let out = apply(&q, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(
            out.failures[0].why.contains("would route to itself"),
            "any switch, not only flag checks: {:?}",
            out.failures
        );
    }

    #[test]
    fn a_chain_of_checks_whose_cases_meet_is_refused_at_the_bound_not_searched_forever() {
        // (each check's then and before the same event: inserted, every check's two cases go to the next one, so 2^n
        // combinations of known flags reach the end of the chain)
        let mut ops: Vec<String> = (0..30)
            .map(|i| {
                format!(r#"{{"op": "branch", "id": "C{i}", "before": "End1", "flag": "Test.F{i}", "then": "End1"}}"#)
            })
            .collect();
        ops.push(r#"{"op": "branch", "id": "Last", "before": "B", "flag": "Test.G", "then": "C0"}"#.to_owned());
        let p = patch(&ops.join(","));
        let t = std::time::Instant::now();
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(t.elapsed().as_secs() < 10, "bounded");
        assert_eq!(out.applied, 30, "{:?}", out.failures);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![30]);
        assert!(out.failures[0].why.contains("too many"), "{:?}", out.failures);
    }

    #[test]
    fn a_route_back_through_a_forks_branch_is_refused() {
        // (a check before A whose then is Fork: the fork's branch to A is the check's now, which starts the fork again)
        let p = patch(r#"{"op": "branch", "id": "C", "before": "A", "flag": "Test.F", "then": "Fork"}"#);
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures[0].why.contains("would route to itself"), "{:?}", out.failures);
    }

    /// The made-up flow with its events replaced by `m` switches, each of `n` cases on one shared list (inside the
    /// data, before the relocation table) whose every case goes to event 0.
    fn shared_list_flow(m: usize, n: u16) -> Vec<u8> {
        let mut f = made_up_flow();
        let fc = r64(&f, r64(&f, 0x28) as usize) as usize;
        let relt = r32(&f, HDR_RELT) as usize;
        let table = f.split_off(relt);
        let list = f.len();
        for k in 0..usize::from(n) {
            f.extend_from_slice(&u32_of(k).to_le_bytes());
            f.extend_from_slice(&[0, 0, 0, 0]); // (to event 0)
        }
        let events = f.len();
        for _ in 0..m {
            let at = f.len();
            f.resize(at + ES, 0);
            f[at + EV_TYPE] = EV_SWITCH;
            w16(&mut f, at + EV_A, n);
            w64(&mut f, at + EV_CASES, list as u64);
        }
        w64(&mut f, fc + FC_EVENTS, events as u64);
        w16(&mut f, fc + FC_EVENTS_N, u16_of(m));
        let new_relt = f.len();
        f.extend_from_slice(&table);
        w32(&mut f, new_relt + 4, u32_of(new_relt));
        w32(&mut f, HDR_RELT, u32_of(new_relt));
        let len = u32_of(f.len());
        w32(&mut f, HDR_SIZE, len);
        f
    }

    #[test]
    fn a_flow_whose_switches_share_one_long_case_list_is_refused_quickly() {
        // (4000 switches on one list of 65535 valid cases, 512 KiB, inside the data: 2 GiB of cases declared in all,
        // far over the file's 700 KiB. Without the limit, the branch op's `redirect` would read the list once per
        // switch, 262 million entries; the loop guard returns at once, its then and before the same event)
        let p = patch(
            r#"{"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait"},
               {"op": "branch", "id": "C", "before": "Tune", "flag": "Test.F", "then": "Tune"}"#,
        );
        let f = shared_list_flow(4000, 0xffff);
        assert!(flow_read(&f).is_ok(), "a flow the reader takes: every list inside its data");
        let t = std::time::Instant::now();
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(t.elapsed().as_millis() < 500, "{:?}", t.elapsed());
        assert!(out.flow.is_none() && out.failures[0].why.contains("more than its data holds"), "{:?}", out.failures);
        // (a few switches on one list the data holds: checked once, applied)
        let out = apply(&shared_list_flow(4, 8), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_some(), "{:?}", out.failures);
    }

    /// The made-up flow's event `i`'s offset in it.
    fn event_at(f: &[u8], i: usize) -> usize {
        let fc = r64(f, r64(f, 0x28) as usize) as usize;
        r64(f, fc + FC_EVENTS) as usize + i * ES
    }

    #[test]
    fn a_route_back_through_a_subflow_switchs_case_is_refused() {
        // (Choice made a subflow switch: its case 0 to End0 is redirected to a check before End0 like a switch's)
        let mut f = made_up_flow();
        let e = event_at(&f, 5);
        f[e + EV_TYPE] = EV_SUBFLOW_SWITCH;
        let p = patch(r#"{"op": "branch", "id": "C", "before": "End0", "flag": "Test.F", "then": "Choice"}"#);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures[0].why.contains("would route to itself"), "{:?}", out.failures);
        // (a subflow switch whose cases lead on without coming back: applied)
        let p = patch(
            r#"{"op": "branch", "id": "C1", "before": "End0", "flag": "Test.F", "then": "End1"},
               {"op": "branch", "id": "C2", "before": "Start", "flag": "Test.F", "then": "Choice"}"#,
        );
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), Vec::<usize>::new(), "{:?}", out.failures);
    }

    #[test]
    fn a_route_to_a_forks_own_join_is_no_loop() {
        // (a check before Join whose then is Fork: the fork waits on its own join, never redirected, so it is applied)
        let p = patch(r#"{"op": "branch", "id": "C", "before": "Join", "flag": "Test.F", "then": "Fork"}"#);
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
    }

    #[test]
    fn a_forks_branches_past_the_data_are_no_panic() {
        let mut f = made_up_flow();
        let e = event_at(&f, 1);
        w64(&mut f, e + EV_PARAMS, u64::MAX - 1);
        let p = patch(r#"{"op": "branch", "id": "C", "before": "A", "flag": "Test.F", "then": "Fork"}"#);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "refused");
        assert!(out.failures[0].why.contains("cases or branches"), "{:?}", out.failures);
        // (a link to an event the flow does not have: refused before any op, never followed)
        for (i, at) in [(0, EV_A), (4, EV_A), (1, EV_B)] {
            let mut f = made_up_flow();
            let e = event_at(&f, i);
            w16(&mut f, e + at, 200);
            let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
            assert!(out.flow.is_none() && out.failures[0].why.contains("which it does not have"), "{:?}", out.failures);
        }
    }

    #[test]
    fn flows_with_random_bytes_changed_are_refused_or_patched_never_a_panic() {
        // (a mod's own file in the place of the game's may be anything: each of these is read, refused or patched,
        // quickly, with every kind of op and the loop guard on)
        let base = made_up_flow();
        let p = patch(&format!(
            "{PATCH_A},{}",
            r#"{"op": "branch", "id": "L1", "before": "Choice", "flag": "Test.F", "then": "Join"},
               {"op": "branch", "id": "L2", "before": "End0", "flag": "Test.F", "then": "Fork"},
               {"op": "branch", "id": "L3", "before": "A", "flag": "Test.G", "then": "Choice"},
               {"op": "params", "event": "End0", "set": {"Frames": 2, "Note": "x", "Rate": 0.5, "IsWaitEnd": true}},
               {"op": "params", "event": "Choice", "set": {"GameDataName": "Test.G"}},
               {"op": "params", "event": "Call", "set": {"ActorName": "Item_X", "Count": 9}}"#
        ));
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rand = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let t = std::time::Instant::now();
        for _ in 0..3000 {
            let mut f = base.clone();
            for _ in 0..1 + rand() % 8 {
                let at = (rand() % f.len() as u64) as usize;
                f[at] = match rand() % 4 {
                    0 => 0xff,
                    1 => 0,
                    _ => rand() as u8,
                };
            }
            let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
            if let Some(made) = out.flow {
                assert!(made.len() <= MAX, "within the largest flow");
            }
        }
        assert!(t.elapsed().as_secs() < 60, "quick: {:?}", t.elapsed());
    }

    /// The made-up flow with the text `from` (in its string pool) changed to `to`, of the same length.
    fn renamed(from: &str, to: &str) -> Vec<u8> {
        let mut f = made_up_flow();
        let at = f.windows(from.len() + 1).position(|w| w[..from.len()] == *from.as_bytes() && w[from.len()] == 0);
        let at = at.expect("the text is in the flow");
        f[at..at + to.len()].copy_from_slice(to.as_bytes());
        f
    }

    #[test]
    fn a_check_adds_the_flag_query_to_a_flow_without_game_data_actor_or_its_query() {
        let p = patch(r#"{"op": "branch", "id": "Check", "before": "A", "flag": "Test.Flag", "then": "B"}"#);
        // (no GameDataActor: the actor added, after the game's, with the one query)
        let flow = renamed("GameDataActor", "GameDataActoX");
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.applied, 1, "{:?}", out.failures);
        let made = out.flow.unwrap();
        let (ev, _) = events(&made);
        let c = ev.iter().find(|e| e.name == "modA.Check").unwrap();
        assert_eq!((c.kind, c.actor, c.verb), (1, 2, 0), "the new actor's first query");
        let q = queries_of(&made);
        assert_eq!(q.len(), 3);
        assert_eq!(q[..2], queries_of(&flow)[..], "the game's actors and queries kept, in their order");
        assert_eq!(
            (q[2].0.as_str(), q[2].1.as_slice()),
            ("GameDataActor", &["EventQueryIsGameDataBool".to_owned()][..])
        );
        let fc = r64(&made, r64(&made, 0x28) as usize) as usize;
        assert_eq!((r16(&made, fc + 0x10), r16(&made, fc + 0x14)), (3, 2), "the actors' and queries' counts");
        assert_eq!(r16(&made, fc + 0x12), r16(&flow, fc + 0x12), "the actions' count kept");
        let (_, ptrs) = relt(&made);
        let a = r64(&made, fc + 0x28) as usize + 2 * 0x38;
        assert!(ptrs.contains(&(fc + 0x28)), "the actor array relocated");
        for slot in [a, a + 8, a + 0x10, a + 0x20, a + 0x28, r64(&made, a + 0x20) as usize] {
            assert!(ptrs.contains(&slot), "the new actor's pointer at {slot:#x} relocated");
        }
        // (GameDataActor with another query: the flag query added after it)
        let flow = renamed("EventQueryIsGameDataBool", "EventQueryIsGameDataBoox");
        let out = apply(&flow, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.applied, 1, "{:?}", out.failures);
        let made = out.flow.unwrap();
        let (ev, _) = events(&made);
        let c = ev.iter().find(|e| e.name == "modA.Check").unwrap();
        assert_eq!((c.kind, c.actor, c.verb), (1, 1, 1), "GameDataActor's second query");
        let q = queries_of(&made);
        assert_eq!(q.len(), 2, "no actor added");
        assert_eq!(q[1].1, ["EventQueryIsGameDataBoox", "EventQueryIsGameDataBool"], "the game's query first");
        assert_eq!(r16(&made, fc + 0x14), 2, "the queries' count");
        let (_, ptrs) = relt(&made);
        let a = r64(&made, fc + 0x28) as usize + 0x38;
        let list = r64(&made, a + 0x20) as usize;
        for slot in [a + 0x20, list, list + 8] {
            assert!(ptrs.contains(&slot), "the grown list's pointer at {slot:#x} relocated");
        }
    }

    #[test]
    fn patch_files_that_are_not_ones_and_a_file_that_is_not_an_event_flow() {
        for (text, why) in [
            (r#"{"op": "insert", "id": "X"}"#, "\"action\""),
            (r#"{"op": "action", "id": "1x", "actor": "A", "action": "B"}"#, "\"id\""),
            (
                r#"{"op": "branch", "id": "X", "before": "A", "flag": "F", "then": "B", "actor": "A"}"#,
                "has no \"actor\"",
            ),
            (r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "params": {"P": {}}}"#, "\"P\""),
            (r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "create": 0}"#, "\"create\" is true or false"),
            (
                r#"{"op": "branch", "id": "X", "before": "A", "flag": "F", "then": "B", "create": false}"#,
                "no \"create\"",
            ),
            (r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "instance": 1}"#, "\"instance\""),
            (r#"{"op": "params", "event": "A", "set": {"P": 1}, "create": false}"#, "no \"create\""),
            // (#4528 review 8819: an op's unused key, or a value of another type, refused by the op's name and the key's)
            (
                r#"{"op": "switch", "id": "X", "actor": "A", "query": "B", "cases": ["C", "D"], "create": "false"}"#,
                "a switch op's \"create\" is true or false",
            ),
            (
                r#"{"op": "switch", "id": "X", "actor": "A", "query": "B", "cases": ["C", "D"], "instance": 1}"#,
                "a switch op's \"instance\"",
            ),
            (
                r#"{"op": "actor", "id": "X", "actor": "A", "actions": ["B"], "create": "false"}"#,
                "an actor op's \"create\" is true or false",
            ),
            (
                r#"{"op": "actor", "id": "X", "actor": "A", "actions": ["B"], "instance": ""}"#,
                "an actor op's \"instance\"",
            ),
            (
                r#"{"op": "subflow", "id": "X", "flowchart": "A", "entry": "B", "create": false}"#,
                "a subflow op has no \"create\"",
            ),
            (
                r#"{"op": "entry", "id": "X", "entry": "A", "to": "B", "instance": "C"}"#,
                "an entry op has no \"instance\"",
            ),
        ] {
            let e = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{text}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains(why), "{text}: {e}");
        }
        let both = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [], "ops": []}}"#).as_bytes()).unwrap_err();
        assert!(both.to_string().contains("one kind of ops"), "{both}");
        let p = patch(PATCH_B);
        let mut not_flow = b"not an event flow at all".to_vec();
        not_flow.resize(104, 0);
        let out = apply(&not_flow, &[PatchUse { patch: &p, layer: 2 }], &names);
        assert!(out.flow.is_none() && out.failures[0].why.contains("not an event flow"), "{:?}", out.failures);
    }

    /// The made-up flow's flowchart, relocation table and one action op of a patch, for the malformed flows below.
    fn tune() -> Patch {
        patch(r#"{"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"}"#)
    }

    #[test]
    fn a_flow_whose_flowchart_or_pointers_are_past_its_relocation_table_is_refused() {
        // (the writer keeps the bytes before the relocation table and writes into the flowchart: a flow, a mod's own
        // file in the place of the game's, whose flowchart is after the table is refused, not written past its end)
        let p = tune();
        let mut f = made_up_flow();
        let slot = r64(&f, 0x28) as usize;
        let fc = r64(&f, slot) as usize;
        let at = f.len().next_multiple_of(8);
        f.resize(at, 0);
        let copy = f[fc..fc + 0x48].to_vec();
        f.extend_from_slice(&copy);
        w64(&mut f, slot, at as u64);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "not written");
        assert!(out.failures[0].why.contains("before its relocation table"), "{:?}", out.failures);
        // (a pointer the table names past the data: refused too)
        let mut f = made_up_flow();
        let t = r32(&f, HDR_RELT) as usize;
        let n = r32(&f, t + 8) as usize;
        let first = r32(&f, t + 16 + 16) as usize;
        let e = t + 16 + n * 24 + first * 8;
        let base = r32(&f, t + 16 + 8);
        w32(&mut f, e, u32_of(t) - base);
        w32(&mut f, e + 4, 1);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "not written");
        assert!(out.failures[0].why.contains("relocation table"), "{:?}", out.failures);
        // (an actor's actions list past the relocation table: refused, not copied from past the data)
        let mut f = made_up_flow();
        let fc = r64(&f, r64(&f, 0x28) as usize) as usize;
        let actors = r64(&f, fc + FC_ACTORS) as usize;
        w16(&mut f, actors + ACTOR_NACTIONS, 0xfff0);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "not written");
        assert!(out.failures[0].why.contains("actions or queries"), "{:?}", out.failures);
        // (an entry point's list of subflows at the last address, or past the table: refused, not added to an address)
        for list in [u64::MAX, u64::MAX - 1, u64::from(r32(&made_up_flow(), HDR_RELT)) - 1] {
            let mut f = made_up_flow();
            let fc = r64(&f, r64(&f, 0x28) as usize) as usize;
            let entry = r64(&f, fc + FC_ENTRIES) as usize;
            w16(&mut f, entry + ENTRY_NSUBFLOWS, 1);
            w64(&mut f, entry + ENTRY_SUBFLOWS, list);
            let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
            assert!(out.flow.is_none(), "not written");
            assert!(out.failures[0].why.contains("list of subflows"), "{:?}", out.failures);
            assert!(calls(&f).is_none() && super::renamed(&f, "Other").is_none());
        }
        // (the made-up flow itself, as it is: written)
        assert!(apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names).flow.is_some());
    }

    #[test]
    fn a_text_param_longer_than_a_flow_holds_is_refused() {
        // (a flow's text is a 16-bit length and its bytes: 65535 bytes at most)
        let op = |n: usize| {
            format!(
                r#"{{"op": "action", "id": "T{n}", "actor": "EventSystemActor", "action": "EventWait", "params": {{"Note": "{}"}}}}"#,
                "x".repeat(n)
            )
        };
        let p = patch(&format!("{}, {}", op(65535), op(65536)));
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.applied, 1, "the longest it holds applies: {:?}", out.failures);
        assert_eq!(out.failures.len(), 1);
        assert!(out.failures[0].op == 1 && out.failures[0].why.contains("65535"), "{:?}", out.failures);
        let (ev, _) = events(&out.flow.unwrap());
        match ev.iter().find(|e| e.name == "modA.T65535").and_then(|e| e.params.as_ref()).map(|p| &p["Note"]) {
            Some(P::S(s)) => assert_eq!(s.len(), 65535, "written whole, its length its own"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_output_past_the_largest_flow_is_refused() {
        let mut o = Out { b: Vec::new(), ptrs: Vec::new(), texts: Vec::new() };
        assert!(o.room(100).is_ok());
        assert!(o.room(MAX).is_err(), "a growth past the largest flow is refused");
        assert_eq!(o.b.len(), 100, "and the output is as it was");
    }

    #[test]
    fn the_dic_finds_every_name_of_many() {
        let keys: Vec<String> = (0..32).map(|i| format!("Param{i}")).collect();
        let ps: Vec<(String, Param)> =
            keys.iter().enumerate().map(|(i, k)| (k.clone(), Param::Int(i32::try_from(i).unwrap()))).collect();
        let mut o = Out { b: vec![0; 8], ptrs: Vec::new(), texts: Vec::new() };
        let at = write_container(&mut o, &ps).ok().unwrap();
        for (slot, s) in std::mem::take(&mut o.texts) {
            let t = o.room(2 + s.len() + 1).ok().unwrap();
            w16(&mut o.b, t, u16_of(s.len()));
            o.b[t + 2..t + 2 + s.len()].copy_from_slice(&s);
            w64(&mut o.b, slot, t as u64);
        }
        let got = params(&o.b, at);
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(got[k], P::I(i32::try_from(i).unwrap()), "{k} by its name");
        }
    }
}
