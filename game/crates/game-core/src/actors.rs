//! The game's live actors: which exist, their type, place and life, as host code and the mod API's `longshot/actors`
//! see them; and the mods' writes to them and lit bombs. What is known of the game's actors and how:
//! docs/dev/reference/actors.md. In short:
//!
//! - Every actor Link meets is a GameActor (the class the game registers by that name; Link is one too), and each
//!   frame the game calls one GameActor method per actor (f_82c3d740) on its job threads. The hook site
//!   `actors.update`, at that method's entry, records each actor it sees in a lock-free set ([`on_actors_update`]: no
//!   call into anything).
//! - At the acquire phase (main thread) [`poll`] turns what was recorded into the list: an actor seen for the first
//!   time is spawned; one not seen for [`GONE_FRAMES`] frames that saw actors (or whose class is no longer GameActor)
//!   is removed; one whose life went from above 0 to 0 died. Another actor at a known address (its components or life
//!   component others, its type or file another or readable for the first time, or dead and alive again) is the old
//!   one removed and a new one spawned, with a new generation. The game's own creation and deletion of actors were not
//!   found as hook sites, so spawned and removed are what the frames show, not the game's own moments (an actor the
//!   game stops updating, frozen out of range, is removed, and spawns again when it is updated). The events are fired
//!   once the list is whole: removed first, then spawned, then died, then the liftables' changes.
//! - The type is the name of the actor's resource (its life component's, its LifeParam's: "Player", "Enemy_Octorok",
//!   "Pot" for a pot of any file); an actor with no life component (most of a map's) has its actor file's name
//!   instead. The file's name is every actor's own too ("Obj_Pot_A_01": what a spawn asks for), read once an actor
//!   (again only when its pointer changes): what tells apart the actors of one type. Its position is the three floats
//!   at +0x31c (metres), its life and maximum its life component's (where the event query QueryActorLife reads them).
//! - Its rotation, scale, velocity (its main rigid body's), ground (its character controller's), shown (its model's),
//!   and its liftable component's state and lifter, each where the game's own queries read them
//!   ([`crate::layout::actors`]); the liftable's changes are the poll's lifted, thrown and dropped.
//!
//! Reads are bounded and checked (a name a word, a position finite and within 1e6 m, a rotation a rotation, every
//! pointer followed 8-aligned), since a deleted or half-built actor's memory may be read: never a crash, at worst a
//! value one frame late. Nothing runs while nothing watches: the site is off and nothing is read until
//! [`watch`]`(true)`.
//!
//! **Writes** ([`writes`]) are never made from the main thread: the actor's own update runs on the game's job threads
//! through the acquire phase, so a store from there would race it. The main thread queues the frame's writes and
//! publishes them as one table, `actors.writes`; the site `actors.write`, at the entry of GameActor's per-frame method,
//! looks the actor up in it and makes the write there, on the thread about to update it ([`site_writes`]). **Lights**
//! ([`light`]): a bomb's fuse lit by its own behaviour tree, answered through the table `actors.lights`
//! ([`site_lights`]).
//!
//! The main thread's state (the list, the queued writes, the lights) lives in one [`MainCell`]: a function that needs
//! it takes `&MainThread`. A sink of [`poll`]'s events is called with no state borrowed, so it may call any of them.

mod lights;
mod list;
mod writes;
#[cfg(test)]
pub(crate) use writes::hold_hit_for_test;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use game_sites::{Handler, MainCell, MainThread, SiteCx, SiteId, chain};
use guest::GuestCtx;

use crate::call::{self, Caller, OwnThread};
use crate::layout::actors as layout;
use crate::layout::attach as bind_layout;
use crate::locations::Location;
use crate::mem::{self, Field};

use crate::lock;
pub use lights::{LIGHT_FRAMES, LIGHTS_MAX, LightEntry, LightTable, site_lights};
pub use list::{Actor, ActorList, ActorsSink, Behaviour, PollEvents};
pub use writes::{
    ActorWrite, Hit, Tickets, WRITE_FRAMES, WRITES_MAX, WriteCounts, WriteEntry, WriteKinds, WriteTable, WriteTarget,
    refuse_held_hit, site_writes,
};

/// Actors the list holds at once; more are counted and said once.
pub const ACTORS_MAX: usize = 1024;
/// Frames that saw actors without this one before it is removed.
pub const GONE_FRAMES: u32 = 3;
/// A type's or a file's name holds at most one byte fewer than this.
pub const NAME_MAX: usize = 64;
/// Verbs named at most (the game's own run below this).
pub const BSA_VERBS: u32 = 0x200;
/// A verb's name holds at most one byte fewer than this.
pub const VERB_NAME_MAX: usize = 48;

// ---- what this build provides ----

/// What this build provides of the actors (`game_actors_features`' bits, in the C's order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Features(u32);

impl Features {
    /// Nothing.
    pub const NONE: Self = Self(0);
    /// The list, spawned and removed: GameActor's method is in this build.
    pub const LIST: Self = Self(1 << 0);
    /// Life, maximum, died: the life component's layout is this build's.
    pub const LIFE: Self = Self(1 << 1);
    /// Life writes: the life component and the site.
    pub const WRITE_LIFE: Self = Self(1 << 2);
    /// Position writes: the character controller's method is in this build (and, for an actor without one, the rigid
    /// body's transform setter).
    pub const WRITE_POS: Self = Self(1 << 3);
    /// Rotation writes: the controller's rotation method.
    pub const WRITE_ROT: Self = Self(1 << 4);
    /// Velocity writes: the controller's or the rigid body's method.
    pub const WRITE_VEL: Self = Self(1 << 5);
    /// Shown writes: the model controller's byte, as OneShotSetModelVisible sets it.
    pub const WRITE_SHOWN: Self = Self(1 << 6);
    /// Lights: the query QueryShootableGetState is in this build.
    pub const LIGHT: Self = Self(1 << 7);
    /// Scripted hits: the internal damage registrar is in this build (with life).
    pub const DAMAGE: Self = Self(1 << 8);
    /// Target: the target component's layout is this build's (with the list).
    pub const TARGET: Self = Self(1 << 9);
    /// Behaviour: the game's query that names a verb is in this build.
    pub const BEHAVIOUR: Self = Self(1 << 10);
    /// Exact position writes: the actor's own direct set (`SeqOneShotSetPlayerPos`'s) is in this build.
    pub const WRITE_POS_EXACT: Self = Self(1 << 11);
    /// Sounds: the game's play by name is in this build (`crate::sounds`).
    pub const SOUND: Self = Self(1 << 12);

