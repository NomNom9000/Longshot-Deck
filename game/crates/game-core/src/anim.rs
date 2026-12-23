//! Animations and faces: the mod API's `actors.animation`, `faceNames`, `play`, `expression`, `setAnimRate`,
//! `setAnimVar`, `setAnimationRules` and the `actors.animated` event. What was read of the game and how sure it is:
//! docs/dev/reference/actors.md#animations; the layout: [`crate::layout::anim`].
//!
//! **An actor's animations** play in the slots of its animation controller, each slot holding the name of the state
//! playing in it. Everything here is the controller's, reached from the actor ([`controller`]).
//!
//! **Where it runs.** Nothing is written from the main thread. The main thread keeps what the mods asked and publishes
//! three tables once a frame, when they change, each read on the game's job threads:
//!
//! - `actors.animRates` (by controller): the speeds held. The inline rule `actors.animAdvance`, at the entry of the
//!   controller's advance (after the game put every slot's speed back to 1 at the start of the actor's update, before
//!   the animations move), writes each held speed into its slot ([`site_advance`]);
//! - `actors.animOps` (by actor): the plays and variables asked, made once each by the inline rule `actors.animate`
//!   at the entry of the actor's own update ([`site_animate`]), as the game's own animation nodes ask;
//! - `actors.animRules`: the mods' rules over the game's own plays, read by the engine callback of the site
//!   `actors.animPlay`, the central play ([`on_play`]), which also notes each play for the `animated` event.
//!
//! With nothing asked, nothing is published and the rule sites are one relaxed load each; the play site's callback is
//! one relaxed load.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use game_sites::{MainCell, MainThread, SiteCx};
use guest::GuestCtx;

use crate::call;
use crate::locations::Location;

use crate::actors::{is_game_actor, ptr, ptr_at, publish_rule};
use crate::layout::actors as actor_layout;
use crate::layout::anim as layout;
use crate::lock;
use crate::mem;
use crate::note_ring::{Full, NoteCell, NoteRing};

/// Different names the engine keeps for the session, every mod's together.
pub const NAMES_MAX: usize = 1024;
/// Speeds held at once, every mod's together.
pub const RATES_MAX: usize = 256;
/// Plays and variables waiting for their actors' updates at once, every mod's together.
pub const OPS_MAX: usize = 128;
/// Rules over the game's plays, every mod's together.
pub const RULES_MAX: usize = 64;
/// The most a speed is held to.
pub const RATE_MAX: f32 = 16.0;
/// The most a cross-fade is, in game frames.
pub const BLEND_MAX: f32 = 600.0;
/// A name's bytes less one.
pub const NAME_MAX: usize = layout::NAME_MAX;
/// Frames an ask waits for its actor's update before it is dropped.
pub const OP_FRAMES: u64 = 4;
/// Plays noted between two takes, past which the oldest are lost.
pub const RING: u64 = crate::note_ring::RING;
/// Link's slots by their stable names: the body, the face, the voice and the mask.
pub const SLOT_BODY: u32 = 0;
/// See [`SLOT_BODY`].
pub const SLOT_FACE: u32 = 4;
/// See [`SLOT_BODY`].
pub const SLOT_VOICE: u32 = 6;
/// See [`SLOT_BODY`].
pub const SLOT_MASK: u32 = 8;
/// The slots of Link's controller.
pub const LINK_SLOTS: u32 = 9;
/// The face animations' names begin so in the game's data.
pub const FACE_PREFIX: &str = "Face";
const RATES: &str = "actors.animRates";
const OPS: &str = "actors.animOps";
const RULES: &str = "actors.animRules";

/// What this build offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// The controller's layout: the slots and the names read.
    pub read: bool,
    /// The central play's site: the plays read and the rules.
    pub hook: bool,
    /// The speed's site.
    pub rate: bool,
    /// The actors' own update site, where plays and variables are made.
    pub ask: bool,
}

/// What this build offers (`game_anim_features`). Any thread.
#[must_use]
pub fn features() -> Features {
    let build = host_sys::info::build_id() == layout::BUILD;
    Features {
        read: build,
        hook: build && game_sites::placed("actors.animPlay"),
        rate: build && game_sites::placed("actors.animAdvance"),
        ask: build && game_sites::placed("actors.animate"),
    }
}

/// Whether a name is one the API takes: 1 to 63 bytes of printable ASCII, no space.
#[must_use]
pub fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < NAME_MAX && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

// ---- reading an actor's controller ----

/// The animation controller of the actor, `None` when it has none or it cannot be read.
#[must_use]
pub fn controller(actor: u64) -> Option<u64> {
    let components = ptr(actor, actor_layout::COMPONENTS)?;
    let sequence = ptr(components, layout::COMPONENTS_ANIMATION)?;
    let info = ptr(sequence, layout::COMPONENT_INFO)?;
    ptr(info, layout::INFO_CONTROLLER)
}

/// The number of slots the controller has, `None` when it does not look like one.
fn slot_count(controller: u64) -> Option<u32> {
    layout::CONTROLLER_SLOT_COUNT
        .read(controller)
        .filter(|n| (1..=layout::SLOTS_MAX).contains(n))
        .map(i32::cast_unsigned)
}

/// The slot object of that slot of the controller, `None` when the slot is not there or empty.
fn slot_object(controller: u64, slot: u32) -> Option<u64> {
    if slot >= slot_count(controller)? {
        return None;
    }
    let records = ptr(controller, layout::CONTROLLER_SLOTS)?;
    ptr_at(records, u64::from(slot) * layout::SLOT_STRIDE)
}

/// A NUL-ended name at `at`: 1 to 63 bytes of printable ASCII, else `None`.
fn read_text(at: u64) -> Option<String> {
    let mut b = [0u8; NAME_MAX];
    // (a page at a time: a name may end just before an unmapped page)
    let first = ((0x1000 - (at & 0xfff)) as usize).min(NAME_MAX);
    if !mem::read_bytes(at, 0, &mut b[..first]) {
        return None;
    }
    if first < NAME_MAX && !b[..first].contains(&0) && !mem::read_bytes(at, first as u64, &mut b[first..]) {
        return None;
    }
    let n = b.iter().position(|&c| c == 0)?;
    let s = std::str::from_utf8(&b[..n]).ok()?;
    name_ok(s).then(|| s.to_owned())
}

/// The name a name holder holds: the holder is a pointer to a pointer to the text, as the game passes a name.
fn read_name(holder: u64) -> Option<String> {
    read_text(mem::read_ptr(holder, 0)?)
}

/// One slot of a controller as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotRead {
    /// Its index.
    pub slot: u32,
    /// The state playing in it, `None` while it has none.
    pub name: Option<String>,
    /// Its speed.
    pub rate: Option<f32>,
}

/// How many slots the actor's controller has.
#[must_use]
pub fn slot_total(actor: u64) -> Option<u32> {
    slot_count(controller(actor)?)
}

/// The slots of the actor's controller and what plays in each, `None` when it has none.
#[must_use]
pub fn slots(actor: u64) -> Option<Vec<SlotRead>> {
    let c = controller(actor)?;
    let n = slot_count(c)?;
    Some(
        (0..n)
            .map(|slot| {
                let object = slot_object(c, slot);
                SlotRead {
                    slot,
                    name: object.and_then(|o| layout::SLOT_NAME.read_ptr(o)).and_then(read_text),
                    rate: object.and_then(rate_read),
                }
            })
            .collect(),
    )
}

// ---- the names the engine keeps ----

/// The pool of names the engine keeps: each [`NAME_SLOT`] bytes, a holder (the pointer to the text, which the game
/// takes as the name's address) and the text.
struct Pool {
    base: u64,
    names: Vec<String>,
}

const NAME_SLOT: u64 = 8 + NAME_MAX as u64;
static POOL: Mutex<Pool> = Mutex::new(Pool { base: 0, names: Vec::new() });

/// Why a name is not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// Not 1 to 63 printable bytes.
    Invalid,
    /// [`NAMES_MAX`] others are kept already.
    Full,
    /// The system region has no room.
    NoMemory,
}

/// The name kept for the session, as the game takes one: the address of the holder of a pointer to its text. The same
/// name again is the same address; nothing frees it, so it outlives the animation of any slot it was played in.
pub fn intern(_main: &MainThread, name: &str) -> Result<u64, NameError> {
    if !name_ok(name) {
        return Err(NameError::Invalid);
    }
    let mut p = lock(&POOL);
    if let Some(i) = p.names.iter().position(|n| n == name) {
        return Ok(p.base + i as u64 * NAME_SLOT);
    }
    if p.names.len() >= NAMES_MAX {
        return Err(NameError::Full);
    }
    if p.base == 0 {
        p.base = host_sys::mem::sys_alloc(NAMES_MAX as u64 * NAME_SLOT, 16).ok_or(NameError::NoMemory)?;
    }
    let at = p.base + p.names.len() as u64 * NAME_SLOT;
    let mut text = [0u8; NAME_MAX];
    text[..name.len()].copy_from_slice(name.as_bytes());
    if !mem::write_bytes(at, 8, &text) || !mem::write::<u64>(at, 0, at + 8) {
        return Err(NameError::NoMemory);
    }
    p.names.push(name.to_owned());
    Ok(at)
}

// ---- the plays the central site saw, noted on the game's threads, taken at the acquire phase ----
//
// A note ring (crate::note_ring) that loses the oldest, written by the thread that reached the play.

/// What the rules did to a play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outcome {
    /// Nothing.
    #[default]
    Played,
    /// Its name, cross-fade or speed changed.
    Changed,
    /// Not made.
    Cancelled,
}

impl Outcome {
    fn code(self) -> u32 {
        self as u32
    }

    fn from_code(c: u32) -> Self {
        match c {
            1 => Self::Changed,
            2 => Self::Cancelled,
            _ => Self::Played,
        }
    }
}

/// One play the game asked of a controller, as it was asked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Played {
    /// The controller.
    pub controller: u64,
    /// The slot.
    pub slot: i32,
    /// The state's name, empty when it could not be read.
    pub name: String,
    /// The cross-fade in game frames, `None` when the game left it to the default.
    pub blend: Option<f32>,
    /// The slot's speed then.
    pub rate: f32,
    /// The play's flags, one bit for each of its flag arguments.
    pub flags: u32,
    /// What the rules did.
    pub outcome: Outcome,
}

const NAME_WORDS: usize = NAME_MAX / 8;