    /// The bits, as the C numbered them.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every feature of `other` is here.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether nothing is.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl core::ops::BitOr for Features {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for Features {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Whether this build has a function at the location.
fn has(at: Location) -> bool {
    at.func().is_some()
}

/// What this build provides (`game_actors_features`). Nothing without GameActor's per-frame method. Any thread.
#[must_use]
pub fn features() -> Features {
    if !has(Location::actors_update) {
        return Features::NONE;
    }
    let mut f = Features::LIST | Features::TARGET | Features::WRITE_SHOWN;
    // (the target component's layout is this build's, read with bounded reads; shown is a byte of the model
    // controller this build's GameActor has: no function)
    let life = has(Location::rules_lifeApply);
    if life {
        f |= Features::LIFE | Features::WRITE_LIFE;
        if has(Location::actors_registerDamage) {
            f |= Features::DAMAGE;
        }
    }
    if has(Location::actors_cctChangePosition) {
        f |= Features::WRITE_POS;
    }
    if has(Location::actors_setPositionDirect) {
        f |= Features::WRITE_POS_EXACT;
    }
    if has(Location::actors_shootableState) {
        f |= Features::LIGHT;
    }
    if has(Location::actors_cctChangeRotation) {
        f |= Features::WRITE_ROT;
    }
    if has(Location::actors_cctSetVelocity) || has(Location::actors_bodySetVelocity) {
        f |= Features::WRITE_VEL;
    }
    if has(Location::actors_bsaVerbName) {
        f |= Features::BEHAVIOUR;
    }
    if has(Location::actors_soundPlay) {
        f |= Features::SOUND;
    }
    f
}

// ---- handles and the liftable's states ----

/// An actor of the list, by its handle: its slot (from 1) and that slot's use. Never the actor's address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Handle {
    /// The slot, from 1.
    pub id: u32,
    /// The slot's use: never given twice.
    pub generation: u32,
}

/// An actor named by its address and the game's serial for it (the host's own: never handed to a script).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActorRef {
    /// Its guest address.
    pub address: u64,
    /// The game's serial for it ([`crate::layout::actors::SERIAL`]).
    pub serial: u32,
}

/// What a liftable actor is doing, in Longshot's own words and order (modapi/schema/types.toml's LiftState).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lift {
    /// Free (also every state number the table has not: a component setting up, or not active).
    #[default]
    Free,
    /// Being lifted.
    Lifting,
    /// Carried.
    Carried,
    /// Thrown.
    Thrown,
    /// Dropped by the game (it fell).
    Fell,
    /// Being put down.
    PuttingDown,
    /// Put down.
    PutDown,
    /// Being put away.
    PuttingAway,
    /// Put away.
    PutAway,
}

/// The liftable component's state numbers, each mapped to Longshot's: keyed by the game's number, listed in
/// Longshot's order (docs/dev/reference/actors.md#lifting-and-throwing).
const LIFTS: [(u32, Lift); 8] = [
    (2, Lift::Lifting),
    (3, Lift::Carried),
    (6, Lift::Thrown),
    (7, Lift::Fell),
    (4, Lift::PuttingDown),
    (5, Lift::PutDown),
    (8, Lift::PuttingAway),
    (9, Lift::PutAway),
];

impl Lift {
    /// The lift of the component's state number (`game_lift_of`): [`Lift::Free`] for a number the table has not.
    #[must_use]
    pub fn of_game(state: u32) -> Self {
        LIFTS.iter().find(|(g, _)| *g == state).map_or(Lift::Free, |(_, l)| *l)
    }

    /// The component's state number of a lift (`game_lift_value`), `None` for [`Lift::Free`] (it has several).
    #[must_use]
    pub fn game_value(self) -> Option<u32> {
        LIFTS.iter().find(|(_, l)| *l == self).map(|(g, _)| *g)
    }

    /// Bound to its lifter: lifting, carried, being put down or away (QueryLiftableIsBindState's).
    #[must_use]
    pub const fn is_bound(self) -> bool {
        matches!(self, Lift::Lifting | Lift::Carried | Lift::PuttingDown | Lift::PuttingAway)
    }
}

// ---- bounded reads of the game's records ----

/// The pointer field at `base + off`, when it is one host code may follow: readable (no wrap past 2^64), not null,
/// and 8-aligned, as every pointer the game keeps in these records is (a torn one is anything). Every field read
/// through it goes through the bounded reads too, so no offset added to it can wrap.
pub(crate) fn ptr_at(base: u64, off: u64) -> Option<u64> {
    mem::read_ptr(base, off).filter(|p| p & 7 == 0)
}

/// [`ptr_at`] of a pointer field.
pub(crate) fn ptr(base: u64, field: Field<u64>) -> Option<u64> {
    ptr_at(base, field.offset())
}

/// `N` floats of a field (at most 16), read as bytes in one copy (unaligned, as the C's memcpy).
pub(crate) fn floats<const N: usize>(base: u64, field: Field<[f32; N]>) -> Option<[f32; N]> {
    let mut buf = [0u8; 64];
    let b = &mut buf[..N * 4];
    if !mem::read_bytes(base, field.offset(), b) {
        return None;
    }
    Some(core::array::from_fn(|i| f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]])))
}

/// Floats as their little-endian bytes into `out` (which holds at least `v.len() * 4`).
pub(crate) fn put_floats(out: &mut [u8], v: &[f32]) {
    for (i, f) in v.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&f.to_le_bytes());
    }
}

/// Every value finite and within `limit` either side of 0.
pub(crate) fn finite_within(v: &[f32], limit: f32) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() <= limit)
}

/// A 3x3 by rows whose columns are of unit length and at right angles (within 1e-2): a rotation, not a torn record.
#[must_use]
pub fn is_rotation(m: &[f32; 9]) -> bool {
    if !finite_within(m, 2.0) {
        return false;
    }
    for i in 0..3 {
        for j in i..3 {
            let d = m[i] * m[j] + m[3 + i] * m[3 + j] + m[6 + i] * m[6 + j];
            let want = if i == j { 1.0 } else { 0.0 };
            if (d - want).abs() > 1e-2 {
                return false;
            }
        }
    }
    true
}

/// Whether `actor`'s class is GameActor (its first word is the vtable `actors.vtable` names; a build that names none
/// has no GameActor).
pub(crate) fn has_actor_vtable(actor: u64) -> bool {
    let vtable = Location::actors_vtable.addr();
    vtable != 0 && layout::VTABLE.read(actor) == Some(vtable)
}

/// A GameActor at an 8-aligned address, not null.
pub(crate) fn is_game_actor(actor: u64) -> bool {
    actor != 0 && actor & 7 == 0 && has_actor_vtable(actor)
}

/// The actor an actor link (`{ class, handle, id }`) names now, `None` when empty, stale, being deleted, or
/// unreadable: an id, the handle's the same, an actor there, and that actor not being deleted (its state not 7 to 11).
/// The game's own lock-free test; bounded reads, any thread. (This is host/game/rules.c's `game_link_actor`: also
/// `crate::rules`'s.)
#[must_use]
pub fn link_actor(link: u64) -> Option<u64> {
    if link == 0 {
        return None;
    }
    let id = layout::LINK_ID.read(link).filter(|&id| id != u32::MAX)?;
    let handle = layout::LINK_HANDLE.read_ptr(link)?;
    if layout::HANDLE_ID.read(handle)? != id {
        return None;
    }
    let actor = layout::HANDLE_ACTOR.read_ptr(handle)?;
    let state = layout::STATE.read(actor)?;
    if (layout::STATE_TEARDOWN_FIRST..=layout::STATE_TEARDOWN_LAST).contains(&state) {
        return None;
    }
    Some(actor)
}

/// The actor a checked link names now (`game_checked_link_actor`): the link's actor whose serial is the one the link
/// keeps, `None` otherwise. Bounded reads: any thread.
#[must_use]
pub fn checked_link_actor(link: u64) -> Option<ActorRef> {
    if link == 0 {
        return None;
    }
    let kept = layout::CHECKED_LINK_SERIAL.read(link)?;
    // (the link at +8: its sum checked first, so it never wraps)
    mem::at(link, layout::CHECKED_LINK_LINK, layout::LINK_SIZE)?;
    let address = link_actor(link + layout::CHECKED_LINK_LINK)?;
    let serial = layout::SERIAL.read(address)?;
    (serial == kept).then_some(ActorRef { address, serial })
}

/// The liftable's lifter: the actor and its serial.
fn lifter_of(components: u64) -> Option<ActorRef> {
    let l = ptr(components, layout::LIFTABLE)?;
    mem::at(l, layout::LIFTABLE_LIFTER, layout::CHECKED_LINK_SIZE)?;
    checked_link_actor(l + layout::LIFTABLE_LIFTER)
}

/// The target component's slot 0, while its byte says it holds one (the game's own queries' test).
fn target_of(components: u64) -> Option<ActorRef> {
    let t = ptr(components, layout::TARGET)?;
    if layout::TARGET_SLOT_STATE.read(t)? != layout::TARGET_SLOT_SET {
        return None;
    }
    mem::at(t, layout::TARGET_SLOTS, layout::CHECKED_LINK_SIZE)?;
    checked_link_actor(t + layout::TARGET_SLOTS)
}

/// The BSA component's action's verb (slot 0's).
fn verb_of(components: u64) -> Option<u32> {
    let bsa = ptr(components, layout::BSA)?;
    let action = ptr(bsa, layout::BSA_SLOT)?;
    let verb = layout::BSA_VERB.read(action)?;
    if verb == layout::BSA_VERB_INNER { layout::BSA_VERB_INNER_AT.read(action) } else { Some(verb) }
}

/// The liftable component's state, and, when thrown, the velocity it was thrown with (all 0 when not readable).
fn liftable_of(components: u64) -> Option<(Lift, [f32; 3])> {
    let l = ptr(components, layout::LIFTABLE)?;
    let active = layout::LIFTABLE_ACTIVE.read(l)?;
    let state = layout::LIFTABLE_STATE.read(l)?;
    if active & 1 == 0 {
        return Some((Lift::Free, [0.0; 3]));
    }
    let lift = Lift::of_game(state);
    let thrown = if lift == Lift::Thrown {
        floats(l, layout::LIFTABLE_THROWN).filter(|v| finite_within(v, 1e4)).unwrap_or([0.0; 3])
    } else {
        [0.0; 3]
    };
    Some((lift, thrown))
}

/// Whether the actor has something in its hands, lifting or carrying it (QueryLifterIsStateBindWithLiftable). Bounded
/// reads: any thread.
#[must_use]
pub fn carries(actor: u64) -> bool {
    lifter(actor).and_then(|l| layout::LIFTER_STATE.read(l)).is_some_and(|s| layout::LIFTER_HOLDS.contains(&s))
}

/// Whether what the actor carries goes back in the bag when put away: a Bombchu, not a pot
/// (QueryLifterIsEnableRequestPuttingAway, but as it is lifted too). Bounded reads: any thread.
#[must_use]
pub fn carries_from_bag(actor: u64) -> bool {
    carries(actor)
        && lifter(actor)
            .filter(|&l| mem::at(l, layout::LIFTER_LIFTABLE, layout::CHECKED_LINK_SIZE).is_some())
            .and_then(|l| checked_link_actor(l + layout::LIFTER_LIFTABLE))
            .and_then(|a| ptr(ptr(a.address, layout::COMPONENTS)?, layout::LIFTABLE))
            .and_then(|l| layout::LIFTABLE_PUTS_AWAY.read(l))
            .is_some_and(|b| b & 1 != 0)
}

fn lifter(actor: u64) -> Option<u64> {
    ptr(ptr(actor, layout::COMPONENTS)?, layout::LIFTER)
}

/// Whether the game holds the actor now (`game_actor_held`): its liftable bound to its lifter (lifting, carried, being
/// put down or away), or its ModelBind bound to a parent ([`crate::attach`]: the game's own bind, or a mod's
/// attach). Bounded reads: any thread. A despawn refuses such an actor.
#[must_use]
pub fn held(actor: u64) -> bool {
    let Some(components) = ptr(actor, layout::COMPONENTS).filter(|_| actor != 0) else { return false };
    if liftable_of(components).is_some_and(|(l, _)| l.is_bound()) {
        return true;
    }
    let Some(mb) = ptr(components, bind_layout::MODELBIND) else { return false };
    let class = Location::attach_modelBindVtable.addr();
    class != 0
        && bind_layout::MODELBIND_VTABLE.read(mb) == Some(class)
        && bind_layout::MODELBIND_ID.read(mb).is_some_and(|id| id != u32::MAX)
}

/// The controller's ground state (QueryPhysicsCctIsOnGround's reads).
fn ground_of(controller: u64) -> Option<bool> {
    let st = ptr(controller, layout::CCT_STATE)?;
    let i = layout::CCT_STATE_INDEX.read(st)?;
    let at = if i < layout::CCT_STATE_RECORD_COUNT { 8 * u64::from(i) } else { 0 };
    let record = ptr_at(st, layout::CCT_STATE_RECORDS + at)?;
    Some(layout::CCT_RECORD_AIRBORNE.read(record)? == 0)
}

/// The actor's character controller (host/hos_main.c's controller chain), when its class has the function at `at` in
/// its vtable's `slot`. A build that names no such function has none.
pub(crate) fn controller_with(actor: u64, slot: u64, at: Location) -> Option<u64> {
    let f = at.addr();
    if f == 0 {
        return None;
    }
    let mut p = ptr(actor, layout::COMPONENTS)?;
    for off in layout::CONTROLLER_CHAIN {
        p = ptr_at(p, off)?;
    }
    let vtable = ptr_at(p, 0)?;
    (mem::read::<u64>(vtable, slot)? == f).then_some(p)
}

/// The character controller of an actor whose class moves it with the game's method (the position change at its
/// vtable's slot), `None` otherwise (`game_actor_controller`). Bounded reads: any thread.
#[must_use]
pub fn controller(actor: u64) -> Option<u64> {
    controller_with(actor, layout::CCT_CHANGE_POSITION_SLOT, Location::actors_cctChangePosition)
}

/// The actor's main rigid body (`game_actor_body`). Bounded reads: any thread.
#[must_use]
pub fn body(actor: u64) -> Option<u64> {
    let components = ptr(actor, layout::COMPONENTS)?;
    let physics = ptr(components, layout::PHYSICS)?;
    let bodies = ptr(physics, layout::PHYSICS_BODIES)?;
    ptr(bodies, layout::BODIES_MAIN)
}

/// The actor's model controller (`game_actor_model`). Bounded reads: any thread.
#[must_use]
pub fn model(actor: u64) -> Option<u64> {
    let components = ptr(actor, layout::COMPONENTS)?;
    ptr(components, layout::MODEL)
}