struct Note {
    controller: AtomicU64,
    slot: AtomicU32,
    blend: AtomicU32,
    rate: AtomicU32,
    flags: AtomicU32,
    outcome: AtomicU32,
    name: [AtomicU64; NAME_WORDS],
}

impl NoteCell for Note {
    type Note = Played;

    #[allow(clippy::declare_interior_mutable_const, reason = "only copied into a ring's slots")]
    const EMPTY: Self = Self {
        controller: AtomicU64::new(0),
        slot: AtomicU32::new(0),
        blend: AtomicU32::new(0),
        rate: AtomicU32::new(0),
        flags: AtomicU32::new(0),
        outcome: AtomicU32::new(0),
        name: [const { AtomicU64::new(0) }; NAME_WORDS],
    };

    fn store(&self, p: &Played) {
        let r = Ordering::Relaxed;
        self.controller.store(p.controller, r);
        self.slot.store(p.slot.cast_unsigned(), r);
        self.blend.store(p.blend.map_or(u32::MAX, f32::to_bits), r);
        self.rate.store(p.rate.to_bits(), r);
        self.flags.store(p.flags, r);
        self.outcome.store(p.outcome.code(), r);
        let mut b = [0u8; NAME_MAX];
        let n = p.name.len().min(NAME_MAX - 1);
        b[..n].copy_from_slice(&p.name.as_bytes()[..n]);
        for (i, w) in self.name.iter().enumerate() {
            let mut c = [0u8; 8];
            c.copy_from_slice(&b[8 * i..8 * i + 8]);
            w.store(u64::from_le_bytes(c), r);
        }
    }

    fn load(&self) -> Played {
        let r = Ordering::Relaxed;
        let mut b = [0u8; NAME_MAX];
        for (i, w) in self.name.iter().enumerate() {
            b[8 * i..8 * i + 8].copy_from_slice(&w.load(r).to_le_bytes());
        }
        let n = b.iter().position(|&c| c == 0).unwrap_or(NAME_MAX);
        let blend = self.blend.load(r);
        Played {
            controller: self.controller.load(r),
            slot: self.slot.load(r).cast_signed(),
            name: String::from_utf8_lossy(&b[..n]).into_owned(),
            blend: (blend != u32::MAX).then(|| f32::from_bits(blend)),
            rate: f32::from_bits(self.rate.load(r)),
            flags: self.flags.load(r),
            outcome: Outcome::from_code(self.outcome.load(r)),
        }
    }
}

static NOTES: NoteRing<Note> = NoteRing::new(Full::DropOldest);
/// The plays are noted (a mod listens to `animated`) or the rules look at them: the site's callback does nothing
/// when it is off.
static HOOK_ON: AtomicBool = AtomicBool::new(false);
/// Notes are made.
static NOTING: AtomicBool = AtomicBool::new(false);
/// The rules published (a copy of the table's being there, for a lock-free look).
static RULED: AtomicBool = AtomicBool::new(false);

fn note(p: &Played) {
    NOTES.note(p);
}

fn hook_refresh() {
    HOOK_ON.store(NOTING.load(Ordering::Relaxed) || RULED.load(Ordering::Relaxed), Ordering::Release);
}

/// The plays noted on or off (`game_anim_watch`): on, the callback of the site notes every play it sees. Main thread.
pub fn watch(main: &MainThread, on: bool) {
    if on == NOTING.load(Ordering::Relaxed) {
        return;
    }
    let _ = main;
    if on {
        // (nothing from before the watch)
        NOTES.skip_all();
    }
    NOTING.store(on, Ordering::Relaxed);
    hook_refresh();
}

/// Whether the plays are noted.
#[must_use]
pub fn watching() -> bool {
    NOTING.load(Ordering::Relaxed)
}

/// The plays noted since the last take, in the order they were made, at most `cap` (the rest at the next take). Past
/// [`RING`] between two takes the oldest are lost ([`lost`] counts them). Main thread, the acquire phase.
#[must_use]
pub fn take(main: &MainThread, cap: usize) -> Vec<Played> {
    let _ = main;
    NOTES.take(cap)
}

/// Plays lost since the start.
#[must_use]
pub fn lost(main: &MainThread) -> u32 {
    let _ = main;
    NOTES.lost()
}

// ---- the speeds held: the table the controller's advance reads ----

/// One controller's held speeds.
#[derive(Debug, Clone, PartialEq)]
pub struct RateEntry {
    /// The controller: the key.
    pub controller: u64,
    /// Its slots' speeds, by slot.
    pub rates: Vec<RateRow>,
}

/// One slot's speed to write.
#[derive(Debug, Clone, PartialEq)]
pub struct RateRow {
    /// The slot.
    pub slot: u32,
    /// The speed held (unused by a put-back, which writes what its hold found).
    pub rate: f32,
    /// The hold's state in this controller, shared by its held-speed row and its put-back row.
    pub hold: Hold,
    /// A held speed's: the hold period the row was made in; a later period (a re-hold) retires it.
    pub period: u32,
    /// A put-back's: the actor the hold was made for, which must still be the one there. `None`: a held speed.
    pub owner: Option<Owner>,
}

/// The actor a put-back is for: the memory may hold another one by the time the controller advances.
#[derive(Debug, Clone, PartialEq)]
pub struct Owner {
    actor: u64,
    components: u64,
    serial: Option<u32>,
}

impl Owner {
    fn is_there(&self) -> bool {
        is_game_actor(self.actor)
            && ptr(self.actor, actor_layout::COMPONENTS) == Some(self.components)
            && actor_layout::SERIAL.read(self.actor) == self.serial
            && !actor_layout::STATE
                .read(self.actor)
                .is_some_and(|s| (actor_layout::STATE_TEARDOWN_FIRST..=actor_layout::STATE_TEARDOWN_LAST).contains(&s))
    }
}

/// Where a hold is in one controller's slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Held, nothing written yet.
    Fresh,
    /// Held, and written at least once: `found` is what the slot had before the first write.
    Written,
    /// Ended after a write: `found` is to be written back, once.
    Pending,
    /// Ended with nothing to write (never written, or put back): no row of it writes any more.
    Over,
}

#[derive(Debug)]
struct HoldState {
    phase: Phase,
    found: f32,
    /// The hold period: a re-hold starts a new one, and a held-speed row of an earlier one no longer writes.
    period: u32,
}

/// One hold in one controller's slot. The hooks (any thread) and the main thread change it only under its lock, and a
/// hook reads and writes the slot inside that same lock, so a row of an older table that resumes late finds the state
/// as the clear or the put-back left it, never writes on top of it. Tables compare it by identity.
#[derive(Debug, Clone)]
pub struct Hold(Arc<Mutex<HoldState>>);

impl Hold {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(HoldState { phase: Phase::Fresh, found: 1.0, period: 0 })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HoldState> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn phase(&self) -> Phase {
        self.lock().phase
    }

    /// The hold ended: a written one is to be put back, one never written is over.
    fn end(&self) {
        let mut s = self.lock();
        s.phase = match s.phase {
            Phase::Written | Phase::Pending => Phase::Pending,
            Phase::Fresh | Phase::Over => Phase::Over,
        };
    }

    /// Held again: a put-back still to be written is cancelled, keeping the speed from before (`false` when there is
    /// none to keep).
    fn resume(&self) -> bool {
        let mut s = self.lock();
        if s.phase == Phase::Pending {
            s.phase = Phase::Written;
            s.period = s.period.wrapping_add(1);
            return true;
        }
        false
    }

    fn period(&self) -> u32 {
        self.lock().period
    }

    /// Let go with nothing written back.
    fn drop_it(&self) {
        self.lock().phase = Phase::Over;
    }

    /// Fresh and unwritten: let go with nothing written back, checked and done under one lock (`false` when a worker
    /// wrote it first, so it stays to be put back).
    fn drop_if_fresh(&self) -> bool {
        let mut s = self.lock();
        if s.phase == Phase::Fresh {
            s.phase = Phase::Over;
            return true;
        }
        false
    }
}

impl PartialEq for Hold {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// The table the site `actors.animAdvance` reads: its entries by controller.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateTable {
    /// Sorted by controller.
    pub e: Vec<RateEntry>,
}

/// The work of the site `actors.animAdvance` (`hos_anim_advance`, the inline C's call): the controller's held speeds
/// written in its slots, after the game put them back to 1 for this update and before the animations move.
pub fn site_advance(table: &RateTable, controller: u64) {
    let Ok(i) = table.e.binary_search_by_key(&controller, |e| e.controller) else { return };
    for r in &table.e[i].rates {
        let Some(object) = slot_object(controller, r.slot) else { continue };
        let mut s = r.hold.lock();
        match &r.owner {
            None if s.period != r.period => {}
            None => match s.phase {
                // (the first write: what the slot holds now is what is put back)
                Phase::Fresh => {
                    let found = rate_read(object).unwrap_or(1.0);
                    if rate_write(object, r.rate) {
                        s.found = found;
                        s.phase = Phase::Written;
                    }
                }
                Phase::Written => {
                    rate_write(object, r.rate);
                }
                // (ended: a row of an older table does not write on)
                Phase::Pending | Phase::Over => {}
            },
            Some(o) => {
                // (once: a failed write stays to be tried at a later advance)
                if s.phase == Phase::Pending && o.is_there() && rate_write(object, s.found) {
                    s.phase = Phase::Over;
                }
            }
        }
    }
}

/// The guest word of a slot's speed: one aligned word, read and written whole (the job threads write it while the main
/// thread reads it).
fn rate_word(object: u64) -> Option<guest::GuestPtr<u32>> {
    layout::SLOT_RATE.addr(object).map(guest::GuestPtr::<u32>::new)
}

/// The slot object's speed now, `None` when it cannot be read or is not a number.
fn rate_read(object: u64) -> Option<f32> {
    rate_word(object)?.load_atomic().ok().map(f32::from_bits).filter(|v| v.is_finite())
}

/// Writes the slot object's speed: false when it cannot be written.
fn rate_write(object: u64, rate: f32) -> bool {
    rate_word(object).is_some_and(|w| w.store_atomic(rate.to_bits()).is_ok())
}

// ---- the rules over the game's plays: the table the engine callback of the central play reads ----

/// What a rule does to a play it matches.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    /// The play is not made.
    pub cancel: bool,
    /// The state played instead: a kept name's holder.
    pub replace: Option<u64>,
    /// The cross-fade, in game frames.
    pub blend: Option<f32>,
    /// The slot's speed as the play starts it.
    pub rate: Option<f32>,
}

/// One rule as the engine callback reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// The controllers it is for, sorted; `None`: every controller.
    pub controllers: Option<Vec<u64>>,
    /// The slot it is for.
    pub slot: Option<i32>,
    /// The name it is for, exact.
    pub name: Option<String>,
    /// What it does.
    pub change: Change,
}

impl Rule {
    fn matches(&self, controller: u64, slot: i32, name: Option<&str>) -> bool {
        self.controllers.as_ref().is_none_or(|c| c.binary_search(&controller).is_ok())
            && self.slot.is_none_or(|s| s == slot)
            && self.name.as_deref().is_none_or(|n| name == Some(n))
    }
}

/// The table the site `actors.animPlay`'s callback reads, in the order the rules apply.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleTable {
    /// The rules, the first that matches a play being the one that applies to it.
    pub rules: Vec<Rule>,
}

impl RuleTable {
    /// The change the first rule matching that play makes, `None` when no rule does.
    #[must_use]
    pub fn change(&self, controller: u64, slot: i32, name: Option<&str>) -> Option<&Change> {
        self.rules.iter().find(|r| r.matches(controller, slot, name)).map(|r| &r.change)
    }
}

// ---- the main thread's side ----

/// Which actors a rule is for, as the mod gave it: every field given must match; none given, every actor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    /// The actor's type.
    pub type_name: Option<String>,
    /// The actor's file.
    pub file: Option<String>,
    /// The actor's key.
    pub key: Option<String>,
}

impl Filter {
    /// Whether it is for every actor.
    #[must_use]
    pub fn is_all(&self) -> bool {
        self.type_name.is_none() && self.file.is_none() && self.key.is_none()
    }
}

/// What a rule asked, with the names as text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ask {
    /// The actors.
    pub filter: Filter,
    /// The slot it is for.
    pub slot: Option<i32>,
    /// The name it is for.
    pub name: Option<String>,
    /// Cancel the play.
    pub cancel: bool,
    /// Play this state instead.
    pub replace: Option<String>,
    /// The cross-fade in game frames.
    pub blend: Option<f32>,
    /// The speed it starts at.
    pub rate: Option<f32>,
}

/// One held speed.
#[derive(Debug, Clone, PartialEq)]
struct RateAsk {
    actor: u64,
    components: u64,
    /// The actor's serial: another actor in the same memory has another.
    serial: Option<u32>,
    slot: u32,
    rate: f32,
    /// The controllers the hold was published for (the actor's may change), each with its state there.
    targets: Vec<RateTarget>,
    /// Ended: each target where the held speed was written gets its speed from before written back at its
    /// controller's next advance, however late; one where it was not is over at once (a hook that still holds an older
    /// table finds it so). One never published is dropped at once.
    ending: bool,
}

/// A controller a hold was published for.
#[derive(Debug, Clone, PartialEq)]
struct RateTarget {
    controller: u64,
    hold: Hold,
}

/// The controllers a hold is written in, at most: the registry's.
const TARGETS_MAX: usize = layout::REGISTRY_MAX as usize;

/// The main thread's own: the speeds held and the rules set.
pub(crate) struct Animator {
    frame: u64,
    ops: Vec<(Arc<Op>, u64)>,
    op_table: Option<OpTable>,
    rates: Vec<RateAsk>,
    rules: Vec<Ask>,
    rate_table: Option<RateTable>,
    rule_table: Option<RuleTable>,
}

impl Animator {
    pub(crate) const fn new() -> Self {
        Self {
            frame: 0,
            ops: Vec::new(),
            op_table: None,
            rates: Vec::new(),
            rules: Vec::new(),
            rate_table: None,
            rule_table: None,
        }
    }

    fn set_rate(&mut self, actor: u64, slot: u32, rate: f32) -> bool {
        if !features().rate || !is_game_actor(actor) {
            return false;
        }
        let Some(components) = ptr(actor, actor_layout::COMPONENTS) else { return false };
        let serial = actor_layout::SERIAL.read(actor);
        let at = self.rates.iter().position(|r| r.actor == actor && r.slot == slot);
        let same = at.filter(|&i| self.rates[i].components == components && self.rates[i].serial == serial);
        if let Some(i) = same.filter(|&i| !self.rates[i].ending) {
            self.rates[i].rate = rate; // (a live hold changed: no new one, so even at the cap)
            return true;
        }
        // (the ending ones not counted: one waits for an actor frozen as long as it stays; a live one of another actor
        // in the same memory is replaced, not added to)
        let replaced = at.is_some_and(|i| !self.rates[i].ending);
        if self.rates.iter().filter(|r| !r.ending).count() - usize::from(replaced) >= RATES_MAX {
            return false;
        }
        // (held again while it ends: a controller not yet written back still holds the speed held, so what it held
        // before is kept; one written back is read again when the hold is published)
        let targets = same.map_or_else(Vec::new, |i| {
            let mut t = core::mem::take(&mut self.rates[i].targets);
            t.retain(|t| t.hold.resume());
            t
        });
        if same.is_none()
            && let Some(i) = at
        {
            // (another actor's: nothing of it is written back)
            self.rates[i].targets.iter().for_each(|t| t.hold.drop_it());
        }
        let ask = RateAsk { actor, components, serial, slot, rate, targets, ending: false };
        match at {
            Some(i) => self.rates[i] = ask,
            None => self.rates.push(ask),
        }
        true
    }

    fn clear_rate(&mut self, actor: u64, slot: Option<u32>) {
        // (the game puts back only the player's first slots, and those of 0.1 and more: the others keep what was
        // written, so what each controller's slot held is written back at its next advance, however late)
        for r in self.rates.iter_mut().filter(|r| r.actor == actor && slot.is_none_or(|s| s == r.slot)) {
            if !r.ending {
                r.ending = true;
                r.targets.iter().for_each(|t| t.hold.end());
            }
        }
    }

    fn queue(&mut self, actor: u64, kind: OpKind) -> bool {
        if !features().ask || !is_game_actor(actor) || self.ops.len() >= OPS_MAX {
            return false;
        }
        let Some(components) = ptr(actor, actor_layout::COMPONENTS) else { return false };
        if controller(actor).is_none() {
            return false;
        }
        let op = Arc::new(Op { actor, components, kind, state: AtomicU8::new(WAITING) });
        self.ops.push((op, self.frame));
        true
    }

    /// Once a frame: the asks of actors gone dropped, the tables published when they changed.
    fn frame(
        &mut self,
        resolve: &mut dyn FnMut(&Filter) -> Vec<u64>,
        rates_out: &mut dyn FnMut(Option<Box<RateTable>>) -> bool,
        rules_out: &mut dyn FnMut(Option<Box<RuleTable>>) -> bool,
        ops_out: &mut dyn FnMut(Option<Box<OpTable>>) -> bool,
    ) {
        let mut ops_out = |slot: &mut Option<OpTable>, t: OpTable| Self::publish(slot, t, ops_out, |t| t.e.is_empty());
        self.frame += 1;
        let frame = self.frame;
        // (an actor gone from its memory, being torn down, or another actor in its memory: its speeds are not written
        // again; an ended one is let go once each controller it was published for is settled, at once if none was)
        self.rates.retain(|r| {
            let there = is_game_actor(r.actor)
                && ptr(r.actor, actor_layout::COMPONENTS) == Some(r.components)
                && actor_layout::SERIAL.read(r.actor) == r.serial
                && !actor_layout::STATE.read(r.actor).is_some_and(|s| {
                    (actor_layout::STATE_TEARDOWN_FIRST..=actor_layout::STATE_TEARDOWN_LAST).contains(&s)
                });
            if !there {
                // (a row still in an older table then writes nothing into a controller another actor may reuse)
                r.targets.iter().for_each(|t| t.hold.drop_it());
                return false;
            }
            !r.ending || r.targets.iter().any(|t| t.hold.phase() != Phase::Over)
        });
        // (an ask made or dropped, or not taken in time, is let go)
        self.ops.retain(|(o, at)| o.state.load(Ordering::Acquire) == WAITING && frame - at <= OP_FRAMES);
        let mut ops = OpTable { e: self.ops.iter().map(|(o, _)| Arc::clone(o)).collect() };
        ops.e.sort_by_key(|o| o.actor);
        ops_out(&mut self.op_table, ops);
        let mut writes = Vec::new();
        for r in &mut self.rates {
            if r.ending {
                // (each controller its own speed from before, while it is to be written)
                let owner = Owner { actor: r.actor, components: r.components, serial: r.serial };
                for t in r.targets.iter().filter(|t| t.hold.phase() == Phase::Pending) {
                    let row = RateRow {
                        slot: r.slot,
                        rate: 0.0,
                        period: 0,
                        hold: t.hold.clone(),
                        owner: Some(owner.clone()),
                    };
                    writes.push((t.controller, row));
                }
                continue;
            }
            let Some(c) = controller(r.actor) else { continue };
            // (a controller the actor left where nothing was written is let go: the room is for those it can write)
            r.targets.retain(|t| t.controller == c || !t.hold.drop_if_fresh());
            let t = match r.targets.iter().position(|t| t.controller == c) {
                Some(i) => &r.targets[i],
                // (only where the slot is: a controller that cannot be written spends none of the room)
                None if r.targets.len() < TARGETS_MAX && slot_object(c, r.slot).is_some() => {
                    r.targets.push(RateTarget { controller: c, hold: Hold::new() });
                    &r.targets[r.targets.len() - 1]
                }
                None => continue,
            };
            let period = t.hold.period();
            writes.push((c, RateRow { slot: r.slot, rate: r.rate, period, hold: t.hold.clone(), owner: None }));
        }
        writes.sort_by_key(|w| (w.0, w.1.slot));
        let mut table = RateTable::default();
        for (c, row) in writes {
            match table.e.last_mut() {
                Some(e) if e.controller == c => e.rates.push(row),
                _ => table.e.push(RateEntry { controller: c, rates: vec![row] }),
            }
        }
        Self::publish(&mut self.rate_table, table, rates_out, |t| t.e.is_empty());

        let mut rules = RuleTable::default();
        for a in &self.rules {
            let controllers = if a.filter.is_all() {
                None
            } else {
                let mut c: Vec<u64> = resolve(&a.filter).into_iter().filter_map(controller).collect();
                c.sort_unstable();
                c.dedup();
                Some(c)
            };
            let replace = a.replace.as_deref().and_then(intern_unchecked);
            rules.rules.push(Rule {
                controllers,
                slot: a.slot,
                name: a.name.clone(),
                change: Change { cancel: a.cancel, replace, blend: a.blend, rate: a.rate },
            });
        }
        Self::publish(&mut self.rule_table, rules, rules_out, |t| t.rules.is_empty());
    }