/// The actor's life now, as its life component holds it (the value a life write sets; the game copies Link's into
/// the flag PlayerStatus.Life each frame): `None` when the actor is not a GameActor or its life component cannot be
/// read (`game_actor_life_now`). Bounded reads, any thread, nothing written.
#[must_use]
pub fn life_now(actor: u64) -> Option<i32> {
    if !is_game_actor(actor) {
        return None;
    }
    let components = ptr(actor, layout::COMPONENTS)?;
    let life = ptr(components, layout::LIFE_COMPONENT)?;
    let at = ptr(life, layout::LIFE_CURRENT)?;
    layout::LIFE_PARAM_VALUE.read(at)
}

/// The actor's most life, as its life component holds it (Link's: his heart containers, which the game copies into the
/// flag PlayerStatus.MaxLife each frame, as it does his life): `None` as for [`life_now`]. Bounded reads, any thread.
#[must_use]
pub fn max_life_now(actor: u64) -> Option<i32> {
    max_life_at(actor).and_then(|at| layout::LIFE_PARAM_VALUE.read(at))
}

/// Sets the actor's most life in its life component (Link's heart containers, with the flag: a write of the flag alone
/// is put back by the game's copy of this). Main thread: the game writes it only when a heart is given, as Link's magic
/// record is written from there. Whether it was written.
pub fn set_max_life(actor: u64, value: i32) -> bool {
    let Some(at) = max_life_at(actor) else { return false };
    let Some(addr) = layout::LIFE_PARAM_VALUE.addr(at) else { return false };
    if value < 1 || !mem::write::<i32>(addr, 0, value) {
        return false;
    }
    host_sys::mem::mark(addr, 4);
    true
}

/// Sets the actor's life in its life component, as it was before a mod's write is undone (the flag
/// PlayerStatus.Life follows it: the game copies the component into the flag each frame). Main thread. Whether it was
/// written; below 0 is refused. (Above his most life too is the caller's to keep from: an undo puts life back before
/// the hearts it was above.)
pub fn set_life(actor: u64, value: i32) -> bool {
    if value < 0 || !is_game_actor(actor) {
        return false;
    }
    let Some(addr) = ptr(actor, layout::COMPONENTS)
        .and_then(|c| ptr(c, layout::LIFE_COMPONENT))
        .and_then(|l| ptr(l, layout::LIFE_CURRENT))
        .and_then(|at| layout::LIFE_PARAM_VALUE.addr(at))
    else {
        return false;
    };
    if !mem::write::<i32>(addr, 0, value) {
        return false;
    }
    host_sys::mem::mark(addr, 4);
    true
}

/// The life component's parameter of the most life.
fn max_life_at(actor: u64) -> Option<u64> {
    if !is_game_actor(actor) {
        return None;
    }
    let components = ptr(actor, layout::COMPONENTS)?;
    let life = ptr(components, layout::LIFE_COMPONENT)?;
    ptr(life, layout::LIFE_MAX)
}

/// A name of letters, digits and `_` (an actor's type or file), as read: `None` for anything else, as a freed or torn
/// record's bytes would be, and for an empty or unended one.
fn word(bytes: &[u8]) -> Option<String> {
    let len = bytes.iter().position(|&b| b == 0)?;
    let name = &bytes[..len];
    (len > 0 && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| String::from_utf8_lossy(name).into_owned())
}

/// The life component's resource name ("Player", "Enemy_Octorok"), `None` when it cannot be read or is not a name.
/// (host/game/rules.c's `game_life_type` reads it so, with its hash: also `crate::rules`'s.)
fn life_type_name(component: u64) -> Option<String> {
    let resource = mem::read_ptr(component, layout::LIFE_RESOURCE.offset())?;
    let mut buf = [0u8; layout::RESOURCE_NAME_SIZE];
    if !mem::read_bytes(resource, layout::RESOURCE_NAME, &mut buf) {
        return None;
    }
    word(&buf)
}

// ---- the verbs' names: the game's own, asked of its query once a verb ----

/// What is known of a verb's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerbName {
    /// Not asked yet.
    Unasked,
    /// Named (kept for the run).
    Named(&'static str),
    /// The game names it nothing we keep.
    Nameless,
}

/// The verbs' names, asked once each (the acquire phase's main thread asks).
static VERBS: std::sync::Mutex<[VerbName; BSA_VERBS as usize]> =
    std::sync::Mutex::new([VerbName::Unasked; BSA_VERBS as usize]);

fn verbs() -> std::sync::MutexGuard<'static, [VerbName; BSA_VERBS as usize]> {
    lock(&VERBS)
}

/// The game's name of a BSA action's verb, asked of its own query (`actors.bsaVerbName`) once a verb and kept for the
/// run (`game_actor_verb_name`): `None` when this build has no such query, the verb is past [`BSA_VERBS`], the name is
/// not 1 to 47 printable characters, or no call is possible from this thread now (asked again later). From a guest
/// thread (the acquire phase's main thread): the query runs on its own stack.
#[must_use]
pub fn verb_name(verb: u32) -> Option<&'static str> {
    let sp = guest::own_thread_sp()?;
    verb_name_at(&mut OwnThread, sp, verb)
}

/// [`verb_name`] with the caller's context, whose stack pointer is `sp`: the query's node is put below it.
pub fn verb_name_at(caller: &mut impl Caller, sp: u64, verb: u32) -> Option<&'static str> {
    if verb >= BSA_VERBS || !has(Location::actors_bsaVerbName) {
        return None;
    }
    match verbs()[verb as usize] {
        VerbName::Named(n) => return Some(n),
        VerbName::Nameless => return None,
        VerbName::Unasked => {}
    }
    // (the query's node below the caller's stack: its +0x20 points at the verb's cell, its +0x28 at the answer's,
    // which the query sets to the name's text)
    let node = sp.checked_sub(layout::BELOW_STACK)? & !0xf;
    let verb_cell = node + layout::VERB_NODE_VERB_CELL as u64;
    let answer_cell = node + layout::VERB_NODE_ANSWER_CELL as u64;
    let mut cells = [0u8; layout::VERB_NODE_SIZE];
    cells[layout::VERB_NODE_VERB_PTR..][..8].copy_from_slice(&verb_cell.to_le_bytes());
    cells[layout::VERB_NODE_ANSWER_PTR..][..8].copy_from_slice(&answer_cell.to_le_bytes());
    cells[layout::VERB_NODE_VERB_CELL..][..4].copy_from_slice(&verb.to_le_bytes());
    if !mem::write_bytes(node, 0, &cells) {
        return None;
    }
    call::actors::verb_name(caller, node).ok()?;
    let mut name = Vec::with_capacity(VERB_NAME_MAX);
    let mut ok = false;
    if let Some(text) = mem::read_ptr(answer_cell, 0) {
        for i in 0..VERB_NAME_MAX as u64 {
            match mem::read::<u8>(text, i) {
                Some(0) => {
                    ok = !name.is_empty();
                    break;
                }
                Some(b @ 0x20..=0x7e) => name.push(b),
                _ => break,
            }
        }
    }
    let known = if ok {
        // (kept for the run: at most BSA_VERBS names of at most 47 bytes)
        VerbName::Named(Box::leak(String::from_utf8_lossy(&name).into_owned().into_boxed_str()))
    } else {
        VerbName::Nameless
    };
    verbs()[verb as usize] = known;
    match known {
        VerbName::Named(n) => Some(n),
        _ => None,
    }
}