    /// The table published when it differs from the one up, taken back when empty.
    fn publish<T: PartialEq + Clone>(
        up: &mut Option<T>,
        next: T,
        out: &mut dyn FnMut(Option<Box<T>>) -> bool,
        empty: impl Fn(&T) -> bool,
    ) {
        if empty(&next) {
            if up.is_some() && out(None) {
                *up = None;
            }
            return;
        }
        if up.as_ref() == Some(&next) {
            return;
        }
        if out(Some(Box::new(next.clone()))) {
            *up = Some(next);
        }
    }
}

static ANIMATOR: MainCell<Animator> = MainCell::new(Animator::new());

/// The kept holder of a name already kept (a rule's `replace` was kept when the rule was set), `None` when it is not.
fn intern_unchecked(name: &str) -> Option<u64> {
    let p = lock(&POOL);
    p.names.iter().position(|n| n == name).map(|i| p.base + i as u64 * NAME_SLOT)
}

/// Holds the speed of one slot of the actor from its next update on, until [`clear_rate`] (`game_anim_rate`). False
/// when this build cannot, the actor is no GameActor, or [`RATES_MAX`] speeds are held.
pub fn set_rate(main: &MainThread, actor: u64, slot: u32, rate: f32) -> bool {
    ANIMATOR.borrow(main).set_rate(actor, slot, rate)
}

/// Ends the held speed of one slot of the actor, or of every slot (`game_anim_rate_clear`).
pub fn clear_rate(main: &MainThread, actor: u64, slot: Option<u32>) {
    ANIMATOR.borrow(main).clear_rate(actor, slot);
}

/// Sets the rules over the game's plays, in the order they apply (`game_anim_rules`); every name a rule replaces with
/// must be kept ([`intern`]) already.
pub fn set_rules(main: &MainThread, rules: Vec<Ask>) {
    ANIMATOR.borrow(main).rules = rules;
}

/// Once a frame after the mods' update (`game_anim_frame`): the tables published, each only when it changed, taken
/// back when empty. `resolve` names the actors (addresses) a filter is for. One load with nothing held or ruled.
pub fn frame(main: &MainThread, resolve: &mut dyn FnMut(&Filter) -> Vec<u64>) {
    let mut a = ANIMATOR.borrow(main);
    if a.rates.is_empty()
        && a.rules.is_empty()
        && a.ops.is_empty()
        && a.rate_table.is_none()
        && a.rule_table.is_none()
        && a.op_table.is_none()
    {
        return;
    }
    a.frame(
        resolve,
        &mut |t| publish_rule(RATES, t),
        &mut |t| {
            let on = t.is_some();
            let done = publish_rule(RULES, t);
            if done {
                RULED.store(on, Ordering::Relaxed);
                hook_refresh();
            }
            done
        },
        &mut |t| publish_rule(OPS, t),
    );
}

/// Asks the actor's controller to play a state on a slot at the actor's next update, the game's own way
/// (`game_anim_play`): `holder` a kept name ([`intern`]). False when this build cannot, the actor is no GameActor or has
/// no controller, or [`OPS_MAX`] asks wait.
pub fn play(main: &MainThread, actor: u64, slot: u32, holder: u64, blend: Option<f32>, rate: Option<f32>) -> bool {
    ANIMATOR.borrow(main).queue(actor, OpKind::Play { slot, holder, blend, rate })
}

/// Asks that a variable of the actor's controller be set at its next update (`game_anim_var`).
pub fn set_var(main: &MainThread, actor: u64, holder: u64, value: VarValue) -> bool {
    ANIMATOR.borrow(main).queue(actor, OpKind::Var { holder, value })
}

/// Asks that a slot's animation be removed with a cross-fade at the actor's next update (`game_anim_stop`).
pub fn stop(main: &MainThread, actor: u64, slot: u32, blend: Option<f32>) -> bool {
    ANIMATOR.borrow(main).queue(actor, OpKind::Stop { slot, blend })
}

/// Nothing held, ruled or noted, for a fake game's new world (the feature `fake`).
#[cfg(feature = "fake")]
pub fn fake_reset(main: &MainThread) {
    *ANIMATOR.borrow(main) = Animator::new();
    NOTING.store(false, Ordering::Relaxed);
    RULED.store(false, Ordering::Relaxed);
    hook_refresh();
    let mut p = lock(&POOL);
    p.base = 0;
    p.names.clear();
    NOTES.skip_all();
}

/// The site `actors.animAdvance` as a fake game reaches it (the feature `fake`), for a controller about to advance.
#[cfg(feature = "fake")]
pub fn fake_advance(controller: u64) {
    let Some(id) = game_sites::TableId::by_name(RATES) else { return };
    game_sites::rules::with_published::<RateTable, _>(id, |t| {
        if let Some(t) = t {
            site_advance(t, controller);
        }
    });
}

// ---- the names an actor's animation set has ----

/// A slot's stable name on Link.
#[must_use]
pub fn slot_label(slot: u32) -> Option<&'static str> {
    match slot {
        SLOT_BODY => Some("body"),
        SLOT_FACE => Some("face"),
        SLOT_VOICE => Some("voice"),
        SLOT_MASK => Some("mask"),
        _ => None,
    }
}

fn rd_i32(base: u64, off: u64) -> Option<i32> {
    mem::read::<i32>(base, off)
}

/// A state's name in a graph's string pool: the record's first word is its offset.
fn pool_text(header: u64, at: i32) -> Option<String> {
    let pool = i64::from(layout::HEADER_POOL.read(header)?);
    let a = header.checked_add_signed(pool.checked_add(i64::from(at))?)?;
    read_text(a)
}

/// The state names of one simple graph (sorted as the game keeps them).
fn simple_names(graph: u64, out: &mut Vec<String>) -> Option<()> {
    let blob = layout::GRAPH_BLOB.read_ptr(graph)?;
    let header = layout::BLOB_HEADER.read_ptr(blob)?;
    let count = layout::HEADER_COUNT.read(header).filter(|n| (0..=layout::STATES_MAX).contains(n))?;
    let states = layout::BLOB_STATES.read_ptr(blob)?;
    // (the states' records come first, the header's count is of more than them: where a record's first word is no name's
    // offset the list ends. A record also names, at STATE_NEXT, the state it goes on to: the `Wait` and the face states
    // the game plays are met so, in none's first word)
    for i in 0..u64::from(count.cast_unsigned()) {
        let at = i * layout::STATE_STRIDE;
        let Some(n) = rd_i32(states, at).and_then(|o| pool_text(header, o)) else { break };
        out.push(n);
        if let Some(next) = rd_i32(states, at + layout::STATE_NEXT).and_then(|o| pool_text(header, o)) {
            out.push(next);
        }
    }
    Some(())
}

/// The state names of a graph: a simple graph's, or a composite's, each of its parts'.
fn graph_names(graph: u64, out: &mut Vec<String>) -> Option<()> {
    let class = mem::read::<u64>(graph, 0)?;
    if Location::anim_graph.addr() != 0 && class == Location::anim_graph.addr() {
        simple_names(graph, out)
    } else if Location::anim_graphParts.addr() != 0 && class == Location::anim_graphParts.addr() {
        let n = layout::GRAPH_PART_COUNT.read(graph).filter(|n| (0..=layout::PARTS_MAX).contains(n))?;
        let parts = layout::GRAPH_PARTS.read_ptr(graph)?;
        for i in 0..u64::from(n.cast_unsigned()) {
            if let Some(g) = ptr_at(parts, i * layout::PART_STRIDE) {
                let _ = simple_names(g, out);
            }
        }
        Some(())
    } else {
        None
    }
}

/// The controllers of the actor's registry (its current one when it holds none).
fn registry(actor: u64) -> Option<Vec<u64>> {
    let components = ptr(actor, actor_layout::COMPONENTS)?;
    let sequence = ptr(components, layout::COMPONENTS_ANIMATION)?;
    let info = ptr(sequence, layout::COMPONENT_INFO)?;
    let n = layout::INFO_COUNT.read(info).unwrap_or(0).clamp(0, layout::REGISTRY_MAX);
    let mut out = Vec::new();
    if n > 0
        && let Some(list) = ptr(info, layout::INFO_CONTROLLERS)
    {
        for i in 0..u64::from(n.cast_unsigned()) {
            if let Some(c) = ptr_at(list, 8 * i) {
                out.push(c);
            }
        }
    }
    if out.is_empty() {
        out.push(ptr(info, layout::INFO_CONTROLLER)?);
    }
    Some(out)
}

/// The graphs of the actor's set, by address: another set of them is another set of states. Empty when none is read.
#[must_use]
pub fn graphs(actor: u64) -> Vec<u64> {
    registry(actor).unwrap_or_default().into_iter().filter_map(|c| layout::CONTROLLER_GRAPH.read_ptr(c)).collect()
}

/// Every animation state the actor's set has, sorted and without repeats: the union of its registry's graphs. `None`
/// when no graph could be read (another class of graph, or no controller).
#[must_use]
pub fn names(actor: u64) -> Option<Vec<String>> {
    let mut all = Vec::new();
    let mut read = false;
    for c in registry(actor)? {
        if let Some(g) = layout::CONTROLLER_GRAPH.read_ptr(c) {
            read |= graph_names(g, &mut all).is_some();
        }
    }
    if !read {
        return None;
    }
    // (a root's name, as `Player_Child.root`, names no state)
    all.retain(|n| !n.contains(".root"));
    all.sort();
    all.dedup();
    Some(all)
}

/// The face animations the actor's set has: the states whose names begin [`FACE_PREFIX`].
#[must_use]
pub fn face_names(actor: u64) -> Option<Vec<String>> {
    let mut n = names(actor)?;
    n.retain(|x| x.starts_with(FACE_PREFIX));
    Some(n)
}

/// The slot the actor's face animations play on: Link's (his controller has nine slots, the face the fifth), else none
/// known.
#[must_use]
pub fn face_slot(actor: u64) -> Option<u32> {
    (slot_count(controller(actor)?)? == LINK_SLOTS).then_some(SLOT_FACE)
}

// ---- the asks made at the actor's own update ----

/// A variable's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VarValue {
    /// A whole number.
    Int(i32),
    /// A float.
    Float(f32),
    /// A boolean.
    Bool(bool),
}

/// What one ask does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpKind {
    /// Plays a state: a kept name's holder, the cross-fade, the speed.
    Play {
        /// The slot.
        slot: u32,
        /// The name's holder ([`intern`]).
        holder: u64,
        /// The cross-fade in game frames.
        blend: Option<f32>,
        /// The speed.
        rate: Option<f32>,
    },
    /// Sets a variable of the controller.
    Var {
        /// The name's holder ([`intern`]).
        holder: u64,
        /// The value.
        value: VarValue,
    },
    /// Removes a slot's animation with a cross-fade.
    Stop {
        /// The slot.
        slot: u32,
        /// The cross-fade in game frames.
        blend: Option<f32>,
    },
}

const WAITING: u8 = 0;
const TAKEN: u8 = 1;
const MADE: u8 = 2;
const DROPPED: u8 = 3;

/// One ask waiting for its actor's update.
#[derive(Debug)]
pub struct Op {
    actor: u64,
    components: u64,
    kind: OpKind,
    state: AtomicU8,
}

/// The table the site `actors.animate` reads: the asks, sorted by actor.
#[derive(Debug, Clone, Default)]
pub struct OpTable {
    /// Sorted by actor.
    pub e: Vec<Arc<Op>>,
}