// ---- rotations ----

/// Yaw, pitch and roll in degrees (docs/modding/actors.md#rotation): yaw about +y from +z toward +x, pitch up
/// from level, roll about the forward axis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Angles {
    /// About +y, from +z toward +x.
    pub yaw: f64,
    /// Up from level.
    pub pitch: f64,
    /// About the forward axis.
    pub roll: f64,
}

/// A rotation by yaw, pitch and roll (degrees) as the game's 3x3 by rows (`game_rotation_from_angles`):
/// R = Ry(yaw) Rx(-pitch) Rz(roll), whose third column, forward, is (sin yaw cos pitch, sin pitch, cos yaw cos pitch).
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "the game's matrix is of f32, made from f64 angles as the C")]
pub fn rotation_from_angles(yaw: f64, pitch: f64, roll: f64) -> [f32; 9] {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    let r = [
        cy * cr - sy * sp * sr,
        -cy * sr - sy * sp * cr,
        sy * cp,
        cp * sr,
        cp * cr,
        sp,
        -sy * cr - cy * sp * sr,
        sy * sr - cy * sp * cr,
        cy * cp,
    ];
    r.map(|v| v as f32)
}

/// An angle in degrees wrapped to -180 up to (not including) 180.
fn wrap180(d: f64) -> f64 {
    let d = (d + 180.0) % 360.0;
    (if d < 0.0 { d + 360.0 } else { d }) - 180.0
}

/// The yaw, pitch and roll of the game's 3x3 (`game_rotation_to_angles`), `None` when it is not a rotation. Straight
/// up or down there is no roll: it is 0 and the turn is all yaw.
#[must_use]
pub fn rotation_to_angles(m: &[f32; 9]) -> Option<Angles> {
    if !is_rotation(m) {
        return None;
    }
    let s = f64::from(m[5].clamp(-1.0, 1.0));
    let pitch = s.asin().to_degrees();
    if s.abs() > 0.9999 {
        return Some(Angles { yaw: wrap180(f64::from(-m[6]).atan2(f64::from(m[0])).to_degrees()), pitch, roll: 0.0 });
    }
    Some(Angles {
        yaw: wrap180(f64::from(m[2]).atan2(f64::from(m[8])).to_degrees()),
        pitch,
        roll: wrap180(f64::from(m[3]).atan2(f64::from(m[4])).to_degrees()),
    })
}

// ---- what the site records (on the game's job threads) ----

/// The record's slots in each set: a power of two, four times [`ACTORS_MAX`].
const SET_SLOTS: usize = 4096;
/// Slots an add probes before it gives up (and counts the frame as not whole).
const SET_PROBES: usize = 32;

/// What the site `actors.update` recorded: two sets of actor addresses, open addressing.
///
/// The site adds to the current set with a compare-and-swap (an actor seen twice in a frame is one entry); the poll
/// moves the sites to the other set and empties this one. A site that read the set's index just before the switch may
/// still add to the set being emptied: its actor is then in this poll or a later one, and an actor missing from one
/// frame is not removed for it ([`GONE_FRAMES`]). An add that finds no room is counted, and a poll that saw such an
/// add removes no actor for its misses.
pub struct SeenSets {
    sets: [[AtomicU64; SET_SLOTS]; 2],
    /// The set the sites add to (its low bit).
    current: AtomicU32,
    /// Adds that found no room since the last poll.
    overflowed: AtomicU32,
}

impl SeenSets {
    /// Two empty sets.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sets: [const { [const { AtomicU64::new(0) }; SET_SLOTS] }; 2],
            current: AtomicU32::new(0),
            overflowed: AtomicU32::new(0),
        }
    }

    /// The first slot an address probes.
    fn slot_of(a: u64) -> usize {
        let mut a = a ^ (a >> 33);
        a = a.wrapping_mul(0xff51_afd7_ed55_8ccd);
        a ^= a >> 33;
        (a as usize) & (SET_SLOTS - 1)
    }

    /// Records an actor the site saw (0 is none). Lock-free: a load, at most one compare-and-swap a probe.
    pub fn record(&self, actor: u64) {
        if actor == 0 {
            return;
        }
        let set = &self.sets[(self.current.load(Ordering::Acquire) & 1) as usize];
        let mut i = Self::slot_of(actor);
        for _ in 0..SET_PROBES {
            let seen = set[i].load(Ordering::Relaxed);
            if seen == actor {
                return;
            }
            if seen == 0 {
                match set[i].compare_exchange(0, actor, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => return,
                    Err(now) if now == actor => return,
                    // (another actor took the slot first: probe on)
                    Err(_) => {}
                }
            }
            i = (i + 1) & (SET_SLOTS - 1);
        }
        self.overflowed.fetch_add(1, Ordering::Relaxed);
    }

    /// Moves the sites to the other set and empties this one into `out` (appended): whether it was whole (no add
    /// found no room since the last take).
    pub fn take(&self, out: &mut Vec<u64>) -> bool {
        let was = self.current.fetch_xor(1, Ordering::AcqRel) & 1;
        for cell in &self.sets[was as usize] {
            let a = cell.swap(0, Ordering::Relaxed);
            if a != 0 {
                out.push(a);
            }
        }
        self.overflowed.swap(0, Ordering::Relaxed) == 0
    }

    /// Both sets emptied, and the count of adds that found no room (the watch's start: no site runs then).
    pub fn clear(&self) {
        for set in &self.sets {
            for cell in set {
                cell.store(0, Ordering::Relaxed);
            }
        }
        self.overflowed.store(0, Ordering::Relaxed);
    }
}

impl Default for SeenSets {
    fn default() -> Self {
        Self::new()
    }
}

/// The site's record.
static SEEN: SeenSets = SeenSets::new();
/// Whether the site and the poll are on.
static WATCHING: AtomicBool = AtomicBool::new(false);

/// What the site `actors.update` does with its registers: x0 is the actor about to be updated, recorded.
pub fn record_update(seen: &SeenSets, g: &GuestCtx<'_>) {
    seen.record(g.x(0));
}

/// The site `actors.update` (GameActor's per-frame method's entry), while something watches: records the actor.
pub(crate) fn on_actors_update(cx: &mut SiteCx<'_, '_>) -> i32 {
    record_update(&SEEN, cx.guest());
    0
}

/// The site `actors.update` as a fake game reaches it (the feature `fake`: `Longshot.exe mod test`'s game, whose actors
/// no lifted code updates): `actor` about to be updated, recorded while the list is watched, as the site's handler
/// records it.
#[cfg(feature = "fake")]
pub fn fake_update(actor: u64) {
    if watching() {
        SEEN.record(actor);
    }
}

/// The site `actors.write` as a fake game reaches it (the feature `fake`): the frame's published writes for `actor`
/// (with `only`, just those of exactly those kinds) handed to `made`, the fake game's way of making each (`false`:
/// dropped).
#[cfg(feature = "fake")]
pub fn fake_writes(actor: u64, only: Option<WriteKinds>, made: &mut dyn FnMut(&WriteEntry) -> bool) {
    let Some(id) = game_sites::TableId::by_name(writes::TABLE) else { return };
    game_sites::rules::with_published::<WriteTable, _>(id, |t| {
        if let Some(t) = t {
            writes::fake_site_writes(t, actor, only, made);
        }
    });
}

/// The site `actors.update`, found once (`None`: this host has none, and the list stays empty).
fn update_site() -> Option<SiteId> {
    static SITE: OnceLock<Option<SiteId>> = OnceLock::new();
    *SITE.get_or_init(|| SiteId::by_name("actors.update"))
}

// ---- the main thread's state ----

/// Everything the main thread keeps of the actors.
struct State {
    list: ActorList,
    writes: writes::WriteQueue,
    lights: lights::Lights,
}

/// The pending writes' tickets, shared with the site `actors.write`.
static TICKETS: Tickets = Tickets::new();

static STATE: MainCell<State> = MainCell::new(State {
    list: ActorList::new(),
    writes: writes::WriteQueue::new(&TICKETS),
    lights: lights::Lights::new(),
});

/// Publishes a data rule's table (`None`: the rule off): `false` when this host has no table of that name.
pub(crate) fn publish_rule<T: Send + Sync + 'static>(name: &str, table: Option<Box<T>>) -> bool {
    match game_sites::TableId::by_name(name) {
        Some(id) => {
            game_sites::rules::publish(id, table);
            true
        }
        None => false,
    }
}

/// Turns the site and the poll on or off (`game_actors_watch`). Off, the list is emptied (no events), and the next on
/// starts from nothing, so each actor live then is spawned again.
pub fn watch(main: &MainThread, on: bool) {
    if on == WATCHING.load(Ordering::Relaxed) {
        return;
    }
    let site = update_site();
    if on {
        SEEN.clear();
        WATCHING.store(true, Ordering::Release);
        if let Some(site) = site
            && let Err(e) = chain::set_owner(site, Some(Handler::Fn(on_actors_update)))
        {
            host_sys::log::warn(&format!("actors: the list is not watched: {e}"));
        }
    } else {
        if let Some(site) = site {
            let _ = chain::set_owner(site, None);
        }
        WATCHING.store(false, Ordering::Release);
        STATE.borrow(main).list.clear();
    }
}

/// Whether the site and the poll are on (`game_actors_watching`). Any thread.
#[must_use]
pub fn watching() -> bool {
    WATCHING.load(Ordering::Acquire)
}

/// What the site recorded since the last poll, made into the list (`game_actors_poll`; the acquire phase). `frame`:
/// the game frame's number, kept as each new actor's first frame. The sink hears of the poll's events once the list
/// is whole, with nothing borrowed: it may ask the list (this poll's) through this module.
pub fn poll(main: &MainThread, sink: &mut dyn ActorsSink, frame: i64) {
    if !watching() {
        return;
    }
    let events = STATE.borrow(main).list.poll(&SEEN, features(), frame);
    events.fire(sink);
}

/// How many actors the list holds (`game_actors_count`).
#[must_use]
pub fn count(main: &MainThread) -> usize {
    STATE.borrow(main).list.count()
}

/// The `i`-th actor of the list, in the order they were first seen (`game_actors_at`).
#[must_use]
pub fn at(main: &MainThread, i: usize) -> Option<Actor> {
    STATE.borrow(main).list.at(i).cloned()
}

/// The actor of that handle while it is in the list (`game_actors_find`).
#[must_use]
pub fn find(main: &MainThread, handle: Handle) -> Option<Actor> {
    STATE.borrow(main).list.find(handle).cloned()
}

/// The listed actor whose life component that is, as the last poll read it (`game_actors_by_life`): a hit names the
/// component.
#[must_use]
pub fn by_life(main: &MainThread, life_component: u64) -> Option<Actor> {
    STATE.borrow(main).list.by_life(life_component).cloned()
}

/// The listed actor at this address with this serial (a serial of 0 matches any) (`game_actors_by_address`): a hit's
/// source and owner, a lifter, a target.
#[must_use]
pub fn by_address(main: &MainThread, address: u64, serial: u32) -> Option<Actor> {
    STATE.borrow(main).list.by_address(address, serial).cloned()
}

/// Whether the listed actor can take that write now (`game_actor_can_write`): see [`ActorList::can_write`].
#[must_use]
pub fn can_write(main: &MainThread, handle: Handle, what: WriteKinds) -> bool {
    STATE.borrow(main).list.can_write(handle, what, features())
}

/// The frame's writes (`game_actors_writes`; the acquire phase, after the mods' update): each resolved to its actor
/// now, merged with that actor's write still pending (a later write of the same actor's field wins; one a published
/// table holds is taken back from it first, and one an actor's update took is left to it, the later write getting a
/// ticket of its own), and published for the actors' next updates. None given and nothing pending: nothing is done (the site stays one load). How many were
/// queued.
pub fn writes(main: &MainThread, w: &[ActorWrite]) -> usize {
    let features = features();
    let mut guard = STATE.borrow(main);
    let st = &mut *guard;
    st.writes.writes(&st.list, features, w, &mut |t| publish_rule(writes::TABLE, t))
}

/// Takes back the hits tagged `tag` still waiting in the table (`player.kill`'s, when its mod stops), and no other
/// hit: see [`writes::WriteQueue::cancel_hits`]. The count taken back.
pub fn cancel_hits(main: &MainThread, tag: u32) -> usize {
    STATE.borrow(main).writes.cancel_hits(tag)
}

/// The table's slots the next [`writes`] can give new writes (`game_actors_writes_room`): every slot free, or done and
/// about to be reaped. A caller that answered true for a write never sees it dropped for want of room: it refuses the
/// write at its call past this.
#[must_use]
pub fn writes_room(main: &MainThread) -> usize {
    STATE.borrow(main).writes.room()
}

/// Writes made and dropped since the start (`game_actors_writes_counts`).
#[must_use]
pub fn writes_counts(main: &MainThread) -> WriteCounts {
    STATE.borrow(main).writes.counts()
}

/// Whether the listed actor can be lit now (`game_actor_can_light`): a GameActor with a Shootable component (bombs;
/// the query is in their trees).
#[must_use]
pub fn can_light(main: &MainThread, handle: Handle) -> bool {
    STATE.borrow(main).list.can_light(handle, features())
}

/// Lights it (`game_actors_light`): answered lit from the next frame for [`LIGHT_FRAMES`] frames (again: from now).
/// `false` when it cannot be lit or [`LIGHTS_MAX`] are lit.
pub fn light(main: &MainThread, handle: Handle) -> bool {
    let features = features();
    let mut guard = STATE.borrow(main);
    let st = &mut *guard;
    st.lights.light(&st.list, handle, features)
}

/// Once a frame after the mods' update (`game_actors_lights_frame`): publishes the lights queued, ages them, takes
/// the table back when the last is done. Nothing lit: nothing done.
pub fn lights_frame(main: &MainThread) {
    STATE.borrow(main).lights.frame(&mut |t| publish_rule(lights::TABLE, t));
}

#[cfg(test)]
pub(crate) mod testing {
    //! A made-up world of GameActors in the stand-in host's memory, for this module's tests and its neighbours'.

    use host_sys::fake;

    use super::layout;
    use crate::locations::{Location, fake as locations};