impl PartialEq for OpTable {
    fn eq(&self, o: &Self) -> bool {
        self.e.len() == o.e.len() && self.e.iter().zip(&o.e).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

/// The request record the game's play takes, 48 bytes: the actor, the name's text, the slot, the speed, a float (-1),
/// the cross-fade (-1: the game's), then three bytes (1: nothing if the slot plays it already; 0 and 0) and the owning
/// node (none).
fn request_record(actor: u64, text: u64, slot: u32, rate: f32, blend: f32) -> [u8; 48] {
    let mut r = [0u8; 48];
    r[0..8].copy_from_slice(&actor.to_le_bytes());
    r[8..16].copy_from_slice(&text.to_le_bytes());
    r[16..20].copy_from_slice(&slot.to_le_bytes());
    r[20..24].copy_from_slice(&rate.to_le_bytes());
    r[24..28].copy_from_slice(&(-1.0f32).to_le_bytes());
    r[28..32].copy_from_slice(&blend.to_le_bytes());
    r[32] = 1;
    r
}

/// Below the caller's stack, where a call's records go.
fn below_stack(g: &GuestCtx<'_>, bytes: &[u8]) -> Option<u64> {
    let arg = g.sp().checked_sub(crate::layout::actors::BELOW_STACK)? & !0xf;
    mem::write_bytes(arg, 0, bytes).then_some(arg)
}

fn make(g: &mut GuestCtx<'_>, o: &Op) -> bool {
    let Some(c) = controller(o.actor) else { return false };
    let slot_ok = |slot: u32| slot_count(c).is_some_and(|n| slot < n);
    match o.kind {
        OpKind::Play { slot, .. } | OpKind::Stop { slot, .. } if !slot_ok(slot) => false,
        OpKind::Play { slot, holder, blend, rate } => {
            let Some(text) = mem::read::<u64>(holder, 0) else { return false };
            let rate =
                rate.unwrap_or_else(|| slot_object(c, slot).and_then(|s| layout::SLOT_RATE.read(s)).unwrap_or(1.0));
            let record = request_record(o.actor, text, slot, rate, blend.unwrap_or(-1.0));
            let Some(arg) = below_stack(g, &record) else { return false };
            let _own = OwnPlay::new();
            call::at_sp(g, Location::anim_request, arg, &[arg, 0]).is_ok_and(|x| x & 1 != 0)
        }
        OpKind::Var { holder, value } => {
            let Some(vars) = layout::CONTROLLER_VARIABLES.read_ptr(c) else { return false };
            let ok = |r: Result<u64, call::GameCallError>| r.is_ok_and(|x| x & 1 != 0);
            match value {
                VarValue::Int(v) => {
                    // (a whole number names an integer variable, or else a float one)
                    ok(call::at(g, Location::anim_setInt, &[vars, holder, u64::from(v.cast_unsigned())])) || {
                        #[allow(clippy::cast_precision_loss, reason = "a variable's float: the game's f32")]
                        g.set_vreg_f32(0, v as f32);
                        ok(call::at(g, Location::anim_setFloat, &[vars, holder]))
                    }
                }
                VarValue::Bool(v) => ok(call::at(g, Location::anim_setBool, &[vars, holder, u64::from(v)])),
                VarValue::Float(v) => {
                    g.set_vreg_f32(0, v);
                    ok(call::at(g, Location::anim_setFloat, &[vars, holder]))
                }
            }
        }
        OpKind::Stop { slot, blend } => {
            g.set_vreg_f32(0, blend.unwrap_or(-1.0));
            call::at(g, Location::anim_remove, &[c, u64::from(slot), 0]).is_ok_and(|x| x & 1 != 0)
        }
    }
}

/// The work of the site `actors.animate` (`hos_actor_animate`, the inline C's call): each ask of this actor taken once,
/// by one thread, and made as the game's own animation nodes make it, on the thread about to update the actor.
pub fn site_animate(g: &mut GuestCtx<'_>, table: &OpTable, actor: u64) {
    let lo = table.e.partition_point(|o| o.actor < actor);
    for o in table.e[lo..].iter().take_while(|o| o.actor == actor) {
        if o.state.compare_exchange(WAITING, TAKEN, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            continue;
        }
        let ok = is_game_actor(actor) && ptr(actor, actor_layout::COMPONENTS) == Some(o.components) && make(g, o);
        o.state.store(if ok { MADE } else { DROPPED }, Ordering::Release);
    }
}

/// The site `actors.animate` as a fake game reaches it (the feature `fake`): the asks of `actor` made on a stack at `sp`.
#[cfg(feature = "fake")]
pub fn fake_animate(actor: u64, sp: u64) {
    let Some(id) = game_sites::TableId::by_name(OPS) else { return };
    game_sites::rules::with_published::<OpTable, _>(id, |t| {
        if let Some(t) = t {
            let mut raw = guest::Ctx::zeroed();
            raw.x[31] = sp;
            site_animate(&mut GuestCtx::new(&mut raw), t, actor);
        }
    });
}

// ---- the central play's callback ----

thread_local! {
    /// The thread is making a mod's own play (`play`, `expression`): the mods' rules over the game's plays leave it be.
    static OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The thread's own play, made: [`OWN`] set while it lives, as it was before after.
struct OwnPlay(bool);

impl OwnPlay {
    fn new() -> Self {
        Self(OWN.replace(true))
    }
}

impl Drop for OwnPlay {
    fn drop(&mut self) {
        OWN.set(self.0);
    }
}

fn rules_id() -> Option<game_sites::TableId> {
    static ID: std::sync::OnceLock<Option<game_sites::TableId>> = std::sync::OnceLock::new();
    *ID.get_or_init(|| game_sites::TableId::by_name(RULES))
}

/// The registers of a play, read and written as the site `actors.animPlay`'s row names them.
struct PlayRegs;

impl PlayRegs {
    const CONTROLLER: usize = 0;
    const NAME: usize = 1;
    const SLOT: usize = 2;
    const QUIET: usize = 4;
    const SECOND: usize = 5;
    const DIRECT: usize = 6;
}

/// `actors.animPlay` (entry, can return): the game's central play, asked of a controller. Notes it for the `animated`
/// event, and applies the mods' rules: a cancel answers 1 with x0 (the play's result) 0, the game's own refusal; a
/// change rewrites the name, the cross-fade or the slot's speed. One relaxed load while nothing listens or rules.
pub fn on_play(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !HOOK_ON.load(Ordering::Relaxed) {
        return 0;
    }
    play_hook(cx.guest())
}

fn play_hook(g: &mut GuestCtx<'_>) -> i32 {
    let controller = g.x(PlayRegs::CONTROLLER);
    let holder = g.x(PlayRegs::NAME);
    let slot = g.w(PlayRegs::SLOT).cast_signed();
    let blend = g.vreg_f32(1);
    let flags = u32::from(g.w(PlayRegs::QUIET) & 1 != 0)
        | u32::from(g.w(PlayRegs::SECOND) & 1 != 0) << 1
        | u32::from(g.w(PlayRegs::DIRECT) & 1 != 0) << 2;
    let name = read_name(holder);
    let object = u32::try_from(slot).ok().and_then(|s| slot_object(controller, s));
    let rate = object.and_then(|o| layout::SLOT_RATE.read(o)).unwrap_or(1.0);
    let mut outcome = Outcome::Played;
    let change = if RULED.load(Ordering::Relaxed)
        && !OWN.get()
        && let Some(id) = rules_id()
    {
        game_sites::rules::with_live::<RuleTable, _>(id, |t| {
            t.and_then(|t| t.change(controller, slot, name.as_deref()).cloned())
        })
    } else {
        None
    };
    if let Some(c) = change {
        if c.cancel {
            outcome = Outcome::Cancelled;
        } else {
            if let Some(h) = c.replace {
                g.set_x(PlayRegs::NAME, h);
            }
            if let Some(b) = c.blend {
                g.set_vreg_f32(1, b);
            }
            if let (Some(r), Some(o)) = (c.rate, object) {
                let _ = layout::SLOT_RATE.write(o, r);
            }
            outcome = Outcome::Changed;
        }
    }
    if NOTING.load(Ordering::Relaxed) {
        note(&Played {
            controller,
            slot,
            name: name.unwrap_or_default(),
            blend: (blend >= 0.0).then_some(blend),
            rate,
            flags,
            outcome,
        });
    }
    if outcome == Outcome::Cancelled {
        g.set_x(0, 0);
        return 1;
    }
    0
}

/// The game asking for a play, as a fake game makes it (the feature `fake`): the site's callback on the registers a play
/// has, then what the game does with them. `Some((holder, blend))` when the play goes on (as the rules left it), `None`
/// when a rule cancelled it.
#[cfg(any(test, feature = "fake"))]
pub fn fake_play(controller: u64, holder: u64, slot: u32, blend: Option<f32>, sp: u64) -> Option<(u64, Option<f32>)> {
    if !HOOK_ON.load(Ordering::Relaxed) {
        return Some((holder, blend));
    }
    let mut raw = guest::Ctx::zeroed();
    raw.x[31] = sp;
    let mut g = GuestCtx::new(&mut raw);
    g.set_x(PlayRegs::CONTROLLER, controller);
    g.set_x(PlayRegs::NAME, holder);
    g.set_w(PlayRegs::SLOT, slot);
    g.set_vreg_f32(1, blend.unwrap_or(-1.0));
    if play_hook(&mut g) != 0 {
        return None;
    }
    let b = g.vreg_f32(1);
    Some((g.x(PlayRegs::NAME), (b >= 0.0).then_some(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::testing::{MISC, actor, components, put_actor, world};
    use crate::locations::fake as locations;
    use host_sys::fake;

    /// The tests share the engine's names, notes and tables: one at a time.
    static ONE: Mutex<()> = Mutex::new(());

    fn one() -> std::sync::MutexGuard<'static, ()> {
        let g = lock(&ONE);
        let mut p = lock(&POOL);
        p.base = 0;
        p.names.clear();
        g
    }

    const GRAPH: u64 = 0x8f10_0000;
    const REQUEST: u64 = 0x8e50_0000;

    fn put_f32(at: u64, v: f32) {
        fake::write(at, &v.to_le_bytes());
    }

    /// The `k`-th actor's controller: `slots` slots (the first playing `Idle`), and a graph of `states`.
    fn put_controller(k: u64, slots: u32, states: &[&str]) -> u64 {
        let b = MISC + 0x6_0000 + k * 0x4000;
        let (seq, info, w, list, recs) = (b, b + 0x100, b + 0x200, b + 0x400, b + 0x500);
        fake::write_u64(components(k) + layout::COMPONENTS_ANIMATION.offset(), seq);
        fake::write_u64(seq + layout::COMPONENT_INFO.offset(), info);
        fake::write_u64(info + layout::INFO_CONTROLLER.offset(), w);
        fake::write_u32(info + layout::INFO_COUNT.offset(), 1);
        fake::write_u64(info + layout::INFO_CONTROLLERS.offset(), list);
        fake::write_u64(list, w);
        fake::write_u32(w + layout::CONTROLLER_SLOT_COUNT.offset(), slots);
        fake::write_u64(w + layout::CONTROLLER_SLOTS.offset(), recs);
        for i in 0..u64::from(slots) {
            let object = b + 0x1000 + i * 0x200;
            fake::write_u64(recs + i * layout::SLOT_STRIDE, object);
            put_f32(object + layout::SLOT_RATE.offset(), 1.0);
        }
        let idle = b + 0x3000;
        fake::write(idle, b"Idle\0");
        fake::write_u64(b + 0x1000 + layout::SLOT_NAME.offset(), idle);
        // (the graph: a simple one, its names in a pool)
        let (g, blob, header, table) = (b + 0x600, b + 0x700, b + 0x800, b + 0xa00);
        fake::write_u64(g, GRAPH);
        fake::write_u64(g + layout::GRAPH_BLOB.offset(), blob);
        fake::write_u64(blob + layout::BLOB_HEADER.offset(), header);
        fake::write_u64(blob + layout::BLOB_STATES.offset(), table);
        fake::write_u32(header + layout::HEADER_COUNT.offset(), states.len() as u32);
        fake::write_u32(header + layout::HEADER_POOL.offset(), 0x100);
        let mut at = 0u32;
        for (i, n) in states.iter().enumerate() {
            fake::write_u32(table + i as u64 * layout::STATE_STRIDE, at);
            fake::write(header + 0x100 + u64::from(at), n.as_bytes());
            at += n.len() as u32 + 1;
        }
        // (the states they go on to, which are in the pool and in no record's first word: `Wait`, `FaceDefault`)
        for (i, n) in [(0u64, "FaceDefault"), (2, "Wait")] {
            fake::write_u32(table + i * layout::STATE_STRIDE + layout::STATE_NEXT, at);
            fake::write(header + 0x100 + u64::from(at), n.as_bytes());
            at += n.len() as u32 + 1;
        }
        // (past the states, a record whose first word is no name's offset ends the list)
        fake::write_u32(table + states.len() as u64 * layout::STATE_STRIDE, 0x7fff_0000);
        fake::write_u32(header + layout::HEADER_COUNT.offset(), states.len() as u32 + 3);
        fake::write_u64(w + layout::CONTROLLER_GRAPH.offset(), g);
        w
    }

    fn anim_world() -> u64 {
        world();
        fake::set_build("test", layout::BUILD);
        locations::set(Location::anim_graph, GRAPH);
        put_actor(0, 100);
        put_controller(0, 9, &["FaceCalm", "FaceGlad", "Idle", "Roll"])
    }

    fn rate_of(w: u64, slot: u32) -> f32 {
        layout::SLOT_RATE.read(slot_object(w, slot).unwrap()).unwrap()
    }

    #[test]
    fn the_slots_and_the_names_are_read_from_the_controller() {
        let w = anim_world();
        assert_eq!(controller(actor(0)), Some(w));
        let s = slots(actor(0)).unwrap();
        assert_eq!(s.len(), 9);
        assert_eq!((s[0].name.as_deref(), s[1].name.as_deref()), (Some("Idle"), None));
        assert_eq!(names(actor(0)).unwrap(), ["FaceCalm", "FaceDefault", "FaceGlad", "Idle", "Roll", "Wait"]);
        assert_eq!(face_names(actor(0)).unwrap(), ["FaceCalm", "FaceDefault", "FaceGlad"]);
        assert_eq!(face_slot(actor(0)), Some(SLOT_FACE), "a controller of nine slots is Link's shape");
        assert_eq!(slot_label(SLOT_VOICE), Some("voice"));
        assert_eq!(controller(actor(1)), None);
    }

    #[test]
    fn a_graph_of_another_class_has_no_names() {
        let w = anim_world();
        fake::write_u64(layout::CONTROLLER_GRAPH.read(w).unwrap(), 0x1234_5678);
        assert_eq!(names(actor(0)), None);
        assert_eq!(face_names(actor(0)), None);
    }

    #[test]
    fn a_name_is_kept_once_and_outlives_the_play() {
        let _one = one();
        anim_world();
        let main = game_sites::MainThread::for_tests();
        let a = intern(&main, "FaceCalm").unwrap();
        assert_eq!(intern(&main, "FaceCalm"), Ok(a), "the same name, the same holder");
        let b = intern(&main, "FaceGlad").unwrap();
        assert_ne!(a, b);
        assert_eq!(read_name(a).as_deref(), Some("FaceCalm"));
        assert_eq!(mem::read::<u64>(a, 0), Some(a + 8), "the holder points at its text");
        assert_eq!(intern(&main, "a b"), Err(NameError::Invalid));
        assert!(name_ok("Face_Eye_Blink") && !name_ok("") && !name_ok(&"x".repeat(64)));
    }

    #[test]
    fn a_held_speed_is_written_each_advance_and_put_back_when_cleared() {
        let w = anim_world();
        let mut a = Animator::new();
        assert!(a.set_rate(actor(0), 0, 0.5) && a.set_rate(actor(0), 4, 0.0));
        let mut table = None;
        let frame = |a: &mut Animator, table: &mut Option<RateTable>| {
            a.frame(
                &mut |_| Vec::new(),
                &mut |t| {
                    *table = t.map(|b| *b);
                    true
                },
                &mut |_| true,
                &mut |_| true,
            );
        };
        frame(&mut a, &mut table);
        let t = table.clone().expect("a table");
        // (the game puts every speed back to 1 at the actor's update, then the controller advances)
        for i in 0..9 {
            assert!(layout::SLOT_RATE.write(slot_object(w, i).unwrap(), 1.0));
        }
        site_advance(&t, w);
        assert_eq!((rate_of(w, 0), rate_of(w, 4), rate_of(w, 1)), (0.5, 0.0, 1.0), "only the held slots");
        a.clear_rate(actor(0), Some(0));
        frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!((rate_of(w, 0), rate_of(w, 4)), (1.0, 0.0), "slot 0 put back, slot 4 still held");
        frame(&mut a, &mut table);
        assert!(
            !table.as_ref().unwrap().e[0].rates.iter().any(|r| r.slot == 0),
            "written back once: let go, so a speed the game sets next is its own"
        );
        a.clear_rate(actor(0), None);
        for _ in 0..=OP_FRAMES {
            frame(&mut a, &mut table);
            if let Some(t) = &table {
                site_advance(t, w);
            }
        }
        assert_eq!(rate_of(w, 4), 1.0, "slot 4 put back");
        assert!(table.is_none() && a.rates.is_empty(), "nothing held: no table");
    }

    /// One main-thread frame of the animator: the speed table as it was published.
    fn rate_frame(a: &mut Animator, table: &mut Option<RateTable>) {
        a.frame(
            &mut |_| Vec::new(),
            &mut |t| {
                *table = t.map(|b| *b);
                true
            },
            &mut |_| true,
            &mut |_| true,
        );
    }

    #[test]
    fn a_cleared_speed_is_put_back_even_when_the_actor_was_not_updated_for_frames() {
        // (an actor no one resets, out of range or the game paused: its controller does not advance while it ends)
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.0);
        a.clear_rate(actor(0), Some(5));
        for _ in 0..=OP_FRAMES * 4 {
            rate_frame(&mut a, &mut table);
        }
        let t = table.clone().expect("the speed from before is still to be written: the actor has not advanced");
        site_advance(&t, w);
        assert_eq!(rate_of(w, 5), 1.0, "its speed from before the hold");
        for _ in 0..=OP_FRAMES {
            rate_frame(&mut a, &mut table);
        }
        assert!(table.is_none() && a.rates.is_empty(), "written once: let go");
    }

    #[test]
    fn a_speed_held_again_while_the_last_ends_keeps_the_speed_from_before_both() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        // (cleared and held again before the actor's next update: the slot still holds the first hold's speed)
        a.clear_rate(actor(0), Some(5));
        assert!(a.set_rate(actor(0), 5, 2.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 2.0);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 1.0, "the speed from before the first hold, not the first hold's");
    }

    #[test]
    fn a_speed_held_again_once_put_back_takes_what_the_slot_holds_then() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        // (put back, then the game sets the slot's speed itself, within the frames the clear still writes)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        assert!(a.set_rate(actor(0), 5, 2.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 2.0);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.5, "the game's speed, not the one from before the first hold");
    }

    /// The actor's controller made `w` (the game switches an actor's controller when it plays some animations).
    fn switch_controller(k: u64, w: u64) {
        let seq = ptr(components(k), layout::COMPONENTS_ANIMATION).unwrap();
        let info = ptr(seq, layout::COMPONENT_INFO).unwrap();
        fake::write_u64(info + layout::INFO_CONTROLLER.offset(), w);
    }

    #[test]
    fn a_cleared_speed_is_put_back_in_the_controller_it_was_written_in() {
        let w = anim_world();
        // (another controller of the actor's, its slot 5 at a speed of its own)
        let w2 = put_controller(1, 9, &["Idle"]);
        put_f32(slot_object(w2, 5).unwrap() + layout::SLOT_RATE.offset(), 0.7);
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        // (the game plays an animation that switches the actor to the other controller before the next advance)
        switch_controller(0, w2);
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w2);
        assert_eq!(rate_of(w2, 5), 0.7, "the other controller, never held, keeps its own speed");
        for _ in 0..=OP_FRAMES {
            rate_frame(&mut a, &mut table);
        }
        site_advance(table.as_ref().expect("not yet written back where it was held"), w);
        assert_eq!(rate_of(w, 5), 1.0, "put back where it was held");
        rate_frame(&mut a, &mut table);
        assert!(table.is_none() && a.rates.is_empty());
    }

    #[test]
    fn a_speed_held_across_a_switch_is_put_back_in_each_controller_with_its_own_speed() {
        let w = anim_world();
        let w2 = put_controller(1, 9, &["Idle"]);
        put_f32(slot_object(w2, 5).unwrap() + layout::SLOT_RATE.offset(), 0.7);
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        switch_controller(0, w2);
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w2);
        assert_eq!((rate_of(w, 5), rate_of(w2, 5)), (0.0, 0.0), "held in both");
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w2);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!((rate_of(w, 5), rate_of(w2, 5)), (1.0, 0.7), "each its own speed from before");
    }

    #[test]
    fn a_put_back_the_site_could_not_write_is_written_at_a_later_advance() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        // (the slot's record empty at that advance: nothing written)
        let records = ptr(w, layout::CONTROLLER_SLOTS).unwrap();
        let object = slot_object(w, 5).unwrap();
        fake::write_u64(records + 5 * layout::SLOT_STRIDE, 0);
        site_advance(table.as_ref().unwrap(), w);
        fake::write_u64(records + 5 * layout::SLOT_STRIDE, object);
        for _ in 0..=OP_FRAMES {
            rate_frame(&mut a, &mut table);
        }
        site_advance(table.as_ref().expect("not written back yet"), w);
        assert_eq!(rate_of(w, 5), 1.0);
    }

    #[test]
    fn a_speed_cleared_before_it_was_ever_published_writes_nothing() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        assert!(table.is_none() && a.rates.is_empty(), "no hook could have written it: nothing to put back");
        // (the game sets the slot's speed itself)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        for _ in 0..=OP_FRAMES {
            rate_frame(&mut a, &mut table);
            if let Some(t) = &table {
                site_advance(t, w);
            }
        }
        assert_eq!(rate_of(w, 5), 0.5);
    }

    #[test]
    fn another_actor_in_the_same_memory_gets_no_put_back_and_no_speed_from_before() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        // (the actor gone, another made at the same address with the same components: another serial)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 101);
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        rate_frame(&mut a, &mut table);
        assert!(table.is_none() && a.rates.is_empty(), "the old actor's put-back dropped");
        assert_eq!(rate_of(w, 5), 0.5);
        // (and a hold of the new actor reads its own speed, not the old actor's from before)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 100);
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 102);
        assert!(a.set_rate(actor(0), 5, 2.0));
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        assert!(table.is_none(), "the new actor's hold never published: nothing written");
    }

    #[test]
    fn a_hold_published_but_never_written_puts_nothing_back() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        // (held and cleared while the game is paused: the table had it, no advance wrote it)
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        a.clear_rate(actor(0), Some(5));
        // (the actor's update sets the slot's speed itself, then the controller advances)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        for _ in 0..=OP_FRAMES {
            rate_frame(&mut a, &mut table);
            if let Some(t) = &table {
                site_advance(t, w);
            }
        }
        assert_eq!(rate_of(w, 5), 0.5, "the game's speed: the hold was never applied");
        assert!(table.is_none() && a.rates.is_empty());
    }

    #[test]
    fn a_controller_the_hold_was_published_for_but_not_written_in_gets_nothing() {
        let w = anim_world();
        let w2 = put_controller(1, 9, &["Idle"]);
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        // (a play switches the actor to the other controller before the advance: only that one is written)
        switch_controller(0, w2);
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w2);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        // (back to the first, which a play started at a speed of its own)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        site_advance(table.as_ref().unwrap(), w);
        site_advance(table.as_ref().unwrap(), w2);
        assert_eq!((rate_of(w, 5), rate_of(w2, 5)), (0.5, 1.0), "the first keeps the play's, the second is put back");
    }

    #[test]
    fn an_actor_being_torn_down_gets_no_put_back() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        fake::write_u32(actor(0) + actor_layout::STATE.offset(), actor_layout::STATE_TEARDOWN_FIRST);
        rate_frame(&mut a, &mut table);
        assert!(table.is_none() && a.rates.is_empty());
    }

    #[test]
    fn a_speed_held_again_while_it_ends_counts_at_the_cap() {
        anim_world();
        let mut a = Animator::new();
        for slot in 0..RATES_MAX as u32 {
            assert!(a.set_rate(actor(0), slot, 0.5));
        }
        assert!(a.set_rate(actor(0), 3, 0.25), "a held speed changed at the cap");
        a.clear_rate(actor(0), Some(0));
        assert!(a.set_rate(actor(0), RATES_MAX as u32, 0.5), "the room the clear made");
        assert!(!a.set_rate(actor(0), 0, 0.5), "held again while it ends: one more held, past the cap");
    }

    #[test]
    fn speeds_waiting_to_be_put_back_leave_room_for_new_holds() {
        anim_world();
        let mut a = Animator::new();
        for slot in 0..RATES_MAX as u32 {
            assert!(a.set_rate(actor(0), slot, 0.5));
        }
        assert!(!a.set_rate(actor(0), RATES_MAX as u32, 0.5), "full");
        // (cleared on an actor that does not update: they wait for its advance)
        a.clear_rate(actor(0), None);
        assert!(a.set_rate(actor(0), RATES_MAX as u32, 0.5), "a cleared speed does not count as held");
    }

    #[test]
    fn a_hold_of_another_actor_in_the_same_memory_replaces_the_old_one_at_the_cap() {
        anim_world();
        let mut a = Animator::new();
        for slot in 0..RATES_MAX as u32 {
            assert!(a.set_rate(actor(0), slot, 0.5));
        }
        // (the actor gone, another made at the same address: its hold takes the old one's place, not one more)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 101);
        assert!(a.set_rate(actor(0), 0, 2.0), "replaces the old actor's hold of that slot");
        assert!(!a.set_rate(actor(0), RATES_MAX as u32, 2.0), "still full");
    }

    #[test]
    fn a_put_back_is_written_once_though_the_table_is_used_again() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        let t = table.clone().unwrap();
        site_advance(&t, w);
        assert_eq!(rate_of(w, 5), 1.0);
        // (the game starts an animation at 0.5, then the controller advances with the same table)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        site_advance(&t, w);
        assert_eq!(rate_of(w, 5), 0.5, "the put-back is not written again");
    }

    #[test]
    fn a_row_of_an_older_table_that_resumes_late_writes_nothing_after_the_clear() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        // (a worker holds the old table, stalled; the hold is cleared before any advance and its frames pass)
        a.clear_rate(actor(0), Some(5));
        for _ in 0..=OP_FRAMES * 2 {
            rate_frame(&mut a, &mut table);
        }
        assert!(table.is_none() && a.rates.is_empty());
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 1.0, "the late write finds the hold ended");
        // (and a write after the hold was written, cleared and put back)
        let mut a = Animator::new();
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        site_advance(&old, w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 1.0);
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 1.0, "a live row of the old table does not hold the slot again");
    }

    #[test]
    fn an_old_live_row_does_not_write_after_a_re_hold_published_its_own() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        site_advance(&old, w);
        a.clear_rate(actor(0), Some(5));
        assert!(a.set_rate(actor(0), 5, 2.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 2.0);
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 2.0, "a row of the period before the re-hold writes nothing");
    }

    #[test]
    fn a_hold_that_never_wrote_takes_a_fresh_speed_when_held_again_while_it_ends() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        a.clear_rate(actor(0), Some(5));
        // (no advance wrote the first hold; the game sets the slot to 0.5; then it is held again)
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        assert!(a.set_rate(actor(0), 5, 2.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 2.0);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.5, "what the slot held at the first write, not 1");
    }

    #[test]
    fn a_put_back_is_not_written_for_the_actor_that_replaced_the_old_one() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        // (published; the actor is replaced by another at the address, which starts an animation at 0.5)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 101);
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.5, "the replacement's speed is its own");
    }

    #[test]
    fn a_live_row_kept_after_the_actor_was_replaced_writes_nothing() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 0.0);
        // (another actor takes the address; the frame drops the entry; a job thread still holds the old table)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 101);
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        rate_frame(&mut a, &mut table);
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 0.5, "the old live row does not write over the replacement's speed");
    }

    #[test]
    fn a_hold_is_written_in_every_controller_of_the_registry() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        let mut all = vec![w];
        for k in 1..layout::REGISTRY_MAX as u64 {
            all.push(put_controller(k, 9, &["Idle"]));
        }
        for &c in &all {
            switch_controller(0, c);
            rate_frame(&mut a, &mut table);
            site_advance(table.as_ref().unwrap(), c);
            assert_eq!(rate_of(c, 5), 0.0, "controller {c:#x}");
        }
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        for &c in &all {
            site_advance(table.as_ref().unwrap(), c);
            assert_eq!(rate_of(c, 5), 1.0, "controller {c:#x} put back");
        }
    }

    #[test]
    fn a_controller_without_the_slot_spends_none_of_a_holds_room() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        for k in 1..=TARGETS_MAX as u64 + 2 {
            switch_controller(0, put_controller(k, 2, &["Idle"]));
            rate_frame(&mut a, &mut table);
        }
        assert!(a.rates[0].targets.is_empty());
        switch_controller(0, w);
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.0);
    }

    #[test]
    fn a_write_the_slot_does_not_take_is_made_at_a_later_advance() {
        let w = anim_world();
        let record = ptr(w, layout::CONTROLLER_SLOTS).unwrap() + 5 * layout::SLOT_STRIDE;
        let object = slot_object(w, 5).unwrap();
        put_f32(object + layout::SLOT_RATE.offset(), 0.5);
        // (one advance while the slot's object is not in memory, then one with it back)
        let missed_then_made = |t: &RateTable| {
            fake::write_u64(record, 0x7777_0000);
            site_advance(t, w);
            fake::write_u64(record, object);
            site_advance(t, w);
        };
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        missed_then_made(table.as_ref().unwrap());
        assert_eq!(rate_of(w, 5), 0.0, "held");
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        missed_then_made(table.as_ref().unwrap());
        assert_eq!(rate_of(w, 5), 0.5, "the speed found at the write that was made, put back at the one that was made");
    }

    #[test]
    fn a_live_hold_given_another_speed_keeps_the_speed_from_before() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        for rate in [0.0, 2.0] {
            assert!(a.set_rate(actor(0), 5, rate));
            rate_frame(&mut a, &mut table);
            site_advance(table.as_ref().unwrap(), w);
            assert_eq!(rate_of(w, 5), rate);
        }
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 1.0, "not the first speed held");
    }

    #[test]
    fn a_hold_of_the_actor_that_replaced_a_held_one_is_its_own() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        site_advance(&old, w);
        // (another actor takes the address and is held at the same speed before the next frame)
        fake::write_u32(actor(0) + actor_layout::SERIAL.offset(), 101);
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), 0.5);
        assert!(a.set_rate(actor(0), 5, 0.0));
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 0.5, "the old actor's row writes no more");
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.0, "the new hold published, though its row reads the same");
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 0.5, "the replacement's own speed put back");
    }

    #[test]
    fn a_controller_left_before_it_was_written_is_let_go() {
        let w = anim_world();
        let w2 = put_controller(1, 9, &["Idle"]);
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        switch_controller(0, w);
        rate_frame(&mut a, &mut table);
        let old = table.clone().unwrap();
        switch_controller(0, w2);
        rate_frame(&mut a, &mut table);
        assert_eq!(a.rates[0].targets.len(), 1, "its room is for a controller the hold can write");
        site_advance(&old, w);
        assert_eq!(rate_of(w, 5), 1.0, "a row of the older table does not hold what nothing would put back");
    }

    #[test]
    fn a_hold_past_its_room_leaves_the_controller_its_own_speed() {
        let w = anim_world();
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        let mut last = w;
        for k in 0..=TARGETS_MAX as u64 {
            last = if k == 0 { w } else { put_controller(k, 9, &["Idle"]) };
            switch_controller(0, last);
            rate_frame(&mut a, &mut table);
            // (none for the one past the room)
            if let Some(t) = &table {
                site_advance(t, last);
            }
        }
        assert_eq!(a.rates[0].targets.len(), TARGETS_MAX);
        assert_eq!(rate_of(last, 5), 1.0, "one too many: not held");
    }

    #[test]
    fn a_put_back_published_before_the_actor_changed_is_not_written() {
        // (after the frame that published it: its components another's, or its teardown begun)
        let changes: [fn(); 2] = [
            || fake::write_u64(actor(0) + actor_layout::COMPONENTS.offset(), components(1)),
            || fake::write_u32(actor(0) + actor_layout::STATE.offset(), actor_layout::STATE_TEARDOWN_FIRST),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let w = anim_world();
            let mut a = Animator::new();
            let mut table = None;
            assert!(a.set_rate(actor(0), 5, 0.0));
            rate_frame(&mut a, &mut table);
            site_advance(table.as_ref().unwrap(), w);
            a.clear_rate(actor(0), Some(5));
            rate_frame(&mut a, &mut table);
            change();
            site_advance(table.as_ref().unwrap(), w);
            assert_eq!(rate_of(w, 5), 0.0, "change {i}: nothing written");
        }
    }

    #[test]
    fn a_speed_from_before_that_is_no_number_is_put_back_as_1() {
        let w = anim_world();
        put_f32(slot_object(w, 5).unwrap() + layout::SLOT_RATE.offset(), f32::NAN);
        let mut a = Animator::new();
        let mut table = None;
        assert!(a.set_rate(actor(0), 5, 0.0));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        a.clear_rate(actor(0), Some(5));
        rate_frame(&mut a, &mut table);
        site_advance(table.as_ref().unwrap(), w);
        assert_eq!(rate_of(w, 5), 1.0);
    }

    #[test]
    fn a_rules_first_match_is_the_change() {
        let t = RuleTable {
            rules: vec![
                Rule {
                    controllers: Some(vec![7]),
                    slot: Some(4),
                    name: None,
                    change: Change { cancel: true, ..Change::default() },
                },
                Rule {
                    controllers: None,
                    slot: None,
                    name: Some("Roll".into()),
                    change: Change { blend: Some(2.0), ..Change::default() },
                },
            ],
        };
        assert!(t.change(7, 4, Some("x")).unwrap().cancel, "that controller's face");
        assert_eq!(t.change(8, 4, Some("Roll")).unwrap().blend, Some(2.0), "any controller's Roll");
        assert!(t.change(8, 4, Some("x")).is_none() && t.change(7, 0, Some("x")).is_none());
    }

    #[test]
    fn plays_are_noted_for_the_event_and_a_rule_cancels_one() {
        let _one = one();
        let w = anim_world();
        let main = game_sites::MainThread::for_tests();
        watch(&main, true);
        let name = |s: &str| {
            let at = MISC + 0x9_0000;
            fake::write(at + 16, s.as_bytes());
            fake::write(at + 16 + s.len() as u64, &[0]);
            fake::write_u64(at, at + 16);
            at
        };
        let h = name("Roll");
        assert_eq!(fake_play(w, h, 0, Some(8.0), 0).map(|(_, b)| b), Some(Some(8.0)), "no rule: as asked");
        let played = take(&main, 8);
        assert_eq!(played.len(), 1);
        assert_eq!(
            (played[0].name.as_str(), played[0].slot, played[0].blend, played[0].outcome),
            ("Roll", 0, Some(8.0), Outcome::Played)
        );
        // (a rule published: cancel the face's plays)
        let rule = RuleTable {
            rules: vec![Rule {
                controllers: None,
                slot: Some(4),
                name: None,
                change: Change { cancel: true, ..Change::default() },
            }],
        };
        assert!(publish_rule(RULES, Some(Box::new(rule))));
        RULED.store(true, Ordering::Relaxed);
        hook_refresh();
        assert_eq!(fake_play(w, h, 4, None, 0), None, "cancelled");
        assert_eq!(fake_play(w, h, 0, None, 0).map(|(_, b)| b), Some(None), "another slot: played");
        let played = take(&main, 8);
        assert_eq!(played.iter().map(|p| p.outcome).collect::<Vec<_>>(), [Outcome::Cancelled, Outcome::Played]);
        publish_rule::<RuleTable>(RULES, None);
        RULED.store(false, Ordering::Relaxed);
        watch(&main, false);
        assert!(!HOOK_ON.load(Ordering::Relaxed), "nothing listens: the callback does nothing");
    }

    #[test]
    fn a_mods_own_play_is_not_ruled_but_the_games_is() {
        let _one = one();
        let w = anim_world();
        let main = game_sites::MainThread::for_tests();
        let h = intern(&main, "FaceGlad").unwrap();
        let rule = RuleTable {
            rules: vec![Rule {
                controllers: None,
                slot: Some(4),
                name: None,
                change: Change { cancel: true, ..Change::default() },
            }],
        };
        assert!(publish_rule(RULES, Some(Box::new(rule))));
        RULED.store(true, Ordering::Relaxed);
        hook_refresh();
        assert_eq!(fake_play(w, h, 4, None, 0), None, "the game's play is cancelled");
        OWN.set(true);
        assert!(fake_play(w, h, 4, None, 0).is_some(), "a mod's own is not");
        OWN.set(false);
        publish_rule::<RuleTable>(RULES, None);
        RULED.store(false, Ordering::Relaxed);
        hook_refresh();
    }

    #[test]
    fn a_play_is_asked_once_and_made_as_the_game_asks() {
        let _one = one();
        let w = anim_world();
        let main = game_sites::MainThread::for_tests();
        locations::set(Location::anim_request, REQUEST);
        // (the game's request: the record's slot and the name's text read back)
        fake::add_function(REQUEST, move |a| {
            let r = a[0];
            let slot = u32::from_le_bytes(fake::read(r + 16, 4).try_into().unwrap());
            let text = u64::from_le_bytes(fake::read(r + 8, 8).try_into().unwrap());
            fake::write_u64(slot_object(w, slot).unwrap() + layout::SLOT_NAME.offset(), text);
            let blend = f32::from_le_bytes(fake::read(r + 28, 4).try_into().unwrap());
            assert!(blend == 5.0 && fake::read(r + 32, 1)[0] == 1 && r % 16 == 0, "the record as the game has it");
            host_sys::call::CallResult { x0: 1, ..Default::default() }
        });
        let holder = intern(&main, "FaceGlad").unwrap();
        let mut a = Animator::new();
        assert!(a.queue(actor(0), OpKind::Play { slot: 4, holder, blend: Some(5.0), rate: None }));
        let mut ops = None;
        a.frame(&mut |_| Vec::new(), &mut |_| true, &mut |_| true, &mut |t| {
            ops = t.map(|b| *b);
            true
        });
        let t = ops.expect("a table");
        fake_animate_with(&t, actor(0));
        fake_animate_with(&t, actor(0));
        assert_eq!(slots(actor(0)).unwrap()[4].name.as_deref(), Some("FaceGlad"));
        assert_eq!(t.e[0].state.load(Ordering::Relaxed), MADE, "made, once");
        a.frame(&mut |_| Vec::new(), &mut |_| true, &mut |_| true, &mut |t| {
            assert!(t.is_none(), "a made ask leaves the table");
            true
        });
    }

    fn fake_animate_with(t: &OpTable, actor_at: u64) {
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = MISC + 0xf_8000;
        site_animate(&mut GuestCtx::new(&mut raw), t, actor_at);
    }
}