    /// The actors' region: each actor a page of it.
    pub const ACTORS: u64 = 0x8000_0000;
    /// The life components' region: each one two pages of it.
    pub const LIVES: u64 = 0x8100_0000;
    /// Other records (resources, file names, controllers).
    pub const MISC: u64 = 0x8200_0000;
    /// GameActor's vtable (a number: never read).
    pub const VTABLE: u64 = 0x8f00_0000;

    /// The `k`-th actor's address.
    pub const fn actor(k: u64) -> u64 {
        ACTORS + k * 0x1000
    }

    /// The `k`-th actor's components (inside its page).
    pub const fn components(k: u64) -> u64 {
        actor(k) + 0x800
    }

    /// The `k`-th life component.
    pub const fn life(k: u64) -> u64 {
        LIVES + k * 0x2000
    }

    /// An empty world: memory mapped, GameActor's vtable and update named, and the life apply (so life is read).
    pub fn world() {
        fake::reset();
        locations::reset();
        fake::map(ACTORS, 0x10_0000);
        fake::map(LIVES, 0x20_0000);
        fake::map(MISC, 0x10_0000);
        locations::set(Location::actors_vtable, VTABLE);
        for (at, f) in [(Location::actors_update, 0x8e00_0000), (Location::rules_lifeApply, 0x8e00_1000)] {
            locations::set(at, f);
            fake::add_function(f, |_| host_sys::call::CallResult::default());
        }
    }

    /// The `k`-th actor made a GameActor with its components and the serial `serial`.
    pub fn put_actor(k: u64, serial: u32) {
        fake::write_u64(actor(k), VTABLE);
        fake::write_u64(actor(k) + layout::COMPONENTS.offset(), components(k));
        fake::write_u32(actor(k) + layout::SERIAL.offset(), serial);
    }

    /// The `k`-th actor given its life component, named `name`, with that life and maximum.
    pub fn put_life(k: u64, name: &str, value: i32, max: i32) {
        let lc = life(k);
        fake::write_u64(components(k) + layout::LIFE_COMPONENT.offset(), lc);
        let resource = MISC + k * 0x100;
        fake::write_u64(lc + layout::LIFE_RESOURCE.offset(), resource);
        let mut n = [0u8; 64];
        n[..name.len()].copy_from_slice(name.as_bytes());
        fake::write(resource + layout::RESOURCE_NAME, &n);
        // (the parameters: inside the life component's own pages, past its fields)
        let cur = lc + 0x1d00;
        let mx = lc + 0x1d10;
        fake::write_u64(lc + layout::LIFE_CURRENT.offset(), cur);
        fake::write_u64(lc + layout::LIFE_MAX.offset(), mx);
        set_life(k, value);
        fake::write_u32(mx + 8, max.cast_unsigned());
    }

    /// The `k`-th actor's life set.
    pub fn set_life(k: u64, value: i32) {
        fake::write_u32(life(k) + 0x1d00 + 8, value.cast_unsigned());
    }

    /// The `k`-th actor's position set.
    pub fn put_pos(k: u64, pos: [f32; 3]) {
        let mut b = [0u8; 12];
        super::put_floats(&mut b, &pos);
        fake::write(actor(k) + layout::POS.offset(), &b);
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use host_sys::fake;

    #[test]
    fn the_record_keeps_each_actor_once_and_switches_sets() {
        let seen = Box::new(SeenSets::new());
        seen.record(0);
        seen.record(0x8000_1000);
        seen.record(0x8000_1000);
        seen.record(0x8000_2000);
        let mut out = Vec::new();
        assert!(seen.take(&mut out), "whole");
        out.sort_unstable();
        assert_eq!(out, [0x8000_1000, 0x8000_2000], "once each, 0 never");
        // the sites add to the other set now; the first one was emptied
        seen.record(0x8000_3000);
        let mut out = Vec::new();
        assert!(seen.take(&mut out));
        assert_eq!(out, [0x8000_3000]);
        let mut out = Vec::new();
        assert!(seen.take(&mut out));
        assert!(out.is_empty(), "each set emptied by its take");
    }

    #[test]
    fn a_full_probe_run_is_counted_and_makes_the_frame_not_whole() {
        let seen = Box::new(SeenSets::new());
        // more distinct actors than the set has slots: some find no room within their probes
        for i in 0..(SET_SLOTS as u64 + 100) {
            seen.record(0x1_0000_0000 + 8 * i);
        }
        let mut out = Vec::new();
        assert!(!seen.take(&mut out), "an add found no room");
        assert!(!out.is_empty() && out.len() <= SET_SLOTS);
        out.sort_unstable();
        out.dedup();
        assert!(out.len() <= SET_SLOTS, "each actor at most once");
        let mut out = Vec::new();
        assert!(seen.take(&mut out), "counted for that take only: the next is whole");
    }

    #[test]
    fn the_site_records_x0() {
        let seen = Box::new(SeenSets::new());
        let mut raw = guest::Ctx::zeroed();
        raw.x[0] = 0x8000_5000;
        record_update(&seen, &GuestCtx::new(&mut raw));
        let mut out = Vec::new();
        seen.take(&mut out);
        assert_eq!(out, [0x8000_5000]);
    }

    #[test]
    fn lifts_map_both_ways() {
        assert_eq!(Lift::of_game(6), Lift::Thrown);
        assert_eq!(Lift::of_game(0), Lift::Free);
        assert_eq!(Lift::of_game(10), Lift::Free);
        assert_eq!(Lift::PutAway.game_value(), Some(9));
        assert_eq!(Lift::Free.game_value(), None);
        for (g, l) in LIFTS {
            assert_eq!(Lift::of_game(g), l);
            assert_eq!(l.game_value(), Some(g));
        }
        assert!(Lift::Carried.is_bound() && Lift::PuttingAway.is_bound());
        assert!(!Lift::Thrown.is_bound() && !Lift::PutDown.is_bound());
    }

    #[test]
    fn rotations_go_and_come_back() {
        for (yaw, pitch, roll) in [(0.0, 0.0, 0.0), (90.0, 10.0, -20.0), (-135.0, -45.0, 170.0), (30.0, 60.0, 5.0)] {
            let m = rotation_from_angles(yaw, pitch, roll);
            assert!(is_rotation(&m));
            let a = rotation_to_angles(&m).expect("a rotation");
            let near = |x: f64, y: f64| (x - y).abs() < 1e-3;
            assert!(near(a.yaw, yaw) && near(a.pitch, pitch) && near(a.roll, roll), "{a:?}");
        }
        // forward is the third column
        let m = rotation_from_angles(90.0, 0.0, 0.0);
        assert!((m[2] - 1.0).abs() < 1e-6 && m[8].abs() < 1e-6);
        // straight up: no roll
        let a = rotation_to_angles(&rotation_from_angles(40.0, 90.0, 0.0)).unwrap();
        assert!((a.pitch - 90.0).abs() < 1e-3 && a.roll == 0.0 && (a.yaw - 40.0).abs() < 1e-2, "{a:?}");
        assert_eq!(rotation_to_angles(&[2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]), None, "a scaled matrix");
        assert_eq!(rotation_to_angles(&[f32::NAN; 9]), None);
        assert!((wrap180(190.0) + 170.0).abs() < 1e-9 && (wrap180(-190.0) - 170.0).abs() < 1e-9);
    }

    /// A checked link at `at` naming the `k`-th actor (its handle in MISC) with the serial `kept`.
    fn put_checked_link(at: u64, k: u64, id: u32, kept: u32) {
        let handle = MISC + 0x8000 + k * 0x100;
        fake::write_u32(at, kept);
        fake::write_u64(at + 8 + layout::LINK_HANDLE.offset(), handle);
        fake::write_u32(at + 8 + layout::LINK_ID.offset(), id);
        fake::write_u64(handle + layout::HANDLE_ACTOR.offset(), actor(k));
        fake::write_u32(handle + layout::HANDLE_ID.offset(), id);
    }

    #[test]
    fn a_checked_link_names_its_actor_only_with_the_same_serial() {
        world();
        put_actor(1, 77);
        fake::write_u32(actor(1) + layout::STATE.offset(), 4);
        let link = MISC + 0x4000;
        put_checked_link(link, 1, 5, 77);
        assert_eq!(checked_link_actor(link), Some(ActorRef { address: actor(1), serial: 77 }));
        fake::write_u32(link, 78);
        assert_eq!(checked_link_actor(link), None, "another actor in its memory now");
        fake::write_u32(link, 77);
        fake::write_u32(actor(1) + layout::STATE.offset(), 9);
        assert_eq!(checked_link_actor(link), None, "being torn down");
        fake::write_u32(actor(1) + layout::STATE.offset(), 4);
        fake::write_u32(link + 8 + layout::LINK_ID.offset(), u32::MAX);
        assert_eq!(checked_link_actor(link), None, "an empty link");
        assert_eq!(checked_link_actor(u64::MAX - 4), None, "a torn pointer never wraps");
    }

    #[test]
    fn a_liftable_bound_or_a_model_bind_bound_is_held() {
        world();
        put_actor(2, 1);
        assert!(!held(actor(2)));
        let l = MISC + 0x5000;
        fake::write_u64(components(2) + layout::LIFTABLE.offset(), l);
        fake::write(l + layout::LIFTABLE_ACTIVE.offset(), &[1]);
        fake::write_u32(l + layout::LIFTABLE_STATE.offset(), 3);
        assert!(held(actor(2)), "carried");
        fake::write(l + layout::LIFTABLE_ACTIVE.offset(), &[0]);
        assert!(!held(actor(2)), "not active: free");
        let mb = MISC + 0x6000;
        crate::locations::fake::set(Location::attach_modelBindVtable, 0x8f10_0000);
        fake::write_u64(components(2) + bind_layout::MODELBIND.offset(), mb);
        fake::write_u64(mb, 0x8f10_0000);
        fake::write_u32(mb + bind_layout::MODELBIND_ID.offset(), u32::MAX);
        assert!(!held(actor(2)), "nothing bound");
        fake::write_u32(mb + bind_layout::MODELBIND_ID.offset(), 12);
        assert!(held(actor(2)), "bound to a parent");
    }

    #[test]
    fn a_controller_is_one_whose_class_has_the_method() {
        world();
        put_actor(3, 1);
        // components -> physics -> +0x20 -> +0x10 -> +0x08: the controller, its vtable +0xe8 the method
        let (phys, a, b, cct, vt) = (MISC + 0x100, MISC + 0x200, MISC + 0x300, MISC + 0x400, MISC + 0x500);
        fake::write_u64(components(3) + 0x50, phys);
        fake::write_u64(phys + 0x20, a);
        fake::write_u64(a + 0x10, b);
        fake::write_u64(b + 0x08, cct);
        fake::write_u64(cct, vt);
        assert_eq!(controller(actor(3)), None, "this build names no such method: none, though the slot reads 0");
        crate::locations::fake::set(Location::actors_cctChangePosition, 0x8f20_0000);
        assert_eq!(controller(actor(3)), None, "another method there");
        fake::write_u64(vt + layout::CCT_CHANGE_POSITION_SLOT, 0x8f20_0000);
        assert_eq!(controller(actor(3)), Some(cct));
        fake::write_u64(b + 0x08, cct + 4);
        assert_eq!(controller(actor(3)), None, "a pointer not 8-aligned is not followed");
    }

    #[test]
    fn life_now_reads_the_component() {
        world();
        put_actor(4, 1);
        assert_eq!(life_now(actor(4)), None, "no life component");
        put_life(4, "Enemy_Octorok", 12, 16);
        assert_eq!(life_now(actor(4)), Some(12));
        fake::write_u64(actor(4), 0x1234);
        assert_eq!(life_now(actor(4)), None, "not a GameActor");
        assert_eq!(life_type_name(life(4)), Some("Enemy_Octorok".into()));
    }

    #[test]
    fn the_most_life_is_read_and_written_in_the_component() {
        world();
        put_actor(5, 1);
        assert_eq!(max_life_now(actor(5)), None, "no life component");
        assert!(!set_max_life(actor(5), 40));
        put_life(5, "Player", 12, 12);
        assert_eq!(max_life_now(actor(5)), Some(12));
        assert!(set_max_life(actor(5), 40));
        assert_eq!((max_life_now(actor(5)), life_now(actor(5))), (Some(40), Some(12)), "the life left as it was");
        assert!(!set_max_life(actor(5), 0), "no actor has a most life of 0");
        assert_eq!(max_life_now(actor(5)), Some(40));
    }

    #[test]
    fn a_name_is_a_word_or_nothing() {
        assert_eq!(word(b"Obj_Pot_A_01\0junk"), Some("Obj_Pot_A_01".into()));
        assert_eq!(word(b"\0"), None, "empty");
        assert_eq!(word(b"Pot A\0"), None, "a space");
        assert_eq!(word(b"Pot"), None, "no end within the bytes");
    }

    #[test]
    fn a_verb_is_named_once_by_the_games_query() {
        world();
        let query = 0x8e10_0000;
        crate::locations::fake::set(Location::actors_bsaVerbName, query);
        let sp = MISC + 0x9000;
        let text = MISC + 0xa000;
        fake::write(text, b"Wait\0");
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let c2 = calls.clone();
        fake::add_function(query, move |args| {
            c2.set(c2.get() + 1);
            let node = args[0];
            // (the query reads its verb through +0x20 and sets the answer's cell through +0x28)
            let verb_cell = u64::from_le_bytes(fake::read(node + 0x20, 8).try_into().unwrap());
            assert_eq!(fake::read(verb_cell, 4), 0x101u32.to_le_bytes());
            let answer_cell = u64::from_le_bytes(fake::read(node + 0x28, 8).try_into().unwrap());
            fake::write_u64(answer_cell, text);
            host_sys::call::CallResult::default()
        });
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        // (a verb no other test asks: the names are kept for the run, shared by every test thread)
        assert_eq!(verb_name_at(&mut g, sp, 0x101), Some("Wait"));
        assert_eq!(verb_name_at(&mut g, sp, 0x101), Some("Wait"), "kept");
        assert_eq!(calls.get(), 1, "asked once");
        assert_eq!(verb_name_at(&mut g, sp, BSA_VERBS), None, "past the verbs");
    }
}
